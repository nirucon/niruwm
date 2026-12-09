//! Size weights, Scroll columns and window actions by id (NIRUWM 0.43).
//!
//! A tiled window has a size weight (dwm's cfact): in tile, left, bstack,
//! bstack-horizontal and deck the windows of the master area and of the
//! stack share their space by weight. Scroll (niri style) groups the tiles
//! into columns: neighbouring tiles with the same column number share a
//! column (0 is a column of its own), and every window of a column carries
//! its width (a third, a half, two thirds or the whole screen). A window
//! that closes or leaves keeps the rest of its column together.
//!
//! All three live on the window itself as well, in `_NIRUWM_TILE`
//! (`cfact=1.5 col=3 width=2/3`), so a crash of the manager keeps them;
//! `niructl restart-wm` keeps them through its state file.

use super::*;
use crate::bindings::{CfactChange, ScrollWidthChange, Step};
use crate::layout::{clamp_cfact, ScrollColumn, ScrollStrip, ScrollWidth};

/// The window property with the tiling state of one window.
pub(crate) const TILE_PROPERTY: &str = "_NIRUWM_TILE";

/// How long the Scroll view takes to move to a new column, by default.
pub(crate) const SCROLL_FRAME: std::time::Duration = std::time::Duration::from_millis(16);

/// `cfact=1.5 col=3 width=2/3`; only values that differ from the default.
pub(crate) fn encode_tile(cfact: f32, col: u32, width: Option<ScrollWidth>) -> String {
    let mut parts = Vec::new();
    if (cfact - 1.0).abs() > f32::EPSILON {
        parts.push(format!("cfact={}", (cfact * 100.0).round() / 100.0));
    }
    if col != 0 {
        parts.push(format!("col={col}"));
    }
    if let Some(w) = width {
        parts.push(format!("width={}", w.name()));
    }
    parts.join(" ")
}

/// The other way round; anything unreadable is the default.
pub(crate) fn decode_tile(text: &str) -> (f32, u32, Option<ScrollWidth>) {
    let mut out = (1.0, 0, None);
    for part in text.split_whitespace() {
        match part.split_once('=') {
            Some(("cfact", v)) => out.0 = v.parse().map(clamp_cfact).unwrap_or(1.0),
            Some(("col", v)) => out.1 = v.parse().unwrap_or(0),
            Some(("width", v)) => out.2 = ScrollWidth::parse(v),
            _ => {}
        }
    }
    out
}

/// A Scroll workspace as columns of windows: each column's width and its
/// windows, top to bottom.
pub(crate) type Groups = Vec<(ScrollWidth, Vec<Window>)>;

/// Everything arrange needs to draw a Scroll workspace.
pub(crate) struct ScrollView {
    pub(crate) strip: ScrollStrip,
    pub(crate) columns: Vec<ScrollColumn>,
    /// The column of each tiled window, in tiling order.
    pub(crate) column_of: Vec<usize>,
}

impl Wm {
    /// A window adopted after a crash or restart keeps its tiling state.
    pub(crate) fn adopted_tile_state(&mut self, w: Window, mut c: Client) -> Client {
        if !self.adopting {
            return c;
        }
        let text = self
            .c
            .get_property(false, w, self.atom(TILE_PROPERTY), AtomEnum::ANY, 0, 64)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|r| String::from_utf8_lossy(&r.value).into_owned())
            .unwrap_or_default();
        let (cfact, col, width) = decode_tile(&text);
        c.cfact = cfact;
        c.scroll_col = col;
        c.scroll_width = width;
        self.next_scroll_col = self.next_scroll_col.max(col.saturating_add(1));
        c
    }

    /// Write a window's tiling state to its `_NIRUWM_TILE`.
    pub(crate) fn store_tile_state(&self, w: Window) {
        let Some(c) = self.clients.iter().find(|c| c.win == w) else {
            return;
        };
        let text = encode_tile(c.cfact, c.scroll_col, c.scroll_width);
        let atom = self.atom(TILE_PROPERTY);
        let _ = if text.is_empty() {
            self.c.delete_property(w, atom)
        } else {
            self.c.change_property8(
                PropMode::REPLACE,
                w,
                atom,
                self.atom("UTF8_STRING"),
                text.as_bytes(),
            )
        };
    }

    /// The width a column gets on screen `mi` when it has none of its own.
    pub(crate) fn scroll_default_width(&self, mi: usize) -> ScrollWidth {
        self.monitors
            .get(mi)
            .map(|m| m.scroll_default_width())
            .unwrap_or(ScrollWidth::Half)
    }

    /// The tiled windows of the workspace shown on screen `mi`, in order.
    pub(crate) fn tiled_on(&self, mi: usize) -> Vec<Window> {
        let active = self.monitors.get(mi).map(|m| m.active).unwrap_or(0) as u32;
        self.clients
            .iter()
            .filter(|c| clients::tiles(c, mi, active, &self.withdrawn))
            .filter(|c| self.scratch_owner(c.win).is_none())
            .map(|c| c.win)
            .collect()
    }

    /// The Scroll columns of `tiled` (windows of screen `mi`).
    pub(crate) fn scroll_groups(&self, mi: usize, tiled: &[Window]) -> Groups {
        self.scroll_groups_with(self.scroll_default_width(mi), tiled)
    }

    /// The Scroll columns of `tiled`, with `default` for a column that has
    /// no width of its own.
    pub(crate) fn scroll_groups_with(&self, default: ScrollWidth, tiled: &[Window]) -> Groups {
        let mut groups: Groups = Vec::new();
        let mut last_col = 0;
        for w in tiled {
            let c = self.clients.iter().find(|c| c.win == *w);
            let col = c.map(|c| c.scroll_col).unwrap_or(0);
            match groups.last_mut() {
                Some(last) if col != 0 && col == last_col => last.1.push(*w),
                _ => groups.push((c.and_then(|c| c.scroll_width).unwrap_or(default), vec![*w])),
            }
            last_col = col;
        }
        groups
    }

    /// The strip of a Scroll workspace on screen `mi`, laid out on `screen`.
    pub(crate) fn scroll_view(&self, mi: usize, screen: Rect, tiled: &[Window]) -> ScrollView {
        let groups = self.scroll_groups(mi, tiled);
        let mut column_of = Vec::with_capacity(tiled.len());
        let columns: Vec<ScrollColumn> = groups
            .iter()
            .enumerate()
            .map(|(i, (width, windows))| {
                column_of.extend(std::iter::repeat(i).take(windows.len()));
                ScrollColumn {
                    width: *width,
                    weights: windows
                        .iter()
                        .map(|w| {
                            self.clients
                                .iter()
                                .find(|c| c.win == *w)
                                .map(|c| c.cfact)
                                .unwrap_or(1.0)
                        })
                        .collect(),
                }
            })
            .collect();
        ScrollView {
            strip: crate::layout::scroll_strip(screen, &columns, self.cfg.gap),
            columns,
            column_of,
        }
    }

    /// Write columns back: the windows take the tiling slots they had, in
    /// the new order, each column's first window with its width.
    fn write_scroll_groups(&mut self, mi: usize, groups: Groups) {
        let default = self.scroll_default_width(mi);
        let order: Vec<Window> = groups.iter().flat_map(|(_, w)| w.iter().copied()).collect();
        let slots: Vec<usize> = self
            .clients
            .iter()
            .enumerate()
            .filter(|(_, c)| order.contains(&c.win))
            .map(|(i, _)| i)
            .collect();
        let mut moved: Vec<Client> = order
            .iter()
            .filter_map(|w| self.clients.iter().find(|c| c.win == *w).cloned())
            .collect();
        if moved.len() != slots.len() {
            return;
        }
        let mut k = 0;
        for (width, windows) in &groups {
            let col = if windows.len() > 1 {
                self.next_scroll_col = self.next_scroll_col.max(1);
                let id = self.next_scroll_col;
                self.next_scroll_col = self.next_scroll_col.wrapping_add(1).max(1);
                id
            } else {
                0
            };
            for _ in windows {
                let c = &mut moved[k];
                c.scroll_col = col;
                c.scroll_width = (*width != default).then_some(*width);
                k += 1;
            }
        }
        for (slot, c) in slots.into_iter().zip(moved) {
            self.clients[slot] = c;
        }
        for w in order {
            self.store_tile_state(w);
        }
    }

    /// The focused window when it is a tile of the focused screen.
    fn focused_tile(&self) -> Option<(usize, Window)> {
        let mi = self.focused_monitor;
        let w = self.focus?;
        self.tiled_on(mi).contains(&w).then_some((mi, w))
    }

    /// The focused Scroll column: (screen, columns, index of the column).
    fn focused_column(&self) -> Option<(usize, Window, Groups, usize)> {
        let (mi, w) = self.focused_tile()?;
        if self.monitors.get(mi)?.layout() != Layout::Scroll {
            return None;
        }
        let groups = self.scroll_groups(mi, &self.tiled_on(mi));
        let i = groups.iter().position(|(_, ws)| ws.contains(&w))?;
        Some((mi, w, groups, i))
    }

    pub(crate) fn change_cfact(&mut self, change: CfactChange) -> Result<()> {
        let Some((_, w)) = self.focused_tile() else {
            self.do_problem = Some("no tiled window has the focus".into());
            return Ok(());
        };
        if let Some(c) = self.clients.iter_mut().find(|c| c.win == w) {
            c.cfact = clamp_cfact(match change {
                CfactChange::By(d) => c.cfact + d,
                CfactChange::Set(v) => v,
                CfactChange::Reset => 1.0,
            });
        }
        self.store_tile_state(w);
        Ok(())
    }

    /// The column a width change applies to: the focused one, or, while a
    /// floating window (a picker such as NIRULAYOUT) or nothing has the
    /// focus, the workspace's last focused column. `Err(screen)`: a Scroll
    /// workspace with no column to change; `None`: not Scroll.
    fn width_target(&self) -> Option<std::result::Result<(usize, Groups, usize), usize>> {
        if let Some((mi, _, groups, i)) = self.focused_column() {
            return Some(Ok((mi, groups, i)));
        }
        let mi = self.focused_monitor;
        let m = self.monitors.get(mi)?;
        if m.layout() != Layout::Scroll {
            return None;
        }
        let groups = self.scroll_groups(mi, &self.tiled_on(mi));
        if groups.is_empty() {
            return Some(Err(mi));
        }
        let last = self.last_focus.get(&(mi, m.active as u32)).copied();
        let i = last
            .and_then(|w| groups.iter().position(|(_, ws)| ws.contains(&w)))
            .unwrap_or(groups.len() - 1);
        Some(Ok((mi, groups, i)))
    }

    pub(crate) fn change_scroll_width(&mut self, change: ScrollWidthChange) -> Result<()> {
        let (mi, mut groups, i) = match self.width_target() {
            Some(Ok(t)) => t,
            Some(Err(mi)) => {
                // No column yet: the width new columns get.
                let now = self.scroll_default_width(mi);
                let width = match change {
                    ScrollWidthChange::Set(w) => w,
                    ScrollWidthChange::Next => now.next(),
                    ScrollWidthChange::Prev => now.prev(),
                };
                if let Some(m) = self.monitors.get_mut(mi) {
                    m.set_scroll_default(width);
                }
                return Ok(());
            }
            None => {
                self.do_problem = Some("this workspace does not use the Scroll layout".into());
                return Ok(());
            }
        };
        let now = groups[i].0;
        groups[i].0 = match change {
            ScrollWidthChange::Set(w) => w,
            ScrollWidthChange::Next => now.next(),
            ScrollWidthChange::Prev => now.prev(),
        };
        self.write_scroll_groups(mi, groups);
        Ok(())
    }

    /// The first window of the next column joins the focused column.
    pub(crate) fn scroll_consume(&mut self) -> Result<()> {
        let Some((mi, w, mut groups, i)) = self.focused_column() else {
            self.do_problem = Some("the focused window is not in a Scroll column".into());
            return Ok(());
        };
        if i + 1 >= groups.len() {
            // The last column has nothing to its right: a window alone in
            // it joins the column on its left instead (niri's consume-or-
            // expel left), so the key always does something visible.
            if i > 0 && groups[i].1.len() == 1 {
                groups.remove(i);
                groups[i - 1].1.push(w);
                self.write_scroll_groups(mi, groups);
            }
            return Ok(());
        }
        let w = groups[i + 1].1.remove(0);
        groups[i].1.push(w);
        if groups[i + 1].1.is_empty() {
            groups.remove(i + 1);
        }
        self.write_scroll_groups(mi, groups);
        Ok(())
    }

    /// The focused window leaves its column for a new one right of it.
    pub(crate) fn scroll_expel(&mut self) -> Result<()> {
        let Some((mi, w, mut groups, i)) = self.focused_column() else {
            self.do_problem = Some("the focused window is not in a Scroll column".into());
            return Ok(());
        };
        if groups[i].1.len() < 2 {
            return Ok(());
        }
        groups[i].1.retain(|x| *x != w);
        let width = groups[i].0;
        groups.insert(i + 1, (width, vec![w]));
        self.write_scroll_groups(mi, groups);
        Ok(())
    }

    /// The focused column to the middle of the screen (as far as the strip
    /// allows).
    pub(crate) fn scroll_center(&mut self) -> Result<()> {
        let Some((mi, w, _, _)) = self.focused_column() else {
            self.do_problem = Some("the focused window is not in a Scroll column".into());
            return Ok(());
        };
        let screen = self.monitor_work_area(mi);
        let tiled = self.tiled_on(mi);
        let view = self.scroll_view(mi, screen, &tiled);
        let col = tiled
            .iter()
            .position(|x| *x == w)
            .and_then(|i| view.column_of.get(i).copied());
        if let Some(m) = self.monitors.get_mut(mi) {
            let offset = view.strip.reveal(m.scroll_offset(), col, true);
            m.set_scroll_offset(offset);
        }
        Ok(())
    }

    /// Scroll: the window in the column left or right of the focused one
    /// (`step` -1 or 1), or within the column (`vertical`). `None` at the
    /// end of the strip or the column.
    pub(crate) fn scroll_neighbour(
        &self,
        w: Window,
        step: isize,
        vertical: bool,
    ) -> Option<Window> {
        let mi = self.focused_monitor;
        let groups = self.scroll_groups(mi, &self.tiled_on(mi));
        let i = groups.iter().position(|(_, ws)| ws.contains(&w))?;
        if vertical {
            let column = &groups[i].1;
            let k = column.iter().position(|x| *x == w)? as isize + step;
            return (k >= 0).then(|| column.get(k as usize).copied()).flatten();
        }
        let j = i as isize + step;
        if j < 0 {
            return None;
        }
        let column = &groups.get(j as usize)?.1;
        // The window last used in that column, else its first.
        let tag = self.monitors.get(mi).map(|m| m.active as u32).unwrap_or(0);
        self.last_focus
            .get(&(mi, tag))
            .filter(|x| column.contains(x))
            .copied()
            .or_else(|| column.first().copied())
    }

    /// Scroll: swap the focused column with the one beside it, or the
    /// focused window with the one above or below it in its column.
    pub(crate) fn scroll_swap(&mut self, w: Window, step: isize, vertical: bool) -> bool {
        let mi = self.focused_monitor;
        let mut groups = self.scroll_groups(mi, &self.tiled_on(mi));
        let Some(i) = groups.iter().position(|(_, ws)| ws.contains(&w)) else {
            return false;
        };
        if vertical {
            let column = &mut groups[i].1;
            let k = column.iter().position(|x| *x == w).unwrap_or(0) as isize;
            let j = k + step;
            if j < 0 || j as usize >= column.len() {
                return false;
            }
            column.swap(k as usize, j as usize);
        } else {
            let j = i as isize + step;
            if j < 0 || j as usize >= groups.len() {
                return false;
            }
            groups.swap(i, j as usize);
        }
        self.write_scroll_groups(mi, groups);
        true
    }

    /// Where a new tiled window goes on a Scroll workspace: a new column
    /// right after the focused window's column.
    pub(crate) fn scroll_insert_index(&self, monitor: usize, tag: u32) -> Option<usize> {
        let focused = self.focus?;
        let start = self.clients.iter().position(|c| {
            c.win == focused && c.monitor == monitor && c.tag == tag && !c.floating && !c.fullscreen
        })?;
        let col = self.clients[start].scroll_col;
        let mut at = start + 1;
        if col == 0 {
            return Some(at);
        }
        for (i, c) in self.clients.iter().enumerate().skip(start + 1) {
            if c.monitor != monitor || c.tag != tag || c.floating || c.fullscreen {
                continue;
            }
            if c.scroll_col == col {
                at = i + 1;
            } else {
                break;
            }
        }
        Some(at)
    }

    pub(crate) fn step_master_ratio(&mut self, step: Step) -> Result<()> {
        if let Some(m) = self.monitors.get_mut(self.focused_monitor) {
            let ratio = step.apply(m.master_ratio());
            m.set_master_ratio(ratio);
        }
        self.publish_layout()
    }

    pub(crate) fn step_master_count(&mut self, step: Step) -> Result<()> {
        if let Some(m) = self.monitors.get_mut(self.focused_monitor) {
            let now = m.nmaster() as f32;
            let target = step.apply(now).round().clamp(1.0, 64.0);
            m.change_master(target as i32 - now as i32);
        }
        self.publish_layout()
    }

    /// `niructl window focus ID`: its screen, workspace or scratchpad.
    pub(crate) fn focus_window_id(&mut self, id: u32) -> Result<()> {
        if !self.clients.iter().any(|c| c.win == id) {
            self.do_problem = Some(format!("no managed window {id:#x}"));
            return Ok(());
        }
        self.activate(id)
    }

    /// `niructl window close ID`.
    pub(crate) fn close_window_id(&mut self, id: u32) -> Result<()> {
        if !self.clients.iter().any(|c| c.win == id) {
            self.do_problem = Some(format!("no managed window {id:#x}"));
            return Ok(());
        }
        self.close(id)
    }

    /// The Scroll view offset to draw on screen `mi` this frame, moving
    /// smoothly towards `target` (`[scroll] animation_ms`).
    pub(crate) fn scroll_frame_offset(&mut self, mi: usize, target: i32) -> i32 {
        let ws = self.monitors.get(mi).map(|m| m.active).unwrap_or(0);
        let ms = self.cfg.scroll.animation_ms;
        let now = std::time::Instant::now();
        let drawn = self.scroll_drawn.get(&mi).copied();
        let from = match drawn {
            Some((w, o)) if w == ws => o,
            // Another workspace, or the first frame: no movement.
            _ => target,
        };
        if ms == 0 || from == target && !self.scroll_anim.contains_key(&mi) {
            self.scroll_anim.remove(&mi);
            self.scroll_drawn.insert(mi, (ws, target));
            return target;
        }
        let anim = match self.scroll_anim.get(&mi).copied() {
            Some(a) if a.to == target && a.ws == ws => a,
            _ => {
                let a = ScrollAnim {
                    ws,
                    from,
                    to: target,
                    start: now,
                };
                self.scroll_anim.insert(mi, a);
                a
            }
        };
        let t = now.duration_since(anim.start).as_secs_f32() / (ms as f32 / 1000.0);
        let offset = if t >= 1.0 {
            self.scroll_anim.remove(&mi);
            target
        } else {
            crate::layout::scroll_ease(anim.from, anim.to, t)
        };
        self.scroll_drawn.insert(mi, (ws, offset));
        offset
    }

    /// The next frame of a moving Scroll view, from the event loop.
    pub(crate) fn scroll_anim_tick(&mut self) -> Result<()> {
        if self.scroll_anim.is_empty() {
            return Ok(());
        }
        self.arrange()
    }
}

/// A Scroll view on its way to a new offset.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ScrollAnim {
    pub(crate) ws: usize,
    pub(crate) from: i32,
    pub(crate) to: i32,
    pub(crate) start: std::time::Instant,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_state_round_trips_and_defaults_are_empty() {
        assert_eq!(encode_tile(1.0, 0, None), "");
        let text = encode_tile(1.5, 7, Some(ScrollWidth::TwoThirds));
        assert_eq!(text, "cfact=1.5 col=7 width=2/3");
        assert_eq!(decode_tile(&text), (1.5, 7, Some(ScrollWidth::TwoThirds)));
        assert_eq!(decode_tile(""), (1.0, 0, None));
        assert_eq!(decode_tile("cfact=99 junk width=7/8"), (4.0, 0, None));
    }
}
