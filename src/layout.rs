#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i16,
    pub y: i16,
    pub w: u16,
    pub h: u16,
}

/// Distribute remainder pixels, never silently lose the bottom edge.
pub fn tile(area: Rect, n: usize, ratio: f32, gap: u16, monocle: bool) -> Vec<Rect> {
    if n == 0 {
        return vec![];
    }
    let g = if n == 1 || monocle {
        0
    } else {
        gap.min(area.w / 8)
            .min((u32::from(area.h) / (n as u32 * 2).max(1)) as u16)
    };
    let x = area.x + i16::try_from(g).unwrap_or(0);
    let y = area.y + i16::try_from(g).unwrap_or(0);
    let w = area.w.saturating_sub(g * 2).max(1);
    let h = area.h.saturating_sub(g * 2).max(1);
    if n == 1 || monocle {
        return vec![Rect { x, y, w, h }; n];
    }
    tile_with_master(area, n, 1, ratio, gap)
}

/// Tile with `nmaster` windows in the master column (dwm's `nmaster`).
pub fn tile_with_master(area: Rect, n: usize, nmaster: usize, ratio: f32, gap: u16) -> Vec<Rect> {
    tile_weighted(area, n, nmaster, ratio, gap, &[])
}

/// The default size weight of a window (dwm's cfact).
pub const CFACT_DEFAULT: f32 = 1.0;
/// The smallest and largest size weight a window can have.
pub const CFACT_MIN: f32 = 0.25;
pub const CFACT_MAX: f32 = 4.0;

/// A size weight inside its limits; anything that is not a number is 1.
pub fn clamp_cfact(f: f32) -> f32 {
    if f.is_finite() {
        f.clamp(CFACT_MIN, CFACT_MAX)
    } else {
        CFACT_DEFAULT
    }
}

/// Weights as whole numbers, so equal weights split exactly like the plain
/// integer division the layouts used before cfacts (no rounding drift).
fn weight_units(weights: &[f32], n: usize) -> Vec<u64> {
    (0..n)
        .map(|i| {
            let w = weights.get(i).copied().map(clamp_cfact).unwrap_or(1.0);
            (w * 1000.0).round().max(1.0) as u64
        })
        .collect()
}

/// Split `len` pixels into `n` parts sized by `weights` (missing weights are
/// 1), with `gap` pixels between parts. Returns (offset, size) per part; the
/// last part ends exactly at `len`.
pub fn split_weighted(len: u16, gap: u16, n: usize, weights: &[f32]) -> Vec<(u32, u16)> {
    if n == 0 {
        return Vec::new();
    }
    let units = weight_units(weights, n);
    let total: u64 = units.iter().sum();
    let usable = u64::from(len).saturating_sub(u64::from(gap) * (n as u64 - 1));
    let mut out = Vec::with_capacity(n);
    let mut acc = 0u64;
    for (i, u) in units.iter().enumerate() {
        let start = usable * acc / total;
        acc += u;
        let end = usable * acc / total;
        out.push((
            (start + u64::from(gap) * i as u64) as u32,
            (end - start).max(1).min(u64::from(u16::MAX)) as u16,
        ));
    }
    out
}

/// The outer gap a layout keeps for `n` windows on `area`.
fn outer_gap(area: Rect, n: usize, gap: u16) -> u16 {
    gap.min(area.w / 8)
        .min((u32::from(area.h) / (n as u32 * 2).max(1)) as u16)
}

fn inner(area: Rect, g: u16) -> Rect {
    Rect {
        x: area.x + i16::try_from(g).unwrap_or(0),
        y: area.y + i16::try_from(g).unwrap_or(0),
        w: area.w.saturating_sub(g * 2).max(1),
        h: area.h.saturating_sub(g * 2).max(1),
    }
}

/// [`tile_with_master`] with a size weight per window (in tiling order):
/// the masters share the master column by their weights, the stack shares
/// the stack column by theirs.
pub fn tile_weighted(
    area: Rect,
    n: usize,
    nmaster: usize,
    ratio: f32,
    gap: u16,
    weights: &[f32],
) -> Vec<Rect> {
    if n == 0 {
        return vec![];
    }
    if n == 1 || nmaster == 0 || nmaster >= n {
        if n == 1 {
            return tile(area, n, ratio, gap, false);
        }
        // Several windows and no stack: one master, as before.
        return tile_weighted(area, n, 1, ratio, gap, weights);
    }
    let g = outer_gap(area, n, gap);
    let r = inner(area, g);
    let mw = ((r.w.saturating_sub(g)) as f32 * ratio) as u16;
    let mut out = Vec::with_capacity(n);
    let masters = &weights[..weights.len().min(nmaster)];
    for (top, h) in split_weighted(r.h, g, nmaster, masters) {
        out.push(Rect {
            x: r.x,
            y: r.y + top as i16,
            w: mw.max(1),
            h,
        });
    }
    let stack = weights.get(nmaster..).unwrap_or(&[]);
    for (top, h) in split_weighted(r.h, g, n - nmaster, stack) {
        out.push(Rect {
            x: r.x + mw as i16 + g as i16,
            y: r.y + top as i16,
            w: r.w.saturating_sub(mw + g).max(1),
            h,
        });
    }
    out
}

/// dwm's bstack: the masters side by side on top (`ratio` of the height),
/// the stack side by side below. With `horizontal` (bstackhoriz) the stack
/// windows lie on top of each other below the masters, each full width.
pub fn bstack(
    area: Rect,
    n: usize,
    nmaster: usize,
    ratio: f32,
    gap: u16,
    weights: &[f32],
    horizontal: bool,
) -> Vec<Rect> {
    if n == 0 {
        return vec![];
    }
    if n == 1 {
        return tile(area, 1, ratio, gap, false);
    }
    let nmaster = nmaster.max(1).min(n);
    let g = outer_gap(area, n, gap);
    let r = inner(area, g);
    let stack_n = n - nmaster;
    let mh = if stack_n == 0 {
        r.h
    } else {
        ((r.h.saturating_sub(g)) as f32 * ratio) as u16
    }
    .max(1);
    let mut out = Vec::with_capacity(n);
    let masters = &weights[..weights.len().min(nmaster)];
    for (left, w) in split_weighted(r.w, g, nmaster, masters) {
        out.push(Rect {
            x: r.x + left as i16,
            y: r.y,
            w,
            h: mh,
        });
    }
    if stack_n == 0 {
        return out;
    }
    let sy = r.y + mh as i16 + g as i16;
    let sh = r.h.saturating_sub(mh + g).max(1);
    let stack = weights.get(nmaster..).unwrap_or(&[]);
    if horizontal {
        for (top, h) in split_weighted(sh, g, stack_n, stack) {
            out.push(Rect {
                x: r.x,
                y: sy + top as i16,
                w: r.w,
                h,
            });
        }
    } else {
        for (left, w) in split_weighted(r.w, g, stack_n, stack) {
            out.push(Rect {
                x: r.x + left as i16,
                y: sy,
                w,
                h: sh,
            });
        }
    }
    out
}

/// dwm's grid: as many rows as columns (one column fewer when that is
/// enough), filled column by column; the last column may have empty cells.
pub fn grid(area: Rect, n: usize, gap: u16) -> Vec<Rect> {
    if n == 0 {
        return vec![];
    }
    if n == 1 {
        return tile(area, 1, 0.5, gap, false);
    }
    let mut rows = 1usize;
    while rows * rows < n {
        rows += 1;
    }
    let cols = if (rows - 1) * rows >= n {
        rows - 1
    } else {
        rows
    };
    let g = outer_gap(area, rows, gap);
    let r = inner(area, g);
    let xs = split_weighted(r.w, g, cols, &[]);
    let ys = split_weighted(r.h, g, rows, &[]);
    (0..n)
        .map(|i| {
            let (x, w) = xs[(i / rows).min(cols - 1)];
            let (y, h) = ys[i % rows];
            Rect {
                x: r.x + x as i16,
                y: r.y + y as i16,
                w,
                h,
            }
        })
        .collect()
}

/// dwm's gaplessgrid: columns of equal width, the right-hand columns one
/// window taller, so no cell is ever empty.
pub fn gapless_grid(area: Rect, n: usize, gap: u16) -> Vec<Rect> {
    if n == 0 {
        return vec![];
    }
    if n == 1 {
        return tile(area, 1, 0.5, gap, false);
    }
    let mut cols = 1usize;
    while cols * cols < n {
        cols += 1;
    }
    if n == 5 {
        cols = 2;
    }
    // Rows per column: the last `n % cols` columns hold one more.
    let base = n / cols;
    let extra = n % cols;
    let g = outer_gap(area, base + 1, gap);
    let r = inner(area, g);
    let xs = split_weighted(r.w, g, cols, &[]);
    let mut out = Vec::with_capacity(n);
    for (c, (x, w)) in xs.into_iter().enumerate() {
        let rows = if c >= cols - extra { base + 1 } else { base };
        for (y, h) in split_weighted(r.h, g, rows, &[]) {
            out.push(Rect {
                x: r.x + x as i16,
                y: r.y + y as i16,
                w,
                h,
            });
        }
    }
    out
}

/// dwm's deck: the masters as in tile, every stack window in the same
/// place in the stack column (on top of each other, like a monocle).
pub fn deck(
    area: Rect,
    n: usize,
    nmaster: usize,
    ratio: f32,
    gap: u16,
    weights: &[f32],
) -> Vec<Rect> {
    let nmaster = nmaster.max(1);
    if n <= nmaster + 1 {
        return tile_weighted(area, n, nmaster, ratio, gap, weights);
    }
    // Lay out masters and one stack window, then stack the rest there.
    let mut out = tile_weighted(area, nmaster + 1, nmaster, ratio, gap, weights);
    let slot = out[nmaster];
    let g = outer_gap(area, n, gap);
    let r = inner(area, g);
    let slot = Rect {
        y: r.y,
        h: r.h,
        ..slot
    };
    out[nmaster] = slot;
    out.resize(n, slot);
    out
}

/// How wide a Scroll column is, as a part of the screen (niri's presets).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollWidth {
    Third,
    Half,
    TwoThirds,
    Full,
}

impl ScrollWidth {
    pub fn all() -> &'static [ScrollWidth] {
        &[
            ScrollWidth::Third,
            ScrollWidth::Half,
            ScrollWidth::TwoThirds,
            ScrollWidth::Full,
        ]
    }

    pub fn name(self) -> &'static str {
        match self {
            ScrollWidth::Third => "1/3",
            ScrollWidth::Half => "1/2",
            ScrollWidth::TwoThirds => "2/3",
            ScrollWidth::Full => "full",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            "1/3" | "third" | "33" => Some(ScrollWidth::Third),
            "1/2" | "half" | "50" => Some(ScrollWidth::Half),
            "2/3" | "two-thirds" | "66" | "67" => Some(ScrollWidth::TwoThirds),
            "full" | "1" | "1/1" | "100" => Some(ScrollWidth::Full),
            _ => None,
        }
    }

    /// The next preset, from full back to a third.
    pub fn next(self) -> Self {
        let all = Self::all();
        let i = all.iter().position(|w| *w == self).unwrap_or(1);
        all[(i + 1) % all.len()]
    }

    pub fn prev(self) -> Self {
        let all = Self::all();
        let i = all.iter().position(|w| *w == self).unwrap_or(1);
        all[(i + all.len() - 1) % all.len()]
    }

    fn parts(self) -> (u32, u32) {
        match self {
            ScrollWidth::Third => (1, 3),
            ScrollWidth::Half => (1, 2),
            ScrollWidth::TwoThirds => (2, 3),
            ScrollWidth::Full => (1, 1),
        }
    }

    /// The column width on a view `view` wide with `gap` between columns:
    /// two halves (or three thirds) and their gaps fill the view exactly.
    pub fn pixels(self, view: u16, gap: u16) -> u16 {
        let (a, b) = self.parts();
        let span = u32::from(view) + u32::from(gap);
        ((span * a / b).saturating_sub(u32::from(gap))).max(1) as u16
    }
}

/// How many adjacent Scroll columns are visible.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ScrollColumns {
    One,
    #[default]
    Two,
}

impl ScrollColumns {
    pub fn count(self) -> usize {
        match self {
            Self::One => 1,
            Self::Two => 2,
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::One => Self::Two,
            Self::Two => Self::One,
        }
    }

    pub fn from_count(count: u32) -> Option<Self> {
        match count {
            1 => Some(Self::One),
            2 => Some(Self::Two),
            _ => None,
        }
    }

    /// The width a new column gets on a workspace in this mode.
    pub fn width(self) -> ScrollWidth {
        match self {
            Self::One => ScrollWidth::Full,
            Self::Two => ScrollWidth::Half,
        }
    }
}

/// Below this a column is too narrow to use: it is shown full width.
pub const SCROLL_MIN_COLUMN_WIDTH: u16 = 240;

/// One Scroll column: its width and the size weights of its windows, top to
/// bottom.
#[derive(Clone, Debug, PartialEq)]
pub struct ScrollColumn {
    pub width: ScrollWidth,
    pub weights: Vec<f32>,
}

/// Where the Scroll columns lie on the strip, and the view onto it.
#[derive(Clone, Debug, PartialEq)]
pub struct ScrollStrip {
    /// The gap between columns and around the view.
    pub gap: u16,
    /// The width of the view (the screen minus its outer gaps).
    pub view: u16,
    /// Each column's left edge on the strip and its width.
    pub columns: Vec<(i32, u16)>,
}

impl ScrollStrip {
    /// The whole strip's width.
    pub fn total(&self) -> i32 {
        self.columns
            .last()
            .map(|(x, w)| x + i32::from(*w))
            .unwrap_or(0)
    }

    /// The largest view offset: the last column at the right edge.
    pub fn max_offset(&self) -> i32 {
        (self.total() - i32::from(self.view)).max(0)
    }

    /// Whether column `i` lies wholly inside the view at `offset`.
    pub fn visible(&self, i: usize, offset: i32) -> bool {
        self.columns.get(i).is_some_and(|(x, w)| {
            *x >= offset && x + i32::from(*w) <= offset + i32::from(self.view)
        })
    }

    /// The view offset that shows column `focus`: unchanged when it is
    /// visible already, otherwise moved as little as possible (`center`:
    /// the column in the middle). Always within the strip.
    pub fn reveal(&self, offset: i32, focus: Option<usize>, center: bool) -> i32 {
        let mut offset = offset.clamp(0, self.max_offset());
        if let Some(&(x, w)) = focus.and_then(|f| self.columns.get(f)) {
            let view = i32::from(self.view);
            let w = i32::from(w);
            if center {
                offset = x + w / 2 - view / 2;
            } else if x < offset {
                offset = x;
            } else if x + w > offset + view {
                offset = x + w - view;
            }
        }
        offset.clamp(0, self.max_offset())
    }
}

/// Lay out the strip of `columns` on `area`. A column narrower than
/// [`SCROLL_MIN_COLUMN_WIDTH`] is shown full width.
pub fn scroll_strip(area: Rect, columns: &[ScrollColumn], gap: u16) -> ScrollStrip {
    let rows = columns.iter().map(|c| c.weights.len()).max().unwrap_or(1);
    let effective = |c: &ScrollColumn, g: u16| -> ScrollWidth {
        let view = area.w.saturating_sub(g * 2);
        if c.width != ScrollWidth::Full && c.width.pixels(view, g) < SCROLL_MIN_COLUMN_WIDTH {
            ScrollWidth::Full
        } else {
            c.width
        }
    };
    let g0 = gap
        .min(area.w / 8)
        .min((u32::from(area.h) / (rows as u32 * 2).max(1)) as u16);
    // One full column at a time and one window in each: no gaps, as a
    // single window on any other layout.
    let lone = columns
        .iter()
        .all(|c| effective(c, g0) == ScrollWidth::Full && c.weights.len() <= 1);
    let g = if lone { 0 } else { g0 };
    let view = area.w.saturating_sub(g * 2).max(1);
    let mut x = 0i32;
    let mut out = Vec::with_capacity(columns.len());
    for c in columns {
        let w = effective(c, g).pixels(view, g);
        out.push((x, w));
        x += i32::from(w) + i32::from(g);
    }
    ScrollStrip {
        gap: g,
        view,
        columns: out,
    }
}

/// Every window's rectangle on the screen for the view at `offset`, column
/// by column and top to bottom, and whether its column is wholly visible.
/// Columns outside the view get rectangles outside the screen.
pub fn scroll_place(
    area: Rect,
    strip: &ScrollStrip,
    columns: &[ScrollColumn],
    offset: i32,
) -> Vec<(Rect, bool)> {
    let g = strip.gap;
    let top = area.y + g as i16;
    let height = area.h.saturating_sub(g * 2).max(1);
    let mut out = Vec::new();
    for (i, (c, &(x, w))) in columns.iter().zip(strip.columns.iter()).enumerate() {
        let sx = i32::from(area.x) + i32::from(g) + x - offset;
        let sx = sx.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        let shown = strip.visible(i, offset);
        for (y, h) in split_weighted(height, g, c.weights.len().max(1), &c.weights)
            .into_iter()
            .take(c.weights.len())
        {
            out.push((
                Rect {
                    x: sx,
                    y: top + y as i16,
                    w,
                    h,
                },
                shown,
            ));
        }
    }
    out
}

/// The view offset `t` (0..=1) of the way from `from` to `to`, eased out.
pub fn scroll_ease(from: i32, to: i32, t: f32) -> i32 {
    let t = t.clamp(0.0, 1.0);
    let eased = 1.0 - (1.0 - t).powi(3);
    from + ((to - from) as f32 * eased).round() as i32
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Layout {
    #[default]
    Tile,
    Left,
    /// Masters on top, the stack side by side below (dwm's bstack).
    Bstack,
    /// Masters on top, the stack on top of each other below (bstackhoriz).
    BstackHoriz,
    Monocle,
    /// Masters left, the stack as a monocle on the right (dwm's deck).
    Deck,
    Centered,
    /// Centered master with floating side windows (dwm's centeredfloatingmaster).
    CenteredFloat,
    Grid,
    GaplessGrid,
    Fibonacci,
    Floating,
    Scroll,
}

/// What every layout UI shows about a layout (`niructl layouts --json`).
#[allow(dead_code)] // read by niructl, which shares this file
pub struct LayoutInfo {
    pub label: &'static str,
    /// The default key that selects it.
    pub key: &'static str,
    /// The old glyph: one Material Design Nerd Font glyph, for a computer
    /// without Nirufont.
    pub icon: &'static str,
    /// The Nirufont icon (`layout-tile` ...).
    pub nirufont: char,
}

impl Layout {
    /// Short name used in the config and on the command line.
    pub fn name(self) -> &'static str {
        match self {
            Layout::Tile => "tile",
            Layout::Left => "left",
            Layout::Bstack => "bstack",
            Layout::BstackHoriz => "bstack-horizontal",
            Layout::Monocle => "monocle",
            Layout::Deck => "deck",
            Layout::Centered => "centered",
            Layout::CenteredFloat => "centeredfloat",
            Layout::Grid => "grid",
            Layout::GaplessGrid => "gaplessgrid",
            Layout::Fibonacci => "fibonacci",
            Layout::Floating => "floating",
            Layout::Scroll => "scroll",
        }
    }

    /// The layout a name (or a known alias) refers to.
    pub fn from_name(name: &str) -> Option<Self> {
        let name = name.trim();
        let alias = match name {
            "bstackhoriz" | "bstack-horiz" | "bstack_horizontal" => "bstack-horizontal",
            "gapless-grid" | "gapless_grid" => "gaplessgrid",
            "centered-float" | "centeredfloatingmaster" => "centeredfloat",
            other => other,
        };
        Self::all().iter().copied().find(|l| l.name() == alias)
    }

    /// One line of explanation, shown by `niructl layouts`.
    #[allow(dead_code)] // used by niructl or the tests
    pub fn describe(self) -> &'static str {
        match self {
            Layout::Tile => "master left, stack right (the default)",
            Layout::Left => "master right, stack left",
            Layout::Bstack => "master on top, the stack side by side below",
            Layout::BstackHoriz => "master on top, the stack in rows below",
            Layout::Monocle => "one window fills the screen, the rest behind it (tabs)",
            Layout::Deck => "master left, the stack on top of each other right (tabs)",
            Layout::Centered => "master in the middle, stack either side",
            Layout::CenteredFloat => "master centred at 70% height, the rest floating",
            Layout::Grid => "an even grid, filled column by column",
            Layout::GaplessGrid => "a grid without empty cells",
            Layout::Fibonacci => "spiral split, each window half of the rest",
            Layout::Floating => "nothing is tiled, windows keep their own size",
            Layout::Scroll => {
                "columns on a strip that scrolls sideways; widths 1/3, 1/2, 2/3 or full"
            }
        }
    }

    #[allow(dead_code)] // used by niructl or the tests
    pub fn info(self) -> LayoutInfo {
        let (label, key, icon) = match self {
            Layout::Tile => ("Tile", "Super+T", "\u{f0bd8}"),
            Layout::Left => ("Left", "Super+Y", "\u{f0bd9}"),
            Layout::Bstack => ("Bottom stack", "Super+Ctrl+B", "\u{f0bd7}"),
            Layout::BstackHoriz => ("Bottom stack, rows", "Super+Ctrl+Shift+B", "\u{f0bd6}"),
            Layout::Monocle => ("Monocle", "Super+M", "\u{f05af}"),
            Layout::Deck => ("Deck", "Super+Ctrl+D", "\u{f0638}"),
            Layout::Centered => ("Centered", "Super+C", "\u{f0bd5}"),
            Layout::CenteredFloat => ("Centered floating", "Super+U", "\u{f1360}"),
            Layout::Grid => ("Grid", "Super+Ctrl+G", "\u{f0570}"),
            Layout::GaplessGrid => ("Gapless grid", "Super+Ctrl+Shift+G", "\u{f11d9}"),
            Layout::Fibonacci => ("Fibonacci", "Super+Ctrl+E", "\u{f0bd4}"),
            Layout::Floating => ("Floating", "Super+F", "\u{f05b0}"),
            Layout::Scroll => ("Scroll", "Super+Ctrl+S", "\u{f0fcc}"),
        };
        LayoutInfo {
            label,
            key,
            icon,
            nirufont: self.nirufont_icon(),
        }
    }

    /// The layout's Nirufont icon (`layout-tile`, `layout-monocle` ...).
    #[allow(dead_code)] // used by niructl or the tests
    pub fn nirufont_icon(self) -> char {
        use nirufont_icons as nf;
        match self {
            Layout::Tile => nf::LAYOUT_TILE,
            Layout::Left => nf::LAYOUT_LEFT,
            Layout::Bstack => nf::LAYOUT_BSTACK,
            Layout::BstackHoriz => nf::LAYOUT_BSTACK_HORIZ,
            Layout::Monocle => nf::LAYOUT_MONOCLE,
            Layout::Deck => nf::LAYOUT_DECK,
            Layout::Centered => nf::LAYOUT_CENTERED,
            Layout::CenteredFloat => nf::LAYOUT_CENTERED_FLOAT,
            Layout::Grid => nf::LAYOUT_GRID,
            Layout::GaplessGrid => nf::LAYOUT_GAPLESS_GRID,
            Layout::Fibonacci => nf::LAYOUT_FIBONACCI,
            Layout::Floating => nf::LAYOUT_FLOATING,
            Layout::Scroll => nf::LAYOUT_SCROLL,
        }
    }

    /// Layouts that put several windows in one place, one on top: the bar
    /// shows those windows as tabs.
    #[allow(dead_code)] // used by niructl or the tests
    pub fn has_tabs(self) -> bool {
        matches!(self, Layout::Monocle | Layout::Deck)
    }

    /// Layouts where a window's size weight (cfact) counts.
    pub fn uses_cfacts(self) -> bool {
        matches!(
            self,
            Layout::Tile | Layout::Left | Layout::Bstack | Layout::BstackHoriz | Layout::Deck
        )
    }

    /// In display and cycling order.
    pub fn all() -> &'static [Layout] {
        &[
            Layout::Tile,
            Layout::Left,
            Layout::Bstack,
            Layout::BstackHoriz,
            Layout::Monocle,
            Layout::Deck,
            Layout::Centered,
            Layout::CenteredFloat,
            Layout::Grid,
            Layout::GaplessGrid,
            Layout::Fibonacci,
            Layout::Floating,
            Layout::Scroll,
        ]
    }

    pub fn next(self) -> Self {
        let all = Self::all();
        let i = all.iter().position(|l| *l == self).unwrap_or(0);
        all[(i + 1) % all.len()]
    }

    pub fn prev(self) -> Self {
        let all = Self::all();
        let i = all.iter().position(|l| *l == self).unwrap_or(0);
        all[(i + all.len() - 1) % all.len()]
    }

    #[allow(dead_code)] // kept for single-window callers and tests
    pub fn arrange(self, area: Rect, n: usize, ratio: f32, gap: u16) -> Vec<Rect> {
        self.arrange_master(area, n, 1, ratio, gap)
    }

    pub fn arrange_master(
        self,
        area: Rect,
        n: usize,
        nmaster: usize,
        ratio: f32,
        gap: u16,
    ) -> Vec<Rect> {
        self.arrange_weighted(area, n, nmaster, ratio, gap, &[])
    }

    /// Lay out `n` tiles. `weights` are the windows' size weights (cfacts)
    /// in tiling order; layouts that do not use them ignore them, and a
    /// missing weight is 1. Scroll is laid out by [`scroll_place`].
    pub fn arrange_weighted(
        self,
        area: Rect,
        n: usize,
        nmaster: usize,
        ratio: f32,
        gap: u16,
        weights: &[f32],
    ) -> Vec<Rect> {
        match self {
            Self::Monocle => tile(area, n, ratio, gap, true),
            Self::Bstack => bstack(area, n, nmaster, ratio, gap, weights, false),
            Self::BstackHoriz => bstack(area, n, nmaster, ratio, gap, weights, true),
            Self::Deck => deck(area, n, nmaster, ratio, gap, weights),
            Self::Grid => grid(area, n, gap),
            Self::GaplessGrid => gapless_grid(area, n, gap),
            Self::Left => tile_weighted(area, n, nmaster, ratio, gap, weights)
                .into_iter()
                .map(|r| Rect {
                    x: area.x
                        + (i32::from(area.w) - i32::from(r.x - area.x) - i32::from(r.w)) as i16,
                    ..r
                })
                .collect(),
            Self::Centered if n > 2 => {
                let g = gap.min(area.w / 10).min(area.h / (n as u16 * 2));
                let inner = Rect {
                    x: area.x + g as i16,
                    y: area.y + g as i16,
                    w: area.w - g * 2,
                    h: area.h - g * 2,
                };
                let mw = (f32::from(inner.w.saturating_sub(g * 2)) * ratio) as u16;
                let side = (inner.w - mw - g * 2) / 2;
                let mut out = vec![Rect {
                    x: inner.x + side as i16 + g as i16,
                    y: inner.y,
                    w: mw,
                    h: inner.h,
                }];
                let left = (n - 1) / 2;
                let right = n - 1 - left;
                for (count, x, w) in [
                    (left, inner.x, side),
                    (
                        right,
                        inner.x + side as i16 + g as i16 + mw as i16 + g as i16,
                        inner.w - side - mw - g * 2,
                    ),
                ] {
                    for i in 0..count {
                        let usable =
                            usize::from(inner.h).saturating_sub(usize::from(g) * (count - 1));
                        let y = usable * i / count + usize::from(g) * i;
                        let h = usable * (i + 1) / count - usable * i / count;
                        out.push(Rect {
                            x,
                            y: inner.y + y as i16,
                            w: w.max(1),
                            h: h.max(1) as u16,
                        });
                    }
                }
                out
            }
            Self::CenteredFloat if n > 2 => {
                // Master centred at 70% height, side windows floating above it.
                let g = gap.min(area.w / 10).min(area.h / 10);
                let inner = Rect {
                    x: area.x + g as i16,
                    y: area.y + g as i16,
                    w: area.w - g * 2,
                    h: area.h - g * 2,
                };
                let mh = (f32::from(inner.h) * 0.7) as u16;
                let mw = (f32::from(inner.w) * 0.5) as u16;
                let mx = inner.x + (inner.w as i16 - mw as i16) / 2;
                let my = inner.y + (inner.h as i16 - mh as i16) / 2;
                let mut out = vec![Rect {
                    x: mx,
                    y: my,
                    w: mw,
                    h: mh,
                }];
                let side_w = (inner.w - mw) / 2 - g;
                let rows = ((n - 1) as f32 / 2.0).ceil() as usize;
                let row_h = inner.h / rows.max(1) as u16;
                for i in 0..n - 1 {
                    let left = i % 2 == 0;
                    let row = i / 2;
                    out.push(Rect {
                        x: if left {
                            inner.x + (i as u16 % 2) as i16 * 6
                        } else {
                            inner.x + (inner.w - side_w) as i16
                        },
                        y: inner.y + (row * usize::from(row_h)) as i16 + (i % 2) as i16 * 4,
                        w: side_w.max(1),
                        h: row_h.saturating_sub(g).max(1),
                    });
                }
                out
            }
            Self::Scroll => {
                let columns: Vec<ScrollColumn> = (0..n)
                    .map(|_| ScrollColumn {
                        width: ScrollWidth::Half,
                        weights: vec![1.0],
                    })
                    .collect();
                let strip = scroll_strip(area, &columns, gap);
                scroll_place(area, &strip, &columns, 0)
                    .into_iter()
                    .map(|(r, _)| r)
                    .collect()
            }
            Self::Fibonacci if n > 1 => {
                let g = gap.min(area.w / 10).min(area.h / 10);
                let mut r = Rect {
                    x: area.x + g as i16,
                    y: area.y + g as i16,
                    w: area.w - g * 2,
                    h: area.h - g * 2,
                };
                let mut out = vec![];
                for i in 0..n - 1 {
                    let mut first = r;
                    if i % 2 == 0 && r.w > g + 2 {
                        let w = (r.w - g) / 2;
                        first.w = w;
                        r.x += w as i16 + g as i16;
                        r.w -= w + g;
                    } else if r.h > g + 2 {
                        let h = (r.h - g) / 2;
                        first.h = h;
                        r.y += h as i16 + g as i16;
                        r.h -= h + g;
                    }
                    out.push(first);
                }
                out.push(r);
                out
            }
            _ => tile_weighted(area, n, nmaster, ratio, gap, weights),
        }
    }
}

/// Material Design glyphs present in the oldest Nerd Fonts NIRUX installs
/// (JetBrainsMono Nerd Font on Debian, Symbols Nerd Font Mono on Void, both
/// checked with `fc-list :charset=`). A layout or mode icon outside this
/// list may draw as a box on some host: check it on both before adding it.
#[cfg(test)]
pub(crate) const BASELINE_GLYPHS: &[u32] = &[
    0xf0bd4, 0xf0bd5, 0xf0bd6, 0xf0bd7, 0xf0bd8, 0xf0bd9, 0xf05af, 0xf05b0, 0xf0570, 0xf11d9,
    0xf1360, 0xf0fcc, 0xf0638,
];

#[cfg(test)]
mod tests {
    #[test]
    fn layout_and_mode_icons_exist_in_the_baseline_nerd_fonts() {
        let ok = |icon: &str| {
            icon.chars()
                .all(|c| c.is_ascii() || super::BASELINE_GLYPHS.contains(&u32::from(c)))
        };
        for l in super::Layout::all() {
            let info = l.info();
            assert!(ok(info.icon), "{}: {:?}", info.label, info.icon);
        }
    }

    #[test]
    fn every_layout_has_a_nirufont_icon_of_its_own() {
        let mut seen = std::collections::HashSet::new();
        for l in super::Layout::all() {
            let icon = l.info().nirufont;
            let name = nirufont_icons::name_of(icon).expect("a Nirufont icon");
            assert!(name.starts_with("layout-"), "{name}");
            assert!(seen.insert(icon), "{name} used twice");
        }
    }

    use super::*;

    fn area() -> Rect {
        Rect {
            x: 0,
            y: 28,
            w: 1920,
            h: 1052,
        }
    }

    #[test]
    fn remainder() {
        let v = tile(area(), 4, 0.55, 8, false);
        assert_eq!(v[3].y as i32 + v[3].h as i32, 1072);
        assert_eq!(v.len(), 4);
    }

    #[test]
    fn lone() {
        let r = Rect {
            x: 0,
            y: 0,
            w: 100,
            h: 100,
        };
        assert_eq!(tile(r, 1, 0.55, 8, false), vec![r]);
    }

    #[test]
    fn empty() {
        assert!(tile(
            Rect {
                x: 0,
                y: 0,
                w: 1,
                h: 1
            },
            0,
            0.5,
            8,
            false
        )
        .is_empty());
    }

    #[test]
    fn layouts_stay_in_bounds() {
        for layout in Layout::all() {
            if matches!(*layout, Layout::Floating) {
                continue;
            }
            if *layout == Layout::Scroll {
                // Off-screen columns lie outside by design.
                continue;
            }
            for n in 1..12 {
                let boxes = layout.arrange(area(), n, 0.55, 8);
                assert_eq!(boxes.len(), n, "{layout:?} n={n}");
                for r in boxes {
                    assert!(r.w > 0 && r.h > 0, "{layout:?} empty box");
                    assert!(r.x >= 0 && r.y >= 28, "{layout:?} out of bounds");
                    assert!(i32::from(r.x) + i32::from(r.w) <= 1920);
                    assert!(i32::from(r.y) + i32::from(r.h) <= 1080);
                }
            }
        }
    }

    fn cols(widths: &[ScrollWidth], rows: &[usize]) -> Vec<ScrollColumn> {
        widths
            .iter()
            .zip(rows)
            .map(|(w, r)| ScrollColumn {
                width: *w,
                weights: vec![1.0; *r],
            })
            .collect()
    }

    #[test]
    fn scroll_halves_show_an_adjacent_pair_and_a_full_column_fills() {
        let area = area();
        let c = cols(&[ScrollWidth::Half; 4], &[1, 1, 1, 1]);
        let strip = scroll_strip(area, &c, 8);
        let placed = scroll_place(area, &strip, &c, 0);
        assert_eq!(placed.len(), 4);
        assert!(placed[0].1 && placed[1].1 && !placed[2].1 && !placed[3].1);
        // The pair fills the view exactly: gap, half, gap, half, gap.
        let right = i32::from(placed[1].0.x) + i32::from(placed[1].0.w);
        assert_eq!(right, 1920 - 8);
        assert_eq!(placed[0].0.x, 8);
        // Revealing the third column moves the view by one column.
        let offset = strip.reveal(0, Some(2), false);
        let placed = scroll_place(area, &strip, &c, offset);
        assert!(!placed[0].1 && placed[1].1 && placed[2].1 && !placed[3].1);
        // A lone full column has no gaps, like a lone tile.
        let one = cols(&[ScrollWidth::Full], &[1]);
        let strip = scroll_strip(area, &one, 8);
        let placed = scroll_place(area, &strip, &one, 0);
        assert_eq!(placed[0].0, area);
    }

    #[test]
    fn scroll_presets_fill_the_view_and_narrow_screens_fall_back_to_full() {
        for (w, n) in [(ScrollWidth::Third, 3), (ScrollWidth::Half, 2)] {
            let total = u32::from(w.pixels(1904, 8)) * n + 8 * (n - 1);
            assert!((1902..=1904).contains(&total), "{w:?}: {total}");
        }
        assert_eq!(ScrollWidth::Full.pixels(1904, 8), 1904);
        assert!(ScrollWidth::TwoThirds.pixels(1904, 8) > ScrollWidth::Half.pixels(1904, 8));
        let narrow = Rect {
            x: 0,
            y: 0,
            w: 400,
            h: 300,
        };
        let c = cols(&[ScrollWidth::Half; 3], &[1, 1, 1]);
        let strip = scroll_strip(narrow, &c, 8);
        assert_eq!(strip.columns[1].1, strip.view);
        // Width presets cycle and parse.
        assert_eq!(ScrollWidth::Full.next(), ScrollWidth::Third);
        assert_eq!(ScrollWidth::Third.prev(), ScrollWidth::Full);
        for w in ScrollWidth::all() {
            assert_eq!(ScrollWidth::parse(w.name()), Some(*w));
        }
        assert_eq!(ScrollWidth::parse("3/4"), None);
    }

    #[test]
    fn scroll_columns_stack_their_windows_by_weight() {
        let area = area();
        let mut c = cols(&[ScrollWidth::Half, ScrollWidth::Half], &[2, 1]);
        c[0].weights = vec![3.0, 1.0];
        let strip = scroll_strip(area, &c, 8);
        let placed = scroll_place(area, &strip, &c, 0);
        assert_eq!(placed.len(), 3);
        let (a, b) = (placed[0].0, placed[1].0);
        assert_eq!(a.x, b.x, "same column");
        assert!(a.h > b.h * 2, "the heavier window is taller: {a:?} {b:?}");
        assert_eq!(i32::from(b.y) + i32::from(b.h), 1080 - 8);
    }

    #[test]
    fn scroll_reveal_moves_little_or_centres_and_stays_in_the_strip() {
        let c = cols(&[ScrollWidth::Third; 6], &[1; 6]);
        let strip = scroll_strip(area(), &c, 8);
        // Visible already: unchanged.
        assert_eq!(strip.reveal(0, Some(1), false), 0);
        // To the right: the column ends at the right edge.
        let o = strip.reveal(0, Some(4), false);
        assert!(strip.visible(4, o) && strip.visible(2, o) && !strip.visible(1, o));
        // Centring puts the column in the middle.
        let o = strip.reveal(0, Some(3), true);
        let (x, w) = strip.columns[3];
        let mid = x + i32::from(w) / 2 - o;
        assert!((mid - i32::from(strip.view) / 2).abs() <= 1);
        // Never beyond either end.
        assert_eq!(strip.reveal(0, Some(0), true), 0);
        assert_eq!(strip.reveal(99_999, Some(5), true), strip.max_offset());
        assert_eq!(scroll_ease(0, 100, 0.0), 0);
        assert_eq!(scroll_ease(0, 100, 1.0), 100);
        assert!(scroll_ease(0, 100, 0.5) > 50, "eased out");
    }

    #[test]
    fn scroll_mode_toggles() {
        assert_eq!(ScrollColumns::default(), ScrollColumns::Two);
        assert_eq!(ScrollColumns::Two.toggle(), ScrollColumns::One);
        assert_eq!(ScrollColumns::One.toggle(), ScrollColumns::Two);
        assert_eq!(ScrollColumns::from_count(1), Some(ScrollColumns::One));
        assert_eq!(ScrollColumns::from_count(3), None);
        assert_eq!(ScrollColumns::Two.width(), ScrollWidth::Half);
        assert_eq!(ScrollColumns::One.width(), ScrollWidth::Full);
    }

    fn inside(r: Rect) -> bool {
        r.w > 0
            && r.h > 0
            && r.x >= 0
            && r.y >= 28
            && i32::from(r.x) + i32::from(r.w) <= 1920
            && i32::from(r.y) + i32::from(r.h) <= 1080
    }

    fn overlap(a: Rect, b: Rect) -> bool {
        let (ax, ay, bx, by) = (
            i32::from(a.x),
            i32::from(a.y),
            i32::from(b.x),
            i32::from(b.y),
        );
        ax < bx + i32::from(b.w)
            && bx < ax + i32::from(a.w)
            && ay < by + i32::from(b.h)
            && by < ay + i32::from(a.h)
    }

    #[test]
    fn bstack_puts_masters_on_top_and_the_stack_below() {
        let v = bstack(area(), 4, 1, 0.6, 8, &[], false);
        assert_eq!(v.len(), 4);
        assert!(v[0].w > 1800, "one master spans the width");
        for s in &v[1..] {
            assert!(s.y > v[0].y + v[0].h as i16, "stack below the master");
            assert_eq!(s.y, v[1].y, "side by side");
        }
        assert!(v[1].x < v[2].x && v[2].x < v[3].x);
        assert!(f32::from(v[0].h) / f32::from(1080u16 - 28 - 24) > 0.55);
        let rows = bstack(area(), 4, 1, 0.6, 8, &[], true);
        for s in &rows[1..] {
            assert_eq!(s.x, rows[1].x, "one row each");
            assert_eq!(s.w, rows[1].w);
        }
        assert!(rows[1].y < rows[2].y && rows[2].y < rows[3].y);
        // Two masters side by side on top.
        let two = bstack(area(), 4, 2, 0.5, 8, &[], false);
        assert_eq!(two[0].y, two[1].y);
        assert!(two[0].x < two[1].x);
        for (i, a) in two.iter().enumerate() {
            for b in &two[i + 1..] {
                assert!(!overlap(*a, *b), "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn grids_fill_without_overlap_and_gapless_has_no_hole() {
        for n in 1..=12 {
            for boxes in [grid(area(), n, 8), gapless_grid(area(), n, 8)] {
                assert_eq!(boxes.len(), n);
                for (i, a) in boxes.iter().enumerate() {
                    assert!(inside(*a), "n={n} {a:?}");
                    for b in &boxes[i + 1..] {
                        assert!(!overlap(*a, *b), "n={n} {a:?} {b:?}");
                    }
                }
            }
        }
        // Four windows: two by two.
        let g = grid(area(), 4, 0);
        assert_eq!(g[0].x, g[1].x);
        assert_eq!(g[0].y, g[2].y);
        // Gapless with five: columns of two and three reach the bottom.
        let g = gapless_grid(area(), 5, 0);
        assert_eq!(i32::from(g[1].y) + i32::from(g[1].h), 1080);
        assert_eq!(i32::from(g[4].y) + i32::from(g[4].h), 1080);
        assert_eq!(g[2].x, g[4].x);
    }

    #[test]
    fn deck_stacks_every_stack_window_in_one_place() {
        let v = deck(area(), 5, 1, 0.55, 8, &[]);
        assert_eq!(v.len(), 5);
        for s in &v[2..] {
            assert_eq!(*s, v[1]);
        }
        assert!(!overlap(v[0], v[1]));
        // With a single stack window deck is tile.
        assert_eq!(
            deck(area(), 2, 1, 0.55, 8, &[]),
            tile(area(), 2, 0.55, 8, false)
        );
    }

    #[test]
    fn cfacts_weigh_the_stack_and_equal_weights_change_nothing() {
        let plain = tile_with_master(area(), 4, 1, 0.55, 8);
        let ones = tile_weighted(area(), 4, 1, 0.55, 8, &[1.0, 1.0, 1.0, 1.0]);
        assert_eq!(plain, ones);
        let heavy = tile_weighted(area(), 4, 1, 0.55, 8, &[1.0, 2.0, 1.0, 1.0]);
        assert!(heavy[1].h > heavy[2].h * 3 / 2, "{heavy:?}");
        assert!(heavy[2].h.abs_diff(heavy[3].h) <= 1);
        // The bottom edge stays exact.
        let last = heavy[3];
        assert_eq!(i32::from(last.y) + i32::from(last.h), 1080 - 8);
        assert_eq!(clamp_cfact(10.0), CFACT_MAX);
        assert_eq!(clamp_cfact(0.0), CFACT_MIN);
        assert_eq!(clamp_cfact(f32::NAN), CFACT_DEFAULT);
        // bstack weighs widths.
        let b = bstack(area(), 3, 1, 0.5, 8, &[1.0, 3.0, 1.0], false);
        assert!(b[1].w > b[2].w * 2);
        // Layouts without cfacts ignore them.
        assert_eq!(
            Layout::Grid.arrange_weighted(area(), 3, 1, 0.5, 8, &[4.0, 1.0, 1.0]),
            grid(area(), 3, 8)
        );
    }

    #[test]
    fn names_round_trip_and_info_is_complete() {
        for l in Layout::all() {
            assert_eq!(Layout::from_name(l.name()), Some(*l));
            let info = l.info();
            assert!(!info.label.is_empty() && info.key.starts_with("Super+"));
            assert_eq!(info.icon.chars().count(), 1);
        }
        assert_eq!(Layout::from_name("bstackhoriz"), Some(Layout::BstackHoriz));
        assert_eq!(Layout::from_name("nope"), None);
        assert!(Layout::Monocle.has_tabs() && Layout::Deck.has_tabs());
        assert!(!Layout::Tile.has_tabs());
    }

    #[test]
    fn nmaster_splits_master_column() {
        let boxes = tile_with_master(area(), 4, 2, 0.55, 8);
        assert_eq!(boxes.len(), 4);
        // Two full-height windows on the left, two stacked on the right.
        assert_eq!(boxes[0].h, boxes[1].h.min(boxes[1].h));
        assert!(boxes[2].x > boxes[0].x);
    }

    #[test]
    fn layout_cycles_all() {
        let mut l = Layout::Tile;
        for _ in 0..Layout::all().len() {
            l = l.next();
        }
        assert_eq!(l, Layout::Tile);
        assert_eq!(Layout::Tile.prev(), Layout::Scroll);
    }
}
