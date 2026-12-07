//! Binding modes, chords and the mark prompt (NIRUWM 0.41).
//!
//! A binding mode swaps the grabbed keys: `mode resize` grabs the keys of
//! `[[keys]] mode = "resize"` and nothing else, plus Escape and Return to
//! leave when the mode does not bind them itself. Keys a mode does not grab
//! go to the focused window, as in i3.
//!
//! A chord (`keys = "super+x t"`) grabs its first key like any binding.
//! Pressing it takes the whole keyboard for the next key, at most
//! `CHORD_TIMEOUT`; any key that continues no chord ends it. The mark
//! prompt (`mark_set` without a letter) reads one key the same way.
//!
//! The keyboard grab is the only state that could trap the user, so it is
//! released on every path: the timeout, a non-matching key, a lock screen
//! asking for the keys and a keyboard mapping change. While nothing is
//! pending the event loop sleeps exactly as before; a pending key adds one
//! wake-up at its deadline.
//!
//! The mode in effect is published as the root property `_NIRUWM_MODE`
//! (UTF-8, empty for the normal keys); NIRUBAR shows it next to the layout
//! and `niructl subscribe` reports it.

use super::*;
use crate::bindings::{Action, MarkOp};
use std::time::{Duration, Instant};

/// Root property with the binding mode in effect, empty for the normal keys.
pub(crate) const MODE_PROPERTY: &str = "_NIRUWM_MODE";

/// How long a chord waits for its next key.
pub(crate) const CHORD_TIMEOUT: Duration = Duration::from_millis(2000);
/// How long the mark prompt waits for its letter.
pub(crate) const MARK_TIMEOUT: Duration = Duration::from_millis(4000);

/// Modifier masks a binding can use; Lock and NumLock never count.
const MEANINGFUL: u32 = 0x1 | 0x4 | 0x8 | 0x20 | 0x40;

/// A key the window manager waits for with the keyboard grabbed.
#[derive(Clone, Debug)]
pub(crate) struct Pending {
    pub(crate) what: Awaiting,
    pub(crate) deadline: Instant,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Awaiting {
    /// The bindings (indexes into `Wm::bindings`) whose keys so far were
    /// pressed, and how many of their `rest` keys are matched.
    Chord { candidates: Vec<usize>, step: usize },
    /// The letter for a mark action.
    MarkLetter(MarkOp),
}

/// A modifier key on its own (Shift, Control, Alt, Super, AltGr...): it
/// never ends a chord or answers the mark prompt.
pub(crate) fn is_modifier_keysym(sym: u32) -> bool {
    (0xffe1..=0xffee).contains(&sym)
        || matches!(sym, 0xfe03 | 0xfe11 | 0xff7e | 0xfe08 | 0xfe0a | 0xfe0c)
}

/// The mark letter a keysym types: a-z (either case) or 0-9.
pub(crate) fn mark_from_keysym(sym: u32) -> Option<char> {
    let c = char::from_u32(sym).filter(|c| c.is_ascii())?;
    c.is_ascii_alphanumeric().then(|| c.to_ascii_lowercase())
}

/// Which chords continue with the pressed key: the candidates whose key at
/// `step` is `(code, mods)`, and the first one that is complete with it.
pub(crate) fn chord_step(
    bindings: &[crate::bindings::Binding],
    candidates: &[usize],
    step: usize,
    code: u8,
    mods: u32,
) -> (Vec<usize>, Option<usize>) {
    let next: Vec<usize> = candidates
        .iter()
        .copied()
        .filter(|&i| {
            bindings[i]
                .rest
                .get(step)
                .is_some_and(|&(m, _, c)| c == code && (m & MEANINGFUL) == mods)
        })
        .collect();
    let done = next
        .iter()
        .copied()
        .find(|&i| bindings[i].rest.len() == step + 1);
    (next, done)
}

impl Wm {
    /// The text `_NIRUWM_MODE` shows: the mode, or what a pending key is for.
    fn mode_label(&self) -> String {
        match self.pending.as_ref().map(|p| &p.what) {
            Some(Awaiting::MarkLetter(op)) => format!("mark {}", op.name()),
            Some(Awaiting::Chord { .. }) => {
                if self.mode.is_empty() {
                    "chord".into()
                } else {
                    format!("{} chord", self.mode)
                }
            }
            None => self.mode.clone(),
        }
    }

    pub(crate) fn publish_mode(&mut self) {
        let label = self.mode_label();
        let utf8 = self.atom("UTF8_STRING");
        if let Err(e) = self.publish_root8(MODE_PROPERTY, utf8, label.as_bytes()) {
            eprintln!("niruwm: cannot publish the binding mode: {e}");
        }
    }

    /// Enter a binding mode, or the normal keys with `default`. A mode no
    /// binding names is refused: it would grab nothing but Escape.
    pub(crate) fn set_mode(&mut self, name: &str) -> Result<()> {
        let name = if name == "default" { "" } else { name };
        if !name.is_empty() && !self.bindings.iter().any(|b| b.mode == name) {
            eprintln!("niruwm: there is no binding mode {name:?}");
            self.do_problem = Some(format!("there is no binding mode {name}"));
            return Ok(());
        }
        if self.mode == name {
            return Ok(());
        }
        self.cancel_pending();
        self.mode = name.to_string();
        eprintln!(
            "niruwm: binding mode {}",
            if name.is_empty() { "default" } else { name }
        );
        if !self.keys_released {
            self.grab()?;
        }
        self.publish_mode();
        Ok(())
    }

    /// Back to the normal keys without grabbing: a lock screen holds the
    /// keyboard and the grabs come back when it lets go.
    pub(crate) fn reset_keys_for_lock(&mut self) {
        self.cancel_pending();
        if !self.mode.is_empty() {
            eprintln!("niruwm: binding mode default (the screen locks)");
            self.mode.clear();
            self.publish_mode();
        }
    }

    /// Take the whole keyboard for the next key.
    fn grab_for_next_key(&mut self, what: Awaiting, timeout: Duration, time: u32) -> bool {
        if self.keys_released {
            return false;
        }
        let status = self
            .c
            .grab_keyboard(false, self.root, time, GrabMode::ASYNC, GrabMode::ASYNC)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|reply| reply.status);
        if status != Some(GrabStatus::SUCCESS) {
            eprintln!("niruwm: cannot take the keyboard for the next key ({status:?})");
            return false;
        }
        self.pending = Some(Pending {
            what,
            deadline: Instant::now() + timeout,
        });
        self.publish_mode();
        true
    }

    /// Release the keyboard and forget the pending key.
    pub(crate) fn cancel_pending(&mut self) {
        if self.pending.take().is_some() {
            let _ = self.c.ungrab_keyboard(x11rb::CURRENT_TIME);
            let _ = self.c.flush();
            self.publish_mode();
        }
    }

    /// The mark prompt: the next key press is the letter.
    pub(crate) fn start_mark_prompt(&mut self, op: MarkOp, time: u32) {
        self.cancel_pending();
        if !self.grab_for_next_key(Awaiting::MarkLetter(op), MARK_TIMEOUT, time) {
            self.do_problem = Some("the keyboard is busy; give the mark letter".into());
        }
    }

    /// When the event loop must wake for a pending key's deadline, in ms.
    pub(crate) fn pending_timeout_ms(&self, longest: i32) -> i32 {
        match &self.pending {
            Some(p) => {
                let left = p.deadline.saturating_duration_since(Instant::now());
                (left.as_millis() as i32).clamp(0, longest)
            }
            None => longest,
        }
    }

    /// A pending key whose time is up lets the keyboard go.
    pub(crate) fn pending_tick(&mut self) {
        if self
            .pending
            .as_ref()
            .is_some_and(|p| Instant::now() >= p.deadline)
        {
            eprintln!("niruwm: no key in time; the chord or mark prompt ends");
            self.cancel_pending();
        }
    }

    /// The keysym a keycode types without modifiers.
    fn plain_keysym(&self, code: u8) -> u32 {
        let min = self.c.setup().min_keycode;
        self.keymap
            .get(usize::from(code.saturating_sub(min)))
            .copied()
            .unwrap_or(0)
    }

    /// A key press while a key is pending (the keyboard is grabbed).
    pub(super) fn pending_key(&mut self, e: &KeyPressEvent) -> Result<bool> {
        let sym = self.plain_keysym(e.detail);
        if is_modifier_keysym(sym) {
            return Ok(true);
        }
        let Some(pending) = self.pending.clone() else {
            return Ok(true);
        };
        let mods = u32::from(e.state.bits()) & MEANINGFUL;
        match pending.what {
            Awaiting::MarkLetter(op) => {
                self.cancel_pending();
                // Escape, or anything that is not a letter or digit, cancels.
                if let Some(letter) = mark_from_keysym(sym).filter(|_| sym != 0xff1b) {
                    return self.dispatch(Action::Mark(op, Some(letter)));
                }
                Ok(true)
            }
            Awaiting::Chord { candidates, step } => {
                let (next, done) = chord_step(&self.bindings, &candidates, step, e.detail, mods);
                if let Some(i) = done {
                    self.cancel_pending();
                    let action = self.bindings[i].action.clone();
                    return self.dispatch(action);
                }
                if next.is_empty() {
                    self.cancel_pending();
                    return Ok(true);
                }
                self.pending = Some(Pending {
                    what: Awaiting::Chord {
                        candidates: next,
                        step: step + 1,
                    },
                    deadline: Instant::now() + CHORD_TIMEOUT,
                });
                Ok(true)
            }
        }
    }

    /// The first key of a chord was pressed: wait for the rest.
    pub(super) fn start_chord(&mut self, first: usize, time: u32) {
        let b = &self.bindings[first];
        let (code, mods, mode) = (b.code, b.mods & MEANINGFUL, b.mode.clone());
        let candidates: Vec<usize> = self
            .bindings
            .iter()
            .enumerate()
            .filter(|(_, b)| {
                !b.rest.is_empty()
                    && b.mode == mode
                    && b.code == code
                    && (b.mods & MEANINGFUL) == mods
            })
            .map(|(i, _)| i)
            .collect();
        self.cancel_pending();
        self.grab_for_next_key(
            Awaiting::Chord {
                candidates,
                step: 0,
            },
            CHORD_TIMEOUT,
            time,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::Binding;

    fn chord(code: u8, rest: &[(u32, u8)], action: Action) -> Binding {
        Binding {
            mods: 0x40,
            sym: 0,
            code,
            action,
            mode: String::new(),
            rest: rest.iter().map(|&(m, c)| (m, 0, c)).collect(),
        }
    }

    #[test]
    fn a_chord_runs_on_its_last_key_and_a_wrong_key_ends_it() {
        let b = vec![
            chord(53, &[(0, 28)], Action::Terminal),
            chord(53, &[(0, 29), (0, 30)], Action::Browser),
            chord(53, &[(1, 28)], Action::Overview),
        ];
        let all = [0, 1, 2];
        // X then T (no modifier): the terminal chord, not Shift+T.
        assert_eq!(chord_step(&b, &all, 0, 28, 0), (vec![0], Some(0)));
        assert_eq!(chord_step(&b, &all, 0, 28, 1), (vec![2], Some(2)));
        // X then Y waits for the third key.
        assert_eq!(chord_step(&b, &all, 0, 29, 0), (vec![1], None));
        assert_eq!(chord_step(&b, &[1], 1, 30, 0), (vec![1], Some(1)));
        // A key that continues nothing.
        assert_eq!(chord_step(&b, &all, 0, 40, 0), (vec![], None));
        // NumLock and CapsLock do not count.
        assert_eq!(
            chord_step(&b, &all, 0, 28, 0x10 & MEANINGFUL),
            (vec![0], Some(0))
        );
    }

    #[test]
    fn mark_letters_come_from_letters_and_digits_only() {
        assert_eq!(mark_from_keysym(u32::from('a')), Some('a'));
        assert_eq!(mark_from_keysym(u32::from('Q')), Some('q'));
        assert_eq!(mark_from_keysym(u32::from('7')), Some('7'));
        assert_eq!(mark_from_keysym(0xff1b), None); // Escape
        assert_eq!(mark_from_keysym(u32::from(' ')), None);
        assert_eq!(mark_from_keysym(0xe5), None); // aring
        assert!(is_modifier_keysym(0xffeb)); // Super_L
        assert!(is_modifier_keysym(0xffe1)); // Shift_L
        assert!(is_modifier_keysym(0xfe03)); // ISO_Level3_Shift (AltGr)
        assert!(!is_modifier_keysym(u32::from('a')));
    }
}
