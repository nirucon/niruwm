//! Session handoff support for `nirulink`: the layout of the session as data
//! (`session-dump`) and pending placements for windows that are about to map.
//!
//! - `_NIRUWM_COMMAND` 25 with `d[1]` = the caller's window: the manager
//!   writes the session as JSON (version 1) to `_NIRUWM_SESSION_DUMP` on
//!   that window.
//! - `_NIRUWM_COMMAND` 26 with `d[1]` = the caller's window: the request
//!   (JSON, version 1) is read from `_NIRUWM_PLACE` on that window; the
//!   answer ("ok N" or "error: …") goes to `_NIRUWM_PLACE_RESULT`.
//!
//! A pending placement is consumed by the first window that maps and
//! matches it: by `_NET_WM_PID` first, else by `WM_CLASS` in the order the
//! windows arrive. The window then goes straight to the workspace, screen
//! and (floating) rectangle the placement names, with no move after map.
//! Placements expire after their timeout (10 s by default); when the last
//! one is used or the timeout passes, the requested workspaces are shown and
//! the requested window is focused.
//!
//! Nothing here runs unless a placement is pending: the matching returns at
//! once on an empty list, and expiry rides on the existing one-second tick,
//! so an idle manager wakes up exactly as often as before.

use super::{PendingWindow, Wm};
use crate::config::Result;
use serde::Deserialize;
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::*;
use x11rb::wrapper::ConnectionExt as _;

/// Version of the dump and the placement request.
pub(crate) const VERSION: u32 = 1;
/// Upper bound on what one request may hold, so a broken caller cannot make
/// the manager keep an unbounded list.
const MAX_PLACEMENTS: usize = 256;
/// Default and bounds of the placement timeout.
const DEFAULT_TIMEOUT_MS: u64 = 10_000;
const MAX_TIMEOUT_MS: u64 = 60_000;
/// The request property is read up to 1 MiB (the length is in 32-bit units).
const MAX_REQUEST_WORDS: u32 = 1 << 18;

/// A rectangle relative to its monitor's top-left corner (outer size,
/// border included, like the manager's own client rectangles).
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
pub(crate) struct RelRect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// One window that is about to map.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub(crate) struct Placement {
    pub pid: Option<u32>,
    /// `WM_CLASS` class part (case does not matter).
    pub class: Option<String>,
    /// `WM_CLASS` instance part (exact).
    pub instance: Option<String>,
    pub monitor: usize,
    /// Workspace, 0-based on its monitor.
    pub tag: u32,
    pub floating: bool,
    pub fullscreen: bool,
    pub geometry: Option<RelRect>,
    pub focused: bool,
}

/// A workspace to show once the placements have settled.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub(crate) struct View {
    pub monitor: usize,
    pub tag: u32,
}

/// What `_NIRUWM_PLACE` holds.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub(crate) struct PlaceRequest {
    pub v: u32,
    pub timeout_ms: Option<u64>,
    pub placements: Vec<Placement>,
    pub view: Vec<View>,
    pub focus_monitor: Option<usize>,
}

/// Parse and bound a request. Unknown fields are ignored, so a newer
/// `nirulink` can talk to this manager.
pub(crate) fn parse_request(text: &str) -> std::result::Result<PlaceRequest, String> {
    let mut req: PlaceRequest =
        serde_json::from_str(text).map_err(|e| format!("invalid request: {e}"))?;
    if req.v == 0 {
        return Err("invalid request: no version".into());
    }
    // A placement that can match nothing would wait out the timeout and
    // could never be used.
    req.placements
        .retain(|p| p.pid.is_some() || p.class.is_some() || p.instance.is_some());
    req.placements.truncate(MAX_PLACEMENTS);
    Ok(req)
}

/// The timeout a request asked for, bounded.
pub(crate) fn timeout(req: &PlaceRequest) -> std::time::Duration {
    std::time::Duration::from_millis(
        req.timeout_ms
            .unwrap_or(DEFAULT_TIMEOUT_MS)
            .clamp(100, MAX_TIMEOUT_MS),
    )
}

/// Which pending placement a newly mapped window takes, if any.
///
/// `class` is `WM_CLASS` as the manager reads it ("instance\0class\0").
/// A placement naming the window's pid wins; otherwise the oldest placement
/// whose class and instance (where given) match.
pub(crate) fn match_placement(list: &[Placement], pid: Option<u32>, class: &str) -> Option<usize> {
    if list.is_empty() {
        return None;
    }
    if let Some(pid) = pid {
        if let Some(i) = list.iter().position(|p| p.pid == Some(pid)) {
            return Some(i);
        }
    }
    let mut parts = class.split('\0');
    let instance = parts.next().unwrap_or("");
    let class = parts.next().unwrap_or("");
    list.iter().position(|p| {
        (p.class.is_some() || p.instance.is_some())
            && p.class
                .as_deref()
                .map_or(true, |c| !c.is_empty() && c.eq_ignore_ascii_case(class))
            && p.instance.as_deref().map_or(true, |i| i == instance)
    })
}

/// Place a monitor-relative rectangle on a monitor, kept on that monitor.
pub(crate) fn absolute(rel: RelRect, monitor: crate::layout::Rect) -> crate::layout::Rect {
    let w = rel.w.clamp(1, u32::from(monitor.w.max(1))) as u16;
    let h = rel.h.clamp(1, u32::from(monitor.h.max(1))) as u16;
    let max_x = i32::from(monitor.w).saturating_sub(i32::from(w)).max(0);
    let max_y = i32::from(monitor.h).saturating_sub(i32::from(h)).max(0);
    let x = i32::from(monitor.x) + rel.x.clamp(0, max_x);
    let y = i32::from(monitor.y) + rel.y.clamp(0, max_y);
    crate::layout::Rect {
        x: x.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
        y: y.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
        w,
        h,
    }
}

/// The `.desktop` id a process was launched from, when its launcher said so
/// in the environment (GLib's `GIO_LAUNCHED_DESKTOP_FILE`).
fn desktop_id(pid: u32) -> Option<String> {
    let env = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
    env.split(|b| *b == 0).find_map(|var| {
        let value = var.strip_prefix(b"GIO_LAUNCHED_DESKTOP_FILE=")?;
        let path = String::from_utf8_lossy(value);
        let name = path.rsplit('/').next()?;
        let id = name.strip_suffix(".desktop").unwrap_or(name);
        (!id.is_empty()).then(|| id.to_string())
    })
}

impl Wm {
    /// The session as `nirulink` needs it to rebuild it elsewhere.
    pub(crate) fn session_dump(&self) -> serde_json::Value {
        use serde_json::json;
        let monitors: Vec<_> = self
            .monitors
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let tags: Vec<_> = m
                    .workspaces
                    .iter()
                    .enumerate()
                    .map(|(t, name)| {
                        let s = m.states.get(t).copied();
                        json!({
                            "name": name,
                            "layout": s.map(|s| s.layout.name()).unwrap_or("tile"),
                            "master_ratio": s.map(|s| s.master_ratio),
                            "nmaster": s.map(|s| s.nmaster),
                        })
                    })
                    .collect();
                json!({
                    "index": i,
                    "name": m.name,
                    "x": m.rect.x, "y": m.rect.y, "w": m.rect.w, "h": m.rect.h,
                    "active_tag": m.active,
                    "tags": tags,
                })
            })
            .collect();
        let mut stack: std::collections::HashMap<(usize, u32), usize> = Default::default();
        let mut windows = Vec::new();
        for c in &self.clients {
            // Part of the window manager, a dialog of another window, a
            // terminal hidden behind the program it started, or a window its
            // client withdrew: none of them is a program to start elsewhere.
            if self.scratch_owner(c.win).is_some()
                || c.parent.is_some()
                || c.swallowed_by.is_some()
                || self.withdrawn.contains(&c.win)
            {
                continue;
            }
            let mut parts = c.class.split('\0');
            let instance = parts.next().unwrap_or("").to_string();
            let class = parts.next().unwrap_or("").to_string();
            let origin = self
                .monitors
                .get(c.monitor)
                .map(|m| (i32::from(m.rect.x), i32::from(m.rect.y)))
                .unwrap_or((0, 0));
            let order = stack.entry((c.monitor, c.tag)).or_default();
            let position = *order;
            *order += 1;
            let exe = c.pid.and_then(|pid| {
                std::fs::read_link(format!("/proc/{pid}/exe"))
                    .ok()
                    .map(|p| p.to_string_lossy().to_string())
            });
            windows.push(json!({
                "wid": c.win,
                "class": class,
                "instance": instance,
                "title": self.window_title(c.win),
                "pid": c.pid,
                "command": c.pid.and_then(super::keys::command_line),
                "exe": exe,
                "desktop_id": c.pid.and_then(desktop_id),
                "monitor": c.monitor,
                "tag": c.tag,
                "floating": c.floating,
                "fullscreen": c.fullscreen,
                "sticky": c.sticky,
                "focused": self.focus == Some(c.win),
                "geometry": {
                    "x": i32::from(c.geom.x) - origin.0,
                    "y": i32::from(c.geom.y) - origin.1,
                    "w": c.geom.w,
                    "h": c.geom.h,
                },
                "stack": position,
            }));
        }
        json!({
            "v": VERSION,
            "wm": format!("NIRUWM {}", env!("CARGO_PKG_VERSION")),
            "focused_monitor": self.focused_monitor,
            "focus": self.focus,
            "monitors": monitors,
            "windows": windows,
        })
    }

    /// `_NIRUWM_COMMAND` 25: write the dump to the caller's window.
    pub(crate) fn session_dump_request(&mut self, requester: Window) -> Result<()> {
        let text = self.session_dump().to_string();
        let _ = self.c.change_property8(
            PropMode::REPLACE,
            requester,
            self.atom("_NIRUWM_SESSION_DUMP"),
            self.atom("UTF8_STRING"),
            text.as_bytes(),
        );
        self.c.flush()?;
        Ok(())
    }

    /// `_NIRUWM_COMMAND` 26: take placements from the caller's window.
    pub(crate) fn place_request(&mut self, requester: Window) -> Result<()> {
        let text = self
            .c
            .get_property(
                true,
                requester,
                self.atom("_NIRUWM_PLACE"),
                AtomEnum::ANY,
                0,
                MAX_REQUEST_WORDS,
            )
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| String::from_utf8_lossy(&r.value).to_string())
            .unwrap_or_default();
        let answer = match parse_request(&text) {
            Ok(req) => {
                let n = req.placements.len();
                self.add_placements(req);
                eprintln!("niruwm: handoff: {n} placement(s) pending");
                format!("ok {n}")
            }
            Err(e) => format!("error: {e}"),
        };
        let _ = self.c.change_property8(
            PropMode::REPLACE,
            requester,
            self.atom("_NIRUWM_PLACE_RESULT"),
            self.atom("UTF8_STRING"),
            answer.as_bytes(),
        );
        self.c.flush()?;
        Ok(())
    }

    pub(crate) fn add_placements(&mut self, req: PlaceRequest) {
        let deadline = std::time::Instant::now() + timeout(&req);
        let room = MAX_PLACEMENTS.saturating_sub(self.pending_placements.len());
        self.pending_placements
            .extend(req.placements.into_iter().take(room));
        if !req.view.is_empty() {
            self.placement_view = req.view;
        }
        if req.focus_monitor.is_some() {
            self.placement_focus_monitor = req.focus_monitor;
        }
        self.placement_deadline = Some(match self.placement_deadline {
            Some(old) if old > deadline => old,
            _ => deadline,
        });
    }

    /// The pending placement for a window that is being managed, as the
    /// same record a session restore uses. Scratchpads and dialogs never
    /// take one.
    pub(crate) fn take_placement(
        &mut self,
        pid: Option<u32>,
        class: &str,
        skip: bool,
    ) -> Option<PendingWindow> {
        self.placement_deadline?;
        if skip {
            return None;
        }
        let index = match_placement(&self.pending_placements, pid, class)?;
        let p = self.pending_placements.remove(index);
        let monitor = p.monitor.min(self.monitors.len().saturating_sub(1));
        let max_tag = self
            .monitors
            .get(monitor)
            .map(|m| m.workspaces.len().saturating_sub(1) as u32)
            .unwrap_or(0);
        let geom = p
            .geometry
            .and_then(|g| self.monitors.get(monitor).map(|m| absolute(g, m.rect)));
        Some(PendingWindow {
            tag: p.tag.min(max_tag),
            monitor,
            floating: p.floating,
            focused: p.focused,
            geom,
            fullscreen: p.fullscreen,
            handoff: true,
        })
    }

    /// Give a just-managed, placed window the rest of its placement: the
    /// floating rectangle and fullscreen.
    pub(crate) fn apply_placement(&mut self, w: Window, p: &PendingWindow) -> Result<()> {
        if !p.handoff {
            return Ok(());
        }
        if let Some(geom) = p.geom {
            if let Some(c) = self.clients.iter_mut().find(|c| c.win == w) {
                if c.floating {
                    c.geom = c.size_hints.clamp(geom);
                }
            }
        }
        if p.fullscreen {
            let full = self.atom("_NET_WM_STATE_FULLSCREEN");
            if let Some(c) = self.clients.iter_mut().find(|c| c.win == w) {
                c.fullscreen = true;
            }
            self.prop(w, "_NET_WM_STATE", AtomEnum::ATOM.into(), &[full])?;
            self.c
                .configure_window(w, &ConfigureWindowAux::new().border_width(0))?;
        }
        if p.focused {
            self.placement_focus = Some(w);
        }
        Ok(())
    }

    /// Settle the placements on the one-second tick once their time is up.
    pub(crate) fn finish_placements_if_due(&mut self) -> Result<()> {
        if let Some(deadline) = self.placement_deadline {
            if std::time::Instant::now() >= deadline {
                self.finish_placements()?;
            }
        }
        Ok(())
    }

    /// Stop waiting for placed windows: show the requested workspaces and
    /// focus the window that had the focus on the source.
    pub(crate) fn finish_placements(&mut self) -> Result<()> {
        if self.placement_deadline.take().is_none() {
            return Ok(());
        }
        self.pending_placements.clear();
        let views = std::mem::take(&mut self.placement_view);
        for v in views {
            if let Some(m) = self.monitors.get_mut(v.monitor) {
                m.active = (v.tag as usize).min(m.workspaces.len().saturating_sub(1));
            }
        }
        if let Some(monitor) = self.placement_focus_monitor.take() {
            if monitor < self.monitors.len() {
                self.focused_monitor = monitor;
            }
        }
        let focus = self.placement_focus.take();
        if let Some(c) = focus.and_then(|w| self.clients.iter().find(|c| c.win == w)) {
            // The focused window's screen and workspace win over the list.
            let (monitor, tag) = (c.monitor, c.tag);
            self.focused_monitor = monitor;
            if let Some(m) = self.monitors.get_mut(monitor) {
                m.active = (tag as usize).min(m.workspaces.len().saturating_sub(1));
            }
        }
        self.publish_layout_readonly()?;
        self.arrange()?;
        if let Some(w) = focus.filter(|w| self.clients.iter().any(|c| c.win == *w)) {
            self.set_focus(w)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: Option<u32>, class: Option<&str>, instance: Option<&str>) -> Placement {
        Placement {
            pid,
            class: class.map(str::to_string),
            instance: instance.map(str::to_string),
            ..Default::default()
        }
    }

    #[test]
    fn pid_wins_over_order() {
        let list = vec![
            p(Some(10), Some("XTerm"), None),
            p(Some(11), Some("XTerm"), None),
        ];
        assert_eq!(match_placement(&list, Some(11), "xterm\0XTerm\0"), Some(1));
        // A forked program reports another pid: class, oldest first.
        assert_eq!(match_placement(&list, Some(99), "xterm\0XTerm\0"), Some(0));
        assert_eq!(match_placement(&list, None, "xterm\0XTerm\0"), Some(0));
    }

    #[test]
    fn class_and_instance_must_both_match_when_given() {
        let list = vec![
            p(None, Some("xclock"), Some("left")),
            p(None, None, Some("right")),
        ];
        assert_eq!(match_placement(&list, None, "right\0XClock\0"), Some(1));
        assert_eq!(match_placement(&list, None, "left\0XClock\0"), Some(0));
        assert_eq!(match_placement(&list, None, "other\0XClock\0"), None);
        assert_eq!(match_placement(&list, None, ""), None);
        assert_eq!(match_placement(&[], Some(1), "a\0b\0"), None);
    }

    #[test]
    fn requests_ignore_unknown_fields_and_drop_unmatchable_entries() {
        let req = parse_request(
            r#"{"v":1,"future":true,"timeout_ms":5,"placements":[
                {"class":"XTerm","tag":3,"geometry":{"x":1,"y":2,"w":3,"h":4},"extra":1},
                {"tag":2}
            ],"view":[{"monitor":0,"tag":3}]}"#,
        )
        .unwrap();
        assert_eq!(req.placements.len(), 1);
        assert_eq!(req.placements[0].tag, 3);
        assert_eq!(
            req.placements[0].geometry,
            Some(RelRect {
                x: 1,
                y: 2,
                w: 3,
                h: 4
            })
        );
        assert_eq!(timeout(&req), std::time::Duration::from_millis(100));
        assert!(parse_request("{}").is_err());
        assert!(parse_request("not json").is_err());
        let many: Vec<String> = (0..300).map(|i| format!(r#"{{"pid":{i}}}"#)).collect();
        let req =
            parse_request(&format!(r#"{{"v":1,"placements":[{}]}}"#, many.join(","))).unwrap();
        assert_eq!(req.placements.len(), MAX_PLACEMENTS);
        assert_eq!(timeout(&req), std::time::Duration::from_secs(10));
    }

    #[test]
    fn a_rectangle_stays_on_its_monitor() {
        let m = crate::layout::Rect {
            x: 1920,
            y: 0,
            w: 1280,
            h: 1024,
        };
        let r = absolute(
            RelRect {
                x: 100,
                y: 50,
                w: 400,
                h: 300,
            },
            m,
        );
        assert_eq!((r.x, r.y, r.w, r.h), (2020, 50, 400, 300));
        // Saved on a bigger screen: shrunk and pushed back inside.
        let r = absolute(
            RelRect {
                x: 2000,
                y: -40,
                w: 5000,
                h: 300,
            },
            m,
        );
        assert_eq!((r.x, r.y, r.w, r.h), (1920, 0, 1280, 300));
        let r = absolute(
            RelRect {
                x: 1200,
                y: 1000,
                w: 200,
                h: 100,
            },
            m,
        );
        assert_eq!((r.x, r.y), (1920 + 1080, 924));
    }
}
