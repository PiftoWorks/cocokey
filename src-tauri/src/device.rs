//! Background worker: finds the keyboard, loads its keymap and keeps the
//! layer state up to date.

use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hidapi::HidApi;
use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::definitions::Store;
use crate::engine::{AutoMouse, AutoMouseRules, Engine, QmkAutoMouse, TapDance};
use crate::keycode;
use crate::pointer::{Target, TargetInfo};
use crate::apps::{Gate, Running};
use crate::protocol::{self, Combo, DeviceInfo, RawHid, VIAL_PROTOCOL_DYNAMIC};

/// One round of the worker loop. A key that sends something to the PC (Raw
/// Input sees it go down) is read in the next round.
const POLL: Duration = Duration::from_millis(8);
/// While the pointer rests, read the switch matrix about this often (every
/// other round). Only keys that send nothing to the PC (MO, TG, OSL, tap
/// dance holds) depend on this pace: a press seen by no read is lost. 16 ms
/// still sees every press of about 20 ms or longer (quick taps take 40 ms and
/// more), and halves the requests of the 8 ms pace (about 60 instead of 120 a
/// second), which leaves the keyboard more time for its pointing device.
const REST_POLL: Duration = Duration::from_millis(16);
const IDLE: Duration = Duration::from_millis(60);
const RECONNECT: Duration = Duration::from_millis(1500);
const MAX_ERRORS: u32 = 5;
const UNLOCK_CHECK: Duration = Duration::from_secs(2);
/// While the keyboard's own pointing device is moving, read the switch matrix
/// at most this often. Every request makes the keyboard stop and answer; at
/// the normal pace (about 100 a second) that can make its built-in pointing
/// device move the cursor unevenly. 40 ms (25 a second) still sees every key
/// held for 50 ms or longer, e.g. a quick tap of a layer key.
const POINTER_POLL: Duration = Duration::from_millis(40);
/// The longest scheduled wait from the start of the previous read while the
/// pointer moves. At most 72 ms allows the next 8 ms round to see an 80 ms
/// press when a matrix answer takes up to 40 ms. Longer answers can still
/// block the synchronous worker beyond this limit.
const POINTER_POLL_MAX: Duration = Duration::from_millis(72);
/// The pointer counts as moving until it has been still for this long.
const POINTER_REST: Duration = Duration::from_millis(200);
/// While the pointer moves, a read also waits this many times as long as the
/// previous read took. A normal read takes a few milliseconds, so this only
/// matters when the keyboard (or the PC) is slow to answer: then it is asked
/// less often instead of being kept busy.
const SLOW_READ_SPACING: u32 = 4;
/// While following a Vial keyboard, ask this often whether it is still
/// unlocked. A keyboard that locks again (Vial's lock button, or a board that
/// locks itself when plugged in again) answers matrix requests with zeros:
/// nothing would show as pressed and the "unlock" hint would not come back.
/// One extra request every few seconds, and none while the keyboard's own
/// pointer is moving (see POINTER_POLL).
const LOCK_CHECK: Duration = Duration::from_secs(3);

/// Keyboards whose firmware turns on a mouse layer by itself when the
/// built-in pointing device moves, and whether it does so out of the box.
///
/// The values come from each keyboard's stock VIA / Vial firmware. Most of
/// them let the user switch the feature and change the timeout on the
/// keyboard (stored in EEPROM, not readable over VIA), so the HUD has a
/// per-keyboard switch and otherwise assumes the defaults.
fn auto_mouse_for(vendor_id: u16, product_id: u16, layers: usize, tapping_term: u16) -> Option<(AutoMouse, bool)> {
    let qmk = |layer: u8, threshold: i32, timeout_ms: u64, blocked_layers: u32, mouse_keys: &'static [(u16, u16)]| {
        ((layer as usize) < layers).then_some(AutoMouse {
            layer,
            rules: AutoMouseRules::Qmk(QmkAutoMouse {
                threshold,
                timeout: Duration::from_millis(timeout_ms),
                delay: Duration::from_millis(tapping_term as u64),
                blocked_layers,
                mouse_keys,
            }),
        })
    };
    let (am, on_by_default) = match (vendor_id, product_id) {
        // Svalboard: the last layer, until a key outside it is pressed.
        (0x303A, 0x4044) => {
            (Some(AutoMouse { layer: (layers - 1) as u8, rules: AutoMouseRules::UntilUnmappedKey }), true)
        }
        // mtk64erp: layer 7, 1000 ms, threshold 100. The firmware switches the
        // feature off while layers 1-6 are on top.
        (0x4D59, 0x0300) => (qmk(7, 100, 1000, 0b0111_1110, &[]), true),
        // Keyball 46 / 61 / 39 / 44 / plus (QMK 0.22: no threshold). Off until
        // the user turns it on with AML_TO. SCRL_MO counts as a mouse key.
        (0x5957, 0x0100) => (qmk(2, 0, 650, 0, &[(0x7E07, 0x7E07)]), false),
        (0x5957, 0x0001 | 0x0200 | 0x0400 | 0x0500) => (qmk(1, 0, 650, 0, &[(0x7E07, 0x7E07)]), false),
        // cocot36plus / cocot38mini / cocot_micro (Vial, no threshold): on by
        // default; layers 1-2 (scroll) switch it off. SCRL_MO is a mouse key.
        (0x1727, 0x0014 | 0x0011) => (qmk(4, 0, 650, 0b110, &[(0x7E04, 0x7E04)]), true),
        (0x1727, 0x0013) => (qmk(4, 0, 650, 0b110, &[]), true),
        // Bastard Keyboards Charybdis / Dilemma (A8F8:1832-1837) are not listed:
        // their stock Vial firmware does not switch to a mouse layer.
        // torabo-tsuki (Vial): off by default, layer 1, 100 ms, threshold 10.
        // KC_NO and modifiers count as mouse keys.
        (0xFEED, 0xBCAD) => (qmk(1, 10, 100, 0, &[(0x0000, 0x0000), (0x00E0, 0x00E7)]), false),
        _ => return None,
    };
    am.map(|am| (am, on_by_default))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyboardInfo {
    pub id: String,
    pub device: DeviceInfo,
    pub via_protocol: u16,
    pub vial_protocol: Option<u32>,
    pub layers: usize,
    pub rows: usize,
    pub cols: usize,
    pub keymap: Vec<u16>,
    pub tap_dances: Vec<TapDance>,
    /// Vial combos (empty for VIA keyboards).
    pub combos: Vec<Combo>,
    pub tapping_term: u16,
    pub definition: Option<serde_json::Value>,
    pub matrix_available: bool,
    pub firmware_reports: bool,
    pub auto_mouse_layer: Option<u8>,
    /// Whether the keyboard's firmware has the mouse layer on out of the box.
    pub auto_mouse_default: bool,
    pub legacy_keycodes: bool,
    /// Raw dynamic macro buffer (see `src/macros.ts` for the format).
    pub macro_buffer: Vec<u8>,
    pub macro_count: u8,
    /// `[layer][encoder] = [counter-clockwise, clockwise]` keycodes.
    pub encoders: Vec<Vec<[u16; 2]>>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LiveState {
    pub connected: bool,
    pub layer_state: u32,
    pub default_layer: u32,
    pub top: u8,
    /// "keys": replayed from key presses, "firmware": reported by the keyboard.
    pub source: &'static str,
    pub pressed: Vec<[u8; 2]>,
    pub auto_mouse: bool,
    /// Not talking to the keyboard: paused by the user, or Vial / VIA is open.
    pub paused: bool,
    /// Paused by the user (tray or settings menu).
    pub user_paused: bool,
    pub notice: Option<String>,
}

#[derive(Default)]
pub struct Shared {
    pub keyboard: Option<KeyboardInfo>,
    pub state: LiveState,
    pub devices: Vec<DeviceInfo>,
}

pub enum Control {
    Reload,
    Reset,
    SetPaused(bool),
    PointerMoved(i32, i32, i32),
    /// A key (or mouse button) of the tracked keyboard went down, seen through
    /// Raw Input: read the matrix right away, even while the pointer moves.
    KeyActivity,
    /// The user switched the keyboard's automatic mouse layer on or off.
    SetAutoMouse(bool),
    Select(Option<String>),
    /// A definition file was dropped on the window.
    Import(std::path::PathBuf),
    /// Keep tracking even while Vial / VIA is running (at the user's risk).
    IgnoreConfigurators(bool),
}

struct Connection {
    raw: RawHid,
    info: KeyboardInfo,
    engine: Engine,
    matrix: Vec<u32>,
    /// Switches that already read as pressed when we connected. Some boards
    /// report a position as permanently pressed (e.g. a split keyboard's
    /// hand-detection diode wired into the matrix), so ignore those until released.
    ignored: Vec<u32>,
    errors: u32,
    firmware: Option<(u32, u32)>,
    last_unlock_check: Option<Instant>,
    /// When we last asked a Vial keyboard that we follow whether it is still
    /// unlocked (see LOCK_CHECK).
    last_lock_check: Option<Instant>,
    /// Mouse layer rules for this keyboard (used when the user enables it).
    auto_mouse: Option<AutoMouse>,
    /// When the keyboard's own pointing device last moved, and when the
    /// matrix was last read (see POINTER_POLL).
    last_pointer_move: Option<Instant>,
    last_matrix_read: Option<Instant>,
    /// How long the last matrix read took (see SLOW_READ_SPACING).
    last_read_took: Duration,
    /// Raw Input saw a key of this keyboard go down since the last read.
    read_now: bool,
    /// Where that time comes from (a stand-in clock in the tests).
    clock: Box<dyn Fn() -> Instant>,
}

impl Connection {
    /// The keyboard's own pointing device moved (seen through Raw Input).
    /// While locked in Vial the keys cannot be read, so the mouse layer is
    /// not guessed from the pointer either.
    fn pointer_moved(&mut self, dx: i32, dy: i32, dw: i32, now: Instant) {
        self.last_pointer_move = Some(now);
        if self.info.matrix_available {
            self.engine.pointer_moved(dx, dy, dw, now);
        }
    }

    /// A key of this keyboard went down (Raw Input): the next round reads the
    /// matrix whatever the pace. Keys that send nothing to the PC (layer keys)
    /// are only seen by the pace itself.
    fn key_activity(&mut self) {
        self.read_now = true;
    }

    /// Read the matrix this round? At rest every other round (REST_POLL; when
    /// the rounds come late, every round), while the keyboard's pointer is
    /// moving only every POINTER_POLL, or longer after slow reads
    /// (SLOW_READ_SPACING) but never longer than POINTER_POLL_MAX. A key going
    /// down (Raw Input) makes the next round read in any case. Slow reads never
    /// slow the resting pace. Rounds that come late never make up for the
    /// reads they missed: the next read is counted from the last one done.
    fn matrix_due(&mut self, now: Instant) -> bool {
        let moving = self.last_pointer_move.is_some_and(|t| now.duration_since(t) < POINTER_REST);
        let wait = if moving {
            POINTER_POLL.max(self.last_read_took * SLOW_READ_SPACING).min(POINTER_POLL_MAX)
        } else {
            // Half a round less, so that a round a little early (sleep is not
            // exact) does not push the read to the round after.
            REST_POLL.saturating_sub(POLL / 2)
        };
        let read_now = std::mem::take(&mut self.read_now);
        if !read_now && self.last_matrix_read.is_some_and(|t| now.duration_since(t) < wait) {
            return false;
        }
        self.last_matrix_read = Some(now);
        true
    }

    /// Ask a followed Vial keyboard whether it is still unlocked this round?
    /// Every LOCK_CHECK while its pointer rests; the first round only starts
    /// the clock (the keyboard was just checked when it was loaded).
    fn lock_check_due(&mut self, now: Instant) -> bool {
        if self.info.vial_protocol.is_none() {
            return false;
        }
        if self.last_pointer_move.is_some_and(|t| now.duration_since(t) < POINTER_REST) {
            return false;
        }
        match self.last_lock_check {
            Some(t) if now.duration_since(t) < LOCK_CHECK => false,
            Some(_) => {
                self.last_lock_check = Some(now);
                true
            }
            None => {
                self.last_lock_check = Some(now);
                false
            }
        }
    }

    /// The keyboard locked again: stop reading the matrix (it would only read
    /// as zeros) and go back to waiting for the unlock, which shows the hint
    /// again. Keys still seen as held are let go here: when the lock is seen
    /// before any zero read, a held layer key would otherwise stay on. So is
    /// the mouse layer: the key that would end it can no longer be seen.
    fn locked_again(&mut self, now: Instant) {
        self.info.matrix_available = false;
        self.last_unlock_check = Some(now);
        self.engine.leave_auto_mouse();
        for row in 0..self.matrix.len() {
            for col in 0..self.info.cols {
                if self.matrix[row] & (1 << col) != 0 {
                    self.engine.key_up(row, col, now);
                }
            }
            self.matrix[row] = 0;
        }
    }

    /// One round of the worker loop: layer reports, the lock check, the
    /// switch matrix (or the unlock check) and the engine's timers.
    fn poll(&mut self, now: Instant) {
        for r in self.raw.take_reports() {
            self.firmware = Some((r.layer_state, r.default_layer));
            self.engine.sync_from_firmware(r.layer_state, r.default_layer);
        }
        if self.info.matrix_available && self.lock_check_due(now) {
            match self.raw.vial_unlock_status() {
                Ok(true) => {}
                Ok(false) => self.locked_again(now),
                Err(_) => self.errors += 1,
            }
        }
        if self.info.matrix_available {
            if self.matrix_due(now) {
                let started = (self.clock)();
                self.read_matrix(now);
                self.last_read_took = (self.clock)().saturating_duration_since(started);
            }
        } else if self.last_unlock_check.is_none_or(|t| now.duration_since(t) >= UNLOCK_CHECK) {
            // Locked in Vial: check now and then whether the user unlocked it.
            self.last_unlock_check = Some(now);
            if self.info.vial_protocol.is_some() {
                // The answer also tells that the keyboard is still there. Asking
                // for the VIA version instead would reset the matrix format,
                // which Vial keyboards keep at the old one (see `load`).
                match self.raw.vial_unlock_status() {
                    Ok(true) => {
                        self.info.matrix_available = true;
                        self.last_lock_check = Some(now);
                    }
                    Ok(false) => {}
                    Err(_) => self.errors += 1,
                }
            } else if self.raw.via_protocol().is_err() {
                self.errors += 1;
            }
        }
        self.engine.tick(now);
        if let Some((state, default)) = self.firmware {
            // The firmware is authoritative; keep the replica aligned.
            self.engine.layer_state = state;
            if default != 0 {
                self.engine.default_layer = default;
            }
        }
    }

    fn read_matrix(&mut self, now: Instant) {
        match self.raw.matrix_state(self.info.rows, self.info.cols) {
            Ok(mut m) => {
                for (row, bits) in m.iter_mut().enumerate() {
                    if let Some(ign) = self.ignored.get_mut(row) {
                        *ign &= *bits; // released once -> tracked from now on
                        *bits &= !*ign;
                    }
                }
                self.errors = 0;
                for row in 0..self.info.rows.min(m.len()) {
                    let changed = m[row] ^ self.matrix[row];
                    if changed == 0 {
                        continue;
                    }
                    for col in 0..self.info.cols {
                        if changed & (1 << col) == 0 {
                            continue;
                        }
                        if m[row] & (1 << col) != 0 {
                            self.engine.key_down(row, col, now);
                        } else {
                            self.engine.key_up(row, col, now);
                        }
                    }
                }
                self.matrix = m;
            }
            Err(_) => self.errors += 1,
        }
    }
}

pub fn spawn(app: AppHandle, shared: Arc<Mutex<Shared>>, pointer_target: Target) -> Sender<Control> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("keyboard-worker".into())
        .spawn(move || Worker::new(app, shared, pointer_target, rx).run())
        .expect("worker thread");
    tx
}

struct Worker {
    app: AppHandle,
    shared: Arc<Mutex<Shared>>,
    pointer_target: Target,
    rx: Receiver<Control>,
    api: Option<HidApi>,
    conn: Option<Connection>,
    paused: bool,
    preferred: Option<String>,
    store: Store,
    /// VIA keyboard found without a known layout: (vendor id, product id).
    awaiting_definition: Option<(u16, u16)>,
    last_attempt: Option<Instant>,
    last_state: Option<LiveState>,
    notice: Option<String>,
    /// Watches for Vial / VIA (and the user's choice to keep tracking anyway).
    gate: Gate,
    /// The configurators that counted in the previous round.
    running: Running,
    /// A keyboard we are leaving alone because a configurator may be using it.
    held_back: Option<(u16, u16)>,
}

impl Worker {
    fn new(app: AppHandle, shared: Arc<Mutex<Shared>>, pointer_target: Target, rx: Receiver<Control>) -> Self {
        let store = {
            use tauri::Manager;
            let paths = app.path();
            Store::new(
                paths.app_config_dir().unwrap_or_else(|_| std::env::temp_dir()),
                paths.app_cache_dir().unwrap_or_else(|_| std::env::temp_dir()),
            )
        };
        Self {
            app,
            shared,
            pointer_target,
            rx,
            api: None,
            conn: None,
            paused: false,
            preferred: None,
            store,
            awaiting_definition: None,
            last_attempt: None,
            last_state: None,
            notice: None,
            running: Running::default(),
            held_back: None,
            gate: Gate::watch(),
        }
    }

    fn run(mut self) {
        loop {
            let now = Instant::now();
            if !self.handle_controls(now) {
                return;
            }
            self.check_configurator();
            if self.conn.is_none() {
                self.try_connect(now);
            }
            let active = !self.paused && !self.conn_blocked();
            if active {
                self.poll(now);
            }
            self.publish();
            std::thread::sleep(if self.conn.is_some() && active { POLL } else { IDLE });
        }
    }

    fn handle_controls(&mut self, now: Instant) -> bool {
        loop {
            match self.rx.try_recv() {
                Ok(Control::Reload) => {
                    self.disconnect();
                    self.last_attempt = None;
                }
                Ok(Control::Reset) => {
                    if let Some(c) = self.conn.as_mut() {
                        c.engine.reset();
                    }
                }
                // Close the keyboard while paused (nothing is sent at all), and
                // start over cleanly after the user is done editing.
                Ok(Control::SetPaused(p)) => {
                    self.paused = p;
                    self.held_back = None;
                    self.disconnect();
                    self.last_attempt = None;
                    let _ = self.app.emit("hud://paused", p);
                }
                Ok(Control::PointerMoved(dx, dy, dw)) => {
                    if let Some(c) = self.conn.as_mut() {
                        c.pointer_moved(dx, dy, dw, now);
                    }
                }
                Ok(Control::KeyActivity) => {
                    if let Some(c) = self.conn.as_mut() {
                        c.key_activity();
                    }
                }
                Ok(Control::Import(path)) => {
                    let result = self.store.import(&path, self.awaiting_definition);
                    let _ = self.app.emit(
                        "hud://import",
                        match &result {
                            Ok((v, p)) => serde_json::json!({ "ok": true, "id": format!("{v:04x}:{p:04x}") }),
                            Err(e) => serde_json::json!({ "ok": false, "error": e }),
                        },
                    );
                    if result.is_ok() {
                        self.disconnect();
                        self.last_attempt = None;
                    }
                }
                Ok(Control::SetAutoMouse(on)) => {
                    if let Some(c) = self.conn.as_mut() {
                        c.engine.set_auto_mouse(c.auto_mouse.filter(|_| on));
                    }
                }
                Ok(Control::IgnoreConfigurators(on)) => {
                    self.gate.set_ignore(on);
                    self.last_attempt = None;
                }
                Ok(Control::Select(path)) => {
                    self.preferred = path;
                    self.disconnect();
                    self.last_attempt = None;
                }
                Err(TryRecvError::Empty) => return true,
                Err(TryRecvError::Disconnected) => return false,
            }
        }
    }

    /// Is the connected keyboard one that a running configurator may be editing?
    fn conn_blocked(&self) -> bool {
        self.conn.as_ref().is_some_and(|c| self.running.blocks(c.info.vial_protocol.is_some()))
    }

    /// Every round: the watcher may have seen Vial / VIA open or close.
    fn check_configurator(&mut self) {
        let running = self.gate.running();
        let before = std::mem::replace(&mut self.running, running);
        match app_change(before, running, self.conn.as_ref().map(|c| c.info.vial_protocol.is_some())) {
            AppChange::HoldBack => self.hold_back(),
            AppChange::Reconnect => self.last_attempt = None,
            AppChange::Nothing => {}
        }
    }

    /// Let go of the keyboard (the HID handle is closed) while a configurator
    /// may be using it. It is loaded again when the configurator closes, since
    /// the keymap may have been edited meanwhile.
    fn hold_back(&mut self) {
        let Some(c) = self.conn.as_ref() else { return };
        let (vendor_id, product_id) = (c.info.device.vendor_id, c.info.device.product_id);
        self.disconnect();
        self.held_back = Some((vendor_id, product_id));
        *self.pointer_target.lock().unwrap() = Some(TargetInfo { vendor_id, product_id, pointer: false });
    }

    fn disconnect(&mut self) {
        if self.conn.take().is_some() {
            *self.pointer_target.lock().unwrap() = None;
            self.shared.lock().unwrap().keyboard = None;
            let _ = self.app.emit("hud://keyboard", Option::<KeyboardInfo>::None);
        }
    }

    fn try_connect(&mut self, now: Instant) {
        if self.paused || self.last_attempt.is_some_and(|t| now.duration_since(t) < RECONNECT) {
            return;
        }
        // Keep looking: Vial may own one keyboard while a VIA-only keyboard is available.
        self.last_attempt = Some(now);
        if self.api.is_none() {
            match HidApi::new() {
                Ok(api) => self.api = Some(api),
                Err(e) => {
                    self.notice = Some(format!("hid: {e}"));
                    return;
                }
            }
        }
        let api = self.api.as_mut().unwrap();
        let _ = api.refresh_devices();
        let devices = protocol::list_devices(api);
        self.shared.lock().unwrap().devices = devices.clone();
        let _ = self.app.emit("hud://devices", &devices);

        let mut order: Vec<&DeviceInfo> = devices.iter().collect();
        if let Some(p) = &self.preferred {
            order.sort_by_key(|d| &d.path != p);
        }
        let mut last_err = None;
        self.awaiting_definition = None;
        self.held_back = None;
        for d in order {
            // Never talk to a keyboard a running configurator may be using: its
            // replies would reach that app too. Unknown keyboards count as busy.
            if self.running.blocks_kind(self.store.is_vial(d.vendor_id, d.product_id)) {
                self.held_back.get_or_insert((d.vendor_id, d.product_id));
                continue;
            }
            match load(api, d, &self.store, &self.gate) {
                Ok(mut conn) => {
                    let gate = self.gate.clone();
                    let vial = conn.info.vial_protocol.is_some();
                    conn.raw.set_guard(move || gate.blocks(Some(vial)));
                    self.store.remember_kind(d.vendor_id, d.product_id, conn.info.vial_protocol.is_some());
                    self.held_back = None;
                    // The pointer is reported also without a mouse layer rule:
                    // the matrix is read less often while it moves.
                    *self.pointer_target.lock().unwrap() = Some(TargetInfo {
                        vendor_id: conn.info.device.vendor_id,
                        product_id: conn.info.device.product_id,
                        pointer: true,
                    });
                    self.notice = None;
                    self.shared.lock().unwrap().keyboard = Some(conn.info.clone());
                    let _ = self.app.emit("hud://keyboard", Some(&conn.info));
                    self.conn = Some(conn);
                    return;
                }
                // A configurator opened while the keyboard was being read.
                Err(LoadError::HeldBack) => {
                    self.held_back.get_or_insert((d.vendor_id, d.product_id));
                }
                Err(LoadError::NeedDefinition) => {
                    self.awaiting_definition = Some((d.vendor_id, d.product_id));
                    last_err = Some(format!("definition-missing:{}", d.product));
                }
                Err(LoadError::Other(e)) => {
                    if self.awaiting_definition.is_none() {
                        last_err = Some(format!("{}: {e}", d.product));
                    }
                }
            }
        }
        self.notice = last_err;
        // Typing on a keyboard we are leaving alone still counts as typing on
        // the tracked keyboard, so the HUD does not flip to a plain layout.
        if let Some((vendor_id, product_id)) = self.held_back {
            *self.pointer_target.lock().unwrap() = Some(TargetInfo { vendor_id, product_id, pointer: false });
        }
    }

    fn poll(&mut self, now: Instant) {
        let Some(c) = self.conn.as_mut() else { return };
        c.poll(now);
        if c.errors >= MAX_ERRORS {
            self.notice = Some("disconnected".into());
            self.disconnect();
        }
    }

    fn publish(&mut self) {
        let state = match &self.conn {
            Some(c) => {
                let mut pressed = vec![];
                for (row, bits) in c.matrix.iter().enumerate() {
                    for col in 0..c.info.cols {
                        if bits & (1 << col) != 0 {
                            pressed.push([row as u8, col as u8]);
                        }
                    }
                }
                LiveState {
                    connected: true,
                    layer_state: c.engine.layer_state,
                    default_layer: c.engine.default_layer,
                    top: c.engine.top_layer(),
                    source: if c.firmware.is_some() { "firmware" } else { "keys" },
                    pressed,
                    auto_mouse: c.engine.auto_mouse_active(),
                    paused: self.paused || self.conn_blocked(),
                    user_paused: self.paused,
                    notice: if self.conn_blocked() {
                        Some("configurator-running".into())
                    } else if c.info.matrix_available {
                        self.notice.clone()
                    } else {
                        Some("matrix-locked".into())
                    },
                }
            }
            None => LiveState {
                connected: false,
                paused: self.paused || self.held_back.is_some(),
                user_paused: self.paused,
                notice: if self.paused { None } else if self.held_back.is_some() { Some("configurator-running".into()) } else { self.notice.clone() },
                ..Default::default()
            },
        };
        if self.last_state.as_ref() != Some(&state) {
            self.shared.lock().unwrap().state = state.clone();
            let _ = self.app.emit("hud://state", &state);
            self.last_state = Some(state);
        }
    }
}

/// Why a keyboard could not be loaded.
enum LoadError {
    /// A VIA keyboard whose layout is not known yet.
    NeedDefinition,
    /// Vial / VIA opened while the keyboard was being read: the rest was not asked.
    HeldBack,
    Other(String),
}

impl From<String> for LoadError {
    fn from(e: String) -> Self {
        LoadError::Other(e)
    }
}

/// Encoder indexes used in a definition: KLE legends carry them as "e<n>" in
/// the 10th legend slot, the pre-parsed catalog format as an "ei" field.
fn encoder_ids(def: &serde_json::Value) -> Vec<u8> {
    let mut ids = vec![];
    let layouts = def.get("layouts");
    for row in layouts.and_then(|l| l.get("keymap")).and_then(|k| k.as_array()).into_iter().flatten() {
        for item in row.as_array().into_iter().flatten() {
            if let Some(legend) = item.as_str() {
                if let Some(e) = legend.split('\n').nth(9) {
                    if let Some(n) = e.strip_prefix('e').and_then(|n| n.parse::<u8>().ok()) {
                        ids.push(n);
                    }
                }
            }
        }
    }
    for key in layouts.and_then(|l| l.get("keys")).and_then(|k| k.as_array()).into_iter().flatten() {
        if let Some(n) = key.get("ei").and_then(|v| v.as_u64()) {
            ids.push(n as u8);
        }
    }
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// Renumber the keycodes of tap dances and combos read from older firmware.
fn current_keycodes(tap_dances: &mut [TapDance], combos: &mut [Combo]) {
    for td in tap_dances {
        for kc in [&mut td.on_tap, &mut td.on_hold, &mut td.on_double_tap, &mut td.on_tap_hold] {
            *kc = keycode::from_legacy(*kc);
        }
    }
    for c in combos {
        for kc in c.keys.iter_mut().chain([&mut c.output]) {
            *kc = keycode::from_legacy(*kc);
        }
    }
}

/// What to do when the configurators that count (Vial / VIA) change.
#[derive(Debug, PartialEq, Eq)]
enum AppChange {
    /// Let go of the connected keyboard: a configurator may be using it.
    HoldBack,
    /// Look for keyboards again now (one may have been left alone).
    Reconnect,
    Nothing,
}

/// `conn`: the connected keyboard, and whether it is a Vial keyboard.
fn app_change(before: Running, now: Running, conn: Option<bool>) -> AppChange {
    match conn {
        Some(vial) if now.blocks(vial) => AppChange::HoldBack,
        Some(_) => AppChange::Nothing,
        None if before != now => AppChange::Reconnect,
        None => AppChange::Nothing,
    }
}

/// Opens the keyboard and reads everything about it. Every request asks
/// `gate` first; once Vial / VIA shows up, nothing more is sent and the
/// keyboard is left alone (whatever was read is thrown away).
fn load(api: &HidApi, d: &DeviceInfo, store: &Store, gate: &Gate) -> Result<Connection, LoadError> {
    let mut raw = RawHid::open(api, &d.path)?;
    let kind = store.is_vial(d.vendor_id, d.product_id);
    let gate = gate.clone();
    let tripped = std::rc::Rc::new(std::cell::Cell::new(false));
    let seen = tripped.clone();
    raw.set_guard(move || {
        let busy = gate.blocks(kind);
        seen.set(seen.get() || busy);
        busy
    });
    let result = read_keyboard(raw, d, store);
    if tripped.get() {
        return Err(LoadError::HeldBack);
    }
    result
}

fn read_keyboard(mut raw: RawHid, d: &DeviceInfo, store: &Store) -> Result<Connection, LoadError> {
    let via_protocol = raw.via_protocol()?;
    let layers = raw.layer_count()? as usize;
    let vial = raw.vial_id();
    let definition = match vial {
        Some(_) => raw.vial_definition()?,
        // VIA / Remap keyboards: the layout comes from a definition file.
        None => store.lookup(d.vendor_id, d.product_id).ok_or(LoadError::NeedDefinition)?,
    };
    let (rows, cols) = definition
        .get("matrix")
        .and_then(|m| Some((m.get("rows")?.as_u64()? as usize, m.get("cols")?.as_u64()? as usize)))
        .ok_or_else(|| "definition without matrix size".to_string())?;
    let definition = Some(definition);
    if layers == 0 || rows == 0 || cols == 0 || cols > 32 {
        return Err(format!("unsupported matrix {rows}x{cols}, {layers} layers").into());
    }
    let legacy_keycodes = match vial {
        Some((proto, _)) => proto < 6,
        None => via_protocol < 12,
    };
    let mut keymap = raw.read_keymap(layers, rows, cols)?;
    let dynamic = vial.is_some_and(|(proto, _)| proto >= VIAL_PROTOCOL_DYNAMIC);
    let mut tap_dances = if dynamic { raw.tap_dances() } else { vec![] };
    let mut combos = if dynamic { raw.combos() } else { vec![] };
    if legacy_keycodes {
        // Older firmware numbers some keycodes differently; use one numbering everywhere.
        keymap.codes.iter_mut().for_each(|kc| *kc = keycode::from_legacy(*kc));
        current_keycodes(&mut tap_dances, &mut combos);
    }
    let tapping_term = if vial.is_some() { raw.tapping_term().unwrap_or(200) } else { 200 };
    let (macro_count, macro_buffer) = raw.read_macros().unwrap_or_default();
    let encoder_list = definition.as_ref().map(encoder_ids).unwrap_or_default();
    let mut encoders = if encoder_list.is_empty() || (vial.is_none() && via_protocol < 10) {
        vec![]
    } else {
        raw.encoder_keycodes(vial.is_some(), layers, &encoder_list)
    };
    if legacy_keycodes {
        for kc in encoders.iter_mut().flatten().flatten() {
            *kc = keycode::from_legacy(*kc);
        }
    }
    if vial.is_some() {
        // Vial keeps the original single-reply matrix format.
        raw.set_paged_matrix(false);
    }
    let fits = raw.matrix_readable(rows, cols);
    let first_matrix = if fits { raw.matrix_state(rows, cols).ok() } else { None };
    let matrix_available = first_matrix.is_some() && (vial.is_none() || raw.vial_unlocked());
    let ignored = if matrix_available { first_matrix.unwrap_or_default() } else { vec![0; rows] };
    let firmware = raw.subscribe_layer_reports();
    let auto_mouse = auto_mouse_for(d.vendor_id, d.product_id, layers, tapping_term);
    let auto_mouse_layer = auto_mouse.map(|(am, _)| am.layer);
    let auto_mouse_default = auto_mouse.is_some_and(|(_, on)| on);
    let auto_mouse = auto_mouse.map(|(am, _)| am);
    let id = match vial {
        Some((_, uid)) => uid.iter().map(|b| format!("{b:02x}")).collect(),
        None => format!("{:04x}:{:04x}", d.vendor_id, d.product_id),
    };

    let mut engine = Engine::new(keymap.clone(), tap_dances.clone(), tapping_term);
    engine.set_auto_mouse(auto_mouse.filter(|_| auto_mouse_default));
    if let Some(r) = firmware {
        engine.sync_from_firmware(r.layer_state, r.default_layer);
    }
    let info = KeyboardInfo {
        id,
        device: d.clone(),
        via_protocol,
        vial_protocol: vial.map(|v| v.0),
        layers,
        rows,
        cols,
        keymap: keymap.codes,
        tap_dances,
        combos,
        tapping_term,
        definition,
        matrix_available,
        firmware_reports: firmware.is_some(),
        auto_mouse_layer,
        auto_mouse_default,
        legacy_keycodes,
        macro_buffer,
        macro_count,
        encoders,
    };
    Ok(Connection {
        raw,
        info,
        engine,
        matrix: vec![0; rows],
        ignored,
        errors: 0,
        firmware: firmware.map(|r| (r.layer_state, r.default_layer)),
        last_unlock_check: None,
        last_lock_check: None,
        auto_mouse,
        last_pointer_move: None,
        last_matrix_read: None,
        last_read_took: Duration::ZERO,
        read_now: false,
        clock: Box::new(Instant::now),
    })
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::rc::Rc;

    use super::*;
    use crate::engine::Keymap;
    use crate::protocol::Transport;

    const ROWS: usize = 14;
    const COLS: usize = 7;
    /// MO(1) at row 0, col 0.
    const MO1: u16 = 0x5221;

    /// What the stand-in keyboard saw, shared with the test.
    struct Log {
        /// Simulated time zero.
        t0: Instant,
        /// Simulated time in ms (the test moves it forward).
        now_ms: Cell<u64>,
        /// How long the keyboard takes to answer a matrix request (ms).
        read_ms: Cell<u64>,
        /// When each matrix request arrived (ms).
        matrix_requests: RefCell<Vec<u64>>,
        /// Keys held: (row, col, from ms, until ms).
        held: RefCell<Vec<(usize, usize, u64, u64)>>,
        /// The keyboard is locked in Vial: matrix requests come back as an
        /// echo (no keys) and the unlock status says locked.
        locked: Cell<bool>,
        /// The unlock status request fails (no answer).
        lock_answer_fails: Cell<bool>,
        /// When each unlock status request arrived (ms).
        lock_checks: RefCell<Vec<u64>>,
    }

    impl Default for Log {
        fn default() -> Self {
            Self {
                t0: Instant::now(),
                now_ms: Cell::new(0),
                read_ms: Cell::new(0),
                matrix_requests: RefCell::new(vec![]),
                held: RefCell::new(vec![]),
                locked: Cell::new(false),
                lock_answer_fails: Cell::new(false),
                lock_checks: RefCell::new(vec![]),
            }
        }
    }

    /// Answers like a VIA protocol 12 keyboard with a 14 x 7 matrix (one
    /// paged reply holds every row) and counts the matrix requests.
    struct FakeKeyboard {
        log: Rc<Log>,
        replies: VecDeque<[u8; 32]>,
    }

    impl Transport for FakeKeyboard {
        fn write(&mut self, data: &[u8]) -> Result<usize, String> {
            let req = &data[1..];
            let mut reply = [0u8; 32];
            let n = req.len().min(32);
            reply[..n].copy_from_slice(&req[..n]);
            if req[0] == 0xFE && req[1] == 0x05 {
                self.log.lock_checks.borrow_mut().push(self.log.now_ms.get());
                if self.log.lock_answer_fails.get() {
                    return Err("no answer".into());
                }
                reply = [0u8; 32];
                reply[0] = u8::from(!self.log.locked.get());
            } else if req[0] == 0x02 && req[1] == 0x03 && self.log.locked.get() {
                self.log.matrix_requests.borrow_mut().push(self.log.now_ms.get());
            } else if req[0] == 0x02 && req[1] == 0x03 {
                let now = self.log.now_ms.get();
                self.log.matrix_requests.borrow_mut().push(now);
                let offset = req[2] as usize;
                for &(row, col, from, until) in self.log.held.borrow().iter() {
                    if (from..until).contains(&now) && row >= offset && 3 + row - offset < 32 {
                        reply[3 + row - offset] |= 1 << col;
                    }
                }
                // The answer takes this long (the round's own time is set again next round).
                self.log.now_ms.set(now + self.log.read_ms.get());
            }
            self.replies.push_back(reply);
            Ok(data.len())
        }

        fn read_timeout(&mut self, buf: &mut [u8], _timeout_ms: i32) -> Result<usize, String> {
            match self.replies.pop_front() {
                Some(r) => {
                    buf[..32].copy_from_slice(&r);
                    Ok(32)
                }
                None => Ok(0),
            }
        }
    }

    fn connection(log: Rc<Log>) -> Connection {
        let clock_log = log.clone();
        let mut raw = RawHid::with_transport(Box::new(FakeKeyboard { log, replies: VecDeque::new() }));
        raw.set_paged_matrix(true);
        let mut codes = vec![0u16; 2 * ROWS * COLS];
        codes[0] = MO1;
        let keymap = Keymap { layers: 2, rows: ROWS, cols: COLS, codes: codes.clone() };
        let info = KeyboardInfo {
            id: "4d59:0300".into(),
            device: DeviceInfo {
                path: "fake".into(),
                vendor_id: 0x4D59,
                product_id: 0x0300,
                product: "fake".into(),
                manufacturer: "fake".into(),
            },
            via_protocol: 12,
            vial_protocol: None,
            layers: 2,
            rows: ROWS,
            cols: COLS,
            keymap: codes,
            tap_dances: vec![],
            combos: vec![],
            tapping_term: 200,
            definition: None,
            matrix_available: true,
            firmware_reports: false,
            auto_mouse_layer: None,
            auto_mouse_default: false,
            legacy_keycodes: false,
            macro_buffer: vec![],
            macro_count: 0,
            encoders: vec![],
        };
        Connection {
            raw,
            engine: Engine::new(keymap, vec![], 200),
            info,
            matrix: vec![0; ROWS],
            ignored: vec![0; ROWS],
            errors: 0,
            firmware: None,
            last_unlock_check: None,
            last_lock_check: None,
            auto_mouse: None,
            last_pointer_move: None,
            last_matrix_read: None,
            last_read_took: Duration::ZERO,
            read_now: false,
            clock: Box::new(move || clock_log.t0 + Duration::from_millis(clock_log.now_ms.get())),
        }
    }

    /// Runs the worker's rounds for `ms` milliseconds, sleeping one POLL after
    /// each round finishes. `moving(t)` says whether the keyboard's pointer
    /// reported movement just before the round at time t; `inspect` sees the
    /// connection after every round.
    fn run(c: &mut Connection, log: &Log, ms: u64, moving: impl Fn(u64) -> bool, inspect: impl FnMut(&Connection)) {
        let step = POLL.as_millis() as u64;
        let mut t = 0;
        let mut inspect = inspect;
        while t < ms {
            log.now_ms.set(t);
            let now = log.t0 + Duration::from_millis(t);
            if moving(t) {
                c.pointer_moved(3, -2, 0, now);
            }
            c.poll(now);
            inspect(c);
            t = (t + step).max(log.now_ms.get() + step);
        }
    }

    /// Like `run`, with the rounds at the given times (ms), e.g. with a gap
    /// where the PC was too busy to run the loop.
    fn run_at(
        c: &mut Connection,
        log: &Log,
        rounds: impl IntoIterator<Item = u64>,
        moving: impl Fn(u64) -> bool,
        mut inspect: impl FnMut(&Connection),
    ) {
        for t in rounds {
            log.now_ms.set(t);
            let now = log.t0 + Duration::from_millis(t);
            if moving(t) {
                c.pointer_moved(3, -2, 0, now);
            }
            c.poll(now);
            inspect(c);
        }
    }

    fn requests_between(log: &Log, from: u64, until: u64) -> usize {
        log.matrix_requests.borrow().iter().filter(|&&t| (from..until).contains(&t)).count()
    }

    #[test]
    fn matrix_is_read_every_other_round_while_the_pointer_rests() {
        // REST_POLL: half the requests of reading every 8 ms round.
        let log = Rc::new(Log::default());
        let mut c = connection(log.clone());
        run(&mut c, &log, 1000, |_| false, |_| {});
        assert_eq!(requests_between(&log, 0, 1000), 63);
        assert_eq!(min_gap(&log), 16);
    }

    #[test]
    fn late_rounds_at_rest_read_every_round() {
        // A busy PC runs the loop every 14 ms instead of 8: then every round
        // reads, instead of every other one (28 ms apart).
        let log = Rc::new(Log::default());
        let mut c = connection(log.clone());
        run_at(&mut c, &log, (0u64..1000).step_by(14), |_| false, |_| {});
        assert_eq!(requests_between(&log, 0, 1000), 72);
    }

    #[test]
    fn a_quick_layer_tap_at_rest_is_seen_at_every_phase() {
        // MO(1) sends nothing to the PC: only the resting pace can see it.
        // 24 ms is shorter than any human tap; every start time over 48 ms, so
        // that a slower pace (one read every 32 ms) would miss some.
        for from in 400..448 {
            let (seen, gone) = short_press(from, 24, 0, false, false);
            assert!(seen, "MO(1) held 24 ms from {from} ms at rest was missed");
            assert!(gone, "MO(1) held 24 ms from {from} ms stayed on");
        }
    }

    #[test]
    fn matrix_reads_back_off_while_the_keyboards_pointer_moves() {
        // Answering a matrix request keeps the keyboard busy; while its own
        // pointer is moving, ask less often.
        let log = Rc::new(Log::default());
        let mut c = connection(log.clone());
        run(&mut c, &log, 1000, |_| true, |_| {});
        let n = requests_between(&log, 0, 1000);
        assert!(n <= 26, "{n} matrix requests in 1 s while the pointer moved");
        assert!(n >= 20, "{n}: quick taps while moving (layer keys) must still show");
        assert!(min_gap(&log) >= 40, "requests only {} ms apart while the pointer moved", min_gap(&log));
    }

    fn min_gap(log: &Log) -> u64 {
        let times = log.matrix_requests.borrow().clone();
        times.windows(2).map(|w| w[1] - w[0]).min().unwrap()
    }

    #[test]
    fn the_pointer_counts_as_moving_between_sparse_reports() {
        // On a busy PC the movement reports reach the loop late and far apart
        // (up to 90 ms with every core busy). The gaps between them must not
        // count as the pointer having stopped.
        let log = Rc::new(Log::default());
        let mut c = connection(log.clone());
        run(&mut c, &log, 1000, |t| t % 120 == 0, |_| {});
        let n = requests_between(&log, 0, 1000);
        assert!(n <= 26, "{n} matrix requests in 1 s with a movement report every 120 ms");
    }

    #[test]
    fn slow_reads_are_spaced_out_while_the_pointer_moves() {
        // Reads that take 15 ms mean the keyboard or the PC is struggling:
        // while the pointer moves, leave the keyboard alone for longer.
        let log = Rc::new(Log::default());
        log.read_ms.set(15);
        let mut c = connection(log.clone());
        run(&mut c, &log, 1000, |_| true, |_| {});
        let n = requests_between(&log, 0, 1000);
        assert!(n <= 17, "{n} matrix requests in 1 s although each took 15 ms");
        assert!(min_gap(&log) >= 60, "slow requests only {} ms apart", min_gap(&log));
    }

    #[test]
    fn the_wait_after_slow_reads_has_a_ceiling() {
        // The scheduled wait has a ceiling, but a 200 ms answer still blocks
        // the synchronous worker before it can start the next round.
        let log = Rc::new(Log::default());
        log.read_ms.set(200);
        let mut c = connection(log.clone());
        run(&mut c, &log, 2000, |_| true, |_| {});
        let times = log.matrix_requests.borrow().clone();
        let max_gap = times.windows(2).map(|w| w[1] - w[0]).max().unwrap();
        assert!(max_gap >= 208, "reads only {max_gap} ms apart after 200 ms answers");
        assert!(max_gap <= 216, "reads {max_gap} ms apart after 200 ms answers");
    }

    #[test]
    fn slow_reads_do_not_slow_the_resting_pace() {
        // At rest every round reads (short taps, TG, OSL), after the prior
        // answer and the worker's sleep.
        let log = Rc::new(Log::default());
        log.read_ms.set(40);
        let mut c = connection(log.clone());
        run(&mut c, &log, 1000, |_| false, |_| {});
        assert_eq!(requests_between(&log, 0, 1000), 21);
    }

    #[test]
    fn a_late_round_does_not_make_up_for_missed_reads() {
        // The loop did not run from 400 to 900 ms (PC too busy). When it comes
        // back, it reads once and keeps the pace instead of catching up.
        let log = Rc::new(Log::default());
        let mut c = connection(log.clone());
        let rounds = (0u64..400).step_by(8).chain((900u64..1100).step_by(8));
        run_at(&mut c, &log, rounds, |_| true, |_| {});
        assert_eq!(requests_between(&log, 900, 940), 1, "requests right after the late round");
        assert!(requests_between(&log, 900, 1100) <= 5);
    }

    #[test]
    fn matrix_reads_return_to_the_fast_pace_soon_after_the_pointer_stops() {
        let log = Rc::new(Log::default());
        let mut c = connection(log.clone());
        run(&mut c, &log, 1000, |t| t < 300, |_| {});
        // Movement ends at 296 ms; from 200 ms later the resting pace is back.
        assert!(requests_between(&log, 504, 1000) >= (1000 - 504) / 16);
        let late = log.matrix_requests.borrow().iter().filter(|&&t| t >= 504).copied().collect::<Vec<_>>();
        assert!(late.windows(2).all(|w| w[1] - w[0] <= 16), "resting reads too far apart: {late:?}");
    }

    #[test]
    fn a_key_held_while_the_pointer_moves_still_shows() {
        // MO(1) held for 120 ms in the middle of a pointer movement.
        let log = Rc::new(Log::default());
        log.held.borrow_mut().push((0, 0, 400, 520));
        let mut c = connection(log.clone());
        let mut seen_pressed = false;
        let mut seen_layer = false;
        run(&mut c, &log, 1000, |_| true, |c| {
            seen_pressed |= c.matrix[0] & 1 != 0;
            seen_layer |= c.engine.layer_state & 0b10 != 0;
        });
        assert!(seen_pressed, "the held key never showed as pressed");
        assert!(seen_layer, "MO(1) never turned layer 1 on");
        assert_eq!(c.matrix[0] & 1, 0, "released key still shows as pressed");
        assert_eq!(c.engine.layer_state & 0b10, 0, "layer 1 stayed on after release");
    }

    /// Holds MO(1) from `from` for `ms` while the pointer moves the whole time;
    /// returns whether the key and layer 1 were seen, and whether both were
    /// gone again at the end.
    fn short_press_while_moving(from: u64, ms: u64, read_ms: u64, key_activity: bool) -> (bool, bool) {
        short_press(from, ms, read_ms, key_activity, true)
    }

    /// Like `short_press_while_moving`, with the pointer moving or at rest.
    fn short_press(from: u64, ms: u64, read_ms: u64, key_activity: bool, moving: bool) -> (bool, bool) {
        let log = Rc::new(Log::default());
        log.read_ms.set(read_ms);
        log.held.borrow_mut().push((0, 0, from, from + ms));
        let mut c = connection(log.clone());
        let mut seen = false;
        let step = POLL.as_millis() as u64;
        let mut t = 0;
        let mut previous_round = None;
        while t < 1000 {
            log.now_ms.set(t);
            let now = log.t0 + Duration::from_millis(t);
            if moving {
                c.pointer_moved(3, -2, 0, now);
            }
            // Raw Input reports the key going down between this round and the previous one.
            if key_activity && from <= t && previous_round.is_none_or(|previous| from > previous) {
                c.key_activity();
            }
            c.poll(now);
            seen |= c.matrix[0] & 1 != 0 && c.engine.layer_state & 0b10 != 0;
            previous_round = Some(t);
            t = (t + step).max(log.now_ms.get() + step);
        }
        let gone = c.matrix[0] & 1 == 0 && c.engine.layer_state & 0b10 == 0;
        (seen, gone)
    }

    #[test]
    fn a_50_ms_tap_while_the_pointer_moves_is_seen() {
        // Every start time within one read interval, so no lucky timing.
        for from in (400..440).step_by(2) {
            let (seen, gone) = short_press_while_moving(from, 50, 0, false);
            assert!(seen, "MO(1) held 50 ms from {from} ms was missed");
            assert!(gone, "MO(1) held 50 ms from {from} ms stayed on");
        }
    }

    #[test]
    fn an_80_ms_tap_is_seen_with_20_to_40_ms_answers_at_every_phase() {
        for read_ms in 20..=40 {
            for from in 400..480 {
                let (seen, gone) = short_press_while_moving(from, 80, read_ms, false);
                assert!(seen, "MO(1) held 80 ms from {from} ms was missed with {read_ms} ms answers");
                assert!(gone, "MO(1) held 80 ms from {from} ms stayed on");
            }
        }
    }

    #[test]
    fn an_80_ms_tap_can_be_missed_with_200_ms_answers() {
        let missed = (400..600).filter(|&from| !short_press_while_moving(from, 80, 200, false).0).count();
        assert!(missed > 0, "every 80 ms tap was seen despite 200 ms answers");
    }

    #[test]
    fn a_key_that_reaches_the_pc_is_read_at_once_while_the_pointer_moves() {
        // 20 ms is shorter than the pace; a key that sends something to the PC
        // (Raw Input sees it go down) is read in the next round anyway.
        for from in (401..441).step_by(4) {
            let (seen, _) = short_press_while_moving(from, 20, 0, true);
            assert!(seen, "a 20 ms press from {from} ms reported by Raw Input was missed");
        }
        // Without the report the pace alone misses some of them: this is the
        // case the report is for.
        let missed = (401..441).step_by(4).filter(|&from| !short_press_while_moving(from, 20, 0, false).0).count();
        assert!(missed > 0, "the pace alone already sees every 20 ms press; the test proves nothing");
    }

    #[test]
    fn the_worker_hands_key_activity_to_the_connection() {
        let src = include_str!("device.rs");
        let body: String = src.split("#[cfg(test)]").next().unwrap().split_whitespace().collect();
        let wanted = ["Ok(Control::KeyActivity)=>{", "ifletSome(c)=self.conn.as_mut(){", "c.key_activity();"].concat();
        assert!(body.contains(&wanted), "KeyActivity does not reach Connection::key_activity");
        let lib: String = include_str!("lib.rs").split_whitespace().collect();
        let sent = ["pointer::RawEvent::TrackedKey=>{", "let_=pointer_tx.send(Control::KeyActivity);"].concat();
        assert!(lib.contains(&sent), "Raw Input's TrackedKey is not sent to the worker");
        let pointer: String = include_str!("pointer.rs").split_whitespace().collect();
        let on_key = ["ifon_target{", "ifflags&RI_KEY_BREAK==0{", "(ctx.sink)(RawEvent::TrackedKey);"].concat();
        assert!(pointer.contains(&on_key), "a key of the tracked keyboard going down is not reported");
    }

    #[test]
    fn the_worker_hands_pointer_movement_to_the_connection() {
        // The pace above only works if the loop passes Raw Input movement to
        // Connection::pointer_moved, and Raw Input reports it for every
        // tracked keyboard (not only those with a mouse layer rule).
        let src = include_str!("device.rs");
        let body: String = src.split("#[cfg(test)]").next().unwrap().split_whitespace().collect();
        let wanted = [
            "Ok(Control::PointerMoved(dx,dy,dw))=>{",
            "ifletSome(c)=self.conn.as_mut(){",
            "c.pointer_moved(dx,dy,dw,now);",
        ]
        .concat();
        assert!(body.contains(&wanted), "PointerMoved does not reach Connection::pointer_moved");
        let report = ["product_id:conn.info.device.product_id,", "pointer:true,"].concat();
        assert!(body.contains(&report), "the tracked keyboard's pointer movement is not reported");
    }

    /// The stand-in keyboard as a Vial keyboard that is unlocked.
    fn vial_connection(log: Rc<Log>) -> Connection {
        let mut c = connection(log);
        c.info.vial_protocol = Some(6);
        c
    }

    #[test]
    fn a_vial_keyboard_that_locks_again_goes_back_to_the_unlock_hint() {
        // MO(1) held the whole time; the keyboard locks at 1 s and is unlocked again at 8 s.
        let log = Rc::new(Log::default());
        log.held.borrow_mut().push((0, 0, 0, u64::MAX));
        let mut c = vial_connection(log.clone());
        run(&mut c, &log, 1000, |_| false, |_| {});
        assert_eq!(c.engine.layer_state & 0b10, 0b10, "MO(1) is held");
        log.locked.set(true);
        let mut locked_seen = None;
        run_at(&mut c, &log, (125..1000).map(|i| i * 8), |_| false, |c| {
            if locked_seen.is_none() && !c.info.matrix_available {
                locked_seen = Some(log.now_ms.get());
            }
        });
        let seen = locked_seen.expect("the lock was never noticed");
        assert!(seen <= 1000 + LOCK_CHECK.as_millis() as u64 + 8, "noticed only at {seen} ms");
        assert!(c.matrix.iter().all(|&row| row == 0), "keys still shown as pressed");
        assert_eq!(c.engine.layer_state & 0b10, 0, "the held layer stayed on after the lock");
        // Unlocked again: the matrix is followed again within UNLOCK_CHECK.
        log.locked.set(false);
        let mut back = None;
        run_at(&mut c, &log, (1000..1400).map(|i| i * 8), |_| false, |c| {
            if back.is_none() && c.info.matrix_available {
                back = Some(log.now_ms.get());
            }
        });
        let back = back.expect("tracking never came back");
        assert!(back <= 8000 + UNLOCK_CHECK.as_millis() as u64 + 8, "came back only at {back} ms");
        // The same key, not its neighbour: waiting for the unlock must not change how the matrix is read.
        assert_eq!(c.matrix[..2], [1, 0], "matrix read differently after the lock");
        assert_eq!(c.engine.layer_state & 0b10, 0b10, "MO(1) is held again");
    }

    #[test]
    fn a_lock_seen_before_any_empty_read_lets_go_of_the_held_keys() {
        // The keyboard locks just before the round that asks (3 s): the
        // matrix is never read as empty, so the held MO(1) must be let go here.
        let log = Rc::new(Log::default());
        log.held.borrow_mut().push((0, 0, 0, u64::MAX));
        let mut c = vial_connection(log.clone());
        run(&mut c, &log, 3000, |_| false, |_| {});
        assert_eq!(c.engine.layer_state & 0b10, 0b10, "MO(1) is held");
        log.locked.set(true);
        run_at(&mut c, &log, [3000], |_| false, |_| {});
        assert!(!c.info.matrix_available, "the lock was not seen at 3 s");
        assert!(c.matrix.iter().all(|&row| row == 0), "keys still shown as pressed");
        assert_eq!(c.engine.layer_state & 0b10, 0, "the held layer stayed on after the lock");
    }

    #[test]
    fn the_lock_is_asked_every_few_seconds_and_never_while_the_pointer_moves() {
        let log = Rc::new(Log::default());
        let mut c = vial_connection(log.clone());
        run(&mut c, &log, 10_000, |_| false, |_| {});
        assert_eq!(log.lock_checks.borrow().len(), 3, "lock checks in 10 s: {:?}", log.lock_checks.borrow());
        // The resting pace of matrix reads is unchanged by the lock checks.
        assert_eq!(requests_between(&log, 0, 1000), 63);

        let log = Rc::new(Log::default());
        let mut c = vial_connection(log.clone());
        run(&mut c, &log, 10_000, |_| true, |_| {});
        assert!(log.lock_checks.borrow().is_empty(), "asked while the pointer moved: {:?}", log.lock_checks.borrow());
    }

    #[test]
    fn a_lock_question_left_unanswered_does_not_count_as_locked() {
        let log = Rc::new(Log::default());
        log.lock_answer_fails.set(true);
        let mut c = vial_connection(log.clone());
        run(&mut c, &log, 10_000, |_| false, |c| assert!(c.info.matrix_available));
        assert_eq!(log.lock_checks.borrow().len(), 3);
    }

    #[test]
    fn via_keyboards_are_never_asked_about_the_lock() {
        let log = Rc::new(Log::default());
        let mut c = connection(log.clone());
        run(&mut c, &log, 10_000, |_| false, |_| {});
        assert!(log.lock_checks.borrow().is_empty());
    }

    #[test]
    fn charybdis_and_dilemma_have_no_mouse_layer_to_follow() {
        // Their stock Vial firmware does not switch to a mouse layer: following
        // the trackball made the HUD show layer 3 while the keyboard stayed put.
        for product_id in 0x1832..=0x1837u16 {
            assert!(auto_mouse_for(0xA8F8, product_id, 8, 200).is_none(), "A8F8:{product_id:04X} still follows a mouse layer");
        }
        // The other keyboards keep theirs.
        for (vendor_id, product_id) in [(0x303A, 0x4044), (0x4D59, 0x0300), (0x5957, 0x0100), (0x1727, 0x0014), (0xFEED, 0xBCAD)] {
            assert!(auto_mouse_for(vendor_id, product_id, 8, 200).is_some(), "{vendor_id:04X}:{product_id:04X} lost its mouse layer");
        }
    }

    /// The stand-in Vial keyboard with a mouse layer (layer 1) that turns on
    /// as soon as its pointer moves.
    fn mouse_layer_connection(log: Rc<Log>, rules: AutoMouseRules) -> Connection {
        let mut c = vial_connection(log);
        let am = AutoMouse { layer: 1, rules };
        c.auto_mouse = Some(am);
        c.engine.set_auto_mouse(Some(am));
        c
    }

    fn qmk_rules() -> AutoMouseRules {
        AutoMouseRules::Qmk(QmkAutoMouse {
            threshold: 0,
            timeout: Duration::from_millis(650),
            delay: Duration::ZERO,
            blocked_layers: 0,
            mouse_keys: &[],
        })
    }

    #[test]
    fn the_trackball_of_a_locked_keyboard_does_not_switch_to_the_mouse_layer() {
        // Locked from the start (as plugged in): the HUD cannot read the keys,
        // so it must not guess layers from the trackball either.
        let log = Rc::new(Log::default());
        log.locked.set(true);
        let mut c = mouse_layer_connection(log.clone(), qmk_rules());
        c.info.matrix_available = false;
        run_at(&mut c, &log, (0..250).map(|i| i * 8), |_| true, |c| {
            assert!(!c.engine.auto_mouse_active(), "mouse layer on at {} ms while locked", log.now_ms.get());
            assert_eq!(c.engine.layer_state & 0b10, 0, "layer 1 on at {} ms while locked", log.now_ms.get());
        });
        // Unlocked: the trackball switches it again (the rule itself works).
        log.locked.set(false);
        let mut on = false;
        run_at(&mut c, &log, (250..800).map(|i| i * 8), |_| true, |c| on |= c.engine.auto_mouse_active());
        assert!(c.info.matrix_available, "the unlock was not seen");
        assert!(on, "the mouse layer never turned on after the unlock");
    }

    #[test]
    fn a_keyboard_that_locks_leaves_its_mouse_layer() {
        // A mouse layer that stays on until another key is pressed (no timeout):
        // when the keyboard locks no key can be seen any more, so leave it here.
        let log = Rc::new(Log::default());
        let mut c = mouse_layer_connection(log.clone(), AutoMouseRules::UntilUnmappedKey);
        run_at(&mut c, &log, (0..13).map(|i| i * 8), |t| t < 40, |_| {});
        assert!(c.engine.auto_mouse_active(), "the mouse layer did not turn on");
        log.locked.set(true);
        run_at(&mut c, &log, (13..1000).map(|i| i * 8), |_| false, |_| {});
        assert!(!c.info.matrix_available, "the lock was not seen");
        assert!(!c.engine.auto_mouse_active(), "the mouse layer stayed on after the lock");
        assert_eq!(c.engine.layer_state & 0b10, 0, "layer 1 stayed on after the lock");
    }

    #[test]
    fn combos_from_older_firmware_use_the_current_keycodes() {
        let mut tds = [TapDance { on_tap: 0x00F0, on_hold: 0x5001, on_double_tap: 0, on_tap_hold: 0, term_ms: 200 }];
        let mut combos = [Combo { index: 0, keys: vec![0x0D, 0x00F0], output: 0x5001 }];
        current_keycodes(&mut tds, &mut combos);
        assert_eq!((tds[0].on_tap, tds[0].on_hold), (0x00CD, 0x5201));
        assert_eq!(combos[0], Combo { index: 0, keys: vec![0x0D, 0x00CD], output: 0x5201 });
    }

    // ---------------------------------------------------------------- Vial / VIA open

    fn vial_open() -> Running {
        Running { vial: true, via: false }
    }

    #[test]
    fn a_followed_vial_keyboard_is_let_go_as_soon_as_vial_opens() {
        assert_eq!(app_change(Running::default(), vial_open(), Some(true)), AppChange::HoldBack);
        // Also when the watcher already said so earlier (the user stopped ignoring Vial).
        assert_eq!(app_change(vial_open(), vial_open(), Some(true)), AppChange::HoldBack);
        // VIA (the desktop app) edits every keyboard.
        assert_eq!(app_change(Running::default(), Running { vial: false, via: true }, Some(false)), AppChange::HoldBack);
        // Vial does not edit VIA keyboards.
        assert_eq!(app_change(Running::default(), vial_open(), Some(false)), AppChange::Nothing);
    }

    #[test]
    fn keyboards_are_looked_for_again_when_vial_closes() {
        assert_eq!(app_change(vial_open(), Running::default(), None), AppChange::Reconnect);
        assert_eq!(app_change(vial_open(), vial_open(), None), AppChange::Nothing);
        assert_eq!(app_change(Running::default(), Running::default(), Some(true)), AppChange::Nothing);
    }

    #[test]
    fn a_vial_keyboard_reports_relock_even_with_firmware_layer_reports() {
        let body = worker_source();
        assert!(body.contains("elseifc.info.matrix_available{self.notice.clone()}"));
        assert!(!body.contains("c.info.matrix_available||c.firmware.is_some()"));
    }

    #[test]
    fn a_held_vial_keyboard_does_not_stop_searching_for_a_via_keyboard() {
        let body = worker_source();
        assert!(!body.contains("ifself.held_back.is_some()&&(self.running.vial||self.running.via){return;}"));
        assert!(body.contains("self.running.blocks_kind(self.store.is_vial(d.vendor_id,d.product_id))"));
    }

    #[test]
    fn user_pause_clears_a_stale_configurator_notice() {
        let body = worker_source();
        assert!(body.contains("self.paused=p;self.held_back=None;self.disconnect();"));
        assert!(body.contains("notice:ifself.paused{None}elseifself.held_back.is_some(){Some(\"configurator-running\".into())}"));
    }

    #[test]
    fn a_vial_opening_mid_round_stops_the_requests_of_that_round() {
        // The watcher sees Vial between two rounds of the loop: whatever the
        // round still had to ask is kept back by the guard.
        let log = Rc::new(Log::default());
        let mut c = vial_connection(log.clone());
        let gate = Gate::fixed(Running::default());
        let g = gate.clone();
        c.raw.set_guard(move || g.blocks(Some(true)));
        run(&mut c, &log, 500, |_| false, |_| {});
        let before = log.matrix_requests.borrow().len() + log.lock_checks.borrow().len();
        gate.set(vial_open());
        let clock = log.now_ms.get();
        run_at(&mut c, &log, (clock + 8..clock + 4000).step_by(8), |_| false, |_| {});
        let after = log.matrix_requests.borrow().len() + log.lock_checks.borrow().len();
        assert_eq!(after, before, "requests reached the keyboard while Vial was open");
    }

    /// The worker's code without the tests, with no spaces.
    fn worker_source() -> String {
        include_str!("device.rs").split("#[cfg(test)]").next().unwrap().split_whitespace().collect()
    }

    #[test]
    fn the_worker_checks_for_vial_every_round_before_it_talks() {
        let body = worker_source();
        let round = ["self.check_configurator();", "ifself.conn.is_none(){", "self.try_connect(now);", "}", "letactive=!self.paused&&!self.conn_blocked();", "ifactive{", "self.poll(now);"].concat();
        assert!(body.contains(&round), "the round does not look for Vial before it talks to the keyboard");
        // The old 2 s check is gone; the watcher thread does the looking.
        assert!(!body.contains("APP_CHECK"));
        assert!(body.contains("gate:Gate::watch(),"));
    }

    #[test]
    fn letting_go_and_pausing_close_the_keyboard() {
        let body = worker_source();
        let hold = ["fnhold_back(&mutself){", "letSome(c)=self.conn.as_ref()else{return};", "let(vendor_id,product_id)=(c.info.device.vendor_id,c.info.device.product_id);", "self.disconnect();"].concat();
        assert!(body.contains(&hold), "hold_back does not close the keyboard");
        let pause = ["Ok(Control::SetPaused(p))=>{", "self.paused=p;", "self.held_back=None;", "self.disconnect();"].concat();
        assert!(body.contains(&pause), "pausing does not close the keyboard");
        // disconnect drops the connection (and with it the HID handle).
        assert!(body.contains("fndisconnect(&mutself){ifself.conn.take().is_some(){"));
        // While paused nothing is listed or opened.
        assert!(body.contains("fntry_connect(&mutself,now:Instant){ifself.paused||"));
    }

    #[test]
    fn every_request_of_a_load_asks_the_gate_and_a_kept_back_load_is_thrown_away() {
        let body = worker_source();
        let load = ["raw.set_guard(move||{", "letbusy=gate.blocks(kind);", "seen.set(seen.get()||busy);", "busy", "});", "letresult=read_keyboard(raw,d,store);", "iftripped.get(){", "returnErr(LoadError::HeldBack);"].concat();
        assert!(body.contains(&load), "load does not stop when Vial opens");
        let kept = ["conn.raw.set_guard(move||gate.blocks(Some(vial)));"].concat();
        assert!(body.contains(&kept), "a loaded keyboard does not ask the gate before its requests");
    }
}
