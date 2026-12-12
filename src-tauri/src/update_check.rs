//! "Check for updates": a few seconds after start-up, and then once a day while
//! the app keeps running, ask the update server whether a newer version exists.
//!
//! The request carries only what is in its address (the version, the OS and the
//! CPU type) and a User-Agent made of the same three. Of the answer only the
//! version number is read, to tell the user a newer one is out (update_notice.rs).
//! A failure is never shown: the HUD works the same with or without it.
//!
//! The day is counted on the wall clock, not by summing sleeps, so a PC that was
//! asleep for a day checks within a minute of waking up.

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, SystemTime};

const ENDPOINT: &str = "https://api.piftoworks.com/api/v1/updates/cocokey";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Wait after start-up, so the first request does not compete with loading the
/// keymap, and the window has time to say whether the setting is on.
pub const FIRST_DELAY: Duration = Duration::from_secs(10);
/// Once a day while the app runs.
pub const INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
/// After the server could not be reached (no network yet after waking up).
pub const RETRY: Duration = Duration::from_secs(15 * 60);
/// Longest sleep between two looks at the wall clock.
pub const TICK: Duration = Duration::from_secs(60);
/// Give up on a request after this long.
const TIMEOUT: Duration = Duration::from_secs(10);
/// Read no more of an answer than this; the version is near the start.
const BODY_MAX: u64 = 64 * 1024;

/// What the update server said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// No answer (no network, timed out): ask again soon.
    Unreached,
    /// An answer, with no newer version in it (204, an error status, or a
    /// version that is not newer).
    Current,
    /// A newer version than this one is out.
    Newer(String),
}

/// `MAJOR.MINOR.PATCH`, digits only. Anything else (a pre-release, a very long
/// text) is not a version the user is told about.
pub fn parse_version(v: &str) -> Option<(u32, u32, u32)> {
    fn part(p: Option<&str>) -> Option<u32> {
        let p = p?;
        if p.is_empty() || p.len() > 9 || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        p.parse().ok()
    }
    let mut it = v.split('.');
    let version = (part(it.next())?, part(it.next())?, part(it.next())?);
    it.next().is_none().then_some(version)
}

/// The version named in a 200 answer (`{"version": "0.2.0", ...}`), when it is
/// newer than `mine`.
pub fn newer_in(body: &str, mine: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    let v = value.get("version")?.as_str()?;
    (parse_version(v)? > parse_version(mine)?).then(|| v.to_string())
}

pub fn url(version: &str) -> String {
    format!("{ENDPOINT}/{}/{}/{version}", std::env::consts::OS, std::env::consts::ARCH)
}

/// The update server ignores User-Agents shorter than 20 characters, so the
/// default one of the HTTP library (`ureq/2.x`) would not be counted.
pub fn user_agent(version: &str) -> String {
    format!("CoCoKey/{version} (Windows; {})", std::env::consts::ARCH)
}

/// When to ask. `enabled` stays `None` until the window has said whether the
/// setting is on; nothing is sent before that.
pub struct Plan {
    next: SystemTime,
    enabled: Option<bool>,
}

impl Plan {
    pub fn new(start: SystemTime) -> Self {
        Self { next: start + FIRST_DELAY, enabled: None }
    }

    pub fn set_enabled(&mut self, on: bool) {
        self.enabled = Some(on);
    }

    /// True when a request should go out now.
    pub fn due(&mut self, now: SystemTime) -> bool {
        if self.enabled != Some(true) {
            return false;
        }
        if now >= self.next {
            return true;
        }
        // The clock was put back: do not wait longer than one interval.
        if self.next.duration_since(now).is_ok_and(|d| d > INTERVAL) {
            self.next = now + INTERVAL;
        }
        false
    }

    /// `reached`: the server answered (with any status). Otherwise try again soon.
    pub fn done(&mut self, now: SystemTime, reached: bool) {
        self.next = now + if reached { INTERVAL } else { RETRY };
    }

    /// How long to sleep before looking again. A change of the setting wakes
    /// the loop earlier.
    pub fn wait(&self, now: SystemTime) -> Duration {
        if self.enabled != Some(true) {
            return TICK;
        }
        self.next.duration_since(now).unwrap_or(Duration::ZERO).min(TICK)
    }
}

/// Sends one request.
pub trait Check {
    fn check(&self, url: &str, agent: &str) -> Answer;
}

pub struct Http;

impl Check for Http {
    fn check(&self, url: &str, agent: &str) -> Answer {
        use std::io::Read;
        let agent = ureq::AgentBuilder::new().timeout(TIMEOUT).user_agent(agent).build();
        match agent.get(url).call() {
            Ok(response) if response.status() == 200 => {
                let mut body = String::new();
                // A broken or cut answer still counts as an answer.
                let _ = response.into_reader().take(BODY_MAX).read_to_string(&mut body);
                newer_in(&body, VERSION).map_or(Answer::Current, Answer::Newer)
            }
            Ok(_) => Answer::Current,
            // An error status is still an answer; asking again soon would not change it.
            Err(ureq::Error::Status(..)) => Answer::Current,
            Err(ureq::Error::Transport(_)) => Answer::Unreached,
        }
    }
}

/// Where the loop waits: for a change of the setting, or until the time is up.
pub trait Wake {
    fn now(&self) -> SystemTime;
    /// `Ok(Some(on))` = the setting changed, `Ok(None)` = the time is up,
    /// `Err(())` = the app is closing.
    fn wait(&mut self, timeout: Duration) -> Result<Option<bool>, ()>;
}

pub struct Channel(pub Receiver<bool>);

impl Wake for Channel {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }
    fn wait(&mut self, timeout: Duration) -> Result<Option<bool>, ()> {
        match self.0.recv_timeout(timeout) {
            Ok(on) => Ok(Some(on)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(()),
        }
    }
}

/// `newer` hears of every answer that names a newer version (each day it is
/// out); telling the user only once is its job.
pub fn run(wake: &mut impl Wake, check: &impl Check, newer: &mut impl FnMut(&str)) {
    let mut plan = Plan::new(wake.now());
    let (url, agent) = (url(VERSION), user_agent(VERSION));
    loop {
        if plan.due(wake.now()) {
            let answer = check.check(&url, &agent);
            plan.done(wake.now(), answer != Answer::Unreached);
            if let Answer::Newer(version) = &answer {
                newer(version);
            }
        }
        match wake.wait(plan.wait(wake.now())) {
            Ok(Some(on)) => plan.set_enabled(on),
            Ok(None) => {}
            Err(()) => return,
        }
    }
}

/// Starts the loop on its own thread (never the keyboard's, so a slow network
/// cannot hold up the HUD). Send the setting through the returned channel.
/// `newer` runs on that thread.
pub fn spawn(mut newer: impl FnMut(&str) + Send + 'static) -> std::sync::mpsc::Sender<bool> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("update-check".into())
        .spawn(move || run(&mut Channel(rx), &Http, &mut newer))
        .ok();
    tx
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::io::{Read, Write};
    use std::rc::Rc;

    const H: Duration = Duration::from_secs(60 * 60);
    const T0: SystemTime = SystemTime::UNIX_EPOCH;

    #[derive(Clone, Copy)]
    enum Event {
        /// The settings menu switches "Check for updates".
        Switch(bool),
        /// The PC sleeps this long: the wall clock jumps, the loop does not run.
        Sleep(Duration),
    }
    use Event::{Sleep, Switch};

    /// A clock that only moves when the loop waits, and a script of things
    /// that happen at given times since start-up.
    struct FakeWake {
        now: Rc<Cell<SystemTime>>,
        end: SystemTime,
        script: Vec<(SystemTime, Event)>,
    }

    impl Wake for FakeWake {
        fn now(&self) -> SystemTime {
            self.now.get()
        }
        fn wait(&mut self, timeout: Duration) -> Result<Option<bool>, ()> {
            // A wait of zero right after a look would spin in the real program too.
            assert!(timeout > Duration::ZERO, "busy loop at {:?}", self.now.get());
            let until = self.now.get() + timeout;
            let mut answer = Ok(None);
            match self.script.first().copied() {
                Some((at, event)) if at <= until => {
                    self.script.remove(0);
                    self.now.set(at);
                    match event {
                        Switch(on) => answer = Ok(Some(on)),
                        Sleep(d) => self.now.set(at + d),
                    }
                }
                _ => self.now.set(until),
            }
            if self.now.get() > self.end {
                return Err(());
            }
            answer
        }
    }

    /// Records when requests go out; answers from a list (the last answer repeats).
    struct FakeCheck {
        now: Rc<Cell<SystemTime>>,
        at: RefCell<Vec<SystemTime>>,
        answers: Vec<Answer>,
    }

    impl Check for FakeCheck {
        fn check(&self, url: &str, agent: &str) -> Answer {
            assert_eq!(url, super::url(VERSION));
            assert_eq!(agent, user_agent(VERSION));
            let n = self.at.borrow().len();
            self.at.borrow_mut().push(self.now.get());
            self.answers.get(n).or(self.answers.last()).unwrap().clone()
        }
    }

    /// Runs the loop on the fake clock. Returns when the requests went out, and
    /// when the loop passed on a newer version (and which), as time since start-up.
    fn simulate_answers(
        script: Vec<(Duration, Event)>,
        end: Duration,
        answers: Vec<Answer>,
    ) -> (Vec<Duration>, Vec<(Duration, String)>) {
        let now = Rc::new(Cell::new(T0));
        let mut wake = FakeWake {
            now: now.clone(),
            end: T0 + end,
            script: script.into_iter().map(|(d, e)| (T0 + d, e)).collect(),
        };
        let check = FakeCheck { now: now.clone(), at: RefCell::new(Vec::new()), answers };
        let mut told = Vec::new();
        run(&mut wake, &check, &mut |v: &str| told.push((now.get().duration_since(T0).unwrap(), v.to_string())));
        let at = check.at.borrow().iter().map(|t| t.duration_since(T0).unwrap()).collect();
        (at, told)
    }

    /// `true` = the server answered (nothing newer), `false` = not reached.
    fn simulate(script: Vec<(Duration, Event)>, end: Duration, answers: Vec<bool>) -> Vec<Duration> {
        let answers = answers.into_iter().map(|a| if a { Answer::Current } else { Answer::Unreached }).collect();
        simulate_answers(script, end, answers).0
    }

    /// The window says "on" right after start-up.
    fn on_at_start() -> Vec<(Duration, Event)> {
        vec![(Duration::from_secs(1), Switch(true))]
    }

    #[test]
    fn asks_once_after_start_up_and_then_once_a_day() {
        let sent = simulate(on_at_start(), 72 * H + Duration::from_secs(30), vec![true]);
        assert_eq!(sent, vec![FIRST_DELAY, FIRST_DELAY + 24 * H, FIRST_DELAY + 48 * H, FIRST_DELAY + 72 * H]);
    }

    #[test]
    fn does_not_ask_before_the_first_delay() {
        // Lowering FIRST_DELAY makes the first request earlier than 10 s.
        let sent = simulate(on_at_start(), H, vec![true]);
        assert_eq!(sent.first(), Some(&Duration::from_secs(10)));
    }

    #[test]
    fn sends_nothing_while_the_setting_is_off_or_not_known() {
        assert!(simulate(vec![(Duration::from_secs(1), Switch(false))], 72 * H, vec![true]).is_empty());
        // The window never said anything (it failed to load): stay quiet.
        assert!(simulate(vec![], 72 * H, vec![true]).is_empty());
    }

    #[test]
    fn turning_it_off_stops_the_daily_requests() {
        let mut script = on_at_start();
        script.push((30 * H, Switch(false)));
        let sent = simulate(script, 96 * H, vec![true]);
        assert_eq!(sent, vec![FIRST_DELAY, FIRST_DELAY + 24 * H]);
    }

    #[test]
    fn turning_it_on_later_asks_at_once() {
        let sent = simulate(vec![(Duration::from_secs(1), Switch(false)), (5 * H, Switch(true))], 6 * H, vec![true]);
        assert_eq!(sent, vec![5 * H]);
    }

    #[test]
    fn a_pc_that_slept_for_a_day_asks_right_after_waking_up() {
        // Asleep from 2 h to 32 h: on waking, a day has passed on the wall clock
        // since the first request, so one goes out at once.
        let mut script = on_at_start();
        script.push((2 * H, Sleep(30 * H)));
        let sent = simulate(script, 33 * H, vec![true]);
        assert_eq!(sent, vec![FIRST_DELAY, 32 * H]);
    }

    #[test]
    fn a_short_sleep_does_not_add_a_request() {
        let mut script = on_at_start();
        script.push((2 * H, Sleep(8 * H)));
        let sent = simulate(script, 30 * H, vec![true]);
        assert_eq!(sent, vec![FIRST_DELAY, FIRST_DELAY + 24 * H]);
    }

    #[test]
    fn without_network_it_tries_again_every_15_minutes_not_every_minute() {
        // Lowering RETRY (or retrying on every tick) sends more than 5 in an hour.
        let sent = simulate(on_at_start(), FIRST_DELAY + H, vec![false]);
        let expected: Vec<Duration> = (0..5).map(|i| FIRST_DELAY + RETRY * i).collect();
        assert_eq!(sent, expected);
    }

    #[test]
    fn after_the_network_comes_back_it_waits_a_day() {
        let sent = simulate(on_at_start(), 30 * H, vec![false, true]);
        assert_eq!(sent, vec![FIRST_DELAY, FIRST_DELAY + RETRY, FIRST_DELAY + RETRY + 24 * H]);
    }

    #[test]
    fn a_clock_put_back_does_not_stop_the_daily_request() {
        let mut plan = Plan::new(T0);
        plan.set_enabled(true);
        let start = T0 + 100 * 24 * H;
        assert!(plan.due(start));
        plan.done(start, true);
        // Put back by 30 days.
        let back = start - 30 * 24 * H;
        assert!(!plan.due(back));
        assert!(!plan.due(back + 23 * H));
        assert!(plan.due(back + 24 * H), "waited for the old date instead of one day");
    }

    #[test]
    fn the_loop_never_sleeps_longer_than_a_minute() {
        // After the PC wakes up, the loop may still sleep this long before it
        // looks at the clock again.
        assert!(TICK <= Duration::from_secs(60), "{TICK:?}");
        let mut plan = Plan::new(T0);
        assert_eq!(plan.wait(T0), TICK);
        plan.set_enabled(true);
        assert_eq!(plan.wait(T0), FIRST_DELAY);
        plan.done(T0, true);
        assert_eq!(plan.wait(T0), TICK);
    }

    #[test]
    fn address_and_user_agent() {
        assert_eq!(url("1.2.3"), "https://api.piftoworks.com/api/v1/updates/cocokey/windows/x86_64/1.2.3");
        let ua = user_agent(VERSION);
        assert_eq!(ua, format!("CoCoKey/{VERSION} (Windows; x86_64)"));
        // The server drops User-Agents under 20 characters, and those that look
        // like a robot or a command-line tool (licensing-server downloads.ts).
        assert!(ua.chars().count() >= 20, "{ua}");
        let lower = ua.to_lowercase();
        for word in ["bot", "crawler", "spider", "curl/", "wget/", "python", "java/", "okhttp", "headless", "(+http", "pifto-verify"] {
            assert!(!lower.contains(word), "{ua} contains {word}");
        }
    }

    #[test]
    fn sends_the_version_of_the_installer() {
        let conf: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(conf["version"], VERSION, "tauri.conf.json and Cargo.toml disagree on the version");
        let pkg: serde_json::Value = serde_json::from_str(include_str!("../../package.json")).unwrap();
        assert_eq!(pkg["version"], VERSION, "package.json and Cargo.toml disagree on the version");
    }

    #[test]
    fn a_newer_version_is_passed_on_each_day_it_is_named() {
        let newer = Answer::Newer("0.2.0".into());
        let (sent, told) = simulate_answers(on_at_start(), 48 * H + Duration::from_secs(30), vec![newer]);
        assert_eq!(sent.len(), 3);
        // Telling the user once is the notice's job; the loop passes on every answer.
        let at: Vec<Duration> = told.iter().map(|(d, _)| *d).collect();
        assert_eq!(at, sent);
        assert!(told.iter().all(|(_, v)| v == "0.2.0"));
    }

    #[test]
    fn nothing_is_passed_on_without_a_newer_version() {
        let (sent, told) =
            simulate_answers(on_at_start(), 30 * H, vec![Answer::Unreached, Answer::Current, Answer::Current]);
        assert_eq!(sent, vec![FIRST_DELAY, FIRST_DELAY + RETRY, FIRST_DELAY + RETRY + 24 * H]);
        assert!(told.is_empty(), "{told:?}");
    }

    #[test]
    fn a_newer_version_counts_as_an_answer() {
        // Treating it as "not reached" would ask again every 15 minutes.
        let (sent, _) = simulate_answers(on_at_start(), 2 * H, vec![Answer::Newer("0.2.0".into())]);
        assert_eq!(sent, vec![FIRST_DELAY]);
    }

    #[test]
    fn only_a_plain_newer_version_is_taken_from_the_answer() {
        let body = |v: &str| format!(r#"{{"version":"{v}","pub_date":"2026-12-12T00:00:00Z","platforms":{{}}}}"#);
        assert_eq!(newer_in(&body("0.2.0"), "0.1.0"), Some("0.2.0".into()));
        assert_eq!(newer_in(&body("1.0.0"), "0.9.9"), Some("1.0.0".into()));
        // Numbers, not text: 0.10.0 is newer than 0.9.0.
        assert_eq!(newer_in(&body("0.10.0"), "0.9.0"), Some("0.10.0".into()));
        for same_or_older in ["0.1.0", "0.0.9"] {
            assert_eq!(newer_in(&body(same_or_older), "0.1.0"), None, "{same_or_older}");
        }
        for odd in ["0.2", "0.2.0.1", "0.2.0-beta", "v0.2.0", " 0.2.0", "0.2.x", "1234567890.0.0", "", "<b>9.9.9</b>"] {
            assert_eq!(newer_in(&body(odd), "0.1.0"), None, "{odd:?}");
        }
        for broken in ["", "{}", "[]", "not json", r#"{"version":2}"#, r#"{"version":null}"#] {
            assert_eq!(newer_in(broken, "0.1.0"), None, "{broken:?}");
        }
    }

    /// A one-shot HTTP server on 127.0.0.1 that answers with `status` and
    /// returns the request it received.
    fn serve_once(status: &'static str) -> (String, std::thread::JoinHandle<String>) {
        serve_once_with(status, "")
    }

    fn serve_once_with(status: &'static str, body: &'static str) -> (String, std::thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 1024];
            while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = s.read(&mut chunk).unwrap();
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            let _ = s.write_all(
                format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes(),
            );
            String::from_utf8_lossy(&buf).into_owned()
        });
        (format!("http://{addr}/api/v1/updates/cocokey/windows/x86_64/{VERSION}"), handle)
    }

    #[test]
    fn the_request_carries_only_the_address_and_the_user_agent() {
        let (url, server) = serve_once("204 No Content");
        assert_eq!(Http.check(&url, &user_agent(VERSION)), Answer::Current);
        let request = server.join().unwrap();
        let mut lines = request.lines();
        assert_eq!(lines.next(), Some(format!("GET /api/v1/updates/cocokey/windows/x86_64/{VERSION} HTTP/1.1").as_str()));
        let headers: Vec<(String, String)> = lines
            .take_while(|l| !l.is_empty())
            .map(|l| {
                let (name, value) = l.split_once(':').unwrap();
                (name.to_ascii_lowercase(), value.trim().to_string())
            })
            .collect();
        assert!(headers.contains(&("user-agent".into(), user_agent(VERSION))), "{request}");
        for (name, _) in &headers {
            assert!(["host", "user-agent", "accept", "accept-encoding"].contains(&name.as_str()), "unexpected header {name}: {request}");
        }
    }

    #[test]
    fn an_error_status_counts_as_an_answer() {
        let (url, server) = serve_once("404 Not Found");
        assert_eq!(Http.check(&url, &user_agent(VERSION)), Answer::Current);
        server.join().unwrap();
    }

    #[test]
    fn no_server_is_a_failure_to_try_again() {
        // Bind and drop: nothing listens on this port any more.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        assert_eq!(Http.check(&format!("http://127.0.0.1:{port}/x"), &user_agent(VERSION)), Answer::Unreached);
    }

    #[test]
    fn a_200_answer_with_a_newer_version_is_read() {
        // The shape the server sends for Capture Core (a Tauri update manifest);
        // only "version" is read.
        let (url, server) = serve_once_with(
            "200 OK",
            r#"{"version":"99.0.0","pub_date":"2026-12-12T00:00:00.000Z","platforms":{"windows-x86_64":{"signature":"x","url":"https://example.invalid/setup.exe"}}}"#,
        );
        assert_eq!(Http.check(&url, &user_agent(VERSION)), Answer::Newer("99.0.0".into()));
        server.join().unwrap();
        // The smallest answer the server could send for CoCoKey.
        let (url, server) = serve_once_with("200 OK", r#"{"version":"99.0.0"}"#);
        assert_eq!(Http.check(&url, &user_agent(VERSION)), Answer::Newer("99.0.0".into()));
        server.join().unwrap();
    }

    #[test]
    fn a_200_answer_without_a_newer_version_is_current() {
        let current: &'static str = format!(r#"{{"version":"{VERSION}"}}"#).leak();
        for body in [current, r#"{"version":"0.0.1"}"#, "not json", ""] {
            let (url, server) = serve_once_with("200 OK", body);
            assert_eq!(Http.check(&url, &user_agent(VERSION)), Answer::Current, "{body:?}");
            server.join().unwrap();
        }
        // A version in an error answer is not read.
        let (url, server) = serve_once_with("500 Internal Server Error", r#"{"version":"99.0.0"}"#);
        assert_eq!(Http.check(&url, &user_agent(VERSION)), Answer::Current);
        server.join().unwrap();
    }

    #[test]
    fn the_check_runs_on_its_own_thread_and_the_window_switches_it() {
        let lib: String = include_str!("lib.rs").split_whitespace().collect();
        assert!(
            lib.contains("update_check:Mutex::new(update_check::spawn(move|version|tell_update(&notice_app,version))),"),
            "the loop is not started"
        );
        assert!(lib.contains("fnset_update_check(app:AppHandle,enabled:bool){"), "no command for the setting");
        assert!(lib.contains("app.state::<AppState>().update_check.lock().unwrap().send(enabled);"), "the setting does not reach the loop");
        let handlers = lib.split("generate_handler![").nth(1).unwrap().split(']').next().unwrap();
        assert!(handlers.split(',').any(|h| h == "set_update_check"), "command not registered");
    }
}
