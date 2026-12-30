#[macro_use]
mod stdout;
mod auto_meeting;
mod auto_reload;
mod bindings;
#[allow(dead_code)] // the catalogue is consumed by other binaries
mod config;
#[allow(dead_code)] // the effects are applied by niructl
mod desktop_mode;
mod doctor;
mod events_log;
mod keyboard;
mod kvm;
mod layout;
mod logcap;
mod monitor;
#[allow(dead_code)] // the present command itself runs in niructl
mod present;
mod replay;
mod session_state;
mod wallpaper;
mod wm;
use config::{Config, Theme};
use wm::Wm;
fn main() {
    let arg = std::env::args().nth(1).unwrap_or_default();
    if arg == "--version" {
        println!("NIRUWM {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if arg == "--reset-config" {
        match config::reset_to_example() {
            Ok((path, backup)) => {
                if let Some(backup) = backup {
                    println!("Backup: {}", backup.display());
                }
                println!(
                    "Reset {}. Log out/in or run: niructl reload",
                    path.display()
                );
                return;
            }
            Err(e) => {
                eprintln!("niruwm: {e}");
                std::process::exit(1)
            }
        }
    }
    if arg == "--check-config" {
        match Config::load().and_then(|c| Theme::load(&c.theme).map(|t| (c, t))) {
            Ok((c, t)) => {
                for w in c.warnings() {
                    eprintln!("niruwm: warning: {w}");
                }
                println!("Configuration OK · {}", t.name);
                return;
            }
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1)
            }
        }
    }
    if arg == "--replay" {
        let Some(path) = std::env::args().nth(2) else {
            eprintln!("Usage: niruwm --replay FILE");
            std::process::exit(2)
        };
        let script = match std::fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("niruwm: {path}: {e}");
                std::process::exit(1)
            }
        };
        match replay::run(&script) {
            Ok(0) => {
                println!("replay: all steps passed");
                return;
            }
            Ok(n) => {
                eprintln!("replay: {n} step(s) failed");
                std::process::exit(1)
            }
            Err(e) => {
                eprintln!("niruwm: {e}");
                std::process::exit(1)
            }
        }
    }
    if arg == "--dump-config" {
        match config::dump() {
            Ok(text) => print!("{text}"),
            Err(e) => {
                eprintln!("niruwm: {e}");
                std::process::exit(1)
            }
        }
        return;
    }
    if arg == "--doctor" {
        if let Err(e) = doctor::run() {
            eprintln!("niruwm: {e}");
            std::process::exit(1)
        }
        return;
    }
    if !arg.is_empty() {
        eprintln!("Usage: niruwm [--version|--check-config|--reset-config|--doctor|--dump-config|--replay FILE]");
        std::process::exit(2)
    }
    let outcome = Wm::new().and_then(|mut w| {
        w.run()?;
        Ok(w.restart_requested)
    });
    match outcome {
        // `niructl restart-wm`: the bars are stopped (the manager was dropped)
        // and niruwm-session runs the installed binary again.
        Ok(true) => std::process::exit(wm::RESTART_STATUS),
        Ok(false) => crate::events_log::record("wm", "stop"),
        Err(e) => {
            // A session that ends without a word is the worst possible outcome:
            // the bar appears for a moment and the screen goes black. Say what
            // failed, on stderr and in the session log, before leaving.
            eprintln!("niruwm: the session ended: {e}");
            std::process::exit(1)
        }
    }
}
