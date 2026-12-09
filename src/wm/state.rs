//! `_NIRUWM_STATE`: everything `niructl subscribe` reports, as one JSON
//! root property (NIRUWM 0.43).
//!
//! The manager writes it after every arrange and every mode change, only
//! when it differs from what it wrote last. `niructl subscribe` reads it when
//! the X server says it changed and turns the difference into events, so
//! the stream costs the manager one string comparison per arrange and
//! nothing at all when nobody listens. The property lives on the root
//! window: a restart in place or a crash of the manager leaves it for the
//! next one, which writes it again at once.

use super::*;
use crate::layout::Layout;
use serde_json::{json, Value};

/// The root property with the state (UTF-8 JSON).
pub(crate) const STATE_PROPERTY: &str = "_NIRUWM_STATE";

/// `0x2a00007`, as `xprop` and `wmctrl` write window ids.
pub(crate) fn hex_id(w: Window) -> String {
    format!("{w:#x}")
}

/// The class part of `WM_CLASS` ("instance\0class\0").
pub(crate) fn class_name(raw: &str) -> String {
    let mut parts = raw.split('\0').filter(|p| !p.is_empty());
    let instance = parts.next().unwrap_or("");
    parts.next().unwrap_or(instance).to_string()
}

/// The windows a monocle or deck workspace shows as tabs, and the one on
/// top: monocle shows every tile, deck the stack beside its masters.
pub(crate) fn tab_windows(
    layout: Layout,
    tiled: &[Window],
    nmaster: usize,
    stacking: &[Window],
) -> (Vec<Window>, Option<Window>) {
    let list: Vec<Window> = match layout {
        Layout::Monocle => tiled.to_vec(),
        Layout::Deck => tiled.iter().skip(nmaster.max(1)).copied().collect(),
        _ => Vec::new(),
    };
    // The one highest in the stacking order is the one shown.
    let top = stacking
        .iter()
        .rev()
        .find(|w| list.contains(w))
        .copied()
        .or_else(|| list.first().copied());
    (list, top)
}

impl Wm {
    /// The state as JSON; `stacking` is the root's children bottom to top.
    pub(crate) fn state_json(&self, stacking: &[Window]) -> Value {
        let monitors: Vec<Value> = self
            .monitors
            .iter()
            .enumerate()
            .map(|(mi, m)| {
                let layout = m.layout();
                let tiled = self.tiled_on(mi);
                let scroll = (layout == Layout::Scroll).then(|| {
                    let groups = self.scroll_groups(mi, &tiled);
                    let tag = m.active as u32;
                    // The focused column; with a floating window or nothing
                    // focused, the last focused one (what a width change
                    // applies to), else the width new columns get.
                    let column = |w: Option<Window>| {
                        w.and_then(|w| groups.iter().find(|(_, ws)| ws.contains(&w)))
                    };
                    let focus = (mi == self.focused_monitor).then_some(self.focus).flatten();
                    let width = column(focus)
                        .or_else(|| column(self.last_focus.get(&(mi, tag)).copied()))
                        .or(groups.last())
                        .map(|(w, _)| *w)
                        .unwrap_or_else(|| self.scroll_default_width(mi));
                    json!({
                        "column_width": width.name(),
                        "columns": groups.len(),
                        "visible_columns": m.scroll_columns().count(),
                        "offset": m.scroll_offset(),
                    })
                });
                let (tabs, top) = tab_windows(layout, &tiled, m.nmaster(), stacking);
                json!({
                    "index": mi,
                    "name": m.name,
                    "workspace": m.active + 1,
                    "layout": layout.name(),
                    "master_ratio": (f64::from(m.master_ratio()) * 100.0).round() / 100.0,
                    "master_count": m.nmaster(),
                    "scroll": scroll,
                    "focused": mi == self.focused_monitor,
                    "tabs": tabs.iter().map(|w| hex_id(*w)).collect::<Vec<_>>(),
                    "tab_top": top.map(hex_id),
                })
            })
            .collect();
        let windows: Vec<Value> = self
            .clients
            .iter()
            .filter(|c| c.swallowed_by.is_none() && !self.withdrawn.contains(&c.win))
            .map(|c| {
                let scratch = self.scratch_owner(c.win).is_some();
                json!({
                    "id": hex_id(c.win),
                    "class": class_name(&c.class),
                    "monitor": c.monitor,
                    "workspace": if scratch { Value::Null } else { json!(c.tag + 1) },
                    "floating": c.floating,
                    "fullscreen": c.fullscreen,
                    "urgent": c.urgent,
                    "mark": c.mark.map(|m| m.to_string()),
                    "scratchpad": c.scratch,
                })
            })
            .collect();
        json!({
            "version": 1,
            "monitors": monitors,
            "focused": self.focus.map(hex_id),
            "focused_monitor": self.focused_monitor,
            "windows": windows,
            "mode": self.desk_json(),
        })
    }

    /// Write `_NIRUWM_STATE` when it changed, with a fresh stacking order.
    pub(crate) fn publish_state(&mut self) {
        let stacking = self
            .c
            .query_tree(self.root)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| r.children)
            .unwrap_or_default();
        self.publish_state_with(&stacking);
    }

    pub(crate) fn publish_state_with(&mut self, stacking: &[Window]) {
        let text = self.state_json(stacking).to_string();
        let utf8 = self.atom("UTF8_STRING");
        if let Err(e) = self.publish_root8(STATE_PROPERTY, utf8, text.as_bytes()) {
            eprintln!("niruwm: cannot publish the state: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monocle_tabs_are_every_tile_and_deck_tabs_the_stack() {
        let tiled = [1, 2, 3, 4];
        let stacking = [9, 1, 3, 2, 4];
        let (tabs, top) = tab_windows(Layout::Monocle, &tiled, 1, &stacking);
        assert_eq!(tabs, vec![1, 2, 3, 4]);
        assert_eq!(top, Some(4));
        let (tabs, top) = tab_windows(Layout::Deck, &tiled, 1, &[4, 3, 2, 1]);
        assert_eq!(tabs, vec![2, 3, 4]);
        assert_eq!(top, Some(2), "1 is the master, not a tab");
        let (tabs, top) = tab_windows(Layout::Tile, &tiled, 1, &stacking);
        assert!(tabs.is_empty() && top.is_none());
    }

    #[test]
    fn ids_and_classes_read_as_people_write_them() {
        assert_eq!(hex_id(0x2a00007), "0x2a00007");
        assert_eq!(class_name("kitty\0kitty\0"), "kitty");
        assert_eq!(class_name("Navigator\0firefox\0"), "firefox");
        assert_eq!(class_name("solo"), "solo");
        assert_eq!(class_name(""), "");
    }
}
