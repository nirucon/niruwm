//! Marks (NIRUWM 0.41): a letter or digit names one window, as in vim and
//! i3. `mark_set X` gives the focused window the mark, `mark_goto X` goes
//! to that window wherever it is, `mark_swap X` trades places with it.
//!
//! The mark lives on the window itself, in `_NIRUWM_MARK`, so a restart in
//! place or a crash of the manager keeps every mark: the next manager reads
//! it when it adopts the window. A mark belongs to one window at a time.

use super::*;
use crate::bindings::MarkOp;

/// The window property that holds a window's mark (one UTF-8 character).
pub(crate) const MARK_PROPERTY: &str = nirux_ipc::prop::WM_MARK.name;

impl Wm {
    /// The mark a window carries from an earlier manager, unless another
    /// managed window has it already.
    pub(crate) fn adopted_mark(&self, w: Window) -> Option<char> {
        let reply = self
            .c
            .get_property(false, w, self.atom(MARK_PROPERTY), AtomEnum::ANY, 0, 4)
            .ok()?
            .reply()
            .ok()?;
        let letter = crate::bindings::mark_letter(&String::from_utf8_lossy(&reply.value))?;
        if self.clients.iter().any(|c| c.mark == Some(letter)) {
            let _ = self.c.delete_property(w, self.atom(MARK_PROPERTY));
            return None;
        }
        Some(letter)
    }

    fn marked(&self, letter: char) -> Option<Window> {
        self.clients
            .iter()
            .find(|c| c.mark == Some(letter))
            .map(|c| c.win)
    }

    fn write_mark(&mut self, w: Window, letter: Option<char>) {
        if let Some(c) = self.clients.iter_mut().find(|c| c.win == w) {
            c.mark = letter;
        }
        let atom = self.atom(MARK_PROPERTY);
        let _ = match letter {
            Some(l) => self.c.change_property8(
                PropMode::REPLACE,
                w,
                atom,
                self.atom("UTF8_STRING"),
                l.to_string().as_bytes(),
            ),
            None => self.c.delete_property(w, atom),
        };
    }

    /// Run one mark action. Without a letter, `set`, `goto` and `swap`
    /// read it from the next key press (`modes.rs`).
    pub(crate) fn mark(&mut self, op: MarkOp, letter: Option<char>, time: u32) -> Result<()> {
        let Some(letter) = letter else {
            if op == MarkOp::Clear {
                if let Some(w) = self.focus {
                    self.write_mark(w, None);
                }
                return Ok(());
            }
            self.start_mark_prompt(op, time);
            return Ok(());
        };
        match op {
            MarkOp::Set => {
                let Some(w) = self
                    .focus
                    .filter(|w| self.clients.iter().any(|c| c.win == *w))
                else {
                    self.do_problem = Some("no window has the focus".into());
                    return Ok(());
                };
                if let Some(old) = self.marked(letter).filter(|o| *o != w) {
                    self.write_mark(old, None);
                }
                self.write_mark(w, Some(letter));
                eprintln!("niruwm: mark {letter} on window {w:#x}");
            }
            MarkOp::Clear => {
                if let Some(w) = self.marked(letter) {
                    self.write_mark(w, None);
                }
            }
            MarkOp::Goto => match self.marked(letter) {
                Some(w) => self.activate(w)?,
                None => self.do_problem = Some(format!("no window has mark {letter}")),
            },
            MarkOp::Swap => {
                let Some(target) = self.marked(letter) else {
                    self.do_problem = Some(format!("no window has mark {letter}"));
                    return Ok(());
                };
                let Some(focused) = self.focus else {
                    self.do_problem = Some("no window has the focus".into());
                    return Ok(());
                };
                if let Err(why) = self.trade_places(focused, target) {
                    self.do_problem = Some(why.into());
                }
            }
        }
        Ok(())
    }

    /// `mark_swap`: the marked window takes the focused window's place
    /// (screen, workspace, tile or floating rectangle) and the focus; the
    /// focused window goes where the marked one was.
    fn trade_places(&mut self, a: Window, b: Window) -> std::result::Result<(), &'static str> {
        if a == b {
            return Ok(());
        }
        let ia = self
            .clients
            .iter()
            .position(|c| c.win == a)
            .ok_or("no such window")?;
        let ib = self
            .clients
            .iter()
            .position(|c| c.win == b)
            .ok_or("no such window")?;
        for i in [ia, ib] {
            let c = &self.clients[i];
            if c.scratch.is_some() || c.pip.is_some() || self.scratch_owner(c.win).is_some() {
                return Err("a scratchpad or picture-in-picture window keeps its place");
            }
            if c.swallowed_by.is_some() || self.withdrawn.contains(&c.win) {
                return Err("the marked window is not on a workspace");
            }
            if c.fullscreen {
                return Err("a fullscreen window keeps its place");
            }
        }
        let place = |c: &Client| (c.monitor, c.monitor_name.clone(), c.tag, c.floating, c.geom);
        let pa = place(&self.clients[ia]);
        let pb = place(&self.clients[ib]);
        // Each window's dialogs go with it.
        let family_a = self.transients_of(a);
        let family_b = self.transients_of(b);
        for (i, p) in [(ia, pb.clone()), (ib, pa.clone())] {
            let c = &mut self.clients[i];
            c.monitor = p.0;
            c.monitor_name = p.1;
            c.tag = p.2;
            c.floating = p.3;
            c.geom = p.4;
        }
        for (family, p) in [(family_a, pb), (family_b, pa)] {
            for c in self.clients.iter_mut().filter(|c| family.contains(&c.win)) {
                c.monitor = p.0;
                c.monitor_name = p.1.clone();
                c.tag = p.2;
            }
        }
        // The tiling order is the list order: trade the slots as well.
        self.clients.swap(ia, ib);
        self.focus = Some(b);
        self.focus_dirty = true;
        Ok(())
    }
}
