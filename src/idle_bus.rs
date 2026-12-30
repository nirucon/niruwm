//! `org.freedesktop.ScreenSaver` on the session bus, for NIRUIDLE.
//!
//! Browsers (Chromium, Helium, Firefox), mpv, VLC and video call clients ask
//! the desktop not to start the screensaver while they play a video or hold a
//! call. They do that over D-Bus: `Inhibit(application, reason)` returns a
//! cookie and `UnInhibit(cookie)` ends the request. NIRUIDLE owns the name
//! when nobody else does and keeps a table of the requests; while it is not
//! empty the idle ladder (screensaver, lock, display off) is paused, like
//! `niructl idle on`.
//!
//! One request can be ignored (`niructl idle ignore COOKIE`, the bar's
//! *Ignore*): it stays in the table, shown as ignored, but no longer holds
//! the ladder, until the program ends it (`UnInhibit`, or it leaves the
//! bus). Ignoring is per cookie: the same program's next request counts
//! again. The call is `IgnoreInhibit(u cookie) -> (b found)` on NIRUX's own
//! interface `org.nirux.Idle`, at the same paths.
//!
//! A program that crashes never calls `UnInhibit`. Every request remembers
//! the caller's unique bus name, and the bus says when that name goes away
//! (`NameOwnerChanged`), so a crashed program's requests end with it.
//!
//! The client is `nirudbus`, a small, synchronous D-Bus client (one Unix
//! socket, EXTERNAL authentication, no runtime). The service runs on
//! its own thread that sleeps in a blocking read, so it costs no CPU while
//! nothing happens and adds no dependency to the static binaries. When there
//! is no session bus the thread says so once and ends; NIRUIDLE then works
//! exactly as before.

use std::sync::{Arc, Mutex};

pub const SERVICE: &str = "org.freedesktop.ScreenSaver";
const INTERFACE: &str = "org.freedesktop.ScreenSaver";
/// NIRUX's own methods beside the standard ones (ignoring one request).
pub const NIRUX_INTERFACE: &str = "org.nirux.Idle";
const PATHS: [&str; 2] = ["/org/freedesktop/ScreenSaver", "/ScreenSaver"];

/// At most this many requests in all, and per caller. Real programs hold one
/// or two; the limit only keeps a misbehaving client from growing the table.
const MAX_TOTAL: usize = 256;
const MAX_PER_OWNER: usize = 16;
/// Longest application name or reason kept (characters).
const MAX_TEXT: usize = 80;

/// One request to keep the screen awake.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inhibitor {
    pub cookie: u32,
    /// The caller's unique bus name (`:1.42`).
    pub owner: String,
    pub app: String,
    pub reason: String,
    /// Ignored by the user: listed, but it does not hold the ladder.
    pub ignored: bool,
}

/// The current requests, by cookie and by owner.
#[derive(Debug, Default)]
pub struct Inhibitors {
    next: u32,
    list: Vec<Inhibitor>,
}

/// Printable, single-line, bounded text for the log and the root property.
pub fn clean_text(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_TEXT)
        .collect();
    cleaned.trim().to_string()
}

impl Inhibitors {
    /// Add a request and return its cookie (never 0).
    pub fn add(&mut self, owner: &str, app: &str, reason: &str) -> Result<u32, &'static str> {
        if self.list.len() >= MAX_TOTAL {
            return Err("too many inhibitors");
        }
        if self.list.iter().filter(|i| i.owner == owner).count() >= MAX_PER_OWNER {
            return Err("too many inhibitors from this connection");
        }
        let mut cookie = self.next;
        loop {
            cookie = cookie.wrapping_add(1);
            if cookie != 0 && !self.list.iter().any(|i| i.cookie == cookie) {
                break;
            }
        }
        self.next = cookie;
        let app = clean_text(app);
        self.list.push(Inhibitor {
            cookie,
            owner: owner.to_string(),
            app: if app.is_empty() {
                owner.to_string()
            } else {
                app
            },
            reason: clean_text(reason),
            ignored: false,
        });
        Ok(cookie)
    }

    /// Stop counting one request until its program ends it. Anyone in the
    /// session may ask (it only lets the screen sleep). The request found,
    /// or None for an unknown cookie.
    pub fn ignore(&mut self, cookie: u32) -> Option<Inhibitor> {
        let found = self.list.iter_mut().find(|i| i.cookie == cookie)?;
        found.ignored = true;
        Some(found.clone())
    }

    /// Requests that hold the ladder (not ignored).
    pub fn active(&self) -> usize {
        self.list.iter().filter(|i| !i.ignored).count()
    }

    /// One `cookie<TAB>on|ignored<TAB>app<TAB>reason` line per request,
    /// for `_NIRUIDLE_HOLDERS`.
    pub fn detail(&self) -> Vec<String> {
        self.list
            .iter()
            .map(|i| {
                format!(
                    "{}\t{}\t{}\t{}",
                    i.cookie,
                    if i.ignored { "ignored" } else { "on" },
                    i.app,
                    i.reason
                )
            })
            .collect()
    }

    /// End a request. Only the connection that made it can end it, so one
    /// program cannot cancel another's by guessing a cookie.
    pub fn remove(&mut self, cookie: u32, owner: &str) -> Option<Inhibitor> {
        let at = self
            .list
            .iter()
            .position(|i| i.cookie == cookie && i.owner == owner)?;
        Some(self.list.remove(at))
    }

    /// Every request of a connection that left the bus.
    pub fn drop_owner(&mut self, owner: &str) -> Vec<Inhibitor> {
        let (gone, kept) = std::mem::take(&mut self.list)
            .into_iter()
            .partition(|i| i.owner == owner);
        self.list = kept;
        gone
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.list.len()
    }

    /// One `app<TAB>reason` line per request that holds the ladder, for
    /// `_NIRUIDLE_APP_INHIBIT` (an ignored one is left out).
    pub fn summary(&self) -> String {
        self.list
            .iter()
            .filter(|i| !i.ignored)
            .map(|i| format!("{}\t{}", i.app, i.reason))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// What the bus thread and the idle loop share.
#[derive(Debug, Default)]
pub struct Shared {
    pub inhibitors: Inhibitors,
    /// Bumped on every change of `inhibitors`.
    pub generation: u64,
    /// Whether the screensaver or the lock is up (`GetActive`).
    pub saver_active: bool,
    /// Set by `SimulateUserActivity`; the idle loop resets the idle clock.
    pub activity: bool,
    /// Whether this process owns the service name.
    pub owned: bool,
    /// Written to (one byte) on every change the idle loop should look at
    /// at once; the loop sleeps in poll(2) on the other end of the pipe.
    pub wake: Option<std::os::fd::RawFd>,
}

impl Shared {
    /// The inhibitor table changed.
    pub fn changed(&mut self) {
        self.generation += 1;
        self.poke();
    }

    /// Wake the idle loop, if it gave us a pipe.
    pub fn poke(&self) {
        if let Some(fd) = self.wake {
            let byte = 1u8;
            // SAFETY: a one-byte write from a local; a full pipe is fine
            // (the loop wakes anyway) and errors change nothing.
            unsafe { libc::write(fd, (&byte as *const u8).cast(), 1) };
        }
    }
}

pub type Handle = Arc<Mutex<Shared>>;

/// Start the service on its own thread. Returns at once; problems are
/// logged, and without a session bus nothing else happens.
///
/// One service per process: a second call (a restarted idle ladder inside
/// NIRU-SESSIOND, or `honor_app_inhibit` turned off and on again) gets the
/// running one, which still owns the bus name, instead of a second thread
/// that would find the name taken.
pub fn start() -> Handle {
    static RUNNING: std::sync::OnceLock<Handle> = std::sync::OnceLock::new();
    let mut fresh = false;
    let shared = RUNNING
        .get_or_init(|| {
            fresh = true;
            Arc::default()
        })
        .clone();
    if !fresh {
        return shared;
    }
    let thread_shared = Arc::clone(&shared);
    let started = std::thread::Builder::new()
        .name("screensaver-bus".into())
        .spawn(move || {
            if let Err(e) = serve(&thread_shared) {
                eprintln!("niruidle: app inhibit service stopped: {e}");
            }
            let mut s = lock(&thread_shared);
            s.owned = false;
            if !s.inhibitors.is_empty() {
                s.inhibitors = Inhibitors::default();
                s.changed();
            }
        });
    if let Err(e) = started {
        eprintln!("niruidle: cannot start the app inhibit service: {e}");
    }
    shared
}

/// The lock, also after a panic on the other thread (the data stays valid:
/// every change is a single assignment or Vec operation).
pub fn lock(shared: &Handle) -> std::sync::MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

// ── The connection ─────────────────────────────────────────────────────────
//
// The client itself is the `nirudbus` crate (promoted from this file).

use nirudbus::{Connection, Message, Value, ERROR, METHOD_CALL, SIGNAL};

const BUS: &str = nirudbus::BUS_NAME;

fn first_string(m: &Message) -> Option<String> {
    m.str(0).map(str::to_string)
}

/// The program behind a unique bus name, for the log.
fn describe_owner(bus: &mut Connection, owner: &str) -> nirudbus::Result<String> {
    let pid = bus.call_bus("GetConnectionUnixProcessID", vec![Value::from(owner)])?;
    Ok(match pid.u32(0) {
        Some(pid) => {
            let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
            format!("{owner}, {} pid {pid}", comm.trim())
        }
        None => owner.to_string(),
    })
}

/// Ask for the name without taking it from another owner and without
/// queueing for it. Returns whether this connection is now the owner.
/// Whatever arrives before the reply is kept and handled next, so no caller
/// is left without an answer.
fn request_name(bus: &mut Connection) -> nirudbus::Result<bool> {
    const DO_NOT_QUEUE: u32 = 4;
    // 1: primary owner; 4: already the owner.
    Ok(matches!(bus.request_name(SERVICE, DO_NOT_QUEUE)?, 1 | 4))
}

fn serve(shared: &Handle) -> std::io::Result<()> {
    if nirudbus::session_address().is_none() {
        eprintln!("niruidle: no session bus; app inhibit requests are not available");
        return Ok(());
    }
    let mut bus = Connection::session()
        .map_err(|e| std::io::Error::other(format!("cannot connect to the session bus: {e}")))?;
    // Every connection that leaves the bus, so a crashed program's requests
    // end with it; the bus filters, so nothing else wakes this thread.
    bus.add_match(
        "type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',member='NameOwnerChanged'",
    )?;
    if request_name(&mut bus)? {
        lock(shared).owned = true;
        eprintln!("niruidle: owns {SERVICE}; programs can ask the screensaver to wait");
    } else {
        let owner = bus.call_bus("GetNameOwner", vec![Value::from(SERVICE)]);
        let who = match owner.ok().as_ref().and_then(first_string) {
            Some(unique) => describe_owner(&mut bus, &unique)?,
            None => "another program".into(),
        };
        eprintln!(
            "niruidle: {SERVICE} is owned by {who}; app inhibit requests go there, not to niruidle"
        );
    }
    loop {
        let m = bus.receive()?;
        handle(&mut bus, shared, m)?;
    }
}

fn handle(bus: &mut Connection, shared: &Handle, m: Message) -> std::io::Result<()> {
    match m.kind {
        SIGNAL => {
            if m.member.as_deref() == Some("NameOwnerChanged") && m.sender.as_deref() == Some(BUS) {
                if let (Some(name), Some(_old), Some(new)) = (m.str(0), m.str(1), m.str(2)) {
                    let (name, new) = (name.to_string(), new.to_string());
                    if new.is_empty() && name.starts_with(':') {
                        let gone = {
                            let mut s = lock(shared);
                            let gone = s.inhibitors.drop_owner(&name);
                            if !gone.is_empty() {
                                s.changed();
                            }
                            gone
                        };
                        for i in gone {
                            eprintln!("niruidle: app inhibit off: {} (the program left)", i.app);
                        }
                    } else if new.is_empty() && name == SERVICE && !lock(shared).owned {
                        // The other owner left: take the name now.
                        if request_name(bus)? {
                            lock(shared).owned = true;
                            eprintln!("niruidle: {SERVICE} was released; niruidle owns it now");
                        }
                    }
                }
            } else if m.member.as_deref() == Some("NameLost") {
                if let Some(name) = first_string(&m) {
                    if name == SERVICE {
                        lock(shared).owned = false;
                        eprintln!("niruidle: lost {SERVICE}");
                    }
                }
            }
            Ok(())
        }
        METHOD_CALL => method_call(bus, shared, &m),
        _ => Ok(()),
    }
}

const INTROSPECT: &str = r#"<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
<node>
  <interface name="org.freedesktop.ScreenSaver">
    <method name="Inhibit"><arg name="application_name" type="s" direction="in"/><arg name="reason_for_inhibit" type="s" direction="in"/><arg name="cookie" type="u" direction="out"/></method>
    <method name="UnInhibit"><arg name="cookie" type="u" direction="in"/></method>
    <method name="GetActive"><arg type="b" direction="out"/></method>
    <method name="SimulateUserActivity"/>
  </interface>
  <interface name="org.nirux.Idle">
    <method name="IgnoreInhibit"><arg name="cookie" type="u" direction="in"/><arg name="found" type="b" direction="out"/></method>
  </interface>
  <interface name="org.freedesktop.DBus.Introspectable">
    <method name="Introspect"><arg name="data" type="s" direction="out"/></method>
  </interface>
  <interface name="org.freedesktop.DBus.Peer">
    <method name="Ping"/>
  </interface>
</node>
"#;

/// What a method call asks for, decided without the connection so it can be
/// tested on its own.
#[derive(Debug, PartialEq)]
pub enum Reply {
    Values(Vec<Value>),
    Error(&'static str, String),
}

/// Answer one method call against the shared state.
pub fn answer(shared: &Handle, m: &Message) -> Reply {
    let sender = m.sender.clone().unwrap_or_default();
    let member = m.member.as_deref().unwrap_or("");
    let interface = m.interface.as_deref();
    let path = m.path.as_deref().unwrap_or("");
    match (interface, member) {
        (Some("org.freedesktop.DBus.Peer"), "Ping") => return Reply::Values(vec![]),
        (Some("org.freedesktop.DBus.Introspectable"), "Introspect") => {
            let xml = if PATHS.contains(&path) {
                INTROSPECT.to_string()
            } else if path == "/" {
                "<node><node name=\"ScreenSaver\"/><node name=\"org\"/></node>".into()
            } else if path == "/org" {
                "<node><node name=\"freedesktop\"/></node>".into()
            } else if path == "/org/freedesktop" {
                "<node><node name=\"ScreenSaver\"/></node>".into()
            } else {
                "<node/>".into()
            };
            return Reply::Values(vec![Value::Str(xml)]);
        }
        _ => {}
    }
    if PATHS.contains(&path) && interface == Some(NIRUX_INTERFACE) && member == "IgnoreInhibit" {
        let Some(cookie) = m.get(0).and_then(|v| match v {
            Value::U32(c) => Some(*c),
            _ => None,
        }) else {
            return Reply::Error(
                "org.freedesktop.DBus.Error.InvalidArgs",
                "IgnoreInhibit takes a cookie".into(),
            );
        };
        let found = {
            let mut s = lock(shared);
            let found = s.inhibitors.ignore(cookie);
            if found.is_some() {
                s.changed();
            }
            found
        };
        if let Some(i) = &found {
            eprintln!(
                "niruidle: app inhibit ignored until it ends: {} ({}), asked by {sender}",
                i.app, i.reason
            );
        }
        return Reply::Values(vec![Value::Bool(found.is_some())]);
    }
    if !PATHS.contains(&path) || interface.is_some_and(|i| i != INTERFACE) {
        return Reply::Error(
            "org.freedesktop.DBus.Error.UnknownMethod",
            format!("no method {member} at {path}"),
        );
    }
    match member {
        "Inhibit" => {
            let (Some(app), Some(reason)) = (m.str(0), m.str(1)) else {
                return Reply::Error(
                    "org.freedesktop.DBus.Error.InvalidArgs",
                    "Inhibit takes (application, reason)".into(),
                );
            };
            let mut s = lock(shared);
            match s.inhibitors.add(&sender, app, reason) {
                Ok(cookie) => {
                    s.changed();
                    let i = s.inhibitors.list.last().cloned();
                    drop(s);
                    if let Some(i) = i {
                        eprintln!("niruidle: app inhibit on: {} ({})", i.app, i.reason);
                    }
                    Reply::Values(vec![Value::U32(cookie)])
                }
                Err(e) => Reply::Error("org.freedesktop.DBus.Error.LimitsExceeded", e.into()),
            }
        }
        "UnInhibit" => {
            let Some(cookie) = m.get(0).and_then(|v| match v {
                Value::U32(c) => Some(*c),
                _ => None,
            }) else {
                return Reply::Error(
                    "org.freedesktop.DBus.Error.InvalidArgs",
                    "UnInhibit takes a cookie".into(),
                );
            };
            let removed = {
                let mut s = lock(shared);
                let removed = s.inhibitors.remove(cookie, &sender);
                if removed.is_some() {
                    s.changed();
                }
                removed
            };
            if let Some(i) = removed {
                eprintln!("niruidle: app inhibit off: {}", i.app);
            }
            // An unknown cookie is not an error: the request is gone either way.
            Reply::Values(vec![])
        }
        "GetActive" => {
            let active = lock(shared).saver_active;
            Reply::Values(vec![Value::Bool(active)])
        }
        "SimulateUserActivity" => {
            let mut s = lock(shared);
            s.activity = true;
            s.poke();
            drop(s);
            Reply::Values(vec![])
        }
        _ => Reply::Error(
            "org.freedesktop.DBus.Error.UnknownMethod",
            format!("{INTERFACE} has no method {member}"),
        ),
    }
}

fn method_call(bus: &mut Connection, shared: &Handle, m: &Message) -> std::io::Result<()> {
    let reply = answer(shared, m);
    if m.no_reply() || m.sender.is_none() {
        return Ok(());
    }
    let out = match reply {
        Reply::Values(values) => Message::method_return(m).args(values),
        Reply::Error(name, text) => Message::error(m, name, &text),
    };
    debug_assert!(out.kind != ERROR || out.error_name.is_some());
    bus.send(out)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookies_are_unique_nonzero_and_owned() {
        let mut t = Inhibitors::default();
        let a = t.add(":1.10", "Helium", "Playing video").unwrap();
        let b = t.add(":1.11", "mpv", "video").unwrap();
        assert_ne!(a, 0);
        assert_ne!(a, b);
        assert_eq!(t.len(), 2);
        // Another connection cannot end someone else's request.
        assert!(t.remove(a, ":1.11").is_none());
        assert_eq!(t.remove(a, ":1.10").unwrap().app, "Helium");
        assert!(t.remove(a, ":1.10").is_none(), "a cookie ends once");
        assert_eq!(t.len(), 1);
    }

    #[test]
    fn a_crashed_program_takes_its_requests_with_it() {
        let mut t = Inhibitors::default();
        t.add(":1.10", "Helium", "call").unwrap();
        t.add(":1.10", "Helium", "video").unwrap();
        t.add(":1.12", "vlc", "playing").unwrap();
        let gone = t.drop_owner(":1.10");
        assert_eq!(gone.len(), 2);
        assert_eq!(t.len(), 1);
        assert_eq!(t.summary(), "vlc\tplaying");
        assert!(t.drop_owner(":1.99").is_empty());
        t.drop_owner(":1.12");
        assert!(t.is_empty());
    }

    #[test]
    fn the_table_is_bounded_and_texts_are_clean() {
        let mut t = Inhibitors::default();
        for _ in 0..MAX_PER_OWNER {
            t.add(":1.5", "app", "r").unwrap();
        }
        assert!(t.add(":1.5", "app", "r").is_err());
        assert!(t.add(":1.6", "app", "r").is_ok());
        let long = "x".repeat(500);
        t.add(":1.7", &format!("bad\napp\t{long}"), "").unwrap();
        let last = t.list.last().unwrap();
        assert!(!last.app.contains('\n') && !last.app.contains('\t'));
        assert_eq!(last.app.chars().count(), MAX_TEXT);
        // A blank name falls back to the bus name.
        t.add(":1.8", "  ", "").unwrap();
        assert_eq!(t.list.last().unwrap().app, ":1.8");
    }

    #[test]
    fn an_ignored_request_is_listed_but_holds_nothing_and_ends_as_usual() {
        let mut t = Inhibitors::default();
        let video = t.add(":1.10", "Helium", "Video Wake Lock").unwrap();
        t.add(":1.11", "mpv", "video").unwrap();
        assert_eq!(t.active(), 2);
        assert_eq!(t.ignore(video).unwrap().app, "Helium");
        assert!(t.ignore(9999).is_none(), "an unknown cookie");
        assert_eq!(t.active(), 1);
        assert_eq!(t.len(), 2, "still listed");
        assert_eq!(t.summary(), "mpv\tvideo", "the ladder's list leaves it out");
        assert_eq!(
            t.detail(),
            vec![
                format!("{video}\tignored\tHelium\tVideo Wake Lock"),
                "2\ton\tmpv\tvideo".to_string(),
            ]
        );
        // The program's next request counts again: ignoring is per cookie.
        let next = t.add(":1.10", "Helium", "Video Wake Lock").unwrap();
        assert_ne!(next, video);
        assert_eq!(t.active(), 2);
        // UnInhibit and leaving the bus end an ignored request as usual.
        assert!(t.remove(video, ":1.10").unwrap().ignored);
        t.drop_owner(":1.10");
        assert_eq!(t.active(), 1);
    }

    #[test]
    fn ignore_inhibit_through_the_service() {
        let shared: Handle = Arc::default();
        let Reply::Values(values) = answer(
            &shared,
            &call(
                ":1.20",
                "/org/freedesktop/ScreenSaver",
                "Inhibit",
                &[
                    Value::Str("Helium".into()),
                    Value::Str("Video Wake Lock".into()),
                ],
            ),
        ) else {
            panic!("a cookie")
        };
        let [Value::U32(cookie)] = values.as_slice() else {
            panic!("one cookie")
        };
        let ignore = |path: &str, cookie: u32, sender: &str| {
            let built = Message::method_call(SERVICE, path, NIRUX_INTERFACE, "IgnoreInhibit")
                .args(vec![Value::U32(cookie)]);
            let mut m = Message::decode(&built.encode(9)).unwrap();
            m.sender = Some(sender.to_string());
            answer(&shared, &m)
        };
        // Anyone in the session may ask; an unknown cookie says false.
        assert_eq!(
            ignore("/ScreenSaver", cookie + 7, ":1.30"),
            Reply::Values(vec![Value::Bool(false)])
        );
        assert_eq!(lock(&shared).generation, 1);
        assert_eq!(
            ignore("/org/freedesktop/ScreenSaver", *cookie, ":1.30"),
            Reply::Values(vec![Value::Bool(true)])
        );
        assert_eq!(lock(&shared).generation, 2, "the loop looks again");
        assert_eq!(lock(&shared).inhibitors.active(), 0);
        assert!(matches!(
            ignore("/elsewhere", *cookie, ":1.30"),
            Reply::Error("org.freedesktop.DBus.Error.UnknownMethod", _)
        ));
    }

    #[test]
    fn the_cookie_counter_skips_zero_and_taken_cookies() {
        let mut t = Inhibitors {
            next: u32::MAX - 1,
            list: Vec::new(),
        };
        assert_eq!(t.add(":1.1", "a", "").unwrap(), u32::MAX);
        assert_eq!(t.add(":1.1", "b", "").unwrap(), 1);
        t.next = 0;
        assert_eq!(t.add(":1.1", "c", "").unwrap(), 2, "1 is still in use");
    }

    fn call(sender: &str, path: &str, member: &str, args: &[Value]) -> Message {
        let built = Message::method_call(SERVICE, path, INTERFACE, member).args(args.to_vec());
        let mut m = Message::decode(&built.encode(7)).expect("a built message parses");
        // The bus adds the sender.
        m.sender = Some(sender.to_string());
        m
    }

    #[test]
    fn inhibit_and_uninhibit_through_the_service() {
        let shared: Handle = Arc::default();
        let reply = answer(
            &shared,
            &call(
                ":1.20",
                "/org/freedesktop/ScreenSaver",
                "Inhibit",
                &[
                    Value::Str("Helium".into()),
                    Value::Str("Playing video".into()),
                ],
            ),
        );
        let Reply::Values(values) = reply else {
            panic!("Inhibit must return a cookie: {reply:?}")
        };
        let [Value::U32(cookie)] = values.as_slice() else {
            panic!("one cookie")
        };
        assert_eq!(lock(&shared).inhibitors.len(), 1);
        assert_eq!(lock(&shared).generation, 1);
        // The KDE path works too, and a stranger's UnInhibit changes nothing.
        answer(
            &shared,
            &call(":1.21", "/ScreenSaver", "UnInhibit", &[Value::U32(*cookie)]),
        );
        assert_eq!(lock(&shared).inhibitors.len(), 1);
        answer(
            &shared,
            &call(":1.20", "/ScreenSaver", "UnInhibit", &[Value::U32(*cookie)]),
        );
        assert!(lock(&shared).inhibitors.is_empty());
        assert_eq!(lock(&shared).generation, 2);
    }

    #[test]
    fn get_active_simulate_activity_and_unknown_methods() {
        let shared: Handle = Arc::default();
        lock(&shared).saver_active = true;
        assert_eq!(
            answer(
                &shared,
                &call(":1.3", "/org/freedesktop/ScreenSaver", "GetActive", &[])
            ),
            Reply::Values(vec![Value::Bool(true)])
        );
        answer(
            &shared,
            &call(":1.3", "/ScreenSaver", "SimulateUserActivity", &[]),
        );
        assert!(lock(&shared).activity);
        assert!(matches!(
            answer(&shared, &call(":1.3", "/ScreenSaver", "Lock", &[])),
            Reply::Error("org.freedesktop.DBus.Error.UnknownMethod", _)
        ));
        assert!(matches!(
            answer(&shared, &call(":1.3", "/elsewhere", "Inhibit", &[])),
            Reply::Error(..)
        ));
        assert!(matches!(
            answer(&shared, &call(":1.3", "/ScreenSaver", "Inhibit", &[])),
            Reply::Error("org.freedesktop.DBus.Error.InvalidArgs", _)
        ));
    }
}
