//! A small append-only record of session events for the NIRUX weekly report
//! (`nirux report week`): `$XDG_STATE_HOME/nirux/events.log`, one line per
//! event, `UNIX-SECONDS KIND [VALUE]`:
//!
//! - `wm start:BOOT-SECONDS` (a fresh session; the value is the boot time,
//!   so the report can tell the time from boot to the desktop),
//!   `wm restart` (`niructl restart-wm`), `wm crash` (started again after a
//!   crash), `wm stop` (the session ended);
//! - `bar crash` (the bar exited and was started again);
//! - `mode NAME` (the desktop mode now in effect; `default` when none);
//! - `slept SECONDS` (the machine woke after sleeping this long).
//!
//! Only numbers and mode names: never window titles or file names. Writes
//! happen on these events only (a handful a day). The file is kept small: past
//! 128 KiB the oldest half is dropped. Failures are ignored; the report is
//! a convenience and must never disturb the session.

use std::io::Write;
use std::path::PathBuf;

const MAX_BYTES: u64 = 128 * 1024;

fn path() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/state")
        });
    base.join("nirux/events.log")
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The boot time in unix seconds (`btime` in /proc/stat).
pub(crate) fn boot_time() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/stat").ok()?;
    text.lines()
        .find_map(|l| l.strip_prefix("btime "))
        .and_then(|v| v.trim().parse().ok())
}

/// The text of one line (without the newline). Spaces and control
/// characters in VALUE become `_`, so a line always has at most 4 fields.
pub(crate) fn line(at: u64, kind: &str, value: &str) -> String {
    let clean: String = value
        .chars()
        .map(|c| {
            if c.is_whitespace() || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    if clean.is_empty() {
        format!("{at} {kind}")
    } else {
        format!("{at} {kind} {clean}")
    }
}

/// Append an event; errors are ignored.
pub(crate) fn record(kind: &str, value: &str) {
    let path = path();
    let _ = append(&path, &line(now(), kind, value));
}

fn append(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_BYTES) {
        let old = std::fs::read_to_string(path).unwrap_or_default();
        let lines: Vec<&str> = old.lines().collect();
        let keep = lines[lines.len() / 2..].join("\n");
        let temp = path.with_extension("log.new");
        std::fs::write(&temp, format!("{keep}\n"))?;
        std::fs::rename(&temp, path)?;
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    writeln!(f, "{text}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_have_no_spaces_in_the_value() {
        assert_eq!(line(10, "mode", "focus"), "10 mode focus");
        assert_eq!(line(10, "wm", "a b\nc"), "10 wm a_b_c");
        assert_eq!(line(10, "bar", ""), "10 bar");
    }

    #[test]
    fn the_file_stays_small() {
        let dir = std::env::temp_dir().join(format!("niruwm-events-{}", std::process::id()));
        let file = dir.join("nirux/events.log");
        for i in 0..6000 {
            append(&file, &line(i, "mode", "meeting")).unwrap();
        }
        let len = std::fs::metadata(&file).unwrap().len();
        assert!(len <= MAX_BYTES + 64, "{len}");
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.ends_with("5999 mode meeting\n"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn boot_time_is_in_the_past() {
        if let Some(b) = boot_time() {
            assert!(b > 1_000_000_000 && b <= now());
        }
    }
}
