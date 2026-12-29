//! How long `[autostart]` and `[[recipes]]` wait after an app opens before
//! the next one starts.
//!
//! The next app used to start as soon as the previous app's window was
//! matched (or 250 ms after an app without a `class`). Programs that are
//! still busy when their first window maps (a terminal drawing its prompt,
//! a browser restoring tabs, Discord updating itself) then compete for the
//! CPU and the screen with the next one. Each app now gets a wait by its
//! kind, read from `[autostart]` (`wait_terminal_ms`, `wait_browser_ms`,
//! `wait_chat_ms`, `wait_other_ms`), or its own `wait_after_ms`.

use crate::config::{AutostartApp, AutostartConfig};
use std::time::Duration;

/// The fixed spacing after an app without a `class` (no window to wait
/// for), as before the waits existed.
pub const LEGACY_SPACING: Duration = Duration::from_millis(250);

/// What kind of program an autostart entry starts, for its default wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Terminal,
    Browser,
    Chat,
    Other,
}

/// Terminal programs, by executable name.
const TERMINALS: &[&str] = &[
    "niruterm",
    "kitty",
    "alacritty",
    "foot",
    "footclient",
    "wezterm",
    "ghostty",
    "xterm",
    "uxterm",
    "urxvt",
    "urxvtc",
    "rxvt",
    "st",
    "gnome-terminal",
    "kgx",
    "konsole",
    "xfce4-terminal",
    "mate-terminal",
    "lxterminal",
    "qterminal",
    "tilix",
    "terminator",
    "terminology",
    "sakura",
    "x-terminal-emulator",
];

/// Browsers, by executable name (`-stable`, `-browser` and `-bin` endings
/// are removed first).
const BROWSERS: &[&str] = &[
    "helium",
    "chromium",
    "chrome",
    "google-chrome",
    "brave",
    "vivaldi",
    "microsoft-edge",
    "opera",
    "thorium",
    "ungoogled-chromium",
    "firefox",
    "librewolf",
    "floorp",
    "waterfox",
    "zen",
    "qutebrowser",
    "epiphany",
];

/// Chat programs: Discord and its clients.
const CHATS: &[&str] = &[
    "discord",
    "discord-canary",
    "discord-ptb",
    "discordcanary",
    "discordptb",
    "vesktop",
    "webcord",
    "legcord",
    "armcord",
];

/// The program's name as the lists spell it: the last path element, lower
/// case, without a `.desktop`/`.AppImage` ending; a Flatpak id
/// (`com.discordapp.Discord`) gives its last part.
fn program_name(word: &str) -> String {
    let base = word.rsplit('/').next().unwrap_or(word).to_ascii_lowercase();
    let base = base
        .strip_suffix(".appimage")
        .or_else(|| base.strip_suffix(".desktop"))
        .unwrap_or(&base)
        .to_string();
    if base.matches('.').count() >= 2 {
        return base.rsplit('.').next().unwrap_or(&base).to_string();
    }
    base
}

/// The program a command really runs: `env VAR=x prog` and
/// `flatpak run [options] ID` are looked through.
fn real_program(command: &[String]) -> Option<String> {
    let mut words = command.iter().map(String::as_str);
    let mut first = words.next()?;
    loop {
        match program_name(first).as_str() {
            "env" => {
                first = words.find(|w| !w.starts_with('-') && !w.contains('='))?;
            }
            "flatpak" => {
                words.find(|w| *w == "run")?;
                first = words.find(|w| !w.starts_with('-'))?;
            }
            _ => return Some(program_name(first)),
        }
    }
}

/// The kind of one name: a program name or a window class.
fn kind_of_name(name: &str) -> Kind {
    let name = name.to_ascii_lowercase();
    if TERMINALS.contains(&name.as_str()) {
        return Kind::Terminal;
    }
    if CHATS.contains(&name.as_str()) {
        return Kind::Chat;
    }
    // Web apps: NIRUWEBAPP and wrappers named after it (`webapp-teams`).
    if name.contains("webapp") {
        return Kind::Browser;
    }
    let mut short = name.as_str();
    for end in ["-stable", "-browser", "-bin", "-beta", "-dev", "-nightly"] {
        short = short.strip_suffix(end).unwrap_or(short);
    }
    if BROWSERS.contains(&short) {
        return Kind::Browser;
    }
    Kind::Other
}

/// The kind of an autostart entry: from its command first, then its
/// `class` when the command says nothing (a wrapper script).
pub fn kind(app: &AutostartApp) -> Kind {
    let by_command = real_program(&app.command).map_or(Kind::Other, |p| kind_of_name(&p));
    if by_command != Kind::Other {
        return by_command;
    }
    app.class
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map_or(Kind::Other, kind_of_name)
}

/// The wait after `app` opened: its own `wait_after_ms`, else its kind's.
pub fn wait_for(app: &AutostartApp, defaults: &AutostartConfig) -> Duration {
    let ms = app.wait_after_ms.unwrap_or(match kind(app) {
        Kind::Terminal => defaults.wait_terminal_ms,
        Kind::Browser => defaults.wait_browser_ms,
        Kind::Chat => defaults.wait_chat_ms,
        Kind::Other => defaults.wait_other_ms,
    });
    Duration::from_millis(ms)
}

/// How long to pause after an app was started, before the next app in the
/// same workspace group. `wait` is [`wait_for`]; `has_class` is whether the
/// entry names a window to wait for and `placed` whether it was found.
///
/// - Without a `class` the legacy 250 ms spacing stays, or the kind's wait
///   when that is longer (never both).
/// - With a `class` the wait counts from the window's appearance. An app
///   whose window never came already cost `window_timeout_ms`: no more.
/// - The last app of a group pauses no more than before: its wait is folded
///   into the gap before the next group (see [`group_gap`]).
pub fn pause_after_app(
    wait: Duration,
    has_class: bool,
    placed: bool,
    next_in_group: bool,
) -> Duration {
    let base = if has_class {
        Duration::ZERO
    } else {
        LEGACY_SPACING
    };
    let extra = if next_in_group && (placed || !has_class) {
        wait
    } else {
        Duration::ZERO
    };
    base.max(extra)
}

/// The wait the last app of a group still asks for, counted into the gap
/// before the next group: zero when its window never came.
pub fn carried_wait(wait: Duration, has_class: bool, placed: bool) -> Duration {
    if has_class && !placed {
        Duration::ZERO
    } else {
        wait
    }
}

/// The pause after a workspace group: `settle_seconds`, or the last app's
/// wait when that is longer and another group follows. After the last group
/// only `settle_seconds` counts, as before.
pub fn group_gap(settle: Duration, last_wait: Duration, more_groups: bool) -> Duration {
    if more_groups {
        settle.max(last_wait)
    } else {
        settle
    }
}

/// The steps a pause is slept in, so a workspace switch by the user stops
/// the sequence within this time.
pub const STEP: Duration = Duration::from_millis(50);

/// Sleep `total` in [`STEP`]s; `moved` is asked before each step and ends
/// the pause early. Returns whether it did.
pub fn pause(total: Duration, mut moved: impl FnMut() -> bool) -> bool {
    let end = std::time::Instant::now() + total;
    loop {
        if moved() {
            return true;
        }
        let now = std::time::Instant::now();
        if now >= end {
            return false;
        }
        std::thread::sleep(STEP.min(end - now));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(command: &[&str], class: Option<&str>) -> AutostartApp {
        AutostartApp {
            workspace: 1,
            class: class.map(str::to_string),
            command: command.iter().map(|s| s.to_string()).collect(),
            wait_after_ms: None,
        }
    }

    #[test]
    fn the_kind_comes_from_the_command() {
        for c in [
            &["niruterm"][..],
            &["kitty", "--class", "work"],
            &["/usr/bin/alacritty"],
            &["xterm", "-e", "htop"],
            &["gnome-terminal"],
            &["env", "TERM=xterm-256color", "foot"],
        ] {
            assert_eq!(kind(&app(c, None)), Kind::Terminal, "{c:?}");
        }
        for c in [
            &["helium"][..],
            &["helium-browser", "--new-window"],
            &["chromium", "--app=https://example.com"],
            &["google-chrome-stable"],
            &["brave-browser"],
            &["/opt/vivaldi/vivaldi-stable"],
            &["firefox"],
            &["niruwebapp", "launch", "teams"],
            &["webapp-youtube-music"],
            &["flatpak", "run", "org.chromium.Chromium"],
        ] {
            assert_eq!(kind(&app(c, None)), Kind::Browser, "{c:?}");
        }
        for c in [
            &["discord"][..],
            &["/opt/discord/Discord"],
            &["vesktop"],
            &[
                "flatpak",
                "run",
                "--branch=stable",
                "com.discordapp.Discord",
            ],
        ] {
            assert_eq!(kind(&app(c, None)), Kind::Chat, "{c:?}");
        }
        for c in [
            &["nirushare", "serve"][..],
            &["thunderbird"],
            &["nirunote"],
            &["stterm-but-not-st"],
            &["env"],
            &["flatpak", "list"],
        ] {
            assert_eq!(kind(&app(c, None)), Kind::Other, "{c:?}");
        }
    }

    #[test]
    fn the_class_names_the_kind_of_a_wrapper() {
        assert_eq!(
            kind(&app(&["my-start-script"], Some("discord"))),
            Kind::Chat
        );
        assert_eq!(kind(&app(&["run-it"], Some("Helium"))), Kind::Browser);
        assert_eq!(kind(&app(&["run-it"], Some(" "))), Kind::Other);
        // The command wins over the class.
        assert_eq!(kind(&app(&["kitty"], Some("discord"))), Kind::Terminal);
    }

    #[test]
    fn the_wait_is_the_kind_default_unless_the_app_sets_one() {
        let d = AutostartConfig::default();
        let ms = |a: &AutostartApp| wait_for(a, &d).as_millis();
        assert_eq!(ms(&app(&["niruterm"], Some("niruterm"))), 1000);
        assert_eq!(ms(&app(&["helium"], Some("helium"))), 2000);
        assert_eq!(ms(&app(&["niruwebapp", "launch", "ai"], None)), 2000);
        assert_eq!(ms(&app(&["discord"], Some("discord"))), 3000);
        assert_eq!(ms(&app(&["nirushare", "serve"], None)), 0);
        let mut own = app(&["discord"], None);
        own.wait_after_ms = Some(500);
        assert_eq!(ms(&own), 500);
        own.wait_after_ms = Some(0);
        assert_eq!(ms(&own), 0);
        let set = AutostartConfig {
            wait_terminal_ms: 10,
            wait_browser_ms: 20,
            wait_chat_ms: 30,
            wait_other_ms: 40,
            ..AutostartConfig::default()
        };
        assert_eq!(wait_for(&app(&["kitty"], None), &set).as_millis(), 10);
        assert_eq!(wait_for(&app(&["chromium"], None), &set).as_millis(), 20);
        assert_eq!(wait_for(&app(&["vesktop"], None), &set).as_millis(), 30);
        assert_eq!(wait_for(&app(&["nirunote"], None), &set).as_millis(), 40);
    }

    #[test]
    fn the_pause_between_apps_keeps_the_old_spacing_where_it_applied() {
        let ms = Duration::from_millis;
        // Today's behaviour for other apps (wait 0): 250 ms without a class,
        // nothing once a window was matched.
        assert_eq!(pause_after_app(ms(0), false, false, true), ms(250));
        assert_eq!(pause_after_app(ms(0), true, true, true), ms(0));
        // A terminal with a class: 1 s after its window, before the next.
        assert_eq!(pause_after_app(ms(1000), true, true, true), ms(1000));
        // Without a class: the kind's wait replaces the 250 ms, never adds.
        assert_eq!(pause_after_app(ms(2000), false, false, true), ms(2000));
        assert_eq!(pause_after_app(ms(100), false, false, true), ms(250));
        // A window that never came: the timeout was the wait.
        assert_eq!(pause_after_app(ms(3000), true, false, true), ms(0));
        // The last of a group: no wait here (it goes into the group gap).
        assert_eq!(pause_after_app(ms(3000), true, true, false), ms(0));
        assert_eq!(pause_after_app(ms(3000), false, false, false), ms(250));
    }

    #[test]
    fn the_gap_between_groups_is_the_longer_of_settle_and_the_last_wait() {
        let s = Duration::from_secs;
        assert_eq!(group_gap(s(2), s(3), true), s(3));
        assert_eq!(group_gap(s(2), s(1), true), s(2));
        // Recipes have no settle time: the last app's wait is the gap.
        assert_eq!(group_gap(s(0), s(2), true), s(2));
        // After the last group nothing waits for the next app.
        assert_eq!(group_gap(s(2), s(3), false), s(2));
        assert_eq!(group_gap(s(0), s(3), false), s(0));
        assert_eq!(carried_wait(s(3), true, false), s(0));
        assert_eq!(carried_wait(s(3), true, true), s(3));
        assert_eq!(carried_wait(s(3), false, false), s(3));
    }

    #[test]
    fn a_pause_ends_within_a_step_when_the_user_moves() {
        let start = std::time::Instant::now();
        let mut calls = 0;
        let moved = pause(Duration::from_secs(5), || {
            calls += 1;
            calls > 3
        });
        assert!(moved);
        assert!(
            start.elapsed() < Duration::from_millis(500),
            "{:?}",
            start.elapsed()
        );
        let start = std::time::Instant::now();
        assert!(!pause(Duration::from_millis(120), || false));
        let took = start.elapsed();
        assert!(
            took >= Duration::from_millis(120) && took < Duration::from_millis(400),
            "{took:?}"
        );
        assert!(!pause(Duration::ZERO, || false));
    }
}
