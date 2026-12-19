//! A look at the screens after they wake from DPMS off or from sleep.
//!
//! A screen behind a dock (DisplayPort MST, outputs named like `DP-1-1`) can
//! stay black after `dpms force on` although X says "Monitor is On": the
//! link or the sink did not come back. Unplugging the screen's power fixed
//! it; re-setting that one screen's CRTC (off and on with the same mode,
//! position and rotation) does the same from software, and it is also the
//! kernel's documented answer to a connector whose `link-status` is Bad.
//!
//! The window manager hears every DPMS change through the DPMS 1.2
//! `InfoNotify` event (also the wake X does by itself on input), and a resume
//! from sleep through its session clock. [`SETTLE`] later it reads, for each
//! screen X shows: RandR's `link-status` and, through the RandR
//! `CONNECTOR_ID`, the kernel connector in `/sys/class/drm` (status,
//! enabled, dpms, EDID). One line per screen goes to the session log. Only a
//! screen the check finds asleep is re-set (or, with `display_wake_check = "mst"`,
//! every MST screen), at most once per wake; a second look [`SETTLE`] after
//! that only reports. A normal screen that woke is never touched, so it does
//! not flicker.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::config::WakeCheck;

/// How long after the wake the screens are looked at: link training and an
/// MST hub's sideband messages are done by then, a hotplug the wake caused
/// has reached X, and the user has barely moved the mouse.
pub(crate) const SETTLE: Duration = Duration::from_secs(3);

/// The kernel's DRM connectors.
pub(crate) const DRM_SYSFS: &str = "/sys/class/drm";

/// `NIRUWM_WAKE_TEST=1` (tests/x11.rs only): a wake is assumed 200 ms after
/// the start and every screen reads as `link-status` Bad, so a server
/// without DPMS (Xvfb) runs the whole check and the re-set.
pub(crate) fn wake_test() -> bool {
    static TEST: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TEST.get_or_init(|| std::env::var_os("NIRUWM_WAKE_TEST").is_some_and(|v| v == "1"))
}

/// RandR's `link-status` output property.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Link {
    Good,
    Bad,
    /// No such property (not a KMS driver, or an old kernel).
    Unknown,
}

/// One kernel connector, from `/sys/class/drm/cardN-NAME/`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Kernel {
    /// The directory name, for example `card0-DP-5`.
    pub(crate) dir: String,
    pub(crate) connector_id: u32,
    /// `status` is `connected`.
    pub(crate) connected: bool,
    /// `enabled` is `enabled`: an encoder (a CRTC) drives the connector.
    pub(crate) enabled: bool,
    /// `dpms` is `On`.
    pub(crate) dpms_on: bool,
    /// Bytes in `edid`; 0 when the sink did not answer the last probe.
    pub(crate) edid_bytes: usize,
}

/// A screen X drives (it has a CRTC), as the check sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Screen {
    /// The RandR output name, for example `DP-1-1`.
    pub(crate) name: String,
    pub(crate) link: Link,
    /// The kernel connector named by RandR's `CONNECTOR_ID`, when the driver
    /// has that property and sysfs has the connector.
    pub(crate) kernel: Option<Kernel>,
}

/// Every kernel connector under `root` (normally [`DRM_SYSFS`]) that has a
/// `connector_id` file. Unreadable entries are skipped: the check then
/// knows less, and does less.
pub(crate) fn kernel_connectors(root: &Path) -> Vec<Kernel> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let read = |dir: &Path, file: &str| {
        fs::read_to_string(dir.join(file))
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        // `card0-DP-5`, not `card0`, `renderD128` or `version`.
        if !name.starts_with("card") || !name.contains('-') {
            continue;
        }
        let dir = entry.path();
        let Ok(connector_id) = read(&dir, "connector_id").parse::<u32>() else {
            continue;
        };
        out.push(Kernel {
            connector_id,
            connected: read(&dir, "status") == "connected",
            enabled: read(&dir, "enabled") == "enabled",
            dpms_on: read(&dir, "dpms") == "On",
            edid_bytes: fs::read(dir.join("edid")).map_or(0, |b| b.len()),
            dir: name,
        });
    }
    out.sort_by(|a, b| a.dir.cmp(&b.dir));
    out
}

/// Why a screen counts as not awake, or `None` when it woke.
///
/// Only signals that are wrong for a screen X drives count: a Bad link, or a
/// kernel connector that is disconnected, has no encoder, is not DPMS On or
/// has no EDID. Missing information (no property, no sysfs) counts as awake.
pub(crate) fn asleep(s: &Screen) -> Option<&'static str> {
    if s.link == Link::Bad {
        return Some("link-status is Bad");
    }
    let k = s.kernel.as_ref()?;
    if !k.connected {
        Some("the kernel reports it disconnected")
    } else if !k.enabled {
        Some("the kernel connector has no encoder")
    } else if !k.dpms_on {
        Some("the kernel connector is not DPMS On")
    } else if k.edid_bytes == 0 {
        Some("the kernel has no EDID for it")
    } else {
        None
    }
}

/// A DisplayPort MST output as the modesetting driver names it: `DP-1-1`,
/// `DP-1-2` (a port behind connector DP-1), unlike `DP-1` or `eDP-1`.
pub(crate) fn is_mst(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("DP-") else {
        return false;
    };
    let parts: Vec<&str> = rest.split('-').collect();
    parts.len() >= 2
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether to re-set this screen after a wake, and why.
pub(crate) fn retrain_reason(mode: WakeCheck, s: &Screen) -> Option<&'static str> {
    match mode {
        WakeCheck::Off => None,
        WakeCheck::On => asleep(s),
        WakeCheck::Mst => {
            asleep(s).or_else(|| is_mst(&s.name).then_some("display_wake_check = \"mst\""))
        }
    }
}

/// One session log line about a screen.
pub(crate) fn describe(s: &Screen) -> String {
    let link = match s.link {
        Link::Good => "Good",
        Link::Bad => "Bad",
        Link::Unknown => "unknown",
    };
    match &s.kernel {
        Some(k) => format!(
            "{} ({}): {}, {}, dpms {}, EDID {} bytes, link-status {link}",
            s.name,
            k.dir,
            if k.connected {
                "connected"
            } else {
                "disconnected"
            },
            if k.enabled { "enabled" } else { "disabled" },
            if k.dpms_on { "On" } else { "Off" },
            k.edid_bytes,
        ),
        None => format!("{}: no kernel connector found, link-status {link}", s.name),
    }
}

/// What is due now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    /// The look after a wake; it may re-set screens.
    Check,
    /// The look after a re-set; it only reports.
    Verify,
}

/// The wake bookkeeping: the last DPMS level and the next look.
#[derive(Debug)]
pub(crate) struct WakeWatch {
    /// The last DPMS level X announced was On (or DPMS is disabled).
    on: bool,
    pending: Option<(Instant, Phase)>,
}

impl Default for WakeWatch {
    fn default() -> Self {
        Self {
            on: true,
            pending: None,
        }
    }
}

impl WakeWatch {
    /// X announced a DPMS level. A change from off (or standby, suspend) to
    /// on is a wake and schedules a look; going off cancels a look still
    /// waiting. Returns true for a wake.
    pub(crate) fn dpms(&mut self, on: bool, now: Instant) -> bool {
        let wake = on && !self.on;
        self.on = on;
        if wake {
            self.pending = Some((now + SETTLE, Phase::Check));
        } else if !on {
            self.pending = None;
        }
        wake
    }

    /// The machine resumed from sleep: the screens woke as well, whatever
    /// X's DPMS level says. Nothing is scheduled while the display is off.
    pub(crate) fn resumed(&mut self, now: Instant) {
        if self.on {
            self.pending = Some((now + SETTLE, Phase::Check));
        }
    }

    pub(crate) fn next_due(&self) -> Option<Instant> {
        self.pending.map(|(at, _)| at)
    }

    /// The phase that is due, taken: it runs once.
    pub(crate) fn take_due(&mut self, now: Instant) -> Option<Phase> {
        match self.pending {
            Some((at, phase)) if at <= now => {
                self.pending = None;
                Some(phase)
            }
            _ => None,
        }
    }

    /// Screens were re-set: look again once, only to report.
    pub(crate) fn retrained(&mut self, now: Instant) {
        self.pending = Some((now + SETTLE, Phase::Verify));
    }
}

/// The parts of the X side the check needs for one screen.
struct Driven {
    screen: Screen,
    crtc: x11rb::protocol::randr::Crtc,
}

impl super::Wm {
    /// Ask X for DPMS `InfoNotify` events (DPMS 1.2, X.Org 21.1 and later).
    /// Without them a wake is only noticed after sleep.
    pub(crate) fn watch_dpms(&mut self) {
        use x11rb::protocol::dpms::{ConnectionExt as _, EventMask};
        let version = self
            .c
            .dpms_get_version(1, 2)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|v| (v.server_major_version, v.server_minor_version));
        let selected = version.is_some_and(|v| v >= (1, 2))
            && self
                .c
                .dpms_select_input(EventMask::INFO_NOTIFY)
                .ok()
                .and_then(|c| c.check().ok())
                .is_some();
        // A manager started while the display is off (a restart in place
        // during the lock) must still see the coming wake as one.
        if let Some(info) = self.c.dpms_info().ok().and_then(|c| c.reply().ok()) {
            let on = !info.state || info.power_level == x11rb::protocol::dpms::DPMSMode::ON;
            self.display_wake.dpms(on, Instant::now());
        }
        if wake_test() {
            self.display_wake.pending =
                Some((Instant::now() + Duration::from_millis(200), Phase::Check));
        }
        if !selected && self.cfg.idle.display_wake_check != WakeCheck::Off {
            eprintln!(
                "niruwm: display wake: no DPMS 1.2 events from this X server; the screens are looked at after sleep only"
            );
        }
    }

    /// `InfoNotify`: the DPMS level changed (a forced level, or X's own wake
    /// on input after a DPMS timeout). DPMS disabled counts as on.
    pub(crate) fn dpms_notify(&mut self, e: &x11rb::protocol::dpms::InfoNotifyEvent) {
        let on = !e.state || e.power_level == x11rb::protocol::dpms::DPMSMode::ON;
        self.display_wake.dpms(on, Instant::now());
    }

    /// Once a tick: the look after a wake, when it is due.
    pub(crate) fn display_wake_tick(&mut self) {
        let Some(phase) = self.display_wake.take_due(Instant::now()) else {
            return;
        };
        let mode = self.cfg.idle.display_wake_check;
        if mode == WakeCheck::Off {
            return;
        }
        let kernel = kernel_connectors(Path::new(DRM_SYSFS));
        let mut driven = self.driven_screens(&kernel);
        if wake_test() && phase == Phase::Check {
            for d in &mut driven {
                d.screen.link = Link::Bad;
            }
        }
        let mut retrained = false;
        for d in &driven {
            let line = describe(&d.screen);
            if phase == Phase::Verify {
                match asleep(&d.screen) {
                    Some(why) => eprintln!(
                        "niruwm: display wake: after the re-set {line}: still not awake ({why}); power the screen off and on"
                    ),
                    None => eprintln!("niruwm: display wake: after the re-set {line}"),
                }
                continue;
            }
            let Some(why) = retrain_reason(mode, &d.screen) else {
                eprintln!("niruwm: display wake: {line}");
                continue;
            };
            eprintln!("niruwm: display wake: {line}: re-setting it once ({why})");
            match self.reset_crtc(d.crtc) {
                Ok(()) => retrained = true,
                Err(e) => eprintln!(
                    "niruwm: display wake: could not re-set {}: {e}",
                    d.screen.name
                ),
            }
        }
        if retrained {
            crate::events_log::record("display-wake", "retrain");
            self.display_wake.retrained(Instant::now());
        }
    }

    /// Every output X drives (connected, with a CRTC), with its
    /// `link-status` and the kernel connector its `CONNECTOR_ID` names.
    fn driven_screens(&self, kernel: &[Kernel]) -> Vec<Driven> {
        use x11rb::protocol::randr::{Connection as RrConnection, ConnectionExt as _};
        use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};
        let Some(res) = self
            .c
            .randr_get_screen_resources_current(self.root)
            .ok()
            .and_then(|c| c.reply().ok())
        else {
            return Vec::new();
        };
        let link_atom = self.atom("link-status");
        let id_atom = self.atom("CONNECTOR_ID");
        let first32 = |output, property| -> Option<(u32, u32)> {
            let r = self
                .c
                .randr_get_output_property(output, property, AtomEnum::ANY, 0, 1, false, false)
                .ok()?
                .reply()
                .ok()?;
            if r.format != 32 || r.data.len() < 4 {
                return None;
            }
            let value = u32::from_ne_bytes(r.data[..4].try_into().ok()?);
            Some((r.type_, value))
        };
        let mut out = Vec::new();
        for &output in &res.outputs {
            let Some(info) = self
                .c
                .randr_get_output_info(output, res.config_timestamp)
                .ok()
                .and_then(|c| c.reply().ok())
            else {
                continue;
            };
            if info.crtc == 0 || info.connection != RrConnection::CONNECTED {
                continue;
            }
            let link = match first32(output, link_atom) {
                Some((ty, value)) if ty == u32::from(AtomEnum::ATOM) => self
                    .c
                    .get_atom_name(value)
                    .ok()
                    .and_then(|c| c.reply().ok())
                    .map_or(Link::Unknown, |n| match n.name.as_slice() {
                        b"Bad" => Link::Bad,
                        b"Good" => Link::Good,
                        _ => Link::Unknown,
                    }),
                _ => Link::Unknown,
            };
            let kernel = first32(output, id_atom)
                .and_then(|(_, id)| kernel.iter().find(|k| k.connector_id == id).cloned());
            out.push(Driven {
                screen: Screen {
                    name: String::from_utf8_lossy(&info.name).into_owned(),
                    link,
                    kernel,
                },
                crtc: info.crtc,
            });
        }
        out
    }

    /// Turn one CRTC off and on again with the same mode, position,
    /// rotation and outputs: a full modeset of that screen (link training,
    /// MST payload, sink power), as unplugging it would cause. The server
    /// is grabbed between the two, so no client sees the screen missing.
    fn reset_crtc(&self, crtc: x11rb::protocol::randr::Crtc) -> Result<(), String> {
        use x11rb::protocol::randr::{ConnectionExt as _, SetConfig};
        use x11rb::protocol::xproto::ConnectionExt as _;
        let res = self
            .c
            .randr_get_screen_resources_current(self.root)
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|e| e.to_string())?;
        let info = self
            .c
            .randr_get_crtc_info(crtc, res.config_timestamp)
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|e| e.to_string())?;
        if info.mode == 0 || info.outputs.is_empty() {
            return Err("the CRTC is not on".into());
        }
        self.c.grab_server().map_err(|e| e.to_string())?;
        let result = (|| -> Result<(), String> {
            let off = self
                .c
                .randr_set_crtc_config(
                    crtc,
                    x11rb::CURRENT_TIME,
                    res.config_timestamp,
                    info.x,
                    info.y,
                    0,
                    info.rotation,
                    &[],
                )
                .map_err(|e| e.to_string())?
                .reply()
                .map_err(|e| e.to_string())?;
            if off.status != SetConfig::SUCCESS {
                return Err(format!("turning it off: {:?}", off.status));
            }
            // Turning it on again is tried twice: a screen left dark by
            // the fix would be worse than the fault.
            let mut last = String::new();
            for _ in 0..2 {
                let on = self
                    .c
                    .randr_set_crtc_config(
                        crtc,
                        x11rb::CURRENT_TIME,
                        res.config_timestamp,
                        info.x,
                        info.y,
                        info.mode,
                        info.rotation,
                        &info.outputs,
                    )
                    .map_err(|e| e.to_string())
                    .and_then(|c| c.reply().map_err(|e| e.to_string()));
                match on {
                    Ok(r) if r.status == SetConfig::SUCCESS => return Ok(()),
                    Ok(r) => last = format!("{:?}", r.status),
                    Err(e) => last = e,
                }
            }
            Err(format!("turning it on again: {last}"))
        })();
        let _ = self.c.ungrab_server();
        let _ = x11rb::connection::Connection::flush(&self.c);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kernel() -> Kernel {
        Kernel {
            dir: "card0-DP-5".into(),
            connector_id: 316,
            connected: true,
            enabled: true,
            dpms_on: true,
            edid_bytes: 256,
        }
    }

    fn screen(name: &str, link: Link, kernel: Option<Kernel>) -> Screen {
        Screen {
            name: name.into(),
            link,
            kernel,
        }
    }

    #[test]
    fn a_screen_that_woke_is_left_alone() {
        let s = screen("DP-1-1", Link::Good, Some(kernel()));
        assert_eq!(asleep(&s), None);
        assert_eq!(retrain_reason(WakeCheck::On, &s), None);
        // Without any information nothing is done either.
        let bare = screen("HDMI-1", Link::Unknown, None);
        assert_eq!(retrain_reason(WakeCheck::On, &bare), None);
        assert_eq!(retrain_reason(WakeCheck::Mst, &bare), None);
    }

    #[test]
    fn a_bad_link_or_a_kernel_connector_that_did_not_wake_is_re_set() {
        let bad = screen("DP-1-1", Link::Bad, Some(kernel()));
        assert_eq!(asleep(&bad), Some("link-status is Bad"));
        let bad_no_sysfs = screen("DisplayPort-0", Link::Bad, None);
        assert!(retrain_reason(WakeCheck::On, &bad_no_sysfs).is_some());
        for (k, why) in [
            (
                Kernel {
                    connected: false,
                    ..kernel()
                },
                "disconnected",
            ),
            (
                Kernel {
                    enabled: false,
                    ..kernel()
                },
                "encoder",
            ),
            (
                Kernel {
                    dpms_on: false,
                    ..kernel()
                },
                "DPMS",
            ),
            (
                Kernel {
                    edid_bytes: 0,
                    ..kernel()
                },
                "EDID",
            ),
        ] {
            let s = screen("DP-1-1", Link::Good, Some(k));
            let reason = retrain_reason(WakeCheck::On, &s).expect("asleep");
            assert!(reason.contains(why), "{reason}");
        }
    }

    #[test]
    fn off_never_re_sets_and_mst_re_sets_only_mst_screens() {
        let bad = screen("DP-1-1", Link::Bad, None);
        assert_eq!(retrain_reason(WakeCheck::Off, &bad), None);
        let fine_mst = screen("DP-1-1", Link::Good, Some(kernel()));
        assert!(retrain_reason(WakeCheck::Mst, &fine_mst).is_some());
        for name in ["DP-1", "eDP-1", "HDMI-1", "DisplayPort-0"] {
            let fine = screen(name, Link::Good, Some(kernel()));
            assert_eq!(retrain_reason(WakeCheck::Mst, &fine), None, "{name}");
        }
    }

    #[test]
    fn mst_names() {
        assert!(is_mst("DP-1-1"));
        assert!(is_mst("DP-3-2"));
        assert!(is_mst("DP-1-1-8"));
        assert!(!is_mst("DP-1"));
        assert!(!is_mst("eDP-1"));
        assert!(!is_mst("eDP-1-1"));
        assert!(!is_mst("DP-1-"));
        assert!(!is_mst("DisplayPort-1-1"));
        assert!(!is_mst("HDMI-1"));
    }

    #[test]
    fn one_look_per_wake_and_only_after_a_real_wake() {
        let t0 = Instant::now();
        let mut w = WakeWatch::default();
        // On while on (a repeated notify, DPMS enabled again) is no wake.
        assert!(!w.dpms(true, t0));
        assert_eq!(w.next_due(), None);
        // Off, then on: one look SETTLE later.
        assert!(!w.dpms(false, t0));
        assert!(w.dpms(true, t0));
        assert_eq!(w.next_due(), Some(t0 + SETTLE));
        assert_eq!(w.take_due(t0), None, "not yet");
        assert_eq!(w.take_due(t0 + SETTLE), Some(Phase::Check));
        assert_eq!(w.take_due(t0 + SETTLE), None, "taken once");
        // After a re-set only a report follows, and nothing after that.
        w.retrained(t0 + SETTLE);
        assert_eq!(w.take_due(t0 + SETTLE * 2), Some(Phase::Verify));
        assert_eq!(w.next_due(), None);
    }

    #[test]
    fn going_off_again_cancels_the_look() {
        let t0 = Instant::now();
        let mut w = WakeWatch::default();
        w.dpms(false, t0);
        w.dpms(true, t0);
        w.dpms(false, t0 + Duration::from_secs(1));
        assert_eq!(w.next_due(), None);
        // A resume while the display is off waits for the DPMS wake.
        w.resumed(t0);
        assert_eq!(w.next_due(), None);
        w.dpms(true, t0);
        assert_eq!(w.take_due(t0 + SETTLE), Some(Phase::Check));
        // A resume with the display on looks as well.
        w.resumed(t0);
        assert_eq!(w.take_due(t0 + SETTLE), Some(Phase::Check));
    }

    #[test]
    fn reads_a_fake_sysfs_tree() {
        let root = std::env::temp_dir().join(format!(
            "niruwm-wake-sysfs-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&root);
        let conn = |name: &str, id: &str, status: &str, enabled: &str, dpms: &str, edid: usize| {
            let d = root.join(name);
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("connector_id"), format!("{id}\n")).unwrap();
            fs::write(d.join("status"), format!("{status}\n")).unwrap();
            fs::write(d.join("enabled"), format!("{enabled}\n")).unwrap();
            fs::write(d.join("dpms"), format!("{dpms}\n")).unwrap();
            fs::write(d.join("edid"), vec![0u8; edid]).unwrap();
        };
        // void3 as it was read: the dock's MST screen woke, the lid panel is
        // connected but not driven.
        conn("card0-DP-5", "316", "connected", "enabled", "On", 256);
        conn("card0-eDP-1", "262", "connected", "disabled", "Off", 128);
        conn("card0-DP-6", "320", "disconnected", "disabled", "Off", 0);
        // Not connectors.
        fs::create_dir_all(root.join("card0")).unwrap();
        fs::create_dir_all(root.join("renderD128")).unwrap();
        fs::write(root.join("version"), "drm 1.1.0\n").unwrap();
        // A connector without connector_id (an old kernel) is skipped.
        fs::create_dir_all(root.join("card0-HDMI-A-1")).unwrap();

        let found = kernel_connectors(&root);
        let dirs: Vec<&str> = found.iter().map(|k| k.dir.as_str()).collect();
        assert_eq!(dirs, ["card0-DP-5", "card0-DP-6", "card0-eDP-1"]);
        let dock = found.iter().find(|k| k.connector_id == 316).unwrap();
        assert_eq!(dock, &kernel());
        let s = screen("DP-1-1", Link::Good, Some(dock.clone()));
        assert_eq!(asleep(&s), None);
        assert_eq!(
            describe(&s),
            "DP-1-1 (card0-DP-5): connected, enabled, dpms On, EDID 256 bytes, link-status Good"
        );

        // The same screen stuck after the wake: the kernel left it off.
        conn("card0-DP-5", "316", "connected", "enabled", "Off", 256);
        let stuck = kernel_connectors(&root)
            .into_iter()
            .find(|k| k.connector_id == 316)
            .unwrap();
        let s = screen("DP-1-1", Link::Good, Some(stuck));
        assert_eq!(
            retrain_reason(WakeCheck::On, &s),
            Some("the kernel connector is not DPMS On")
        );
        assert!(kernel_connectors(&root.join("missing")).is_empty());
        fs::remove_dir_all(&root).unwrap();
    }
}
