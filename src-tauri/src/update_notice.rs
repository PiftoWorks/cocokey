//! Telling the user that a newer version is out, once per version.
//!
//! While the window can be seen and clicked, the window shows a small note.
//! Otherwise (in the tray, minimised, or click-through) a Windows notification
//! is shown; when Windows will not show it (notifications turned off), the note
//! waits in the window instead. Clicking opens the download page in the
//! browser. Nothing is downloaded or installed, and the window is never brought
//! to the front or moved.

use std::path::Path;

use crate::update_check::parse_version;

/// The last version the user was told about, in the app's config folder.
pub const FILE: &str = "update-notice.txt";
/// The name Windows shows notifications under (the app's identifier).
pub const APP_ID: &str = "com.piftoworks.cocokey";
pub const APP_NAME: &str = "CoCoKey";

pub fn page_url(japanese: bool) -> &'static str {
    if japanese {
        "https://piftoworks.com/cocokey/"
    } else {
        "https://piftoworks.com/en/cocokey/"
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// The setting is off, or the user was told about this version already.
    Nothing,
    /// Show the note in the window until it is dismissed.
    Window,
    /// Try a Windows notification; if it will not be seen, the note waits in
    /// the window until the user closes it.
    Notification,
}

/// `window_seen`: the window is shown, not minimised, and takes clicks.
pub fn step(on: bool, told: Option<&str>, version: &str, window_seen: bool) -> Step {
    if !on || told == Some(version) {
        Step::Nothing
    } else if window_seen {
        Step::Window
    } else {
        Step::Notification
    }
}

/// Reads the switch again immediately before either kind of presentation.
/// A window note stays pending until the window explicitly dismisses it.
pub trait Wake {
    fn enabled(&mut self) -> bool;
    fn told(&mut self) -> Option<String>;
    fn window_seen(&mut self) -> bool;
    fn pending(&mut self, version: &str);
    fn cancel_pending(&mut self, version: &str);
    fn emit(&mut self, version: &str) -> Result<(), ()>;
    fn notify(&mut self, version: &str) -> bool;
    fn remember(&mut self, version: &str);
}

pub fn tell(wake: &mut impl Wake, version: &str) {
    let on = wake.enabled();
    let told = wake.told();
    let seen = wake.window_seen();
    match step(on, told.as_deref(), version, seen) {
        Step::Nothing => {}
        Step::Window => emit_note(wake, version),
        Step::Notification => {
            if !wake.enabled() { return; }
            if wake.notify(version) {
                if wake.enabled() { wake.remember(version); }
            } else {
                emit_note(wake, version);
            }
        }
    }
}

fn emit_note(wake: &mut impl Wake, version: &str) {
    if !wake.enabled() { return; }
    wake.pending(version);
    if !wake.enabled() {
        wake.cancel_pending(version);
        return;
    }
    // The pending value also covers a successful emit with no JS listener.
    if wake.emit(version).is_err() { return; }
}

/// A file that cannot be read counts as "not told yet": telling twice is
/// better than never telling.
pub fn read_told(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let v = text.trim();
    parse_version(v).map(|_| v.to_string())
}

pub fn save_told(path: &Path, version: &str) -> std::io::Result<()> {
    if parse_version(version).is_none() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a version"));
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, version)
}

/// Title and line of the Windows notification.
pub fn texts(japanese: bool, version: &str) -> (String, String) {
    if japanese {
        (format!("新しいバージョン {version} があります"), "クリックするとダウンロードページを開きます。".into())
    } else {
        (format!("CoCoKey {version} is available"), "Click to open the download page.".into())
    }
}

/// Text put into the notification's XML: the five characters XML gives a
/// meaning to are written as entities, and control characters are dropped.
pub fn xml_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Clicking the notification opens `page` in the browser (Windows does it, so
/// it also works from the notification centre after the app has quit).
pub fn toast_xml(title: &str, body: &str, page: &str) -> String {
    format!(
        "<toast activationType=\"protocol\" launch=\"{}\"><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual><audio silent=\"true\"/></toast>",
        xml_text(page),
        xml_text(title),
        xml_text(body)
    )
}

#[cfg(windows)]
mod win {
    use windows::core::HSTRING;
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::UI::Notifications::{NotificationSetting, ToastNotification, ToastNotificationManager};
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ};

    pub fn registry_key(app_id: &str) -> String {
        format!("Software\\Classes\\AppUserModelId\\{app_id}")
    }

    /// Windows shows notifications of an app that is not from the Store only
    /// under an id it knows the name of.
    pub fn register(app_id: &str, display_name: &str) -> bool {
        let key = HSTRING::from(registry_key(app_id));
        let value: Vec<u16> = display_name.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: the key and the name are NUL-terminated wide strings that
        // live for the call; the size is the bytes of the name with its NUL.
        let r = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &key,
                windows::core::w!("DisplayName"),
                REG_SZ.0,
                Some(value.as_ptr().cast()),
                (value.len() * 2) as u32,
            )
        };
        r == ERROR_SUCCESS
    }

    /// `Show` answers yes even when the user turned notifications off, so the
    /// setting is asked first; only "on" is seen.
    pub fn shown_with(setting: NotificationSetting) -> bool {
        setting == NotificationSetting::Enabled
    }

    pub fn toast(xml: &str) -> windows::core::Result<ToastNotification> {
        let doc = XmlDocument::new()?;
        doc.LoadXml(&HSTRING::from(xml))?;
        ToastNotification::CreateToastNotification(&doc)
    }

    /// False when it will not be seen (refused, or notifications are off).
    pub fn show(app_id: &str, xml: &str) -> bool {
        let shown = || -> windows::core::Result<bool> {
            let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app_id))?;
            if !shown_with(notifier.Setting()?) {
                return Ok(false);
            }
            notifier.Show(&toast(xml)?).map(|()| true)
        };
        shown().unwrap_or(false)
    }
}

/// Shows the Windows notification. False when it will not be seen; the caller
/// then leaves the note in the window.
pub fn notify(japanese: bool, version: &str) -> bool {
    #[cfg(windows)]
    {
        let (title, body) = texts(japanese, version);
        win::register(APP_ID, APP_NAME) && win::show(APP_ID, &toast_xml(&title, &body, page_url(japanese)))
    }
    #[cfg(not(windows))]
    {
        let _ = (japanese, version);
        false
    }
}

/// Opens the download page in the default browser.
pub fn open_page(japanese: bool) {
    #[cfg(windows)]
    unsafe {
        use windows::core::{w, HSTRING, PCWSTR};
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let result = ShellExecuteW(None, w!("open"), &HSTRING::from(page_url(japanese)), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
        // Values of 32 or less are errors.
        if result.0 as usize <= 32 {
            eprintln!("update notice: could not open the download page ({})", result.0 as usize);
        }
    }
    #[cfg(not(windows))]
    let _ = japanese;
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeWake {
        on: bool,
        turn_off_at: Option<&'static str>,
        fail_emit: bool,
        seen: bool,
        events: Vec<&'static str>,
        pending: Option<String>,
        told: Option<String>,
    }

    impl FakeWake {
        fn new(seen: bool) -> Self {
            Self { on: true, turn_off_at: None, fail_emit: false, seen, events: vec![], pending: None, told: None }
        }
        fn event(&mut self, name: &'static str) {
            self.events.push(name);
            if self.turn_off_at == Some(name) { self.on = false; }
        }
    }

    impl Wake for FakeWake {
        fn enabled(&mut self) -> bool { self.event("enabled"); self.on }
        fn told(&mut self) -> Option<String> { self.event("told"); self.told.clone() }
        fn window_seen(&mut self) -> bool { self.event("window"); self.seen }
        fn pending(&mut self, version: &str) { self.event("pending"); self.pending = Some(version.into()); }
        fn cancel_pending(&mut self, version: &str) {
            self.event("cancel_pending");
            if self.pending.as_deref() == Some(version) { self.pending = None; }
        }
        fn emit(&mut self, _: &str) -> Result<(), ()> {
            self.event("emit");
            if self.fail_emit { Err(()) } else { Ok(()) }
        }
        fn notify(&mut self, _: &str) -> bool { self.event("notify"); true }
        fn remember(&mut self, version: &str) { self.event("remember"); self.told = Some(version.into()); }
    }

    #[test]
    fn switching_off_after_lookup_stops_both_ways_of_telling() {
        for seen in [true, false] {
            for off_at in ["window", "pending"] {
                if off_at == "pending" && !seen { continue; }
                let mut wake = FakeWake::new(seen);
                wake.turn_off_at = Some(off_at);
                tell(&mut wake, "0.2.0");
                assert!(!wake.events.contains(&"emit") && !wake.events.contains(&"notify"), "{:?}", wake.events);
                assert!(!wake.events.contains(&"remember"));
                assert_eq!(wake.pending, None);
            }
        }
    }

    #[test]
    fn failed_or_unreceived_window_event_remains_pending_until_dismissed() {
        let mut wake = FakeWake::new(true);
        wake.fail_emit = true;
        tell(&mut wake, "0.2.0");
        assert!(wake.events.contains(&"emit"));
        assert!(!wake.events.contains(&"remember"));
        assert_eq!(wake.pending.as_deref(), Some("0.2.0"));
        // An event can also succeed without a listener during a reload.
        wake.fail_emit = false;
        wake.events.clear();
        tell(&mut wake, "0.2.0");
        assert_eq!(wake.pending.as_deref(), Some("0.2.0"));
        assert_eq!(wake.told, None);
    }

    #[test]
    fn the_user_is_told_once_per_version_and_never_with_the_setting_off() {
        assert_eq!(step(true, None, "0.2.0", true), Step::Window);
        assert_eq!(step(true, None, "0.2.0", false), Step::Notification);
        assert_eq!(step(true, Some("0.1.5"), "0.2.0", true), Step::Window, "an older version was told");
        for seen in [true, false] {
            assert_eq!(step(true, Some("0.2.0"), "0.2.0", seen), Step::Nothing, "told twice");
            assert_eq!(step(false, None, "0.2.0", seen), Step::Nothing, "told with the setting off");
            assert_eq!(step(false, Some("0.1.0"), "0.2.0", seen), Step::Nothing, "told with the setting off");
        }
    }

    fn temp_file(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("cocokey-test-{}-{name}", std::process::id())).join(FILE)
    }

    #[test]
    fn the_told_version_is_kept_across_launches() {
        let path = temp_file("told");
        assert_eq!(read_told(&path), None, "nothing told yet");
        save_told(&path, "0.2.0").unwrap();
        assert_eq!(read_told(&path).as_deref(), Some("0.2.0"));
        save_told(&path, "0.3.0").unwrap();
        assert_eq!(read_told(&path).as_deref(), Some("0.3.0"));
        assert!(save_told(&path, "../x").is_err());
        assert_eq!(read_told(&path).as_deref(), Some("0.3.0"));
        std::fs::write(&path, "garbage").unwrap();
        assert_eq!(read_told(&path), None, "an unreadable record counts as not told");
        std::fs::write(&path, "0.4.0\r\n").unwrap();
        assert_eq!(read_told(&path).as_deref(), Some("0.4.0"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn the_download_page_is_fixed_and_matches_the_language() {
        assert_eq!(page_url(true), "https://piftoworks.com/cocokey/");
        assert_eq!(page_url(false), "https://piftoworks.com/en/cocokey/");
    }

    #[test]
    fn the_notification_names_the_version_and_opens_the_page() {
        let (title, body) = texts(true, "0.2.0");
        assert_eq!(title, "新しいバージョン 0.2.0 があります");
        assert_eq!(body, "クリックするとダウンロードページを開きます。");
        let (title, body) = texts(false, "0.2.0");
        assert_eq!(title, "CoCoKey 0.2.0 is available");
        assert_eq!(body, "Click to open the download page.");
        let x = toast_xml("a<b>&\"c'", "行1\n行2", "https://piftoworks.com/cocokey/");
        assert!(x.starts_with("<toast activationType=\"protocol\" launch=\"https://piftoworks.com/cocokey/\">"), "{x}");
        assert!(x.contains("<text>a&lt;b&gt;&amp;&quot;c&apos;</text><text>行1行2</text>"), "{x}");
        assert!(x.contains("<audio silent=\"true\"/>"), "{x}");
    }

    /// lib.rs connects the app state to the tested delivery logic.
    #[test]
    fn the_app_follows_the_steps() {
        let lib: String = include_str!("lib.rs").split_whitespace().collect();
        assert!(lib.contains("app.state::<AppState>().update_on.store(enabled,Ordering::Relaxed);"), "setting not kept");
        let tell = lib.split("fntell_update(").nth(1).unwrap().split("#[tauri::command]").next().unwrap();
        assert!(tell.contains("update_notice::tell(&mutAppWake(app),version);"), "{tell}");
        assert!(tell.contains(".emit(\"hud://update-available\",version).map_err(|_|())"), "{tell}");
        assert!(tell.contains("pending_update.lock().unwrap()=Some(version.into());"), "{tell}");
        assert!(lib.contains("fnpending_update_notice(app:AppHandle)->Option<String>"));
        let seen = lib.split("fnwindow_seen(").nth(1).unwrap().split("fntell_update(").next().unwrap();
        for part in ["w.is_visible().unwrap_or(false)", "!w.is_minimized().unwrap_or(true)", "!app.state::<AppState>().click_through.load(Ordering::Relaxed)"] {
            assert!(seen.contains(part), "window_seen lacks {part}: {seen}");
        }
        let handlers = lib.split("generate_handler![").nth(1).unwrap().split(']').next().unwrap();
        for cmd in ["dismiss_update_notice", "pending_update_notice", "open_download_page"] {
            assert!(handlers.split(',').any(|h| h == cmd), "{cmd} not registered");
        }
        // The window never asks to be raised or moved for the note.
        assert!(!tell.contains("show_main") && !tell.contains("set_focus") && !tell.contains(".show()"), "{tell}");
    }

    /// Builds the real notification object from the XML (Windows parses it) but
    /// does not show it.
    #[cfg(windows)]
    #[test]
    fn windows_takes_the_notification_xml() {
        let (title, body) = texts(true, "0.2.0");
        let toast = win::toast(&toast_xml(&title, &body, page_url(true))).expect("Windows refused the XML");
        let xml = toast.Content().unwrap().GetXml().unwrap().to_string();
        assert!(xml.contains("activationType=\"protocol\""), "{xml}");
        assert!(xml.contains("新しいバージョン 0.2.0 があります"), "{xml}");
        assert!(win::toast("<toast><visual>").is_err(), "broken XML must fail, not show");
    }

    #[cfg(windows)]
    #[test]
    fn a_notification_counts_as_seen_only_while_the_setting_is_on() {
        use windows::UI::Notifications::NotificationSetting;
        assert!(win::shown_with(NotificationSetting::Enabled));
        for off in [
            NotificationSetting::DisabledForApplication,
            NotificationSetting::DisabledForUser,
            NotificationSetting::DisabledByGroupPolicy,
            NotificationSetting::DisabledByManifest,
        ] {
            assert!(!win::shown_with(off), "{off:?}");
        }
        // `show` asks before it shows.
        let src = include_str!("update_notice.rs").replace("\r\n", "\n");
        let body = src.split("#[cfg(test)]").next().unwrap();
        let ask = body.find("if !shown_with(notifier.Setting()?) {\n                return Ok(false);").expect("asks first");
        let show = body.find("notifier.Show(").expect("then shows");
        assert!(ask < show);
        assert_eq!(win::registry_key(APP_ID), "Software\\Classes\\AppUserModelId\\com.piftoworks.cocokey");
        let conf: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(conf["identifier"], APP_ID);
        assert_eq!(conf["productName"], APP_NAME);
    }
}
