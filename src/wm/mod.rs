mod attention;
mod clients;
mod debug;
mod desktop_mode;
mod display_wake;
mod events;
mod handoff;
mod keys;
mod marks;
mod modes;
mod mouse;
mod navigate;
mod overview;
mod pip;
mod reopen;
mod scratch;
mod session_hooks;
mod state;
mod swallow;
mod tiling;
pub(crate) use scratch::ScratchOp;

/// Exposed for `--doctor`, which reports which keys the layout can deliver.
pub fn keysym_for(name: &str) -> Option<u32> {
    keys::keysym_named(name)
}
mod randr;
mod restart;
pub(crate) use restart::RESTART_STATUS;

use crate::bindings::Binding;
use crate::config::{Config, Result, Theme};
use crate::layout::{Layout, Rect};
use crate::monitor::{Monitor, MonitorConfig};
use crate::wallpaper::Wallpaper;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    process::{Child, Command},
};
use x11rb::{
    connection::Connection,
    protocol::{
        randr::{ConnectionExt as _, NotifyMask},
        xproto::*,
        ErrorKind, Event,
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

#[derive(Clone)]
pub(crate) struct Client {
    win: Window,
    /// Which screen the window belongs to.
    monitor: usize,
    tag: u32,
    floating: bool,
    fullscreen: bool,
    geom: Rect,
    /// Set for windows that asked for WM_TAKE_FOCUS; focus is then delivered
    /// as a message rather than with SetInputFocus.
    take_focus: bool,
    /// RandR output name, so hotplug can re-home a window by identity rather
    /// than by a possibly reordered numeric index.
    monitor_name: String,
    /// The process that asked to be opened, for the session file.
    ///
    /// X11 has no "what program is this window"; `_NET_WM_PID` is set by
    /// toolkits and is what every desktop reads to answer the question.
    /// Without it, a saved session could not say what to start again.
    pid: Option<u32>,
    /// The transient parent, when the client supplied one. Scroll uses it to
    /// reveal the parent column behind a dialog.
    parent: Option<Window>,
    /// Whether a newly mapped window may take focus. Utilities, notification
    /// popups and menus are mapped and stacked, but must not steal focus from
    /// the window the user is working in (Steam opens many of these helpers).
    focus_on_map: bool,
    /// True when the parent was not a managed, viewable window. Such tray
    /// popups are one-shot: they must not reappear when a workspace is revisited.
    orphan: bool,
    /// A rule may pin a floating window to every workspace on its monitor.
    sticky: bool,
    /// Set when the window's screen went away: where it lived (output name
    /// and workspace) and the output it was moved to. When that screen comes
    /// back the window returns, unless the user moved it elsewhere meanwhile.
    home: Option<Home>,
    /// Client min/max size hints. `geom` is the outer rectangle, so these
    /// limits are applied to the same rectangle that arrange() uses.
    size_hints: SizeHints,
    /// `WM_CLASS` as read when the window was managed ("instance\0class\0").
    class: String,
    /// The scratchpad slot this window is (0 default, 1-9 numbered). A
    /// scratchpad is never part of a workspace: see `scratch.rs`.
    scratch: Option<u8>,
    /// Whether the window floated before it was sent to a scratchpad, so
    /// taking it back out restores it as it was.
    scratch_floating: bool,
    /// A dialog without a transient parent that opened while the shown
    /// scratchpad had the focus (a file chooser from xdg-desktop-portal is
    /// a separate program and often names no parent). It belongs to that
    /// scratchpad like a transient does.
    guest_of: Option<Window>,
    /// The window asked for attention (ICCCM urgency hint or
    /// `_NET_WM_STATE_DEMANDS_ATTENTION`) and has not had the focus since.
    urgent: bool,
    /// When it last became urgent, as a running count, so the attention key
    /// goes to the most recent request first.
    urgent_serial: u64,
    /// Set on a terminal that a window started from it has swallowed: the
    /// terminal is hidden, belongs to no workspace and is not focusable until
    /// that window closes. See `swallow.rs`.
    swallowed_by: Option<Window>,
    /// `_NIRUWM_KEEP_MAPPED` is 1: hiding moves the window outside every
    /// screen instead of unmapping it, so a screen capture of it keeps
    /// getting frames (NIRUPRES's audience window).
    keep_mapped: bool,
    /// Picture-in-picture (`pip.rs`): how the window was before, so the key
    /// puts it back. While set the window floats in a corner on every
    /// workspace of its screen.
    pip: Option<pip::Pip>,
    /// A DAW window (`[studio] daw_classes`) or a window that belongs to one
    /// (its transients: plugin and FX windows, mixer, dialogs), with
    /// `daw_opaque` on: drawn opaque, without shadow (`_NIRUWM_DAW`).
    daw: bool,
    /// The window's mark (`niructl mark set X`), also kept in the window's
    /// `_NIRUWM_MARK` property so a restart or crash keeps it.
    mark: Option<char>,
    /// Size weight in the stack (dwm's cfact), 1 by default.
    cfact: f32,
    /// Scroll: neighbouring tiles with the same number share a column; 0 is
    /// a column of its own.
    scroll_col: u32,
    /// Scroll: the width of the column this window starts; `None` is the
    /// workspace default (`scroll_columns`).
    scroll_width: Option<crate::layout::ScrollWidth>,
}

impl Client {
    /// The window this one belongs to: its transient parent, or the
    /// scratchpad it opened over.
    pub(crate) fn owner_link(&self) -> Option<Window> {
        self.parent.or(self.guest_of)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Home {
    output: String,
    tag: u32,
    moved_to: String,
}

/// What a screen showed when it was unplugged or turned off, so it shows the
/// same workspace when it returns.
#[derive(Clone, Debug)]
pub(crate) struct DepartedMonitor {
    active: usize,
    states: Vec<crate::monitor::WorkspaceState>,
}

/// The size limits a client publishes in WM_NORMAL_HINTS.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SizeHints {
    pub(crate) min: Option<(u16, u16)>,
    pub(crate) max: Option<(u16, u16)>,
}

impl SizeHints {
    fn from_wm(h: &x11rb::properties::WmSizeHints) -> Self {
        let pair = |p: Option<(i32, i32)>| {
            p.and_then(|(w, h)| {
                let w = u16::try_from(w.max(0)).ok()?;
                let h = u16::try_from(h.max(0)).ok()?;
                (w > 0 && h > 0).then_some((w, h))
            })
        };
        Self {
            min: pair(h.min_size),
            max: pair(h.max_size),
        }
    }

    fn clamp(&self, r: Rect) -> Rect {
        let mut w = r.w;
        let mut h = r.h;
        if let Some((min_w, min_h)) = self.min {
            w = w.max(min_w);
            h = h.max(min_h);
        }
        if let Some((max_w, max_h)) = self.max {
            w = w.min(max_w);
            h = h.min(max_h);
        }
        Rect { w, h, ..r }
    }
}

/// One restored command and the windows it still has to map.
pub(crate) struct PendingRestore {
    pub(crate) command: Vec<String>,
    pub(crate) pid: Option<u32>,
    pub(crate) windows: VecDeque<PendingWindow>,
}

/// The saved placement for one window of a pending restore.
pub(crate) struct PendingWindow {
    pub(crate) tag: u32,
    pub(crate) monitor: usize,
    pub(crate) floating: bool,
    pub(crate) focused: bool,
    /// Handoff only: the floating rectangle, already on its monitor.
    pub(crate) geom: Option<Rect>,
    /// Handoff only: the window was fullscreen on the source.
    pub(crate) fullscreen: bool,
    /// The record came from a handoff placement, not a session restore.
    pub(crate) handoff: bool,
}

/// Bounded, coalescing pool for short-lived hardware helpers.
///
/// Volume, brightness and toggle keys can arrive faster than the helper exits.
/// Starting one child per event lets a key storm fill the process table. The
/// pool keeps at most `limit` helpers, and a key already running is not started
/// twice; the next press works as soon as the first helper returns.
/// How long auto studio mode waits after the last DAW window closed.
pub(crate) const STUDIO_AUTO_GRACE: std::time::Duration = std::time::Duration::from_secs(8);

pub(crate) struct HelperPool {
    running: HashMap<String, Child>,
    limit: usize,
}

impl HelperPool {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            running: HashMap::new(),
            limit,
        }
    }

    /// Returns true when a process was started, false when coalesced or full.
    pub(crate) fn spawn(&mut self, key: &str, program: &[String]) -> bool {
        self.reap();
        if self.running.contains_key(key) || self.running.len() >= self.limit {
            return false;
        }
        let Some((cmd, args)) = program.split_first() else {
            return false;
        };
        match Command::new(cmd).args(args).spawn() {
            Ok(child) => {
                self.running.insert(key.to_string(), child);
                true
            }
            Err(e) => {
                eprintln!("niruwm: cannot start {cmd}: {e}");
                false
            }
        }
    }

    pub(crate) fn reap(&mut self) {
        self.running
            .retain(|_, child| !matches!(child.try_wait(), Ok(Some(_))));
    }
}

pub(crate) struct Wm {
    pub(crate) c: RustConnection,
    pub(crate) root: Window,
    pub(crate) screen_w: u16,
    pub(crate) screen_h: u16,
    pub(crate) atoms: HashMap<&'static str, Atom>,
    /// Last root desktop properties published by this WM instance. Avoid
    /// waking every panel on each arrange when a value has not changed.
    pub(crate) published_root: HashMap<&'static str, Vec<u8>>,
    /// Workspace bars also use the client list notification to notice a
    /// change of desktop assignment when the set of XIDs itself is unchanged.
    pub(crate) published_client_desktops: Option<Vec<(Window, u32)>>,
    pub(crate) clients: Vec<Client>,
    /// Managed panels (NIRUBAR). They are not tiled clients, but they must be
    /// restacked above normal/floating clients after fullscreen churn.
    pub(crate) docks: HashSet<Window>,
    /// Recently removed XIDs. A request sent just before DestroyNotify can
    /// still produce a BadWindow error after cleanup; those are expected and
    /// must not be logged or mistaken for a new failure. Bounded so a long
    /// session cannot grow this without limit.
    pub(crate) recently_gone: VecDeque<Window>,
    pub(crate) focus: Option<Window>,
    pub(crate) cfg: Config,
    pub(crate) theme: Theme,
    pub(crate) layout: Layout,
    /// The bar processes: one for every monitor (`nirubar --all-monitors`),
    /// or with an older NIRUBAR one per monitor, in monitor order.
    pub(crate) bars: Vec<Child>,
    /// The running bar is one `--all-monitors` process, which follows
    /// monitor changes itself.
    bar_all: bool,
    /// Runtime visibility. `[bar] enabled` is the persistent master switch;
    /// this lets a key or the launcher hide the bar without editing the file.
    pub(crate) bar_visible: bool,
    /// Reaped from the event loop; application/helper launches create no threads.
    children: Vec<Child>,
    helpers: HelperPool,
    pub(crate) hidden: HashSet<Window>,
    /// Hidden windows that stay mapped outside every screen
    /// (`_NIRUWM_KEEP_MAPPED`). Always a subset of `hidden`.
    pub(crate) kept: HashSet<Window>,
    /// When the presenting state file was last looked at, and the watched
    /// process whose end already started `niructl present off`.
    present_checked: std::time::Instant,
    present_off_for: Option<(u32, std::time::Instant)>,
    /// The presenting state names a process to watch: only then does the
    /// event loop look at the state file once a second.
    pub(crate) present_watching: bool,
    /// The lock window `_NIRU_LOCK_READY` names, followed through root
    /// PropertyNotify; `None` until the first look (see `lock_marker_*`).
    pub(crate) lock_marker: Option<Option<Window>>,
    /// Parents that unmapped themselves rather than being hidden by the WM.
    pub(crate) withdrawn: HashSet<Window>,
    /// Unmanaged windows this manager kept off the screen although their
    /// client mapped them: a dialog of a hidden group leader that no tray
    /// click asked for, or a tray popup dismissed by leaving its workspace.
    /// The client was asked to close them (WM_DELETE_WINDOW) when it can.
    /// An activation request for one of them maps it after all. Cleared
    /// when the window maps, withdraws or is destroyed, so a later window
    /// with the same id starts clean.
    pub(crate) dismissed: HashSet<Window>,
    /// Windows that look like tray icons waiting to be docked (XEmbed), with
    /// when they asked to be mapped. A tray takes one within milliseconds;
    /// one no tray took after `TRAY_DOCK_GRACE` is managed like any window,
    /// so a toolkit window that merely carries `_XEMBED_INFO` (Qt sets it
    /// on every window) can never be left invisible.
    pub(crate) tray_pending: HashMap<Window, std::time::Instant>,
    /// The process whose window last had the focus, and when it still had
    /// it. A parentless dialog that process opens right after (the Settings
    /// button of a tray popup) was asked for by the user.
    pub(crate) focus_pid_seen: Option<(u32, std::time::Instant)>,
    /// The client an active Super+drag owns. While this is set, arrange must
    /// leave that window's geometry alone: the pointer, not the source
    /// monitor's tiling area, decides where it is.
    pub(crate) dragging: Option<Window>,
    /// A close selected a neighbour: arrange must also move the X input focus.
    pub(crate) focus_dirty: bool,
    /// Resolved key bindings. Built once and rebuilt on MappingNotify or
    /// reload, so a key press costs a lookup, never an X round trip.
    pub(crate) bindings: Vec<Binding>,
    /// Wallpaper owner. Only active when `[wallpaper] enabled = true`.
    pub(crate) wallpaper: Wallpaper,
    /// Connected screens. A window belongs to the screen it was opened on.
    pub(crate) monitors: Vec<Monitor>,
    /// Screens that went away during this session, by output name.
    pub(crate) departed: HashMap<String, DepartedMonitor>,
    /// True when more than one screen is active.
    pub(crate) multi_monitor: bool,
    /// Which screen has the input focus.
    pub(crate) focused_monitor: usize,
    pub(crate) monitor_cfg: MonitorConfig,
    /// The scratchpad shown right now; at most one is.
    pub(crate) scratch_shown: Option<Window>,
    /// The window that had focus before a scratchpad was shown.
    pub(crate) scratch_return: Option<Window>,
    /// When each slot's command was last started, so a second press while
    /// it starts does not open a second copy.
    pub(crate) scratch_launching: [Option<std::time::Instant>; 10],
    /// Until when pointer crossings are the result of a scratchpad being
    /// shown or hidden, and so must not move the focus.
    pub(crate) scratch_enter_quiet: Option<std::time::Instant>,
    /// How fast the focus has been changing; see `scratch::FocusRate`.
    pub(crate) focus_rate: scratch::FocusRate,
    /// Pointer focus is paused until then after a focus loop was noticed.
    pub(crate) pointer_focus_paused: Option<std::time::Instant>,
    /// Where the pointer stood when a key or `niructl do` action last ran. A
    /// crossing at exactly that spot is a window moving under a still
    /// pointer (swap, layout change), not the user moving the mouse.
    pub(crate) layout_pointer: Option<(i16, i16)>,
    /// When a focus loop was last reported, so the log gets one line, not
    /// thousands.
    pub(crate) focus_loop_reported: Option<std::time::Instant>,
    /// `hide_on_focus_loss`: the focus left the shown scratchpad; hide it
    /// once the current event has been handled.
    pub(crate) scratch_hide_pending: bool,
    /// True while windows that already existed are adopted at start-up.
    pub(crate) adopting: bool,
    /// Recent internal errors (panics) in event handlers.
    pub(crate) panics: Vec<std::time::Instant>,
    /// When the session log size was last checked.
    pub(crate) log_checked: Option<std::time::Instant>,
    /// True while a lock screen owns the keyboard. The WM releases its key
    /// grabs so every key reaches the lock, then takes them back.
    pub(crate) keys_released: bool,
    /// When the bar was last started, to pace restarts.
    pub(crate) last_bar_start: std::time::Instant,
    /// Commands started by session restore whose windows have not all mapped.
    pub(crate) pending_restore: Vec<PendingRestore>,
    /// Running count behind `Client::urgent_serial`.
    pub(crate) urgent_counter: u64,
    /// Swallowing is on: `[swallow] enabled`, or what `niructl swallow`
    /// set since.
    pub(crate) swallow_enabled: bool,
    /// Terminals found swallowed while windows are adopted after a restart:
    /// (terminal, the window that swallowed it).
    pub(crate) swallow_adopted: Vec<(Window, Window)>,
    /// Managed DAW windows (`[studio] daw_classes`) while `auto_enable` is
    /// on: the first one turns studio mode on, the last one off.
    pub(crate) studio_daws: HashSet<Window>,
    /// A DAW window asked for studio mode (`niructl studio on --auto`).
    pub(crate) studio_auto: bool,
    /// When to turn auto studio mode off: the last DAW window closed, and
    /// none came back for `STUDIO_AUTO_GRACE` (a splash screen that closes
    /// before the main window opens must not flip it off and on).
    pub(crate) studio_off_at: Option<std::time::Instant>,
    /// Window to focus once restore has settled, with its saved screen/workspace.
    pub(crate) restore_focus: Option<(Window, usize, u32)>,
    /// The window last focused on each (screen, workspace).
    pub(crate) last_focus: HashMap<(usize, u32), Window>,
    /// Entries still waiting for a mapped window.
    pub(crate) restore_remaining: usize,
    /// When to stop waiting for programs that open fewer windows than saved.
    pub(crate) restore_deadline: Option<std::time::Instant>,
    /// Handoff placements (`handoff.rs`) waiting for their windows.
    pub(crate) pending_placements: Vec<handoff::Placement>,
    /// When to stop waiting for placed windows; `None` when none is pending.
    pub(crate) placement_deadline: Option<std::time::Instant>,
    /// Workspaces to show once the placements have settled.
    pub(crate) placement_view: Vec<handoff::View>,
    /// Screen to focus once the placements have settled.
    pub(crate) placement_focus_monitor: Option<usize>,
    /// Placed window to focus once the placements have settled.
    pub(crate) placement_focus: Option<Window>,
    /// `niructl restart-wm` was accepted: exit with `RESTART_STATUS`.
    pub(crate) restart_requested: bool,
    /// Windows the previous manager saved before a restart in place.
    pub(crate) restart_saved: HashMap<Window, restart::SavedClient>,
    /// Workspace thumbnails for the overview (Super+E).
    pub(crate) overview: overview::Overview,
    /// `nirux whats-new` after login and `nirux resume-check` after sleep.
    pub(crate) session_hooks: session_hooks::SessionHooks,
    /// The look at the screens after a DPMS wake (`display_wake.rs`).
    pub(crate) display_wake: display_wake::WakeWatch,
    /// The binding mode in effect (`modes.rs`); empty for the normal keys.
    pub(crate) mode: String,
    /// A chord or a mark letter waiting for its next key.
    pub(crate) pending: Option<modes::Pending>,
    /// The keysym each keycode types without modifiers, from
    /// `min_keycode`, for the keys a chord or mark prompt reads.
    pub(crate) keymap: Vec<u32>,
    /// Keycodes of Escape and Return: they leave a binding mode.
    pub(crate) mode_exit_codes: Vec<u8>,
    /// The screen (by output name) and workspace that has the focus, and
    /// the one before it (`tag_back`).
    pub(crate) view_now: Option<(String, u32)>,
    pub(crate) view_prev: Option<(String, u32)>,
    /// Why the action `niructl do` just ran did nothing (a mark that no
    /// window has), for its answer.
    pub(crate) do_problem: Option<String>,
    /// The time of the key press being handled, for a keyboard grab it
    /// starts (the mark prompt); `CURRENT_TIME` otherwise.
    pub(crate) key_time: u32,
    /// The next Scroll column number to hand out.
    pub(crate) next_scroll_col: u32,
    /// Per screen: the workspace and Scroll view offset drawn last.
    pub(crate) scroll_drawn: HashMap<usize, (usize, i32)>,
    /// Per screen: a Scroll view sliding to a new offset.
    pub(crate) scroll_anim: HashMap<usize, tiling::ScrollAnim>,
    /// The desktop mode engine (`desktop_mode.rs`).
    pub(crate) desk: desktop_mode::DeskModes,
    /// Closed windows for Super+Shift+T (`reopen.rs`).
    pub(crate) reopen: reopen::Reopen,
}

impl Wm {
    pub(crate) fn atom(&self, n: &str) -> Atom {
        if let Some(atom) = self.atoms.get(n) {
            return *atom;
        }
        // A name missing from the start-up list used to panic here and take
        // the whole session down (a window rule with `opacity` did that).
        // Ask the server instead; it is a rare, cheap round trip.
        self.c
            .intern_atom(false, n.as_bytes())
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|reply| reply.atom)
            .unwrap_or(x11rb::NONE)
    }

    pub(crate) fn prop(&self, w: Window, n: &str, t: Atom, v: &[u32]) -> Result<()> {
        self.c
            .change_property32(PropMode::REPLACE, w, self.atom(n), t, v)?;
        Ok(())
    }

    pub(crate) fn new() -> Result<Self> {
        // A typing error in config.toml or a theme must not end the session:
        // start with the last working settings and say what is wrong.
        let (cfg, config_problem) = Config::load_resilient();
        let (theme, theme_problem) = match Theme::load(&cfg.theme) {
            Ok(t) => (t, None),
            Err(e) => {
                eprintln!(
                    "niruwm: theme {:?} has an error, using niru-noir: {e}",
                    cfg.theme
                );
                (
                    Theme::load("niru-noir")?,
                    Some(format!(
                        "Theme {}: {e}\nUsing niru-noir until it is fixed.",
                        cfg.theme
                    )),
                )
            }
        };
        let startup_problem = match (config_problem, theme_problem) {
            (Some(a), Some(b)) => Some(format!("{a}\n{b}")),
            (a, b) => a.or(b),
        };
        let wallpaper = Wallpaper::new(&cfg.wallpaper, &cfg.theme);
        let monitor_cfg = monitor_config(&cfg);
        let (c, s) = x11rb::connect(None)?;
        let root = c.setup().roots[s].root;
        let screen_w = c.setup().roots[s].width_in_pixels;
        let screen_h = c.setup().roots[s].height_in_pixels;
        // The server sends RRNotify (outputs, CRTCs, and the RandR 1.5
        // monitors of `xrandr --setmonitor`) only to a client that said it
        // speaks RandR 1.2 or later.
        let _ = c
            .randr_query_version(1, 5)
            .ok()
            .and_then(|cookie| cookie.reply().ok());
        let _ = c.randr_select_input(
            root,
            NotifyMask::SCREEN_CHANGE | NotifyMask::OUTPUT_CHANGE | NotifyMask::CRTC_CHANGE,
        );

        // SubstructureRedirect is the standard "no other WM" lock. It fails
        // cleanly when another window manager owns the display, so the session
        // returns to SDDM instead of drawing over another desktop.
        c.change_window_attributes(
            root,
            &ChangeWindowAttributesAux::new().event_mask(
                EventMask::SUBSTRUCTURE_REDIRECT
                    | EventMask::SUBSTRUCTURE_NOTIFY
                    | EventMask::PROPERTY_CHANGE
                    | EventMask::STRUCTURE_NOTIFY
                    | EventMask::KEY_PRESS
                    | EventMask::BUTTON_PRESS
                    | EventMask::POINTER_MOTION
                    | EventMask::ENTER_WINDOW
                    | EventMask::FOCUS_CHANGE,
            ),
        )?
        .check()
        .map_err(|e| {
            eprintln!("niruwm: cannot take over the display: {e:?}");
            "Another window manager is already running on this display"
        })?;

        let mut atoms = HashMap::new();
        for n in [
            "_NET_SUPPORTED",
            "_NET_SUPPORTING_WM_CHECK",
            "_NET_WM_NAME",
            "UTF8_STRING",
            "WM_NAME",
            "_NET_CLIENT_LIST",
            "_NET_CLIENT_LIST_STACKING",
            "_NET_ACTIVE_WINDOW",
            "_NET_CURRENT_DESKTOP",
            "_NET_NUMBER_OF_DESKTOPS",
            "_NET_DESKTOP_NAMES",
            "_NET_WM_DESKTOP",
            "_NET_WM_WINDOW_TYPE",
            "_NET_WM_WINDOW_TYPE_DOCK",
            "_XEMBED_INFO",
            "_NET_WM_WINDOW_TYPE_DESKTOP",
            "_NET_WM_WINDOW_TYPE_DIALOG",
            "_NET_WM_WINDOW_TYPE_NORMAL",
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
            "_NET_WM_STATE",
            "_NET_WM_STATE_FULLSCREEN",
            "_NET_WM_STATE_HIDDEN",
            "_NET_WM_STATE_ABOVE",
            "_NET_WM_STATE_STICKY",
            "_NET_WM_STATE_DEMANDS_ATTENTION",
            "_NET_WM_STRUT_PARTIAL",
            "_NET_WM_STRUT",
            "_NET_WM_PID",
            "WM_PROTOCOLS",
            "WM_DELETE_WINDOW",
            "WM_STATE",
            "WM_TAKE_FOCUS",
            "_NIRUWM_COMMAND",
            "_NIRU_TRAY_ACTIVATE",
            "_NIRUWM_CONFIG_ACK",
            "_NIRUWM_ACK_CONTROL",
            "_NIRUWM_THEME",
            "_NIRUWM_LAYOUT",
            "_NIRUWM_BAR_CONTROL",
            "_NIRUWM_BAR_RESTART_SERIAL",
            "_NIRUWM_RESTART_CONTROL",
            "_NIRUWM_RESTART_ACK",
            "_NIRUWM_BAR_STATE",
            "_NIRUWM_QUIT",
            nirux_ipc::prop::WM_LOCK.name,
            nirux_ipc::prop::LOCK_READY.name,
            "_NIRUWM_MONITORS",
            "_NIRUWM_SCRATCHPADS",
            "_NIRUWM_SCRATCH_SLOT",
            "_NIRUWM_URGENT",
            "_NIRUWM_PIP",
            "WM_WINDOW_ROLE",
            "_NIRUWM_SWALLOW",
            "_NIRUWM_SWALLOWED_BY",
            nirux_ipc::prop::STUDIO.name,
            "_NIRUWM_KEEP_MAPPED",
            "_NIRUWM_CLOSED",
            nirux_ipc::prop::PRESENTING.name,
            "_NET_WM_STATE_MODAL",
            "_NET_WM_WINDOW_OPACITY",
            "_NIRUWM_WALLPAPER_STATE",
            // Renamed by the layout save; a name missing from this list would
            // abort the manager when the command arrived.
            "_NIRUWM_LAYOUT_SAVE_ACK",
            "_NIRUWM_LAYOUT_SAVE_SERIAL",
            "_NIRUWM_DO",
            "_NIRUWM_DO_RESULT",
            "_NIRUWM_DO_CONTROL",
            "_NIRUWM_SESSION_DUMP",
            "_NIRUWM_PLACE",
            "_NIRUWM_PLACE_RESULT",
            "_NIRUWM_HANDOFF_CONTROL",
            modes::MODE_PROPERTY,
            marks::MARK_PROPERTY,
            nirux_ipc::prop::STUDIO_SAVED.name,
            crate::desktop_mode::STATE,
            tiling::TILE_PROPERTY,
            state::STATE_PROPERTY,
        ] {
            atoms.insert(n, c.intern_atom(false, n.as_bytes())?.reply()?.atom);
        }

        let mut wm = Self {
            c,
            root,
            screen_w,
            screen_h,
            atoms,
            published_root: HashMap::new(),
            published_client_desktops: None,
            clients: vec![],
            docks: HashSet::new(),
            recently_gone: VecDeque::new(),
            focus: None,
            cfg,
            theme,
            layout: Layout::Tile,
            bars: Vec::new(),
            bar_all: false,
            bar_visible: true,
            children: Vec::new(),
            helpers: HelperPool::new(4),
            hidden: HashSet::new(),
            kept: HashSet::new(),
            present_checked: std::time::Instant::now(),
            present_off_for: None,
            present_watching: false,
            lock_marker: None,
            withdrawn: HashSet::new(),
            dismissed: HashSet::new(),
            tray_pending: HashMap::new(),
            focus_pid_seen: None,
            dragging: None,
            focus_dirty: false,
            bindings: Vec::new(),
            wallpaper,
            monitors: Vec::new(),
            departed: HashMap::new(),
            multi_monitor: false,
            focused_monitor: 0,
            monitor_cfg,
            scratch_shown: None,
            scratch_return: None,
            scratch_launching: [None; 10],
            scratch_enter_quiet: None,
            focus_rate: scratch::FocusRate::default(),
            pointer_focus_paused: None,
            layout_pointer: None,
            focus_loop_reported: None,
            scratch_hide_pending: false,
            adopting: false,
            panics: Vec::new(),
            log_checked: None,
            keys_released: false,
            last_bar_start: std::time::Instant::now(),
            pending_restore: Vec::new(),
            urgent_counter: 0,
            swallow_enabled: true,
            swallow_adopted: Vec::new(),
            studio_daws: HashSet::new(),
            studio_auto: false,
            studio_off_at: None,
            restore_focus: None,
            last_focus: HashMap::new(),
            restore_remaining: 0,
            restore_deadline: None,
            pending_placements: Vec::new(),
            placement_deadline: None,
            placement_view: Vec::new(),
            placement_focus_monitor: None,
            placement_focus: None,
            restart_requested: false,
            restart_saved: HashMap::new(),
            overview: overview::Overview::default(),
            session_hooks: session_hooks::SessionHooks::default(),
            display_wake: display_wake::WakeWatch::default(),
            mode: String::new(),
            pending: None,
            keymap: Vec::new(),
            mode_exit_codes: Vec::new(),
            view_now: None,
            view_prev: None,
            do_problem: None,
            key_time: x11rb::CURRENT_TIME,
            next_scroll_col: 1,
            scroll_drawn: HashMap::new(),
            scroll_anim: HashMap::new(),
            desk: desktop_mode::DeskModes::default(),
            reopen: reopen::Reopen::default(),
        };
        let (monitors, multi) = randr::read(&wm.c, root, screen_w, screen_h, &wm.monitor_cfg);
        wm.wallpaper.set_outputs(randr::outputs(&wm.c, root));
        wm.focused_monitor = crate::monitor::primary(&monitors, &wm.monitor_cfg);
        wm.monitors = monitors;
        wm.multi_monitor = multi;
        // A manager started again after a crash keeps the switch the user
        // set with `niructl swallow`, which the root window still carries.
        let restarted = std::env::var_os("NIRUWM_RESTARTED").is_some_and(|v| v == "1");
        wm.session_hooks = session_hooks::SessionHooks::new(!restarted, std::time::Instant::now());
        // `[update] auto_reload = "idle"`: look at the idle time once a minute.
        wm.session_hooks.watch_idle_reload(
            std::time::Instant::now(),
            crate::auto_reload::load_settings().0.mode == crate::auto_reload::Mode::Idle,
        );
        // DPMS wakes, for the look at the screens after them.
        wm.watch_dpms();
        wm.swallow_enabled = if restarted {
            swallow::published_switch(&wm).unwrap_or(wm.cfg.swallow.enabled)
        } else {
            wm.cfg.swallow.enabled
        };
        wm.announce()?;
        wm.publish_studio_support();
        wm.desk_init();
        wm.resolve_bindings()?;
        wm.grab()?;
        let existing = wm.c.query_tree(root)?.reply()?.children;
        let viewable: Vec<Window> = existing
            .into_iter()
            .filter(|w| {
                wm.c.get_window_attributes(*w)
                    .ok()
                    .and_then(|c| c.reply().ok())
                    .map(|a| a.map_state == MapState::VIEWABLE && !a.override_redirect)
                    .unwrap_or(false)
            })
            .collect();
        // After a crash the session starts the window manager again in the
        // same X session: every window is still there (the save-set mapped the
        // hidden ones). They keep their workspaces through `_NET_WM_DESKTOP`
        // and their scratchpad slots through `_NIRUWM_SCRATCH_SLOT`.
        // A deliberate restart (`niructl restart-wm`) also left the windows'
        // screens, layouts, order and focus, and kept the hidden windows
        // unmapped instead of letting the save-set show them.
        let restart_state = if restarted { restart::read() } else { None };
        if let Some(state) = &restart_state {
            wm.apply_restart_monitors(state);
            wm.restart_saved = state.clients.iter().map(|c| (c.win, c.clone())).collect();
        }
        let adopt = wm.restart_candidates(restart_state.as_ref(), viewable);
        wm.adopting = true;
        for w in adopt {
            if let Err(e) = wm.manage(w) {
                eprintln!("niruwm: could not adopt window {w}: {e}");
            }
        }
        wm.adopting = false;
        wm.restart_saved.clear();
        if let Some(state) = &restart_state {
            if let Err(e) = wm.finish_restart(state) {
                eprintln!("niruwm: restart state only partly applied: {e}");
            }
            restart::remove();
        }
        wm.relink_swallowed();
        // The closed windows a manager before this one (in this X session)
        // remembered.
        wm.adopt_closed();
        wm.arrange()?;
        wm.start_bar();
        // Set the wallpaper once the WM owns the display; a failure here must
        // not stop the session, so it is reported and ignored.
        if let Err(e) = wm.wallpaper.apply() {
            eprintln!("niruwm: wallpaper: {e}");
        }
        wm.publish_wallpaper()?;
        // Bring back what was open last time, when the user asked for it. A
        // failure here costs comfort, never the session.
        // A restart after a crash must not start the saved programs a second
        // time: they are still running.
        if restarted && restart_state.is_none() {
            eprintln!("niruwm: started again after a crash; keeping the open windows");
            crate::events_log::record("wm", "crash");
        } else if restarted {
            crate::events_log::record("wm", "restart");
        } else {
            let boot = crate::events_log::boot_time().unwrap_or(0);
            crate::events_log::record("wm", &format!("start:{boot}"));
        }
        wm.present_startup();
        if wm.cfg.restore_session && !restarted {
            if let Err(e) = wm.restore_session() {
                eprintln!("niruwm: could not restore the session: {e}");
            }
        }
        if let Some(problem) = startup_problem {
            wm.settings_problem(&problem);
        }
        Ok(wm)
    }

    /// Advertise EWMH support. Panels (NIRUBAR, polybar), pagers and
    /// `wmctrl` all decide what to show from `_NET_SUPPORTED`.
    fn announce(&self) -> Result<()> {
        let check = self.c.generate_id()?;
        self.c.create_window(
            0,
            check,
            self.root,
            -1,
            -1,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            // No event mask is needed: XSendEvent with an empty mask delivers
            // to the client that created the window (this WM), exactly once.
            &CreateWindowAux::new(),
        )?;
        self.prop(
            self.root,
            "_NET_SUPPORTING_WM_CHECK",
            AtomEnum::WINDOW.into(),
            &[check],
        )?;
        self.prop(
            check,
            "_NET_SUPPORTING_WM_CHECK",
            AtomEnum::WINDOW.into(),
            &[check],
        )?;
        self.prop(
            check,
            "_NIRUWM_BAR_CONTROL",
            AtomEnum::CARDINAL.into(),
            &[1],
        )?;
        // `niructl do` (NIRUWM 0.26) checks this before sending a request.
        self.prop(check, "_NIRUWM_DO_CONTROL", AtomEnum::CARDINAL.into(), &[1])?;
        // `nirulink` (session handoff) checks this, the protocol version of
        // `session-dump` and placements, before sending either.
        self.prop(
            check,
            "_NIRUWM_HANDOFF_CONTROL",
            AtomEnum::CARDINAL.into(),
            &[handoff::VERSION],
        )?;
        // Which process owns the check window: `niructl restart-wm` waits for
        // a different one. The window id alone can repeat, because the X
        // server may give the next client the same id range.
        self.prop(
            check,
            "_NET_WM_PID",
            AtomEnum::CARDINAL.into(),
            &[std::process::id()],
        )?;
        // `niructl restart-wm` checks this before asking: only a session
        // script that knows the restart status may be handed one.
        if restart::session_supports_restart() {
            self.prop(
                check,
                "_NIRUWM_RESTART_CONTROL",
                AtomEnum::CARDINAL.into(),
                &[1],
            )?;
        }
        self.c.change_property8(
            PropMode::REPLACE,
            check,
            self.atom("_NET_WM_NAME"),
            self.atom("UTF8_STRING"),
            format!("NIRUWM {}", env!("CARGO_PKG_VERSION")).as_bytes(),
        )?;
        let supported: Vec<u32> = self
            .atoms
            .iter()
            .filter(|(n, _)| n.starts_with("_NET_") && **n != "_NET_SUPPORTED")
            .map(|(_, a)| *a)
            .collect();
        self.prop(
            self.root,
            "_NET_SUPPORTED",
            AtomEnum::ATOM.into(),
            &supported,
        )?;
        self.prop(
            self.root,
            "_NET_NUMBER_OF_DESKTOPS",
            AtomEnum::CARDINAL.into(),
            &[9],
        )?;
        self.c.change_property8(
            PropMode::REPLACE,
            self.root,
            self.atom("_NET_DESKTOP_NAMES"),
            self.atom("UTF8_STRING"),
            b"1\x002\x003\x004\x005\x006\x007\x008\x009\x00",
        )?;
        // The running control client can rely on an acknowledgement after a
        // reload or theme change instead of guessing with a sleep. Old
        // managers lack this property, so `niructl` can stay compatible.
        self.prop(
            self.root,
            "_NIRUWM_ACK_CONTROL",
            AtomEnum::CARDINAL.into(),
            &[1],
        )?;
        self.publish_theme()?;
        self.publish_layout_readonly()?;
        self.publish_swallow();
        // A manager started again (or after a crash) starts in the normal
        // keys: clear a mode the previous one left on the root.
        self.c.change_property8(
            PropMode::REPLACE,
            self.root,
            self.atom(modes::MODE_PROPERTY),
            self.atom("UTF8_STRING"),
            b"",
        )?;
        Ok(())
    }

    /// Publish the layout that is actually in effect for the focused screen.
    /// The layout of the workspace shown on the focused screen.
    pub(crate) fn layout(&self) -> Layout {
        self.monitors
            .get(self.focused_monitor)
            .map(Monitor::layout)
            .unwrap_or(Layout::Tile)
    }

    /// Give the focused screen's active workspace another layout.
    pub(crate) fn set_layout(&mut self, layout: Layout) {
        if let Some(m) = self.monitors.get_mut(self.focused_monitor) {
            m.set_layout(layout);
        } else {
            self.layout = layout;
        }
        self.layout = layout;
    }

    /// The layout label includes the session-only Scroll column mode.
    pub(crate) fn layout_label(&self) -> String {
        self.monitors
            .get(self.focused_monitor)
            .map(Monitor::layout_label)
            .unwrap_or_else(|| self.layout.name().to_string())
    }

    /// Set the focused Scroll workspace to one or two visible columns.
    /// Returns false when the focused workspace is not Scroll.
    pub(crate) fn set_scroll_columns(
        &mut self,
        mode: Option<crate::layout::ScrollColumns>,
    ) -> bool {
        let Some(monitor) = self.monitors.get_mut(self.focused_monitor) else {
            return false;
        };
        if monitor.layout() != Layout::Scroll {
            return false;
        }
        let mode = mode.unwrap_or_else(|| monitor.scroll_columns().toggle());
        monitor.set_scroll_columns(mode);
        // One or two visible columns is the whole workspace's look: columns
        // given a width of their own take the new default again.
        let mi = self.focused_monitor;
        let tag = self.active_tag();
        let changed: Vec<Window> = self
            .clients
            .iter_mut()
            .filter(|c| c.monitor == mi && c.tag == tag && c.scroll_width.is_some())
            .map(|c| {
                c.scroll_width = None;
                c.win
            })
            .collect();
        for w in changed {
            self.store_tile_state(w);
        }
        true
    }

    /// Announce the layout without writing the config; used where only a
    /// shared reference to the manager exists.
    fn publish_layout_readonly(&self) -> Result<()> {
        self.c.change_property8(
            PropMode::REPLACE,
            self.root,
            self.atom("_NIRUWM_LAYOUT"),
            self.atom("UTF8_STRING"),
            self.layout_label().as_bytes(),
        )?;
        Ok(())
    }

    /// Announce the layout and let the config remember it straight away.
    ///
    /// Writing on every key press keeps the file the truth at all times, so a
    /// layout survives a crash as well as a clean logout. It is one small
    /// file write per change, not per frame.
    fn publish_layout(&mut self) -> Result<()> {
        self.c.change_property8(
            PropMode::REPLACE,
            self.root,
            self.atom("_NIRUWM_LAYOUT"),
            self.atom("UTF8_STRING"),
            self.layout_label().as_bytes(),
        )?;
        // Layouts are per workspace, so the file says which one each shows
        // and an update keeps the arrangement the user chose.
        self.remember_layouts()
    }

    /// Write the current workspace layouts back to the shared config.
    ///
    /// NIRUWM is not the only reader: NIRUBAR and NIRUIDLE share the file, and
    /// the user's comments document it. The edit is therefore made with a
    /// format-preserving TOML editor, the result is re-read by the same loader
    /// as a fresh start, and the file is replaced atomically. Any doubt leaves
    /// the working file untouched.
    fn remember_layouts(&self) -> Result<()> {
        let path = crate::config::directory().join("config.toml");
        let Ok(original) = std::fs::read_to_string(&path) else {
            return Ok(());
        };
        let common: Vec<crate::monitor::WorkspaceState> = common_workspace_states(&self.monitors);
        let per_screen: Vec<(String, Vec<crate::monitor::WorkspaceState>)> = self
            .monitors
            .iter()
            .map(|m| (m.name.clone(), m.states.clone()))
            .collect();
        let Some(updated) = rewrite_workspace_states(&original, &common, &per_screen) else {
            eprintln!(
                "niruwm: workspace layouts were not written: the config could not be edited safely"
            );
            return Ok(());
        };
        if updated == original {
            return Ok(());
        }
        // The new text must load exactly as a fresh start would load it.
        if updated.parse::<toml::Value>().is_err() {
            eprintln!(
                "niruwm: workspace layouts were not written: the edited config would be invalid"
            );
            return Ok(());
        }
        // The file may be a symlink into a dotfiles repository; write through
        // the link instead of replacing it with a regular file.
        let real = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        let Some(parent) = real.parent() else {
            return Ok(());
        };
        let temp = parent.join(format!(".config.toml.niruwm-{}", std::process::id()));
        if std::fs::write(&temp, &updated).is_err() {
            return Ok(());
        }
        if let Ok(meta) = std::fs::metadata(&real) {
            let _ = std::fs::set_permissions(&temp, meta.permissions());
        }
        if std::fs::rename(&temp, &real).is_err() {
            let _ = std::fs::remove_file(&temp);
        }
        Ok(())
    }

    /// Publish the theme that is actually in effect, not just the one in the
    /// configuration file.
    fn publish_theme(&self) -> Result<()> {
        self.c.change_property8(
            PropMode::REPLACE,
            self.root,
            self.atom("_NIRUWM_THEME"),
            self.atom("UTF8_STRING"),
            self.cfg.theme.as_bytes(),
        )?;
        Ok(())
    }

    /// Re-read the screens after a hotplug or resolution change.
    ///
    /// Windows on a screen that disappeared move to the first remaining one,
    /// and each surviving screen keeps its active workspace.
    /// Restart the bars after a monitor change.
    ///
    /// A bar per monitor is tied to one screen's geometry, so a hotplug needs
    /// new bars rather than moved ones: the width and the strut both change.
    /// One bar for every monitor follows `_NIRUWM_MONITORS` and RandR itself
    /// and moves its windows in place, so it keeps running.
    pub(crate) fn restart_bars_if_owning(&mut self) {
        if self.bar_all
            && self.bar_active()
            && !self.bars.is_empty()
            && self
                .bars
                .iter_mut()
                .all(|child| matches!(child.try_wait(), Ok(None)))
        {
            return;
        }
        self.start_bar();
    }

    /// Re-read the screens, and apply them only when a screen, its geometry
    /// or its workspaces changed. Unlike `refresh_monitors` it leaves the
    /// focus alone when nothing changed.
    pub(crate) fn refresh_monitors_if_changed(&mut self) -> Result<()> {
        let (monitors, _) = randr::read(
            &self.c,
            self.root,
            self.screen_w,
            self.screen_h,
            &self.monitor_cfg,
        );
        if screen_layout(&monitors) == screen_layout(&self.monitors) {
            return Ok(());
        }
        self.refresh_monitors()
    }

    pub(crate) fn refresh_monitors(&mut self) -> Result<()> {
        let (mut monitors, multi) = randr::refresh(
            &self.c,
            self.root,
            self.screen_w,
            self.screen_h,
            &self.monitor_cfg,
            &self.monitors,
        );
        let count = monitors.len().max(1);
        let previous = self.monitors.clone();
        // Screens that left: remember what they showed.
        for old in &previous {
            if !monitors.iter().any(|m| m.name == old.name) {
                self.departed.insert(
                    old.name.clone(),
                    DepartedMonitor {
                        active: old.active,
                        states: old.states.clone(),
                    },
                );
            }
        }
        // Screens that came back show the workspace they showed when they left.
        for m in monitors.iter_mut() {
            if previous.iter().any(|p| p.name == m.name) {
                continue;
            }
            if let Some(departed) = self.departed.remove(&m.name) {
                if departed.active < m.workspaces.len() {
                    m.active = departed.active;
                }
                m.states = departed.states;
            }
        }
        // Re-home by output name: RandR may reorder outputs.
        for c in self.clients.iter_mut() {
            // A window whose screen returned goes back to it, unless the user
            // moved it away from the screen it was parked on.
            if let Some(home) = c.home.clone() {
                if let Some(i) = monitors.iter().position(|m| m.name == home.output) {
                    if c.monitor_name == home.moved_to {
                        c.monitor_name = home.output.clone();
                        if (home.tag as usize) < monitors[i].workspaces.len() {
                            c.tag = home.tag;
                        }
                    }
                    c.home = None;
                }
            }
            let index = monitors.iter().position(|m| m.name == c.monitor_name);
            c.monitor = match index {
                Some(i) => i,
                None => self.focused_monitor.min(monitors.len().saturating_sub(1)),
            };
            if let Some(m) = monitors.get(c.monitor) {
                if index.is_none() && c.home.is_none() && !c.monitor_name.is_empty() {
                    c.home = Some(Home {
                        output: c.monitor_name.clone(),
                        tag: c.tag,
                        moved_to: m.name.clone(),
                    });
                }
                if index.is_none() {
                    if let Some(home) = c.home.as_mut() {
                        home.moved_to = m.name.clone();
                    }
                }
                c.monitor_name = m.name.clone();
                if (c.tag as usize) >= m.workspaces.len() {
                    c.tag = m.active as u32;
                }
            }
        }
        // Tiling state belongs to the workspace, not to the monitor index:
        // re-home it by output name so a hotplug keeps each workspace's ratio,
        // master count, layout and Scroll viewport.
        for m in monitors.iter_mut() {
            if let Some(old) = previous.iter().find(|p| p.name == m.name) {
                m.states = old.states.clone();
                let count = m.workspaces.len().max(1);
                let default = m.default_ratio();
                m.states.resize_with(count, || {
                    crate::monitor::WorkspaceState::default_for(default)
                });
            }
        }
        if self.focused_monitor >= count {
            self.focused_monitor = count - 1;
        }
        // A resume, a DPMS wake or a dock can send several screen-change
        // events while nothing a bar or wallpaper depends on changed. Only a
        // real change (a screen, its geometry or its workspaces) restarts the
        // bars and repaints the wallpapers; the windows are re-homed either way.
        let changed = screen_layout(&previous) != screen_layout(&monitors);
        self.monitors = monitors;
        self.multi_monitor = multi;
        if changed || (self.bars.is_empty() && self.bar_active()) {
            // Re-set every screen for its new size and position. Saved per-screen
            // pictures are kept; nothing is reset because a cable moved.
            self.wallpaper
                .set_outputs(randr::outputs(&self.c, self.root));
            if let Err(e) = self.wallpaper.apply_all() {
                eprintln!("niruwm: wallpaper: {e}");
            }
            self.publish_wallpaper()?;
            self.restart_bars_if_owning();
        }
        // Focus followed the pointer at login; after a hotplug a window is
        // more useful than an empty screen.
        let active = self
            .monitors
            .get(self.focused_monitor)
            .map(|m| m.active as u32)
            .unwrap_or(0);
        let target = self.clients.iter().find(|c| {
            c.monitor == self.focused_monitor
                && c.tag == active
                && c.swallowed_by.is_none()
                && !self.withdrawn.contains(&c.win)
        });
        if let Some(c) = target {
            let w = c.win;
            self.set_focus(w)?;
        }
        self.arrange()
    }

    /// Publish what actually reached every screen.
    ///
    /// The configuration says what should be shown; this property is the
    /// only claim about what the running session rendered. JSON keeps it
    /// readable from niructl and from the settings window without inventing a
    /// second protocol.
    pub(crate) fn publish_wallpaper(&self) -> Result<()> {
        let states: Vec<serde_json::Value> = self
            .wallpaper
            .rendered()
            .iter()
            .map(|s| {
                serde_json::json!({
                    "output": s.output,
                    "mode": s.kind,
                    "image": s.path,
                    "scale": s.scale,
                    "source": s.source,
                    "note": s.note,
                })
            })
            .collect();
        let text = serde_json::json!({
            "rendered": true,
            "outputs": states,
        })
        .to_string();
        let atom = self.atom("_NIRUWM_WALLPAPER_STATE");
        self.c.change_property8(
            x11rb::protocol::xproto::PropMode::REPLACE,
            self.root,
            atom,
            x11rb::protocol::xproto::AtomEnum::STRING,
            text.as_bytes(),
        )?;
        Ok(())
    }

    fn bar_bottom(&self) -> bool {
        self.cfg.bar.position.eq_ignore_ascii_case("bottom")
    }

    fn bar_active(&self) -> bool {
        self.cfg.bar.enabled && self.bar_visible
    }

    pub(crate) fn bar_state(&self) -> &'static str {
        if !self.cfg.bar.enabled {
            "disabled"
        } else if !self.bar_visible {
            "hidden"
        } else if self.bar_bottom() {
            "bottom"
        } else {
            "top"
        }
    }

    fn publish_bar_state(&self) {
        if let Err(e) = self.c.change_property8(
            PropMode::REPLACE,
            self.root,
            self.atom("_NIRUWM_BAR_STATE"),
            self.atom("UTF8_STRING"),
            self.bar_state().as_bytes(),
        ) {
            eprintln!("niruwm: cannot publish bar state: {e}");
        }
    }

    /// The WM alone owns bars in session and standalone launches.
    fn start_bar(&mut self) {
        self.stop_bars();
        self.last_bar_start = std::time::Instant::now();
        if !self.bar_active() {
            self.publish_bar_state();
            return;
        }
        let edge = if self.bar_bottom() { "bottom" } else { "top" };
        // One bar process for every monitor: one set of sources, a window per
        // screen, placed from `_NIRUWM_MONITORS`.
        self.bar_all = bar_supports_all_monitors();
        if self.bar_all {
            match Command::new("nirubar")
                .arg("--all-monitors")
                .arg("--position")
                .arg(edge)
                .spawn()
            {
                Ok(child) => self.bars.push(child),
                Err(e) => eprintln!("niruwm: cannot start nirubar: {e}"),
            }
            self.publish_bar_state();
            return;
        }
        // An older NIRUBAR: one bar per monitor. Each is told where it
        // belongs, and the edge, so it covers that screen only and its
        // workspace cells describe it.
        for m in &self.monitors {
            let geometry = format!(
                "{},{},{},{},{}",
                m.rect.x, m.rect.y, m.rect.w, m.rect.h, m.name
            );
            match Command::new("nirubar")
                .arg("--monitor")
                .arg(geometry)
                .arg("--position")
                .arg(edge)
                .spawn()
            {
                Ok(child) => self.bars.push(child),
                Err(e) => eprintln!("niruwm: cannot start nirubar: {e}"),
            }
        }
        self.publish_bar_state();
    }

    /// Stop every bar and wait for it, so none survives a reload or logout.
    pub(crate) fn stop_bars(&mut self) {
        // Give the bar a chance to release its X resources and terminate its
        // owned status followers. SIGKILL alone leaves those children orphaned.
        for bar in &self.bars {
            unsafe {
                libc::kill(bar.id() as i32, libc::SIGTERM);
            }
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        for mut b in self.bars.drain(..) {
            loop {
                match b.try_wait() {
                    Ok(Some(_)) | Err(_) => break,
                    Ok(None) if std::time::Instant::now() < deadline => {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    Ok(None) => {
                        let _ = b.kill();
                        break;
                    }
                }
            }
            let _ = b.wait();
        }
    }

    pub(crate) fn set_bar_visible(&mut self, visible: bool) {
        if visible {
            self.bar_visible = true;
            if !self.cfg.bar.enabled {
                self.cfg.bar.enabled = true;
                self.remember_bar_settings();
            }
            self.start_bar();
        } else {
            self.bar_visible = false;
            self.stop_bars();
            self.publish_bar_state();
        }
    }

    pub(crate) fn set_bar_position(&mut self, position: &str) {
        self.cfg.bar.position = if position.eq_ignore_ascii_case("bottom") {
            "bottom".into()
        } else {
            "top".into()
        };
        self.cfg.bar.enabled = true;
        self.bar_visible = true;
        self.start_bar();
        self.remember_bar_settings();
    }

    pub(crate) fn cycle_bar(&mut self) {
        if !self.bar_active() {
            self.set_bar_position("top");
        } else if self.bar_bottom() {
            self.set_bar_visible(false);
        } else {
            self.set_bar_position("bottom");
        }
    }

    fn remember_bar_settings(&self) {
        let path = crate::config::directory().join("config.toml");
        let Ok(original) = std::fs::read_to_string(&path) else {
            return;
        };
        let Some(updated) = rewrite_bar_settings(&original, &self.cfg.bar) else {
            eprintln!(
                "niruwm: bar settings were not written: the config could not be edited safely"
            );
            return;
        };
        if updated == original {
            return;
        }
        if updated.parse::<toml::Value>().is_err() {
            eprintln!("niruwm: bar settings were not written: the edited config would be invalid");
            return;
        }
        let real = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        let Some(parent) = real.parent() else {
            return;
        };
        let temp = parent.join(format!(".config.toml.niruwm-{}", std::process::id()));
        if std::fs::write(&temp, &updated).is_err() {
            return;
        }
        if let Ok(meta) = std::fs::metadata(&real) {
            let _ = std::fs::set_permissions(&temp, meta.permissions());
        }
        if std::fs::rename(&temp, &real).is_err() {
            let _ = std::fs::remove_file(&temp);
        }
    }

    /// Start a bar again after it died on its own.
    ///
    /// A bar is not optional furniture: without it the workspaces are invisible
    /// and the session looks broken. It died for some reason, so the restart is
    /// paced: at most one attempt every ten seconds, and the attempts are
    /// logged, so a bar that cannot start cannot turn into a loop.
    pub(crate) fn restart_bars(&mut self) {
        if !self.bar_active() {
            return;
        }
        let now = std::time::Instant::now();
        if now.duration_since(self.last_bar_start).as_secs() < 10 {
            return;
        }
        let mut dead = self.bars.is_empty();
        let mut crashed = false;
        for child in &mut self.bars {
            if let Ok(Some(status)) = child.try_wait() {
                eprintln!("niruwm: the bar exited ({status}); starting it again");
                dead = true;
                crashed = true;
            }
        }
        if crashed {
            crate::events_log::record("bar", "crash");
        }
        if !dead {
            return;
        }
        self.last_bar_start = now;
        self.stop_bars();
        self.start_bar();
    }

    /// Reload configuration, theme and bindings. A broken file keeps the
    /// working runtime instead of leaving a half-applied state.
    ///
    /// The boolean says whether the new configuration was applied; `false`
    /// means the previous working state is still in use. `niructl` exposes
    /// that distinction instead of reporting a fixed sleep as success.
    pub(crate) fn reload(&mut self) -> Result<bool> {
        let cfg = match Config::load_resilient() {
            (c, None) => c,
            (_, Some(problem)) => {
                eprintln!("niruwm: reload rejected: {problem}");
                let first = problem.lines().next().unwrap_or_default().to_string();
                self.settings_problem(&format!(
                    "{first}\nThe current settings stay until the file is fixed."
                ));
                return Ok(false);
            }
        };
        let theme = match Theme::load(&cfg.theme) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("niruwm: reload rejected: {e}");
                self.settings_problem(&format!(
                    "Theme {}: {e}\nThe current theme stays until it is fixed.",
                    cfg.theme
                ));
                return Ok(false);
            }
        };
        let old_height = self.cfg.bar_height;
        let old_enabled = self.cfg.bar.enabled;
        let old_position = self.cfg.bar.position.clone();
        let old_monitors = self.monitor_cfg.clone();
        let old_theme = self.cfg.theme.clone();
        let old_swallow = self.cfg.swallow.enabled;
        let old_reopen = self.cfg.reopen.enabled;
        self.cfg = cfg;
        self.reopen_config_changed(old_reopen);
        // `[modes.auto_meeting]` may have been turned on or off.
        self.meeting_read();
        // A changed `[swallow] enabled` wins over the runtime switch; an
        // unchanged file keeps what `niructl swallow` set.
        if self.cfg.swallow.enabled != old_swallow {
            self.set_swallow(self.cfg.swallow.enabled);
        }
        self.theme = theme;
        self.publish_theme()?;
        self.monitor_cfg = monitor_config(&self.cfg);
        self.wallpaper = Wallpaper::new(&self.cfg.wallpaper, &self.cfg.theme);
        self.wallpaper
            .set_outputs(randr::outputs(&self.c, self.root));
        // `apply` keeps the theme picture where theme following is on and
        // picks a fresh picture only where the configured mode says so.
        if let Err(e) = self.wallpaper.apply() {
            eprintln!("niruwm: wallpaper reload: {e}");
        }
        self.publish_wallpaper()?;
        if old_theme != self.cfg.theme {
            let terminal_theme = self.cfg.theme.clone();
            self.run_terminal_theme_hook(&terminal_theme);
        }
        self.resolve_bindings()?;
        self.grab()?;
        if self.monitor_cfg != old_monitors {
            // Workspace counts/names/primary changed: rebuild screens and bars.
            self.refresh_monitors()?;
        } else if self.cfg.bar_height != old_height
            || self.cfg.bar.enabled != old_enabled
            || self.cfg.bar.position != old_position
        {
            self.start_bar();
        }
        self.update_borders()?;
        Ok(true)
    }

    pub(crate) fn start(&mut self, program: &[String]) {
        self.spawn_owned(program);
    }

    /// Let NIRUX regenerate kitty/fish colours after a theme change. The hook
    /// is optional, detached, and owns no state in the window manager.
    pub(crate) fn run_terminal_theme_hook(&mut self, theme: &str) {
        let home_hook = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .map(|home| home.join(".local/bin/nirux-theme-hook"));
        let hook = home_hook.filter(|path| path.is_file()).or_else(|| {
            std::env::var_os("PATH").and_then(|paths| {
                std::env::split_paths(&paths)
                    .map(|dir| dir.join("nirux-theme-hook"))
                    .find(|path| path.is_file())
            })
        });
        if let Some(hook) = hook {
            self.spawn_detached(&[hook.to_string_lossy().into_owned(), theme.to_string()]);
        }
    }

    pub(crate) fn spawn_owned(&mut self, program: &[String]) {
        let _ = self.spawn_owned_pid(program);
    }

    /// Start an owned program and return its pid, for session matching.
    pub(crate) fn spawn_owned_pid(&mut self, program: &[String]) -> Option<u32> {
        self.spawn_owned_env(program, &[])
    }

    /// [`Self::spawn_owned_pid`] in a working directory (a reopened
    /// window's program starts where it ran before).
    pub(crate) fn spawn_owned_in(&mut self, program: &[String], cwd: Option<&str>) -> Option<u32> {
        let (cmd, args) = program.split_first()?;
        let mut command = Command::new(cmd);
        command.args(args);
        if let Some(dir) = cwd {
            command.current_dir(dir);
        }
        match command.spawn() {
            Ok(child) => {
                let pid = child.id();
                self.children.push(child);
                Some(pid)
            }
            Err(e) => {
                eprintln!("niruwm: cannot start {cmd}: {e}");
                self.missing_program(cmd, &e);
                None
            }
        }
    }

    /// [`Self::spawn_owned_pid`] with extra environment variables.
    pub(crate) fn spawn_owned_env(
        &mut self,
        program: &[String],
        env: &[(&str, &str)],
    ) -> Option<u32> {
        let (cmd, args) = program.split_first()?;
        match Command::new(cmd)
            .args(args)
            .envs(env.iter().copied())
            .spawn()
        {
            Ok(child) => {
                let pid = child.id();
                self.children.push(child);
                Some(pid)
            }
            Err(e) => {
                eprintln!("niruwm: cannot start {cmd}: {e}");
                self.missing_program(cmd, &e);
                None
            }
        }
    }

    /// A settings file with an error: say where, in a notification that
    /// stays until it is closed, instead of a session that ends. It waits a
    /// moment at login, so the notification daemon is up.
    pub(crate) fn settings_problem(&mut self, body: &str) {
        self.spawn_detached(&[
            "sh".into(),
            "-c".into(),
            "sleep 3; exec notify-send -u critical -a NIRUWM \"Settings error\" \"$1\"".into(),
            "sh".into(),
            format!("{body}\nFix it, then reload with Super+Shift+R or niructl reload."),
        ]);
    }

    /// Tell the person when a binding failed, not only the log.
    ///
    /// A keyboard shortcut that does nothing looks like a broken window
    /// manager. The name of the missing program, in a notification, is the
    /// difference between "this desktop is broken" and "install kitty".
    fn missing_program(&mut self, cmd: &str, e: &std::io::Error) {
        if e.kind() != std::io::ErrorKind::NotFound {
            return;
        }
        let body = format!("{cmd} is not installed; the key needs it");
        self.spawn_detached(&[
            "notify-send".into(),
            "-a".into(),
            "NIRUWM".into(),
            "Missing program".into(),
            body,
        ]);
    }

    /// Start a detached program without waiting for it at all.
    pub(crate) fn spawn_detached(&mut self, program: &[String]) {
        if let Some((cmd, args)) = program.split_first() {
            match Command::new(cmd).args(args).spawn() {
                Ok(child) => self.children.push(child),
                Err(e) => eprintln!("niruwm: cannot start {cmd}: {e}"),
            }
        }
    }

    /// `_NIRUWM_STUDIO` on the root says this session has studio mode. It is
    /// published "off" when absent; a value already there (a manager started
    /// again after a crash) is kept, so studio mode survives the restart.
    /// `niructl studio` owns the value from then on.
    pub(crate) fn publish_studio_support(&self) {
        let atom = self.atom(nirux_ipc::prop::STUDIO.name);
        let present = self
            .c
            .get_property(false, self.root, atom, AtomEnum::ANY, 0, 4)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .is_some_and(|reply| reply.type_ != 0);
        if !present {
            let _ = self.c.change_property8(
                PropMode::REPLACE,
                self.root,
                atom,
                self.atom("UTF8_STRING"),
                b"off",
            );
        }
    }

    /// A managed window appeared: the first DAW window turns studio mode on
    /// when `[studio] auto_enable` is set. Windows adopted after a restart
    /// are counted but do not turn it on again; closing them still turns an
    /// automatic studio mode off (niructl only does that when a DAW window
    /// turned it on).
    pub(crate) fn studio_window_added(&mut self, w: Window, class: &str) {
        if !self.cfg.studio.auto_enable || !self.cfg.studio.is_daw(class) {
            return;
        }
        if !self.studio_daws.insert(w) {
            return;
        }
        self.studio_off_at = None;
        if self.studio_auto {
            return;
        }
        self.studio_auto = true;
        if !self.adopting {
            self.spawn_helper(
                "studio-auto-on",
                &[
                    "niructl".into(),
                    "studio".into(),
                    "on".into(),
                    "--auto".into(),
                    "--quiet".into(),
                ],
            );
        }
    }

    /// A managed window went away: once the last DAW window has been gone
    /// for `STUDIO_AUTO_GRACE`, `studio_tick` turns auto studio mode off.
    pub(crate) fn studio_window_removed(&mut self, w: Window) {
        if self.studio_daws.remove(&w) && self.studio_daws.is_empty() && self.studio_auto {
            self.studio_off_at = Some(std::time::Instant::now() + STUDIO_AUTO_GRACE);
        }
    }

    /// Called from the event loop: after events and when
    /// `studio_off_at` is due (see `next_wake` in events.rs).
    pub(crate) fn studio_tick(&mut self) {
        let Some(at) = self.studio_off_at else {
            return;
        };
        if std::time::Instant::now() < at || !self.studio_daws.is_empty() {
            return;
        }
        let started = self.spawn_helper(
            "studio-auto-off",
            &[
                "niructl".into(),
                "studio".into(),
                "off".into(),
                "--auto".into(),
                "--quiet".into(),
            ],
        );
        // A busy helper pool tries again on the next tick.
        if started {
            self.studio_off_at = None;
            self.studio_auto = false;
        }
    }

    /// A presenting state file without `_NIRUWM_PRESENTING` on the root is
    /// from an earlier X session: nothing of it applies here.
    fn present_startup(&mut self) {
        let display = std::env::var("DISPLAY").unwrap_or_default();
        if crate::present::read(&display).is_some()
            && !crate::present::parse_property(&self.values(self.root, crate::present::PROPERTY))
        {
            eprintln!("niruwm: presenting state from an earlier session removed");
            crate::present::remove(&display);
        }
    }

    /// About once a second while presenting with a watched process: when
    /// the process `niructl present on --pid` watches has ended, turn
    /// presenting off (DND back, bar modules back). One small file read in
    /// the runtime directory. Not presenting, the file is read again only
    /// after X events (`niructl present` changes a root property), so an
    /// idle desktop does not wake for it.
    pub(crate) fn present_tick(&mut self) {
        let now = std::time::Instant::now();
        if now.duration_since(self.present_checked) < std::time::Duration::from_millis(900) {
            return;
        }
        self.present_checked = now;
        let display = std::env::var("DISPLAY").unwrap_or_default();
        let Some(state) = crate::present::read(&display) else {
            self.present_off_for = None;
            self.present_watching = false;
            return;
        };
        self.present_watching = state.pid.is_some();
        let Some(pid) = state.pid else { return };
        if !crate::present::watched_gone(&state, crate::present::process_start(pid)) {
            return;
        }
        // Started already for this process: give it time before trying again.
        if self
            .present_off_for
            .is_some_and(|(p, at)| p == pid && now.duration_since(at).as_secs() < 10)
        {
            return;
        }
        let started = self.spawn_helper(
            "present-off",
            &[
                "niructl".into(),
                "present".into(),
                "off".into(),
                "--if-pid".into(),
                pid.to_string(),
                "--quiet".into(),
            ],
        );
        if started {
            eprintln!("niruwm: presenting process {pid} ended; presenting off");
            self.present_off_for = Some((pid, now));
        }
    }

    /// Read the presenting state file on the next `present_tick` even if
    /// it was read less than a second ago (after X events).
    pub(crate) fn present_recheck(&mut self) {
        if let Some(earlier) = self
            .present_checked
            .checked_sub(std::time::Duration::from_secs(1))
        {
            self.present_checked = earlier;
        }
    }

    pub(crate) fn spawn_helper(&mut self, key: &str, program: &[String]) -> bool {
        self.helpers.spawn(key, program)
    }

    /// Once a tick: start `nirux whats-new` or `nirux resume-check` when due.
    /// Runs while the screen is locked too: the network should be back
    /// before the user unlocks, and nirunotify keeps notices off the lock.
    pub(crate) fn session_hooks_tick(&mut self) {
        let due = self
            .session_hooks
            .tick(std::time::Instant::now(), session_hooks::suspended_offset());
        if let Some(slept) = self.session_hooks.slept_for.take() {
            crate::events_log::record("slept", &slept.as_secs().to_string());
            // The screens woke with the machine: look at them as after a
            // DPMS wake.
            self.display_wake.resumed(std::time::Instant::now());
        }
        if due.is_empty() {
            return;
        }
        // No NIRUX here (a plain NIRUWM install): nothing to run, nothing to say.
        let Some(nirux) = session_hooks::find_nirux() else {
            return;
        };
        for hook in due {
            use session_hooks::Hook;
            use std::os::unix::process::CommandExt;
            if hook == Hook::ReloadIdleLook && !self.idle_reload_due() {
                continue;
            }
            // Tips and the reload are niructl's; the rest are nirux commands.
            let program = if matches!(hook, Hook::Tip | Hook::ReloadUnlock | Hook::ReloadIdleLook) {
                std::path::PathBuf::from("niructl")
            } else {
                nirux.clone()
            };
            match Command::new(&program)
                .args(hook.args())
                .stdin(std::process::Stdio::null())
                .process_group(0)
                .spawn()
            {
                Ok(child) => self.children.push(child),
                Err(e) => eprintln!(
                    "niruwm: cannot start {} {}: {e}",
                    program.display(),
                    hook.args()[0]
                ),
            }
        }
    }

    /// `auto_reload = "idle"`: whether a waiting reload may start now (the
    /// screen unlocked and no input for the configured minutes; niructl
    /// checks the rest). Schedules the next look while the setting is on.
    pub(crate) fn idle_reload_due(&mut self) -> bool {
        let (settings, _) = crate::auto_reload::load_settings();
        let on = settings.mode == crate::auto_reload::Mode::Idle;
        let now = std::time::Instant::now();
        self.session_hooks.watch_idle_reload(now, on);
        if !on || self.keys_released || !crate::auto_reload::pending() {
            return false;
        }
        use x11rb::protocol::screensaver::ConnectionExt as _;
        // The X server's idle time: programs that keep the screen awake
        // (a video, a call) reset it, which is right here too.
        let idle_ms = self
            .c
            .screensaver_query_info(self.root)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|r| u64::from(r.ms_since_user_input));
        let minute = if session_hooks::reload_idle_test() {
            1_000
        } else {
            60_000
        };
        idle_ms.is_some_and(|ms| ms >= u64::from(settings.idle_minutes) * minute)
    }

    /// The screen was unlocked: a waiting reload starts shortly, and the
    /// idle look follows the setting as it is now.
    pub(crate) fn reload_after_unlock(&mut self) {
        let now = std::time::Instant::now();
        let (settings, _) = crate::auto_reload::load_settings();
        self.session_hooks
            .watch_idle_reload(now, settings.mode == crate::auto_reload::Mode::Idle);
        if settings.mode != crate::auto_reload::Mode::Off && crate::auto_reload::pending() {
            self.session_hooks.reload_after_unlock(now);
        }
    }

    pub(crate) fn reap_children(&mut self) {
        self.children
            .retain_mut(|child| !matches!(child.try_wait(), Ok(Some(_))));
        self.helpers.reap();
    }
}

/// The monitor preferences embedded in the shared configuration.
fn monitor_config(cfg: &Config) -> MonitorConfig {
    MonitorConfig {
        workspaces: cfg.monitors.workspaces,
        named: cfg
            .monitors
            .profiles
            .iter()
            .map(|p| (p.name.clone(), p.workspaces.clone()))
            .collect(),
        primary: cfg
            .monitors
            .profiles
            .iter()
            .find(|p| p.primary)
            .map(|p| p.name.clone()),
        layouts: cfg
            .monitors
            .layouts
            .iter()
            .map(|l| layout_by_name(l))
            .collect(),
        screen_layouts: cfg
            .monitors
            .profiles
            .iter()
            .map(|p| {
                (
                    p.name.clone(),
                    p.layouts.iter().map(|l| layout_by_name(l)).collect(),
                )
            })
            .collect(),
        master_ratio: cfg.master_ratio,
        master_ratios: cfg.monitors.master_ratios.clone(),
        nmasters: cfg.monitors.nmasters.clone(),
        screen_master_ratios: cfg
            .monitors
            .profiles
            .iter()
            .map(|p| (p.name.clone(), p.master_ratios.clone()))
            .collect(),
        screen_nmasters: cfg
            .monitors
            .profiles
            .iter()
            .map(|p| (p.name.clone(), p.nmasters.clone()))
            .collect(),
    }
}

/// A validated layout name as a layout. The config check already rejected
/// anything unknown, so an unexpected name falls back to tiling.
fn layout_by_name(name: &str) -> Layout {
    crate::bindings::LayoutId::from_name(name)
        .map(crate::bindings::LayoutId::layout)
        .unwrap_or(Layout::Tile)
}

/// The workspace state every screen starts with.
///
/// The first screen is a sensible default only when no screen has an explicit
/// common list; the file keeps the common list exactly as configured, so this
/// must not invent one from whichever output happened to sort first.
fn common_workspace_states(monitors: &[Monitor]) -> Vec<crate::monitor::WorkspaceState> {
    monitors
        .first()
        .map(|m| m.states.clone())
        .unwrap_or_default()
}

/// Update only the persistent bar fields, keeping comments and layout intact.
fn rewrite_bar_settings(text: &str, bar: &crate::config::Bar) -> Option<String> {
    let mut doc: toml_edit::DocumentMut = text.parse().ok()?;
    let item = doc
        .entry("bar")
        .or_insert(toml_edit::Item::Table(toml_edit::Table::new()));
    let table = item.as_table_mut()?;
    table["enabled"] = toml_edit::value(bar.enabled);
    table["position"] = toml_edit::value(bar.position.as_str());
    Some(doc.to_string())
}

/// Replace per-workspace state in a configuration file with `toml_edit`,
/// keeping comments, ordering and unrelated tables, or `None` when it cannot
/// be done safely.
///
/// The common lists become `[monitors] layouts`, `master_ratios` and `nmasters`.
/// Every screen in `per_screen` gets its own three lists in its
/// `[[monitors.profiles]]` entry; a screen without an entry gets one appended.
/// Nothing is written for a monitor table the file does not have.
fn rewrite_workspace_states(
    text: &str,
    common: &[crate::monitor::WorkspaceState],
    per_screen: &[(String, Vec<crate::monitor::WorkspaceState>)],
) -> Option<String> {
    let mut doc: toml_edit::DocumentMut = text.parse().ok()?;
    let layout_array = |states: &[crate::monitor::WorkspaceState]| -> toml_edit::Array {
        let mut array = toml_edit::Array::new();
        for state in states {
            array.push(state.layout.name());
        }
        array
    };
    let ratio_array = |states: &[crate::monitor::WorkspaceState]| -> toml_edit::Array {
        let mut array = toml_edit::Array::new();
        for state in states {
            // Ratios move in 0.05 steps. Write them as ordinary decimals
            // instead of the f32 approximation (0.700000047...).
            array.push((f64::from(state.master_ratio) * 100.0).round() / 100.0);
        }
        array
    };
    let count_array = |states: &[crate::monitor::WorkspaceState]| -> toml_edit::Array {
        let mut array = toml_edit::Array::new();
        for state in states {
            array.push(i64::try_from(state.nmaster).unwrap_or(i64::MAX));
        }
        array
    };
    let write_state = |table: &mut toml_edit::Table, states: &[crate::monitor::WorkspaceState]| {
        table["layouts"] = toml_edit::value(layout_array(states));
        table["master_ratios"] = toml_edit::value(ratio_array(states));
        table["nmasters"] = toml_edit::value(count_array(states));
    };
    if let Some(monitors) = doc.get_mut("monitors").and_then(|v| v.as_table_mut()) {
        write_state(monitors, common);
        if let Some(profiles) = monitors
            .get_mut("profiles")
            .and_then(|v| v.as_array_of_tables_mut())
        {
            for entry in profiles.iter_mut() {
                let Some(name) = entry.get("name").and_then(|v| v.as_str()) else {
                    continue;
                };
                let Some((_, states)) = per_screen.iter().find(|(n, _)| n == name) else {
                    continue;
                };
                write_state(entry, states);
            }
            // A screen with no entry of its own keeps its state in a new entry.
            let present: Vec<String> = profiles
                .iter()
                .filter_map(|entry| {
                    entry
                        .get("name")
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                })
                .collect();
            for (name, states) in per_screen {
                if present.contains(name) {
                    continue;
                }
                let mut entry = toml_edit::Table::new();
                entry["name"] = toml_edit::value(name.as_str());
                entry["workspaces"] = toml_edit::value(per_screen_workspace_count(states));
                entry["primary"] = toml_edit::value(false);
                write_state(&mut entry, states);
                profiles.push(entry);
            }
        }
    }
    Some(doc.to_string())
}

/// A screen's workspace labels are its own decision, so a generated profile
/// names an empty list, which NIRUX reads as "the common count".
fn per_screen_workspace_count(states: &[crate::monitor::WorkspaceState]) -> toml_edit::Array {
    let _ = states;
    toml_edit::Array::new()
}

impl Drop for Wm {
    fn drop(&mut self) {
        self.stop_bars();
    }
}

#[cfg(test)]
mod layout_file_tests {
    use super::rewrite_workspace_states;
    use crate::monitor::WorkspaceState;

    #[test]
    fn bar_position_is_written_without_losing_comments() {
        let text = "[bar]\n# keep this\nenabled = true\nposition = \"top\"\n";
        let bar = crate::config::Bar {
            position: "bottom".into(),
            ..Default::default()
        };
        let updated = super::rewrite_bar_settings(text, &bar).expect("editable");
        assert!(updated.contains("# keep this"));
        let parsed: crate::config::Config = toml::from_str(&updated).unwrap();
        assert_eq!(parsed.bar.position, "bottom");
        assert!(parsed.bar.enabled);
    }

    fn list(items: &[&str]) -> Vec<WorkspaceState> {
        items
            .iter()
            .map(|name| WorkspaceState {
                layout: crate::bindings::LayoutId::from_name(name)
                    .map(crate::bindings::LayoutId::layout)
                    .unwrap(),
                master_ratio: 0.55,
                nmaster: 1,
                scroll_columns: crate::layout::ScrollColumns::Two,
                scroll_offset: 0,
                scroll_default: None,
            })
            .collect()
    }

    fn screen(name: &str, items: &[&str]) -> (String, Vec<WorkspaceState>) {
        (name.to_string(), list(items))
    }

    fn parses(text: &str) -> toml::Value {
        text.parse().expect("the written file must be valid TOML")
    }

    #[test]
    fn an_inline_comment_on_the_table_header_is_kept() {
        // The earlier line parser added a second [monitors] here, and the
        // result refused to load.
        let text = "[monitors] # the screens\nworkspaces = 2\n[wallpaper]\nenabled = false\n";
        let out = rewrite_workspace_states(text, &list(&["monocle"]), &[]).expect("editable");
        assert_eq!(
            parses(&out)["monitors"]["layouts"][0].as_str(),
            Some("monocle")
        );
        assert!(out.contains("# the screens"), "the comment was lost: {out}");
        assert_eq!(
            out.matches("[monitors]").count(),
            1,
            "duplicate table: {out}"
        );
    }

    #[test]
    fn a_multiline_layout_array_is_replaced_whole() {
        let text = "[monitors]\nworkspaces = 2\nlayouts = [\n  \"tile\",\n  \"tile\"\n]\n";
        let out =
            rewrite_workspace_states(text, &list(&["tile", "fibonacci"]), &[]).expect("editable");
        let value = parses(&out);
        let layouts = value["monitors"]["layouts"].as_array().expect("array");
        assert_eq!(layouts.len(), 2, "old entries survived: {out}");
        assert_eq!(layouts[1].as_str(), Some("fibonacci"));
    }

    #[test]
    fn each_screen_keeps_its_own_layout_through_a_restart() {
        let text = "[monitors]\nworkspaces = 3\n[[monitors.profiles]]\nname = \"DP-1\"\nworkspaces = [\"a\", \"b\"]\nprimary = true\n";
        let screens = vec![
            screen("DP-1", &["tile", "monocle", "tile"]),
            screen("DP-2", &["fibonacci", "tile", "tile"]),
        ];
        let out = rewrite_workspace_states(text, &list(&["tile", "tile", "tile"]), &screens)
            .expect("editable");
        let value = parses(&out);
        let profiles = value["monitors"]["profiles"].as_array().expect("profiles");
        assert_eq!(profiles.len(), 2, "the missing screen got no entry: {out}");
        let find = |name: &str| {
            profiles
                .iter()
                .find(|p| p["name"].as_str() == Some(name))
                .expect("each screen has an entry")
        };
        assert_eq!(find("DP-1")["layouts"][1].as_str(), Some("monocle"));
        assert_eq!(find("DP-2")["layouts"][0].as_str(), Some("fibonacci"));
        // Its own workspace labels and primary choice are untouched.
        assert_eq!(find("DP-1")["workspaces"].as_array().unwrap().len(), 2);
        assert_eq!(find("DP-1")["primary"].as_bool(), Some(true));
        // Written again from its own output, the file is unchanged.
        let again = rewrite_workspace_states(&out, &list(&["tile", "tile", "tile"]), &screens)
            .expect("still editable");
        assert_eq!(again, out, "a second save changed the file");
    }

    #[test]
    fn ratios_and_master_counts_are_persisted_per_workspace() {
        let text = "[monitors]\nworkspaces = 2\n";
        let mut states = list(&["tile", "tile"]);
        states[0].master_ratio = 0.7;
        states[1].master_ratio = 0.4;
        states[1].nmaster = 2;
        let out = rewrite_workspace_states(text, &states, &[]).expect("editable");
        let value = parses(&out);
        assert!((value["monitors"]["master_ratios"][0].as_float().unwrap() - 0.7).abs() < 1e-6);
        assert!((value["monitors"]["master_ratios"][1].as_float().unwrap() - 0.4).abs() < 1e-6);
        assert_eq!(value["monitors"]["nmasters"][0].as_integer(), Some(1));
        assert_eq!(value["monitors"]["nmasters"][1].as_integer(), Some(2));
    }

    #[test]
    fn a_file_without_monitor_settings_is_left_alone() {
        let text = "theme = \"niru-noir\"\n";
        let out = rewrite_workspace_states(text, &list(&["monocle"]), &[]).expect("editable");
        assert_eq!(out, text, "an unrelated file was rewritten: {out}");
    }

    #[test]
    fn an_invalid_file_is_refused_rather_than_repaired() {
        let text = "[monitors\nworkspaces = 2\n";
        assert!(rewrite_workspace_states(text, &list(&["tile"]), &[]).is_none());
    }
}

#[cfg(test)]
mod helper_pool_tests {
    use super::HelperPool;

    fn sleeper() -> Vec<String> {
        vec!["sh".into(), "-c".into(), "sleep 0.2".into()]
    }

    #[test]
    fn coalesces_the_same_key_and_bounds_running_children() {
        let mut pool = HelperPool::new(2);
        assert!(pool.spawn("brightness", &sleeper()));
        assert!(!pool.spawn("brightness", &sleeper()), "same key coalesced");
        assert!(pool.spawn("volume", &sleeper()));
        assert!(!pool.spawn("nightlight", &sleeper()), "limit is bounded");
        std::thread::sleep(std::time::Duration::from_millis(350));
        assert!(
            pool.spawn("nightlight", &sleeper()),
            "finished slots are reused"
        );
    }
}

/// Whether the installed NIRUBAR runs one process for every monitor
/// (`--all-monitors`, NIRUBAR 0.37.0 and later). An older one would read the
/// flag as a bar across the whole screen, so it keeps a process per monitor.
///
/// `nirubar --version` answers at once; a program that does not (a wrapper,
/// a test double) is stopped after half a second and counts as an older bar,
/// so the window manager never waits on it. The answer is kept while the
/// program file stays the same.
fn bar_supports_all_monitors() -> bool {
    use std::io::Read as _;
    use std::sync::Mutex;
    static KNOWN: Mutex<Option<(std::path::PathBuf, std::time::SystemTime, u64, bool)>> =
        Mutex::new(None);
    let program = std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .map(|dir| dir.join("nirubar"))
            .find(|candidate| candidate.is_file())
    });
    let Some(program) = program else {
        return false;
    };
    let stamp = std::fs::metadata(&program)
        .ok()
        .and_then(|meta| Some((meta.modified().ok()?, meta.len())));
    if let (Some((modified, size)), Ok(known)) = (stamp, KNOWN.lock()) {
        if let Some((path, when, len, answer)) = known.as_ref() {
            if *path == program && *when == modified && *len == size {
                return *answer;
            }
        }
    }
    let Ok(mut child) = Command::new(&program)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return false;
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
    let finished = loop {
        match child.try_wait() {
            Ok(Some(_)) => break true,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            _ => break false,
        }
    };
    let answer = if finished {
        let mut text = String::new();
        if let Some(mut out) = child.stdout.take() {
            let _ = out.read_to_string(&mut text);
        }
        bar_version_has_all_monitors(&text)
    } else {
        let _ = child.kill();
        let _ = child.wait();
        false
    };
    if let (Some((modified, size)), Ok(mut known)) = (stamp, KNOWN.lock()) {
        *known = Some((program, modified, size, answer));
    }
    answer
}

/// `NIRUBAR 0.37.0` or later.
fn bar_version_has_all_monitors(text: &str) -> bool {
    let Some(version) = text.split_whitespace().nth(1) else {
        return false;
    };
    let mut parts = version.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    let (major, minor) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    (major, minor) >= (0, 37)
}

#[cfg(test)]
mod bar_version_tests {
    #[test]
    fn all_monitors_needs_nirubar_0_37() {
        use super::bar_version_has_all_monitors as has;
        assert!(has("NIRUBAR 0.37.0\n"));
        assert!(has("NIRUBAR 1.0.0"));
        assert!(!has("NIRUBAR 0.36.0"));
        assert!(!has("NIRUBAR 0.9.9"));
        assert!(!has(""));
        assert!(!has("nirubar: unknown"));
    }
}

/// What bars and wallpapers depend on: each screen's name, geometry and
/// workspaces, in order.
fn screen_layout(
    monitors: &[crate::monitor::Monitor],
) -> Vec<(&str, crate::layout::Rect, &[String])> {
    monitors
        .iter()
        .map(|m| (m.name.as_str(), m.rect, m.workspaces.as_slice()))
        .collect()
}

#[cfg(test)]
mod screen_layout_tests {
    use super::screen_layout;
    use crate::layout::Rect;
    use crate::monitor::Monitor;

    fn screen(name: &str, x: i16, w: u16) -> Monitor {
        Monitor::new(
            name.into(),
            Rect {
                x,
                y: 0,
                w,
                h: 1080,
            },
            9,
            0.55,
        )
    }

    #[test]
    fn same_screens_compare_equal_whatever_they_show() {
        let a = vec![screen("eDP-1", 0, 1920), screen("HDMI-1", 1920, 2560)];
        let mut b = a.clone();
        // What a screen shows is not what its bar depends on.
        b[0].active = 3;
        assert_eq!(screen_layout(&a), screen_layout(&b));
    }

    #[test]
    fn a_new_geometry_order_or_workspace_set_is_a_change() {
        let a = vec![screen("eDP-1", 0, 1920), screen("HDMI-1", 1920, 2560)];
        let resized = vec![screen("eDP-1", 0, 1920), screen("HDMI-1", 1920, 1920)];
        let swapped = vec![screen("HDMI-1", 1920, 2560), screen("eDP-1", 0, 1920)];
        let unplugged = vec![screen("eDP-1", 0, 1920)];
        let mut renamed = a.clone();
        renamed[1].workspaces[0] = "web".into();
        for other in [&resized, &swapped, &unplugged, &renamed] {
            assert_ne!(screen_layout(&a), screen_layout(other));
        }
    }
}
