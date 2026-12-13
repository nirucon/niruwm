//! `niructl subscribe [--events LIST]`: the desktop's events as
//! line-delimited JSON, for NIRUBAR, NIRULAYOUT, the launcher and scripts.
//!
//! Nothing here polls, and the window manager does no work for a
//! subscriber. NIRUWM writes its state as one JSON root property,
//! `_NIRUWM_STATE` (`wm/state.rs`), whenever it changes; this process reads
//! it when the X server says it changed (PropertyNotify) and prints the
//! difference as events. Window titles come from the windows' own
//! `_NET_WM_NAME`, followed the same way. A few older root properties (lock,
//! studio, frugal, presenting, the binding mode, the screens' geometry) are
//! reported as they were before NIRUWM 0.43.
//!
//! The first line is always `hello`, the full state. The stream ends (exit
//! status 0) when the window manager goes away, a restart in place
//! included: clients start it again and get a fresh `hello`. Started while
//! no window manager runs, it waits for one.
//!
//! See the event contract in `docs/REFERENCE.md`.

use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use x11rb::{
    connection::Connection,
    protocol::{xproto::*, Event},
    rust_connection::RustConnection,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// The event names, for `--events` and the documentation.
pub const EVENTS: &[&str] = &[
    "workspace",
    "layout",
    "window",
    "tabs",
    "mark",
    "mode",
    "focus",
    "monitor",
    "lock",
    "studio",
    "frugal",
    "present",
    "binding_mode",
];

pub const USAGE: &str = "Usage: niructl subscribe [--events LIST] [EVENT...]\n\
The first line is always hello (the whole state). LIST is comma separated.\n\
Events: workspace layout window tabs mark mode focus monitor lock studio frugal present binding_mode";

/// The contract version in `hello`.
pub const VERSION: u32 = 1;

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct MonitorState {
    pub index: usize,
    pub name: String,
    pub workspace: u32,
    pub layout: String,
    pub master_ratio: f64,
    pub master_count: u32,
    pub scroll: Option<Value>,
    pub focused: bool,
    pub tabs: Vec<String>,
    pub tab_top: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct WindowState {
    pub id: String,
    pub class: String,
    pub monitor: usize,
    pub workspace: Option<u32>,
    pub floating: bool,
    pub fullscreen: bool,
    pub urgent: bool,
    pub mark: Option<String>,
    pub scratchpad: Option<u8>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct State {
    pub version: u32,
    pub monitors: Vec<MonitorState>,
    pub focused: Option<String>,
    pub focused_monitor: usize,
    pub windows: Vec<WindowState>,
    pub mode: Value,
}

impl State {
    pub fn parse(text: &str) -> Self {
        serde_json::from_str(text).unwrap_or_default()
    }

    fn window(&self, id: &str) -> Option<&WindowState> {
        self.windows.iter().find(|w| w.id == id)
    }

    fn marks(&self) -> BTreeMap<String, String> {
        self.windows
            .iter()
            .filter_map(|w| w.mark.clone().map(|m| (m, w.id.clone())))
            .collect()
    }
}

/// The mode object as the contract has it, also without a manager that
/// knows desktop modes.
fn mode_value(state: &State) -> Value {
    if state.mode.is_object() {
        let mut m = state.mode.clone();
        m["event"] = json!("mode");
        // A manager before NIRUWM 0.47: its `normal` is `default`, and the
        // bar is full.
        if m["active"] == "normal" {
            m["active"] = json!("default");
        }
        if !m["bar"].is_string() {
            m["bar"] = json!("full");
        }
        m
    } else {
        json!({
            "event": "mode",
            "active": "default",
            "source": "manual",
            "until": null,
            "bar": "full",
            "available": ["default"],
        })
    }
}

fn layout_event(m: &MonitorState) -> Value {
    json!({
        "event": "layout",
        "monitor": m.index,
        "workspace": m.workspace,
        "layout": m.layout,
        "master_ratio": m.master_ratio,
        "master_count": m.master_count,
        "scroll": if m.layout == "scroll" { m.scroll.clone().unwrap_or(Value::Null) } else { Value::Null },
    })
}

fn window_event(change: &str, w: &WindowState, title: &str) -> Value {
    json!({
        "event": "window",
        "change": change,
        "id": w.id,
        "window": parse_id(&w.id),
        "class": w.class,
        "title": title,
        "monitor": w.monitor,
        "workspace": w.workspace,
        "mark": w.mark,
        "floating": w.floating,
        "fullscreen": w.fullscreen,
        "urgent": w.urgent,
    })
}

/// The tabs of monitor `m`: what the `tabs` event lists.
fn tabs_value(state: &State, m: &MonitorState, titles: &HashMap<String, String>) -> Vec<Value> {
    m.tabs
        .iter()
        .map(|id| {
            let class = state
                .window(id)
                .map(|w| w.class.clone())
                .unwrap_or_default();
            json!({
                "id": id,
                "class": class,
                "title": titles.get(id).cloned().unwrap_or_default(),
                "focused": state.focused.as_deref() == Some(id.as_str()),
                "visible": m.tab_top.as_deref() == Some(id.as_str()),
            })
        })
        .collect()
}

fn tabs_event(state: &State, m: &MonitorState, titles: &HashMap<String, String>) -> Value {
    json!({
        "event": "tabs",
        "monitor": m.index,
        "workspace": m.workspace,
        "layout": m.layout,
        "windows": tabs_value(state, m, titles),
    })
}

/// The `hello` line: the whole state.
pub fn hello(state: &State, titles: &HashMap<String, String>) -> Value {
    let monitors: Vec<Value> = state
        .monitors
        .iter()
        .map(|m| {
            json!({
                "index": m.index,
                "name": m.name,
                "workspace": m.workspace,
                "layout": m.layout,
                "master_ratio": m.master_ratio,
                "master_count": m.master_count,
                "scroll": if m.layout == "scroll" { m.scroll.clone().unwrap_or(Value::Null) } else { Value::Null },
                "focused": m.focused,
                "tabs": tabs_value(state, m, titles),
            })
        })
        .collect();
    let windows: Vec<Value> = state
        .windows
        .iter()
        .map(|w| {
            let mut v = window_event("", w, titles.get(&w.id).map(String::as_str).unwrap_or(""));
            if let Some(o) = v.as_object_mut() {
                o.remove("event");
                o.remove("change");
                o.remove("window");
            }
            v
        })
        .collect();
    let marks: BTreeMap<String, String> = state.marks();
    json!({
        "event": "hello",
        "version": VERSION,
        "state": {
            "monitors": monitors,
            "focused": state.focused,
            "focused_monitor": state.focused_monitor,
            "mode": mode_value(state),
            "windows": windows,
            "marks": marks,
        }
    })
}

/// The events that lead from `old` to `new`. `old_titles` and `titles`
/// are the window titles before and after (a title change alone is a
/// `window` title event, sent by the caller, but it can change tabs).
pub fn diff(
    old: &State,
    new: &State,
    old_titles: &HashMap<String, String>,
    titles: &HashMap<String, String>,
) -> Vec<Value> {
    let mut out = Vec::new();
    let title = |id: &str| titles.get(id).cloned().unwrap_or_default();
    // Windows that came and went.
    let old_ids: HashSet<&str> = old.windows.iter().map(|w| w.id.as_str()).collect();
    let new_ids: HashSet<&str> = new.windows.iter().map(|w| w.id.as_str()).collect();
    for w in &new.windows {
        if !old_ids.contains(w.id.as_str()) {
            out.push(window_event("new", w, &title(&w.id)));
        }
    }
    for w in &old.windows {
        if !new_ids.contains(w.id.as_str()) {
            let t = old_titles.get(&w.id).cloned().unwrap_or_default();
            out.push(window_event("close", w, &t));
        }
    }
    // Changes to windows that stayed.
    for w in &new.windows {
        let Some(o) = old.window(&w.id) else {
            continue;
        };
        if (o.monitor, o.workspace, o.scratchpad) != (w.monitor, w.workspace, w.scratchpad) {
            out.push(window_event("move", w, &title(&w.id)));
        }
        if o.urgent != w.urgent {
            out.push(window_event("urgent", w, &title(&w.id)));
        }
        if o.floating != w.floating {
            out.push(window_event("float", w, &title(&w.id)));
        }
        if o.fullscreen != w.fullscreen {
            out.push(window_event("fullscreen", w, &title(&w.id)));
        }
    }
    // The focus.
    if old.focused != new.focused {
        if let Some(w) = new.focused.as_deref().and_then(|id| new.window(id)) {
            out.push(window_event("focus", w, &title(&w.id)));
        }
    }
    // Workspaces and layouts, screen by screen.
    for m in &new.monitors {
        let before = old
            .monitors
            .iter()
            .find(|o| o.index == m.index && o.name == m.name);
        let moved = before.map_or(true, |b| b.workspace != m.workspace);
        let focus_arrived = m.focused && before.map_or(true, |b| !b.focused);
        if moved || focus_arrived {
            out.push(json!({
                "event": "workspace",
                "monitor": m.index,
                "workspace": m.workspace,
                "layout": m.layout,
                "master_ratio": m.master_ratio,
                "master_count": m.master_count,
                "scroll": if m.layout == "scroll" { m.scroll.clone().unwrap_or(Value::Null) } else { Value::Null },
                "name": m.name,
                "focused": m.focused,
            }));
        }
        let shape = |x: &MonitorState| {
            (
                x.workspace,
                x.layout.clone(),
                x.master_ratio.to_bits(),
                x.master_count,
                if x.layout == "scroll" {
                    x.scroll.clone()
                } else {
                    None
                },
            )
        };
        if before.map_or(true, |b| shape(b) != shape(m)) {
            out.push(layout_event(m));
        }
        // Tabs: the list, its order, the titles, the focus, the one on top.
        let had = before.filter(|b| !b.tabs.is_empty());
        let tabbed = matches!(m.layout.as_str(), "monocle" | "deck");
        if tabbed {
            let now = tabs_value(new, m, titles);
            let then = had.map(|b| tabs_value(old, b, old_titles));
            let same_place =
                before.is_some_and(|b| b.workspace == m.workspace && b.layout == m.layout);
            if then.as_ref() != Some(&now) || !same_place {
                out.push(tabs_event(new, m, titles));
            }
        } else if had.is_some() {
            out.push(json!({
                "event": "tabs",
                "monitor": m.index,
                "workspace": m.workspace,
                "layout": m.layout,
                "windows": [],
            }));
        }
    }
    // Marks.
    let (old_marks, new_marks) = (old.marks(), new.marks());
    for (mark, id) in &new_marks {
        if old_marks.get(mark) != Some(id) {
            out.push(json!({"event": "mark", "mark": mark, "id": id}));
        }
    }
    for mark in old_marks.keys() {
        if !new_marks.contains_key(mark) {
            out.push(json!({"event": "mark", "mark": mark, "id": null}));
        }
    }
    // The desktop mode.
    if mode_value(old) != mode_value(new) && new.mode.is_object() {
        out.push(mode_value(new));
    }
    out
}

// ── The screens' geometry (`monitor` event, as before NIRUWM 0.43) ─────

/// One screen as `_NIRUWM_MONITORS` describes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub count: u32,
}

/// `_NIRUWM_MONITORS`: one tab-separated line per screen (name, x, y,
/// width, first desktop, workspace count, active, layout, height).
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
                count: f[5].parse().ok()?,
                height: f.get(8).and_then(|s| s.trim().parse().ok()).unwrap_or(0),
            })
        })
        .collect()
}

fn monitor_event(screens: &[Screen]) -> Value {
    let list: Vec<Value> = screens
        .iter()
        .enumerate()
        .map(|(i, s)| {
            json!({
                "index": i,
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

// ── The X side ───────────────────────────────────────────────────────────

struct Atoms {
    state: Atom,
    monitors: Atom,
    check: Atom,
    binding_mode: Atom,
    lock: Atom,
    studio: Atom,
    frugal: Atom,
    presenting: Atom,
    net_name: Atom,
    clients: Atom,
}

fn intern(c: &RustConnection, name: &str) -> Result<Atom> {
    Ok(c.intern_atom(false, name.as_bytes())?.reply()?.atom)
}

struct Stream {
    c: RustConnection,
    root: Window,
    a: Atoms,
    wanted: HashSet<String>,
    state: State,
    titles: HashMap<String, String>,
    watched: HashSet<Window>,
    screens: Vec<Screen>,
    binding_mode: String,
    flags: [bool; 4],
}

fn parse_id(id: &str) -> Option<Window> {
    u32::from_str_radix(id.trim_start_matches("0x"), 16).ok()
}

impl Stream {
    fn bytes(&self, w: Window, atom: Atom) -> Option<Vec<u8>> {
        let reply = self
            .c
            .get_property(false, w, atom, AtomEnum::ANY, 0, 1 << 20)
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

    fn emit(&self, value: &Value) {
        let name = value.get("event").and_then(Value::as_str).unwrap_or("");
        if name == "hello" || self.wanted.is_empty() || self.wanted.contains(name) {
            println!("{value}");
        }
    }

    /// Follow the titles of the windows in `state`.
    fn track_titles(&mut self, state: &State) -> HashMap<String, String> {
        let mut titles = HashMap::new();
        for w in &state.windows {
            let Some(id) = parse_id(&w.id) else {
                continue;
            };
            if self.watched.insert(id) {
                let _ = self.c.change_window_attributes(
                    id,
                    &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
                );
            }
            let t = match self.titles.get(&w.id) {
                Some(t) => t.clone(),
                None => self.title(id),
            };
            titles.insert(w.id.clone(), t);
        }
        let live: HashSet<Window> = state
            .windows
            .iter()
            .filter_map(|w| parse_id(&w.id))
            .collect();
        self.watched.retain(|w| live.contains(w));
        titles
    }

    fn read_state(&self) -> State {
        State::parse(&self.text(self.root, self.a.state).unwrap_or_default())
    }

    fn flag(&self, i: usize) -> bool {
        match i {
            0 => self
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
            1 => self
                .text(self.root, self.a.studio)
                .is_some_and(|v| v.trim() == "on"),
            2 => self
                .text(self.root, self.a.frugal)
                .is_some_and(|v| v.trim() == "1"),
            _ => self.cards(self.root, self.a.presenting).first() == Some(&1),
        }
    }

    fn flag_event(i: usize, on: bool) -> Value {
        match i {
            0 => json!({"event": "lock", "locked": on}),
            1 => json!({"event": "studio", "on": on}),
            2 => json!({"event": "frugal", "on": on}),
            _ => json!({"event": "present", "on": on}),
        }
    }

    fn read_binding_mode(&self) -> String {
        let m = self
            .text(self.root, self.a.binding_mode)
            .unwrap_or_default();
        let m = m.trim();
        if m.is_empty() {
            "default".into()
        } else {
            m.to_string()
        }
    }

    fn focus_event(&self) -> Value {
        match self.state.focused.as_deref() {
            Some(id) => json!({
                "event": "focus",
                "id": id,
                "window": parse_id(id),
                "class": self.state.window(id).map(|w| w.class.clone()).unwrap_or_default(),
                "title": self.titles.get(id).cloned().unwrap_or_default(),
            }),
            None => json!({"event": "focus", "id": null, "window": null}),
        }
    }

    fn start(&mut self) {
        self.state = self.read_state();
        let state = self.state.clone();
        self.titles = self.track_titles(&state);
        self.emit(&hello(&self.state, &self.titles));
        self.screens = parse_screens(&self.text(self.root, self.a.monitors).unwrap_or_default());
        self.binding_mode = self.read_binding_mode();
        for i in 0..4 {
            self.flags[i] = self.flag(i);
        }
        // The pre-0.43 opening lines, for scripts that wait for them.
        self.emit(&self.focus_event());
        self.emit(&monitor_event(&self.screens));
        self.emit(&json!({"event": "binding_mode", "mode": self.binding_mode}));
        for i in 0..4 {
            self.emit(&Self::flag_event(i, self.flags[i]));
        }
    }

    fn state_changed(&mut self) {
        let new = self.read_state();
        if new == self.state {
            return;
        }
        let titles = self.track_titles(&new);
        let focus_moved = new.focused != self.state.focused;
        for e in diff(&self.state, &new, &self.titles, &titles) {
            self.emit(&e);
        }
        self.state = new;
        self.titles = titles;
        if focus_moved {
            self.emit(&self.focus_event());
        }
    }

    fn root_change(&mut self, atom: Atom) {
        let a = &self.a;
        if atom == a.state {
            self.state_changed();
        } else if atom == a.monitors {
            let screens = parse_screens(&self.text(self.root, self.a.monitors).unwrap_or_default());
            if screens != self.screens {
                self.screens = screens;
                self.emit(&monitor_event(&self.screens));
            }
        } else if atom == a.binding_mode {
            let m = self.read_binding_mode();
            if m != self.binding_mode {
                self.binding_mode = m;
                self.emit(&json!({"event": "binding_mode", "mode": self.binding_mode}));
            }
        } else {
            let i = if atom == a.lock {
                0
            } else if atom == a.studio {
                1
            } else if atom == a.frugal {
                2
            } else if atom == a.presenting {
                3
            } else {
                return;
            };
            let now = self.flag(i);
            if now != self.flags[i] {
                self.flags[i] = now;
                self.emit(&Self::flag_event(i, now));
            }
        }
    }

    /// A window's title changed: a `window` title event, and the tabs it
    /// is part of.
    fn window_change(&mut self, w: Window, atom: Atom) {
        if atom != self.a.net_name && atom != u32::from(AtomEnum::WM_NAME) {
            return;
        }
        let id = format!("{w:#x}");
        let Some(win) = self.state.window(&id).cloned() else {
            return;
        };
        let title = self.title(w);
        if self.titles.get(&id) == Some(&title) {
            return;
        }
        let old_titles = self.titles.clone();
        self.titles.insert(id.clone(), title.clone());
        self.emit(&window_event("title", &win, &title));
        let state = self.state.clone();
        for e in diff(&state, &state, &old_titles, &self.titles) {
            self.emit(&e);
        }
        if self.state.focused.as_deref() == Some(id.as_str()) {
            self.emit(&self.focus_event());
        }
    }

    /// The window manager's check window, when one runs.
    fn manager(&self) -> Option<Window> {
        let w = *self.cards(self.root, self.a.check).first()?;
        self.c
            .get_window_attributes(w)
            .ok()?
            .reply()
            .ok()
            .map(|_| w)
    }
}

/// Parse the arguments: the wanted events.
pub fn parse_args(args: &[String]) -> std::result::Result<Option<HashSet<String>>, String> {
    let mut wanted = HashSet::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => {}
            "-h" | "--help" => return Ok(None),
            "--events" => {
                i += 1;
                let list = args.get(i).ok_or("--events needs a comma-separated list")?;
                for name in list.split(',').map(str::trim).filter(|n| !n.is_empty()) {
                    let name = if name == "mode_binding" {
                        "binding_mode"
                    } else {
                        name
                    };
                    if !EVENTS.contains(&name) {
                        return Err(format!("subscribe: unknown event {name:?}\n{USAGE}"));
                    }
                    wanted.insert(name.to_string());
                }
            }
            name if EVENTS.contains(&name) => {
                wanted.insert(name.to_string());
            }
            other => return Err(format!("subscribe: unknown argument {other:?}\n{USAGE}")),
        }
        i += 1;
    }
    Ok(Some(wanted))
}

/// `niructl subscribe`. Runs until the window manager goes away (status 0)
/// or nobody reads the output.
pub fn run(args: &[String]) -> Result<()> {
    let Some(wanted) = parse_args(args)? else {
        println!("{USAGE}");
        return Ok(());
    };
    let (c, screen) = x11rb::connect(None)?;
    let root = c.setup().roots[screen].root;
    let a = Atoms {
        state: intern(&c, "_NIRUWM_STATE")?,
        monitors: intern(&c, "_NIRUWM_MONITORS")?,
        check: intern(&c, "_NET_SUPPORTING_WM_CHECK")?,
        binding_mode: intern(&c, nirux_ipc::prop::WM_MODE.name)?,
        lock: intern(&c, nirux_ipc::prop::LOCK_READY.name)?,
        studio: intern(&c, nirux_ipc::prop::STUDIO.name)?,
        frugal: intern(&c, nirux_ipc::prop::FRUGAL.name)?,
        presenting: intern(&c, nirux_ipc::prop::PRESENTING.name)?,
        net_name: intern(&c, "_NET_WM_NAME")?,
        clients: intern(&c, "_NET_CLIENT_LIST")?,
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
        state: State::default(),
        titles: HashMap::new(),
        watched: HashSet::new(),
        screens: Vec::new(),
        binding_mode: String::new(),
        flags: [false; 4],
    };
    let _ = s.a.clients;
    // No window manager yet (or the one named is gone): wait for one.
    let mut manager = s.manager();
    while manager.is_none() {
        if let Event::PropertyNotify(e) = s.c.wait_for_event()? {
            if e.window == s.root && e.atom == s.a.check {
                manager = s.manager();
            }
        }
    }
    let manager = manager.unwrap_or(x11rb::NONE);
    // Its check window goes when it exits.
    s.c.change_window_attributes(
        manager,
        &ChangeWindowAttributesAux::new().event_mask(EventMask::STRUCTURE_NOTIFY),
    )?;
    if s.manager() != Some(manager) {
        return Ok(());
    }
    s.start();
    s.c.flush()?;
    loop {
        let event = s.c.wait_for_event()?;
        match event {
            Event::DestroyNotify(e) if e.window == manager => return Ok(()),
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

    fn state(text: &str) -> State {
        State::parse(text)
    }

    const BASE: &str = r#"{"version":1,"monitors":[
        {"index":0,"name":"DP-1","workspace":3,"layout":"tile","master_ratio":0.55,"master_count":1,"scroll":null,"focused":true,"tabs":[],"tab_top":null},
        {"index":1,"name":"HDMI-1","workspace":1,"layout":"monocle","master_ratio":0.55,"master_count":1,"scroll":null,"focused":false,"tabs":["0x3","0x4"],"tab_top":"0x4"}],
        "focused":"0x1","focused_monitor":0,
        "windows":[
        {"id":"0x1","class":"kitty","monitor":0,"workspace":3,"floating":false,"fullscreen":false,"urgent":false,"mark":null},
        {"id":"0x3","class":"firefox","monitor":1,"workspace":1,"floating":false,"fullscreen":false,"urgent":false,"mark":"a"},
        {"id":"0x4","class":"mpv","monitor":1,"workspace":1,"floating":false,"fullscreen":false,"urgent":false,"mark":null}],
        "mode":{"event":"mode","active":"normal","source":"manual","until":null,"available":["normal","focus","meeting","present","studio","game"]}}"#;

    fn titles() -> HashMap<String, String> {
        [("0x1", "fish"), ("0x3", "News"), ("0x4", "Film")]
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    fn names(events: &[Value]) -> Vec<String> {
        events
            .iter()
            .map(|e| {
                let mut n = e["event"].as_str().unwrap().to_string();
                if let Some(c) = e.get("change").and_then(Value::as_str) {
                    n = format!("{n}:{c}");
                }
                n
            })
            .collect()
    }

    #[test]
    fn hello_is_the_whole_state_in_contract_form() {
        let h = hello(&state(BASE), &titles());
        assert_eq!(h["event"], "hello");
        assert_eq!(h["version"], 1);
        let m = &h["state"]["monitors"][0];
        assert_eq!(m["index"], 0);
        assert_eq!(m["name"], "DP-1");
        assert_eq!(m["workspace"], 3);
        assert_eq!(m["layout"], "tile");
        assert_eq!(m["master_count"], 1);
        assert!(m["scroll"].is_null());
        assert_eq!(h["state"]["focused"], "0x1");
        assert_eq!(
            h["state"]["mode"]["active"], "default",
            "an old manager's normal reads as default"
        );
        assert_eq!(h["state"]["mode"]["bar"], "full");
        assert_eq!(h["state"]["monitors"][1]["tabs"][1]["title"], "Film");
        assert_eq!(h["state"]["marks"]["a"], "0x3");
    }

    #[test]
    fn nothing_changed_nothing_said() {
        let s = state(BASE);
        assert!(diff(&s, &s, &titles(), &titles()).is_empty());
    }

    #[test]
    fn a_workspace_switch_and_a_layout_change_are_events() {
        let old = state(BASE);
        let mut new = old.clone();
        new.monitors[0].workspace = 5;
        let e = diff(&old, &new, &titles(), &titles());
        assert_eq!(names(&e), vec!["workspace", "layout"]);
        assert_eq!(e[0]["monitor"], 0);
        assert_eq!(e[0]["workspace"], 5);
        assert_eq!(e[0]["master_ratio"], 0.55);
        assert_eq!(e[0]["master_count"], 1);
        assert!(e[0]["scroll"].is_null());
        let mut scroll = old.clone();
        scroll.monitors[0].layout = "scroll".into();
        scroll.monitors[0].scroll = Some(json!({"column_width": "1/2"}));
        let e = diff(&old, &scroll, &titles(), &titles());
        assert_eq!(names(&e), vec!["layout"]);
        assert_eq!(e[0]["scroll"]["column_width"], "1/2");
        let mut ratio = old.clone();
        ratio.monitors[0].master_ratio = 0.6;
        assert_eq!(
            names(&diff(&old, &ratio, &titles(), &titles())),
            vec!["layout"]
        );
    }

    #[test]
    fn windows_come_go_move_and_take_the_focus() {
        let old = state(BASE);
        let mut new = old.clone();
        new.windows.push(WindowState {
            id: "0x9".into(),
            class: "nirufm".into(),
            monitor: 0,
            workspace: Some(3),
            ..WindowState::default()
        });
        new.windows.retain(|w| w.id != "0x4");
        new.monitors[1].tabs = vec!["0x3".into()];
        new.monitors[1].tab_top = Some("0x3".into());
        new.focused = Some("0x9".into());
        new.windows[0].workspace = Some(4);
        let e = diff(&old, &new, &titles(), &titles());
        let n = names(&e);
        for want in [
            "window:new",
            "window:close",
            "window:move",
            "window:focus",
            "tabs",
        ] {
            assert!(n.contains(&want.to_string()), "{want} missing in {n:?}");
        }
        let close = e.iter().find(|e| e["change"] == "close").unwrap();
        assert_eq!(close["title"], "Film");
        let tabs = e.iter().find(|e| e["event"] == "tabs").unwrap();
        assert_eq!(tabs["windows"].as_array().unwrap().len(), 1);
        assert_eq!(tabs["windows"][0]["visible"], true);
    }

    #[test]
    fn tabs_follow_titles_and_empty_when_the_layout_changes_away() {
        let s = state(BASE);
        let mut t = titles();
        t.insert("0x4".into(), "Film (paused)".into());
        let e = diff(&s, &s, &titles(), &t);
        assert_eq!(names(&e), vec!["tabs"]);
        assert_eq!(e[0]["windows"][1]["title"], "Film (paused)");
        let mut tiled = s.clone();
        tiled.monitors[1].layout = "tile".into();
        tiled.monitors[1].tabs.clear();
        let e = diff(&s, &tiled, &titles(), &titles());
        assert_eq!(names(&e), vec!["layout", "tabs"]);
        assert!(e[1]["windows"].as_array().unwrap().is_empty());
    }

    #[test]
    fn marks_and_the_mode_are_events() {
        let old = state(BASE);
        let mut new = old.clone();
        new.windows[2].mark = Some("a".into());
        new.windows[1].mark = None;
        new.windows[0].mark = Some("q".into());
        new.mode["active"] = json!("focus");
        let e = diff(&old, &new, &titles(), &titles());
        let marks: Vec<&Value> = e.iter().filter(|e| e["event"] == "mark").collect();
        assert_eq!(marks.len(), 2);
        assert!(marks.iter().any(|m| m["mark"] == "a" && m["id"] == "0x4"));
        assert!(marks.iter().any(|m| m["mark"] == "q" && m["id"] == "0x1"));
        let mut cleared = old.clone();
        cleared.windows[1].mark = None;
        let e = diff(&old, &cleared, &titles(), &titles());
        assert_eq!(e, vec![json!({"event": "mark", "mark": "a", "id": null})]);
        let e = diff(&old, &new, &titles(), &titles());
        let mode = e.iter().find(|e| e["event"] == "mode").unwrap();
        assert_eq!(mode["active"], "focus");
        // The bar's part of strict focus is in the stream.
        let mut strict = old.clone();
        strict.mode["active"] = json!("strict");
        strict.mode["bar"] = json!("strict");
        let e = diff(&old, &strict, &titles(), &titles());
        let mode = e.iter().find(|e| e["event"] == "mode").unwrap();
        assert_eq!(mode["bar"], "strict");
        // An older manager's mode reads as the contract has it.
        assert_eq!(mode_value(&old)["active"], "default");
        assert_eq!(mode_value(&old)["bar"], "full");
    }

    #[test]
    fn arguments_take_a_list_and_old_style_names() {
        let a = |v: &[&str]| parse_args(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let w = a(&["--events", "workspace,tabs"]).unwrap().unwrap();
        assert!(w.contains("workspace") && w.contains("tabs") && w.len() == 2);
        assert!(a(&["--json", "layout"])
            .unwrap()
            .unwrap()
            .contains("layout"));
        assert!(a(&["--events", "bogus"]).is_err());
        assert!(a(&["--help"]).unwrap().is_none());
        assert!(a(&[]).unwrap().unwrap().is_empty());
    }

    #[test]
    fn screens_are_read_with_and_without_the_late_fields() {
        let s = parse_screens("eDP-1\t0\t0\t1920\t0\t10\t0\ttile\t1080\n");
        assert_eq!(s[0].height, 1080);
        assert!(parse_screens("garbage\n").is_empty());
        assert_eq!(monitor_event(&s)["monitors"][0]["index"], 0);
    }
}
