//! Spatial navigation (NIRUWM 0.41): focus and swap by direction, also
//! across screens, resize by direction, and back to the previous workspace.
//!
//! The choice of window is a pure function of rectangles ([`nearest`],
//! [`entry`]), so it is tested without an X server. Each layout keeps its
//! own sense of "next to": monocle and the Scroll columns go by the stack
//! order, every other layout by the rectangles on the screen. A floating
//! window looks for floating windows first, a tiled one for tiles.

use super::*;
use crate::bindings::Dir;

fn edges(r: Rect) -> (i32, i32, i32, i32) {
    let l = i32::from(r.x);
    let t = i32::from(r.y);
    (l, t, l + i32::from(r.w), t + i32::from(r.h))
}

fn center(r: Rect) -> (i32, i32) {
    let (l, t, rr, b) = edges(r);
    ((l + rr) / 2, (t + b) / 2)
}

/// The candidate next to `from` in direction `dir`.
///
/// A candidate counts when its centre lies that way and it either shares a
/// stretch of the perpendicular axis with `from` (a column beside it, a
/// window over it) or lies wholly beyond `from`'s edge (diagonally). The
/// best one shares the axis, is the closest edge to edge, then centre to
/// centre along the direction, then across it.
pub(crate) fn nearest<T: Copy>(from: Rect, dir: Dir, candidates: &[(T, Rect)]) -> Option<T> {
    let (fx, fy) = center(from);
    let (fl, ft, fr, fb) = edges(from);
    let mut best: Option<((bool, i32, i32, i32), T)> = None;
    for &(item, r) in candidates {
        let (cx, cy) = center(r);
        let (cl, ct, cr, cb) = edges(r);
        let vertical_overlap = fb.min(cb) - ft.max(ct);
        let horizontal_overlap = fr.min(cr) - fl.max(cl);
        let (ahead_by, beyond, gap, overlap, across) = match dir {
            Dir::Right => (
                cx - fx,
                cl >= fr,
                cl - fr,
                vertical_overlap,
                (cy - fy).abs(),
            ),
            Dir::Left => (
                fx - cx,
                cr <= fl,
                fl - cr,
                vertical_overlap,
                (cy - fy).abs(),
            ),
            Dir::Down => (
                cy - fy,
                ct >= fb,
                ct - fb,
                horizontal_overlap,
                (cx - fx).abs(),
            ),
            Dir::Up => (
                fy - cy,
                cb <= ft,
                ft - cb,
                horizontal_overlap,
                (cx - fx).abs(),
            ),
        };
        if ahead_by <= 0 || !(overlap > 0 || beyond) {
            continue;
        }
        let key = (overlap <= 0, gap.max(0), ahead_by, across);
        if best.as_ref().map_or(true, |(k, _)| key < *k) {
            best = Some((key, item));
        }
    }
    best.map(|(_, item)| item)
}

/// Where focus lands on a screen entered while moving `dir` from `from`:
/// the window nearest the edge it comes in at, then the one closest across.
pub(crate) fn entry<T: Copy>(from: Rect, dir: Dir, candidates: &[(T, Rect)]) -> Option<T> {
    let (fx, fy) = center(from);
    candidates
        .iter()
        .min_by_key(|(_, r)| {
            let (l, t, rr, b) = edges(*r);
            let (cx, cy) = center(*r);
            match dir {
                Dir::Right => (l, (cy - fy).abs()),
                Dir::Left => (-rr, (cy - fy).abs()),
                Dir::Down => (t, (cx - fx).abs()),
                Dir::Up => (-b, (cx - fx).abs()),
            }
        })
        .map(|(item, _)| *item)
}

/// The step in the stack order a direction means where windows are a
/// sequence (monocle, the Scroll columns).
fn order_step(dir: Dir) -> isize {
    match dir {
        Dir::Left | Dir::Up => -1,
        Dir::Right | Dir::Down => 1,
    }
}

impl Wm {
    /// The windows on screen `monitor` that a direction can reach, with
    /// their rectangles and whether they float. Scratchpads,
    /// picture-in-picture, fullscreen and hidden windows are left out.
    fn reachable(&self, monitor: usize) -> Vec<(Window, Rect, bool)> {
        let Some(m) = self.monitors.get(monitor) else {
            return Vec::new();
        };
        let active = m.active as u32;
        let floating_layout = m.layout() == Layout::Floating;
        self.clients
            .iter()
            .filter(|c| {
                c.monitor == monitor
                    && (c.tag == active || c.sticky)
                    && c.swallowed_by.is_none()
                    && c.pip.is_none()
                    && !c.fullscreen
                    && !self.withdrawn.contains(&c.win)
                    && !self.hidden.contains(&c.win)
                    && self.scratch_owner(c.win).is_none()
            })
            .map(|c| (c.win, c.geom, c.floating || floating_layout))
            .collect()
    }

    /// The tiled windows of the shown workspace of `monitor`, in stack order.
    fn stack_order(&self, monitor: usize) -> Vec<Window> {
        let active = self.monitors.get(monitor).map(|m| m.active).unwrap_or(0) as u32;
        self.clients
            .iter()
            .filter(|c| clients::tiles(c, monitor, active, &self.withdrawn))
            .filter(|c| self.scratch_owner(c.win).is_none())
            .map(|c| c.win)
            .collect()
    }

    /// The screen next to the focused one in a direction.
    fn monitor_toward(&self, dir: Dir) -> Option<usize> {
        let from = self.monitors.get(self.focused_monitor)?.rect;
        let others: Vec<(usize, Rect)> = self
            .monitors
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != self.focused_monitor)
            .map(|(i, m)| (i, m.rect))
            .collect();
        nearest(from, dir, &others)
    }

    /// Give the focus to `w` on the focused screen. A Scroll column out of
    /// view is revealed first.
    fn focus_reached(&mut self, w: Window) -> Result<()> {
        self.focus = Some(w);
        self.arrange()?;
        if !self.hidden.contains(&w) {
            self.set_focus(w)?;
        }
        Ok(())
    }

    /// `focus_dir`: the window next to the focused one, or the nearest
    /// window on the next screen that way.
    pub(crate) fn focus_dir(&mut self, dir: Dir) -> Result<()> {
        let monitor = self.focused_monitor;
        let layout = self.layout();
        let focused = self
            .focus
            .and_then(|w| self.clients.iter().find(|c| c.win == w))
            .filter(|c| c.monitor == monitor || self.scratch_shown == Some(c.win))
            .map(|c| (c.win, c.geom, c.floating, c.fullscreen, c.scratch.is_some()));
        let Some((w, rect, floating, fullscreen, scratch)) = focused else {
            // Nothing focused here: the next screen, or a window of this one.
            if self.monitor_toward(dir).is_some() {
                let from = self.monitors[monitor].rect;
                return self.focus_monitor_toward(dir, from);
            }
            let here: Vec<(Window, Rect)> = self
                .reachable(monitor)
                .into_iter()
                .map(|(w, r, _)| (w, r))
                .collect();
            let from = self
                .monitors
                .get(monitor)
                .map(|m| m.rect)
                .unwrap_or_else(|| self.screen_area());
            if let Some(t) = entry(from, dir, &here) {
                return self.focus_reached(t);
            }
            return Ok(());
        };
        if fullscreen {
            return self.focus_monitor_toward(dir, rect);
        }
        let floats = floating || scratch || layout == Layout::Floating;
        let horizontal = matches!(dir, Dir::Left | Dir::Right);
        if !floats && layout == Layout::Scroll && self.tiled_on(monitor).contains(&w) {
            // Left and right go from column to column, up and down within one.
            let step = order_step(dir);
            if let Some(t) = self.scroll_neighbour(w, step, !horizontal) {
                return self.focus_reached(t);
            }
            if horizontal {
                return self.focus_monitor_toward(dir, rect);
            }
            return Ok(());
        }
        if !floats && (layout == Layout::Monocle || (layout == Layout::Scroll && horizontal)) {
            let order = self.stack_order(monitor);
            if let Some(i) = order.iter().position(|x| *x == w) {
                let j = i as isize + order_step(dir);
                if j >= 0 && (j as usize) < order.len() {
                    return self.focus_reached(order[j as usize]);
                }
            }
            return self.focus_monitor_toward(dir, rect);
        }
        let reachable = self.reachable(monitor);
        let pick = |float_pool: bool| -> Vec<(Window, Rect)> {
            reachable
                .iter()
                .filter(|(x, _, f)| *x != w && *f == float_pool)
                .map(|(x, r, _)| (*x, *r))
                .collect()
        };
        let target = if floats {
            nearest(rect, dir, &pick(true)).or_else(|| {
                // Over a monocle only the window on top is a tile to reach.
                if layout == Layout::Monocle {
                    let top = self.last_focus.get(&(monitor, self.active_tag())).copied();
                    let tiles: Vec<(Window, Rect)> = pick(false)
                        .into_iter()
                        .filter(|(x, _)| Some(*x) == top)
                        .collect();
                    nearest(rect, dir, &tiles)
                } else {
                    nearest(rect, dir, &pick(false))
                }
            })
        } else {
            nearest(rect, dir, &pick(false))
        };
        match target {
            Some(t) => self.focus_reached(t),
            None => self.focus_monitor_toward(dir, rect),
        }
    }

    /// Focus the screen next to the focused one, on the window nearest the
    /// edge the focus comes in at.
    fn focus_monitor_toward(&mut self, dir: Dir, from: Rect) -> Result<()> {
        let Some(target) = self.monitor_toward(dir) else {
            return Ok(());
        };
        self.focused_monitor = target;
        self.follow_scratch();
        let active = self.monitors[target].active as u32;
        let fullscreen = self
            .clients
            .iter()
            .find(|c| {
                c.monitor == target
                    && c.tag == active
                    && c.fullscreen
                    && c.swallowed_by.is_none()
                    && !self.withdrawn.contains(&c.win)
                    && self.scratch_owner(c.win).is_none()
            })
            .map(|c| c.win);
        let window = if let Some(w) = self.scratch_shown.or(fullscreen) {
            Some(w)
        } else if self.monitors[target].layout() == Layout::Monocle {
            let order = self.stack_order(target);
            self.last_focus
                .get(&(target, active))
                .copied()
                .filter(|w| order.contains(w))
                .or_else(|| order.first().copied())
        } else {
            let here: Vec<(Window, Rect)> = self
                .reachable(target)
                .into_iter()
                .map(|(w, r, _)| (w, r))
                .collect();
            entry(from, dir, &here)
        };
        self.publish_layout_readonly()?;
        match window {
            Some(w) => self.focus_reached(w),
            None => {
                self.focus_client(None)?;
                self.arrange()
            }
        }
    }

    /// `swap_dir`: trade places with the window next to the focused one; at
    /// the edge of the screen, move to the next screen that way.
    pub(crate) fn swap_dir(&mut self, dir: Dir) -> Result<()> {
        let monitor = self.focused_monitor;
        let layout = self.layout();
        let Some((w, rect, floating, fullscreen)) = self
            .focus
            .and_then(|w| self.clients.iter().find(|c| c.win == w))
            .filter(|c| c.monitor == monitor && c.scratch.is_none() && c.pip.is_none())
            .filter(|c| self.scratch_owner(c.win).is_none())
            .map(|c| (c.win, c.geom, c.floating, c.fullscreen))
        else {
            return Ok(());
        };
        if fullscreen {
            return self.move_toward(w, dir);
        }
        let horizontal = matches!(dir, Dir::Left | Dir::Right);
        if floating || layout == Layout::Floating {
            let floats: Vec<(Window, Rect)> = self
                .reachable(monitor)
                .into_iter()
                .filter(|(x, _, f)| *x != w && *f)
                .map(|(x, r, _)| (x, r))
                .collect();
            if let Some(t) = nearest(rect, dir, &floats) {
                self.trade_float_places(w, t);
                return self.arrange();
            }
            return self.move_toward(w, dir);
        }
        if layout == Layout::Scroll && self.tiled_on(monitor).contains(&w) {
            if self.scroll_swap(w, order_step(dir), !horizontal) {
                self.focus = Some(w);
                return self.arrange();
            }
            if !horizontal {
                return Ok(());
            }
            return self.move_toward(w, dir);
        }
        let target = if layout == Layout::Monocle || layout == Layout::Scroll {
            if layout == Layout::Scroll && !horizontal {
                None
            } else {
                let order = self.stack_order(monitor);
                order.iter().position(|x| *x == w).and_then(|i| {
                    let j = i as isize + order_step(dir);
                    (j >= 0 && (j as usize) < order.len()).then(|| order[j as usize])
                })
            }
        } else {
            let tiles: Vec<(Window, Rect)> = self
                .reachable(monitor)
                .into_iter()
                .filter(|(x, _, f)| *x != w && !*f)
                .map(|(x, r, _)| (x, r))
                .collect();
            nearest(rect, dir, &tiles)
        };
        match target {
            Some(t) => {
                let a = self.clients.iter().position(|c| c.win == w);
                let b = self.clients.iter().position(|c| c.win == t);
                if let (Some(a), Some(b)) = (a, b) {
                    self.clients.swap(a, b);
                }
                self.focus = Some(w);
                self.arrange()
            }
            None => self.move_toward(w, dir),
        }
    }

    /// Two floating windows trade positions; each keeps its size.
    fn trade_float_places(&mut self, a: Window, b: Window) {
        let ga = self.clients.iter().find(|c| c.win == a).map(|c| c.geom);
        let gb = self.clients.iter().find(|c| c.win == b).map(|c| c.geom);
        let (Some(ga), Some(gb)) = (ga, gb) else {
            return;
        };
        for c in self.clients.iter_mut() {
            if c.win == a {
                c.geom.x = gb.x;
                c.geom.y = gb.y;
            } else if c.win == b {
                c.geom.x = ga.x;
                c.geom.y = ga.y;
            }
        }
    }

    /// Move `w` (and its dialogs) to the screen next to the focused one, as
    /// the first tile on the side it comes in at.
    fn move_toward(&mut self, w: Window, dir: Dir) -> Result<()> {
        let Some(target) = self.monitor_toward(dir) else {
            return Ok(());
        };
        self.move_window_to_monitor(w, target, Some(dir))
    }

    /// `resize`: a floating window grows or shrinks by 20 pixels; a tiled
    /// one widens or narrows its column through the master ratio.
    pub(crate) fn resize_dir(&mut self, dir: Dir) -> Result<()> {
        const STEP: i32 = 20;
        let monitor = self.focused_monitor;
        let layout = self.layout();
        let Some(w) = self.focus else {
            return Ok(());
        };
        let Some(c) = self.clients.iter().find(|c| c.win == w) else {
            return Ok(());
        };
        if c.fullscreen || c.pip.is_some() {
            return Ok(());
        }
        if c.floating || c.scratch.is_some() || layout == Layout::Floating {
            if let Some(c) = self.clients.iter_mut().find(|c| c.win == w) {
                let (dw, dh) = match dir {
                    Dir::Left => (-STEP, 0),
                    Dir::Right => (STEP, 0),
                    Dir::Up => (0, -STEP),
                    Dir::Down => (0, STEP),
                };
                c.geom.w = (i32::from(c.geom.w) + dw).clamp(80, 10000) as u16;
                c.geom.h = (i32::from(c.geom.h) + dh).clamp(60, 10000) as u16;
            }
            return self.arrange();
        }
        if !matches!(dir, Dir::Left | Dir::Right)
            || matches!(layout, Layout::Monocle | Layout::Scroll)
        {
            return Ok(());
        }
        // Wider means a bigger master area for a master window and a
        // smaller one for a window in the stack.
        let order = self.stack_order(monitor);
        let nmaster = self.monitors.get(monitor).map(|m| m.nmaster()).unwrap_or(1);
        let in_master = order
            .iter()
            .position(|x| *x == w)
            .is_some_and(|i| i < nmaster);
        let wider = dir == Dir::Right;
        let delta = if wider == in_master { 0.05 } else { -0.05 };
        self.change_master_ratio(delta)
    }

    /// Remember the workspace that had the focus, after every arrange: the
    /// one before the current one is where `tag_back` goes.
    pub(crate) fn note_view(&mut self) {
        let Some(m) = self.monitors.get(self.focused_monitor) else {
            return;
        };
        let tag = m.active as u32;
        if self
            .view_now
            .as_ref()
            .is_some_and(|(name, t)| *t == tag && *name == m.name)
        {
            return;
        }
        let now = (m.name.clone(), tag);
        if let Some(previous) = self.view_now.replace(now) {
            self.view_prev = Some(previous);
        }
    }

    /// `tag_back`: the workspace that had the focus before this one, on
    /// whichever screen it is.
    pub(crate) fn tag_back(&mut self) -> Result<()> {
        let Some((name, tag)) = self.view_prev.clone() else {
            return Ok(());
        };
        let Some(monitor) = self.monitors.iter().position(|m| m.name == name) else {
            return Ok(());
        };
        if tag as usize >= self.monitors[monitor].workspaces.len() {
            return Ok(());
        }
        self.show_workspace(monitor, tag)
    }

    /// Show workspace `tag` (from 0) on screen `monitor`, focus that screen
    /// and the window last used there.
    pub(crate) fn show_workspace(&mut self, monitor: usize, tag: u32) -> Result<()> {
        self.layout_pointer = Some(self.pointer_position_now());
        self.drop_pip_focus();
        self.focused_monitor = monitor;
        if let Some(m) = self.monitors.get_mut(monitor) {
            m.active = tag as usize;
        }
        self.follow_scratch();
        let candidates: Vec<Window> = self
            .clients
            .iter()
            .filter(|c| {
                c.monitor == monitor
                    && c.tag == tag
                    && c.swallowed_by.is_none()
                    && c.pip.is_none()
                    && !self.withdrawn.contains(&c.win)
                    && self.scratch_owner(c.win).is_none()
            })
            .map(|c| c.win)
            .collect();
        let target = self.scratch_shown.or_else(|| {
            self.last_focus
                .get(&(monitor, tag))
                .copied()
                .filter(|w| candidates.contains(w))
                .or_else(|| candidates.first().copied())
        });
        self.publish_layout_readonly()?;
        match target {
            Some(w) => {
                self.focus = Some(w);
                self.arrange()?;
                if !self.hidden.contains(&w) {
                    self.set_focus(w)?;
                }
                Ok(())
            }
            None => {
                self.focus_client(None)?;
                self.arrange()
            }
        }
    }

    /// Super+N (and `niructl tag N`): with `[monitors] back_and_forth` the
    /// key of the workspace already shown goes back to the previous one.
    pub(crate) fn view_tag_or_back(&mut self, tag: u32) -> Result<()> {
        if self.cfg.monitors.back_and_forth && tag == self.active_tag() && self.view_prev.is_some()
        {
            return self.tag_back();
        }
        self.view_tag(tag)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: i16, y: i16, w: u16, h: u16) -> Rect {
        Rect { x, y, w, h }
    }

    /// Tile layout on 1000x600: master left, three stacked on the right.
    fn tile() -> Vec<(u32, Rect)> {
        vec![
            (1, r(0, 0, 550, 600)),
            (2, r(558, 0, 442, 196)),
            (3, r(558, 204, 442, 196)),
            (4, r(558, 408, 442, 192)),
        ]
    }

    fn others(all: &[(u32, Rect)], me: u32) -> Vec<(u32, Rect)> {
        all.iter().copied().filter(|(w, _)| *w != me).collect()
    }

    #[test]
    fn in_a_tile_layout_each_direction_reaches_the_neighbour() {
        let t = tile();
        let master = t[0].1;
        // Right from the master: the stack window level with its centre.
        assert_eq!(nearest(master, Dir::Right, &others(&t, 1)), Some(3));
        // Nothing is above, below or left of a full-height master.
        assert_eq!(nearest(master, Dir::Up, &others(&t, 1)), None);
        assert_eq!(nearest(master, Dir::Down, &others(&t, 1)), None);
        assert_eq!(nearest(master, Dir::Left, &others(&t, 1)), None);
        // In the stack: up and down walk it, left is the master.
        assert_eq!(nearest(t[1].1, Dir::Down, &others(&t, 2)), Some(3));
        assert_eq!(nearest(t[2].1, Dir::Down, &others(&t, 3)), Some(4));
        assert_eq!(nearest(t[2].1, Dir::Up, &others(&t, 3)), Some(2));
        assert_eq!(nearest(t[3].1, Dir::Left, &others(&t, 4)), Some(1));
        assert_eq!(nearest(t[1].1, Dir::Up, &others(&t, 2)), None);
        assert_eq!(nearest(t[3].1, Dir::Right, &others(&t, 4)), None);
    }

    #[test]
    fn overlapping_floating_windows_go_by_their_centres() {
        let a = r(100, 100, 300, 200);
        let floats = vec![(2u32, r(250, 150, 300, 200)), (3, r(600, 120, 100, 100))];
        assert_eq!(nearest(a, Dir::Right, &floats), Some(2));
        assert_eq!(nearest(a, Dir::Left, &floats), None);
        // From the middle one, left is the first.
        let all = vec![(1u32, a), (3, r(600, 120, 100, 100))];
        assert_eq!(nearest(floats[0].1, Dir::Left, &all), Some(1));
        assert_eq!(nearest(floats[0].1, Dir::Right, &all), Some(3));
    }

    #[test]
    fn a_window_only_diagonally_away_counts_after_one_in_line() {
        let from = r(0, 0, 100, 100);
        let diagonal = (1u32, r(200, 200, 100, 100));
        let in_line = (2u32, r(400, 50, 100, 100));
        assert_eq!(nearest(from, Dir::Right, &[diagonal, in_line]), Some(2));
        assert_eq!(nearest(from, Dir::Right, &[diagonal]), Some(1));
        assert_eq!(nearest(from, Dir::Down, &[diagonal]), Some(1));
        assert_eq!(nearest(from, Dir::Up, &[diagonal]), None);
    }

    #[test]
    fn screens_side_by_side_and_stacked_are_found_by_direction() {
        let left = r(0, 0, 1920, 1080);
        let right = r(1920, 0, 2560, 1440);
        let below = r(0, 1080, 1920, 1080);
        let screens = vec![(1usize, right), (2, below)];
        assert_eq!(nearest(left, Dir::Right, &screens), Some(1));
        assert_eq!(nearest(left, Dir::Down, &screens), Some(2));
        assert_eq!(nearest(left, Dir::Left, &screens), None);
        assert_eq!(
            nearest(right, Dir::Left, &[(0usize, left), (2, below)]),
            Some(0)
        );
    }

    #[test]
    fn entering_a_screen_lands_at_the_edge_it_comes_in_at() {
        let from = r(0, 300, 100, 100);
        // The right screen: master on its left, stack on its right.
        let there = vec![
            (1u32, r(1000, 0, 550, 600)),
            (2, r(1558, 0, 442, 300)),
            (3, r(1558, 300, 442, 300)),
        ];
        assert_eq!(entry(from, Dir::Right, &there), Some(1));
        // Coming in from the right lands on the stack, at the same height.
        let from_right = r(2100, 350, 100, 100);
        assert_eq!(entry(from_right, Dir::Left, &there), Some(3));
        assert_eq!(entry::<u32>(from, Dir::Right, &[]), None);
    }
}
