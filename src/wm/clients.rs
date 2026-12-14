use super::*;

/// Whether a client takes a tile on screen `monitor` showing workspace
/// `active`. Floating, fullscreen and withdrawn windows do not, and neither
/// does any scratchpad, shown or hidden: a scratchpad is never a workspace
/// member, so showing or hiding one cannot move or resize a tiled window.
/// `area` with `gap` pixels taken off every side (at most an eighth of it).
fn inset(area: Rect, gap: u16) -> Rect {
    let g = gap.min(area.w / 8).min(area.h / 8);
    Rect {
        x: area.x + g as i16,
        y: area.y + g as i16,
        w: area.w.saturating_sub(g * 2).max(1),
        h: area.h.saturating_sub(g * 2).max(1),
    }
}

pub(crate) fn tiles(c: &Client, monitor: usize, active: u32, withdrawn: &HashSet<Window>) -> bool {
    c.monitor == monitor
        && (c.tag == active || c.sticky)
        && !c.floating
        && !c.fullscreen
        && c.scratch.is_none()
        && c.swallowed_by.is_none()
        && !withdrawn.contains(&c.win)
}

fn suppress_transient(withdrawn: &HashSet<Window>, parent: Option<Window>) -> bool {
    parent.is_some_and(|parent| withdrawn.contains(&parent))
}

/// How long a window that looks like a tray icon waits for a tray to take
/// it before it is managed like any other window.
pub(crate) const TRAY_DOCK_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

/// How long after its program lost the focus a dialog of a hidden group
/// leader still counts as opened by the user.
const FOCUS_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// Whether a window that asks to be mapped looks like a tray icon waiting
/// for the tray: `_XEMBED_INFO`, no window type but NORMAL, no transient
/// parent, and icon sized (at most 128 pixels each way). Qt sets
/// `_XEMBED_INFO` on every window, so a Qt dialog (a type, a transient
/// parent) or main window (its size) is not mistaken for one.
pub(crate) fn tray_icon_like(
    xembed: bool,
    special_type: bool,
    transient: bool,
    (width, height): (u16, u16),
) -> bool {
    xembed && !special_type && !transient && width <= 128 && height <= 128
}

/// The program with process `pid` is in use: one of its windows has the
/// focus, or had it less than `FOCUS_GRACE` ago.
fn same_program_in_use(
    pid: u32,
    focused_pid: Option<u32>,
    seen: Option<(u32, std::time::Instant)>,
    now: std::time::Instant,
) -> bool {
    focused_pid == Some(pid)
        || seen.is_some_and(|(seen_pid, at)| {
            seen_pid == pid && now.saturating_duration_since(at) <= FOCUS_GRACE
        })
}

impl Wm {
    pub(crate) fn values(&self, w: Window, n: &str) -> Vec<u32> {
        self.c
            .get_property(false, w, self.atom(n), AtomEnum::ANY, 0, 64)
            .ok()
            .and_then(|r| r.reply().ok())
            .and_then(|r| r.value32().map(|v| v.collect()))
            .unwrap_or_default()
    }

    /// `_NIRUWM_KEEP_MAPPED` is CARDINAL 1 on the window.
    pub(crate) fn keep_mapped_property(&self, w: Window) -> bool {
        crate::present::parse_property(&self.values(w, "_NIRUWM_KEEP_MAPPED"))
    }

    fn size_hints(&self, w: Window) -> SizeHints {
        let Ok(cookie) = self.c.get_property(
            false,
            w,
            AtomEnum::WM_NORMAL_HINTS,
            AtomEnum::WM_SIZE_HINTS,
            0,
            18,
        ) else {
            return SizeHints::default();
        };
        let Ok(reply) = cookie.reply() else {
            return SizeHints::default();
        };
        match x11rb::properties::WmSizeHints::from_reply(&reply) {
            Ok(Some(hints)) => SizeHints::from_wm(&hints),
            _ => SizeHints::default(),
        }
    }

    /// Whether WM_NORMAL_HINTS says the program (or the user) chose the
    /// window's position (PPosition or USPosition).
    fn position_hinted(&self, w: Window) -> bool {
        self.c
            .get_property(
                false,
                w,
                AtomEnum::WM_NORMAL_HINTS,
                AtomEnum::WM_SIZE_HINTS,
                0,
                18,
            )
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .and_then(|reply| {
                x11rb::properties::WmSizeHints::from_reply(&reply)
                    .ok()
                    .flatten()
            })
            .is_some_and(|hints| hints.position.is_some())
    }

    fn has_protocol(&self, w: Window, protocol: &str) -> bool {
        self.values(w, "WM_PROTOCOLS")
            .contains(&self.atom(protocol))
    }

    fn window_types(&self, w: Window) -> Vec<u32> {
        self.values(w, "_NET_WM_WINDOW_TYPE")
    }

    fn tray_activation_recent(&self) -> bool {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or(0);
        self.values(self.root, "_NIRU_TRAY_ACTIVATE")
            .first()
            .copied()
            .map(|stamp| u64::from(stamp) != 0 && now.saturating_sub(u64::from(stamp)) <= 5)
            .unwrap_or(false)
    }

    /// A modal dialog waits for an answer, so it is shown even when its
    /// transient parent is hidden. Qt points every parentless dialog at its
    /// never-mapped group leader: the Nextcloud account wizard and its folder
    /// chooser came up invisible because they looked like tray popups.
    fn modal(&self, w: Window) -> bool {
        self.values(w, "_NET_WM_STATE")
            .contains(&self.atom("_NET_WM_STATE_MODAL"))
    }

    fn orphan_transient(&self, parent: Option<Window>) -> bool {
        let Some(parent) = parent else { return false };
        if self.clients.iter().any(|client| client.win == parent) {
            return false;
        }
        self.c
            .get_window_attributes(parent)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|attrs| attrs.map_state != MapState::VIEWABLE)
            .unwrap_or(true)
    }

    /// A window that belongs inside another one: a tray icon docked in the
    /// bar (XEmbed), or anything an application put into a window of its
    /// own. This WM has no frames, so all of its clients are children of
    /// the root window.
    pub(crate) fn embedded(&self, w: Window) -> bool {
        self.c
            .query_tree(w)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .is_some_and(|tree| tree.parent != self.root)
    }

    /// A tray icon waiting for a tray to take it (XEmbed). Managing one made
    /// it a tile of its own and hid it from the bar on other workspaces.
    ///
    /// `_XEMBED_INFO` alone does not say so: Qt puts it on every window it
    /// creates, and 0.37.12 to 0.37.16 left every new Qt window (all of the
    /// Nextcloud client's) unmapped for that reason. See `tray_icon_like`.
    fn tray_icon(&self, w: Window, transient: Option<Window>, types: &[u32]) -> bool {
        let atom = self.atom("_XEMBED_INFO");
        let xembed = self
            .c
            .get_property(false, w, atom, AtomEnum::ANY, 0, 2)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .is_some_and(|reply| reply.type_ != u32::from(AtomEnum::NONE));
        if !xembed {
            return false;
        }
        let normal = self.atom("_NET_WM_WINDOW_TYPE_NORMAL");
        let size = self
            .c
            .get_geometry(w)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|g| (g.width, g.height))
            .unwrap_or((0, 0));
        tray_icon_like(
            xembed,
            types.iter().any(|t| *t != normal),
            transient.is_some(),
            size,
        )
    }

    /// A tray popup rather than a dialog: frameless (Qt marks those with
    /// `_KDE_NET_WM_WINDOW_TYPE_OVERRIDE`), a menu/popup type, or kept out
    /// of the task bar and pager.
    fn popup_like(&self, w: Window, types: &[u32]) -> bool {
        let popup_types = [
            "_KDE_NET_WM_WINDOW_TYPE_OVERRIDE",
            "_NET_WM_WINDOW_TYPE_POPUP_MENU",
            "_NET_WM_WINDOW_TYPE_DROPDOWN_MENU",
            "_NET_WM_WINDOW_TYPE_MENU",
            "_NET_WM_WINDOW_TYPE_UTILITY",
        ];
        if types
            .iter()
            .any(|t| popup_types.iter().any(|name| self.atom(name) == *t))
        {
            return true;
        }
        let skip = self.atom("_NET_WM_STATE_SKIP_TASKBAR");
        self.values(w, "_NET_WM_STATE").contains(&skip)
    }

    /// Remember which process has the focus now, so a dialog it opens right
    /// after it lost the focus (its tray popup closing as the Settings
    /// button opens the settings) still counts as asked for.
    pub(crate) fn note_focus_seen(&mut self) {
        let pid = self
            .focus
            .and_then(|f| self.clients.iter().find(|c| c.win == f))
            .and_then(|c| c.pid);
        if let Some(pid) = pid {
            self.focus_pid_seen = Some((pid, std::time::Instant::now()));
        }
    }

    /// A dialog of a hidden group leader (Qt's never-mapped leader window)
    /// may show: the user clicked a tray icon just now, it is modal, or its
    /// own program has (or just had) the focus, so the user opened it from
    /// one of that program's windows.
    fn orphan_may_show(&self, w: Window) -> bool {
        if self.tray_activation_recent() || self.modal(w) {
            return true;
        }
        let Some(pid) = self.window_pid(w) else {
            return false;
        };
        let focused_pid = self
            .focus
            .and_then(|f| self.clients.iter().find(|c| c.win == f))
            .and_then(|c| c.pid);
        same_program_in_use(
            pid,
            focused_pid,
            self.focus_pid_seen,
            std::time::Instant::now(),
        )
    }

    /// Keep a window off the screen that its client mapped, and tell the
    /// client: a toolkit that is not told keeps believing the window is
    /// shown, and its next show() does nothing at all (Qt returns early for
    /// a visible window), so the window could never come back. A client
    /// that takes WM_DELETE_WINDOW closes it; the next show() is then a new
    /// map request. `ask_close` is false where closing would lose work (a
    /// dialog of a main window its client withdrew).
    fn keep_off_screen(&mut self, w: Window, why: &str, ask_close: bool) -> Result<()> {
        let _ = self.c.unmap_window(w);
        // Not managed, so not shown again by the server should this manager
        // crash (a popup dismissed after it was managed is in the save-set).
        let _ = self.prop(w, "WM_STATE", self.atom("WM_STATE"), &[0, 0]);
        let _ = self.c.change_save_set(SetMode::DELETE, w);
        let asked = ask_close && self.has_protocol(w, "WM_DELETE_WINDOW");
        if asked {
            self.send_delete(w)?;
        }
        if !self.clients.iter().any(|c| c.win == w) && self.dismissed.insert(w) {
            eprintln!(
                "niruwm: window {w:#x} not shown ({why}); {}",
                if asked {
                    "asked its client to close it"
                } else {
                    "left unmapped"
                }
            );
        }
        self.c.flush()?;
        Ok(())
    }

    /// A click on the empty desktop closes a tray popup that has the focus,
    /// like a click anywhere else outside it. No window takes the focus on
    /// such a click, so the popup (the Nextcloud panel) never heard it was
    /// left and stayed up until the next tray click.
    pub(crate) fn desktop_clicked(&mut self) -> Result<()> {
        let popup = self.focus.filter(|f| {
            !self.withdrawn.contains(f) && self.clients.iter().any(|c| c.win == *f && c.orphan)
        });
        if let Some(w) = popup {
            if self.has_protocol(w, "WM_DELETE_WINDOW") {
                self.send_delete(w)?;
                self.c.flush()?;
            }
        }
        Ok(())
    }

    /// Ask the client to close `w` (ICCCM WM_DELETE_WINDOW).
    fn send_delete(&self, w: Window) -> Result<()> {
        self.c.send_event(
            false,
            w,
            EventMask::NO_EVENT,
            ClientMessageEvent::new(
                32,
                w,
                self.atom("WM_PROTOCOLS"),
                [self.atom("WM_DELETE_WINDOW"), x11rb::CURRENT_TIME, 0, 0, 0],
            ),
        )?;
        Ok(())
    }

    /// Its client withdrew managed window `w` (ICCCM 4.1.4: it unmapped the
    /// window, or said so with a synthetic UnmapNotify). The record stays,
    /// so the window comes back as it was when its client maps it again,
    /// but to everything outside this manager the window is gone: WM_STATE
    /// says Withdrawn, `_NET_WM_DESKTOP` goes (EWMH) and so does its place
    /// in `_NET_CLIENT_LIST` (see `publish_desktop_state`), and it leaves the
    /// save-set. Before 0.37.19 a window closed to the tray stayed listed
    /// (NIRUBAR showed its workspace as occupied for good, a window list
    /// could activate it) and stayed in the save-set, so a manager that
    /// crashed made the server map every window closed to a tray again, as
    /// an empty ghost the program did not know was up.
    /// Returns whether it was newly withdrawn.
    pub(crate) fn withdraw(&mut self, w: Window) -> bool {
        if !self.withdrawn.insert(w) {
            return false;
        }
        if self.clients.iter().any(|c| c.win == w) {
            let _ = self.prop(w, "WM_STATE", self.atom("WM_STATE"), &[0, 0]);
            let _ = self.c.delete_property(w, self.atom("_NET_WM_DESKTOP"));
            let _ = self.c.change_save_set(SetMode::DELETE, w);
        }
        true
    }

    /// A window its client had withdrawn is mapped again. ICCCM calls that
    /// a new map (Withdrawn to Normal), so it is placed like a new window:
    /// with its parent, on the workspace its client asks for
    /// (`_NET_WM_DESKTOP`, set again since the withdrawal), or on the screen
    /// under the pointer and the workspace that screen shows. A window that
    /// a rule pins to a workspace, a scratchpad and a sticky or
    /// picture-in-picture window keep their place.
    ///
    /// Before 0.37.19 it came back on the workspace it was closed on: a tray
    /// click on another workspace showed the window there, out of sight, or
    /// its activation request switched the screen back to that workspace.
    fn rejoin(&mut self, w: Window) -> Result<()> {
        self.prop(w, "WM_STATE", self.atom("WM_STATE"), &[1, 0])?;
        self.c.change_save_set(SetMode::INSERT, w)?;
        let Some(c) = self.clients.iter().find(|c| c.win == w) else {
            return Ok(());
        };
        if c.scratch.is_some() || c.sticky || c.pip.is_some() || c.swallowed_by.is_some() {
            return Ok(());
        }
        let parent = c.parent;
        let focus_on_map = c.focus_on_map;
        let parent_place = parent.and_then(|p| {
            self.clients
                .iter()
                .find(|pc| pc.win == p && !self.withdrawn.contains(&pc.win))
                .map(|pc| (pc.monitor, pc.tag))
        });
        let requested = self
            .values(w, "_NET_WM_DESKTOP")
            .first()
            .copied()
            .and_then(|t| crate::monitor::find_global(&self.monitors, t))
            .map(|(monitor, tag)| (monitor, tag as u32));
        let pinned = self.rule_for(w).is_some_and(|r| r.workspace.is_some());
        let place = match (parent_place, requested) {
            (Some(place), _) | (None, Some(place)) => Some(place),
            (None, None) if pinned => None,
            (None, None) => {
                let monitor = self.pointer_monitor();
                let tag = self
                    .monitors
                    .get(monitor)
                    .map(|m| m.active as u32)
                    .unwrap_or_else(|| self.active_tag());
                Some((monitor, tag))
            }
        };
        let name =
            place.and_then(|(monitor, _)| self.monitors.get(monitor).map(|m| m.name.clone()));
        if let (Some((monitor, tag)), Some(c)) =
            (place, self.clients.iter_mut().find(|c| c.win == w))
        {
            if c.monitor != monitor || c.tag != tag {
                c.home = None;
            }
            c.monitor = monitor;
            c.tag = tag;
            if let Some(name) = name {
                c.monitor_name = name;
            }
        }
        let shown_here = self.clients.iter().find(|c| c.win == w).is_some_and(|c| {
            self.monitors
                .get(c.monitor)
                .map_or(true, |m| m.active as u32 == c.tag)
        });
        if focus_on_map && shown_here {
            if let Some(monitor) = self.clients.iter().find(|c| c.win == w).map(|c| c.monitor) {
                self.focused_monitor = monitor;
            }
            self.focus = Some(w);
            self.focus_dirty = true;
        }
        Ok(())
    }

    /// The screen a new window belongs to: the one under the pointer, or the
    /// focused one when the pointer is outside every screen.
    fn pointer_monitor(&self) -> usize {
        if self.monitors.is_empty() {
            return 0;
        }
        let (px, py) = self.pointer_position();
        let by_pointer = crate::monitor::monitor_at(&self.monitors, px, py);
        if self.monitors.get(by_pointer).is_some() {
            by_pointer
        } else {
            self.focused_monitor
        }
    }

    /// Tray icons that no tray took within `TRAY_DOCK_GRACE` are ordinary
    /// windows after all: manage them.
    pub(crate) fn tray_pending_tick(&mut self) -> Result<()> {
        let now = std::time::Instant::now();
        let due: Vec<Window> = self
            .tray_pending
            .iter()
            .filter(|(_, since)| now.duration_since(**since) >= TRAY_DOCK_GRACE)
            .map(|(w, _)| *w)
            .collect();
        for w in due {
            self.tray_pending.remove(&w);
            let waiting = self
                .c
                .get_window_attributes(w)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .is_some_and(|a| !a.override_redirect && a.map_state == MapState::UNMAPPED);
            if waiting && !self.embedded(w) && !self.clients.iter().any(|c| c.win == w) {
                eprintln!(
                    "niruwm: window {w:#x} looked like a tray icon but no tray took it; managing it"
                );
                self.manage_window(w, false)?;
            }
        }
        Ok(())
    }

    /// A window asks to be mapped (MapRequest), or is adopted at start-up.
    pub(crate) fn manage(&mut self, w: Window) -> Result<()> {
        self.manage_window(w, true)
    }

    /// `defer_tray_icons`: a window that looks like a tray icon waits for a
    /// tray first (false once it waited long enough).
    fn manage_window(&mut self, w: Window, defer_tray_icons: bool) -> Result<()> {
        // It asks to be shown: whatever this manager did to it before
        // (kept it off the screen, waited for a tray) is over.
        self.dismissed.remove(&w);
        if self.clients.iter().any(|c| c.win == w) && self.embedded(w) {
            // Taken into another window since it was managed: not ours.
            self.unmanage(w);
            return self.arrange();
        }
        if let Some(client) = self.clients.iter().find(|c| c.win == w) {
            let parent = client.parent;
            if suppress_transient(&self.withdrawn, parent) {
                return self.keep_off_screen(w, "its parent window is withdrawn", false);
            }
            if self.orphan_transient(parent) && !self.orphan_may_show(w) {
                return self.keep_off_screen(
                    w,
                    "a dialog of a hidden window, not asked for by a tray click",
                    true,
                );
            }
            let was_withdrawn = self.withdrawn.remove(&w);
            self.hidden.remove(&w);
            if was_withdrawn {
                self.rejoin(w)?;
            }
            if self.clients.iter().any(|c| c.win == w && c.floating) {
                // Shown again: on top of the other floating windows.
                self.c
                    .configure_window(w, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))?;
            }
            self.c.map_window(w)?;
            self.c.flush()?;
            return self.arrange();
        }
        let a = self.c.get_window_attributes(w)?.reply()?;
        // Override-redirect (menus, tooltips, splash screens) stay unmanaged.
        if a.override_redirect {
            return Ok(());
        }
        // A window inside another one (after a restart the saved client
        // list can name one) is its parent's.
        if self.embedded(w) {
            return Ok(());
        }
        // An input-only helper has no visible surface and cannot be tiled or
        // focused. Mapping it and walking away is the correct ICCCM handling.
        if a.class == WindowClass::INPUT_ONLY {
            self.c.map_window(w)?;
            self.c.flush()?;
            return Ok(());
        }

        let types = self.window_types(w);
        // A desktop window belongs below everything and never takes focus.
        if types.contains(&self.atom("_NET_WM_WINDOW_TYPE_DESKTOP")) {
            self.c.map_window(w)?;
            self.c
                .configure_window(w, &ConfigureWindowAux::new().stack_mode(StackMode::BELOW))?;
            self.c.flush()?;
            return Ok(());
        }
        let is_dock = types.contains(&self.atom("_NET_WM_WINDOW_TYPE_DOCK"));
        if is_dock {
            // Panels are mapped as found and never tiled. NIRUBAR reserves
            // space via its strut, which `work_area()` reads.
            self.docks.insert(w);
            self.c.map_window(w)?;
            self.c.flush()?;
            return self.arrange();
        }
        if types.contains(&self.atom("_NET_WM_STATE")) {
            // Malformed hint; treat as normal.
        }

        let g = self.c.get_geometry(w)?.reply()?;
        let transient = self
            .c
            .get_property(false, w, AtomEnum::WM_TRANSIENT_FOR, AtomEnum::WINDOW, 0, 1)?
            .reply()?
            .value32()
            .and_then(|mut v| v.next())
            .filter(|w| *w != 0);

        // A tray icon waits for the tray to take it. One that no tray takes
        // is managed after `TRAY_DOCK_GRACE` (see `tray_pending_tick`).
        if defer_tray_icons && !self.adopting && self.tray_icon(w, transient, &types) {
            self.tray_pending
                .entry(w)
                .or_insert_with(std::time::Instant::now);
            return Ok(());
        }
        self.tray_pending.remove(&w);

        // A new window with a recycled id: nothing recorded for an earlier
        // window with this id may apply to it.
        self.withdrawn.remove(&w);
        self.kept.remove(&w);
        if !self.adopting {
            self.hidden.remove(&w);
        }
        let orphan = self.orphan_transient(transient) && !self.modal(w);
        // A dialog belongs to its parent's workspace. Suppress it only when the
        // parent withdrew itself (a tray hide or a closed main window). A parent
        // that is merely hidden by the WM on another workspace still allows a
        // new dialog, which is placed with that parent below.
        //
        // A window adopted at start-up that is on the screen stays there: the
        // previous manager showed it, and unmapping it behind its client's
        // back would leave the client believing it is still shown.
        let adopted_visible = self.adopting && a.map_state == MapState::VIEWABLE;
        if !adopted_visible && suppress_transient(&self.withdrawn, transient) {
            if self.adopting {
                return Ok(());
            }
            return self.keep_off_screen(w, "its parent window is withdrawn", false);
        }
        if !adopted_visible && orphan && !self.orphan_may_show(w) {
            if self.adopting {
                return Ok(());
            }
            return self.keep_off_screen(
                w,
                "a dialog of a hidden window, not asked for by a tray click",
                true,
            );
        }

        // Only a popup (frameless, or kept out of the task bar) that a tray
        // click brought up is one-shot and goes away when its workspace is
        // left. A settings window opened from it stays, like any dialog.
        let orphan = orphan && self.popup_like(w, &types);

        // Dialogs, utilities, splash screens, notifications and menu/popup
        // helpers float above the tile layout. The popup family is normally
        // override-redirect, but Steam and some toolkits create managed
        // variants; they still must not join the tiling layout.
        let floating_types = [
            "_NET_WM_WINDOW_TYPE_DIALOG",
            "_NET_WM_WINDOW_TYPE_UTILITY",
            "_NET_WM_WINDOW_TYPE_SPLASH",
            "_NET_WM_WINDOW_TYPE_NOTIFICATION",
            "_NET_WM_WINDOW_TYPE_POPUP_MENU",
            "_NET_WM_WINDOW_TYPE_DROPDOWN_MENU",
            "_NET_WM_WINDOW_TYPE_TOOLTIP",
            "_NET_WM_WINDOW_TYPE_COMBO",
            "_NET_WM_WINDOW_TYPE_DND",
            "_NET_WM_WINDOW_TYPE_TOOLBAR",
            "_NET_WM_WINDOW_TYPE_MENU",
        ];
        let dialog_floating = transient.is_some()
            || types
                .iter()
                .any(|t| floating_types.iter().any(|name| self.atom(name) == *t));
        // Only normal windows and real dialogs take focus when they map.
        // Palettes, notifications, popups and toolbars wait for a click.
        let no_focus_types = [
            "_NET_WM_WINDOW_TYPE_UTILITY",
            "_NET_WM_WINDOW_TYPE_SPLASH",
            "_NET_WM_WINDOW_TYPE_NOTIFICATION",
            "_NET_WM_WINDOW_TYPE_POPUP_MENU",
            "_NET_WM_WINDOW_TYPE_DROPDOWN_MENU",
            "_NET_WM_WINDOW_TYPE_TOOLTIP",
            "_NET_WM_WINDOW_TYPE_COMBO",
            "_NET_WM_WINDOW_TYPE_DND",
            "_NET_WM_WINDOW_TYPE_TOOLBAR",
            "_NET_WM_WINDOW_TYPE_MENU",
        ];
        let focus_on_map = !types
            .iter()
            .any(|t| no_focus_types.iter().any(|name| self.atom(name) == *t));

        // Follow the client's own desktop when it asks for one (session
        // restore, `wmctrl -i -t`, applications started with a tag override).
        let requested_tag = self.values(w, "_NET_WM_DESKTOP").first().copied();

        let border = self.cfg.border_width;
        // Border width is applied here once; `arrange()` only changes geometry.
        self.c.configure_window(
            w,
            &ConfigureWindowAux::new().border_width(u32::from(border)),
        )?;
        self.c.change_window_attributes(
            w,
            &ChangeWindowAttributesAux::new().event_mask(
                EventMask::ENTER_WINDOW | EventMask::PROPERTY_CHANGE | EventMask::FOCUS_CHANGE,
            ),
        )?;
        self.grab_mouse_buttons(w)?;
        self.c.change_save_set(SetMode::INSERT, w)?;

        let take_focus = self.has_protocol(w, "WM_TAKE_FOCUS");
        // A new window belongs to the screen under the pointer, or to the
        // focused screen when the pointer is outside every screen.
        // A rule may pin this window to a workspace, before the pointer
        // decides the screen.
        let rule = self.rule_for(w);
        // A window whose class matches the scratchpad command becomes the
        // scratchpad, floating and centred, instead of being tiled.
        // The scratchpad is recognised by the class named in its command, not
        // by the program. Matching every argument made *every* kitty window a
        // scratchpad, because "kitty" was one of them.
        let class = self.window_class(w);
        let suite_settings = class.split('\0').any(|part| {
            matches!(
                part.to_ascii_lowercase().as_str(),
                "niruthemeselector" | "niruwallpaper" | "nirupres" | "niruio"
            )
        });
        // The launcher marks the agent terminal as a suite overlay so the TUI
        // opens centred and floating even on a fresh configuration.
        let agent_window = class
            .split('\0')
            .any(|part| part.eq_ignore_ascii_case("niru-agent"));
        // A window of a scratchpad's class takes that slot when the slot is
        // free. A second window of the same class is an ordinary window.
        //
        // A dialog never takes a slot: Qt gives a file dialog the class of its
        // application, so nirunote's Open dialog used to become the nirunote
        // scratchpad itself whenever that slot was free.
        //
        // A window that was a scratchpad before the window manager started
        // again (after a crash) says so in `_NIRUWM_SCRATCH_SLOT`.
        let marked_slot = self
            .values(w, "_NIRUWM_SCRATCH_SLOT")
            .first()
            .and_then(|slot| u8::try_from(*slot).ok())
            .filter(|slot| *slot <= 9);
        let scratch_slot = if transient.is_some() {
            None
        } else {
            marked_slot
                .or_else(|| self.cfg.scratchpad.slot_for_class(&class))
                .filter(|slot| self.scratch_window(*slot).is_none())
        };
        let is_scratchpad = scratch_slot.is_some();
        // A restored window carries the placement saved for it. Matching
        // happens after the scratchpad check so a terminal that happens to be
        // the scratchpad never consumes a normal session record.
        let pid = self.values(w, "_NET_WM_PID").first().copied();
        let restored = self.take_restored(pid, is_scratchpad).or_else(|| {
            // A handoff placement, only while one is pending.
            self.take_placement(pid, &class, is_scratchpad || transient.is_some())
        });
        let sticky = rule.as_ref().and_then(|r| r.sticky).unwrap_or(false);
        let floating = dialog_floating
            || suite_settings
            || agent_window
            || is_scratchpad
            || sticky
            || rule.as_ref().and_then(|r| r.floating).unwrap_or(false)
            || restored.as_ref().is_some_and(|r| r.floating);
        // `_NET_WM_DESKTOP` is a global EWMH desktop number. Resolve it to
        // the owning monitor and that monitor's local workspace.
        let requested = requested_tag.and_then(|t| crate::monitor::find_global(&self.monitors, t));
        let (px, py) = self.pointer_position();
        let pointer_monitor = if self.monitors.is_empty() {
            0
        } else {
            let by_pointer = crate::monitor::monitor_at(&self.monitors, px, py);
            if self.monitors.get(by_pointer).is_some() {
                by_pointer
            } else {
                self.focused_monitor
            }
        };
        let parent_place = transient.and_then(|parent| {
            self.clients
                .iter()
                .find(|c| c.win == parent)
                .map(|c| (c.monitor, c.tag))
        });
        let (monitor, tag) = match &restored {
            Some(r) => (r.monitor.min(self.monitors.len().saturating_sub(1)), r.tag),
            None => match parent_place {
                Some((monitor, tag)) => (monitor, tag),
                // Adopted after a crash, it keeps the workspace it was on
                // (`_NET_WM_DESKTOP`, written by the manager that crashed).
                None if transient.is_some() && !(self.adopting && requested.is_some()) => {
                    // A tray dialog is often transient for an unmanaged 1x1
                    // helper that asks for desktop 0. Keep it on the workspace
                    // the user is actually looking at instead of hiding it.
                    let monitor = pointer_monitor;
                    let tag = self
                        .monitors
                        .get(monitor)
                        .map(|m| m.active as u32)
                        .unwrap_or_else(|| self.active_tag());
                    (monitor, tag)
                }
                None => match requested {
                    Some((monitor, tag)) => (monitor, tag as u32),
                    None => {
                        // Suite settings belong to the screen the user is working on.
                        // The pointer is the active screen even when the desktop has no
                        // focused client, and the window must use that screen's tag.
                        let monitor = pointer_monitor;
                        let tag = rule
                            .as_ref()
                            .and_then(|r| r.workspace)
                            .or_else(|| self.monitors.get(monitor).map(|m| m.active as u32))
                            .unwrap_or_else(|| self.active_tag());
                        (monitor, tag)
                    }
                },
            },
        };
        // A program started from a terminal takes the terminal's place.
        // Only an ordinary top-level window that nothing else places swallows:
        // not a dialog or helper, not a scratchpad, not a restored window, not
        // one a rule or `_NET_WM_DESKTOP` sends to a workspace.
        let may_swallow = !self.adopting
            && restored.is_none()
            && transient.is_none()
            && !dialog_floating
            && focus_on_map
            && !is_scratchpad
            && !suite_settings
            && !agent_window
            && requested.is_none()
            && !sticky
            && rule
                .as_ref()
                .map_or(true, |r| r.workspace.is_none() && r.sticky != Some(true));
        let swallowed = if may_swallow {
            self.swallow_target(&class, self.window_pid(w))
                .and_then(|t| {
                    let index = self.clients.iter().position(|c| c.win == t)?;
                    let c = &self.clients[index];
                    Some((t, index, c.monitor, c.tag, c.floating, c.geom))
                })
        } else {
            None
        };
        let (monitor, tag) = swallowed
            .map(|(_, _, monitor, tag, _, _)| (monitor, tag))
            .unwrap_or((monitor, tag));
        let floating = floating || swallowed.is_some_and(|(_, _, _, _, f, _)| f);
        let monitor_name = self
            .monitors
            .get(monitor)
            .map(|m| m.name.clone())
            .unwrap_or_default();
        // A dialog that names no parent but opens while the shown scratchpad
        // (or one of its dialogs) has the focus is the scratchpad's: the
        // portal's file chooser for a program in the scratchpad. Without
        // this it opened below the scratchpad, which stays on top.
        let is_dialog = types.contains(&self.atom("_NET_WM_WINDOW_TYPE_DIALOG"))
            || self
                .values(w, "_NET_WM_STATE")
                .contains(&self.atom("_NET_WM_STATE_MODAL"));
        let guest_of = if transient.is_none() && is_dialog && !is_scratchpad && !self.adopting {
            self.scratch_shown.filter(|s| {
                self.focus
                    .is_some_and(|f| self.scratch_owner(f) == Some(*s))
            })
        } else {
            None
        };
        let size_hints = self.size_hints(w);
        // Toolkits may establish fullscreen before the first MapWindow. The
        // initial state must have the same meaning as a later ClientMessage;
        // otherwise the client is tiled into the bar's work area while still
        // claiming to be fullscreen.
        let initial_fullscreen = self
            .values(w, "_NET_WM_STATE")
            .contains(&self.atom("_NET_WM_STATE_FULLSCREEN"));
        let keep_mapped = self.keep_mapped_property(w);
        // A DAW's own windows, and every window that belongs to one (REAPER's
        // FX and plugin windows, mixer and dialogs are transients of its main
        // window, all of class "REAPER"; a bridged plugin window of another
        // class may be one too).
        let daw = self.cfg.studio.daw_opaque
            && (self.cfg.studio.is_daw(&class)
                || transient.is_some_and(|p| self.clients.iter().any(|c| c.win == p && c.daw)));
        let client = Client {
            win: w,
            monitor,
            monitor_name,
            tag,
            floating,
            fullscreen: initial_fullscreen,
            geom: Rect {
                x: g.x,
                y: g.y,
                w: g.width.saturating_add(border * 2),
                h: g.height.saturating_add(border * 2),
            },
            take_focus,
            pid,
            parent: transient,
            focus_on_map,
            orphan,
            sticky,
            size_hints,
            home: None,
            class: class.clone(),
            scratch: None,
            scratch_floating: false,
            guest_of,
            urgent: false,
            urgent_serial: 0,
            swallowed_by: None,
            keep_mapped,
            pip: None,
            daw,
            mark: self.adopted_mark(w),
            cfact: 1.0,
            scroll_col: 0,
            scroll_width: None,
        };
        let client = self.adopted_tile_state(w, client);
        let mut client = client;
        if let Some((_, _, _, _, true, geom)) = swallowed {
            // A floating terminal hands over its rectangle.
            client.geom = geom;
        }
        // A rule's opacity wins. A DAW window is otherwise fully opaque: an
        // opacity of its own is what picom uses instead of `inactive-opacity`
        // (unless `inactive-opacity-override` is set), so the plugin windows
        // over REAPER are never drawn translucent and blended on every frame
        // they redraw. Set before the window maps, so picom never shows it
        // translucent for a frame.
        let opacity = rule.as_ref().and_then(|r| r.opacity).or(daw.then_some(100));
        if let Some(opacity) = opacity {
            let value = (u64::from(opacity.clamp(1, 100)) * u64::from(u32::MAX) / 100) as u32;
            self.prop(
                w,
                "_NET_WM_WINDOW_OPACITY",
                AtomEnum::CARDINAL.into(),
                &[value],
            )?;
        }
        if daw {
            // picom.conf of NIRUX: `shadow-exclude = [ "_NIRUWM_DAW = 1" ]`.
            self.prop(w, "_NIRUWM_DAW", AtomEnum::CARDINAL.into(), &[1])?;
        }
        let scroll = self
            .monitors
            .get(monitor)
            .and_then(|m| m.states.get(tag as usize))
            .is_some_and(|state| state.layout == Layout::Scroll);
        let insert_at = if let Some((_, index, _, _, _, _)) = swallowed {
            // The terminal's place in the tiling order; the terminal stays
            // right after it, hidden.
            index
        } else if scroll && !floating {
            self.scroll_insert_index(monitor, tag)
                .unwrap_or(self.clients.len())
        } else {
            self.clients.len()
        };
        self.clients.insert(insert_at, client);
        if let Some((t, ..)) = swallowed {
            self.swallow(w, t);
            eprintln!(
                "niruwm: window {w:#x} ({}) swallowed terminal {t:#x}",
                class.replace('\0', " ").trim()
            );
        }
        // After a restart, a terminal that was swallowed says by which window.
        if self.adopting {
            if let Some(owner) = self
                .values(w, "_NIRUWM_SWALLOWED_BY")
                .first()
                .copied()
                .filter(|o| *o != 0)
            {
                self.swallow_adopted.push((w, owner));
            }
        }
        // A restart in place left this window's exact state behind.
        let keep_hidden = match self.restart_saved.remove(&w) {
            Some(saved) if self.adopting => self.apply_restart_client(w, &saved),
            _ => false,
        };
        let (monitor, tag) = self
            .clients
            .iter()
            .find(|c| c.win == w)
            .map(|c| (c.monitor, c.tag))
            .unwrap_or((monitor, tag));
        if let Some(r) = restored.as_ref().filter(|r| r.handoff) {
            // Placed by a handoff: its rectangle, fullscreen and focus.
            self.apply_placement(w, r)?;
        } else if restored.as_ref().is_some_and(|r| r.focused) {
            // Remember the window that had focus last time; switching to its
            // workspace waits until the other restored windows have mapped.
            self.restore_focus = Some((w, monitor, tag));
        }

        if floating
            && (suite_settings
                || agent_window
                || rule.as_ref().and_then(|r| r.center).unwrap_or(false))
        {
            let screen = self.monitor_area(monitor, self.work_area());
            if let Some(c) = self.clients.iter_mut().find(|c| c.win == w) {
                c.geom.w = c.geom.w.min(screen.w.saturating_sub(border * 2).max(1));
                c.geom.h = c.geom.h.min(screen.h.saturating_sub(border * 2).max(1));
                c.geom.x = screen.x + (screen.w as i16 - c.geom.w as i16 - (border * 2) as i16) / 2;
                c.geom.y = screen.y + (screen.h as i16 - c.geom.h as i16 - (border * 2) as i16) / 2;
                c.geom.x = c.geom.x.max(screen.x);
                c.geom.y = c.geom.y.max(screen.y);
            }
        }
        let adopted_hidden = self.adopting && marked_slot.is_some() && is_scratchpad;
        if let Some(slot) = scratch_slot {
            if adopted_hidden {
                // Found again after a restart: back in its slot, hidden, as
                // the user most likely had it.
                if let Some(c) = self.clients.iter_mut().find(|c| c.win == w) {
                    c.scratch = Some(slot);
                    c.floating = true;
                }
            } else {
                // Shown at once on the focused screen, above its workspace,
                // and hiding any other scratchpad. It never joins the
                // workspace.
                self.adopt_scratch(w, slot);
            }
        }
        // A dialog of a hidden scratchpad would open hidden with it. A dialog
        // asks for attention, so its scratchpad comes up with it.
        let owner = if transient.is_some() || guest_of.is_some() {
            self.scratch_owner(w)
        } else {
            None
        };
        if let Some(owner) = owner {
            if self.scratch_shown != Some(owner) && focus_on_map && !self.adopting {
                self.show_scratch(owner)?;
            }
            // It follows the scratchpad: same screen and workspace, centred
            // over it when the client did not place it inside.
            let parent_geom = self
                .clients
                .iter()
                .find(|c| c.win == owner)
                .map(|c| (c.geom, c.monitor, c.tag));
            if let (Some((pg, pm, pt)), Some(c)) =
                (parent_geom, self.clients.iter_mut().find(|c| c.win == w))
            {
                c.monitor = pm;
                c.tag = pt;
                c.floating = true;
                let inside = c.geom.x >= pg.x
                    && c.geom.y >= pg.y
                    && i32::from(c.geom.x) + i32::from(c.geom.w)
                        <= i32::from(pg.x) + i32::from(pg.w)
                    && i32::from(c.geom.y) + i32::from(c.geom.h)
                        <= i32::from(pg.y) + i32::from(pg.h);
                if !inside && c.geom.w > 1 && c.geom.h > 1 {
                    c.geom.x = pg.x + (pg.w as i16 - c.geom.w as i16) / 2;
                    c.geom.y = pg.y + (pg.h as i16 - c.geom.h as i16) / 2;
                }
            }
        }
        if self.withdrawn.contains(&w) {
            // Adopted after a restart in place as closed to the tray: still
            // withdrawn, and out of the save-set (see `withdraw`).
            self.prop(w, "WM_STATE", self.atom("WM_STATE"), &[0, 0])?;
            self.c.delete_property(w, self.atom("_NET_WM_DESKTOP"))?;
            self.c.change_save_set(SetMode::DELETE, w)?;
        } else {
            self.prop(w, "WM_STATE", self.atom("WM_STATE"), &[1, 0])?;
            self.prop(w, "_NET_WM_DESKTOP", AtomEnum::CARDINAL.into(), &[tag])?;
        }
        // Keep floating windows centred if the client asked for a 1x1 size
        // (common for dialogs that size themselves after mapping).
        if floating && !is_scratchpad && swallowed.is_none() && (g.width <= 1 || g.height <= 1) {
            let area = self.work_area();
            if let Some(c) = self.clients.iter_mut().find(|c| c.win == w) {
                c.geom = Rect {
                    x: area.x + (area.w as i16 - 480) / 2,
                    y: area.y + (area.h as i16 - 320) / 2,
                    w: 480,
                    h: 320,
                };
            }
        }
        // A dialog that left its place to the window manager (at 0,0 and no
        // PPosition or USPosition in WM_NORMAL_HINTS: REAPER's message boxes,
        // such as "Error opening devices") opens centred over the window it
        // belongs to, or on its screen. Every window that says where it goes,
        // or that is anywhere but 0,0 (REAPER puts each FX window where the
        // user left it), keeps its own place.
        if floating
            && !is_scratchpad
            && swallowed.is_none()
            && restored.is_none()
            && owner.is_none()
            && !self.adopting
            && (transient.is_some() || is_dialog)
            && g.x == 0
            && g.y == 0
            && g.width > 1
            && g.height > 1
            && !self.position_hinted(w)
        {
            let screen = self.monitor_area(monitor, self.work_area());
            let over = transient
                .and_then(|p| self.clients.iter().find(|c| c.win == p))
                .filter(|p| p.monitor == monitor && !self.hidden.contains(&p.win))
                .map(|p| p.geom)
                .unwrap_or(screen);
            if let Some(c) = self.clients.iter_mut().find(|c| c.win == w) {
                c.geom.x = over.x + (over.w as i16 - c.geom.w as i16) / 2;
                c.geom.y = over.y + (over.h as i16 - c.geom.h as i16) / 2;
            }
        }
        // A floating window adopted outside every screen was parked there
        // (`_NIRUWM_KEEP_MAPPED`) by a manager that crashed: bring it back
        // to the middle of its screen rather than keep it unreachable.
        if self.adopting {
            let screens: Vec<Rect> = self.monitors.iter().map(|m| m.rect).collect();
            let area = self.monitor_area(monitor, self.work_area());
            if let Some(c) = self.clients.iter_mut().find(|c| c.win == w) {
                if c.floating
                    && !screens.is_empty()
                    && !screens.iter().any(|r| overlaps(c.geom, *r))
                {
                    c.geom.x = area.x + (area.w as i16 - c.geom.w.min(area.w) as i16) / 2;
                    c.geom.y = area.y + (area.h as i16 - c.geom.h.min(area.h) as i16) / 2;
                }
            }
        }
        // Picture-in-picture: carried over a restart on the window itself,
        // or a browser's own PiP window (YouTube's PiP button), which goes to
        // the corner without taking the focus from the page.
        let mut auto_pip = false;
        if self.adopting {
            if let Some(p) = self.adopted_pip(w) {
                if let Some(c) = self.clients.iter_mut().find(|c| c.win == w) {
                    c.pip = Some(p);
                    c.floating = true;
                    c.sticky = true;
                }
            }
        } else if !is_scratchpad
            && swallowed.is_none()
            && restored.is_none()
            && self.wants_auto_pip(w, &class, is_dialog || transient.is_some())
        {
            self.pip_on(w)?;
            auto_pip = true;
        }
        if keep_hidden {
            // Hidden before the restart (another workspace, a hidden
            // scratchpad, a swallowed terminal): arrange() maps it when it is
            // shown, so it never flashes up now. A window its client had
            // withdrawn stays withdrawn (`apply_restart_client`): only its
            // client's next map request brings it back.
            if !self.withdrawn.contains(&w) {
                self.hidden.insert(w);
            }
        } else {
            // A floating window comes up on top of the other floating
            // windows: `arrange()` keeps their order as it is on the screen,
            // and a window its program created long ago (a dialog shown
            // again) would otherwise come up under the others.
            if self.clients.iter().any(|c| c.win == w && c.floating) {
                self.c
                    .configure_window(w, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))?;
            }
            self.c.map_window(w)?;
        }
        // A restored window must not move focus while its siblings are still
        // starting; the saved focus is applied once restore has settled.
        if suite_settings {
            self.focused_monitor = monitor;
        }
        if is_scratchpad && !adopted_hidden {
            self.focus = Some(w);
            self.focus_dirty = true;
        } else if owner.is_some() && focus_on_map && !self.adopting {
            // Focused once arrange() has mapped and stacked it above its
            // scratchpad.
            self.focus = Some(w);
            self.focus_dirty = true;
        } else if !is_scratchpad
            && !auto_pip
            && restored.is_none()
            && focus_on_map
            && tag == self.active_tag()
        {
            self.set_focus(w)?;
        }
        self.arrange()?;
        self.studio_window_added(w, &class);
        // A window may ask for attention before it maps (or, adopted after a
        // restart, still carry the request).
        self.note_attention(w)?;
        if self.restore_remaining == 0 && self.restore_deadline.is_some() {
            self.finish_restore()?;
        }
        // What its program was started with, for Super+Shift+T once it closes.
        self.note_launch(w);
        if self.pending_placements.is_empty() && self.placement_deadline.is_some() {
            self.finish_placements()?;
        }
        Ok(())
    }

    /// Toggle a focused floating window between one workspace and all
    /// workspaces on its monitor. Sticky always implies floating.
    pub(crate) fn toggle_sticky(&mut self, w: Window) -> Result<()> {
        if let Some(client) = self.clients.iter_mut().find(|c| c.win == w) {
            client.sticky = !client.sticky;
            if client.sticky {
                client.floating = true;
            }
        }
        self.arrange()
    }

    pub(crate) fn unmanage(&mut self, w: Window) {
        if self.focus == Some(w) {
            self.note_focus_seen();
        }
        self.last_focus.retain(|_, v| *v != w);
        self.dismissed.remove(&w);
        self.tray_pending.remove(&w);
        self.studio_window_removed(w);
        self.withdrawn.remove(&w);
        self.hidden.remove(&w);
        self.kept.remove(&w);
        self.docks.remove(&w);
        self.reopen.launches.remove(&w);
        self.remember_gone(w);
        if self.dragging == Some(w) {
            self.dragging = None;
        }
        if self.restore_focus.map(|(window, _, _)| window) == Some(w) {
            self.restore_focus = None;
        }
        if self.placement_focus == Some(w) {
            self.placement_focus = None;
        }
        if self.scratch_return == Some(w) {
            self.scratch_return = None;
        }
        // A window that swallowed a terminal gives the terminal its place back.
        let terminal_back = self.unswallow_for_closed(w);
        let urgent_gone = self.clients.iter().any(|c| c.win == w && c.urgent);
        // Closing a scratchpad frees its slot: the slot is a property of the
        // client, so removing the client below is all it takes. Focus goes
        // back to where it was before the scratchpad was shown.
        let scratch_back = if self.scratch_shown == Some(w) {
            self.scratch_shown = None;
            self.scratch_return.take()
        } else {
            None
        };
        let neighbor = if self.focus == Some(w) {
            self.clients
                .iter()
                .find(|c| c.win == w)
                .and_then(|removed| {
                    let monitor = removed.monitor;
                    let tag = removed.tag;
                    if removed.floating
                        || removed.fullscreen
                        || self
                            .monitors
                            .get(monitor)
                            .and_then(|m| m.states.get(tag as usize))
                            .map_or(true, |state| state.layout != Layout::Scroll)
                    {
                        return None;
                    }
                    let tiled: Vec<Window> = self
                        .clients
                        .iter()
                        .filter(|c| {
                            c.monitor == monitor
                                && c.tag == tag
                                && !c.floating
                                && !c.fullscreen
                                && c.swallowed_by.is_none()
                        })
                        .map(|c| c.win)
                        .collect();
                    let index = tiled.iter().position(|candidate| *candidate == w)?;
                    tiled
                        .get(index + 1)
                        .or_else(|| index.checked_sub(1).and_then(|i| tiled.get(i)))
                        .copied()
                })
        } else {
            None
        };
        // A closed dialog gives the focus back to the window it belongs to.
        let parent_back = if self.focus == Some(w) {
            self.clients
                .iter()
                .find(|c| c.win == w)
                .and_then(|c| c.owner_link())
                .filter(|p| self.clients.iter().any(|c| c.win == *p) && !self.hidden.contains(p))
        } else {
            None
        };
        if let Some(pos) = self.clients.iter().position(|c| c.win == w) {
            self.clients.remove(pos);
        }
        self.hidden.remove(&w);
        if self.focus == Some(w) || (terminal_back.is_some() && self.focus.is_none()) {
            // The terminal it swallowed comes back with the focus.
            let next = terminal_back.or(scratch_back).or(parent_back).or(neighbor);
            self.focus = next;
            self.focus_dirty = next.is_some();
        }
        if urgent_gone {
            let _ = self.publish_urgent();
        }
    }

    /// Remove a managed window after the X server has already destroyed it.
    ///
    /// DestroyNotify normally handles this. Errors are the backstop for the
    /// race where a request was already in flight: they identify the dead XID,
    /// stop the WM from retrying the same window on every arrange, and let the
    /// surviving clients keep their state. Unknown errors are left to the
    /// caller's log instead of being mistaken for client XIDs.
    pub(crate) fn repair_x11_error(&mut self, error: &x11rb::x11_utils::X11Error) -> bool {
        if error.error_kind != ErrorKind::Window {
            return false;
        }
        if self.recently_gone.contains(&error.bad_value) {
            return true;
        }
        if !matches!(
            error.request_name,
            Some(
                "ConfigureWindow"
                    | "ChangeProperty"
                    | "SetInputFocus"
                    | "ChangeWindowAttributes"
                    | "SendEvent"
                    | "MapWindow"
                    | "UnmapWindow"
            )
        ) {
            return false;
        }
        let window = error.bad_value;
        let tracked = self.clients.iter().any(|client| client.win == window)
            || self.docks.contains(&window)
            || self.hidden.contains(&window)
            || self.withdrawn.contains(&window)
            || self.scratch_shown == Some(window)
            || self.focus == Some(window)
            || self.dragging == Some(window);
        if !tracked {
            return false;
        }
        self.note_closed(window);
        self.unmanage(window);
        if self.focus == Some(window) {
            self.focus = None;
            self.focus_dirty = true;
        }
        eprintln!(
            "niruwm: dropped stale window {window:#x} after {}",
            error.request_name.unwrap_or("X request")
        );
        if let Err(e) = self.arrange() {
            eprintln!("niruwm: could not repair after stale window: {e}");
        }
        true
    }

    fn remember_gone(&mut self, w: Window) {
        if self.recently_gone.contains(&w) {
            return;
        }
        self.recently_gone.push_back(w);
        while self.recently_gone.len() > 128 {
            self.recently_gone.pop_front();
        }
    }

    /// Focus a client, with fallbacks that survive the common race where the
    /// window disappears between the event and the call.
    pub(crate) fn set_focus(&mut self, w: Window) -> Result<()> {
        // A swallowed terminal is hidden; the window in its place has the focus.
        let w = self.swallower_of(w).unwrap_or(w);
        // A window its client withdrew is not on the screen: focusing it
        // fails (BadMatch) and leaves the keyboard nowhere.
        if !self.clients.iter().any(|c| c.win == w) || self.withdrawn.contains(&w) {
            return Ok(());
        }
        let take_focus = self
            .clients
            .iter()
            .find(|c| c.win == w)
            .map(|c| c.take_focus)
            .unwrap_or(false);
        self.note_focus_seen();
        let previous = self.focus;
        // Each workspace remembers the window last used on it, so coming
        // back lands where you left. Scratchpads and picture-in-picture
        // windows float over every workspace and are not remembered.
        if let Some(c) = self
            .clients
            .iter()
            .find(|c| c.win == w && c.pip.is_none() && c.scratch.is_none())
        {
            self.last_focus.insert((c.monitor, c.tag), w);
        }
        // Never raise an unmanaged window; the WM owns stacking for tiles.
        // The window goes to the top together with its own dialogs, which
        // stay above it.
        //
        // While a scratchpad is shown and stays on top, every other window is
        // raised to just below it, never over it: raising a window over the
        // scratchpad for a moment under the pointer is a crossing into that
        // window, which takes the focus, and then the scratchpad goes up
        // again, which is a crossing back. That loop ran on othala between a
        // terminal and the nirunote scratchpad.
        //
        // A tiled window stays in the tiled layer. Raising it to the very top
        // put it over floating windows: a NIRUSHOT review window or an
        // Open/Save dialog of another window that overlapped two tiles ended
        // up half under the tile the pointer crossed into and half over the
        // other one. The tile goes directly below the lowest floating window
        // instead, and only its own dialogs go to the top.
        let dialogs = self.visible_descendants(w);
        let ceiling = self.scratch_ceiling(w);
        let tiled = self
            .clients
            .iter()
            .find(|c| c.win == w)
            .is_some_and(|c| !c.floating && !c.fullscreen);
        if tiled {
            let floor = self.lowest_floating(w, &dialogs)?;
            self.stack_group(&[w], floor.or(ceiling))?;
            self.stack_group(&dialogs, ceiling)?;
        } else {
            let mut group = vec![w];
            group.extend(dialogs);
            self.stack_group(&group, ceiling)?;
        }
        if take_focus {
            // ICCCM: the client asked for focus messages and may keep
            // input focus itself (e.g. Java, some input methods).
            self.c.send_event(
                false,
                w,
                EventMask::NO_EVENT,
                ClientMessageEvent::new(
                    32,
                    w,
                    self.atom("WM_PROTOCOLS"),
                    [self.atom("WM_TAKE_FOCUS"), x11rb::CURRENT_TIME, 0, 0, 0],
                ),
            )?;
        }
        // RevertToParent rather than PointerRoot: when the focused window is
        // destroyed X returns focus to its parent (the root) instead of
        // leaving it dangling, and NIRUWM repairs it in `arrange()`.
        self.c
            .set_input_focus(InputFocus::POINTER_ROOT, w, x11rb::CURRENT_TIME)?;
        self.focus = Some(w);
        self.prop(
            self.root,
            "_NET_ACTIVE_WINDOW",
            AtomEnum::WINDOW.into(),
            &[w],
        )?;
        self.clear_urgent_on_focus(w)?;
        self.update_borders()?;
        if previous != Some(w) {
            self.note_focus_change(w);
        }
        Ok(())
    }

    /// Count a focus change: pause pointer focus when it is a loop, and note
    /// a focus loss of the shown scratchpad for `hide_on_focus_loss`.
    fn note_focus_change(&mut self, w: Window) {
        let now = std::time::Instant::now();
        if self.focus_rate.record(now) {
            self.pointer_focus_paused = Some(now + std::time::Duration::from_secs(1));
            let report = self.focus_loop_reported.map_or(true, |at| {
                now.duration_since(at) > std::time::Duration::from_secs(30)
            });
            if report {
                self.focus_loop_reported = Some(now);
                eprintln!(
                    "niruwm: the focus changed more than {} times in a second (last: window {w}, class {:?}); pointer focus pauses for a second",
                    super::scratch::FocusRate::LIMIT,
                    self.clients
                        .iter()
                        .find(|c| c.win == w)
                        .map(|c| c.class.replace('\0', " "))
                        .unwrap_or_default()
                );
            }
        }
        if self.cfg.scratchpad.hide_on_focus_loss {
            if let Some(shown) = self.scratch_shown {
                if self.scratch_owner(w) != Some(shown) {
                    self.scratch_hide_pending = true;
                }
            }
        }
    }

    /// Raising the focused window must not cover what belongs above it: its
    /// own dialogs, and the shown scratchpad with its dialogs, which stays on
    /// top until it is hidden. 0.17.4 raised the focused window alone, so a
    /// dialog went under its scratchpad, and moving the mouse onto a window
    /// outside the scratchpad put that window over it (as if it had hidden).
    /// The lowest window of the shown scratchpad's group (the scratchpad
    /// itself) when `w` must stay below it, i.e. when `w` is not part of it
    /// and the scratchpad stays on top (`hide_on_focus_loss` off).
    fn scratch_ceiling(&self, w: Window) -> Option<Window> {
        let shown = self.scratch_shown?;
        if self.cfg.scratchpad.hide_on_focus_loss
            || self.hidden.contains(&shown)
            || self.scratch_owner(w) == Some(shown)
        {
            return None;
        }
        Some(shown)
    }

    /// The bottom-most managed floating or fullscreen window in the real X
    /// stacking order, leaving out `w` and `skip` (its own dialogs). A tile
    /// that takes the focus goes directly below it, so every floating window
    /// stays above the tiles, as `arrange()` stacks them. Unmapped windows
    /// count too: stacking below a sibling is valid whether it is mapped or
    /// not, and the next `arrange()` orders them again when they are shown.
    fn lowest_floating(&self, w: Window, skip: &[Window]) -> Result<Option<Window>> {
        let children = self.c.query_tree(self.root)?.reply()?.children;
        Ok(children.into_iter().find(|&child| {
            child != w
                && !skip.contains(&child)
                && self
                    .clients
                    .iter()
                    .any(|c| c.win == child && (c.floating || c.fullscreen))
        }))
    }

    /// Put `group` on top of the stack in this order (the last one topmost)
    /// without ever stacking an earlier window over a later one, not even for
    /// a moment.
    ///
    /// Raising a window and then its dialog one after the other covered the
    /// dialog briefly. Under the pointer that is a crossing into the parent,
    /// which focused the parent, which raised it over the dialog again: the
    /// 0.17.4 flicker. The topmost window goes up first and each one before
    /// it is placed directly below the next.
    pub(crate) fn raise_group(&self, group: &[Window]) -> Result<()> {
        self.stack_group(group, None)
    }

    /// `raise_group`, or with `ceiling` the group goes directly below that
    /// window instead of to the very top.
    pub(crate) fn stack_group(&self, group: &[Window], ceiling: Option<Window>) -> Result<()> {
        let Some((&top, rest)) = group.split_last() else {
            return Ok(());
        };
        match ceiling {
            Some(ceiling) if ceiling != top => self.c.configure_window(
                top,
                &ConfigureWindowAux::new()
                    .sibling(ceiling)
                    .stack_mode(StackMode::BELOW),
            )?,
            _ => self
                .c
                .configure_window(top, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))?,
        };
        let mut upper = top;
        for &w in rest.iter().rev() {
            self.c.configure_window(
                w,
                &ConfigureWindowAux::new()
                    .sibling(upper)
                    .stack_mode(StackMode::BELOW),
            )?;
            upper = w;
        }
        Ok(())
    }

    /// The mapped transients of `w` (dialogs, their dialogs), bottom first
    /// in the order they stack in now (see `in_stacking_order`).
    pub(crate) fn visible_descendants(&self, w: Window) -> Vec<Window> {
        let found: Vec<Window> = self
            .clients
            .iter()
            .filter(|c| c.win != w && c.owner_link().is_some())
            .filter(|c| !self.hidden.contains(&c.win) && !self.withdrawn.contains(&c.win))
            .filter(|c| self.descends_from(c.win, w))
            .map(|c| c.win)
            .collect();
        if found.len() < 2 {
            return found;
        }
        self.in_stacking_order(&found)
    }

    /// `windows` bottom first as they stack on the screen now, with every
    /// window above the windows it belongs to (`owners_first`).
    ///
    /// Restacking floating windows in the order they were opened undid every
    /// raise: with several plugin windows open over REAPER, the one brought
    /// to the front went back under the others at the next map or unmap of
    /// any window, and the pointer crossing REAPER's main window shuffled all
    /// of them. Windows the server does not list (gone already) go on top.
    pub(crate) fn in_stacking_order(&self, windows: &[Window]) -> Vec<Window> {
        let children = self
            .c
            .query_tree(self.root)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|reply| reply.children)
            .unwrap_or_default();
        let at: HashMap<Window, usize> = children
            .into_iter()
            .enumerate()
            .map(|(i, w)| (w, i))
            .collect();
        let mut sorted = windows.to_vec();
        sorted.sort_by_key(|w| at.get(w).copied().unwrap_or(usize::MAX));
        owners_first(&sorted, |w, ancestor| self.descends_from(w, ancestor))
    }

    /// Every window that is a transient of `w`, directly or through others
    /// (WM_TRANSIENT_FOR only). They go where `w` goes: REAPER's FX and
    /// plugin windows, mixer and dialogs follow its main window to another
    /// workspace or screen.
    pub(crate) fn transients_of(&self, w: Window) -> Vec<Window> {
        let parent_of = |x: Window| {
            self.clients
                .iter()
                .find(|c| c.win == x)
                .and_then(|c| c.parent)
        };
        self.clients
            .iter()
            .filter(|c| c.win != w)
            .filter(|c| {
                let mut current = c.win;
                for _ in 0..8 {
                    match parent_of(current) {
                        Some(p) if p == w => return true,
                        Some(p) => current = p,
                        None => return false,
                    }
                }
                false
            })
            .map(|c| c.win)
            .collect()
    }

    /// Whether the X input focus is `w` or a window inside it.
    pub(crate) fn keyboard_within(&self, w: Window) -> bool {
        let Some(mut current) = self
            .c
            .get_input_focus()
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|reply| reply.focus)
        else {
            return false;
        };
        for _ in 0..32 {
            if current == w {
                return true;
            }
            if current == self.root || current == x11rb::NONE || current == 1 {
                // None, PointerRoot or the root: not inside any window.
                return false;
            }
            match self
                .c
                .query_tree(current)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
            {
                Some(tree) => current = tree.parent,
                None => return false,
            }
        }
        false
    }

    /// Whether `w` is a transient of `ancestor`, directly or through others.
    pub(crate) fn descends_from(&self, w: Window, ancestor: Window) -> bool {
        let mut current = w;
        for _ in 0..8 {
            let Some(parent) = self
                .clients
                .iter()
                .find(|c| c.win == current)
                .and_then(|c| c.owner_link())
            else {
                return false;
            };
            if parent == ancestor {
                return true;
            }
            current = parent;
        }
        false
    }

    /// A modal dialog open over `w`. The pointer entering `w` focuses that
    /// dialog instead: a toolkit hands the focus back to its modal dialog at
    /// once anyway, and answering each other is how a focus loop starts.
    pub(crate) fn modal_for(&self, w: Window) -> Option<Window> {
        let modal = self.atom("_NET_WM_STATE_MODAL");
        let is_modal = |d: &Window| self.values(*d, "_NET_WM_STATE").contains(&modal);
        if let Some(d) = self.visible_descendants(w).into_iter().rev().find(is_modal) {
            return Some(d);
        }
        // A modal dialog also blocks the other windows of its parent: REAPER
        // keeps its FX windows and an earlier message box ("Error opening
        // devices") open beside a modal one ("ReaScript Error") and gives
        // the keyboard straight back to the modal one. With the pointer over
        // both, focusing the other one raised it over the modal one, which
        // took the pointer and the focus back: a focus loop. A window that
        // is modal itself keeps the focus.
        if is_modal(&w) {
            return None;
        }
        let mut top = w;
        for _ in 0..8 {
            match self
                .clients
                .iter()
                .find(|c| c.win == top)
                .and_then(|c| c.owner_link())
            {
                Some(p) if self.clients.iter().any(|c| c.win == p) => top = p,
                _ => break,
            }
        }
        if top == w {
            return None;
        }
        self.visible_descendants(top)
            .into_iter()
            .rev()
            .filter(|d| *d != w && !self.descends_from(w, *d))
            .find(is_modal)
    }

    pub(crate) fn focus_client(&mut self, w: Option<Window>) -> Result<()> {
        match w {
            Some(w) => self.set_focus(w),
            None => {
                self.focus = None;
                self.c
                    .set_input_focus(InputFocus::POINTER_ROOT, self.root, x11rb::CURRENT_TIME)?;
                self.prop(
                    self.root,
                    "_NET_ACTIVE_WINDOW",
                    AtomEnum::WINDOW.into(),
                    &[],
                )?;
                self.update_borders()
            }
        }
    }

    pub(crate) fn update_borders(&self) -> Result<()> {
        // Looked up only while a window asks for attention: it may read
        // appearance.toml.
        let urgent = self
            .clients
            .iter()
            .any(|c| c.urgent)
            .then(|| self.theme.urgent_pixel(&self.cfg.theme));
        for c in &self.clients {
            if c.fullscreen || c.swallowed_by.is_some() {
                continue;
            }
            let colour = if Some(c.win) == self.focus {
                Theme::pixel(&self.theme.focus)?
            } else if let (true, Some(pixel)) = (c.urgent, urgent) {
                pixel
            } else {
                Theme::pixel(&self.theme.border)?
            };
            self.c.change_window_attributes(
                c.win,
                &ChangeWindowAttributesAux::new().border_pixel(colour),
            )?;
        }
        Ok(())
    }

    /// Area available to tiled clients: the screen minus the bar's strut.
    /// WM_CLASS for a window as one string, e.g. "kitty Scratchpad".
    pub(crate) fn window_class(&self, w: Window) -> String {
        self.c
            .get_property(false, w, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| String::from_utf8_lossy(&r.value).to_string())
            .unwrap_or_default()
    }

    /// The first rule whose class matches this window.
    fn rule_for(&self, w: Window) -> Option<crate::config::Rule> {
        if self.cfg.rules.is_empty() {
            return None;
        }
        let class = self.window_class(w);
        self.cfg
            .rules
            .iter()
            .find(|rule| class.contains(&rule.class))
            .cloned()
    }

    /// Pointer position, queried fresh (used by focus-follows-mouse).
    pub(crate) fn pointer_position_now(&self) -> (i16, i16) {
        self.pointer_position()
    }

    /// Focus whichever screen the pointer is over.
    ///
    /// Moving the mouse across a screen boundary changes the focused screen
    /// even when the pointer lands on empty desktop rather than a window.
    pub(crate) fn focus_screen_at(&mut self, x: i16, y: i16) -> Result<()> {
        if self.monitors.len() < 2 {
            return Ok(());
        }
        let target = crate::monitor::monitor_at(&self.monitors, x, y);
        if target == self.focused_monitor {
            return Ok(());
        }
        self.focused_monitor = target;
        // The workspace being looked at is that screen's, at once: a program
        // that opens its window there (`niruprodrive show` reads
        // `_NET_CURRENT_DESKTOP`) opened it on the screen the pointer had
        // left when the new one was empty and nothing arranged in between.
        let current = crate::monitor::global_active(&self.monitors, target);
        self.publish_root32(
            "_NET_CURRENT_DESKTOP",
            AtomEnum::CARDINAL.into(),
            &[current],
        )?;
        // Focus a window on that screen when there is one, so typing has a
        // destination. An empty screen keeps the pointer focus.
        let active = self.monitors[target].active as u32;
        let win = self
            .clients
            .iter()
            .find(|c| {
                c.monitor == target
                    && c.tag == active
                    && c.swallowed_by.is_none()
                    && !self.withdrawn.contains(&c.win)
                    && self.scratch_owner(c.win).is_none()
            })
            .map(|c| c.win);
        match win {
            Some(w) => self.set_focus(w),
            None => Ok(()),
        }
    }

    /// Pointer position in root coordinates, or the focused screen's centre.
    fn pointer_position(&self) -> (i16, i16) {
        if let Ok(cookie) = self.c.query_pointer(self.root) {
            if let Ok(reply) = cookie.reply() {
                return (reply.root_x, reply.root_y);
            }
        }
        match self.monitors.get(self.focused_monitor) {
            Some(m) => (
                m.rect.x + (m.rect.w / 2) as i16,
                m.rect.y + (m.rect.h / 2) as i16,
            ),
            None => (0, 0),
        }
    }

    pub(crate) fn screen_area(&self) -> Rect {
        Rect {
            x: 0,
            y: 0,
            w: self.screen_w,
            h: self.screen_h,
        }
    }

    pub(crate) fn work_area(&self) -> Rect {
        let mut top = self.bar_reserved_height();
        let mut bottom = self.bar_reserved_bottom();
        let children = match self
            .c
            .query_tree(self.root)
            .ok()
            .and_then(|c| c.reply().ok())
        {
            Some(r) => r.children,
            None => return self.screen_area(),
        };
        for w in children {
            let attrs = match self.c.get_window_attributes(w) {
                Ok(cookie) => match cookie.reply() {
                    Ok(a) => a,
                    Err(_) => continue,
                },
                Err(_) => continue,
            };
            if attrs.map_state != MapState::VIEWABLE {
                continue;
            }
            // Both forms are read: the partial one, when a bar publishes it,
            // and the plain one, which only says how much to reserve.
            let read = |atom: Atom, len: usize| -> Option<Vec<u32>> {
                self.c
                    .get_property(false, w, atom, AtomEnum::CARDINAL, 0, len as u32)
                    .ok()
                    .and_then(|c| c.reply().ok())
                    .and_then(|r| r.value32().map(|v| v.collect::<Vec<_>>()))
                    .filter(|v| v.len() >= len)
            };
            if let Some(strut) = read(self.atom("_NET_WM_STRUT_PARTIAL"), 12) {
                top = top.max(strut[2].min(u32::from(self.screen_h)) as u16);
                bottom = bottom.max(strut[3].min(u32::from(self.screen_h)) as u16);
            } else if let Some(strut) = read(self.atom("_NET_WM_STRUT"), 4) {
                top = top.max(strut[2].min(u32::from(self.screen_h)) as u16);
                bottom = bottom.max(strut[3].min(u32::from(self.screen_h)) as u16);
            }
        }
        let top = top.min(self.screen_h);
        let bottom = bottom.min(self.screen_h.saturating_sub(top));
        Rect {
            x: 0,
            y: top as i16,
            w: self.screen_w,
            h: self.screen_h.saturating_sub(top).saturating_sub(bottom),
        }
    }

    /// The bar height this session reserves at the top of every screen.
    ///
    /// The configured height, or a little more with a title, so a window never
    /// appears behind the bar in the short time before it maps.
    fn bar_reserved_height(&self) -> u16 {
        if self.bar_active() && !self.bar_bottom() {
            self.cfg.bar_height
        } else {
            0
        }
    }

    fn bar_reserved_bottom(&self) -> u16 {
        if self.bar_active() && self.bar_bottom() {
            self.cfg.bar_height
        } else {
            0
        }
    }

    /// Lay out every screen. A screen that is about to leave a workspace is
    /// captured for the overview first (see `overview.rs`).
    pub(crate) fn arrange(&mut self) -> Result<()> {
        self.note_focus_seen();
        let timed = self.overview_before_arrange();
        let result = self.arrange_screens();
        if let Some(started) = timed {
            self.overview_log_switch(started);
        }
        self.overview_after_arrange();
        self.note_view();
        result
    }

    fn arrange_screens(&mut self) -> Result<()> {
        let area = self.work_area();
        self.settle_pip();
        self.settle_scratch();
        self.settle_swallowed();

        // Tile each screen separately. A window is visible when its tag is the
        // active tag on its own screen, so two screens can show two different
        // workspaces at once.
        let mut geometry: Vec<(usize, Window, Rect, u16, bool)> = Vec::new();
        let mut visible: Vec<Window> = Vec::new();
        for mi in 0..self.monitors.len().max(1) {
            let screen = self.monitor_area(mi, area);
            let active = self.monitors.get(mi).map(|m| m.active).unwrap_or(0) as u32;
            // The layout belongs to this workspace on this screen, so two
            // screens and ten workspaces never share one.
            let layout = self
                .monitors
                .get(mi)
                .map(Monitor::layout)
                .unwrap_or(Layout::Tile);
            let tiled: Vec<Window> = self
                .clients
                .iter()
                .filter(|c| tiles(c, mi, active, &self.withdrawn))
                .filter(|c| self.scratch_owner(c.win).is_none())
                .map(|c| c.win)
                .collect();
            let n = tiled.len();
            let fullscreen_active = self.clients.iter().any(|c| {
                c.monitor == mi
                    && c.tag == active
                    && c.fullscreen
                    && c.scratch.is_none()
                    && c.swallowed_by.is_none()
                    && !self.withdrawn.contains(&c.win)
            });
            // Scroll: each tiled window's place on the strip, whether its
            // column is in view, and whether it is alone and full width.
            let mut scroll_shown: Vec<bool> = Vec::new();
            let mut scroll_lone: Vec<bool> = Vec::new();
            let boxes = if layout == Layout::Scroll {
                let view = self.scroll_view(mi, screen, &tiled);
                let focus = self.focus.and_then(|w| {
                    tiled
                        .iter()
                        .position(|candidate| *candidate == w)
                        .or_else(|| {
                            self.clients
                                .iter()
                                .find(|c| c.win == w)
                                .and_then(|c| c.parent)
                                .and_then(|parent| {
                                    tiled.iter().position(|candidate| *candidate == parent)
                                })
                        })
                });
                // Only the focused screen follows the focus; another screen
                // keeps its view on the window last used there.
                let focus = if mi == self.focused_monitor {
                    focus
                } else {
                    let tag = active;
                    self.last_focus
                        .get(&(mi, tag))
                        .and_then(|w| tiled.iter().position(|x| x == w))
                };
                let column = focus.and_then(|i| view.column_of.get(i).copied());
                let center = self.cfg.scroll.center == "always";
                let target = {
                    let monitor = self.monitors.get_mut(mi).unwrap();
                    let target = view.strip.reveal(monitor.scroll_offset(), column, center);
                    monitor.set_scroll_offset(target);
                    target
                };
                let drawn = self.scroll_frame_offset(mi, target);
                let placed = crate::layout::scroll_place(screen, &view.strip, &view.columns, drawn);
                for (i, (_, in_view)) in placed.iter().enumerate() {
                    let col = view.column_of.get(i).copied().unwrap_or(0);
                    // While the view slides, a column that ends up in view
                    // is shown from the start and one leaving it until it
                    // is out of the screen.
                    scroll_shown.push(*in_view || view.strip.visible(col, target));
                    let full = view.strip.columns.get(col).map(|c| c.1) == Some(view.strip.view)
                        && view.strip.gap == 0;
                    scroll_lone
                        .push(full && view.columns.get(col).is_some_and(|c| c.weights.len() == 1));
                }
                placed.into_iter().map(|(r, _)| r).collect()
            } else {
                let weights: Vec<f32> = if layout.uses_cfacts() {
                    tiled
                        .iter()
                        .map(|w| {
                            self.clients
                                .iter()
                                .find(|c| c.win == *w)
                                .map(|c| c.cfact)
                                .unwrap_or(1.0)
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                layout.arrange_weighted(
                    screen,
                    n,
                    self.monitors.get(mi).map(|m| m.nmaster()).unwrap_or(1),
                    self.monitors
                        .get(mi)
                        .map(|m| m.master_ratio())
                        .unwrap_or(self.cfg.master_ratio),
                    self.cfg.gap,
                    &weights,
                )
            };
            let mut idx = 0;
            for (client_index, c) in self.clients.iter().enumerate() {
                if c.monitor != mi {
                    continue;
                }
                if c.tag != active && !c.sticky {
                    continue;
                }
                // A client that withdrew itself (for example to a tray) is
                // not a member of this workspace until it maps again. Skip it
                // entirely so it consumes neither a tile box nor visible state.
                if self.withdrawn.contains(&c.win) {
                    continue;
                }
                // A swallowed terminal is not on any workspace until the
                // window in its place closes.
                if c.swallowed_by.is_some() {
                    continue;
                }
                // A hidden scratchpad is not on any workspace: no tile, no
                // geometry, not visible. The shown one floats above.
                // Its dialogs share its fate.
                let owner = self.scratch_owner(c.win);
                if owner.is_some_and(|o| self.scratch_shown != Some(o)) {
                    continue;
                }
                let shown = if owner.is_some() || c.sticky {
                    true
                } else if layout == Layout::Scroll {
                    if fullscreen_active {
                        // The fullscreen window, and the dialogs and tool
                        // windows that belong to it (REAPER fullscreen with
                        // its FX windows over it).
                        c.fullscreen
                            || (c.floating
                                && self.clients.iter().any(|f| {
                                    f.fullscreen
                                        && f.monitor == mi
                                        && f.tag == active
                                        && self.descends_from(c.win, f.win)
                                }))
                    } else if c.floating || c.fullscreen {
                        true
                    } else {
                        let at = tiled.iter().position(|candidate| *candidate == c.win);
                        at.is_some_and(|at| scroll_shown.get(at).copied().unwrap_or(false))
                    }
                } else {
                    true
                };
                if shown {
                    visible.push(c.win);
                }
                let r = if c.fullscreen {
                    self.monitors
                        .get(mi)
                        .map(|m| m.rect)
                        .unwrap_or_else(|| self.screen_area())
                } else if Some(c.win) == self.dragging {
                    // The drag loop already positioned this window from root
                    // pointer coordinates. Clamping it to the source monitor
                    // here would make it jump back whenever any unrelated
                    // event triggers arrange() while the button is held.
                    c.geom
                } else if c.floating || layout == Layout::Floating {
                    self.clamp(c.size_hints.clamp(c.geom), screen)
                } else {
                    let r = boxes.get(idx).copied().unwrap_or(screen);
                    idx += 1;
                    // `smart_gaps = false`: a lone or monocle window keeps
                    // the gap the layouts leave out for it.
                    if !self.cfg.smart_gaps
                        && (n == 1 || layout == Layout::Monocle)
                        && layout != Layout::Scroll
                    {
                        inset(screen, self.cfg.gap)
                    } else {
                        r
                    }
                };
                let lone_column = layout == Layout::Scroll
                    && tiled
                        .iter()
                        .position(|x| *x == c.win)
                        .is_some_and(|at| scroll_lone.get(at).copied().unwrap_or(false));
                let smart = self.cfg.smart_gaps
                    && !c.floating
                    && (n == 1 || layout == Layout::Monocle || lone_column);
                let b = if c.fullscreen || smart {
                    0
                } else {
                    self.cfg.border_width
                };
                geometry.push((client_index, c.win, r, b, c.fullscreen));
            }
        }

        // Keep `Client.geom` in step with what arrange actually configured.
        // Mouse move/resize starts from this rectangle; a stale pre-tiling
        // size made the first drag jump back to the window's original size.
        // Fullscreen geometry is deliberately not written back: toggling it
        // off must restore the window's previous floating/tiled rectangle.
        for (index, _, r, _, fullscreen) in &geometry {
            if !fullscreen {
                self.clients[*index].geom = *r;
            }
        }

        // Hide everything that is not on an active workspace of its screen.
        // Orphan tray popups are one-shot: once the user leaves their
        // workspace they must not be remapped on a later visit.
        let recent_tray = self.tray_activation_recent();
        let mut dismiss_orphans = Vec::new();
        let mut unmap = Vec::new();
        // Hidden windows with `_NIRUWM_KEEP_MAPPED`: (window, map it again).
        let mut park = Vec::new();
        for c in &self.clients {
            let shown = visible.contains(&c.win);
            if !shown && c.orphan && !recent_tray {
                dismiss_orphans.push(c.win);
            }
            if !shown && self.withdrawn.contains(&c.win) {
                // Already unmapped by its client. Do not record it as hidden
                // by the WM; a later MapRequest is what brings it back.
                continue;
            }
            if shown {
                if self.hidden.remove(&c.win) {
                    self.kept.remove(&c.win);
                    self.c.map_window(c.win)?;
                }
                continue;
            }
            let newly_hidden = self.hidden.insert(c.win);
            match hide_action(newly_hidden, self.kept.contains(&c.win), c.keep_mapped) {
                Hide::Unmap => {
                    self.kept.remove(&c.win);
                    unmap.push(c.win);
                }
                Hide::Park { map } => {
                    self.kept.insert(c.win);
                    park.push((c.win, map));
                }
                Hide::Nothing => {}
            }
        }
        // Outside every screen, to the right of the whole desktop, at the
        // window's own size: a capture of it keeps its resolution. Moved
        // before it is mapped again, so it never shows up on a screen.
        let parked_x = parked_x(self.monitors.iter().map(|m| m.rect));
        for (w, map) in park {
            self.c
                .configure_window(w, &ConfigureWindowAux::new().x(parked_x).y(0))?;
            if map {
                self.c.map_window(w)?;
            }
        }
        // Map first, then unmap: replacing one scratchpad with another (or
        // one workspace with the next) then never uncovers the window below
        // for a moment, which would hand it the focus through EnterNotify.
        for w in unmap {
            self.c.unmap_window(w)?;
        }
        for w in dismiss_orphans {
            // Still shown as far as its client knows (it did not withdraw
            // it): ask it to close the popup, so its idea of what is shown
            // stays true and the next tray click maps it again. Unmapping
            // alone left Qt sure the popup was up, and every later show()
            // did nothing.
            let client_shows_it = !self.withdrawn.contains(&w);
            self.unmanage(w);
            if client_shows_it {
                self.keep_off_screen(w, "a tray popup left behind on another workspace", true)?;
            }
        }

        for (_, win, r, b, fullscreen) in geometry {
            self.c.configure_window(
                win,
                &ConfigureWindowAux::new()
                    .x(i32::from(r.x))
                    .y(i32::from(r.y))
                    .width(u32::from(r.w.saturating_sub(b * 2).max(1)))
                    .height(u32::from(r.h.saturating_sub(b * 2).max(1)))
                    .border_width(u32::from(b)),
            )?;
            if fullscreen {
                self.c.configure_window(
                    win,
                    &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
                )?;
            }
        }

        // Floating windows above the tiles, in the order they were opened
        // (so a dialog stays over its parent), as one group: raising them one
        // by one briefly covered a dialog with its parent.
        // Picture-in-picture windows go above the other floating windows.
        //
        // They keep the order they have on the screen (`in_stacking_order`),
        // a dialog always above the window it belongs to: the window the
        // user brought to the front stays there.
        let floating: Vec<Window> = self
            .clients
            .iter()
            .filter(|c| c.floating && visible.contains(&c.win))
            .filter(|c| {
                self.scratch_shown.is_none() || self.scratch_owner(c.win) != self.scratch_shown
            })
            .map(|c| c.win)
            .collect();
        let floating = if floating.len() > 1 {
            self.in_stacking_order(&floating)
        } else {
            floating
        };
        let mut floating: Vec<(bool, Window)> = floating
            .into_iter()
            .map(|w| {
                (
                    self.clients.iter().any(|c| c.win == w && c.pip.is_some()),
                    w,
                )
            })
            .collect();
        floating.sort_by_key(|(pip, _)| *pip);
        let floating: Vec<Window> = floating.into_iter().map(|(_, w)| w).collect();
        // The shown scratchpad is above everything on its workspace,
        // including other floating and fullscreen windows. Its dialogs go
        // above it, in the order they were opened, so a file dialog is never
        // covered by the scratchpad it belongs to. It goes up first and the
        // floating windows are placed below it, so none of them is ever
        // above it for a moment (a crossing under the pointer).
        let shown = self.scratch_shown.filter(|w| visible.contains(w));
        if let Some(w) = shown {
            let mut group = vec![w];
            group.extend(
                self.scratch_children(w)
                    .into_iter()
                    .filter(|child| visible.contains(child)),
            );
            self.raise_group(&group)?;
        }
        self.stack_group(&floating, shown)?;

        // Panels belong above ordinary and floating clients. A visible
        // fullscreen client is the only exception; once it leaves fullscreen
        // the next arrange raises the panel again. Without this, a Steam or
        // RetroArch window that was raised over the bar can keep intercepting
        // workspace clicks after it returns to a normal rectangle.
        let fullscreen_visible = self
            .clients
            .iter()
            .any(|c| visible.contains(&c.win) && c.fullscreen);
        if !fullscreen_visible {
            let docks: Vec<Window> = self.docks.iter().copied().collect();
            for dock in docks {
                self.c.configure_window(
                    dock,
                    &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
                )?;
            }
        }

        // Focus stays on a visible window of the focused screen.
        let focus_ok = self.focus.map(|w| visible.contains(&w)).unwrap_or(false);
        if !focus_ok {
            // The window last used on the workspace comes first. A
            // picture-in-picture window is never chosen: it is there to be
            // watched, so a workspace switch never hands it the keyboard.
            let tag = self.active_tag();
            let remembered = self
                .last_focus
                .get(&(self.focused_monitor, tag))
                .copied()
                .filter(|w| {
                    visible.contains(w)
                        && self.clients.iter().any(|c| {
                            c.win == *w
                                && c.monitor == self.focused_monitor
                                && c.tag == tag
                                && c.pip.is_none()
                        })
                });
            let next = remembered
                .or_else(|| {
                    self.clients
                        .iter()
                        .filter(|c| {
                            visible.contains(&c.win)
                                && c.monitor == self.focused_monitor
                                && c.focus_on_map
                                && c.pip.is_none()
                        })
                        .map(|c| c.win)
                        .next()
                })
                .or_else(|| {
                    self.clients
                        .iter()
                        .filter(|c| {
                            visible.contains(&c.win)
                                && c.monitor == self.focused_monitor
                                && c.pip.is_none()
                        })
                        .map(|c| c.win)
                        .next()
                })
                .or_else(|| {
                    self.clients
                        .iter()
                        .rev()
                        .find(|c| visible.contains(&c.win) && c.focus_on_map && c.pip.is_none())
                        .map(|c| c.win)
                })
                .or_else(|| {
                    self.clients
                        .iter()
                        .rev()
                        .find(|c| visible.contains(&c.win) && c.pip.is_none())
                        .map(|c| c.win)
                });
            self.focus_client(next)?;
        } else if self.focus_dirty {
            if let Some(w) = self.focus.filter(|w| visible.contains(w)) {
                self.set_focus(w)?;
            }
            self.focus_dirty = false;
        } else {
            self.focus_dirty = false;
        }
        // Some paths give the focus without `set_focus` (an activation, a
        // swap): remember it here as well.
        if let Some(c) = self.focus.and_then(|w| {
            self.clients
                .iter()
                .find(|c| c.win == w && c.pip.is_none() && c.scratch.is_none())
        }) {
            self.last_focus.insert((c.monitor, c.tag), c.win);
        }

        self.publish_desktop_state()?;
        self.c.flush()?;
        Ok(())
    }

    /// RandR output name for a monitor index. Every path that moves a client
    /// must keep this beside the numeric index so hotplug can re-home it.
    pub(crate) fn monitor_name(&self, index: usize) -> String {
        self.monitors
            .get(index)
            .map(|m| m.name.clone())
            .unwrap_or_default()
    }

    /// The usable area of one monitor, with the bar's height removed only on
    /// the monitor the bar sits on.
    pub(crate) fn monitor_work_area(&self, index: usize) -> Rect {
        self.monitor_area(index, self.work_area())
    }

    fn monitor_area(&self, index: usize, work: Rect) -> Rect {
        match self.monitors.get(index) {
            Some(m) => {
                // Each screen starts below whatever its own bar reserves. A
                // bar's strut is measured from the top of the desktop, so the
                // part that falls on this screen is the strut minus the
                // distance from the desktop's top to this screen's top. A bar
                // on a screen lower down therefore never eats that screen.
                let top = work
                    .y
                    .saturating_sub(m.rect.y)
                    .max(0)
                    .max(self.bar_reserved_height() as i16) as u16;
                let top = top.min(m.rect.h.saturating_sub(1));
                let bottom = (i32::from(m.rect.y) + i32::from(m.rect.h)
                    - i32::from(work.y)
                    - i32::from(work.h))
                .max(0)
                .max(i32::from(self.bar_reserved_bottom())) as u16;
                let bottom = bottom.min(m.rect.h.saturating_sub(top).saturating_sub(1));
                Rect {
                    x: m.rect.x,
                    y: m.rect.y + top as i16,
                    w: m.rect.w,
                    h: m.rect.h.saturating_sub(top).saturating_sub(bottom),
                }
            }
            None => work,
        }
    }

    /// Publish the desktop state in a way panels understand with several
    /// screens: one flat list of workspaces, with the focused screen's
    /// workspace selected.
    pub(crate) fn publish_root32(
        &mut self,
        name: &'static str,
        ty: Atom,
        values: &[u32],
    ) -> Result<()> {
        let bytes: Vec<u8> = values
            .iter()
            .flat_map(|value| value.to_ne_bytes())
            .collect();
        if self.published_root.get(name) == Some(&bytes) {
            return Ok(());
        }
        self.prop(self.root, name, ty, values)?;
        self.published_root.insert(name, bytes);
        Ok(())
    }

    pub(crate) fn publish_root8(
        &mut self,
        name: &'static str,
        ty: Atom,
        value: &[u8],
    ) -> Result<()> {
        if self.published_root.get(name).map(Vec::as_slice) == Some(value) {
            return Ok(());
        }
        self.c
            .change_property8(PropMode::REPLACE, self.root, self.atom(name), ty, value)?;
        self.published_root.insert(name, value.to_vec());
        Ok(())
    }

    fn publish_desktop_state(&mut self) -> Result<()> {
        let total: usize = self.monitors.iter().map(|m| m.workspaces.len()).sum();
        let active = crate::monitor::global_active(&self.monitors, self.focused_monitor);
        self.publish_root32(
            "_NET_NUMBER_OF_DESKTOPS",
            AtomEnum::CARDINAL.into(),
            &[total.max(1) as u32],
        )?;
        self.publish_root32("_NET_CURRENT_DESKTOP", AtomEnum::CARDINAL.into(), &[active])?;
        // Scratchpads are not workspace members, so window lists and workspace
        // indicators never count them; `_NIRUWM_SCRATCHPADS` describes them.
        // A swallowed terminal is hidden behind its window and listed nowhere,
        // and so is a window its client withdrew (closed to a tray): it is
        // not on any workspace until its client maps it again.
        let list: Vec<Window> = self
            .clients
            .iter()
            .filter(|c| {
                self.scratch_owner(c.win).is_none()
                    && c.swallowed_by.is_none()
                    && !self.withdrawn.contains(&c.win)
            })
            .map(|c| c.win)
            .collect();
        let placements: Vec<(Window, u32)> = self
            .clients
            .iter()
            .filter(|c| {
                self.scratch_owner(c.win).is_none()
                    && c.swallowed_by.is_none()
                    && !self.withdrawn.contains(&c.win)
            })
            .map(|client| {
                (
                    client.win,
                    crate::monitor::offset(&self.monitors, client.monitor) + client.tag,
                )
            })
            .collect();
        if self.published_client_desktops.as_ref() != Some(&placements) {
            // Notify workspace bars even if only a window's desktop changed.
            self.published_root.remove("_NET_CLIENT_LIST");
            self.published_client_desktops = Some(placements);
        }
        let stacking: Vec<Window> = self
            .c
            .query_tree(self.root)?
            .reply()?
            .children
            .into_iter()
            .filter(|w| list.contains(w))
            .collect();
        self.publish_root32(
            "_NET_CLIENT_LIST_STACKING",
            AtomEnum::WINDOW.into(),
            &stacking,
        )?;
        self.publish_state_with(&stacking);
        // Publish workspace names so a bar or pager can label them.
        let mut names = String::new();
        for m in &self.monitors {
            for w in &m.workspaces {
                names.push_str(w);
                names.push('\0');
            }
        }
        if !names.is_empty() {
            self.publish_root8(
                "_NET_DESKTOP_NAMES",
                self.atom("UTF8_STRING"),
                names.as_bytes(),
            )?;
        }
        // Every client advertises its global desktop for panels using EWMH.
        // A withdrawn one has none (EWMH; see `withdraw`).
        for c in self
            .clients
            .iter()
            .filter(|c| !self.withdrawn.contains(&c.win))
        {
            // EWMH: 0xFFFFFFFF is "on all desktops", which is how a
            // scratchpad behaves while it is shown.
            let global = if self.scratch_owner(c.win).is_some() {
                0xFFFF_FFFF
            } else {
                crate::monitor::offset(&self.monitors, c.monitor) + c.tag
            };
            self.prop(
                c.win,
                "_NET_WM_DESKTOP",
                AtomEnum::CARDINAL.into(),
                &[global],
            )?;
        }
        // Send the root notification after the client properties so a bar
        // observing it sees the updated desktop assignments immediately.
        self.publish_root32("_NET_CLIENT_LIST", AtomEnum::WINDOW.into(), &list)?;
        self.publish_scratchpads()?;
        self.publish_urgent()?;
        // The monitor layout contract lets one bar per output describe its own
        // workspace range without guessing from the focused monitor.
        //
        // The eighth field is the layout of the workspace each screen shows, so
        // a bar can show and change its own screen's layout. The ninth is the
        // screen's height: one bar process for every screen places its
        // windows from this list, a bottom bar included. Bars start in the
        // moment the manager has no screens yet, so the failure is not fatal.
        let mut layout = String::new();
        for (index, m) in self.monitors.iter().enumerate() {
            let start = crate::monitor::offset(&self.monitors, index);
            layout.push_str(&format!(
                "{}	{}	{}	{}	{}	{}	{}	{}	{}
",
                m.name,
                m.rect.x,
                m.rect.y,
                m.rect.w,
                start,
                m.workspaces.len(),
                m.active,
                m.layout_label(),
                m.rect.h
            ));
        }
        if layout.is_empty() {
            return Ok(());
        }
        self.publish_root8(
            "_NIRUWM_MONITORS",
            self.atom("UTF8_STRING"),
            layout.as_bytes(),
        )?;
        Ok(())
    }

    /// Keep a floating rectangle inside the usable area.
    fn clamp(&self, r: Rect, area: Rect) -> Rect {
        let w = r.w.min(area.w).max(60);
        let h = r.h.min(area.h).max(40);
        let max_x = area.x + (area.w.saturating_sub(w)) as i16;
        let max_y = area.y + (area.h.saturating_sub(h)) as i16;
        Rect {
            x: r.x.clamp(area.x, max_x),
            y: r.y.clamp(area.y, max_y),
            w,
            h,
        }
    }

    /// Change the master ratio on the focused workspace only.
    pub(crate) fn change_master_ratio(&mut self, delta: f32) -> Result<()> {
        if let Some(m) = self.monitors.get_mut(self.focused_monitor) {
            m.set_master_ratio(m.master_ratio() + delta);
        }
        self.publish_layout()?;
        self.arrange()?;
        Ok(())
    }

    /// Change the master count on the focused workspace only.
    pub(crate) fn change_master(&mut self, delta: i32) -> Result<()> {
        if let Some(m) = self.monitors.get_mut(self.focused_monitor) {
            // At least one master and never more than the workspace is tiled
            // for; the layout code handles the upper bound.
            m.change_master(delta);
        }
        self.publish_layout()?;
        self.arrange()
    }

    /// The workspace shown on the focused screen.
    pub(crate) fn active_tag(&self) -> u32 {
        self.monitors
            .get(self.focused_monitor)
            .map(|m| m.active as u32)
            .unwrap_or(0)
    }

    /// Switch to a global EWMH desktop, focusing its owning monitor.
    pub(crate) fn view_global(&mut self, global: u32) -> Result<()> {
        self.layout_pointer = Some(self.pointer_position_now());
        self.drop_pip_focus();
        if let Some((monitor, workspace)) = crate::monitor::find_global(&self.monitors, global) {
            self.focused_monitor = monitor;
            if let Some(m) = self.monitors.get_mut(monitor) {
                m.active = workspace;
            }
        }
        self.follow_scratch();
        self.publish_layout_readonly()?;
        self.arrange()
    }

    /// Move the focused window to a global desktop, changing monitor if needed.
    pub(crate) fn move_to_global(&mut self, global: u32) -> Result<()> {
        if let Some(w) = self.focus {
            self.move_window_to_global(w, global)?;
        } else {
            self.arrange()?;
        }
        Ok(())
    }

    /// Move one specific managed window to a global desktop. Used by the
    /// standard `_NET_WM_DESKTOP` request and by autostart placement.
    pub(crate) fn move_window_to_global(&mut self, w: Window, global: u32) -> Result<()> {
        let Some((monitor, workspace)) = crate::monitor::find_global(&self.monitors, global) else {
            return Ok(());
        };
        let monitor_name = self
            .monitors
            .get(monitor)
            .map(|m| m.name.clone())
            .unwrap_or_default();
        self.unscratch(w)?;
        let mut family = vec![w];
        family.extend(self.transients_of(w));
        for &member in &family {
            if let Some(c) = self.clients.iter_mut().find(|c| c.win == member) {
                c.monitor = monitor;
                c.monitor_name = monitor_name.clone();
                c.tag = workspace as u32;
            }
            self.prop(
                member,
                "_NET_WM_DESKTOP",
                AtomEnum::CARDINAL.into(),
                &[global],
            )?;
        }
        self.arrange()
    }

    /// Switch the focused screen to one of its workspaces.
    ///
    /// `tag` is an index into that screen's own workspace list, so each screen
    /// keeps its set independent of the others.
    pub(crate) fn view_tag(&mut self, tag: u32) -> Result<()> {
        // The windows shown appear under a pointer that stands still: that
        // crossing must not take the focus from the window last used there
        // (a click on the bar or a pager switches without a key).
        self.layout_pointer = Some(self.pointer_position_now());
        self.drop_pip_focus();
        if let Some(m) = self.monitors.get_mut(self.focused_monitor) {
            if (tag as usize) < m.workspaces.len() {
                m.active = tag as usize;
            }
        }
        self.follow_scratch();
        // The published layout follows the focused workspace, so tools and
        // scripts read the layout the user is looking at.
        self.publish_layout_readonly()?;
        self.arrange()
    }

    /// Toggle a tag in the view.
    ///
    /// One workspace is shown per screen, so toggling a different workspace
    /// switches to it; toggling the current one does nothing.
    pub(crate) fn toggle_tag(&mut self, tag: u32) -> Result<()> {
        if tag != self.active_tag() {
            return self.view_tag(tag);
        }
        Ok(())
    }

    /// Move the focused window to a tag (dwm `tag`/`toggletag`).
    pub(crate) fn move_to_tag(&mut self, tag: u32, follow: bool) -> Result<()> {
        let count = self
            .monitors
            .get(self.focused_monitor)
            .map(|m| m.workspaces.len())
            .unwrap_or(9);
        if tag as usize >= count {
            return Ok(());
        }
        if let Some(w) = self.focus {
            // Moving a scratchpad to a workspace makes it a normal window there.
            self.unscratch(w)?;
            // Its dialogs and tool windows go with it.
            let mut family = vec![w];
            family.extend(self.transients_of(w));
            // Publish the global desktop number, not the monitor-local tag.
            let global = crate::monitor::offset(&self.monitors, self.focused_monitor) + tag;
            let monitor = self.clients.iter().find(|c| c.win == w).map(|c| c.monitor);
            for &member in &family {
                if let Some(c) = self
                    .clients
                    .iter_mut()
                    .find(|c| c.win == member && Some(c.monitor) == monitor)
                {
                    c.tag = tag;
                } else {
                    continue;
                }
                self.prop(
                    member,
                    "_NET_WM_DESKTOP",
                    AtomEnum::CARDINAL.into(),
                    &[global],
                )?;
            }
            if follow {
                self.view_tag(tag)?;
            }
        }
        self.arrange()
    }

    /// Swap the focused window with its neighbour in the tiling order.
    pub(crate) fn swap(&mut self, delta: isize) -> Result<()> {
        let Some(w) = self.focus else { return Ok(()) };
        // Scroll moves whole columns, so a column's windows stay together.
        if self
            .monitors
            .get(self.focused_monitor)
            .is_some_and(|m| m.layout() == Layout::Scroll)
            && self.tiled_on(self.focused_monitor).contains(&w)
        {
            self.scroll_swap(w, delta.signum(), false);
            return self.arrange();
        }
        let visible: Vec<Window> = self
            .clients
            .iter()
            .filter(|c| {
                c.monitor == self.focused_monitor
                    && c.tag == self.active_tag()
                    && !c.floating
                    && c.swallowed_by.is_none()
            })
            .map(|c| c.win)
            .collect();
        if visible.len() < 2 {
            return Ok(());
        }
        let Some(i) = visible.iter().position(|x| *x == w) else {
            return Ok(());
        };
        let scroll = self
            .monitors
            .get(self.focused_monitor)
            .is_some_and(|m| m.layout() == Layout::Scroll);
        let j = if scroll {
            (i as isize + delta).clamp(0, visible.len() as isize - 1) as usize
        } else {
            (i as isize + delta).rem_euclid(visible.len() as isize) as usize
        };
        let a = visible[i];
        let b = visible[j];
        let ia = self.clients.iter().position(|c| c.win == a);
        let ib = self.clients.iter().position(|c| c.win == b);
        if let (Some(ia), Some(ib)) = (ia, ib) {
            self.clients.swap(ia, ib);
        }
        self.arrange()
    }

    /// Turn every tiled window on the focused workspace one place in the
    /// tiling order, like dwm's rotatestack: `1` moves the last window first,
    /// `-1` moves the first window last. The focus stays on the same window,
    /// so repeated presses bring each window into the master (the middle of
    /// `centered`) in turn. `scroll` keeps its column move: turning a whole
    /// strip would throw the view around.
    pub(crate) fn rotate(&mut self, delta: isize) -> Result<()> {
        let scroll = self
            .monitors
            .get(self.focused_monitor)
            .is_some_and(|m| m.layout() == Layout::Scroll);
        if scroll {
            return self.swap(delta);
        }
        let slots = rotation_slots(
            &self.clients,
            self.focused_monitor,
            self.active_tag(),
            &self.withdrawn,
        );
        if !rotate_slots(&mut self.clients, &slots, delta) {
            return Ok(());
        }
        self.arrange()
    }

    /// Close the focused window politely, then forcibly.
    pub(crate) fn close(&mut self, w: Window) -> Result<()> {
        if self.has_protocol(w, "WM_DELETE_WINDOW") {
            self.send_delete(w)?;
        } else {
            self.c.kill_client(w)?;
        }
        Ok(())
    }

    pub(crate) fn focus_next(&mut self, delta: isize) -> Result<()> {
        // Cycle through the clients on the focused screen's active workspace.
        //
        // This used to read `self.tag`, a field left over from before
        // per-monitor workspaces. It was never assigned, so it stayed 0 and
        // focus only cycled on workspace 1; every other workspace appeared
        // stuck on one window. `active_tag` is the value the layout uses.
        let tag = self.active_tag();
        let monitor = self.focused_monitor;
        let visible: Vec<Window> = self
            .clients
            .iter()
            .filter(|c| {
                c.monitor == monitor
                    && c.tag == tag
                    && c.swallowed_by.is_none()
                    && !self.withdrawn.contains(&c.win)
                    && !self.scratch_hidden(c)
            })
            .map(|c| c.win)
            .collect();
        if visible.is_empty() {
            return Ok(());
        }
        if self
            .monitors
            .get(monitor)
            .is_some_and(|m| m.layout() == Layout::Scroll)
        {
            if self
                .clients
                .iter()
                .any(|c| Some(c.win) == self.focus && c.fullscreen)
            {
                return Ok(());
            }
            let tiled: Vec<Window> = visible
                .iter()
                .copied()
                .filter(|w| {
                    self.clients
                        .iter()
                        .any(|c| c.win == *w && !c.floating && !c.fullscreen)
                })
                .collect();
            if tiled.is_empty() {
                return Ok(());
            }
            let i = tiled.iter().position(|w| Some(*w) == self.focus);
            let j = match i {
                Some(i) => (i as isize + delta).clamp(0, tiled.len() as isize - 1) as usize,
                None if delta > 0 => 0,
                None => tiled.len() - 1,
            };
            self.focus = Some(tiled[j]);
            self.arrange()?;
            return self.set_focus(tiled[j]);
        }
        let i = visible
            .iter()
            .position(|w| Some(*w) == self.focus)
            .unwrap_or(0) as isize;
        let len = visible.len() as isize;
        let j = (i + delta).rem_euclid(len) as usize;
        self.set_focus(visible[j])
    }

    /// Move focus to the screen to the left (-1) or right (+1).
    ///
    /// A window is focused on the target screen so typing goes somewhere
    /// useful; the screen keeps its own workspace.
    pub(crate) fn focus_monitor(&mut self, delta: i32) -> Result<()> {
        let count = self.monitors.len();
        if count < 2 {
            return Ok(());
        }
        let next = (self.focused_monitor as i32 + delta).rem_euclid(count as i32) as usize;
        self.focused_monitor = next;
        let active = self.monitors[next].active as u32;
        // A shown scratchpad comes along and keeps the keyboard.
        self.follow_scratch();
        let target = self.scratch_shown.or_else(|| {
            self.clients
                .iter()
                .find(|c| {
                    c.monitor == next
                        && c.tag == active
                        && c.swallowed_by.is_none()
                        && self.scratch_owner(c.win).is_none()
                })
                .map(|c| c.win)
        });
        match target {
            Some(w) => self.set_focus(w)?,
            None => self.focus_client(None)?,
        }
        self.arrange()
    }

    /// Move the focused window to the screen to the left (-1) or right (+1).
    pub(crate) fn move_to_monitor(&mut self, delta: i32) -> Result<()> {
        let count = self.monitors.len();
        if count < 2 {
            return Ok(());
        }
        let Some(w) = self.focus else {
            return Ok(());
        };
        let target = (self.focused_monitor as i32 + delta).rem_euclid(count as i32) as usize;
        self.move_window_to_monitor(w, target, None)
    }

    /// Move `w` and its dialogs to the workspace shown on screen `target`
    /// and focus that screen. With `entering`, the window becomes the
    /// first tile on the side it comes in at (moving right: the left-most
    /// tile); without it, it keeps its place in the stack order.
    pub(crate) fn move_window_to_monitor(
        &mut self,
        w: Window,
        target: usize,
        entering: Option<crate::bindings::Dir>,
    ) -> Result<()> {
        if target >= self.monitors.len() {
            return Ok(());
        }
        let monitor_name = self.monitor_name(target);
        let tag = self.monitors[target].active as u32;
        let mut family = vec![w];
        family.extend(self.transients_of(w));
        let source = self.clients.iter().find(|c| c.win == w).map(|c| c.monitor);
        // A floating window keeps its place relative to the screen.
        let shift = source
            .and_then(|s| self.monitors.get(s))
            .map(|from| {
                let to = self.monitors[target].rect;
                (
                    to.x.saturating_sub(from.rect.x),
                    to.y.saturating_sub(from.rect.y),
                )
            })
            .unwrap_or((0, 0));
        for &member in &family {
            if let Some(c) = self
                .clients
                .iter_mut()
                .find(|c| c.win == member && Some(c.monitor) == source)
            {
                c.monitor = target;
                c.monitor_name = monitor_name.clone();
                c.tag = tag;
                if c.floating && !c.fullscreen {
                    c.geom.x = c.geom.x.saturating_add(shift.0);
                    c.geom.y = c.geom.y.saturating_add(shift.1);
                }
            }
        }
        if let Some(dir) = entering {
            // The stack order is the client list order: put the window
            // before the first tile there (coming in from the left or
            // above) or after the last one.
            if let Some(from) = self.clients.iter().position(|c| c.win == w) {
                let moved = self.clients.remove(from);
                let there: Vec<usize> = self
                    .clients
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| tiles(c, target, tag, &self.withdrawn))
                    .map(|(i, _)| i)
                    .collect();
                let at = match dir {
                    crate::bindings::Dir::Right | crate::bindings::Dir::Down => {
                        there.first().copied()
                    }
                    crate::bindings::Dir::Left | crate::bindings::Dir::Up => {
                        there.last().map(|i| i + 1)
                    }
                }
                .unwrap_or(self.clients.len());
                self.clients.insert(at, moved);
            }
        }
        self.focused_monitor = target;
        self.follow_scratch();
        self.arrange()
    }

    pub(crate) fn next_tag(&mut self, delta: i32) -> Result<()> {
        let len = self
            .monitors
            .get(self.focused_monitor)
            .map(|m| m.workspaces.len())
            .unwrap_or(9)
            .max(1) as i32;
        let t = (self.active_tag() as i32 + delta).rem_euclid(len);
        self.view_tag(t as u32)
    }

    pub(crate) fn toggle_fullscreen(&mut self, w: Window) -> Result<()> {
        if let Some(c) = self.clients.iter_mut().find(|c| c.win == w) {
            c.fullscreen = !c.fullscreen;
            let f = c.fullscreen;
            let tag = c.tag;
            let full = self.atom("_NET_WM_STATE_FULLSCREEN");
            // Bound to a local: a temporary array in the `if` lives only for
            // the statement, which rustc 1.75 rejects and later versions
            // accept. The suite's declared baseline must compile.
            let states: [u32; 1] = [full];
            let state: &[u32] = if f { &states } else { &[] };
            self.prop(w, "_NET_WM_STATE", AtomEnum::ATOM.into(), state)?;
            if f {
                self.c
                    .configure_window(w, &ConfigureWindowAux::new().border_width(0))?;
            } else {
                let b = self.cfg.border_width;
                self.c
                    .configure_window(w, &ConfigureWindowAux::new().border_width(u32::from(b)))?;
            }
            if tag == self.active_tag()
                && self
                    .clients
                    .iter()
                    .any(|c| c.win == w && c.monitor == self.focused_monitor)
            {
                self.set_focus(w)?;
            }
        }
        self.arrange()
    }
}

/// `stack` (bottom first) with each window moved just below the lowest of
/// its own descendants when one is below it, so every dialog stays above the
/// window it belongs to and the rest keeps its order.
pub(crate) fn owners_first(
    stack: &[Window],
    descends: impl Fn(Window, Window) -> bool,
) -> Vec<Window> {
    let mut out: Vec<Window> = Vec::with_capacity(stack.len());
    for &w in stack {
        match out.iter().position(|&placed| descends(placed, w)) {
            Some(i) => out.insert(i, w),
            None => out.push(w),
        }
    }
    out
}

/// Whether two rectangles share at least one pixel.
fn overlaps(a: Rect, b: Rect) -> bool {
    let (ax2, ay2) = (
        i32::from(a.x) + i32::from(a.w),
        i32::from(a.y) + i32::from(a.h),
    );
    let (bx2, by2) = (
        i32::from(b.x) + i32::from(b.w),
        i32::from(b.y) + i32::from(b.h),
    );
    i32::from(a.x) < bx2 && i32::from(b.x) < ax2 && i32::from(a.y) < by2 && i32::from(b.y) < ay2
}

/// What hiding does with one window that is not shown.
#[derive(Debug, PartialEq, Eq)]
enum Hide {
    /// Unmap it (the normal case).
    Unmap,
    /// Keep it mapped outside every screen; `map` when it is unmapped now
    /// (hidden before it asked to stay mapped).
    Park { map: bool },
    /// Already hidden the right way.
    Nothing,
}

/// `newly_hidden`: it was shown until now. `parked`: it is hidden and kept
/// mapped already. `keep_mapped`: it has `_NIRUWM_KEEP_MAPPED`.
fn hide_action(newly_hidden: bool, parked: bool, keep_mapped: bool) -> Hide {
    match (keep_mapped, newly_hidden, parked) {
        // It stays mapped: from shown, or already parked (move it again, the
        // screens may have changed).
        (true, true, _) | (true, false, true) => Hide::Park { map: false },
        // Hidden (unmapped) before it asked to stay mapped.
        (true, false, false) => Hide::Park { map: true },
        // Asked to stop staying mapped while parked, or hidden just now.
        (false, _, true) | (false, true, false) => Hide::Unmap,
        (false, false, false) => Hide::Nothing,
    }
}

/// Where a kept-mapped hidden window goes: 100 pixels to the right of the
/// rightmost screen edge, so no part of it is on any screen.
fn parked_x(screens: impl Iterator<Item = Rect>) -> i32 {
    let right = screens
        .map(|r| i32::from(r.x) + i32::from(r.w))
        .max()
        .unwrap_or(0);
    right.max(0) + 100
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The decision that keeps a client alive across workspace switches.
    ///
    /// A hidden window's UnmapNotify is ours: it must stay managed. A visible
    /// window's UnmapNotify came from its client, so it is unmanaged. This is
    /// the invariant that replaced the outstanding-unmap counter, which drifted
    /// whenever a window changed workspace while already hidden and then
    /// dropped a live client.
    fn stays_managed(hidden: &HashSet<Window>, w: Window) -> bool {
        hidden.contains(&w)
    }

    #[test]
    fn a_hidden_window_unmapped_by_us_stays_managed() {
        let mut hidden = HashSet::new();
        hidden.insert(42u32);
        assert!(stays_managed(&hidden, 42));
    }

    #[test]
    fn a_visible_window_that_unmaps_itself_is_unmanaged() {
        let hidden = HashSet::new();
        assert!(!stays_managed(&hidden, 42));
    }

    fn client(win: Window, tag: u32) -> Client {
        Client {
            win,
            monitor: 0,
            tag,
            floating: false,
            fullscreen: false,
            geom: Rect {
                x: 0,
                y: 0,
                w: 100,
                h: 100,
            },
            take_focus: false,
            monitor_name: "DP-1".into(),
            pid: None,
            parent: None,
            focus_on_map: true,
            orphan: false,
            sticky: false,
            home: None,
            size_hints: SizeHints::default(),
            class: String::new(),
            scratch: None,
            scratch_floating: false,
            guest_of: None,
            urgent: false,
            urgent_serial: 0,
            swallowed_by: None,
            keep_mapped: false,
            pip: None,
            daw: false,
            mark: None,
            cfact: 1.0,
            scroll_col: 0,
            scroll_width: None,
        }
    }

    #[test]
    fn hiding_parks_kept_windows_and_unmaps_the_rest() {
        // Shown until now.
        assert_eq!(hide_action(true, false, false), Hide::Unmap);
        assert_eq!(hide_action(true, false, true), Hide::Park { map: false });
        // Hidden already, the same way as before.
        assert_eq!(hide_action(false, false, false), Hide::Nothing);
        assert_eq!(hide_action(false, true, true), Hide::Park { map: false });
        // The property changed while hidden.
        assert_eq!(hide_action(false, false, true), Hide::Park { map: true });
        assert_eq!(hide_action(false, true, false), Hide::Unmap);
    }

    #[test]
    fn parked_windows_are_right_of_every_screen() {
        let r = |x, y, w, h| Rect { x, y, w, h };
        assert_eq!(parked_x([r(0, 0, 1920, 1080)].into_iter()), 2020);
        // Docked: a laptop panel left of two monitors, one above the other.
        let screens = [
            r(0, 200, 1366, 768),
            r(1366, 0, 2560, 1440),
            r(3926, 0, 1920, 1080),
        ];
        let x = parked_x(screens.into_iter());
        assert_eq!(x, 5946);
        let parked = r(x as i16, 0, 1920, 1080);
        assert!(!screens.iter().any(|s| overlaps(parked, *s)));
        assert_eq!(parked_x(std::iter::empty()), 100);
    }

    #[test]
    fn owners_stay_below_their_dialogs_and_the_rest_keeps_its_order() {
        // 1 owns 2, 2 owns 3; 4 and 5 are unrelated.
        let parent = |w: Window| match w {
            2 => Some(1),
            3 => Some(2),
            _ => None,
        };
        let descends = |w: Window, a: Window| {
            let mut cur = w;
            while let Some(p) = parent(cur) {
                if p == a {
                    return true;
                }
                cur = p;
            }
            false
        };
        assert_eq!(
            owners_first(&[4, 1, 2, 5, 3], descends),
            vec![4, 1, 2, 5, 3]
        );
        // A raised parent goes just below its lowest dialog.
        assert_eq!(owners_first(&[2, 3, 4, 1], descends), vec![1, 2, 3, 4]);
        assert_eq!(owners_first(&[3, 2, 1], descends), vec![1, 2, 3]);
        // Unrelated windows raised over each other keep that order.
        assert_eq!(owners_first(&[5, 4], descends), vec![5, 4]);
    }

    #[test]
    fn overlap_needs_a_shared_pixel() {
        let r = |x, y, w, h| Rect { x, y, w, h };
        assert!(overlaps(r(0, 0, 10, 10), r(9, 9, 10, 10)));
        assert!(!overlaps(r(0, 0, 10, 10), r(10, 0, 10, 10)));
        assert!(!overlaps(r(2020, 0, 800, 600), r(0, 0, 1920, 1080)));
    }

    #[test]
    fn a_scratchpad_never_takes_a_tile() {
        // 0.17.3: hiding the scratchpad made it a tiled member of the active
        // workspace, so the full-width window under it became half width.
        let withdrawn = HashSet::new();
        let normal = client(1, 0);
        let mut hidden = client(2, 0);
        hidden.scratch = Some(0);
        let mut sent = client(3, 0);
        sent.scratch = Some(4);
        let tiled: Vec<Window> = [&normal, &hidden, &sent]
            .into_iter()
            .filter(|c| tiles(c, 0, 0, &withdrawn))
            .map(|c| c.win)
            .collect();
        assert_eq!(tiled, vec![1], "only the ordinary window is tiled");
        // A full-width single tile stays a single tile.
        let screen = Rect {
            x: 0,
            y: 28,
            w: 2560,
            h: 1412,
        };
        let boxes = Layout::Tile.arrange_master(screen, tiled.len(), 1, 0.55, 8);
        assert_eq!(boxes.len(), 1);
        assert!(boxes[0].w > 2500, "the window keeps the full width");
    }

    #[test]
    fn a_hidden_scratchpad_is_no_step_in_a_rotation() {
        // Three windows and a hidden scratchpad on the workspace: one round
        // is three presses, every one of them moving what is on screen.
        let withdrawn = HashSet::new();
        let mut scratch = client(9, 0);
        scratch.scratch = Some(0);
        let mut clients = vec![client(1, 0), scratch, client(2, 0), client(3, 0)];
        let slots = rotation_slots(&clients, 0, 0, &withdrawn);
        assert_eq!(slots, vec![0, 2, 3]);
        let order = |c: &[Client]| -> Vec<Window> {
            c.iter()
                .filter(|c| tiles(c, 0, 0, &withdrawn))
                .map(|c| c.win)
                .collect()
        };
        let mut seen = vec![order(&clients)];
        for _ in 0..3 {
            assert!(rotate_slots(&mut clients, &slots, 1));
            let now = order(&clients);
            assert_ne!(&now, seen.last().unwrap(), "every press moves a window");
            seen.push(now);
        }
        assert_eq!(seen[3], seen[0], "three presses make a round");
        assert_eq!(clients[1].win, 9, "the scratchpad stays where it was");
    }

    #[test]
    fn floating_fullscreen_and_withdrawn_windows_do_not_tile() {
        let mut withdrawn = HashSet::new();
        let mut floating = client(1, 0);
        floating.floating = true;
        let mut full = client(2, 0);
        full.fullscreen = true;
        let gone = client(3, 0);
        withdrawn.insert(3);
        let other = client(4, 1);
        for c in [&floating, &full, &gone, &other] {
            assert!(
                !tiles(c, 0, 0, &withdrawn),
                "window {} must not tile",
                c.win
            );
        }
        assert!(tiles(&other, 0, 1, &withdrawn));
    }

    #[test]
    fn only_an_icon_sized_plain_xembed_window_waits_for_the_tray() {
        // A docked-icon candidate: _XEMBED_INFO, no type, no parent, 22x22.
        assert!(tray_icon_like(true, false, false, (22, 22)));
        assert!(tray_icon_like(true, false, false, (1, 1)));
        // Qt puts _XEMBED_INFO on every window. Its dialogs (a type and a
        // transient parent: the Nextcloud tray popup and settings) and its
        // main windows (their size) are never taken for tray icons.
        assert!(!tray_icon_like(true, true, true, (400, 500)));
        assert!(!tray_icon_like(true, true, false, (22, 22)));
        assert!(!tray_icon_like(true, false, true, (22, 22)));
        assert!(!tray_icon_like(true, false, false, (800, 600)));
        assert!(!tray_icon_like(true, false, false, (129, 22)));
        // No _XEMBED_INFO, no tray icon.
        assert!(!tray_icon_like(false, false, false, (22, 22)));
    }

    #[test]
    fn a_dialog_its_program_opens_while_in_use_counts_as_asked_for() {
        let now = std::time::Instant::now();
        // One of its windows has the focus now.
        assert!(same_program_in_use(7, Some(7), None, now));
        // It had the focus a moment ago (the tray popup closed as its
        // Settings button opened the settings).
        assert!(same_program_in_use(7, None, Some((7, now)), now));
        assert!(same_program_in_use(
            7,
            Some(9),
            Some((7, now)),
            now + std::time::Duration::from_secs(4)
        ));
        // Long ago, or another program.
        assert!(!same_program_in_use(
            7,
            None,
            Some((7, now)),
            now + std::time::Duration::from_secs(6)
        ));
        assert!(!same_program_in_use(7, Some(9), Some((9, now)), now));
        assert!(!same_program_in_use(7, None, None, now));
    }

    #[test]
    fn a_dialog_is_suppressed_only_for_a_withdrawn_parent() {
        let mut withdrawn = HashSet::new();
        withdrawn.insert(42u32);
        assert!(suppress_transient(&withdrawn, Some(42)));
        assert!(!suppress_transient(&withdrawn, Some(43)));
        assert!(!suppress_transient(&withdrawn, None));
    }

    #[test]
    fn remapping_clears_the_hidden_record() {
        // Hiding then showing again must leave nothing that could later be
        // mistaken for "we are hiding this" after a rapid switch.
        let mut hidden = HashSet::new();
        let w: Window = 7;
        hidden.insert(w);
        assert!(
            stays_managed(&hidden, w),
            "hidden while on another workspace"
        );
        hidden.remove(&w);
        assert!(
            !stays_managed(&hidden, w),
            "visible again: a later unmap is the client's"
        );
    }

    #[test]
    fn repeated_hide_and_show_is_idempotent() {
        // The old counter grew on every hide and only shrank on an event that
        // could arrive late. Repeating the cycle must not accumulate state.
        let mut hidden = HashSet::new();
        let w: Window = 9;
        for _ in 0..50 {
            assert!(hidden.insert(w), "first hide records the window");
            assert!(!hidden.insert(w), "a second hide adds nothing");
            hidden.remove(&w);
        }
        assert!(hidden.is_empty(), "no leftover bookkeeping after cycles");
    }
}

/// Turn the items at `slots` (indices into `items`, in order) one place:
/// `delta > 0` moves the last to the first slot, `delta < 0` the first to
/// the last. Items outside `slots` stay where they are. False when there is
/// nothing to turn.
/// The places in the client list that rotate: exactly the windows the
/// layout tiles. A hidden scratchpad, a fullscreen or a withdrawn window
/// counted as a slot once made every round have a step where nothing on
/// screen moved (0.37.4 and 0.37.5).
pub(crate) fn rotation_slots(
    clients: &[Client],
    monitor: usize,
    active: u32,
    withdrawn: &HashSet<Window>,
) -> Vec<usize> {
    clients
        .iter()
        .enumerate()
        .filter(|(_, c)| tiles(c, monitor, active, withdrawn))
        .map(|(i, _)| i)
        .collect()
}

pub(crate) fn rotate_slots<T>(items: &mut [T], slots: &[usize], delta: isize) -> bool {
    if slots.len() < 2 || delta == 0 {
        return false;
    }
    let n = slots.len();
    // Walk the cycle with swaps so no item needs to be cloned.
    if delta > 0 {
        for k in (1..n).rev() {
            items.swap(slots[k], slots[k - 1]);
        }
    } else {
        for k in 0..n - 1 {
            items.swap(slots[k], slots[k + 1]);
        }
    }
    true
}

#[cfg(test)]
mod rotate_slots_tests {
    use super::rotate_slots;

    #[test]
    fn rotating_turns_only_the_tiled_slots_one_place() {
        // f is floating (slot 2 is not part of the turn).
        let mut v = vec!['a', 'b', 'f', 'c', 'd'];
        assert!(rotate_slots(&mut v, &[0, 1, 3, 4], 1));
        assert_eq!(v, vec!['d', 'a', 'f', 'b', 'c']);
        assert!(rotate_slots(&mut v, &[0, 1, 3, 4], -1));
        assert_eq!(v, vec!['a', 'b', 'f', 'c', 'd']);
        assert!(rotate_slots(&mut v, &[0, 1, 3, 4], -1));
        assert_eq!(v, vec!['b', 'c', 'f', 'd', 'a']);
        assert!(!rotate_slots(&mut v, &[3], 1));
    }
}
