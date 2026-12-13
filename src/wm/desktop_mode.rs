//! The desktop mode engine inside the window manager (see
//! `src/desktop_mode.rs` for the rules and `niructl mode apply` for the
//! effects).
//!
//! Nothing here polls. The manager learns about studio and presenting from
//! PropertyNotify on the root, about a time limit from its own timer (the
//! event loop's next wake), and starts `niructl mode apply` only when
//! something changed. A busy helper is asked again when it has finished.

use super::*;
use crate::desktop_mode::{self as dm, Layers, Manual};

#[derive(Default)]
pub(crate) struct DeskModes {
    /// The manual choice (`niructl mode set`).
    pub(crate) manual: Option<Manual>,
    /// Studio and presenting as the root properties last said.
    pub(crate) studio_on: bool,
    pub(crate) studio_auto: bool,
    /// Studio has its record (`_NIRUWM_STUDIO_SAVED`); `studio off`
    /// removes it before it switches off.
    pub(crate) studio_saved: bool,
    /// The DAW that turned studio on, for `auto:<reason>`.
    pub(crate) studio_reason: String,
    pub(crate) presenting: bool,
    pub(crate) present_auto: bool,
    /// What the manager itself asked studio and presenting to become, so
    /// the change it caused is not taken for the user's.
    pub(crate) expect_studio: Option<bool>,
    pub(crate) expect_present: Option<bool>,
    /// `niructl mode apply` has to run (again).
    pub(crate) apply_pending: bool,
    pub(crate) loaded: bool,
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl Wm {
    fn root_text(&self, name: &str) -> Option<String> {
        let reply = self
            .c
            .get_property(false, self.root, self.atom(name), AtomEnum::ANY, 0, 4096)
            .ok()?
            .reply()
            .ok()?;
        (reply.type_ != x11rb::NONE).then(|| String::from_utf8_lossy(&reply.value).into_owned())
    }

    /// Studio and presenting as the root properties say.
    fn read_layers(&mut self) {
        let studio = self
            .root_text(nirux_ipc::prop::STUDIO.name)
            .is_some_and(|v| v.trim() == "on");
        let saved = self
            .root_text(nirux_ipc::prop::STUDIO_SAVED.name)
            .filter(|t| !t.trim().is_empty());
        let auto = studio
            && saved
                .as_deref()
                .is_some_and(|t| t.lines().any(|l| l.trim() == "auto=1"));
        self.desk.studio_saved = saved.is_some();
        if auto {
            if let Some(reason) = self.daw_reason() {
                self.desk.studio_reason = reason;
            }
        }
        let presenting =
            crate::present::parse_property(&self.values(self.root, crate::present::PROPERTY));
        let present_auto = presenting
            && crate::present::read(&std::env::var("DISPLAY").unwrap_or_default())
                .is_some_and(|s| s.pid.is_some());
        self.desk.studio_on = studio;
        self.desk.studio_auto = auto;
        self.desk.presenting = presenting;
        self.desk.present_auto = present_auto;
    }

    /// At start: the choice a manager before this one left on the root,
    /// or, on a new X server (after a reboot or a new login), the one kept
    /// in `~/.local/state/niruwm/desktop-mode`.
    pub(crate) fn desk_init(&mut self) {
        let on_root = self.root_text(dm::STATE);
        let from_file = on_root.is_none();
        let text = on_root.or_else(|| std::fs::read_to_string(dm::state_file()).ok());
        self.desk.manual = text.as_deref().and_then(Manual::parse);
        // A mode removed from the config meanwhile is the default.
        if let Some(m) = &self.desk.manual {
            if dm::find(&self.desk_catalog(), &m.name).is_none() {
                eprintln!("niruwm: desktop mode {} is not configured any more", m.name);
                self.desk.manual = None;
            }
        }
        // A choice whose time ran out while no manager was running.
        if self
            .desk
            .manual
            .as_ref()
            .is_some_and(|m| m.expired(unix_now()))
        {
            self.desk.manual = None;
            self.publish_desk_choice();
        }
        self.read_layers();
        self.desk.loaded = true;
        if let Some(m) = self.desk.manual.clone() {
            eprintln!("niruwm: desktop mode {} kept from before", m.name);
            if from_file {
                // A new X server: the mode's effects are not there yet.
                self.publish_desk_choice();
                if self.mode_uses_studio(&m.name) || m.name == "present" {
                    self.desk_enter(&m.name);
                }
                self.desk.apply_pending = true;
                self.desk_apply();
            }
        }
    }

    /// Every mode, as `[modes]` in the config defines them.
    pub(crate) fn desk_catalog(&self) -> Vec<dm::Mode> {
        dm::catalog(&self.cfg.modes)
    }

    /// Whether choosing NAME turns studio mode on.
    fn mode_uses_studio(&self, name: &str) -> bool {
        dm::find(&self.desk_catalog(), name).is_some_and(|m| m.def.studio == Some(true))
    }

    /// The open DAW, by its class: `reaper`.
    fn daw_reason(&self) -> Option<String> {
        self.studio_daws
            .iter()
            .find_map(|w| self.clients.iter().find(|c| c.win == *w))
            .and_then(|c| {
                c.class
                    .split('\0')
                    .find(|p| !p.is_empty())
                    .map(str::to_ascii_lowercase)
            })
    }

    pub(crate) fn desk_layers(&self) -> Layers {
        let reason = self
            .daw_reason()
            .or_else(|| Some(self.desk.studio_reason.clone()).filter(|r| !r.is_empty()))
            .unwrap_or_else(|| "daw".into());
        Layers {
            manual: self.desk.manual.as_ref().map(|m| m.name.clone()),
            studio_on: self.desk.studio_on,
            studio_auto: self.desk.studio_auto,
            studio_reason: reason,
            presenting: self.desk.presenting,
            present_auto: self.desk.present_auto,
        }
    }

    /// The `mode` object of `niructl subscribe`.
    pub(crate) fn desk_json(&self) -> serde_json::Value {
        let layers = self.desk_layers();
        let (active, source) = dm::resolve(&layers);
        let modes = self.desk_catalog();
        let mode = dm::find(&modes, &active);
        let until = if source == "manual" {
            self.desk
                .manual
                .as_ref()
                .filter(|m| m.name == active)
                .and_then(|m| m.until)
        } else {
            None
        };
        serde_json::json!({
            "event": "mode",
            "active": active,
            "source": source,
            "until": until,
            "label": mode.map(|m| m.label.clone()).unwrap_or_else(|| active.clone()),
            "bar": mode.map(|m| m.bar()).unwrap_or("full"),
            "available": dm::names(&modes),
            "layers": dm::active_layers(&layers),
        })
    }

    fn publish_desk_choice(&mut self) {
        let text = self
            .desk
            .manual
            .as_ref()
            .map(Manual::format)
            .unwrap_or_default();
        let utf8 = self.atom("UTF8_STRING");
        if let Err(e) = self.publish_root8(dm::STATE, utf8, text.as_bytes()) {
            eprintln!("niruwm: cannot publish the desktop mode: {e}");
        }
        // Kept across a reboot.
        let path = dm::state_file();
        let kept = if text.is_empty() {
            match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            }
        } else {
            path.parent()
                .map(std::fs::create_dir_all)
                .unwrap_or(Ok(()))
                .and_then(|()| {
                    let temp = path.with_extension("new");
                    std::fs::write(&temp, &text).and_then(|()| std::fs::rename(&temp, &path))
                })
        };
        if let Err(e) = kept {
            eprintln!(
                "niruwm: cannot keep the desktop mode in {}: {e}",
                path.display()
            );
        }
    }

    fn niructl(&mut self, key: &str, args: &[&str]) -> bool {
        let mut program = vec!["niructl".to_string()];
        program.extend(args.iter().map(|a| a.to_string()));
        self.spawn_helper(key, &program)
    }

    /// Leave the manual choice `name`: studio and presenting are turned off
    /// by their own commands; the rest is undone by `mode apply`.
    fn desk_exit(&mut self, name: &str) {
        let studio = self.mode_uses_studio(name);
        match name {
            _ if studio && self.desk.studio_on && !self.desk.studio_auto => {
                // A DAW still open keeps its studio mode.
                if self.studio_daws.is_empty() {
                    self.desk.expect_studio = Some(false);
                    self.niructl("desk-studio-off", &["studio", "off", "--quiet"]);
                }
            }
            "present" if self.desk.presenting && !self.desk.present_auto => {
                self.desk.expect_present = Some(false);
                self.niructl("desk-present-off", &["present", "off", "--quiet"]);
            }
            _ => {}
        }
    }

    fn desk_enter(&mut self, name: &str) {
        let studio = self.mode_uses_studio(name);
        match name {
            // Also makes an automatic studio mode stay when the DAW closes.
            _ if studio => {
                self.desk.expect_studio = Some(true);
                self.niructl("desk-studio-on", &["studio", "on", "--quiet"]);
            }
            "present" if !self.desk.presenting => {
                self.desk.expect_present = Some(true);
                self.niructl("desk-present-on", &["present", "on", "--quiet"]);
            }
            "meeting" => self.meeting_check(),
            _ => {}
        }
    }

    /// Meeting mode: NIRUIO's doctor looks at the microphone and camera and
    /// says what it found. Without NIRUIO nothing is said.
    fn meeting_check(&mut self) {
        if !super::keys::which("niruio") {
            return;
        }
        let script = "out=$(niruio doctor --brief 2>/dev/null | grep -Ei 'input|microphone|camera|video' | head -n 4); \
            if [ -n \"$out\" ]; then notify-send -a NIRUWM 'Meeting check' \"$out\"; \
            else notify-send -a NIRUWM 'Meeting check' 'Microphone and camera look ready'; fi";
        self.spawn_helper("desk-meeting", &["sh".into(), "-c".into(), script.into()]);
    }

    /// `niructl mode set NAME [--minutes N]` and `mode default` (aliases
    /// `normal`, `clear`).
    pub(crate) fn desktop_mode_request(&mut self, name: &str, minutes: Option<u32>) {
        if !self.desk.loaded {
            self.desk_init();
        }
        let modes = self.desk_catalog();
        let Some(mode) = dm::find(&modes, name) else {
            eprintln!(
                "niruwm: no desktop mode {name:?}; the modes are {}",
                dm::names(&modes).join(", ")
            );
            return;
        };
        let name = mode.name.as_str();
        // The mode's own default time limit.
        let minutes = minutes.or(mode.def.minutes.filter(|m| *m > 0));
        let until = minutes.map(|m| unix_now() + u64::from(m) * 60);
        let previous = self.desk.manual.as_ref().map(|m| m.name.clone());
        if previous.as_deref() == Some(name) {
            // The same mode again: a new time limit, nothing to undo.
            if let Some(m) = self.desk.manual.as_mut() {
                m.until = until;
            }
            if self.mode_uses_studio(name) && self.desk.studio_auto {
                self.desk_enter(name);
            }
        } else {
            if let Some(p) = &previous {
                self.desk_exit(p);
            }
            if name == dm::DEFAULT {
                self.desk.manual = None;
            } else {
                self.desk_enter(name);
                self.desk.manual = Some(Manual {
                    name: name.to_string(),
                    until,
                    since: unix_now(),
                    by_hand: false,
                });
            }
        }
        eprintln!(
            "niruwm: desktop mode {name}{}",
            minutes.map(|m| format!(" for {m} min")).unwrap_or_default()
        );
        self.publish_desk_choice();
        self.desk.apply_pending = true;
        self.desk_apply();
    }

    /// Studio or presenting changed on the root.
    pub(crate) fn desk_observe(&mut self) -> Result<()> {
        if !self.desk.loaded {
            self.desk_init();
            return Ok(());
        }
        let before = (self.desk.studio_on, self.desk.presenting);
        let was_auto = self.desk.studio_auto;
        self.read_layers();
        let now = (self.desk.studio_on, self.desk.presenting);
        let manual = self.desk.manual.as_ref().map(|m| m.name.clone());
        let manual_studio = manual.as_deref().is_some_and(|m| self.mode_uses_studio(m));
        // Studio.
        if now.0 != before.0 {
            let expected = self.desk.expect_studio.take() == Some(now.0);
            if now.0 && !self.desk.studio_auto && !expected && !manual_studio {
                // `niructl studio on` by hand: that is the choice now.
                if let Some(p) = &manual {
                    self.desk_exit(p);
                }
                self.desk.manual = Some(Manual {
                    name: "studio".into(),
                    until: None,
                    since: unix_now(),
                    by_hand: true,
                });
                self.publish_desk_choice();
            } else if !now.0 && manual_studio {
                self.desk.manual = None;
                self.publish_desk_choice();
            }
        } else if was_auto
            && !self.desk.studio_auto
            && self.desk.studio_on
            && self.desk.studio_saved
        {
            // Asked for by hand while a DAW had it on: it is the choice.
            if !manual_studio && self.desk.expect_studio.take() != Some(true) {
                if let Some(p) = &manual {
                    self.desk_exit(p);
                }
                self.desk.manual = Some(Manual {
                    name: "studio".into(),
                    until: None,
                    since: unix_now(),
                    by_hand: true,
                });
                self.publish_desk_choice();
            }
        }
        // Presenting.
        if now.1 != before.1 {
            let expected = self.desk.expect_present.take() == Some(now.1);
            let manual = self.desk.manual.as_ref().map(|m| m.name.clone());
            if now.1 && !self.desk.present_auto && !expected && manual.as_deref() != Some("present")
            {
                if let Some(p) = &manual {
                    self.desk_exit(p);
                }
                self.desk.manual = Some(Manual {
                    name: "present".into(),
                    until: None,
                    since: unix_now(),
                    by_hand: true,
                });
                self.publish_desk_choice();
            } else if !now.1 && manual.as_deref() == Some("present") {
                self.desk.manual = None;
                self.publish_desk_choice();
            }
        }
        if now != before {
            self.desk.apply_pending = true;
            self.desk_apply();
        }
        // The subscribe stream reports the mode from the state property.
        self.publish_state();
        Ok(())
    }

    /// Start `niructl mode apply` when it has to run and is not running.
    fn desk_apply(&mut self) {
        if !self.desk.apply_pending {
            return;
        }
        if self.niructl("desk-apply", &["mode", "apply", "--quiet"]) {
            self.desk.apply_pending = false;
        }
    }

    /// From the event loop: the end of a timed mode, and an apply that had
    /// to wait for the one before it.
    pub(crate) fn desk_tick(&mut self) -> Result<()> {
        if !self.desk.loaded {
            return Ok(());
        }
        if self
            .desk
            .manual
            .as_ref()
            .and_then(|m| m.until)
            .is_some_and(|u| u <= unix_now())
        {
            eprintln!("niruwm: the desktop mode's time is up");
            self.desktop_mode_request(dm::DEFAULT, None);
            self.publish_state();
            let _ = self.c.flush();
        }
        self.desk_apply();
        Ok(())
    }

    pub(crate) fn desk_next_due(&self) -> Option<std::time::Instant> {
        let until = self.desk.manual.as_ref()?.until?;
        let left = until.saturating_sub(unix_now());
        Some(std::time::Instant::now() + std::time::Duration::from_secs(left))
    }
}
