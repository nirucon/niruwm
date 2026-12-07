//! `niructl subscribe --json`: the desktop's events as line-delimited JSON,
//! for scripts and status bars (NIRUWM 0.41).
//!
//! Nothing here polls. The stream is built from the root window
//! properties NIRUWM and the session already publish, read when the X
//! server says one changed (PropertyNotify), and from the title properties
//! of the windows in `_NET_CLIENT_LIST`. Between events the process sleeps
//! in one blocking read and costs nothing; the window manager does no work
//! for it at all.
//!
//! The stream starts with the current state (one `workspace`, `focus`,
//! `layout`, `mode`, `monitor`, `lock`, `studio`, `frugal` and `present`
//! event), then one line per change. Every line is one JSON object with an
//! `event` field. See `docs/REFERENCE.md` for the fields.

use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use x11rb::{
    connection::Connection,
    protocol::{xproto::*, Event},
    rust_connection::RustConnection,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// The event names, for `niructl subscribe EVENT...` and the documentation.
pub const EVENTS: &[&str] = &[
    "workspace",
    "focus",
    "window",
    "monitor",
    "mode",
    "layout",
    "lock",
    "studio",
    "frugal",
    "present",
];

pub const USAGE: &str = "Usage: niructl subscribe [--json] [EVENT...]\n\
Events: workspace focus window monitor mode layout lock studio frugal present";

/// One screen as `_NIRUWM_MONITORS` describes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    /// The global desktop number of its first workspace.
    pub start: u32,
    pub count: u32,
    /// Which workspace it shows, from 0.
    pub active: u32,
    pub layout: String,
}

/// `_NIRUWM_MONITORS`: one tab-separated line per screen (name, x, y,
/// width, first desktop, workspace count, active, layout, height). The
/// eighth and ninth fields came later and may be missing.
pub fn parse_screens(text: &str) -> Vec<Screen> {
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() < 7 {
                return None;
            }
            Some(Screen {
                name: f[0].to_string(),
                x: f[1].parse().ok()?,
                y: f[2].parse().ok()?,
                width: f[3].parse().ok()?,
                start: f[4].parse().ok()?,
                count: f[5].parse().ok()?,
                active: f[6].parse().ok()?,
                layout: f.get(7).map(|s| s.trim().to_string()).unwrap_or_default(),
                height: f.get(8).and_then(|s| s.trim().parse().ok()).unwrap_or(0),
            })
        })
        .collect()
}

/// The screen showing global desktop `desktop`.
fn focused_screen(screens: &[Screen], desktop: Option<u32>) -> Option<&Screen> {
    let d = desktop?;
    screens.iter().find(|s| s.start + s.active == d)
}

fn workspace_event(s: &Screen, names: &[String], focused: bool) -> Value {
    let global = s.start + s.active;
    json!({
        "event": "workspace",
        "monitor": s.name,
        "workspace": s.active + 1,
        "name": names.get(global as usize).cloned().unwrap_or_else(|| (s.active + 1).to_string()),
        "desktop": global,
        "focused": focused,
    })
}

fn monitor_event(screens: &[Screen]) -> Value {
    let list: Vec<Value> = screens
        .iter()
        .map(|s| {
            json!({
                "name": s.name,
                "x": s.x,
                "y": s.y,
                "width": s.width,
                "height": s.height,
                "workspaces": s.count,
            })
        })
        .collect();
    json!({"event": "monitor", "monitors": list})
}

/// What changed between two readings of the screens and the current
/// desktop: `monitor` when a screen came, went or moved, `workspace` for
/// each screen that shows another workspace (and for the focus moving to
/// another screen), `layout` for each screen whose layout changed.
pub fn screen_events(
    old: &[Screen],
    old_desktop: Option<u32>,
    new: &[Screen],
    new_desktop: Option<u32>,
    names: &[String],
) -> Vec<Value> {
    let mut out = Vec::new();
    let shape = |s: &[Screen]| -> Vec<(String, i32, i32, u32, u32, u32)> {
        s.iter()
            .map(|m| (m.name.clone(), m.x, m.y, m.width, m.height, m.count))
            .collect()
    };
    if shape(old) != shape(new) {
        out.push(monitor_event(new));
    }
    let old_focus = focused_screen(old, old_desktop).map(|s| (s.name.clone(), s.active));
    let new_focus = focused_screen(new, new_desktop);
    for s in new {
        let before = old.iter().find(|o| o.name == s.name);
        let focused = new_focus.is_some_and(|f| f.name == s.name);
        let changed = before.map_or(true, |b| b.active != s.active);
        let focus_arrived = focused && old_focus.as_ref() != Some(&(s.name.clone(), s.active));
        if changed || focus_arrived {
            out.push(workspace_event(s, names, focused));
        }
    }
    for s in new {
        let before = old.iter().find(|o| o.name == s.name);
        if before.map_or(true, |b| b.layout != s.layout) && !s.layout.is_empty() {
            out.push(json!({"event": "layout", "monitor": s.name, "layout": s.layout}));
        }
    }
    out
}

struct Atoms {
    monitors: Atom,
    current: Atom,
    names: Atom,
    active: Atom,
    clients: Atom,
    mode: Atom,
    lock: Atom,
    studio: Atom,
    frugal: Atom,
    presenting: Atom,
    net_name: Atom,
    desktop: Atom,
}

struct Stream {
    c: RustConnection,
    root: Window,
    a: Atoms,
    wanted: HashSet<String>,
    screens: Vec<Screen>,
    desktop: Option<u32>,
    names: Vec<String>,
    active: Option<Window>,
    clients: Vec<Window>,
    titles: HashMap<Window, String>,
    mode: String,
    locked: bool,
    studio: bool,
    frugal: bool,
    presenting: bool,
}

fn intern(c: &RustConnection, name: &str) -> Result<Atom> {
    Ok(c.intern_atom(false, name.as_bytes())?.reply()?.atom)
}

impl Stream {
    fn bytes(&self, w: Window, atom: Atom) -> Option<Vec<u8>> {
        let reply = self
            .c
            .get_property(false, w, atom, AtomEnum::ANY, 0, 1 << 16)
            .ok()?
            .reply()
            .ok()?;
        (reply.type_ != x11rb::NONE).then_some(reply.value)
    }

    fn text(&self, w: Window, atom: Atom) -> Option<String> {
        self.bytes(w, atom)
            .map(|v| String::from_utf8_lossy(&v).into_owned())
    }

    fn cards(&self, w: Window, atom: Atom) -> Vec<u32> {
        self.c
            .get_property(false, w, atom, AtomEnum::ANY, 0, 4096)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32().map(|v| v.collect()))
            .unwrap_or_default()
    }

    fn title(&self, w: Window) -> String {
        self.text(w, self.a.net_name)
            .filter(|t| !t.is_empty())
            .or_else(|| self.text(w, AtomEnum::WM_NAME.into()))
            .unwrap_or_default()
    }

    fn class(&self, w: Window) -> String {
        self.bytes(w, AtomEnum::WM_CLASS.into())
            .map(|v| {
                let parts: Vec<&[u8]> = v.split(|b| *b == 0).collect();
                String::from_utf8_lossy(parts.get(1).copied().unwrap_or_default()).into_owned()
            })
            .unwrap_or_default()
    }

    fn emit(&self, value: Value) {
        let name = value.get("event").and_then(Value::as_str).unwrap_or("");
        if self.wanted.is_empty() || self.wanted.contains(name) {
            println!("{value}");
        }
    }

    fn read_screens(&mut self) -> Vec<Value> {
        let screens = parse_screens(&self.text(self.root, self.a.monitors).unwrap_or_default());
        let desktop = self.cards(self.root, self.a.current).first().copied();
        let names: Vec<String> = self
            .bytes(self.root, self.a.names)
            .map(|v| {
                v.split(|b| *b == 0)
                    .map(|n| String::from_utf8_lossy(n).into_owned())
                    .collect()
            })
            .unwrap_or_default();
        let events = screen_events(&self.screens, self.desktop, &screens, desktop, &names);
        self.screens = screens;
        self.desktop = desktop;
        self.names = names;
        events
    }

    fn focus_event(&self) -> Value {
        match self.active {
            Some(w) => json!({
                "event": "focus",
                "window": w,
                "class": self.class(w),
                "title": self.titles.get(&w).cloned().unwrap_or_else(|| self.title(w)),
            }),
            None => json!({"event": "focus", "window": null}),
        }
    }

    fn read_focus(&mut self) -> Option<Value> {
        let active = self
            .cards(self.root, self.a.active)
            .first()
            .copied()
            .filter(|w| *w != 0);
        if active == self.active {
            return None;
        }
        self.active = active;
        Some(self.focus_event())
    }

    fn watch(&self, w: Window) {
        let _ = self.c.change_window_attributes(
            w,
            &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        );
    }

    fn read_clients(&mut self, announce: bool) -> Vec<Value> {
        let now = self.cards(self.root, self.a.clients);
        let mut out = Vec::new();
        for &w in now.iter().filter(|w| !self.clients.contains(w)) {
            self.watch(w);
            let title = self.title(w);
            self.titles.insert(w, title.clone());
            if announce {
                let global = self
                    .cards(w, self.a.desktop)
                    .first()
                    .copied();
                let screen = global.and_then(|g| {
                    self.screens
                        .iter()
                        .find(|s| g >= s.start && g < s.start + s.count)
                });
                out.push(json!({
                    "event": "window",
                    "change": "new",
                    "window": w,
                    "class": self.class(w),
                    "title": title,
                    "monitor": screen.map(|s| s.name.clone()),
                    "workspace": screen.zip(global).map(|(s, g)| g - s.start + 1),
                }));
            }
        }
        for &w in self.clients.iter().filter(|w| !now.contains(w)) {
            self.titles.remove(&w);
            if announce {
                out.push(json!({"event": "window", "change": "close", "window": w}));
            }
        }
        self.clients = now;
        out
    }

    fn flag(&self, which: &str) -> bool {
        match which {
            "lock" => self
                .cards(self.root, self.a.lock)
                .first()
                .copied()
                .filter(|w| *w != 0)
                .is_some_and(|w| {
                    self.c
                        .get_window_attributes(w)
                        .ok()
                        .and_then(|c| c.reply().ok())
                        .is_some()
                }),
            "studio" => self
                .text(self.root, self.a.studio)
                .is_some_and(|v| v.trim() == "on"),
            "frugal" => self
                .text(self.root, self.a.frugal)
                .is_some_and(|v| v.trim() == "1"),
            _ => self.cards(self.root, self.a.presenting).first() == Some(&1),
        }
    }

    fn read_mode(&self) -> String {
        let mode = self.text(self.root, self.a.mode).unwrap_or_default();
        let mode = mode.trim();
        if mode.is_empty() {
            "default".into()
        } else {
            mode.to_string()
        }
    }

    fn state(&mut self) {
        self.read_clients(false);
        self.read_screens();
        if let Some(s) = focused_screen(&self.screens, self.desktop).cloned() {
            self.emit(workspace_event(&s, &self.names, true));
        }
        self.active = self
            .cards(self.root, self.a.active)
            .first()
            .copied()
            .filter(|w| *w != 0);
        self.emit(self.focus_event());
        for s in self.screens.clone() {
            self.emit(json!({"event": "layout", "monitor": s.name, "layout": s.layout}));
        }
        self.emit(monitor_event(&self.screens));
        self.mode = self.read_mode();
        self.emit(json!({"event": "mode", "mode": self.mode}));
        self.locked = self.flag("lock");
        self.studio = self.flag("studio");
        self.frugal = self.flag("frugal");
        self.presenting = self.flag("present");
        self.emit(json!({"event": "lock", "locked": self.locked}));
        self.emit(json!({"event": "studio", "on": self.studio}));
        self.emit(json!({"event": "frugal", "on": self.frugal}));
        self.emit(json!({"event": "present", "on": self.presenting}));
    }

    fn root_change(&mut self, atom: Atom) {
        let a = &self.a;
        if atom == a.monitors || atom == a.current || atom == a.names {
            for e in self.read_screens() {
                self.emit(e);
            }
        } else if atom == a.active {
            if let Some(e) = self.read_focus() {
                self.emit(e);
            }
        } else if atom == a.clients {
            for e in self.read_clients(true) {
                self.emit(e);
            }
        } else if atom == a.mode {
            let mode = self.read_mode();
            if mode != self.mode {
                self.mode = mode;
                self.emit(json!({"event": "mode", "mode": self.mode}));
            }
        } else {
            let (which, current) = if atom == a.lock {
                ("lock", self.locked)
            } else if atom == a.studio {
                ("studio", self.studio)
            } else if atom == a.frugal {
                ("frugal", self.frugal)
            } else if atom == a.presenting {
                ("present", self.presenting)
            } else {
                return;
            };
            let now = self.flag(which);
            if now == current {
                return;
            }
            match which {
                "lock" => self.locked = now,
                "studio" => self.studio = now,
                "frugal" => self.frugal = now,
                _ => self.presenting = now,
            }
            let value = if which == "lock" {
                json!({"event": "lock", "locked": now})
            } else {
                json!({"event": which, "on": now})
            };
            self.emit(value);
        }
    }

    fn window_change(&mut self, w: Window, atom: Atom) {
        if atom != self.a.net_name && atom != u32::from(AtomEnum::WM_NAME) {
            return;
        }
        if !self.clients.contains(&w) {
            return;
        }
        let title = self.title(w);
        if self.titles.get(&w) == Some(&title) {
            return;
        }
        self.titles.insert(w, title.clone());
        self.emit(json!({"event": "window", "change": "title", "window": w, "title": title}));
    }
}

/// `niructl subscribe [--json] [EVENT...]`. Runs until the X server goes
/// away or nobody reads the output.
pub fn run(args: &[String]) -> Result<()> {
    let mut wanted = HashSet::new();
    for a in args {
        match a.as_str() {
            "--json" => {}
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            name if EVENTS.contains(&name) => {
                wanted.insert(name.to_string());
            }
            other => return Err(format!("subscribe: unknown event {other:?}\n{USAGE}").into()),
        }
    }
    let (c, screen) = x11rb::connect(None)?;
    let root = c.setup().roots[screen].root;
    let a = Atoms {
        monitors: intern(&c, "_NIRUWM_MONITORS")?,
        current: intern(&c, "_NET_CURRENT_DESKTOP")?,
        names: intern(&c, "_NET_DESKTOP_NAMES")?,
        active: intern(&c, "_NET_ACTIVE_WINDOW")?,
        clients: intern(&c, "_NET_CLIENT_LIST")?,
        mode: intern(&c, "_NIRUWM_MODE")?,
        lock: intern(&c, nirux_ipc::prop::LOCK_READY.name)?,
        studio: intern(&c, nirux_ipc::prop::STUDIO.name)?,
        frugal: intern(&c, "_NIRUX_FRUGAL")?,
        presenting: intern(&c, nirux_ipc::prop::PRESENTING.name)?,
        net_name: intern(&c, "_NET_WM_NAME")?,
        desktop: intern(&c, "_NET_WM_DESKTOP")?,
    };
    // Select first, then read: a change between the two is never lost.
    c.change_window_attributes(
        root,
        &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
    )?
    .check()?;
    let mut s = Stream {
        c,
        root,
        a,
        wanted,
        screens: Vec::new(),
        desktop: None,
        names: Vec::new(),
        active: None,
        clients: Vec::new(),
        titles: HashMap::new(),
        mode: String::new(),
        locked: false,
        studio: false,
        frugal: false,
        presenting: false,
    };
    s.state();
    s.c.flush()?;
    loop {
        let event = s.c.wait_for_event()?;
        match event {
            Event::PropertyNotify(e) if e.window == s.root => s.root_change(e.atom),
            Event::PropertyNotify(e) => s.window_change(e.window, e.atom),
            _ => {}
        }
        s.c.flush()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TWO: &str = "eDP-1\t0\t0\t1920\t0\t10\t0\ttile\t1080\nHDMI-1\t1920\t0\t2560\t10\t10\t3\tmonocle\t1440\n";

    #[test]
    fn screens_are_read_with_and_without_the_late_fields() {
        let s = parse_screens(TWO);
        assert_eq!(s.len(), 2);
        assert_eq!(s[1].name, "HDMI-1");
        assert_eq!((s[1].start, s[1].active, s[1].height), (10, 3, 1440));
        assert_eq!(s[1].layout, "monocle");
        let old = parse_screens("eDP-1\t0\t0\t1920\t0\t10\t2\n");
        assert_eq!(old[0].layout, "");
        assert_eq!(old[0].height, 0);
        assert!(parse_screens("garbage\n").is_empty());
    }

    #[test]
    fn a_workspace_switch_is_one_event_and_a_hotplug_one_more() {
        let names: Vec<String> = (1..=20).map(|n| n.to_string()).collect();
        let before = parse_screens(TWO);
        let mut after = before.clone();
        after[0].active = 4;
        let events = screen_events(&before, Some(0), &after, Some(4), &names);
        assert_eq!(events.len(), 1, "{events:?}");
        assert_eq!(events[0]["event"], "workspace");
        assert_eq!(events[0]["monitor"], "eDP-1");
        assert_eq!(events[0]["workspace"], 5);
        assert_eq!(events[0]["focused"], true);
        // The focus moving to the other screen is a workspace event there.
        let events = screen_events(&after, Some(4), &after, Some(13), &names);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["monitor"], "HDMI-1");
        assert_eq!(events[0]["workspace"], 4);
        // Nothing changed: nothing to say.
        assert!(screen_events(&after, Some(13), &after, Some(13), &names).is_empty());
        // A layout change on one screen.
        let mut relaid = after.clone();
        relaid[1].layout = "tile".into();
        let events = screen_events(&after, Some(13), &relaid, Some(13), &names);
        assert_eq!(events, vec![json!({"event": "layout", "monitor": "HDMI-1", "layout": "tile"})]);
        // A screen went away.
        let events = screen_events(&after, Some(13), &after[..1], Some(4), &names);
        assert_eq!(events[0]["event"], "monitor");
        assert_eq!(events[0]["monitors"].as_array().unwrap().len(), 1);
    }
}
