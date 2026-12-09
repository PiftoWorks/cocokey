//! Detects other programs that use the keyboard's raw HID interface.
//!
//! Replies on that interface go to every program that has it open, so the
//! HUD's polling would confuse a configurator while it is running. The worker
//! leaves the keyboards such a program can edit alone while it is open, and
//! every request checks the `Gate` first, so a load that is under way stops
//! too.
//!
//! The process list is watched on a thread of its own every APP_SCAN. A full
//! snapshot with names (ToolHelp) takes about 12 ms with ~550 processes, so
//! each round only lists the process ids (about 0.05 ms) and asks for the name
//! of new ones; a full snapshot runs every FULL_SCAN_ROUNDS and when a new
//! process does not tell its name.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// How often the process list is looked at. Vial needs well over this long
/// after its process starts before it talks to a keyboard (it loads Python
/// and Qt first), so the HUD has stopped by then.
pub const APP_SCAN: Duration = Duration::from_millis(100);
/// Every this many rounds the names of all processes are read again, in case
/// a process id was reused between two rounds (about every 10 s).
const FULL_SCAN_ROUNDS: u32 = 100;

/// Configurator apps that are running right now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Running {
    /// Vial desktop app: edits Vial keyboards only.
    pub vial: bool,
    /// VIA desktop app: edits every VIA-compatible keyboard.
    pub via: bool,
}

impl Running {
    /// Should the HUD keep away from a keyboard of this kind?
    pub fn blocks(&self, is_vial: bool) -> bool {
        self.via || (self.vial && is_vial)
    }

    /// Like `blocks`, for a keyboard whose kind may not be known yet (then
    /// any configurator counts).
    pub fn blocks_kind(&self, is_vial: Option<bool>) -> bool {
        match is_vial {
            Some(v) => self.blocks(v),
            None => self.vial || self.via,
        }
    }

    fn bits(self) -> u8 {
        u8::from(self.vial) | (u8::from(self.via) << 1)
    }

    fn from_bits(b: u8) -> Self {
        Running { vial: b & 1 != 0, via: b & 2 != 0 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum App {
    Vial,
    Via,
}

/// "C:\...\Vial.exe" or "vial.exe" -> Vial.
fn app_of(name: &str) -> Option<App> {
    let file = name.rsplit(['\\', '/']).next().unwrap_or(name).to_lowercase();
    match file.as_str() {
        "vial.exe" => Some(App::Vial),
        "via.exe" => Some(App::Via),
        _ => None,
    }
}

/// Remembers which running process is which, so each round only has to look
/// at the processes that are new.
#[derive(Default)]
pub struct Scanner {
    known: HashMap<u32, Option<App>>,
    rounds: u32,
}

impl Scanner {
    /// One round: `pids` are the processes running now, `name_of` reads the
    /// name of one (None when it cannot be opened), `full` reads every
    /// process with its name (the slow way).
    pub fn update(
        &mut self,
        pids: &[u32],
        mut name_of: impl FnMut(u32) -> Option<String>,
        full: impl FnOnce() -> Vec<(u32, String)>,
    ) -> Running {
        let alive: HashSet<u32> = pids.iter().copied().collect();
        self.known.retain(|pid, _| alive.contains(pid));
        let mut unnamed = vec![];
        for &pid in pids {
            if self.known.contains_key(&pid) {
                continue;
            }
            match name_of(pid) {
                Some(name) => {
                    self.known.insert(pid, app_of(&name));
                }
                None => unnamed.push(pid),
            }
        }
        self.rounds += 1;
        if !unnamed.is_empty() || self.rounds >= FULL_SCAN_ROUNDS {
            self.rounds = 0;
            for (pid, name) in full() {
                if alive.contains(&pid) {
                    self.known.insert(pid, app_of(&name));
                }
            }
            // Still without a name (gone meanwhile, or hidden): do not ask again.
            for pid in unnamed {
                self.known.entry(pid).or_insert(None);
            }
        }
        let mut running = Running::default();
        for app in self.known.values().flatten() {
            match app {
                App::Vial => running.vial = true,
                App::Via => running.via = true,
            }
        }
        running
    }
}

/// What the watcher saw last, readable from any thread without waiting.
#[derive(Clone)]
pub struct Gate {
    running: Arc<AtomicU8>,
    ignore: Arc<AtomicBool>,
}

impl Gate {
    /// Looks at the processes once now (so a configurator that is already
    /// open is seen before the first request), then keeps watching.
    pub fn watch() -> Self {
        let gate = Gate::fixed(Running::default());
        let mut scanner = Scanner::default();
        gate.set(scan(&mut scanner));
        let writer = gate.clone();
        std::thread::Builder::new()
            .name("configurator-watch".into())
            .spawn(move || loop {
                std::thread::sleep(APP_SCAN);
                writer.set(scan(&mut scanner));
            })
            .expect("watcher thread");
        gate
    }

    /// A gate that only changes when told to (tests, or no watching).
    pub fn fixed(running: Running) -> Self {
        Gate { running: Arc::new(AtomicU8::new(running.bits())), ignore: Arc::new(AtomicBool::new(false)) }
    }

    pub fn set(&self, running: Running) {
        self.running.store(running.bits(), Ordering::SeqCst);
    }

    /// Keep tracking even while a configurator is open (the user's choice).
    pub fn set_ignore(&self, on: bool) {
        self.ignore.store(on, Ordering::SeqCst);
    }

    /// The configurators that count right now.
    pub fn running(&self) -> Running {
        if self.ignore.load(Ordering::SeqCst) {
            return Running::default();
        }
        Running::from_bits(self.running.load(Ordering::SeqCst))
    }

    pub fn blocks(&self, is_vial: Option<bool>) -> bool {
        self.running().blocks_kind(is_vial)
    }
}

fn scan(scanner: &mut Scanner) -> Running {
    scanner.update(&process_ids(), process_name, all_process_names)
}

#[cfg(windows)]
fn process_ids() -> Vec<u32> {
    use windows::Win32::System::ProcessStatus::K32EnumProcesses;
    let mut pids = vec![0u32; 2048];
    loop {
        let mut bytes = 0u32;
        let size = (pids.len() * 4) as u32;
        if unsafe { !K32EnumProcesses(pids.as_mut_ptr(), size, &mut bytes).as_bool() } {
            return vec![];
        }
        // A full buffer may mean there are more: try again with a bigger one.
        if bytes < size {
            pids.truncate(bytes as usize / 4);
            return pids;
        }
        pids.resize(pids.len() * 2, 0);
    }
}

#[cfg(windows)]
fn process_name(pid: u32) -> Option<String> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    if pid == 0 {
        return Some(String::new());
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(handle);
        ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}

#[cfg(windows)]
fn all_process_names() -> Vec<(u32, String)> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };

    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return vec![];
        };
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut names = vec![];
        let mut ok = Process32FirstW(snap, &mut entry).is_ok();
        while ok {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            names.push((entry.th32ProcessID, String::from_utf16_lossy(&entry.szExeFile[..len])));
            ok = Process32NextW(snap, &mut entry).is_ok();
        }
        let _ = CloseHandle(snap);
        names
    }
}

#[cfg(not(windows))]
fn process_ids() -> Vec<u32> {
    vec![]
}

#[cfg(not(windows))]
fn process_name(_pid: u32) -> Option<String> {
    None
}

#[cfg(not(windows))]
fn all_process_names() -> Vec<(u32, String)> {
    vec![]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn names<'a>(list: &'a [(u32, &'a str)]) -> impl Fn(u32) -> Option<String> + 'a {
        move |pid| list.iter().find(|(p, _)| *p == pid).map(|(_, n)| n.to_string())
    }

    #[test]
    fn vial_is_seen_in_the_round_it_starts_and_gone_in_the_round_it_ends() {
        let mut s = Scanner::default();
        let before = [(4, "System"), (900, r"C:\Windows\explorer.exe")];
        assert_eq!(s.update(&[4, 900], names(&before), Vec::new), Running::default());
        let with_vial = [(4, "System"), (900, r"C:\Windows\explorer.exe"), (1234, r"C:\Program Files\Vial\Vial.exe")];
        assert_eq!(s.update(&[4, 900, 1234], names(&with_vial), Vec::new), Running { vial: true, via: false });
        assert_eq!(s.update(&[4, 900], names(&before), Vec::new), Running::default());
    }

    #[test]
    fn only_new_processes_are_asked_for_their_name() {
        let mut s = Scanner::default();
        let asked = Cell::new(0);
        let list = [(1, "a.exe"), (2, "b.exe"), (3, "VIA.exe")];
        let count = |pid| {
            asked.set(asked.get() + 1);
            names(&list)(pid)
        };
        s.update(&[1, 2], count, Vec::new);
        assert_eq!(asked.get(), 2);
        let count = |pid| {
            asked.set(asked.get() + 1);
            names(&list)(pid)
        };
        assert_eq!(s.update(&[1, 2, 3], count, Vec::new), Running { vial: false, via: true });
        assert_eq!(asked.get(), 3, "processes seen before were asked again");
    }

    #[test]
    fn a_process_that_hides_its_name_is_looked_up_in_the_full_list() {
        // Vial run as administrator, or a process that cannot be opened.
        let mut s = Scanner::default();
        let full_scans = Cell::new(0);
        let full = || {
            full_scans.set(full_scans.get() + 1);
            vec![(7, "explorer.exe".to_string()), (8, "Vial.exe".to_string())]
        };
        let running = s.update(&[7, 8], |pid| (pid == 7).then(|| "explorer.exe".to_string()), full);
        assert_eq!(running, Running { vial: true, via: false });
        assert_eq!(full_scans.get(), 1);
        // Known now: no more full scans for it.
        let again = || {
            full_scans.set(full_scans.get() + 1);
            vec![]
        };
        s.update(&[7, 8], |_| None, again);
        assert_eq!(full_scans.get(), 1);
    }

    #[test]
    fn a_full_list_is_read_every_so_often_for_reused_process_ids() {
        let mut s = Scanner::default();
        s.update(&[5], |_| Some("notepad.exe".into()), Vec::new);
        // The id 5 now belongs to Vial, but the quick rounds only look at new ids.
        let mut running = Running::default();
        for _ in 1..FULL_SCAN_ROUNDS {
            running = s.update(&[5], |_| None, || vec![(5, "Vial.exe".to_string())]);
        }
        assert!(running.vial, "a reused process id was never looked at again");
    }

    #[test]
    fn the_gate_counts_unknown_keyboards_as_busy_and_can_be_overridden() {
        let gate = Gate::fixed(Running { vial: true, via: false });
        assert!(gate.blocks(Some(true)));
        assert!(!gate.blocks(Some(false)), "Vial does not edit VIA keyboards");
        assert!(gate.blocks(None), "a keyboard of unknown kind may be Vial's");
        gate.set_ignore(true);
        assert!(!gate.blocks(None));
        gate.set_ignore(false);
        gate.set(Running::default());
        assert!(!gate.blocks(None));
    }

    #[test]
    fn the_process_list_is_watched_often_and_cheaply() {
        // The 2 s of the old check left Vial's first reads exposed.
        assert!(APP_SCAN <= Duration::from_millis(100));
        let src = include_str!("apps.rs");
        let body = src.split("#[cfg(test)]").next().unwrap();
        // Each round lists ids only; the slow snapshot is not called every round.
        assert!(body.contains("scanner.update(&process_ids(), process_name, all_process_names)"));
    }
}
