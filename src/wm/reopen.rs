//! Reopen the last closed window (Super+Shift+T, `reopen_closed`,
//! `niructl reopen-closed`; NIRUWM 0.49).
//!
//! When a window is managed, the command line (`/proc/PID/cmdline` of its
//! `_NET_WM_PID`) and working directory (`/proc/PID/cwd`) of its program are
//! noted: the process may be gone by the time the window is. When the window
//! is destroyed, an entry with that command, its screen, workspace and
//! floating state goes on a stack of the last [`CAPACITY`] closed windows.
//! The key pops the newest entry, starts the command again in its directory
//! and places the window it maps on the remembered workspace through a
//! one-shot handoff placement (`handoff.rs`): matched by pid, else by
//! `WM_CLASS`, for [`PLACE_TIMEOUT_MS`]. Each press goes one further back;
//! a popped entry is gone, so a second press never starts the same entry
//! twice.
//!
//! Not remembered: windows without a pid or a usable command (a shell or
//! interpreter wrapper), dialogs and other transients, scratchpads, the
//! window manager's own processes and the NIRUX suite's overlays (lock,
//! screensaver, demo, launcher, bar, notifications and the like).
//!
//! The list is kept in memory and mirrored to `_NIRUWM_CLOSED` on the root
//! window (JSON, newest first) for `niructl closed`. A manager started again
//! in the same X session (`niructl restart-wm`, or after a crash) reads it
//! back, so a restart keeps the list; a new login starts empty.

use super::{handoff, Wm};
use crate::config::Result;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use x11rb::protocol::xproto::*;

/// How many closed windows are remembered.
pub(crate) const CAPACITY: usize = 10;
/// How long the reopened program has to map its window.
const PLACE_TIMEOUT_MS: u64 = 10_000;
/// The root property that mirrors the list.
pub(crate) const PROPERTY: &str = "_NIRUWM_CLOSED";
/// Its schema version.
const VERSION: u32 = 1;

/// Programs and window classes that are part of the desktop itself, not
/// windows a person closes and wants back. Matched against either part of
/// `WM_CLASS` and the program's file name, in any case.
const SUITE_OVERLAYS: &[&str] = &[
    "niruwm",
    "niructl",
    "nirubar",
    "niruidle",
    "nirulock",
    "niruscreensaver",
    "nirudemo",
    "nirulauncher",
    "nirupanel",
    "nirunotify",
    "niruosd",
    "nirushot",
    "niruclip",
    "niruclipboard",
    "nirudictate",
    "nirulayout",
    "nirugestured",
    "nirusplash",
    "nirulogin",
    "niru-sessiond",
    "niru-agent",
    "niruthemeselector",
    "niruwallpaper",
    "nirupres",
    "niruio",
    "slock",
    "xsecurelock",
    "i3lock",
];

/// What a managed window's program was started with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Launch {
    pub pid: u32,
    pub command: Vec<String>,
    pub cwd: Option<String>,
}

/// One closed window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Closed {
    pub command: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    /// Screen index and RandR output name when it closed.
    pub monitor: usize,
    #[serde(default)]
    pub monitor_name: String,
    /// Workspace, 0-based on its screen.
    pub tag: u32,
    #[serde(default)]
    pub floating: bool,
    /// `WM_CLASS` parts, for placing a program that forks.
    #[serde(default)]
    pub instance: String,
    #[serde(default)]
    pub class: String,
    #[serde(default)]
    pub pid: u32,
    /// Unix seconds.
    #[serde(default)]
    pub closed_at: u64,
}

/// `_NIRUWM_CLOSED`.
#[derive(Debug, Serialize, Deserialize)]
struct Published {
    v: u32,
    closed: Vec<Closed>,
}

/// The stack of closed windows, newest first, at most [`CAPACITY`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct History {
    entries: VecDeque<Closed>,
}

impl History {
    /// Remember a closed window. One process closing several windows at
    /// once (a program that quits) leaves one entry: starting it again
    /// brings its windows back, starting it twice would not.
    pub(crate) fn push(&mut self, entry: Closed) {
        if entry.pid != 0 {
            self.entries
                .retain(|e| !(e.pid == entry.pid && e.command == entry.command));
        }
        self.entries.push_front(entry);
        self.entries.truncate(CAPACITY);
    }

    /// The newest entry, taken off the stack.
    pub(crate) fn pop(&mut self) -> Option<Closed> {
        self.entries.pop_front()
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn iter(&self) -> impl Iterator<Item = &Closed> {
        self.entries.iter()
    }

    /// The list as published on the root window.
    pub(crate) fn to_json(&self) -> String {
        serde_json::to_string(&Published {
            v: VERSION,
            closed: self.entries.iter().cloned().collect(),
        })
        .unwrap_or_default()
    }

    /// A list a previous manager published; anything unreadable is empty.
    pub(crate) fn from_json(text: &str) -> Self {
        let mut history = Self::default();
        if let Ok(published) = serde_json::from_str::<Published>(text) {
            if published.v == VERSION {
                for entry in published.closed.into_iter().take(CAPACITY) {
                    if !entry.command.is_empty() {
                        history.entries.push_back(entry);
                    }
                }
            }
        }
        history
    }
}

/// Reopen state of the window manager.
#[derive(Debug, Default)]
pub(crate) struct Reopen {
    /// Managed windows and what their program was started with.
    pub launches: std::collections::HashMap<Window, Launch>,
    pub history: History,
}

/// A command line as `/proc/PID/cmdline` holds it. A program that rewrote
/// its title into one space-separated string is split again.
pub(crate) fn parse_command(raw: &[u8]) -> Option<Vec<String>> {
    let mut parts = super::keys::parse_command_line(raw)?;
    if parts.len() == 1 && parts[0].contains(' ') && !std::path::Path::new(&parts[0]).exists() {
        parts = parts[0].split_whitespace().map(str::to_string).collect();
    }
    let program = parts.first()?;
    if is_suite_overlay("", program) {
        return None;
    }
    Some(parts)
}

/// Whether a window (by `WM_CLASS`, "instance\0class\0") or a program is
/// part of the desktop itself.
pub(crate) fn is_suite_overlay(class: &str, program: &str) -> bool {
    let name = program.rsplit('/').next().unwrap_or(program);
    std::iter::once(name)
        .chain(class.split('\0'))
        .filter(|part| !part.is_empty())
        .any(|part| {
            SUITE_OVERLAYS
                .iter()
                .any(|overlay| overlay.eq_ignore_ascii_case(part))
        })
}

/// `WM_CLASS` ("instance\0class\0") as its two parts.
fn class_parts(class: &str) -> (String, String) {
    let mut parts = class.split('\0');
    let instance = parts.next().unwrap_or("").to_string();
    let class = parts.next().unwrap_or("").to_string();
    (instance, class)
}

/// Whether the program of a command can be started: an existing file for
/// a path (relative to `cwd` when relative), else a name in `PATH`.
fn present(program: &str, cwd: Option<&str>) -> bool {
    if program.contains('/') {
        let path = std::path::Path::new(program);
        if path.is_absolute() {
            return path.is_file();
        }
        return cwd.is_some_and(|dir| std::path::Path::new(dir).join(path).is_file());
    }
    super::keys::which(program)
}

impl Wm {
    /// Note what a just-managed window's program was started with.
    pub(crate) fn note_launch(&mut self, w: Window) {
        if !self.cfg.reopen.enabled {
            return;
        }
        let Some(c) = self.clients.iter().find(|c| c.win == w) else {
            return;
        };
        // A dialog is not a program to start again; its application is.
        if c.parent.is_some() || c.guest_of.is_some() || c.orphan {
            return;
        }
        let Some(pid) = c.pid.filter(|pid| *pid != 0 && *pid != std::process::id()) else {
            return;
        };
        if is_suite_overlay(&c.class, "") {
            return;
        }
        let Some(command) = std::fs::read(format!("/proc/{pid}/cmdline"))
            .ok()
            .and_then(|raw| parse_command(&raw))
        else {
            return;
        };
        let cwd = std::fs::read_link(format!("/proc/{pid}/cwd"))
            .ok()
            .map(|p| p.to_string_lossy().into_owned());
        self.reopen.launches.insert(w, Launch { pid, command, cwd });
    }

    /// A managed window is being destroyed: remember it, unless it is
    /// something that is not reopened. Call before `unmanage`.
    pub(crate) fn note_closed(&mut self, w: Window) {
        let Some(launch) = self.reopen.launches.remove(&w) else {
            return;
        };
        if !self.cfg.reopen.enabled {
            return;
        }
        let Some(c) = self.clients.iter().find(|c| c.win == w) else {
            return;
        };
        if c.parent.is_some() || c.guest_of.is_some() || c.orphan || c.scratch.is_some() {
            return;
        }
        if self.scratch_owner(w).is_some() {
            return;
        }
        // A scratchpad command started as an ordinary window is the
        // scratchpad key's business.
        if self
            .cfg
            .scratchpad
            .commands()
            .any(|command| command == launch.command.as_slice())
        {
            return;
        }
        let (instance, class) = class_parts(&c.class);
        let entry = Closed {
            command: launch.command,
            cwd: launch.cwd,
            monitor: c.monitor,
            monitor_name: c.monitor_name.clone(),
            tag: c.tag,
            floating: c.floating,
            instance,
            class,
            pid: launch.pid,
            closed_at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
        };
        self.reopen.history.push(entry);
        self.publish_closed();
    }

    /// Super+Shift+T: start the newest closed window again on its
    /// workspace. Each call takes one entry off the stack.
    pub(crate) fn reopen_closed(&mut self) -> Result<()> {
        if !self.cfg.reopen.enabled {
            self.do_problem = Some("reopening closed windows is off ([reopen] enabled)".into());
            return Ok(());
        }
        let Some(entry) = self.reopen.history.pop() else {
            self.do_problem = Some("no closed window to reopen".into());
            return Ok(());
        };
        self.publish_closed();
        let program = entry.command[0].clone();
        let cwd = entry
            .cwd
            .clone()
            .filter(|dir| std::path::Path::new(dir).is_dir());
        if !present(&program, cwd.as_deref()) {
            let body = format!("{program} is not installed any more");
            eprintln!("niruwm: reopen: {body}");
            self.spawn_detached(&[
                "notify-send".into(),
                "-a".into(),
                "NIRUWM".into(),
                "Cannot reopen the window".into(),
                body.clone(),
            ]);
            self.do_problem = Some(body);
            return Ok(());
        }
        let Some(pid) = self.spawn_owned_in(&entry.command, cwd.as_deref()) else {
            self.do_problem = Some(format!("{program} did not start"));
            return Ok(());
        };
        // The screen by name first: RandR may have numbered them anew.
        let monitor = self
            .monitors
            .iter()
            .position(|m| !entry.monitor_name.is_empty() && m.name == entry.monitor_name)
            .unwrap_or(entry.monitor);
        eprintln!(
            "niruwm: reopen {} (pid {pid}) on screen {monitor}, workspace {}",
            entry.command.join(" "),
            entry.tag + 1
        );
        let request = handoff::PlaceRequest {
            v: 1,
            timeout_ms: Some(PLACE_TIMEOUT_MS),
            placements: vec![handoff::Placement {
                pid: Some(pid),
                class: (!entry.class.is_empty()).then(|| entry.class.clone()),
                instance: (!entry.instance.is_empty()).then(|| entry.instance.clone()),
                monitor,
                tag: entry.tag,
                floating: entry.floating,
                fullscreen: false,
                geometry: None,
                focused: true,
            }],
            view: Vec::new(),
            focus_monitor: None,
        };
        self.add_placements(request);
        Ok(())
    }

    /// Mirror the list to `_NIRUWM_CLOSED` for `niructl closed`.
    pub(crate) fn publish_closed(&mut self) {
        let json = self.reopen.history.to_json();
        let utf8 = self.atom("UTF8_STRING");
        if let Err(e) = self.publish_root8(PROPERTY, utf8, json.as_bytes()) {
            eprintln!("niruwm: could not publish the closed windows: {e}");
        }
    }

    /// Take over the list a previous manager in this X session left, or
    /// clear it when the feature is off.
    pub(crate) fn adopt_closed(&mut self) {
        if self.cfg.reopen.enabled {
            let text = self
                .c
                .get_property(
                    false,
                    self.root,
                    self.atom(PROPERTY),
                    AtomEnum::ANY,
                    0,
                    1 << 16,
                )
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .map(|reply| String::from_utf8_lossy(&reply.value).into_owned())
                .unwrap_or_default();
            self.reopen.history = History::from_json(&text);
        } else {
            self.reopen.history.clear();
        }
        self.publish_closed();
    }

    /// `[reopen] enabled` changed on a reload.
    pub(crate) fn reopen_config_changed(&mut self, was_enabled: bool) {
        if !self.cfg.reopen.enabled {
            self.reopen.launches.clear();
            if !self.reopen.history.is_empty() {
                self.reopen.history.clear();
                self.publish_closed();
            }
        } else if !was_enabled {
            // Turned on: the windows that are open now count as well.
            let open: Vec<Window> = self.clients.iter().map(|c| c.win).collect();
            for w in open {
                self.note_launch(w);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn closed(command: &str, pid: u32, tag: u32) -> Closed {
        Closed {
            command: command.split(' ').map(str::to_string).collect(),
            cwd: Some("/tmp".into()),
            monitor: 0,
            monitor_name: "DP-1".into(),
            tag,
            floating: false,
            instance: "xterm".into(),
            class: "XTerm".into(),
            pid,
            closed_at: 1,
        }
    }

    #[test]
    fn the_newest_comes_back_first_and_each_entry_once() {
        let mut h = History::default();
        h.push(closed("xterm", 10, 0));
        h.push(closed("mpv film.mkv", 11, 2));
        h.push(closed("gimp", 12, 4));
        assert_eq!(h.pop().unwrap().command, vec!["gimp"]);
        assert_eq!(h.pop().unwrap().tag, 2);
        assert_eq!(h.pop().unwrap().command, vec!["xterm"]);
        assert!(h.pop().is_none(), "a popped entry is gone");
        assert!(h.pop().is_none());
    }

    #[test]
    fn only_the_last_ten_are_kept() {
        let mut h = History::default();
        for n in 0..25u32 {
            h.push(closed(&format!("prog{n}"), 100 + n, n % 9));
        }
        assert_eq!(h.len(), CAPACITY);
        assert_eq!(h.iter().next().unwrap().command, vec!["prog24"]);
        assert_eq!(h.iter().last().unwrap().command, vec!["prog15"]);
    }

    #[test]
    fn one_process_closing_several_windows_is_one_entry() {
        let mut h = History::default();
        h.push(closed("gimp", 50, 1));
        h.push(closed("xterm", 51, 0));
        // GIMP quits: both its windows close, the newest place wins.
        h.push(closed("gimp", 50, 3));
        assert_eq!(h.len(), 2);
        assert_eq!(h.iter().next().unwrap().tag, 3);
        // Two separate terminals with the same command are two entries.
        h.push(closed("xterm", 52, 0));
        assert_eq!(h.len(), 3);
    }

    #[test]
    fn the_list_survives_a_restart_through_json() {
        let mut h = History::default();
        h.push(closed("xterm -title one", 1, 2));
        h.push(closed("mpv x.mkv", 2, 0));
        let back = History::from_json(&h.to_json());
        assert_eq!(back, h);
        assert_eq!(History::from_json("").len(), 0);
        assert_eq!(History::from_json("{\"v\":99,\"closed\":[]}").len(), 0);
        assert_eq!(
            History::from_json("{\"v\":1,\"closed\":[{\"command\":[],\"monitor\":0,\"tag\":0}]}")
                .len(),
            0,
            "an entry without a command is dropped"
        );
    }

    #[test]
    fn command_lines_are_nul_separated() {
        assert_eq!(
            parse_command(b"/usr/bin/xterm\0-title\0two words\0-e\0top\0"),
            Some(vec![
                "/usr/bin/xterm".to_string(),
                "-title".into(),
                "two words".into(),
                "-e".into(),
                "top".into()
            ])
        );
        assert_eq!(
            parse_command(b"mpv\0film.mkv"),
            Some(vec!["mpv".to_string(), "film.mkv".into()])
        );
        assert_eq!(parse_command(b""), None);
        assert_eq!(parse_command(b"\0\0"), None);
    }

    #[test]
    fn a_rewritten_title_is_split_again() {
        assert_eq!(
            parse_command(b"/no/such/electron-app --flag value\0"),
            Some(vec![
                "/no/such/electron-app".to_string(),
                "--flag".into(),
                "value".into()
            ])
        );
    }

    #[test]
    fn wrappers_and_suite_overlays_are_not_reopened() {
        for raw in [
            &b"sh\0-c\0foo\0"[..],
            b"/bin/bash\0script.sh\0",
            b"python3\0app.py\0",
            b"/usr/bin/perl\0x\0",
            b"/home/u/.local/bin/nirulock\0--reason\0manual\0",
            b"nirulauncher\0--apps\0",
            b"niruscreensaver\0",
            b"nirudemo\0",
            b"nirubar\0--all-monitors\0",
        ] {
            assert_eq!(parse_command(raw), None, "{}", String::from_utf8_lossy(raw));
        }
        assert!(is_suite_overlay("nirunotify\0NiruNotify\0", "x"));
        assert!(is_suite_overlay("", "/usr/bin/NIRUWM"));
        assert!(!is_suite_overlay("nirufm\0NiruFM\0", "nirufm"));
        assert!(!is_suite_overlay("xterm\0XTerm\0", "xterm"));
    }

    #[test]
    fn a_relative_program_needs_its_directory() {
        let dir = std::env::temp_dir().join(format!("niruwm-reopen-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::write(dir.join("bin/tool"), "").unwrap();
        let d = dir.to_string_lossy().into_owned();
        assert!(present("./bin/tool", Some(&d)));
        assert!(!present("./bin/tool", None));
        assert!(present(&format!("{d}/bin/tool"), None));
        assert!(!present(&format!("{d}/bin/gone"), None));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
