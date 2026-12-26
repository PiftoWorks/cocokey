mod apps;
mod autostart;
mod definitions;
mod device;
mod engine;
mod keycode;
mod notices;
mod pointer;
mod protocol;
mod update_check;
mod update_notice;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State};

use device::{Control, KeyboardInfo, LiveState, Shared};
use protocol::DeviceInfo;

struct AppState {
    shared: Arc<Mutex<Shared>>,
    control: Mutex<Sender<Control>>,
    click_through: AtomicBool,
    /// "Highlight pressed keys". The window saves the choice; this copy only
    /// keeps the tray's check mark right.
    highlight: AtomicBool,
    /// Paused by the user; keeps the tray item's name right.
    paused: AtomicBool,
    /// "Check for updates" in the settings menu; the window saves the choice.
    update_check: Mutex<Sender<bool>>,
    /// The same choice, read when an answer names a newer version (the user
    /// may have turned it off while the request was on its way).
    update_on: AtomicBool,
    /// Last window note, kept through a webview reload until it is dismissed.
    pending_update: Mutex<Option<String>>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    keyboard: Option<KeyboardInfo>,
    state: LiveState,
    devices: Vec<DeviceInfo>,
    click_through: bool,
}

#[tauri::command]
fn snapshot(app: State<AppState>) -> Snapshot {
    let shared = app.shared.lock().unwrap();
    Snapshot {
        keyboard: shared.keyboard.clone(),
        state: shared.state.clone(),
        devices: shared.devices.clone(),
        click_through: app.click_through.load(Ordering::Relaxed),
    }
}

fn send(app: &AppHandle, msg: Control) {
    let state = app.state::<AppState>();
    let _ = state.control.lock().unwrap().send(msg);
}

#[tauri::command]
fn reload(app: AppHandle) {
    send(&app, Control::Reload);
}

#[tauri::command]
fn reset_layers(app: AppHandle) {
    send(&app, Control::Reset);
}

#[tauri::command]
fn set_paused(app: AppHandle, paused: bool) {
    send(&app, Control::SetPaused(paused));
}

#[tauri::command]
fn select_device(app: AppHandle, path: Option<String>) {
    send(&app, Control::Select(path));
}

#[tauri::command]
fn set_ignore_configurators(app: AppHandle, ignore: bool) {
    send(&app, Control::IgnoreConfigurators(ignore));
}

#[tauri::command]
fn set_auto_mouse(app: AppHandle, enabled: bool) {
    send(&app, Control::SetAutoMouse(enabled));
}

#[tauri::command]
fn import_definition(app: AppHandle, path: String) {
    send(&app, Control::Import(path.into()));
}

#[tauri::command]
fn set_click_through(app: AppHandle, enabled: bool) {
    apply_click_through(&app, enabled);
}

fn apply_click_through(app: &AppHandle, enabled: bool) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.set_ignore_cursor_events(enabled);
    }
    app.state::<AppState>().click_through.store(enabled, Ordering::Relaxed);
    let _ = app.emit("hud://click-through", enabled);
}

/// Sent by the window at start-up and whenever the settings menu switches it.
#[tauri::command]
fn set_highlight(app: AppHandle, enabled: bool) {
    apply_highlight(&app, enabled);
}

/// One place for both the settings menu and the tray: remember the choice,
/// tell the window (which saves it and redraws) and the tray's check mark.
fn apply_highlight(app: &AppHandle, enabled: bool) {
    app.state::<AppState>().highlight.store(enabled, Ordering::Relaxed);
    let _ = app.emit("hud://highlight", enabled);
}

/// Sent by the window at start-up and whenever the settings menu switches
/// "Check for updates". Nothing is sent to the server before this arrives.
#[tauri::command]
fn set_update_check(app: AppHandle, enabled: bool) {
    app.state::<AppState>().update_on.store(enabled, Ordering::Relaxed);
    if !enabled {
        *app.state::<AppState>().pending_update.lock().unwrap() = None;
    }
    let _ = app.state::<AppState>().update_check.lock().unwrap().send(enabled);
}

fn told_file(app: &AppHandle) -> Option<std::path::PathBuf> {
    app.path().app_config_dir().ok().map(|d| d.join(update_notice::FILE))
}

/// The window is on the screen and takes clicks (not in the tray, not
/// minimised, not click-through).
fn window_seen(app: &AppHandle) -> bool {
    let Some(w) = app.get_webview_window("main") else { return false };
    w.is_visible().unwrap_or(false)
        && !w.is_minimized().unwrap_or(true)
        && !app.state::<AppState>().click_through.load(Ordering::Relaxed)
}

/// An answer named a newer version (runs on the update-check thread). Tells
/// the user once; never shows, raises or moves the window.
fn tell_update(app: &AppHandle, version: &str) {
    struct AppWake<'a>(&'a AppHandle);
    impl update_notice::Wake for AppWake<'_> {
        fn enabled(&mut self) -> bool {
            self.0.state::<AppState>().update_on.load(Ordering::Relaxed)
        }
        fn told(&mut self) -> Option<String> {
            told_file(self.0).as_deref().and_then(update_notice::read_told)
        }
        fn window_seen(&mut self) -> bool { window_seen(self.0) }
        fn pending(&mut self, version: &str) {
            *self.0.state::<AppState>().pending_update.lock().unwrap() = Some(version.into());
        }
        fn cancel_pending(&mut self, version: &str) {
            let state = self.0.state::<AppState>();
            let mut pending = state.pending_update.lock().unwrap();
            if pending.as_deref() == Some(version) { *pending = None; }
        }
        fn emit(&mut self, version: &str) -> Result<(), ()> {
            if !self.enabled() {
                self.cancel_pending(version);
                return Err(());
            }
            self.0.emit("hud://update-available", version).map_err(|_| ())
        }
        fn notify(&mut self, version: &str) -> bool { update_notice::notify(japanese(), version) }
        fn remember(&mut self, version: &str) {
            if let Some(f) = told_file(self.0) {
                if let Err(e) = update_notice::save_told(&f, version) {
                    eprintln!("update notice: {e}");
                }
            }
        }
    }
    update_notice::tell(&mut AppWake(app), version);
}

/// The webview asks after installing its listener, including after a reload.
#[tauri::command]
fn pending_update_notice(app: AppHandle) -> Option<String> {
    let state = app.state::<AppState>();
    if !state.update_on.load(Ordering::Relaxed) { return None; }
    let pending = state.pending_update.lock().unwrap().clone()?;
    if told_file(&app).as_deref().and_then(update_notice::read_told).as_deref() == Some(&pending) {
        None
    } else {
        Some(pending)
    }
}

/// The note in the window was closed, or its button pressed.
#[tauri::command]
fn dismiss_update_notice(app: AppHandle, version: String) {
    let state = app.state::<AppState>();
    let mut pending = state.pending_update.lock().unwrap();
    if pending.as_deref() == Some(&version) { *pending = None; }
    if let Some(f) = told_file(&app) {
        if let Err(e) = update_notice::save_told(&f, &version) {
            eprintln!("update notice: {e}");
        }
    }
}

/// The note's button. The address is fixed here; the window cannot open others.
#[tauri::command]
fn open_download_page() {
    let ja = japanese();
    std::thread::spawn(move || update_notice::open_page(ja));
}

/// "Start with Windows" in the settings menu. The registry is the only record,
/// so the switch also shows a change made in Task Manager.
/// `Err` when it cannot be read; the window then leaves the switch alone.
#[tauri::command]
fn autostart_enabled() -> Result<bool, String> {
    autostart::enabled(&autostart::Registry, &autostart::SYSTEM)
}

/// Returns the state read back afterwards, also when one of the steps failed.
#[tauri::command]
fn set_autostart(enabled: bool) -> Result<bool, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    autostart::set(&autostart::Registry, &autostart::SYSTEM, enabled, &exe)
}

/// Native handle of a window, for the Win32 calls below.
#[cfg(windows)]
fn hwnd_of(w: &tauri::WebviewWindow) -> Option<windows::Win32::Foundation::HWND> {
    w.hwnd().ok().map(|h| windows::Win32::Foundation::HWND(h.0 as _))
}

/// Minimise to the taskbar. On this transparent, undecorated window Tauri's
/// `minimize()` can leave it without a taskbar button, so it looks as if it
/// went to the tray; give it a taskbar button first, then minimise.
#[tauri::command]
fn minimize_main(app: AppHandle) {
    let Some(w) = app.get_webview_window("main") else { return };
    #[cfg(windows)]
    if let Some(hwnd) = hwnd_of(&w) {
        use windows::Win32::UI::WindowsAndMessaging::{
            GetWindowLongPtrW, SetWindowLongPtrW, ShowWindow, GWL_EXSTYLE, SW_MINIMIZE, WS_EX_APPWINDOW,
            WS_EX_TOOLWINDOW,
        };
        unsafe {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            let ex = (ex & !WS_EX_TOOLWINDOW.0) | WS_EX_APPWINDOW.0;
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex as isize);
            let _ = ShowWindow(hwnd, SW_MINIMIZE);
        }
        return;
    }
    let _ = w.minimize();
}

/// Put the window away in the tray (the close button and Alt+F4). Tauri's
/// `hide()` alone can be ignored by a transparent window, so hide it natively too.
fn hide_to_tray(app: &AppHandle) {
    let Some(w) = app.get_webview_window("main") else { return };
    let _ = w.hide();
    #[cfg(windows)]
    if let Some(hwnd) = hwnd_of(&w) {
        use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

#[tauri::command]
fn hide_main_to_tray(app: AppHandle) {
    hide_to_tray(&app);
}

/// Bring the window back from the tray or the taskbar.
fn show_main(app: &AppHandle) {
    let Some(w) = app.get_webview_window("main") else { return };
    let _ = w.unminimize();
    let _ = w.show();
    let _ = w.set_focus();
}

fn japanese() -> bool {
    sys_locale::get_locale().is_some_and(|l| l.starts_with("ja"))
}

/// The tray item that pauses talking to the keyboard (for editing it in a
/// browser) or resumes it.
fn pause_label(paused: bool) -> &'static str {
    match (paused, japanese()) {
        (false, true) => "一時停止",
        (false, false) => "Pause",
        (true, true) => "再開",
        (true, false) => "Resume",
    }
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let ja = japanese();
    let t = |ja_text: &'static str, en_text: &'static str| if ja { ja_text } else { en_text };
    let show = MenuItem::with_id(app, "show", t("表示", "Show"), true, None::<&str>)?;
    let click = CheckMenuItem::with_id(app, "click", t("クリックを透過", "Click-through"), true, false, None::<&str>)?;
    let highlight = CheckMenuItem::with_id(
        app,
        "highlight",
        t("押したキーを強調表示", "Highlight pressed keys"),
        true,
        app.state::<AppState>().highlight.load(Ordering::Relaxed),
        None::<&str>,
    )?;
    let pause = MenuItem::with_id(app, "pause", pause_label(false), true, None::<&str>)?;
    let reload = MenuItem::with_id(app, "reload", t("キー配列を読み直す", "Reload keymap"), true, None::<&str>)?;
    let reset = MenuItem::with_id(app, "reset", t("レイヤーを初期状態に戻す", "Reset layer state"), true, None::<&str>)?;
    let licenses = MenuItem::with_id(app, "notices", t("ライセンス", "Licenses"), true, None::<&str>)?;
    let restart = MenuItem::with_id(app, "restart", t("再起動", "Restart"), true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", t("終了", "Quit"), true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&show, &click, &highlight, &sep, &pause, &reload, &reset, &sep2, &licenses, &restart, &quit])?;

    let click_item = click.clone();
    let highlight_item = highlight.clone();
    let mut builder = TrayIconBuilder::with_id("main")
        .tooltip("CoCoKey")
        .menu(&menu)
        // Left click brings the window back; the menu is on the right button.
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                show_main(tray.app_handle());
            }
        })
        .on_menu_event(move |app, event| match event.id.as_ref() {
            "show" => show_main(app),
            "click" => {
                let enabled = !app.state::<AppState>().click_through.load(Ordering::Relaxed);
                apply_click_through(app, enabled);
                let _ = click_item.set_checked(enabled);
            }
            "highlight" => {
                let enabled = !app.state::<AppState>().highlight.load(Ordering::Relaxed);
                apply_highlight(app, enabled);
                let _ = highlight_item.set_checked(enabled);
            }
            "pause" => {
                let paused = app.state::<AppState>().paused.load(Ordering::Relaxed);
                send(app, Control::SetPaused(!paused));
            }
            "reload" => send(app, Control::Reload),
            "reset" => send(app, Control::Reset),
            "notices" => notices::open(app),
            // Through the normal exit: it saves the window position and releases the
            // single-instance lock, so the new copy is not taken for a second launch.
            "restart" => app.request_restart(),
            "quit" => app.exit(0),
            _ => {}
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;

    // Keep the tray check mark in sync when the window toggles click-through.
    let click_sync = click.clone();
    tauri::Listener::listen(app, "hud://click-through", move |e| {
        let _ = click_sync.set_checked(e.payload() == "true");
    });
    // The tray item says what it will do: pause, or resume. The worker tells
    // when the user paused or resumed, from the tray or the settings menu.
    let pause_sync = pause.clone();
    let pause_app = app.clone();
    tauri::Listener::listen(app, "hud://paused", move |e| {
        let paused = e.payload() == "true";
        pause_app.state::<AppState>().paused.store(paused, Ordering::Relaxed);
        let _ = pause_sync.set_text(pause_label(paused));
    });
    // ... and when the settings menu switches "highlight pressed keys".
    let highlight_sync = highlight.clone();
    tauri::Listener::listen(app, "hud://highlight", move |e| {
        let _ = highlight_sync.set_checked(e.payload() == "true");
    });
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // Must come first: a second launch only wakes up the running copy.
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| show_main(app)))
        .plugin(tauri_plugin_window_state::Builder::default().build())
        .setup(|app| {
            let handle = app.handle().clone();
            let shared = Arc::new(Mutex::new(Shared::default()));
            let target: pointer::Target = Arc::new(Mutex::new(None));
            let control = device::spawn(handle.clone(), shared.clone(), target.clone());
            let pointer_tx = control.clone();
            let emitter = handle.clone();
            let notice_app = handle.clone();
            pointer::spawn(
                target,
                Box::new(move |event| match event {
                    pointer::RawEvent::PointerMoved(dx, dy, dw) => {
                        let _ = pointer_tx.send(Control::PointerMoved(dx, dy, dw));
                    }
                    pointer::RawEvent::TrackedKey => {
                        let _ = pointer_tx.send(Control::KeyActivity);
                    }
                    pointer::RawEvent::TypingOn(tracked) => {
                        let _ = emitter.emit("hud://typing", tracked);
                    }
                    pointer::RawEvent::OtherKeys(keys) => {
                        let _ = emitter.emit("hud://other-keys", keys);
                    }
                    pointer::RawEvent::Escape => {
                        let _ = emitter.emit("hud://escape", ());
                    }
                }),
            );
            app.manage(AppState {
                shared,
                control: Mutex::new(control),
                click_through: AtomicBool::new(false),
                highlight: AtomicBool::new(false),
                paused: AtomicBool::new(false),
                update_check: Mutex::new(update_check::spawn(move |version| tell_update(&notice_app, version))),
                update_on: AtomicBool::new(false),
                pending_update: Mutex::new(None),
            });
            build_tray(&handle)?;
            Ok(())
        })
        // Alt+F4 puts the window in the tray like the close button; quit from the tray menu.
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" {
                    api.prevent_close();
                    hide_to_tray(window.app_handle());
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            snapshot,
            reload,
            reset_layers,
            set_paused,
            set_auto_mouse,
            minimize_main,
            hide_main_to_tray,
            select_device,
            import_definition,
            set_ignore_configurators,
            set_click_through,
            set_highlight,
            autostart_enabled,
            set_autostart,
            set_update_check,
            dismiss_update_notice,
            pending_update_notice,
            open_download_page
        ])
        .run(tauri::generate_context!())
        .expect("error while running CoCoKey");
}
