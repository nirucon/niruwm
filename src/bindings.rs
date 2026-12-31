//! Key binding table shared by NIRUWM and its configuration.
//!
//! Bindings are data, not code: the defaults mirror the NIRU desktop layout
//! so the same muscle memory works in both sessions, and a `[[keys]]` table in
//! `config.toml` can add or replace any of them without recompiling.

use serde::Deserialize;
use std::collections::HashMap;

/// What a binding does. Parsed once at load time; the WM matches on this.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Explicitly release a default shortcut rather than grabbing a no-op.
    Unbind,
    Terminal,
    TerminalAlt,
    Browser,
    Launcher,
    LauncherUnified,
    /// The focused NIRU system-action catalogue.
    LauncherActions,
    /// Type a phrase and open it in a web search engine.
    LauncherSearch,
    /// Open the local clipboard history.
    LauncherClipboard,
    /// The keybinding cheat sheet (`nirulauncher --keys`).
    LauncherKeys,
    /// The emoji and symbol picker (`nirulauncher --emoji`).
    LauncherEmoji,
    /// File search (`nirulauncher --files`).
    LauncherFiles,
    LauncherPanel,
    /// Jump to a visible window by its label (`nirulauncher --hints`).
    WindowHints,
    /// One line to the notes inbox, optionally shared (`nirulauncher --note`).
    QuickNote,
    /// The NIRUX manual (`nirulauncher --manual`, NIRU Launcher 0.10).
    LauncherManual,
    /// Lock the screen with the first available locker.
    Lock,
    /// Lock, wait for verified readiness, then suspend the machine.
    Suspend,
    WindowSwitcher,
    Start(String),
    /// Run a shell command (used by configured pipelines and user bindings).
    Shell(String),
    FocusNext,
    FocusPrev,
    FocusTag(u32),
    /// Cycle workspaces: 1 = next, -1 = previous.
    NextTag(i32),
    ToggleTag(u32),
    MoveToTag(u32),
    ToggleMoveToTag(u32),
    SetLayout(LayoutId),
    /// Set the focused Scroll workspace to one or two visible columns.
    SetScrollColumns(crate::layout::ScrollColumns),
    ToggleScrollColumns,
    LayoutNext,
    LayoutPrev,
    IncMaster,
    DecMaster,
    IncMasterRatio,
    DecMasterRatio,
    ToggleFloat,
    ToggleFullscreen,
    ToggleSticky,
    /// Picture-in-picture on or off for the focused window.
    PipToggle,
    /// Move the picture-in-picture window to the next corner.
    PipCorner,
    BarTop,
    BarBottom,
    BarHide,
    BarShow,
    BarToggle,
    BarCycle,
    Close,
    Quit,
    Reload,
    /// Write the open windows to the session file.
    SaveSession,
    /// Forget the saved session; the next login starts empty.
    ClearSession,
    Theme(String),
    ToggleGaps,
    /// Nudge or resize the focused floating window by (dx, dy).
    MoveFloat(i16, i16),
    ResizeFloat(i16, i16),
    /// Reserved for the multi-monitor milestone; accepted from config so a
    /// bindings file written today keeps working when it lands.
    FocusMonitor(i32),
    TagMonitor(i32),
    /// Swap the focused window with the previous/next window in the stack.
    SwapNext,
    /// Show or hide the default scratchpad (Super+Shift+S).
    Scratchpad,
    /// Show or hide numbered scratchpad 1-9 (Super+Alt+N).
    ScratchpadSlot(u8),
    /// Send the focused window to scratchpad N, or back when it is already
    /// there (Super+Alt+Shift+N).
    ScratchpadSend(u8),
    /// Turn the focused scratchpad back into a normal window.
    Unscratch,
    /// A hardware media key: volume, mute or playback.
    MediaKey(String),
    /// Change laptop backlight brightness by a percentage step.
    BrightnessStep(i16),
    /// Toggle the configured manual night light.
    NightlightToggle,
    /// Pause or resume notifications through the active provider.
    DndToggle,
    /// Keep the screen awake until toggled off.
    IdleToggle,
    SwapPrev,
    /// Rotate every tiled window on the workspace one place, as dwm's
    /// rotatestack: the focus stays on the same window (Super+Shift+J/K).
    RotateNext,
    RotatePrev,
    /// Go to the window that asked for attention most recently: its screen
    /// and workspace, or its scratchpad (Super+Shift+U).
    FocusUrgent,
    /// Start the most recently closed window again on its workspace
    /// (Super+Shift+T); each press goes one further back.
    ReopenClosed,
    /// Window swallowing on or off for this session.
    SwallowToggle,
    /// Studio (DAW) mode on or off for this session (`niructl studio`).
    StudioToggle,
    /// 0.59: the studio buffer between its record and play size
    /// (`niructl studio buffer toggle`).
    StudioBuffer,
    /// Every workspace with a thumbnail (`nirulauncher --overview`).
    Overview,
    /// Focus the nearest window in a direction; at the edge of the screen
    /// the nearest window on the neighbouring screen (`focus_dir left`).
    FocusDir(Dir),
    /// Swap the focused window with the nearest one in a direction; at the
    /// edge of the screen it moves to the neighbouring screen.
    SwapDir(Dir),
    /// Resize in a direction: a floating window by 20 pixels, a tiled one
    /// by the master ratio (`resize right` is wider).
    Resize(Dir),
    /// Go back to the workspace that had the focus before this one.
    TagBack,
    /// Marks: one letter or digit names one window. `None` reads the
    /// letter from the next key press.
    Mark(MarkOp, Option<char>),
    /// Enter a binding mode (`mode resize`); `mode default` leaves it.
    Mode(String),
    /// The focused window's size weight in the stack (dwm's cfacts).
    Cfact(CfactChange),
    /// The focused Scroll column's width: a preset, or the next/previous.
    ScrollWidth(ScrollWidthChange),
    /// Scroll: take the first window of the next column into this one.
    ScrollConsume,
    /// Scroll: the focused window leaves its column for a column of its own.
    ScrollExpel,
    /// Scroll: put the focused column in the middle of the screen.
    ScrollCenter,
    /// The focused workspace's master ratio: set, or change by a step.
    MasterRatio(Step),
    /// The focused workspace's master count: set, or change by a step.
    MasterCount(Step),
    /// Focus a window by id, wherever it is (its screen and workspace).
    FocusWindow(u32),
    /// Close a window by id.
    CloseWindow(u32),
    /// The desktop mode (`normal` ends the chosen one), with an optional
    /// time limit in minutes.
    DesktopMode(String, Option<u32>),
}

/// A change of a window's size weight.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CfactChange {
    By(f32),
    Set(f32),
    Reset,
}

/// A change of the Scroll column width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScrollWidthChange {
    Set(crate::layout::ScrollWidth),
    Next,
    Prev,
}

/// An absolute value or a relative step (`0.55`, `+0.05`, `-1`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Set(f32),
    By(f32),
}

impl Step {
    pub fn parse(text: &str) -> Option<Self> {
        let t = text.trim();
        let v: f32 = t.parse().ok().filter(|v: &f32| v.is_finite())?;
        Some(if t.starts_with('+') || t.starts_with('-') {
            Step::By(v)
        } else {
            Step::Set(v)
        })
    }

    pub fn apply(self, current: f32) -> f32 {
        match self {
            Step::Set(v) => v,
            Step::By(d) => current + d,
        }
    }
}

/// The built-in desktop modes, in menu order (custom ones come from
/// `[[modes.custom]]`).
#[allow(dead_code)]
pub const DESKTOP_MODES: &[&str] = crate::config::BUILTIN_MODES;

/// A direction for focus, swap and resize.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

impl Dir {
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "left" | "l" | "west" => Some(Dir::Left),
            "right" | "r" | "east" => Some(Dir::Right),
            "up" | "u" | "north" => Some(Dir::Up),
            "down" | "d" | "south" => Some(Dir::Down),
            _ => None,
        }
    }

    #[allow(dead_code)] // used by niructl, which shares this file
    pub fn name(self) -> &'static str {
        match self {
            Dir::Left => "left",
            Dir::Right => "right",
            Dir::Up => "up",
            Dir::Down => "down",
        }
    }
}

/// What a mark action does with its letter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkOp {
    /// Give the focused window the mark (it leaves any other window).
    Set,
    /// Go to the marked window: its screen and workspace, or its scratchpad.
    Goto,
    /// Swap the focused window with the marked one.
    Swap,
    /// Remove the mark; without a letter, the focused window's mark.
    Clear,
}

impl MarkOp {
    pub fn name(self) -> &'static str {
        match self {
            MarkOp::Set => "set",
            MarkOp::Goto => "goto",
            MarkOp::Swap => "swap",
            MarkOp::Clear => "clear",
        }
    }
}

/// A mark is one ASCII letter or digit; letters are not case sensitive.
pub fn mark_letter(text: &str) -> Option<char> {
    let mut chars = text.trim().chars();
    let c = chars.next()?;
    (chars.next().is_none() && c.is_ascii_alphanumeric()).then(|| c.to_ascii_lowercase())
}

/// A binding mode name: lower-case letters, digits, `-` and `_`.
pub fn valid_mode_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LayoutId {
    Tile,
    Left,
    Monocle,
    Centered,
    CenteredFloat,
    Floating,
    Fibonacci,
    Scroll,
    Bstack,
    #[serde(rename = "bstack-horizontal")]
    BstackHoriz,
    Deck,
    Grid,
    GaplessGrid,
}

impl LayoutId {
    const ALL: [LayoutId; 13] = [
        LayoutId::Tile,
        LayoutId::Monocle,
        LayoutId::Left,
        LayoutId::Centered,
        LayoutId::Fibonacci,
        LayoutId::Floating,
        LayoutId::CenteredFloat,
        LayoutId::Scroll,
        LayoutId::Bstack,
        LayoutId::BstackHoriz,
        LayoutId::Deck,
        LayoutId::Grid,
        LayoutId::GaplessGrid,
    ];

    /// The layout a name (or alias) refers to, if any.
    pub fn from_name(name: &str) -> Option<Self> {
        let layout = crate::layout::Layout::from_name(name)?;
        Self::ALL.iter().copied().find(|id| id.layout() == layout)
    }

    /// The value the control channel carries for this layout.
    #[allow(dead_code)] // used by niructl, which shares this file
    pub fn code(self) -> u32 {
        Self::ALL.iter().position(|id| *id == self).unwrap_or(0) as u32
    }

    /// The layout a control channel value names.
    pub fn from_code(code: u32) -> Option<Self> {
        Self::ALL.get(code as usize).copied()
    }

    /// The layout itself.
    pub fn layout(self) -> crate::layout::Layout {
        use crate::layout::Layout;
        match self {
            LayoutId::Tile => Layout::Tile,
            LayoutId::Left => Layout::Left,
            LayoutId::Monocle => Layout::Monocle,
            LayoutId::Centered => Layout::Centered,
            LayoutId::CenteredFloat => Layout::CenteredFloat,
            LayoutId::Floating => Layout::Floating,
            LayoutId::Fibonacci => Layout::Fibonacci,
            LayoutId::Scroll => Layout::Scroll,
            LayoutId::Bstack => Layout::Bstack,
            LayoutId::BstackHoriz => Layout::BstackHoriz,
            LayoutId::Deck => Layout::Deck,
            LayoutId::Grid => Layout::Grid,
            LayoutId::GaplessGrid => Layout::GaplessGrid,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Binding {
    /// Modifier mask, built from `mod` strings.
    pub mods: u32,

    /// The X keysym the binding names, so a request to run "the binding on
    /// Super+T" can find it without the keyboard mapping.
    pub sym: u32,

    /// The keycode this symbol currently maps to.
    pub code: u8,
    pub action: Action,
    /// The binding mode it belongs to; empty for the default mode.
    pub mode: String,
    /// A chord: the keys after the first one, as (modifiers, keysym,
    /// keycode). Empty for a single key.
    pub rest: Vec<(u32, u32, u8)>,
}

/// Raw form in the TOML file.
#[derive(Clone, Debug, Deserialize)]
pub struct RawBinding {
    pub keys: String,
    pub action: String,
    /// What the binding does, in words, for the cheat sheet. Optional; the
    /// built-in description of the action is used without it.
    #[serde(default)]
    pub description: Option<String>,
    /// The binding mode the key belongs to (`mode = "resize"`, NIRUWM
    /// 0.41). Absent: the normal keys.
    #[serde(default)]
    pub mode: Option<String>,
}

impl RawBinding {
    /// The mode name, empty for the default mode.
    pub fn mode_name(&self) -> &str {
        match self.mode.as_deref().map(str::trim) {
            None | Some("default") => "",
            Some(m) => m,
        }
    }
}

/// Parsed modifiers.
pub fn parse_mods(spec: &str) -> Result<u32, String> {
    let mut mask = 0u32;
    for part in spec.split('+') {
        let t = part.trim();
        if t.is_empty() {
            continue;
        }
        mask |= match t.to_ascii_lowercase().as_str() {
            "super" | "mod4" => 1 << 6,
            "shift" => 1,
            "ctrl" | "control" => 1 << 2,
            "alt" | "mod1" => 1 << 3,
            "mod3" => 1 << 5,
            other => return Err(format!("unknown modifier: {other}")),
        };
    }
    Ok(mask)
}

/// Split `super+shift+2` into `(mask, "2")`.
pub fn parse_keys(spec: &str) -> Result<(u32, String), String> {
    let spec = spec.trim();
    let (mods, key) = match spec.rfind('+') {
        Some(i) => (&spec[..i], &spec[i + 1..]),
        None => ("", spec),
    };
    let key = expand_key(key)?;
    Ok((parse_mods(mods)?, key))
}

/// A key or a chord: `super+x t` is Super+X followed by T. Spaces around a
/// `+` are allowed, as they were for single keys.
pub fn parse_sequence(spec: &str) -> Result<Vec<(u32, String)>, String> {
    let steps: Vec<(u32, String)> = sequence_tokens(spec)
        .iter()
        .map(|t| parse_keys(t))
        .collect::<Result<_, _>>()?;
    if steps.is_empty() {
        return Err("empty key".into());
    }
    if steps.len() > 4 {
        return Err(format!("{spec}: a chord has at most 4 keys"));
    }
    Ok(steps)
}

/// The keys of a sequence as written, one per step, without the spaces
/// around a `+`.
pub fn sequence_tokens(spec: &str) -> Vec<String> {
    let mut compact = String::with_capacity(spec.len());
    let mut pending_space = false;
    for ch in spec.trim().chars() {
        if ch.is_whitespace() {
            pending_space = true;
            continue;
        }
        if pending_space && ch != '+' && !compact.ends_with('+') && !compact.is_empty() {
            compact.push(' ');
        }
        pending_space = false;
        compact.push(ch);
    }
    compact
        .split(' ')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// Human-friendly key names to X keysym names.
fn expand_key(key: &str) -> Result<String, String> {
    let k = key.trim();
    if k.is_empty() {
        return Err("empty key".into());
    }
    let named = match k.to_ascii_lowercase().as_str() {
        "enter" | "return" => "Return",
        "space" => "space",
        "tab" => "Tab",
        "escape" | "esc" => "Escape",
        "backtick" | "grave" => "grave",
        "print" | "printscreen" => "Print",
        "left" => "Left",
        "right" => "Right",
        "up" => "Up",
        "down" => "Down",
        "comma" => "comma",
        "period" => "period",
        "slash" => "slash",
        "minus" => "minus",
        "equal" => "equal",
        "backspace" => "BackSpace",
        "delete" => "Delete",
        "apostrophe" => "apostrophe",
        "semicolon" => "semicolon",
        _ => {
            // Single character or an X keysym name such as F5 or XF86AudioMute.
            if k.chars().count() == 1 {
                return Ok(k.to_string());
            }
            if k.starts_with('F') && k[1..].chars().all(|c| c.is_ascii_digit()) {
                return Ok(k.to_string());
            }
            if k.starts_with("XF86") {
                return Ok(k.to_string());
            }
            return Err(format!("unknown key: {k}"));
        }
    };
    Ok(named.to_string())
}

impl Action {
    /// Default bindings, all backed by the suite itself.
    ///
    pub fn defaults() -> Vec<RawBinding> {
        let mut b: Vec<RawBinding> = Vec::new();
        let mut add = |keys: &str, action: &str| {
            b.push(RawBinding {
                keys: keys.into(),
                action: action.into(),
                description: None,
                mode: None,
            })
        };

        // ── Terminals, browser, launchers ───────────────────────────────────
        add("super+Return", "terminal");
        add("super+shift+Return", "terminal_alt");
        add("super+b", "browser");
        // Prefer the native launcher; the configured app launcher is fallback.
        add("super+p", "launcher");
        add("super+shift+p", "launcher_unified");
        // NIRUPANEL in the middle of the screen; again closes it.
        add("super+space", "launcher_panel");
        // Practical system actions: maintenance, diagnostics, contexts and
        // the optional OpenCode handoff. Super+A is free by default.
        add("super+a", "launcher_actions");
        // Type a phrase, Enter opens it in the instant-search engine.
        add("super+s", "launcher_search");
        add("super+v", "launcher_clipboard");
        // The keybinding cheat sheet (Super+K is focus_prev) and the emoji
        // and symbol picker.
        add("super+slash", "launcher_keys");
        // The same sheet on a key every layout has: on Swedish, German and
        // other layouts "/" is Shift+7, so Super+/ is the workspace 7 key and
        // that one wins (see resolve_codes).
        add("super+F1", "launcher_keys");
        // The NIRUX manual, next to the cheat sheet (Super+Shift+/ is
        // Super+Shift+7 on Swedish and other layouts).
        add("super+shift+F1", "launcher_manual");
        add("super+period", "launcher_emoji");
        // File search: Super+O as in "open"; free by default.
        add("super+o", "launcher_files");
        // Jump to any visible window by typing its label, on every screen.
        add("ctrl+alt+w", "window_hints");
        // Super+N is the night light, so the note takes Shift.
        add("super+shift+n", "quick_note");
        // Sound, microphones and cameras: NIRUIO in its own floating window.
        // A as in audio; Super+A is the actions view.
        add("super+shift+a", "shell niruio --window");
        add("super+shift+b", "launcher_unified");
        // The suite launcher is also available from the old menu key.
        add("super+shift+m", "launcher_unified");
        add("super+w", "window_switcher");
        // Every workspace of every screen as a thumbnail; E as in "everything".
        add("super+e", "overview");
        add("alt+Tab", "window_switcher");
        add("super+grave", "window_switcher");
        add("super+shift+f", "start nirufm");
        add("super+Escape", "lock");
        // Lock, wait for verified readiness, then suspend. The shared
        // niructl path owns the readiness check and the delay.
        add("super+shift+Escape", "suspend");
        // The way out of every desktop mode, strict focus above all (it
        // holds every notification and leaves only the clock on the bar).
        add("super+ctrl+Escape", "desktop_mode default");
        // The old reload key is a native reload.
        add("super+shift+r", "reload");
        add("super+n", "nightlight_toggle");
        add("super+shift+d", "dnd_toggle");
        add("super+shift+c", "idle_toggle");
        add("super+shift+w", "save_session");
        add("super+g", "toggle_gaps");
        add("super+Print", "shell nirushot --full");
        add("Print", "shell nirushot --region");
        add("super+shift+Print", "shell nirushot --window");
        // Colour picker: a frozen frame with a loupe; the colour is copied.
        add("super+ctrl+c", "shell nirushot pick");
        // Text from a screen region (OCR, NIRUSHOT 0.7); the text is copied.
        add("super+ctrl+o", "shell nirushot ocr");

        // ── Hardware media keys ──────────────────────────────────────────
        // Bound without a modifier, as they are on a laptop keyboard. They
        // only fire when the key exists, so a keyboard without them is
        // unaffected. These went missing in a merge and did nothing.
        add("XF86AudioRaiseVolume", "media_key XF86AudioRaiseVolume");
        add("XF86AudioLowerVolume", "media_key XF86AudioLowerVolume");
        add("XF86AudioMute", "media_key XF86AudioMute");
        add("XF86AudioPlay", "media_key XF86AudioPlay");
        add("XF86AudioPause", "media_key XF86AudioPause");
        add("XF86AudioNext", "media_key XF86AudioNext");
        add("XF86AudioPrev", "media_key XF86AudioPrev");
        add("XF86MonBrightnessUp", "brightness_step 5");
        add("XF86MonBrightnessDown", "brightness_step -5");

        // ── Layouts ─────────────────────────────────────────────────────────
        add("super+t", "layout tile");
        add("super+y", "layout left");
        add("super+m", "layout monocle");
        add("super+c", "layout centered");
        add("super+u", "layout centeredfloat");
        add("super+f", "layout floating");
        add("super+ctrl+e", "layout fibonacci");
        add("super+ctrl+s", "layout scroll");
        add("super+ctrl+shift+s", "scroll_columns toggle");
        // NIRUWM 0.43 layouts, on Super+Ctrl with a letter for each; Shift
        // gives the variant. All free before and the same on every layout
        // (no AltGr symbol keys).
        add("super+ctrl+b", "layout bstack");
        add("super+ctrl+shift+b", "layout bstack-horizontal");
        add("super+ctrl+d", "layout deck");
        add("super+ctrl+g", "layout grid");
        add("super+ctrl+shift+g", "layout gaplessgrid");
        // NIRULAYOUT: pick a layout from live diagrams (NIRUX 0.15).
        add("super+alt+l", "start nirulayout");
        // Size weights in the stack (dwm's cfacts): Shift with the master
        // ratio keys H and L, O resets.
        add("super+shift+l", "cfact +0.25");
        add("super+shift+h", "cfact -0.25");
        add("super+shift+o", "cfact reset");
        // Scroll (niri style): column width presets, columns of several
        // windows, the focused column in the middle.
        add("super+ctrl+w", "scroll_width next");
        add("super+ctrl+shift+w", "scroll_width prev");
        add("super+ctrl+i", "scroll_consume");
        add("super+ctrl+x", "scroll_expel");
        add("super+ctrl+shift+c", "scroll_center");
        add("super+ctrl+comma", "layout_prev");
        add("super+ctrl+period", "layout_next");
        add("super+shift+space", "toggle_float");
        add("super+shift+e", "toggle_fullscreen");
        add("super+alt+s", "toggle_sticky");
        // Picture-in-picture: Super+P is the launcher, so Alt as for sticky.
        add("super+alt+p", "pip_toggle");
        add("super+ctrl+p", "pip_corner");
        add("super+alt+b", "bar_cycle");
        // The bar's workspaces: which ones it shows (all, with windows,
        // the active one, none) and their style (NIRUBAR 0.45). W as in
        // workspaces; both free in NIRUWM, NIRUX and the REAPER keys.
        add("super+alt+w", "shell niructl bar workspaces show next");
        add(
            "super+alt+shift+w",
            "shell niructl bar workspaces style next",
        );
        // The NIRUX demo (NIRUDEMO) and the screensaver right now.
        add("super+alt+d", "shell nirudemo");
        add("super+alt+z", "shell niructl screensaver");
        // RETROMODE (NIRUTERM 0.6): the full-screen retro terminal, open or
        // closed again with the same key. R as in retro; Super+Alt+R is the
        // resize mode and Super+Ctrl+Shift+R the reload, Super+Ctrl+R was
        // free in NIRUWM, NIRUX and the REAPER keys.
        add("super+ctrl+r", "shell niruterm retromode --toggle");
        add("super+shift+s", "scratchpad");
        // Numbered scratchpads: Super+Alt+N shows or hides slot N,
        // Super+Alt+Shift+N sends the focused window there (or back).
        for n in 1..=9 {
            add(&format!("super+alt+{n}"), &format!("scratchpad {n}"));
            add(
                &format!("super+alt+shift+{n}"),
                &format!("scratchpad_send {n}"),
            );
        }
        add("super+h", "dec_master_ratio");
        add("super+l", "inc_master_ratio");
        add("super+i", "inc_master");
        add("super+d", "dec_master");
        // dwm's rotatestack: the whole stack turns one place, so repeated
        // presses bring each window into the master (or middle) in turn.
        add("super+shift+j", "rotate_next");
        add("super+shift+k", "rotate_prev");
        // Super+U is the centred floating layout; Shift goes to the window
        // that asked for attention (dwm marks it urgent).
        add("super+shift+u", "focus_urgent");
        // The last closed window again, on its workspace (NIRUWM 0.49); T
        // as in a browser's reopen-closed-tab. Free before, in NIRUX too.
        add("super+shift+t", "reopen_closed");

        // ── Focus ───────────────────────────────────────────────────────────
        // Multi-monitor bindings are inert until
        // the second-screen milestone but stay bound so muscle memory holds.
        // Super+. is the emoji picker since 0.18.0. With two screens
        // Super+, reaches the other one either way (it wraps around);
        // Super+Alt+, and Super+Alt+. keep both directions.
        add("super+comma", "focusmon -1");
        add("super+alt+comma", "focusmon -1");
        add("super+alt+period", "focusmon 1");
        add("super+shift+comma", "tagmon -1");
        add("super+shift+period", "tagmon 1");
        add("super+j", "focus_next");
        add("super+k", "focus_prev");
        add("super+Right", "focus_next");
        add("super+Down", "focus_next");
        add("super+Left", "focus_prev");
        add("super+Up", "focus_prev");
        add("super+shift+Right", "rotate_next"); // dwm rotatestack
        add("super+shift+Down", "rotate_next");
        add("super+shift+Left", "rotate_prev");
        add("super+shift+Up", "rotate_prev");

        // ── Floating movement ───────────────────────────────────────────────
        add("super+ctrl+Left", "move_float left");
        add("super+ctrl+Right", "move_float right");
        add("super+ctrl+Up", "move_float up");
        add("super+ctrl+Down", "move_float down");
        add("super+ctrl+shift+Left", "resize_float -20 0");
        add("super+ctrl+shift+Right", "resize_float 20 0");
        add("super+ctrl+shift+Up", "resize_float 0 -20");
        add("super+ctrl+shift+Down", "resize_float 0 20");

        // ── Tags ────────────────────────────────────────────────────────────
        add("super+Tab", "tag_next");
        add("super+shift+Tab", "tag_prev");
        for n in 1..=9 {
            add(&format!("super+{n}"), &format!("tag {n}"));
            add(&format!("super+shift+{n}"), &format!("movetotag {n}"));
            add(&format!("super+ctrl+{n}"), &format!("toggletag {n}"));
            add(
                &format!("super+ctrl+shift+{n}"),
                &format!("togglemovetotag {n}"),
            );
        }
        add("super+0", "tag 10");
        add("super+shift+0", "movetotag 10");
        add("super+ctrl+0", "toggletag 10");
        add("super+ctrl+shift+0", "togglemovetotag 10");

        // ── Windows and session ─────────────────────────────────────────────
        add("super+q", "close");
        add("super+ctrl+shift+q", "quit");
        add("super+r", "reload");
        add("super+ctrl+shift+r", "reload");

        // ── Added in NIRUWM 0.41, on keys that were free ─────────────────
        // Super+arrows and Super+Shift+arrows keep their stack order
        // meaning; Alt makes them spatial: the window on that side, and at
        // the edge of the screen the next screen.
        for dir in ["Left", "Right", "Up", "Down"] {
            let word = dir.to_ascii_lowercase();
            add(&format!("super+alt+{dir}"), &format!("focus_dir {word}"));
            add(
                &format!("super+alt+shift+{dir}"),
                &format!("swap_dir {word}"),
            );
        }
        // Back to the workspace used before this one.
        add("super+BackSpace", "tag_back");
        // Marks: the next key press is the letter.
        add("super+alt+k", "mark_set");
        add("super+alt+g", "mark_goto");
        add("super+alt+shift+k", "mark_clear");
        // The resize mode: arrows or H/J/K/L, Escape or Enter to leave.
        add("super+alt+r", "mode resize");
        let mut mode = |keys: &str, action: &str| {
            b.push(RawBinding {
                keys: keys.into(),
                action: action.into(),
                description: None,
                mode: Some("resize".into()),
            })
        };
        for (arrow, letter, dir) in [
            ("Left", "h", "left"),
            ("Down", "j", "down"),
            ("Up", "k", "up"),
            ("Right", "l", "right"),
        ] {
            mode(arrow, &format!("resize {dir}"));
            mode(letter, &format!("resize {dir}"));
        }
        mode("Escape", "mode default");
        mode("Return", "mode default");
        b
    }
}

/// Accept `left|right|up|down` or an explicit `dx dy` pair.
fn direction(spec: &str, name: &str) -> Result<(i16, i16), String> {
    const STEP: i16 = 20;
    match spec.trim() {
        "left" => return Ok((-STEP, 0)),
        "right" => return Ok((STEP, 0)),
        "up" => return Ok((0, -STEP)),
        "down" => return Ok((0, STEP)),
        _ => {}
    }
    let mut it = spec.split_whitespace().map(|n| n.parse::<i16>());
    let dx = it
        .next()
        .and_then(|r| r.ok())
        .ok_or(format!("{name}: left|right|up|down or dx dy"))?;
    let dy = it
        .next()
        .and_then(|r| r.ok())
        .ok_or(format!("{name}: left|right|up|down or dx dy"))?;
    Ok((dx, dy))
}

/// `left|right|up|down` for the directional actions.
fn dir_arg(verb: &str, text: &str) -> Result<Dir, String> {
    Dir::parse(text).ok_or_else(|| format!("{verb}: left, right, up or down, not {text:?}"))
}

/// A scratchpad slot: 1-9, the digit in Super+Alt+N.
fn slot_number(verb: &str, text: &str) -> Result<u8, String> {
    match text.trim().parse::<u8>() {
        Ok(n) if (1..=9).contains(&n) => Ok(n),
        _ => Err(format!("{verb}: slot must be 1 to 9, got {text:?}")),
    }
}

/// A few actions are aliases that keep the table readable.
pub fn parse_action(spec: &str) -> Result<Action, String> {
    let spec = spec.trim();
    let (verb, rest) = match spec.split_once(char::is_whitespace) {
        Some((v, r)) => (v, r.trim()),
        None => (spec, ""),
    };
    let arg = || -> Result<&str, String> {
        if rest.is_empty() {
            Err(format!("{verb} needs an argument"))
        } else {
            Ok(rest)
        }
    };
    let num = || -> Result<u32, String> {
        arg()?
            .parse::<u32>()
            .map_err(|_| format!("{verb}: not a number"))
    };
    Ok(match verb {
        "unbind" => Action::Unbind,
        "terminal" => Action::Terminal,
        "terminal_alt" => Action::TerminalAlt,
        "browser" => Action::Browser,
        "launcher" => Action::Launcher,
        "launcher_unified" => Action::LauncherUnified,
        "launcher_actions" => Action::LauncherActions,
        "launcher_search" => Action::LauncherSearch,
        "launcher_clipboard" => Action::LauncherClipboard,
        "launcher_keys" => Action::LauncherKeys,
        "launcher_emoji" => Action::LauncherEmoji,
        "launcher_files" => Action::LauncherFiles,
        "launcher_panel" => Action::LauncherPanel,
        "window_hints" => Action::WindowHints,
        "quick_note" => Action::QuickNote,
        "launcher_manual" => Action::LauncherManual,
        "save_session" => Action::SaveSession,
        "clear_session" => Action::ClearSession,
        "window_switcher" => Action::WindowSwitcher,
        // Lock with the best available locker: NIRUWM's own nirulock when
        // installed, then slock.
        "lock" => Action::Lock,
        // Lock, verify, wait three seconds, verify again, then suspend.
        "suspend" => Action::Suspend,
        "start" => Action::Start(arg()?.to_string()),
        "shell" => Action::Shell(arg()?.to_string()),
        "focus_next" => Action::FocusNext,
        "focus_prev" => Action::FocusPrev,
        "tag" => Action::FocusTag(num()?),
        "toggletag" => Action::ToggleTag(num()?),
        "movetotag" => Action::MoveToTag(num()?),
        "togglemovetotag" => Action::ToggleMoveToTag(num()?),
        "tag_next" => Action::NextTag(1),
        "tag_prev" => Action::NextTag(-1),
        "layout" => Action::SetLayout(
            LayoutId::from_name(arg()?).ok_or_else(|| format!("unknown layout: {rest}"))?,
        ),
        "cfact" => Action::Cfact(match arg()? {
            "reset" | "default" => CfactChange::Reset,
            text => match Step::parse(text) {
                Some(Step::By(d)) => CfactChange::By(d),
                Some(Step::Set(v)) if v > 0.0 => CfactChange::Set(v),
                _ => return Err(format!("cfact: +N, -N, N or reset, not {text:?}")),
            },
        }),
        "scroll_width" => Action::ScrollWidth(match arg()? {
            "next" | "cycle" => ScrollWidthChange::Next,
            "prev" | "previous" => ScrollWidthChange::Prev,
            text => ScrollWidthChange::Set(crate::layout::ScrollWidth::parse(text).ok_or_else(
                || format!("scroll_width: 1/3, 1/2, 2/3, full, next or prev, not {text:?}"),
            )?),
        }),
        "scroll_consume" => Action::ScrollConsume,
        "scroll_expel" => Action::ScrollExpel,
        "scroll_center" | "scroll_centre" => Action::ScrollCenter,
        "master_ratio" => Action::MasterRatio(
            Step::parse(arg()?)
                .ok_or_else(|| format!("master_ratio: 0.55, +0.05 or -0.05, not {rest:?}"))?,
        ),
        "nmaster" | "master_count" => Action::MasterCount(
            Step::parse(arg()?)
                .filter(|s| match s {
                    Step::Set(v) | Step::By(v) => v.fract() == 0.0,
                })
                .ok_or_else(|| format!("nmaster: N, +1 or -1, not {rest:?}"))?,
        ),
        "focus_window" | "close_window" => {
            let id = window_id(arg()?)
                .ok_or_else(|| format!("{verb}: {rest} is not a window id (decimal or 0x hex)"))?;
            if verb == "focus_window" {
                Action::FocusWindow(id)
            } else {
                Action::CloseWindow(id)
            }
        }
        "desktop_mode" => {
            let mut words = arg()?.split_whitespace();
            let name = words.next().unwrap_or("");
            // Custom modes are checked by the window manager, which has
            // the catalogue.
            if !DESKTOP_MODES.contains(&name)
                && !crate::config::DEFAULT_ALIASES.contains(&name)
                && !crate::config::valid_mode_name(name)
            {
                return Err(format!(
                    "desktop_mode: one of {} or a custom mode, not {name:?}",
                    DESKTOP_MODES.join(", ")
                ));
            }
            let minutes = match words.next() {
                None => None,
                Some(m) => Some(
                    m.parse::<u32>()
                        .ok()
                        .filter(|m| (1..=1440).contains(m))
                        .ok_or_else(|| format!("desktop_mode: minutes 1 to 1440, not {m:?}"))?,
                ),
            };
            Action::DesktopMode(name.to_string(), minutes)
        }
        "scroll_columns" => match arg()? {
            "1" => Action::SetScrollColumns(crate::layout::ScrollColumns::One),
            "2" => Action::SetScrollColumns(crate::layout::ScrollColumns::Two),
            "toggle" => Action::ToggleScrollColumns,
            other => {
                return Err(format!(
                    "scroll_columns must be 1, 2 or toggle, got {other}"
                ))
            }
        },
        "layout_next" => Action::LayoutNext,
        "layout_prev" => Action::LayoutPrev,
        "inc_master" => Action::IncMaster,
        "dec_master" => Action::DecMaster,
        "inc_master_ratio" => Action::IncMasterRatio,
        "dec_master_ratio" => Action::DecMasterRatio,
        "toggle_float" => Action::ToggleFloat,
        "toggle_fullscreen" => Action::ToggleFullscreen,
        "toggle_sticky" => Action::ToggleSticky,
        "pip_toggle" => Action::PipToggle,
        "pip_corner" => Action::PipCorner,
        "bar_top" => Action::BarTop,
        "bar_bottom" => Action::BarBottom,
        "bar_hide" => Action::BarHide,
        "bar_show" => Action::BarShow,
        "bar_toggle" => Action::BarToggle,
        "bar_cycle" => Action::BarCycle,
        "close" => Action::Close,
        "quit" => Action::Quit,
        "reload" => Action::Reload,
        "theme" => Action::Theme(arg()?.to_string()),
        "toggle_gaps" => Action::ToggleGaps,
        "focusmon" => Action::FocusMonitor(arg()?.parse().unwrap_or(1)),
        "tagmon" => Action::TagMonitor(arg()?.parse().unwrap_or(1)),
        "scratchpad" if rest.is_empty() => Action::Scratchpad,
        "scratchpad" => Action::ScratchpadSlot(slot_number(verb, rest)?),
        "scratchpad_send" => Action::ScratchpadSend(slot_number(verb, arg()?)?),
        "unscratch" => Action::Unscratch,
        // Hardware keys. The X names are what `keysym_named` resolves.
        "media_key" => Action::MediaKey(arg()?.to_string()),
        "brightness_step" => Action::BrightnessStep(
            arg()?
                .parse::<i16>()
                .map_err(|_| "brightness_step: not a number".to_string())?,
        ),
        "nightlight_toggle" => Action::NightlightToggle,
        "dnd_toggle" => Action::DndToggle,
        "idle_toggle" => Action::IdleToggle,
        "focus_urgent" => Action::FocusUrgent,
        "reopen_closed" | "reopen" => Action::ReopenClosed,
        "swallow_toggle" => Action::SwallowToggle,
        "studio_toggle" => Action::StudioToggle,
        "studio_buffer" => Action::StudioBuffer,
        "overview" => Action::Overview,
        "swap_next" | "move_next" => Action::SwapNext,
        "swap_prev" | "move_prev" => Action::SwapPrev,
        "rotate_next" | "rotatestack_next" => Action::RotateNext,
        "rotate_prev" | "rotatestack_prev" => Action::RotatePrev,
        "focus_dir" | "focus" => Action::FocusDir(dir_arg(verb, arg()?)?),
        "swap_dir" | "swap" => Action::SwapDir(dir_arg(verb, arg()?)?),
        "resize" => Action::Resize(dir_arg(verb, arg()?)?),
        "tag_back" | "workspace_back_and_forth" | "back_and_forth" => Action::TagBack,
        "mark_set" | "mark_goto" | "mark_jump" | "mark_swap" | "mark_clear" => {
            let op = match verb {
                "mark_set" => MarkOp::Set,
                "mark_goto" | "mark_jump" => MarkOp::Goto,
                "mark_swap" => MarkOp::Swap,
                _ => MarkOp::Clear,
            };
            let letter = if rest.is_empty() {
                None
            } else {
                Some(mark_letter(rest).ok_or_else(|| {
                    format!("{verb}: a mark is one letter or digit, got {rest:?}")
                })?)
            };
            Action::Mark(op, letter)
        }
        "mode" => {
            let name = arg()?.trim();
            if name != "default" && !valid_mode_name(name) {
                return Err(format!(
                    "mode: {name:?} is not a mode name (lower-case letters, digits, - and _)"
                ));
            }
            Action::Mode(name.to_string())
        }
        "move_float" => {
            let (dx, dy) = direction(arg()?, "move_float")?;
            Action::MoveFloat(dx, dy)
        }
        "resize_float" => {
            let (dx, dy) = direction(arg()?, "resize_float")?;
            Action::ResizeFloat(dx, dy)
        }
        other => return Err(format!("unknown action: {other}")),
    })
}

/// One request on the `niructl do` channel (`_NIRUWM_COMMAND` 23).
#[derive(Clone, Debug, PartialEq)]
pub enum DoRequest {
    /// A named action, exactly as a `[[keys]]` binding would run it.
    Run(Action),
    /// Focus screen `monitor` (zero-based, as in the overview state), show
    /// workspace `tag` (one-based) there and focus `window` when given.
    Goto {
        monitor: usize,
        tag: u32,
        window: Option<u32>,
    },
}

/// Why a `niructl do` request is not run.
#[derive(Clone, Debug, PartialEq)]
pub enum DoError {
    /// A real action that this channel never runs (exit status 2).
    Refused(String),
    /// Not an action, or a bad argument (exit status 1).
    Invalid(String),
}

impl std::fmt::Display for DoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DoError::Refused(m) | DoError::Invalid(m) => f.write_str(m),
        }
    }
}

/// The actions `niructl do` accepts: name, argument (empty for none) and a
/// one-line description. Everything a key can do, except running a program
/// given as text (`shell`, `start`) and ending the session (`quit`).
#[allow(dead_code)] // used by niructl, which shares this file
pub const DO_ACTIONS: &[(&str, &str, &str)] = &[
    ("terminal", "", "Open a terminal"),
    ("terminal_alt", "", "Open the alternative terminal"),
    ("browser", "", "Open the configured web browser"),
    ("launcher", "", "Application launcher"),
    ("launcher_unified", "", "Unified launcher"),
    ("launcher_actions", "", "NIRU Actions"),
    ("launcher_search", "", "Web search"),
    ("launcher_clipboard", "", "Clipboard history"),
    ("launcher_keys", "", "Keybinding cheat sheet"),
    ("launcher_emoji", "", "Emoji and symbol picker"),
    ("launcher_files", "", "File search"),
    ("launcher_panel", "", "NIRUPANEL"),
    ("launcher_manual", "", "The NIRUX manual"),
    ("window_hints", "", "Jump to a visible window by its label"),
    ("window_switcher", "", "Window switcher"),
    ("quick_note", "", "Quick note to the inbox"),
    (
        "overview",
        "",
        "Overview of every workspace, with thumbnails",
    ),
    ("lock", "", "Lock the screen"),
    ("suspend", "", "Lock, then suspend the computer"),
    ("reload", "", "Reload the configuration"),
    ("save_session", "", "Save the open windows as the session"),
    ("clear_session", "", "Forget the saved session"),
    ("theme", "NAME", "Switch to a theme"),
    ("tag", "N", "Go to workspace N on the focused screen"),
    ("toggletag", "N", "Go to workspace N"),
    ("movetotag", "N", "Move the focused window to workspace N"),
    (
        "togglemovetotag",
        "N",
        "Move the focused window to workspace N and follow it",
    ),
    ("tag_next", "", "Next workspace"),
    ("tag_prev", "", "Previous workspace"),
    (
        "goto",
        "MONITOR TAG [WINDOW]",
        "Show workspace TAG on screen MONITOR (from 0) and focus WINDOW",
    ),
    ("focusmon", "1|-1", "Focus the next or previous screen"),
    (
        "tagmon",
        "1|-1",
        "Move the focused window to the next or previous screen",
    ),
    ("focus_next", "", "Focus the next window"),
    ("focus_prev", "", "Focus the previous window"),
    (
        "focus_urgent",
        "",
        "Go to the window that asked for attention",
    ),
    (
        "reopen_closed",
        "",
        "Reopen the last closed window on its workspace",
    ),
    (
        "focus_dir",
        "left|right|up|down",
        "Focus the window in a direction, across screens",
    ),
    (
        "swap_dir",
        "left|right|up|down",
        "Swap the window with the one in a direction, or move it to the next screen",
    ),
    (
        "resize",
        "left|right|up|down",
        "Narrower, wider, shorter or taller (a floating window, or the master area)",
    ),
    ("tag_back", "", "Back to the workspace used before this one"),
    (
        "mark_set",
        "[X]",
        "Mark the focused window with a letter or digit (none: the next key)",
    ),
    ("mark_goto", "[X]", "Go to the window with mark X"),
    ("mark_jump", "[X]", "Go to the window with mark X (as mark_goto)"),
    (
        "mark_swap",
        "[X]",
        "Swap the focused window with the one marked X",
    ),
    (
        "mark_clear",
        "[X]",
        "Remove mark X, or the focused window's mark",
    ),
    (
        "mode",
        "default|NAME",
        "Leave the binding mode, or enter mode NAME",
    ),
    ("swap_next", "", "Move the window down the stack"),
    ("swap_prev", "", "Move the window up the stack"),
    ("rotate_next", "", "Rotate the stack down, the focus stays"),
    ("rotate_prev", "", "Rotate the stack up, the focus stays"),
    ("close", "", "Close the focused window"),
    ("toggle_fullscreen", "", "Fullscreen on or off"),
    ("toggle_float", "", "Floating on or off"),
    ("toggle_sticky", "", "Sticky (on every workspace) on or off"),
    (
        "pip_toggle",
        "",
        "Picture-in-picture: small in a corner on every workspace, or back",
    ),
    (
        "pip_corner",
        "",
        "Move the picture-in-picture window to the next corner",
    ),
    (
        "layout",
        "tile|left|bstack|bstack-horizontal|monocle|deck|centered|centeredfloat|grid|gaplessgrid|fibonacci|floating|scroll",
        "Set the layout",
    ),
    (
        "master_ratio",
        "R|+D|-D",
        "Set or change the master ratio (0.1 to 0.9)",
    ),
    ("nmaster", "N|+1|-1", "Set or change the number of masters"),
    (
        "cfact",
        "+D|-D|F|reset",
        "The window's size weight in the stack (0.25 to 4)",
    ),
    (
        "scroll_width",
        "1/3|1/2|2/3|full|next|prev",
        "Scroll: width of the focused column",
    ),
    (
        "scroll_consume",
        "",
        "Scroll: take the next column's first window into this column",
    ),
    (
        "scroll_expel",
        "",
        "Scroll: the window leaves its column for one of its own",
    ),
    ("scroll_center", "", "Scroll: the focused column to the middle"),
    ("focus_window", "ID", "Focus a window by id, on any screen"),
    ("close_window", "ID", "Close a window by id"),
    (
        "desktop_mode",
        "default|meeting|focus|strict|studio|evening|present|game|CUSTOM [MINUTES]",
        "Choose the desktop mode, optionally for a time",
    ),
    ("layout_next", "", "Next layout"),
    ("layout_prev", "", "Previous layout"),
    ("scroll_columns", "1|2|toggle", "Scroll layout columns"),
    ("inc_master", "", "One more window in the master area"),
    ("dec_master", "", "One window fewer in the master area"),
    ("inc_master_ratio", "", "Wider master area"),
    ("dec_master_ratio", "", "Narrower master area"),
    ("toggle_gaps", "", "Gaps on or off"),
    ("bar_top", "", "Bar at the top"),
    ("bar_bottom", "", "Bar at the bottom"),
    ("bar_hide", "", "Hide the bar"),
    ("bar_show", "", "Show the bar"),
    ("bar_toggle", "", "Show or hide the bar"),
    ("bar_cycle", "", "Bar: top, bottom, hidden"),
    (
        "scratchpad",
        "[N]",
        "Show or hide the default scratchpad, or slot N",
    ),
    (
        "scratchpad_send",
        "N",
        "Send the window to scratchpad N, or take it back",
    ),
    ("unscratch", "", "Make the scratchpad a normal window"),
    (
        "move_float",
        "left|right|up|down|DX DY",
        "Move a floating window",
    ),
    ("resize_float", "DX DY", "Resize a floating window"),
    ("media_key", "KEYSYM", "A media key, e.g. XF86AudioMute"),
    (
        "brightness_step",
        "N",
        "Screen brightness up or down by N %",
    ),
    ("nightlight_toggle", "", "Night light on or off"),
    ("dnd_toggle", "", "Do Not Disturb on or off"),
    ("idle_toggle", "", "Keep the screen awake on or off"),
    ("swallow_toggle", "", "Window swallowing on or off"),
    ("studio_toggle", "", "Studio mode on or off"),
    ("studio_buffer", "", "Studio buffer: record or play size"),
];

/// A window id as `niructl do goto` takes it: decimal or 0x hex.
pub fn window_id(text: &str) -> Option<u32> {
    let t = text.trim();
    match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16).ok(),
        None => t.parse().ok(),
    }
}

/// Parse a `niructl do` request: the action names and argument syntax of
/// `[[keys]]`, plus `goto`. Nothing that runs a program given as text or ends
/// the session is accepted, whatever the caller (a voice command, a script).
pub fn parse_do(text: &str) -> Result<DoRequest, DoError> {
    let text = text.trim();
    let verb = text.split_whitespace().next().unwrap_or("");
    if verb.is_empty() {
        return Err(DoError::Invalid("no action given".into()));
    }
    if verb == "goto" {
        let args: Vec<&str> = text.split_whitespace().skip(1).collect();
        let usage = || DoError::Invalid("goto needs MONITOR TAG [WINDOW]".into());
        if !(2..=3).contains(&args.len()) {
            return Err(usage());
        }
        let monitor = args[0].parse::<usize>().map_err(|_| usage())?;
        let tag = args[1].parse::<u32>().map_err(|_| usage())?;
        if !(1..=99).contains(&tag) {
            return Err(DoError::Invalid("goto: TAG starts at 1".into()));
        }
        let window = match args.get(2) {
            Some(w) => Some(window_id(w).ok_or_else(|| {
                DoError::Invalid(format!("goto: {w} is not a window id (decimal or 0x hex)"))
            })?),
            None => None,
        };
        return Ok(DoRequest::Goto {
            monitor,
            tag,
            window,
        });
    }
    match verb {
        "shell" | "start" => {
            return Err(DoError::Refused(format!(
                "{verb} runs a program given as text; niructl do never does that"
            )))
        }
        "quit" => {
            return Err(DoError::Refused(
                "quit ends the session; niructl do never does that (use niructl logout)".into(),
            ))
        }
        "unbind" => return Err(DoError::Invalid("unbind is not an action to run".into())),
        _ => {}
    }
    let action = parse_action(text).map_err(DoError::Invalid)?;
    // Defence in depth: whatever the spelling, these never pass.
    if matches!(
        action,
        Action::Shell(_) | Action::Start(_) | Action::Quit | Action::Unbind
    ) {
        return Err(DoError::Refused(format!("{verb} is not allowed here")));
    }
    Ok(DoRequest::Run(action))
}

/// The X keysym for a key name from [`parse_keys`].
#[allow(dead_code)] // used by niructl, which shares this file
pub fn keysym_named(name: &str) -> Option<u32> {
    let v = match name {
        "Return" => 0xff0d,
        "Tab" => 0xff09,
        "Escape" => 0xff1b,
        "space" => 0x0020,
        "grave" => 0x0060,
        "minus" => 0x002d,
        "equal" => 0x003d,
        "comma" => 0x002c,
        "period" => 0x002e,
        "slash" => 0x002f,
        "semicolon" => 0x003b,
        "apostrophe" => 0x0027,
        "bracketleft" => 0x005b,
        "bracketright" => 0x005d,
        "backslash" => 0x005c,
        "Left" => 0xff51,
        "Up" => 0xff52,
        "Right" => 0xff53,
        "Down" => 0xff54,
        "Print" => 0xff61,
        "BackSpace" => 0xff08,
        "Delete" => 0xffff,
        // Hardware keys, from XF86keysym.h. Without these the names resolved
        // to None and every media key was skipped when the table was built,
        // so the keys did nothing at all.
        "XF86AudioMute" => 0x1008ff12,
        "XF86AudioLowerVolume" => 0x1008ff11,
        "XF86AudioRaiseVolume" => 0x1008ff13,
        "XF86AudioPlay" => 0x1008ff14,
        "XF86AudioStop" => 0x1008ff15,
        "XF86AudioPrev" => 0x1008ff16,
        "XF86AudioNext" => 0x1008ff17,
        "XF86AudioPause" => 0x1008ff31,
        "XF86AudioMicMute" => 0x1008ffb2,
        "XF86MonBrightnessUp" => 0x1008ff02,
        "XF86MonBrightnessDown" => 0x1008ff03,
        "XF86Display" => 0x1008ff59,
        _ => {
            if name.chars().count() == 1 {
                let c = name.chars().next()?;
                // X keysyms for printable Latin-1 characters match the code point.
                u32::from(c)
            } else {
                // F1..F35 are contiguous from 0xffbe.
                let n: u32 = name.strip_prefix('F')?.parse().ok()?;
                if !(1..=35).contains(&n) {
                    return None;
                }
                0xffbe + (n - 1)
            }
        }
    };
    Some(v)
}

/// The cheat-sheet groups, in the order the sheet and KEYBINDINGS.md list
/// them.
#[allow(dead_code)] // used by niructl, which shares this file
pub const GROUPS: &[&str] = &[
    "Apps and launchers",
    "Session",
    "Layouts",
    "Scratchpads",
    "Focus and windows",
    "Workspaces",
    "Floating windows",
    "Binding modes",
    "Screenshots and color",
    "Hardware keys",
    "Other",
];

/// Descriptions of the shell commands the default table binds.
#[allow(dead_code)] // used by niructl, which shares this file
fn describe_shell(command: &str) -> Option<(&'static str, &'static str)> {
    Some(match command.trim() {
        "nirushot --full" => (
            "Screenshots and color",
            "Screenshot of the whole screen, then review",
        ),
        "nirushot --region" => (
            "Screenshots and color",
            "Screenshot of a region, then review",
        ),
        "nirushot --window" => (
            "Screenshots and color",
            "Screenshot of the active window, then review",
        ),
        "nirushot pick" => (
            "Screenshots and color",
            "Pick a color from the screen and copy it",
        ),
        "nirushot ocr" => (
            "Screenshots and color",
            "Copy the text in a screen region (OCR)",
        ),
        "nirudemo" => (
            "Apps and launchers",
            "Play the NIRUX demo (any key ends it)",
        ),
        "niruterm retromode --toggle" => (
            "Apps and launchers",
            "RETROMODE: the retro terminal, open or close (C64)",
        ),
        "niructl screensaver" => ("Session", "Start the screensaver now"),
        "niruio --window" => (
            "Apps and launchers",
            "Sound, microphones and cameras (NIRUIO)",
        ),
        "niructl bar workspaces show next" => (
            "Layouts",
            "Bar workspaces: all, with windows, active only, none",
        ),
        "niructl bar workspaces style next" => (
            "Layouts",
            "Bar workspace style: numbers, retro, icons, words, roman",
        ),
        _ => return None,
    })
}

#[allow(dead_code)] // used by niructl, which shares this file
fn layout_words(id: LayoutId) -> &'static str {
    match id {
        LayoutId::Tile => "Tile",
        LayoutId::Left => "Left stack",
        LayoutId::Monocle => "Monocle (one window at a time)",
        LayoutId::Centered => "Centered master",
        LayoutId::CenteredFloat => "Centered floating master",
        LayoutId::Floating => "Floating",
        LayoutId::Fibonacci => "Fibonacci spiral",
        LayoutId::Scroll => "Scroll",
        LayoutId::Bstack => "Bottom stack (masters on top)",
        LayoutId::BstackHoriz => "Bottom stack in rows",
        LayoutId::Deck => "Deck (stack as tabs beside the master)",
        LayoutId::Grid => "Grid",
        LayoutId::GaplessGrid => "Gapless grid",
    }
}

/// The cheat-sheet group and an English description of a binding's action.
///
/// Every action has one, so a sheet built from the live table never shows a
/// bare action name. An unparsable action says so instead of failing.
#[allow(dead_code)] // used by niructl, which shares this file
pub fn describe_action(spec: &str) -> (&'static str, String) {
    let action = match parse_action(spec) {
        Ok(action) => action,
        Err(e) => return ("Other", format!("Invalid action: {e}")),
    };
    let s = |g: &'static str, t: &str| (g, t.to_string());
    let apps = "Apps and launchers";
    let session = "Session";
    let layouts = "Layouts";
    let scratch = "Scratchpads";
    let focus = "Focus and windows";
    let tags = "Workspaces";
    let float = "Floating windows";
    let hardware = "Hardware keys";
    let modes = "Binding modes";
    match action {
        Action::Unbind => s("Other", "Not bound (released default)"),
        Action::Terminal => s(apps, "Open a terminal"),
        Action::TerminalAlt => s(apps, "Open the alternative terminal"),
        Action::Browser => s(apps, "Open the web browser"),
        Action::Launcher => s(apps, "Application launcher"),
        Action::LauncherUnified => s(
            apps,
            "Unified launcher: apps, windows, actions and settings",
        ),
        Action::LauncherActions => s(
            apps,
            "NIRU Actions: maintenance, diagnostics, contexts and OpenCode",
        ),
        Action::LauncherSearch => s(apps, "Web search: type a phrase, Enter opens it"),
        Action::LauncherClipboard => s(apps, "Clipboard history"),
        Action::LauncherKeys => s(apps, "Keybinding cheat sheet (this list)"),
        Action::LauncherEmoji => s(apps, "Emoji and symbol picker"),
        Action::LauncherFiles => s(apps, "Find files in the home folder"),
        Action::LauncherPanel => s(
            apps,
            "NIRUPANEL: search everything, today, system, updates, media and switches",
        ),
        Action::WindowHints => s(apps, "Jump to a visible window by its label"),
        Action::QuickNote => s(
            apps,
            "Quick note to the inbox (also to Discord or a device)",
        ),
        Action::LauncherManual => s(apps, "The NIRUX manual (search and read)"),
        Action::WindowSwitcher => s(apps, "Window switcher"),
        Action::Overview => s(tags, "Overview of every workspace, with thumbnails"),
        Action::Start(cmd) => {
            if cmd.trim() == "nirufm" {
                s(apps, "Open the file manager (NIRUFM)")
            } else if cmd.trim() == "nirulayout" {
                s(layouts, "Pick a layout from live diagrams (NIRULAYOUT)")
            } else if cmd.trim() == "pcmanfm" {
                s(apps, "Open the file manager (pcmanfm)")
            } else {
                (apps, format!("Start {}", cmd.trim()))
            }
        }
        Action::Shell(cmd) => match describe_shell(&cmd) {
            Some((group, text)) => s(group, text),
            None => (apps, format!("Run: {}", cmd.trim())),
        },
        Action::Lock => s(session, "Lock the screen"),
        Action::Suspend => s(session, "Lock, then suspend the computer"),
        Action::Quit => s(session, "Log out (end the session)"),
        Action::Reload => s(session, "Reload the configuration"),
        Action::SaveSession => s(session, "Save the open windows as the session"),
        Action::ClearSession => s(session, "Forget the saved session"),
        Action::Theme(name) => (session, format!("Switch to the {name} theme")),
        Action::NightlightToggle => s(session, "Night light on or off"),
        Action::DndToggle => s(session, "Do Not Disturb on or off"),
        Action::IdleToggle => s(session, "Keep the screen awake on or off"),
        Action::SwallowToggle => s(
            session,
            "Window swallowing on or off (a program started from a terminal takes its place)",
        ),
        Action::StudioToggle => s(
            session,
            "Studio mode on or off (no screen saver, lock or popups; compositor off; performance; PipeWire buffer)",
        ),
        Action::StudioBuffer => s(
            session,
            "Studio buffer between its record and play size ([studio] pipewire_quantum, pipewire_quantum_play)",
        ),
        Action::SetLayout(id) => (layouts, format!("Layout: {}", layout_words(id))),
        Action::SetScrollColumns(c) => (
            layouts,
            format!(
                "Scroll layout: {} visible column{}",
                c.count(),
                if c.count() == 1 { "" } else { "s" }
            ),
        ),
        Action::ToggleScrollColumns => s(layouts, "Scroll layout: one or two visible columns"),
        Action::LayoutNext => s(layouts, "Next layout"),
        Action::LayoutPrev => s(layouts, "Previous layout"),
        Action::IncMaster => s(layouts, "One more window in the master area"),
        Action::DecMaster => s(layouts, "One window fewer in the master area"),
        Action::IncMasterRatio => s(layouts, "Wider master area"),
        Action::DecMasterRatio => s(layouts, "Narrower master area"),
        Action::ToggleGaps => s(layouts, "Gaps between windows on or off"),
        Action::BarTop => s(layouts, "Bar at the top"),
        Action::BarBottom => s(layouts, "Bar at the bottom"),
        Action::BarHide => s(layouts, "Hide the bar"),
        Action::BarShow => s(layouts, "Show the bar"),
        Action::BarToggle => s(layouts, "Show or hide the bar"),
        Action::BarCycle => s(layouts, "Bar: top, bottom, hidden"),
        Action::Scratchpad => s(scratch, "Show or hide the default scratchpad"),
        Action::ScratchpadSlot(n) => (scratch, format!("Show or hide scratchpad {n}")),
        Action::ScratchpadSend(n) => (
            scratch,
            format!("Send the window to scratchpad {n}, or take it back"),
        ),
        Action::Unscratch => s(scratch, "Make the scratchpad a normal window"),
        Action::FocusNext => s(focus, "Focus the next window"),
        Action::FocusPrev => s(focus, "Focus the previous window"),
        Action::SwapNext => s(focus, "Move the window down the stack"),
        Action::SwapPrev => s(focus, "Move the window up the stack"),
        Action::RotateNext => s(focus, "Rotate the stack down, the focus stays"),
        Action::RotatePrev => s(focus, "Rotate the stack up, the focus stays"),
        Action::ToggleFloat => s(focus, "Floating on or off"),
        Action::ToggleFullscreen => s(focus, "Fullscreen on or off"),
        Action::ToggleSticky => s(focus, "Sticky (on every workspace) on or off"),
        Action::PipToggle => s(
            focus,
            "Picture-in-picture: small in a corner on every workspace, or back",
        ),
        Action::PipCorner => s(focus, "Picture-in-picture to the next corner"),
        Action::Close => s(focus, "Close the window"),
        Action::ReopenClosed => s(focus, "Reopen the last closed window on its workspace"),
        Action::FocusUrgent => s(focus, "Go to the window that asked for attention (urgent)"),
        Action::FocusMonitor(d) => (
            focus,
            format!(
                "Focus the {} screen",
                if d < 0 { "previous" } else { "next" }
            ),
        ),
        Action::TagMonitor(d) => (
            focus,
            format!(
                "Move the window to the {} screen",
                if d < 0 { "previous" } else { "next" }
            ),
        ),
        Action::FocusTag(n) => (tags, format!("Go to workspace {n}")),
        Action::NextTag(d) => (
            tags,
            format!("{} workspace", if d < 0 { "Previous" } else { "Next" }),
        ),
        Action::ToggleTag(n) => (tags, format!("Go to workspace {n}")),
        Action::MoveToTag(n) => (tags, format!("Move the window to workspace {n}")),
        Action::ToggleMoveToTag(n) => (
            tags,
            format!("Move the window to workspace {n} and follow it"),
        ),
        Action::MoveFloat(dx, dy) => (float, format!("Move a floating window {}", arrow(dx, dy))),
        Action::ResizeFloat(dx, dy) => (
            float,
            format!(
                "{} a floating window {}",
                if dx > 0 || dy > 0 { "Grow" } else { "Shrink" },
                if dx != 0 {
                    "horizontally"
                } else {
                    "vertically"
                }
            ),
        ),
        Action::MediaKey(name) => (
            hardware,
            match name.as_str() {
                "XF86AudioRaiseVolume" => "Volume up".to_string(),
                "XF86AudioLowerVolume" => "Volume down".to_string(),
                "XF86AudioMute" => "Mute or unmute".to_string(),
                "XF86AudioPlay" => "Play or pause".to_string(),
                "XF86AudioPause" => "Pause".to_string(),
                "XF86AudioNext" => "Next track".to_string(),
                "XF86AudioPrev" => "Previous track".to_string(),
                "XF86AudioStop" => "Stop playback".to_string(),
                "XF86AudioMicMute" => "Mute or unmute the microphone".to_string(),
                other => format!("Media key {other}"),
            },
        ),
        Action::FocusDir(d) => (
            focus,
            format!("Focus the window {} (and the next screen)", toward(d)),
        ),
        Action::SwapDir(d) => (
            focus,
            format!("Swap the window with the one {} (or move it to the next screen)", toward(d)),
        ),
        Action::Resize(d) => (
            float,
            match d {
                Dir::Left => "Narrower (a floating window, or the tiled column)".to_string(),
                Dir::Right => "Wider (a floating window, or the tiled column)".to_string(),
                Dir::Up => "Shorter (a floating window)".to_string(),
                Dir::Down => "Taller (a floating window)".to_string(),
            },
        ),
        Action::TagBack => s(tags, "Back to the workspace used before this one"),
        Action::Mark(op, letter) => (
            focus,
            match (op, letter) {
                (MarkOp::Set, None) => "Mark the window: press a letter or digit next".to_string(),
                (MarkOp::Goto, None) => "Go to a marked window: press its letter next".to_string(),
                (MarkOp::Swap, None) => "Swap with a marked window: press its letter next".to_string(),
                (MarkOp::Clear, None) => "Remove the window's mark".to_string(),
                (MarkOp::Set, Some(c)) => format!("Mark the window as {}", c.to_ascii_uppercase()),
                (MarkOp::Goto, Some(c)) => format!("Go to the window marked {}", c.to_ascii_uppercase()),
                (MarkOp::Swap, Some(c)) => format!("Swap with the window marked {}", c.to_ascii_uppercase()),
                (MarkOp::Clear, Some(c)) => format!("Remove mark {}", c.to_ascii_uppercase()),
            },
        ),
        Action::Mode(name) if name == "default" => s(modes, "Leave the binding mode"),
        Action::Mode(name) => (modes, format!("Enter the {name} mode")),
        Action::Cfact(CfactChange::By(d)) => (
            layouts,
            format!(
                "{} the window in the stack (size weight)",
                if d > 0.0 { "Grow" } else { "Shrink" }
            ),
        ),
        Action::Cfact(CfactChange::Set(v)) => (layouts, format!("Size weight {v} in the stack")),
        Action::Cfact(CfactChange::Reset) => s(layouts, "Reset the window's size weight"),
        Action::ScrollWidth(ScrollWidthChange::Next) => {
            s(layouts, "Scroll: next column width (1/3, 1/2, 2/3, full)")
        }
        Action::ScrollWidth(ScrollWidthChange::Prev) => {
            s(layouts, "Scroll: previous column width")
        }
        Action::ScrollWidth(ScrollWidthChange::Set(w)) => {
            (layouts, format!("Scroll: column width {}", w.name()))
        }
        Action::ScrollConsume => s(layouts, "Scroll: take the next column's window into this one"),
        Action::ScrollExpel => s(layouts, "Scroll: move the window out to a column of its own"),
        Action::ScrollCenter => s(layouts, "Scroll: centre the focused column"),
        Action::MasterRatio(_) => s(layouts, "Set the master ratio"),
        Action::MasterCount(_) => s(layouts, "Set the number of masters"),
        Action::FocusWindow(_) => s(focus, "Focus a window by id"),
        Action::CloseWindow(_) => s(focus, "Close a window by id"),
        Action::DesktopMode(name, _) if crate::config::DEFAULT_ALIASES.contains(&name.as_str()) || name == "default" => (
            session,
            "End strict focus or any desktop mode".into(),
        ),
        Action::DesktopMode(name, _) => (session, format!("Desktop mode: {name}")),
        Action::BrightnessStep(step) => (
            hardware,
            format!(
                "Screen brightness {} ({} %)",
                if step >= 0 { "up" } else { "down" },
                step.unsigned_abs()
            ),
        ),
    }
}

#[allow(dead_code)] // used by niructl, which shares this file
fn toward(d: Dir) -> &'static str {
    match d {
        Dir::Left => "to the left",
        Dir::Right => "to the right",
        Dir::Up => "above",
        Dir::Down => "below",
    }
}

#[allow(dead_code)] // used by niructl, which shares this file
fn arrow(dx: i16, dy: i16) -> &'static str {
    match (dx.signum(), dy.signum()) {
        (-1, 0) => "left",
        (1, 0) => "right",
        (0, -1) => "up",
        (0, 1) => "down",
        _ => "diagonally",
    }
}

/// `super+shift+Return` as people write it: `Super+Shift+Enter`.
#[allow(dead_code)] // used by niructl, which shares this file
pub fn key_label(spec: &str) -> String {
    if let Ok(steps) = parse_sequence(spec) {
        if steps.len() > 1 {
            return sequence_tokens(spec)
                .iter()
                .map(|t| key_label(t))
                .collect::<Vec<_>>()
                .join(", ");
        }
    }
    let Ok((mods, key)) = parse_keys(spec) else {
        return spec.to_string();
    };
    let mut out = String::new();
    for (bit, name) in [
        (1 << 6, "Super"),
        (1 << 2, "Ctrl"),
        (1 << 3, "Alt"),
        (1 << 5, "Mod3"),
        (1, "Shift"),
    ] {
        if mods & bit != 0 {
            out.push_str(name);
            out.push('+');
        }
    }
    let key = match key.as_str() {
        "Return" => "Enter".to_string(),
        "space" => "Space".to_string(),
        "grave" => "`".to_string(),
        "comma" => ",".to_string(),
        "period" => ".".to_string(),
        "slash" => "/".to_string(),
        "minus" => "-".to_string(),
        "equal" => "=".to_string(),
        "BackSpace" => "Backspace".to_string(),
        k if k.chars().count() == 1 => k.to_uppercase(),
        k => k.to_string(),
    };
    out.push_str(&key);
    out
}

#[allow(dead_code)] // used by niruwm, not by niructl, which shares this file
/// Map each keysym to the key that types it, preferring the lowest shift
/// level: `7` is level 0 of its key and `slash` level 1 of the same key on a
/// Swedish layout. `rows` is one keysym list per keycode, from `min_keycode`.
pub fn keysym_codes(min_keycode: u8, rows: &[&[u32]]) -> HashMap<u32, (u8, usize)> {
    let mut by_sym: HashMap<u32, (u8, usize)> = HashMap::new();
    for (i, syms) in rows.iter().enumerate() {
        let code = (min_keycode as usize + i) as u8;
        for (level, s) in syms.iter().enumerate() {
            if *s == 0 {
                continue;
            }
            match by_sym.get(s) {
                Some(&(_, l)) if l <= level => {}
                _ => {
                    by_sym.insert(*s, (code, level));
                }
            }
        }
    }
    by_sym
}

#[allow(dead_code)] // used by niruwm, not by niructl, which shares this file
/// Bindings are grabbed by keycode, so two keysyms on one key (`7` and
/// `slash` on a Swedish layout) with the same modifiers are one physical
/// combination. Keep the binding whose keysym the key types without Shift or
/// AltGr; on a tie the earlier one. Returns the kept indexes and, for each
/// dropped one, `(dropped, kept)`.
pub fn shadowed(resolved: &[(u8, u32, usize)]) -> (Vec<usize>, Vec<(usize, usize)>) {
    let mut keep: Vec<usize> = Vec::new();
    let mut dropped = Vec::new();
    for (i, &(code, mods, level)) in resolved.iter().enumerate() {
        match keep
            .iter()
            .position(|&k| resolved[k].0 == code && resolved[k].1 == mods)
        {
            None => keep.push(i),
            Some(pos) => {
                let other = keep[pos];
                if level < resolved[other].2 {
                    dropped.push((other, i));
                    keep[pos] = i;
                } else {
                    dropped.push((i, other));
                }
            }
        }
    }
    keep.sort_unstable();
    (keep, dropped)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_shifted_keysym_never_shadows_the_key_itself() {
        // Swedish: keycode 16 types 7, Shift+7 types slash; keycode 61 types
        // minus. US: keycode 16 types 7/ampersand, 61 slash/question.
        let se: [&[u32]; 2] = [&[0x37, 0x2f, 0x37, 0x2f, 0x7b], &[0x2d, 0x5f]];
        let codes = keysym_codes(16, &se);
        assert_eq!(codes[&0x37], (16, 0));
        assert_eq!(codes[&0x2f], (16, 1));
        // super+slash (launcher_keys) comes first in the defaults, super+7
        // later; on Swedish the key must stay workspace 7.
        let super_ = 1 << 6;
        let resolved = [(16u8, super_, 1usize), (16, super_, 0), (16, super_ | 1, 0)];
        let (keep, dropped) = shadowed(&resolved);
        assert_eq!(keep, vec![1, 2]);
        assert_eq!(dropped, vec![(0, 1)]);
        // Same level: the earlier binding wins, as before.
        let (keep, dropped) = shadowed(&[(20, super_, 0), (20, super_, 0)]);
        assert_eq!(keep, vec![0]);
        assert_eq!(dropped, vec![(1, 0)]);
        // A keysym found on two keys uses the one that types it unshifted.
        let rows: [&[u32]; 3] = [&[0x31, 0x2f], &[0, 0], &[0x2f, 0x3f]];
        assert_eq!(keysym_codes(10, &rows)[&0x2f], (12, 0));
    }

    #[test]
    fn the_cheat_sheet_has_a_layout_independent_key() {
        let d = Action::defaults();
        let find = |k: &str| d.iter().find(|b| b.keys == k).map(|b| b.action.as_str());
        assert_eq!(find("super+slash"), Some("launcher_keys"));
        assert_eq!(find("super+F1"), Some("launcher_keys"));
    }

    use super::*;

    #[test]
    fn parse_super_shift_2() {
        let (mods, key) = parse_keys("super+shift+2").unwrap();
        assert_eq!(mods, (1 << 6) | 1);
        assert_eq!(key, "2");
    }

    #[test]
    fn parse_ctrl_comma() {
        let (mods, key) = parse_keys("super+ctrl+comma").unwrap();
        assert_eq!(mods, (1 << 6) | (1 << 2));
        assert_eq!(key, "comma");
    }

    #[test]
    fn defaults_parse() {
        for raw in Action::defaults() {
            parse_keys(&raw.keys).unwrap_or_else(|e| panic!("{}: {e}", raw.keys));
            parse_action(&raw.action).unwrap_or_else(|e| panic!("{}: {e}", raw.action));
        }
    }

    #[test]
    fn no_duplicate_default_bindings() {
        let mut seen = std::collections::HashSet::new();
        for raw in Action::defaults() {
            let (mods, key) = parse_keys(&raw.keys).unwrap();
            assert!(
                seen.insert((raw.mode_name().to_string(), mods, key.clone())),
                "duplicate binding: {}",
                raw.keys
            );
        }
    }

    /// Every key NIRUX's `config.example.toml` binds (it becomes the user's
    /// `config.toml` at install), as of NIRUX 0.12.430. New NIRUWM default
    /// keys must stay off these. Refresh with:
    /// `awk '/^keys = /{print $3}' nirux/config.example.toml | sort -u`
    const NIRUX_USER_KEYS: &[&str] = &[
        "Print",
        "super+0",
        "super+1",
        "super+2",
        "super+3",
        "super+4",
        "super+5",
        "super+6",
        "super+7",
        "super+8",
        "super+9",
        "super+alt+comma",
        "super+alt+m",
        "super+alt+period",
        "super+b",
        "super+c",
        "super+comma",
        "super+ctrl+c",
        "super+ctrl+comma",
        "super+ctrl+Down",
        "super+ctrl+e",
        "super+ctrl+Left",
        "super+ctrl+period",
        "super+ctrl+Right",
        "super+ctrl+s",
        "super+ctrl+shift+q",
        "super+ctrl+shift+s",
        "super+ctrl+t",
        "super+ctrl+Up",
        "super+d",
        "super+Down",
        "super+Escape",
        "super+f",
        "super+F1",
        "super+g",
        "super+h",
        "super+i",
        "super+j",
        "super+k",
        "super+l",
        "super+Left",
        "super+m",
        "super+p",
        "super+period",
        "super+Print",
        "super+q",
        "super+r",
        "super+Return",
        "super+Right",
        "super+shift+1",
        "super+shift+2",
        "super+shift+3",
        "super+shift+4",
        "super+shift+5",
        "super+shift+6",
        "super+shift+7",
        "super+shift+8",
        "super+shift+9",
        "super+shift+comma",
        "super+shift+e",
        "super+shift+f",
        "super+shift+Left",
        "super+shift+p",
        "super+shift+period",
        "super+shift+Print",
        "super+shift+q",
        "super+shift+Return",
        "super+shift+Right",
        "super+shift+space",
        "super+shift+Tab",
        "super+shift+w",
        "super+slash",
        "super+t",
        "super+Tab",
        "super+u",
        "super+Up",
        "super+w",
        "super+y",
    ];

    #[test]
    fn the_0_41_keys_take_only_combinations_that_were_free() {
        // Every key NIRUWM 0.40 bound keeps its action: the new actions
        // are on keys nothing used (and the resize mode's own keys).
        let added = [
            "super+alt+Left",
            "super+alt+Right",
            "super+alt+Up",
            "super+alt+Down",
            "super+alt+shift+Left",
            "super+alt+shift+Right",
            "super+alt+shift+Up",
            "super+alt+shift+Down",
            "super+BackSpace",
            "super+alt+k",
            "super+alt+g",
            "super+alt+r",
        ];
        let defaults = Action::defaults();
        let normal: Vec<&RawBinding> = defaults.iter().filter(|b| b.mode.is_none()).collect();
        for key in added {
            let target = parse_keys(key).unwrap();
            let users: Vec<&&RawBinding> = normal
                .iter()
                .filter(|b| parse_keys(&b.keys).unwrap() == target)
                .collect();
            assert_eq!(users.len(), 1, "{key} must be bound once");
        }
        // Nor any key NIRUX writes into users' config.toml: its
        // config.example.toml (copied at install) and the keys its updates
        // added since (Super+Alt+M is `nirux meet-check --notify` since NIRUX
        // 0.12.303). A user binding on the same keys would replace the new
        // default silently.
        for key in added {
            let target = parse_keys(key).unwrap();
            for nirux in NIRUX_USER_KEYS {
                assert_ne!(
                    parse_keys(nirux).unwrap(),
                    target,
                    "{key} is bound by NIRUX in users' config.toml"
                );
            }
        }
        // The keys of the stack order are unchanged.
        let find = |k: &str| {
            normal
                .iter()
                .find(|b| b.keys == k)
                .map(|b| b.action.as_str())
        };
        assert_eq!(find("super+Left"), Some("focus_prev"));
        assert_eq!(find("super+Right"), Some("focus_next"));
        assert_eq!(find("super+shift+Left"), Some("rotate_prev"));
        assert_eq!(find("super+ctrl+Left"), Some("move_float left"));
        assert_eq!(find("super+ctrl+shift+Left"), Some("resize_float -20 0"));
        assert_eq!(find("super+Tab"), Some("tag_next"));
        // Everything the resize mode binds is in that mode only.
        let resize: Vec<&RawBinding> = defaults
            .iter()
            .filter(|b| b.mode.as_deref() == Some("resize"))
            .collect();
        assert_eq!(resize.len(), 10);
        assert!(resize
            .iter()
            .any(|b| b.keys == "Escape" && b.action == "mode default"));
    }

    #[test]
    fn chords_are_key_sequences() {
        assert_eq!(
            parse_sequence("super+x t").unwrap(),
            vec![(1 << 6, "x".to_string()), (0, "t".to_string())]
        );
        // Spaces around `+` were accepted for single keys and still are.
        assert_eq!(
            parse_sequence("super + x").unwrap(),
            vec![(1 << 6, "x".to_string())]
        );
        assert_eq!(parse_sequence("super+, shift+t").unwrap().len(), 2);
        assert!(parse_sequence("a b c d e").is_err());
        assert!(parse_sequence("").is_err());
        assert!(parse_sequence("super+x nokey").is_err());
        assert_eq!(key_label("super+x t"), "Super+X, T");
        assert_eq!(key_label("super+BackSpace"), "Super+Backspace");
        // An older NIRUWM reads a chord as one unknown key and skips it.
        assert!(parse_keys("super+x t").is_err());
    }

    #[test]
    fn the_new_actions_parse() {
        assert_eq!(
            parse_action("focus_dir left"),
            Ok(Action::FocusDir(Dir::Left))
        );
        assert_eq!(parse_action("focus up"), Ok(Action::FocusDir(Dir::Up)));
        assert_eq!(
            parse_action("swap_dir down"),
            Ok(Action::SwapDir(Dir::Down))
        );
        assert_eq!(parse_action("resize right"), Ok(Action::Resize(Dir::Right)));
        assert!(parse_action("focus_dir sideways").is_err());
        assert!(parse_action("swap_dir").is_err());
        assert_eq!(parse_action("tag_back"), Ok(Action::TagBack));
        assert_eq!(
            parse_action("workspace_back_and_forth"),
            Ok(Action::TagBack)
        );
        assert_eq!(
            parse_action("mark_set"),
            Ok(Action::Mark(MarkOp::Set, None))
        );
        assert_eq!(
            parse_action("mark_goto A"),
            Ok(Action::Mark(MarkOp::Goto, Some('a')))
        );
        assert_eq!(
            parse_action("mark_swap 7"),
            Ok(Action::Mark(MarkOp::Swap, Some('7')))
        );
        assert!(parse_action("mark_set ab").is_err());
        assert!(parse_action("mark_set ?").is_err());
        assert_eq!(
            parse_action("mode resize"),
            Ok(Action::Mode("resize".into()))
        );
        assert_eq!(
            parse_action("mode default"),
            Ok(Action::Mode("default".into()))
        );
        assert!(parse_action("mode Resize").is_err());
        assert!(parse_action("mode").is_err());
        // niructl do runs all of them.
        assert!(parse_do("mark_goto a").is_ok());
        assert!(parse_do("mode resize").is_ok());
        assert!(parse_do("focus_dir right").is_ok());
    }

    #[test]
    fn tenth_workspace_has_all_modifiers() {
        let defaults = Action::defaults();
        for (keys, action) in [
            ("super+0", "tag 10"),
            ("super+shift+0", "movetotag 10"),
            ("super+ctrl+0", "toggletag 10"),
            ("super+ctrl+shift+0", "togglemovetotag 10"),
        ] {
            assert!(
                defaults
                    .iter()
                    .any(|raw| raw.keys == keys && raw.action == action),
                "missing default binding: {keys} -> {action}"
            );
        }
    }

    #[test]
    fn numbered_scratchpads_have_default_keys() {
        let defaults = Action::defaults();
        for n in 1..=9 {
            let show = defaults
                .iter()
                .find(|raw| raw.keys == format!("super+alt+{n}"))
                .expect("Super+Alt+N is bound");
            assert_eq!(parse_action(&show.action), Ok(Action::ScratchpadSlot(n)));
            let send = defaults
                .iter()
                .find(|raw| raw.keys == format!("super+alt+shift+{n}"))
                .expect("Super+Alt+Shift+N is bound");
            assert_eq!(parse_action(&send.action), Ok(Action::ScratchpadSend(n)));
        }
        assert_eq!(parse_action("scratchpad"), Ok(Action::Scratchpad));
        assert_eq!(parse_action("unscratch"), Ok(Action::Unscratch));
        assert!(parse_action("scratchpad 0").is_err());
        assert!(parse_action("scratchpad_send 10").is_err());
        assert!(parse_action("scratchpad_send").is_err());
    }

    #[test]
    fn every_default_has_a_description_and_a_known_group() {
        for raw in Action::defaults() {
            let (group, text) = describe_action(&raw.action);
            assert!(GROUPS.contains(&group), "{}: group {group}", raw.action);
            assert!(
                !text.is_empty() && !text.starts_with("Invalid"),
                "{}",
                raw.action
            );
            assert!(!text.contains('_'), "{}: {text}", raw.action);
        }
    }

    #[test]
    fn super_shift_t_reopens_the_last_closed_window_and_was_free() {
        let defaults = Action::defaults();
        let target = parse_keys("super+shift+t").unwrap();
        let users: Vec<&RawBinding> = defaults
            .iter()
            .filter(|b| b.mode.is_none() && parse_keys(&b.keys).unwrap() == target)
            .collect();
        assert_eq!(users.len(), 1, "super+shift+t must be bound once");
        assert_eq!(users[0].action, "reopen_closed");
        // NIRUX writes no binding on it into users' config.toml, so the new
        // default reaches existing installations.
        for nirux in NIRUX_USER_KEYS {
            assert_ne!(parse_keys(nirux).unwrap(), target, "{nirux}");
        }
        assert_eq!(parse_action("reopen_closed"), Ok(Action::ReopenClosed));
        assert_eq!(parse_action("reopen"), Ok(Action::ReopenClosed));
        assert!(matches!(
            parse_do("reopen_closed"),
            Ok(DoRequest::Run(Action::ReopenClosed))
        ));
    }

    #[test]
    fn new_keys_are_bound_and_super_period_moved() {
        let d = Action::defaults();
        let find = |k: &str| d.iter().find(|r| r.keys == k).map(|r| r.action.as_str());
        assert_eq!(find("super+slash"), Some("launcher_keys"));
        assert_eq!(find("super+period"), Some("launcher_emoji"));
        assert_eq!(find("super+ctrl+c"), Some("shell nirushot pick"));
        assert_eq!(find("super+ctrl+o"), Some("shell nirushot ocr"));
        assert_eq!(find("super+alt+d"), Some("shell nirudemo"));
        assert_eq!(
            find("super+ctrl+r"),
            Some("shell niruterm retromode --toggle")
        );
        assert_eq!(find("super+alt+z"), Some("shell niructl screensaver"));
        assert_eq!(find("super+alt+period"), Some("focusmon 1"));
        assert_eq!(find("super+comma"), Some("focusmon -1"));
        assert_eq!(parse_action("launcher_keys"), Ok(Action::LauncherKeys));
        assert_eq!(parse_action("launcher_emoji"), Ok(Action::LauncherEmoji));
        assert_eq!(find("super+o"), Some("launcher_files"));
        assert_eq!(parse_action("launcher_files"), Ok(Action::LauncherFiles));
        assert_eq!(parse_action("launcher_panel"), Ok(Action::LauncherPanel));
        assert_eq!(find("super+shift+F1"), Some("launcher_manual"));
        assert_eq!(parse_action("launcher_manual"), Ok(Action::LauncherManual));
    }

    #[test]
    fn key_labels_read_like_the_keyboard() {
        assert_eq!(key_label("super+shift+Return"), "Super+Shift+Enter");
        assert_eq!(key_label("super+slash"), "Super+/");
        assert_eq!(key_label("super+ctrl+c"), "Super+Ctrl+C");
        assert_eq!(key_label("XF86AudioMute"), "XF86AudioMute");
        assert_eq!(key_label("alt+Tab"), "Alt+Tab");
    }

    #[test]
    fn niructl_do_runs_named_actions_and_refuses_programs_and_quit() {
        assert_eq!(parse_do("tag 2"), Ok(DoRequest::Run(Action::FocusTag(2))));
        assert_eq!(parse_do("  browser "), Ok(DoRequest::Run(Action::Browser)));
        assert_eq!(parse_do("overview"), Ok(DoRequest::Run(Action::Overview)));
        assert_eq!(
            parse_do("layout monocle"),
            Ok(DoRequest::Run(Action::SetLayout(LayoutId::Monocle)))
        );
        for bad in ["shell rm -rf ~", "start xterm", "quit", "shell"] {
            assert!(
                matches!(parse_do(bad), Err(DoError::Refused(_))),
                "{bad} must be refused"
            );
        }
        for bad in ["", "frobnicate", "tag", "tag x", "layout nope", "unbind"] {
            assert!(
                matches!(parse_do(bad), Err(DoError::Invalid(_))),
                "{bad:?} must be invalid"
            );
        }
    }

    #[test]
    fn niructl_do_goto_takes_decimal_and_hex_windows() {
        assert_eq!(
            parse_do("goto 0 3"),
            Ok(DoRequest::Goto {
                monitor: 0,
                tag: 3,
                window: None
            })
        );
        assert_eq!(
            parse_do("goto 1 10 0x1a00007"),
            Ok(DoRequest::Goto {
                monitor: 1,
                tag: 10,
                window: Some(0x1a00007)
            })
        );
        assert_eq!(
            parse_do("goto 0 1 27262983"),
            Ok(DoRequest::Goto {
                monitor: 0,
                tag: 1,
                window: Some(27262983)
            })
        );
        for bad in [
            "goto",
            "goto 0",
            "goto 0 0",
            "goto a 1",
            "goto 0 1 zz",
            "goto 0 1 2 3",
        ] {
            assert!(matches!(parse_do(bad), Err(DoError::Invalid(_))), "{bad}");
        }
    }

    #[test]
    fn every_listed_do_action_is_accepted() {
        for (name, arg, description) in DO_ACTIONS {
            assert!(!description.is_empty());
            let sample = match *arg {
                "" | "[N]" | "[X]" => name.to_string(),
                "N" => format!("{name} 3"),
                "NAME" => format!("{name} nord"),
                "KEYSYM" => format!("{name} XF86AudioMute"),
                "DX DY" => format!("{name} 20 0"),
                "MONITOR TAG [WINDOW]" => format!("{name} 0 1"),
                "R|+D|-D" => format!("{name} 0.6"),
                "+D|-D|F|reset" => format!("{name} +0.25"),
                "ID" => format!("{name} 0x2a00007"),
                "N|+1|-1" => format!("{name} 2"),
                other => format!("{name} {}", other.split('|').next().unwrap()),
            };
            assert!(parse_do(&sample).is_ok(), "{sample}");
        }
        // Every default binding is reachable, except the refused ones.
        for raw in Action::defaults() {
            let verb = raw.action.split_whitespace().next().unwrap();
            if matches!(verb, "shell" | "start" | "quit") {
                continue;
            }
            assert!(
                DO_ACTIONS.iter().any(|(n, _, _)| *n == verb)
                    || matches!(verb, "move_next" | "move_prev"),
                "{verb} is missing from DO_ACTIONS"
            );
        }
    }

    #[test]
    fn super_ctrl_escape_ends_every_desktop_mode() {
        let defaults = Action::defaults();
        let exit: Vec<_> = defaults
            .iter()
            .filter(|b| b.keys == "super+ctrl+Escape" && b.mode.is_none())
            .collect();
        assert_eq!(exit.len(), 1);
        assert_eq!(exit[0].action, "desktop_mode default");
        assert!(!NIRUX_USER_KEYS.contains(&"super+ctrl+Escape"));
        let (group, words) = describe_action("desktop_mode default");
        assert!(words.contains("strict focus"), "{group}: {words}");
        for name in ["strict", "evening", "normal", "clear", "default", "my-mode"] {
            assert!(
                matches!(
                    parse_action(&format!("desktop_mode {name} 25")),
                    Ok(Action::DesktopMode(_, Some(25)))
                ),
                "{name}"
            );
        }
        assert!(parse_action("desktop_mode Bad!").is_err());
    }

    #[test]
    fn overview_is_on_super_e() {
        let d = Action::defaults();
        assert!(d
            .iter()
            .any(|r| r.keys == "super+e" && r.action == "overview"));
    }

    #[test]
    fn reject_unknown_modifier() {
        assert!(parse_keys("hyper+x").is_err());
    }
}
