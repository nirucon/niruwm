//! `niructl auto-reload` (NIRUWM 0.52): the desktop reloads by itself after a
//! NIRUX update. The rules are in `src/auto_reload.rs`.
//!
//! - `auto-reload --trigger unlock|idle [--verbose]`: what NIRUWM starts a
//!   few seconds after an unlock (and, with `auto_reload = "idle"`, after the
//!   idle time). It decides; when the moment is right it takes the marker and
//!   starts the reload in a process of its own, so it outlives the manager it
//!   restarts, and exits.
//! - `auto-reload status`: the setting, what waits and why.
//! - `auto-reload --apply` (internal): the reload itself, then the notice.

use super::*;
use crate::auto_reload::{self as ar, Decision, Marker, Trigger};

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// When process `pid` started, in UNIX seconds (`/proc/PID/stat` field 22
/// and the boot time).
fn process_started(pid: u32) -> Option<u64> {
    if pid == 0 {
        return None;
    }
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = stat.get(stat.rfind(')')? + 1..)?;
    // After the command come the fields from 3 on: field 22 is index 19.
    let ticks: u64 = rest.split_whitespace().nth(19)?.parse().ok()?;
    let btime: u64 = fs::read_to_string("/proc/stat")
        .ok()?
        .lines()
        .find_map(|l| l.strip_prefix("btime ").map(|v| v.trim().to_string()))?
        .parse()
        .ok()?;
    // SAFETY: sysconf has no preconditions.
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    (hz > 0).then(|| btime + ticks / hz as u64)
}

/// The names (`comm`) of this user's processes.
fn own_process_names() -> Vec<String> {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    // NIRUX_RELOAD_PROC: a folder standing in for /proc (tests).
    let proc_root = std::env::var_os("NIRUX_RELOAD_PROC")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/proc"));
    let Ok(dir) = fs::read_dir(proc_root) else {
        return Vec::new();
    };
    dir.flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .bytes()
                .all(|b| b.is_ascii_digit())
        })
        .filter(|e| e.metadata().is_ok_and(|m| m.uid() == uid))
        .filter_map(|e| fs::read_to_string(e.path().join("comm")).ok())
        .map(|s| s.trim().to_string())
        .collect()
}

fn read_marker(path: &Path) -> Option<Marker> {
    let text = fs::read_to_string(path).ok()?;
    let mtime = fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Some(ar::parse_marker(&text, mtime))
}

fn root_text(
    c: &x11rb::rust_connection::RustConnection,
    root: Window,
    name: &str,
) -> Option<String> {
    let atom = atom_named(c, name).ok()?;
    let reply = c
        .get_property(false, root, atom, AtomEnum::ANY, 0, 1 << 20)
        .ok()?
        .reply()
        .ok()?;
    (reply.type_ != x11rb::NONE).then(|| String::from_utf8_lossy(&reply.value).into_owned())
}

/// Why now is not a safe moment, if it is not.
fn blockers(c: &x11rb::rust_connection::RustConnection, root: Window) -> Vec<String> {
    let mut out = Vec::new();
    if ready_lock(c, root).is_some() {
        out.push("the screen is locked".to_string());
    }
    if let Some(state) = root_text(c, root, "_NIRUWM_STATE")
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
    {
        out.extend(ar::desktop_blockers(&state));
    }
    // Studio mode and presenting keep the screen awake through this
    // property; a reload would interrupt them.
    // A desktop mode that holds it was named above already.
    if out.iter().all(|r| !r.contains(" mode"))
        && root_text(c, root, "_NIRU_IDLE_INHIBIT").is_some_and(|t| !t.trim().is_empty())
    {
        out.push("studio mode or a presentation keeps the screen awake".into());
    }
    let names = own_process_names();
    out.extend(ar::process_blockers(names.iter().map(String::as_str)));
    out
}

/// The running NIRUWM's start time, when it can restart in place.
fn manager(c: &x11rb::rust_connection::RustConnection, root: Window) -> Option<(u32, bool)> {
    let (check, _, pid) = running_wm(c, root)?;
    let capable = atom_named(c, "_NIRUWM_RESTART_CONTROL")
        .ok()
        .and_then(|a| property_u32(c, check, a))
        == Some(1);
    Some((pid, capable))
}

/// Whether the running manager is older than NIRUWM 0.52 and so starts no
/// reload itself: `niructl tip --auto`, which it runs after each unlock,
/// does it then. A newer one has its own hook, and the tip stays a tip.
pub(crate) fn manager_without_hook() -> bool {
    if !ar::pending() {
        return false;
    }
    let Ok((c, screen)) = x11rb::connect(None) else {
        return false;
    };
    let root = c.setup().roots[screen].root;
    running_wm(&c, root).is_some_and(|(_, name, _)| ar::older_than_hook(&name))
}

/// What a trigger would do now. `None`: no display.
fn decision(trigger: Trigger) -> Option<(Decision, Option<Marker>)> {
    let (settings, _) = ar::load_settings();
    let marker = read_marker(&ar::marker_path());
    if marker.is_none() {
        return Some((Decision::Nothing, None));
    }
    let (c, screen) = x11rb::connect(None).ok()?;
    let root = c.setup().roots[screen].root;
    let started = manager(&c, root).and_then(|(pid, _)| process_started(pid));
    let why = blockers(&c, root);
    Some((
        ar::decide(settings, trigger, marker.as_ref(), started, &why),
        marker,
    ))
}

/// `--trigger`: decide, and start the reload when it is time. True when a
/// reload was started (`tip --auto` then shows no tip this time).
pub(crate) fn trigger(trigger: Trigger, verbose: bool) -> bool {
    let Some((d, _)) = decision(trigger) else {
        return false;
    };
    match d {
        Decision::Nothing => false,
        Decision::Stale => {
            let _ = fs::remove_file(ar::marker_path());
            if verbose {
                println!("auto-reload: the waiting reload is older than this session; removed");
            }
            false
        }
        Decision::Wait(why) => {
            if verbose {
                println!("auto-reload: waiting ({why})");
            }
            false
        }
        Decision::Run => {
            // Taken before anything else: a second trigger finds nothing.
            if fs::rename(ar::marker_path(), ar::running_path()).is_err() {
                return false;
            }
            eprintln!("niructl: auto-reload: reloading the desktop after a NIRUX update");
            match spawn_apply() {
                Ok(()) => true,
                Err(e) => {
                    finish(false, &format!("cannot start the reload: {e}"));
                    false
                }
            }
        }
    }
}

/// `niructl auto-reload --apply` in a session of its own: the manager it
/// restarts (or the session script) must not take it along.
fn spawn_apply() -> Result<()> {
    use std::os::unix::process::CommandExt as _;
    let mut cmd = std::process::Command::new(std::env::current_exe()?);
    // SAFETY: setsid is async-signal-safe and takes no arguments.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    cmd.args(["auto-reload", "--apply"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()?;
    Ok(())
}

/// The reload: restart in place, then the notice. Never twice: the claimed
/// marker is removed whatever happens.
fn apply() -> Result<()> {
    let claimed = ar::running_path();
    let marker = read_marker(&claimed).unwrap_or(Marker {
        version: String::new(),
        written: 0,
    });
    let result = (|| -> std::result::Result<(), String> {
        let (c, screen) = x11rb::connect(None).map_err(|e| format!("no display: {e}"))?;
        let root = c.setup().roots[screen].root;
        match manager(&c, root) {
            None => return Err("no window manager is running".into()),
            Some((_, false)) => {
                return Err(
                    "the running NIRUWM or its session script cannot restart in place".into(),
                )
            }
            Some(_) => {}
        }
        // Locked again since the trigger: the restart waits for the unlock.
        restart_wm(
            &c,
            root,
            &["--after-unlock".to_string(), "--quiet".to_string()],
        )
        .map_err(|e| e.to_string())
    })();
    let version = if marker.version.is_empty() {
        installed_suite_version()
    } else {
        marker.version.clone()
    };
    let _ = fs::remove_file(&claimed);
    match result {
        Ok(()) => {
            record(&version, "ok");
            // NIRUNOTIFY may be restarting with the rest: try for a while.
            std::thread::sleep(Duration::from_secs(2));
            notify(&version, true, "");
            Ok(())
        }
        Err(why) => {
            eprintln!("niructl: auto-reload: {why}");
            record(&version, &format!("failed: {why}"));
            notify(&version, false, &why);
            Err(why.into())
        }
    }
}

fn finish(ok: bool, why: &str) {
    let version = read_marker(&ar::running_path())
        .map(|m| m.version)
        .filter(|v| !v.is_empty())
        .unwrap_or_else(installed_suite_version);
    let _ = fs::remove_file(ar::running_path());
    record(&version, if ok { "ok" } else { why });
    notify(&version, ok, why);
}

/// The installed NIRUX version (`suite X` in the generation's manifest).
fn installed_suite_version() -> String {
    let manifest = PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
        .join(".local/share/nirux/current/manifest");
    fs::read_to_string(manifest)
        .ok()
        .and_then(|t| {
            t.lines()
                .find_map(|l| l.strip_prefix("suite ").map(|v| v.trim().to_string()))
        })
        .unwrap_or_default()
}

fn record(version: &str, result: &str) {
    let text = format!("version {version}\nat {}\nresult {result}\n", now_secs());
    let _ = fs::write(ar::last_path(), text);
}

fn notify(version: &str, ok: bool, why: &str) {
    let (summary, body) = ar::notice(version, ok, why);
    for _ in 0..6 {
        let sent = std::process::Command::new("notify-send")
            .args(["-a", "NIRUX", "-u", if ok { "low" } else { "normal" }])
            .args(["-t", "10000"])
            .arg(&summary)
            .arg(&body)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if sent {
            return;
        }
        std::thread::sleep(Duration::from_millis(1500));
    }
    eprintln!("niructl: auto-reload: could not show the notice: {summary}");
}

fn ago(secs: u64) -> String {
    match secs {
        0..=89 => format!("{secs} s ago"),
        90..=5399 => format!("{} min ago", (secs + 30) / 60),
        _ => format!("{} h ago", (secs + 1800) / 3600),
    }
}

fn status() -> Result<()> {
    let (settings, notes) = ar::load_settings();
    println!(
        "auto_reload: {}{} ({})",
        settings.mode.name(),
        if settings.mode == ar::Mode::Idle {
            format!(", after {} min without input", settings.idle_minutes)
        } else {
            String::new()
        },
        ar::settings_path().display()
    );
    for n in notes {
        println!("note: {n}");
    }
    let now = now_secs();
    match read_marker(&ar::marker_path()) {
        None => println!("waiting: nothing"),
        Some(m) => {
            println!(
                "waiting: NIRUX {} installed {}",
                if m.version.is_empty() {
                    "?"
                } else {
                    &m.version
                },
                ago(now.saturating_sub(m.written))
            );
            match decision(Trigger::Unlock) {
                None => println!("now: no display; the session reloads at its next unlock"),
                Some((Decision::Stale, _)) => {
                    println!("now: older than this session (it already runs the update)")
                }
                Some((Decision::Wait(why), _)) => println!("now: would wait ({why})"),
                Some((Decision::Run, _)) => println!("now: would reload at the next unlock"),
                Some((Decision::Nothing, _)) => {}
            }
        }
    }
    if ar::running_path().is_file() {
        println!("running: a reload is in progress");
    }
    if let Ok(text) = fs::read_to_string(ar::last_path()) {
        let get = |k: &str| {
            text.lines()
                .find_map(|l| l.strip_prefix(k).map(|v| v.trim().to_string()))
                .unwrap_or_default()
        };
        let at: u64 = get("at ").parse().unwrap_or(0);
        println!(
            "last: NIRUX {} {}: {}",
            get("version "),
            ago(now.saturating_sub(at)),
            get("result ")
        );
    }
    Ok(())
}

pub(crate) fn command(args: &[String]) -> Result<()> {
    const HELP: &str = "Usage: niructl auto-reload status | --trigger unlock|idle [--verbose]";
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        [] | ["status"] => status(),
        ["--apply"] => apply(),
        ["--trigger", t] | ["--trigger", t, "--verbose"] => {
            let t = Trigger::parse(t).ok_or(HELP)?;
            trigger(t, words.len() == 3);
            Ok(())
        }
        ["-h" | "--help" | "help"] => {
            println!("{HELP}");
            Ok(())
        }
        _ => Err(HELP.into()),
    }
}
