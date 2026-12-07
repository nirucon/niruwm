//! Wallpaper handling.
//!
//! Picks a picture and sets it through the first available X11 tool. Rotation
//! is driven by the WM's main loop, not a separate daemon, so starting or
//! stopping a session is enough to start and stop rotation.
//!
//! NIRUWM only owns the wallpaper when `[wallpaper] enabled = true`. When it
//! is off, another program may own the root background; running both would
//! make two programs fight over it.
//!
//! Every screen is set separately: the common settings apply to every screen
//! that has no `[[wallpaper.outputs]]` entry, and each picture is scaled to
//! that screen's own geometry. One picture is never stretched across the whole
//! desktop.

use crate::config::{Result, WallpaperConfig};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// One connected screen and where it sits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Output {
    /// RandR output name, e.g. `HDMI-1`.
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Output {
    /// `WxH+X+Y`, the geometry form the background tools understand.
    #[allow(dead_code)]
    pub fn geometry(&self) -> String {
        format!("{}x{}+{}+{}", self.width, self.height, self.x, self.y)
    }
}

/// Look up a program in PATH without spawning anything.
fn which(name: &str) -> bool {
    let Ok(path) = std::env::var("PATH") else {
        return false;
    };
    path.split(':')
        .filter(|p| !p.is_empty())
        .any(|dir| Path::new(dir).join(name).is_file())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tool {
    Feh,
    Hsetroot,
    Nitrogen,
    Xwallpaper,
    Xsetroot,
}

impl Tool {
    fn binary(self) -> &'static str {
        match self {
            Tool::Feh => "feh",
            Tool::Hsetroot => "hsetroot",
            Tool::Nitrogen => "nitrogen",
            Tool::Xwallpaper => "xwallpaper",
            Tool::Xsetroot => "xsetroot",
        }
    }

    /// Arguments for one image, scaled to one screen.
    ///
    /// `geometry` is `WxH+X+Y`. Every tool here places the picture on the
    /// screen it belongs to; `scale` is the NIRUX name (`fill`, `fit`,
    /// `stretch`, `center`).
    fn image_args(self, scale: &str, geometry: &str, path: &Path) -> Vec<String> {
        // The setters have no blurred fit: smart is fill for them.
        let scale = if scale == "smart" { "fill" } else { scale };
        let g = geometry.to_string();
        let p = path.display().to_string();
        let text = |args: &[&str], flags: bool| -> Vec<String> {
            let mut out: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            if flags || self == Tool::Feh {
                out.push("--no-fehbg".into());
            }
            // feh has no per-output selector. Its geometry-like argument is
            // interpreted as another image path, so pass only the image.
            if self != Tool::Feh {
                out.push(g.clone());
            }
            out.push(p.clone());
            out
        };
        match (self, scale) {
            // feh: one image per screen; `--no-fehbg` keeps the user's own
            // ~/.fehbg script from being overwritten on every refresh.
            (Tool::Feh, "fill") => text(&["--bg-fill"], true),
            (Tool::Feh, "fit") => text(&["--bg-max"], true),
            (Tool::Feh, "stretch") => text(&["--bg-scale"], true),
            (Tool::Feh, _) => text(&["--bg-center"], true),
            (Tool::Hsetroot, "fill") => text(&["-fill"], false),
            (Tool::Hsetroot, "fit") => text(&["-full"], false),
            (Tool::Hsetroot, "stretch") => text(&["-stretch"], false),
            (Tool::Hsetroot, _) => text(&["-center"], false),
            (Tool::Nitrogen, "fill") => text(&["--set-zoom-fill"], false),
            (Tool::Nitrogen, "fit") => text(&["--set-zoom"], false),
            (Tool::Nitrogen, "stretch") => text(&["--set-auto"], false),
            (Tool::Nitrogen, _) => text(&["--set-centered"], false),
            (Tool::Xwallpaper, "fill") => text(&["--zoom"], false),
            (Tool::Xwallpaper, "fit") => text(&["--maximize"], false),
            (Tool::Xwallpaper, "stretch") => text(&["--stretch"], false),
            (Tool::Xwallpaper, _) => text(&["--center"], false),
            (Tool::Xsetroot, _) => Vec::new(),
        }
    }

    /// Arguments that paint one screen in a solid colour.
    #[allow(dead_code)]
    fn colour_args(self, _geometry: &str, pixel: &str) -> Vec<String> {
        // Each tool has its own way to paint one screen with one colour.
        // `xsetroot` takes only a colour under `-solid` and rejects anything
        // else, so it is asked for the colour alone.
        match self {
            // feh has no colour-only mode: it needs at least one image, and
            // with none it scans the directory it was started in and fails.
            // A one-pixel image of the colour is the smallest honest input;
            // feh stretches it to the screen in `--bg-fill` mode.
            Tool::Feh => vec![
                "--no-fehbg".into(),
                "--image-bg".into(),
                pixel.into(),
                "--bg-fill".into(),
                solid_image(pixel).display().to_string(),
            ],
            Tool::Hsetroot => vec!["-solid".into(), pixel.into()],
            Tool::Nitrogen => vec![
                "--set-color".into(),
                pixel.into(),
                "--head".into(),
                "0".into(),
            ],
            Tool::Xwallpaper => vec!["--solid".into(), pixel.into()],
            Tool::Xsetroot => vec!["-solid".into(), pixel.into()],
        }
    }

    fn is_image_capable(self) -> bool {
        self != Tool::Xsetroot
    }
}

/// A 1x1 PNG in `colour` (`#rrggbb`), written under the state directory and
/// reused for every screen. Only an image-capable tool needs it; the others
/// take the colour directly.
fn solid_image(colour: &str) -> PathBuf {
    let hex: String = colour.trim_start_matches('#').chars().take(6).collect();
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).unwrap_or(0);
    let (r, g, b) = (byte(0), byte(2), byte(4));
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("niruwm");
    let path = dir.join(format!("solid-{r:02x}{g:02x}{b:02x}.png"));
    if path.is_file() {
        return path;
    }
    // RGBA, one pixel: signature, IHDR, IDAT (zlib-stored), IEND.
    let mut png: Vec<u8> = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut chunk = |kind: &[u8; 4], data: &[u8]| {
        png.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend_from_slice(data);
        png.extend_from_slice(&body);
        png.extend_from_slice(&crc32(&body).to_be_bytes());
    };
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&1u32.to_be_bytes());
    ihdr.extend_from_slice(&1u32.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA, default filters
    chunk(b"IHDR", &ihdr);
    let mut raw = vec![0u8, r, g, b, 0xff];
    // zlib: no compression, stored block.
    let mut zlib = vec![
        0x78,
        0x01,
        0x01,
        raw.len() as u8,
        0x00,
        !(raw.len() as u8),
        0xff,
    ];
    zlib.append(&mut raw);
    zlib.extend_from_slice(&adler32(&zlib[4..]).to_be_bytes());
    chunk(b"IDAT", &zlib);
    chunk(b"IEND", &[]);
    let _ = std::fs::create_dir_all(&dir);
    let temp = dir.join(format!(".solid-{}.{}.png", std::process::id(), r));
    if std::fs::write(&temp, &png).is_ok() {
        let _ = std::fs::rename(&temp, &path);
    }
    path
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for byte in data {
        a = (a + u32::from(*byte)) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

/// Tools in order of preference; the first that works wins.
const TOOLS: &[Tool] = &[Tool::Feh, Tool::Hsetroot, Tool::Nitrogen, Tool::Xwallpaper];

pub struct Wallpaper {
    cfg: WallpaperConfig,
    dir: PathBuf,
    mode: Mode,
    image: Option<PathBuf>,
    last_change: Instant,
    rotation: Duration,
    /// Explicit file list; empty means "every image in dir".
    files: Vec<PathBuf>,
    /// Current theme name, used when theme following is enabled.
    theme: String,
    /// Whether a theme change should apply that theme's default wallpaper.
    follow_theme: bool,
    /// Directory holding the NIRUX theme wallpapers.
    theme_dir: PathBuf,
    /// Screens to set: the last list the window manager read from RandR.
    outputs: Vec<Output>,
    /// One picture this process itself chose for the common picture, so
    /// rotation keeps showing it between ticks.
    rotation_image: Option<PathBuf>,
    /// A fixed-mode picture chosen on the first apply, kept for the session.
    fixed_image: Option<PathBuf>,
    /// How each screen ended up, in the order it was set.
    last: Vec<OutputState>,
    /// True once the screens were applied, so status can tell whether the
    /// running window manager has rendered anything at all.
    rendered: bool,
}

/// What one screen shows, and where that choice came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputPlan {
    pub output: String,
    /// `theme`, `image`, `colour` or `disabled`.
    pub kind: String,
    pub path: String,
    pub scale: String,
    /// `inherit` or `override`.
    pub source: String,
}

/// What actually reached one screen in the running session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputState {
    pub output: String,
    /// `theme`, `image`, `colour`, `failed` or `off`.
    pub kind: String,
    pub path: String,
    pub scale: String,
    pub source: String,
    /// Why the screen shows what it shows, when that needs saying.
    pub note: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Pick a different picture from the directory on every rotation.
    Random,
    /// Pick one picture and keep it.
    Fixed,
    /// Always use `file`.
    Single,
}

impl Wallpaper {
    pub fn new(cfg: &WallpaperConfig, theme: &str) -> Self {
        let mode = match cfg.mode.as_str() {
            "single" => Mode::Single,
            "fixed" => Mode::Fixed,
            _ => Mode::Random,
        };
        let image = if mode == Mode::Single && !cfg.file.is_empty() {
            Some(expand_home(&cfg.file))
        } else {
            None
        };
        Self {
            cfg: cfg.clone(),
            dir: expand_home(&cfg.dir),
            mode,
            image,
            last_change: Instant::now(),
            rotation: Duration::from_secs(u64::from(cfg.rotation_minutes) * 60),
            files: cfg.files.iter().map(|f| expand_home(f)).collect(),
            theme: theme.to_string(),
            follow_theme: cfg.follow_theme,
            theme_dir: expand_home(&cfg.theme_dir),
            outputs: Vec::new(),
            rotation_image: None,
            fixed_image: None,
            last: Vec::new(),
            rendered: false,
        }
    }

    /// Tell the wallpaper which screens exist. Called after every RandR read.
    pub fn set_outputs(&mut self, outputs: Vec<Output>) {
        self.outputs = outputs;
    }

    #[allow(dead_code)] // used by tests and by niructl through the shared module
    pub fn outputs(&self) -> &[Output] {
        &self.outputs
    }

    /// What the running session rendered, per screen. Empty until the first
    /// apply, so configuration alone is never reported as a rendered result.
    #[allow(dead_code)] // read by niructl once the WM publishes its state
    pub fn rendered(&self) -> &[OutputState] {
        &self.last
    }

    #[allow(dead_code)] // read by niructl once the WM publishes its state
    pub fn has_rendered(&self) -> bool {
        self.rendered
    }

    fn entry(&self, output: &str) -> Option<&crate::config::OutputWallpaper> {
        self.cfg
            .outputs
            .iter()
            .find(|o| o.output == output)
            .filter(|o| !o.is_inherit() || !o.scale.trim().is_empty())
    }

    pub fn effective_scale(&self, output: &str) -> String {
        self.entry(output)
            .map(|o| o.scale.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.cfg.scale.clone())
    }

    /// True when this screen shows whatever theme is selected.
    fn theme_enabled(&self, output: &str) -> bool {
        if !self.cfg.enabled || !self.cfg.follow_theme {
            return false;
        }
        match self.entry(output) {
            Some(o) => match o.mode.as_str() {
                "single" => false,
                "theme" => true,
                // An explicit picture on this screen wins; an entry that only
                // changes the scale still follows the theme.
                _ => o.file.trim().is_empty() && self.mode != Mode::Single,
            },
            None => self.mode != Mode::Single,
        }
    }

    /// The common picture, as this process knows it. In `single` mode it is
    /// the configured file; in `fixed` mode a file chosen once for the
    /// session; in `random` mode the picture rotation is showing.
    fn common_image(&self) -> Option<PathBuf> {
        match self.mode {
            Mode::Single => self.image.clone(),
            Mode::Fixed => self.fixed_image.clone().or_else(|| self.image.clone()),
            Mode::Random => self.rotation_image.clone(),
        }
    }

    /// The picture one screen shows: its own file when it has one, otherwise
    /// the theme picture when it follows the theme, otherwise the common
    /// picture. `None` means the theme has no picture and its colour is used.
    pub fn plan_for(&self, output: &str) -> (String, Option<PathBuf>) {
        if !self.cfg.enabled {
            return ("disabled".into(), None);
        }
        let entry = self.entry(output);
        if let Some(o) = entry {
            if !o.file.trim().is_empty() {
                return ("image".into(), Some(expand_home(&o.file)));
            }
            if o.mode == "theme" {
                return match self.theme_image() {
                    Some(path) => ("theme".into(), Some(path)),
                    None => ("colour".into(), None),
                };
            }
            if o.mode == "single" && self.mode != Mode::Single {
                return ("image".into(), self.pick());
            }
        }
        if self.theme_enabled(output) {
            return match self.theme_image() {
                Some(path) => ("theme".into(), Some(path)),
                None => ("colour".into(), None),
            };
        }
        match self.common_image() {
            Some(path) => ("image".into(), Some(path)),
            None => ("colour".into(), None),
        }
    }

    /// The plan for every screen, in screen order. Used by status and tests.
    #[allow(dead_code)] // used by tests and by niructl through the shared module
    pub fn plan(&self) -> Vec<OutputPlan> {
        self.outputs
            .iter()
            .map(|out| {
                let (kind, path) = self.plan_for(&out.name);
                OutputPlan {
                    output: out.name.clone(),
                    kind,
                    path: path
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(String::new),
                    scale: self.effective_scale(&out.name),
                    source: if self.entry(&out.name).is_some() {
                        "override".into()
                    } else {
                        "inherit".into()
                    },
                }
            })
            .collect()
    }

    /// Apply the current theme's wallpaper on the screens that follow it.
    ///
    /// Screens with an explicit picture keep it. Returns the theme picture
    /// when there is one, `None` otherwise.
    pub fn apply_theme(&mut self) -> Result<Option<PathBuf>> {
        if !self.cfg.enabled || !self.cfg.follow_theme || self.mode == Mode::Single {
            return Ok(None);
        }
        let path = self.theme_image();
        if path.is_none() {
            eprintln!(
                "niruwm: no wallpaper image for theme {}; using the theme background colour. \
                 Install the wallpaper set with `nirux wallpapers download`, or pick one in the launcher.",
                self.theme
            );
            // A session picture chosen earlier belongs to the theme it was
            // chosen for. Keeping it here would repaint the previous theme's
            // picture while the colour was supposed to take over.
            self.fixed_image = None;
            self.rotation_image = None;
        } else if self.mode == Mode::Fixed {
            self.fixed_image = path.clone();
        }
        self.last_change = Instant::now();
        // Screens that keep their own picture are re-set here too, so a theme
        // change never disturbs them and a reconnect picks them up again.
        self.apply_all()?;
        Ok(path)
    }

    /// Update the theme and apply what follows it.
    pub fn set_theme(&mut self, theme: &str) -> Result<Option<PathBuf>> {
        self.theme = theme.to_string();
        self.apply_theme()
    }

    /// First theme picture found for the current theme, in the configured
    /// directory, the XDG Pictures directory, then the English default.
    pub fn theme_image(&self) -> Option<PathBuf> {
        let slug = self.theme.strip_prefix("niru-").unwrap_or(&self.theme);
        if slug.is_empty() {
            return None;
        }
        let mut roots = vec![self.theme_dir.clone()];
        // Older installations may have written the English ~/Pictures default
        // while the user's XDG Pictures directory is localized (Bilder, Kuvat,
        // ...). Follow the actual user-dirs.dirs before giving up.
        if let Some(pictures) = configured_pictures_dir() {
            roots.push(pictures.join("Wallpapers/NIRU"));
        }
        roots.push(expand_home("~/Pictures/Wallpapers/NIRU"));
        roots.dedup();
        // A Signature picture wins when that style is chosen; every root is
        // searched for it before the artwork, so an artwork in an earlier
        // root never hides the chosen style.
        let mut names = Vec::new();
        if self.cfg.theme_style == "signature" {
            for suffix in ["4k.png", "8k.png", "png"] {
                names.push(format!("nirux-wallpaper-signature-{slug}-{suffix}"));
            }
        }
        for suffix in ["4k.png", "8k.png", "png", "jpg", "jpeg", "webp", "bmp"] {
            names.push(format!("nirux-wallpaper-{slug}-{suffix}"));
        }
        for name in &names {
            for root in &roots {
                let candidate = root.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        None
    }

    /// Apply the wallpaper now and return the picture at least one screen
    /// shows. Screens that follow the theme keep the theme picture.
    pub fn apply(&mut self) -> Result<Option<PathBuf>> {
        if !self.cfg.enabled {
            return Ok(None);
        }
        if self.mode == Mode::Single {
            self.image = if self.cfg.file.is_empty() {
                None
            } else {
                Some(expand_home(&self.cfg.file))
            };
        }
        // Following the theme decides the picture even when the theme has
        // none: its colour is then the answer. Falling through to the
        // session's own picture would show the wallpaper of a previous theme.
        if self.follow_theme && self.mode != Mode::Single {
            return self.apply_theme();
        }
        match self.mode {
            Mode::Single => {}
            Mode::Fixed => {
                if self.fixed_image.is_none() {
                    self.fixed_image = self.image.clone().or_else(|| self.pick());
                }
            }
            Mode::Random => {
                if self.rotation_image.is_none() {
                    self.rotation_image = self.pick();
                }
            }
        }
        self.last_change = Instant::now();
        self.apply_all()
    }

    /// Choose a new common picture and set every screen.
    fn rotate(&mut self) -> Result<()> {
        self.fixed_image = None;
        self.rotation_image = self.pick();
        self.last_change = Instant::now();
        self.apply_all()?;
        Ok(())
    }

    /// When [`Wallpaper::tick`] has something to do next, if ever.
    pub fn next_due(&self) -> Option<Instant> {
        if !self.cfg.enabled || self.mode == Mode::Single || self.rotation.is_zero() {
            return None;
        }
        Some(self.last_change + self.rotation)
    }

    /// Called from the event loop; rotates when the interval has passed.
    ///
    /// Returns `true` when the wallpaper changed, so the caller can log it.
    pub fn tick(&mut self) -> bool {
        if !self.cfg.enabled || self.mode == Mode::Single || self.rotation.is_zero() {
            return false;
        }
        if self.last_change.elapsed() < self.rotation {
            return false;
        }
        // Fixed mode keeps its picture; only the timer is reset.
        if self.mode == Mode::Fixed {
            self.last_change = Instant::now();
            return false;
        }
        let _ = self.rotate();
        true
    }

    fn pick(&self) -> Option<PathBuf> {
        // An explicit list wins over the directory.
        if !self.files.is_empty() {
            let seed = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as usize)
                .unwrap_or(0);
            return Some(self.files[seed % self.files.len()].clone());
        }
        let mut files: Vec<PathBuf> = fs::read_dir(&self.dir)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .filter(|p| is_image(p))
            .collect();
        if files.is_empty() {
            return None;
        }
        files.sort();
        // Deterministic pseudo-random choice: the time and the process id
        // change between rotations, which is enough variety without pulling in
        // a random number generator.
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as usize)
            .unwrap_or(0)
            ^ std::process::id() as usize;
        Some(files[seed % files.len()].clone())
    }

    fn theme_colour(&self) -> String {
        let colour = crate::config::Theme::load(&self.theme)
            .map(|t| t.background)
            .unwrap_or_else(|_| "0f0f10".to_string());
        format!("#{colour}")
    }

    /// Set every screen. One screen that cannot be set is reported but does
    /// not stop the others, because a hotplugged screen must never leave the
    /// rest of the desktop without a background.
    pub fn apply_all(&mut self) -> Result<Option<PathBuf>> {
        self.last.clear();
        self.rendered = true;
        if !self.cfg.enabled {
            return Ok(None);
        }
        if self.outputs.is_empty() {
            // Without RandR information there is no per-output assignment to
            // make; preserve the single-screen fallback.
            let (kind, path) = self.plan_for("");
            if let Some(path) = &path {
                set_single_image(path, &self.cfg.scale)?;
                return Ok(Some(path.clone()));
            }
            debug_assert_eq!(kind, "colour");
            return Ok(None);
        }
        let colour = self.theme_colour();
        let mut used = None;
        let mut failures: Vec<String> = Vec::new();
        let mut files = Vec::new();
        let mut placed: Vec<(Output, PathBuf)> = Vec::new();
        for out in self.outputs.clone() {
            let (kind, path) = self.plan_for(&out.name);
            let scale = self.effective_scale(&out.name);
            let mut state = OutputState {
                output: out.name.clone(),
                kind: kind.clone(),
                path: path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default(),
                scale: scale.clone(),
                source: if self.entry(&out.name).is_some() {
                    "override".into()
                } else {
                    "inherit".into()
                },
                note: String::new(),
            };
            let prepared = prepare_output(&out, path.as_deref(), &scale, &colour);
            match prepared {
                Ok(file) => {
                    if state.kind == "colour" {
                        state.path = colour.clone();
                    }
                    used = path.clone().or(used);
                    placed.push((out.clone(), file.clone()));
                    files.push(file);
                }
                Err(error) => {
                    state.kind = "failed".into();
                    state.note = error.to_string();
                    failures.push(format!("{}: {error}", out.name));
                    let solid = solid_image(&colour);
                    placed.push((out.clone(), solid.clone()));
                    files.push(solid);
                }
            }
            self.last.push(state);
        }
        if !files.is_empty() {
            // One picture the size of the whole screen area, each monitor's
            // part at its own position, set pixel for pixel. feh hands its
            // files to monitors in Xinerama order, which is not always the
            // RandR order (seen on arch: the laptop's 1920x1200 picture was
            // stretched over a 3440x1440 monitor and the reverse).
            let root = compose_root(&placed, &colour);
            let result = match &root {
                Some(root) => set_root_image(root),
                None => set_prepared(&files),
            };
            let mut keep = files.clone();
            keep.extend(root);
            prune_cache(&keep);
            if let Err(error) = result {
                for state in &mut self.last {
                    state.kind = "failed".into();
                    state.note = format!("{error}");
                }
                return Err(format!("could not set the wallpaper: {error}").into());
            }
        }
        for failure in failures {
            eprintln!("niruwm: wallpaper: {failure}");
        }
        Ok(used)
    }
}

fn wallpaper_cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("niruwm/wallpaper")
}

/// Render one output to an exact output-sized PNG. feh then assigns one file
/// per monitor, so distinct pictures and scales no longer overwrite each other.
fn prepare_output(
    out: &Output,
    source: Option<&Path>,
    scale: &str,
    colour: &str,
) -> Result<PathBuf> {
    let dir = wallpaper_cache_dir();
    fs::create_dir_all(&dir)?;
    let (size, changed) = source
        .and_then(|path| {
            fs::metadata(path).ok().map(|meta| {
                (
                    meta.len(),
                    meta.modified()
                        .ok()
                        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|duration| duration.as_nanos())
                        .unwrap_or(0),
                )
            })
        })
        .unwrap_or((0, 0));
    let key = format!(
        "{}|{}|{}x{}|{}|{}|{}|{}",
        source
            .map(|path| path.display().to_string())
            .unwrap_or_default(),
        scale,
        out.width,
        out.height,
        size,
        changed,
        colour,
        out.name
    );
    let digest = Sha256::digest(key.as_bytes());
    let path = dir.join(format!("{digest:x}.png"));
    if path.is_file() {
        return Ok(path);
    }
    let Some(source) = source else {
        return Ok(solid_image(colour));
    };
    let background = colour.trim_start_matches('#');
    // ffmpeg is already a NIRUX runtime dependency. Use it instead of adding a
    // second image tool: compose each monitor to an exact output-sized PNG.
    if which("ffmpeg") {
        let (w, h) = (out.width, out.height);
        let smart_fill = scale == "smart"
            && image_size(source).is_some_and(|(iw, ih)| smart_fills(iw, ih, w, h));
        let scale = if smart_fill { "fill" } else { scale };
        let filter = match scale {
            // The whole picture, sharp in the middle, over a blurred and
            // slightly darker copy of itself that fills the screen: no bars,
            // no stretching and nothing important cut off, on any shape.
            "smart" => format!(
                "split[a][b];[a]scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h},boxblur=luma_radius=min(h\\,w)/20:luma_power=2,eq=brightness=-0.08[bg];[b]scale={w}:{h}:force_original_aspect_ratio=decrease[fg];[bg][fg]overlay=(W-w)/2:(H-h)/2"
            ),
            "fill" => format!(
                "scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}"
            ),
            "fit" => format!(
                "scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=0x{background}"
            ),
            "stretch" => format!("scale={w}:{h}"),
            _ => format!(
                "scale=w='min(iw,{w})':h='min(ih,{h})',pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=0x{background}"
            ),
        };
        let status = std::process::Command::new("timeout")
            .args(["20", "ffmpeg", "-nostdin", "-loglevel", "error", "-y", "-i"])
            .arg(source)
            .args(["-vf", &filter, "-frames:v", "1"])
            .arg(&path)
            .stdin(std::process::Stdio::null())
            .status()
            .map_err(|error| format!("cannot start ffmpeg: {error}"))?;
        if !status.success() {
            return Err(format!("ffmpeg rejected {} with {status}", source.display()).into());
        }
        return Ok(path);
    }
    if which("convert") {
        let width = out.width.to_string();
        let height = out.height.to_string();
        let geometry = format!("{width}x{height}");
        let mut args: Vec<String> = vec![source.display().to_string()];
        match scale {
            "fill" | "smart" => args.extend([
                "-resize".into(),
                format!("{geometry}^"),
                "-gravity".into(),
                "center".into(),
                "-extent".into(),
                geometry.clone(),
            ]),
            "fit" => args.extend([
                "-resize".into(),
                geometry.clone(),
                "-gravity".into(),
                "center".into(),
                "-background".into(),
                format!("#{background}"),
                "-extent".into(),
                geometry.clone(),
            ]),
            "stretch" => args.extend(["-resize".into(), format!("{geometry}!")]),
            _ => args.extend([
                "-gravity".into(),
                "center".into(),
                "-background".into(),
                format!("#{background}"),
                "-extent".into(),
                geometry.clone(),
            ]),
        }
        args.push(path.display().to_string());
        let status = std::process::Command::new("timeout")
            .args(["10", "convert"])
            .args(&args)
            .stdin(std::process::Stdio::null())
            .status()
            .map_err(|error| format!("cannot start convert: {error}"))?;
        if !status.success() {
            return Err(format!("convert rejected {} with {status}", source.display()).into());
        }
        return Ok(path);
    }
    Err("ffmpeg or ImageMagick convert is required for per-output wallpapers".into())
}

/// Smart scaling crops when the shapes are close (16:9 on 16:10 loses a
/// sliver) and shows the whole picture over a blurred copy when they are far
/// apart (16:9 on 21:9 or on a portrait screen would lose a quarter or more).
fn smart_fills(iw: u32, ih: u32, ow: u32, oh: u32) -> bool {
    if iw == 0 || ih == 0 || ow == 0 || oh == 0 {
        return true;
    }
    let ri = iw as f64 / ih as f64;
    let ro = ow as f64 / oh as f64;
    let r = if ri > ro { ri / ro } else { ro / ri };
    r <= 1.2
}

/// Width and height of a picture, through ffprobe (part of ffmpeg).
fn image_size(path: &Path) -> Option<(u32, u32)> {
    let out = std::process::Command::new("timeout")
        .args([
            "5",
            "ffprobe",
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let (w, h) = text.trim().split_once(',')?;
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
}

/// Keep the wallpaper cache small: the pictures in use and the newest few
/// (a rotating wallpaper would otherwise add files for ever).
fn prune_cache(keep: &[PathBuf]) {
    let dir = wallpaper_cache_dir();
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "png") && !keep.contains(p))
        .filter_map(|p| Some((fs::metadata(&p).ok()?.modified().ok()?, p)))
        .collect();
    files.sort_by_key(|a| std::cmp::Reverse(a.0));
    for (_, p) in files.into_iter().skip(24) {
        let _ = fs::remove_file(p);
    }
}

/// Compose the prepared per-monitor pictures into one image covering the
/// bounding box of all monitors (gaps in the theme colour). None when ffmpeg
/// is missing or fails, so the caller falls back to feh's per-monitor files.
fn compose_root(placed: &[(Output, PathBuf)], colour: &str) -> Option<PathBuf> {
    if placed.is_empty() || !which("ffmpeg") {
        return None;
    }
    let w = placed
        .iter()
        .map(|(o, _)| o.x.max(0) as u32 + o.width)
        .max()?;
    let h = placed
        .iter()
        .map(|(o, _)| o.y.max(0) as u32 + o.height)
        .max()?;
    let mut key = format!("root|{w}x{h}|{colour}");
    for (o, f) in placed {
        key.push_str(&format!("|{}+{}+{}", f.display(), o.x, o.y));
    }
    let dir = wallpaper_cache_dir();
    fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!("root-{:x}.png", Sha256::digest(key.as_bytes())));
    if path.is_file() {
        return Some(path);
    }
    let background = colour.trim_start_matches('#');
    let mut cmd = std::process::Command::new("timeout");
    cmd.args([
        "20",
        "ffmpeg",
        "-nostdin",
        "-loglevel",
        "error",
        "-y",
        "-f",
        "lavfi",
        "-i",
    ])
    .arg(format!("color=c=0x{background}:s={w}x{h}"));
    for (_, f) in placed {
        cmd.arg("-i").arg(f);
    }
    let mut graph = String::new();
    let mut last = "0:v".to_string();
    for (i, (o, _)) in placed.iter().enumerate() {
        let next = format!("r{i}");
        graph.push_str(&format!(
            "[{last}][{}:v]overlay={}:{}[{next}];",
            i + 1,
            o.x.max(0),
            o.y.max(0)
        ));
        last = next;
    }
    graph.pop();
    let ok = cmd
        .args([
            "-filter_complex",
            &graph,
            "-map",
            &format!("[{last}]"),
            "-frames:v",
            "1",
        ])
        .arg(&path)
        .stdin(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok && path.is_file() {
        Some(path)
    } else {
        let _ = fs::remove_file(&path);
        None
    }
}

/// Set a picture the exact size of the root window, unscaled, ignoring
/// Xinerama, so no monitor ever gets another monitor's part.
fn set_root_image(path: &Path) -> Result<()> {
    if !which("feh") {
        return Err("feh is required for per-output wallpapers".into());
    }
    let status = std::process::Command::new("timeout")
        .args(["10", "feh", "--no-fehbg", "--no-xinerama", "--bg-tile"])
        .arg(path)
        .stdin(std::process::Stdio::null())
        .status()
        .map_err(|error| format!("cannot start feh: {error}"))?;
    if !status.success() {
        return Err(format!("feh failed with {status}").into());
    }
    Ok(())
}

/// Set one prepared file per Xinerama/RandR monitor in one bounded operation.
fn set_prepared(files: &[PathBuf]) -> Result<()> {
    if files.is_empty() {
        return Ok(());
    }
    if !which("feh") {
        return Err("feh is required for per-output wallpapers".into());
    }
    let mut command = std::process::Command::new("timeout");
    command.args(["10", "feh", "--no-fehbg", "--bg-scale"]);
    for file in files {
        command.arg(file);
    }
    let status = command
        .stdin(std::process::Stdio::null())
        .status()
        .map_err(|error| format!("cannot start feh: {error}"))?;
    if !status.success() {
        return Err(format!("feh failed with {status}").into());
    }
    Ok(())
}

/// Set one picture on zero or more screens.
///
/// Whole-screen fallback when RandR reports no active output.
fn set_single_image(path: &Path, scale: &str) -> Result<()> {
    let mut failures = Vec::new();
    for tool in TOOLS.iter().copied().filter(|t| t.is_image_capable()) {
        if !which(tool.binary()) {
            continue;
        }
        let args = tool.image_args(scale, "0x0+0+0", path);
        eprintln!("niruwm: wallpaper: {} {}", tool.binary(), args.join(" "));
        match std::process::Command::new(tool.binary())
            .args(&args)
            .status()
        {
            Ok(status) if status.success() => return Ok(()),
            Ok(status) => failures.push(format!("{}: {status}", tool.binary())),
            Err(e) => failures.push(format!("{}: {e}", tool.binary())),
        }
    }
    if failures.is_empty() {
        return Err(
            "no wallpaper image setter available; install feh, hsetroot, nitrogen or xwallpaper"
                .into(),
        );
    }
    Err(format!(
        "could not set wallpaper {}: {}",
        path.display(),
        failures.join("; ")
    )
    .into())
}

fn configured_pictures_dir() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
        });
    let text = fs::read_to_string(config.join("user-dirs.dirs")).ok()?;
    for line in text.lines() {
        let Some(value) = line.strip_prefix("XDG_PICTURES_DIR=") else {
            continue;
        };
        let value = value.trim().trim_matches('"');
        if value.is_empty() || value == "$HOME/Desktop" {
            return None;
        }
        let home = std::env::var("HOME").unwrap_or_default();
        return Some(PathBuf::from(value.replace("$HOME", &home)));
    }
    None
}

fn is_image(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some("jpg" | "jpeg" | "png" | "webp" | "bmp")
    )
}

fn expand_home(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/") {
        let home = std::env::var("HOME").unwrap_or_default();
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::OutputWallpaper;
    use std::fs::File;

    fn tmpdir(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("niruwm-wp-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn config(dir: &Path) -> WallpaperConfig {
        WallpaperConfig {
            enabled: true,
            dir: dir.display().to_string(),
            theme_dir: dir.display().to_string(),
            ..WallpaperConfig::default()
        }
    }

    /// Each tool must be given only arguments it accepts. `xsetroot -solid`
    /// rejects anything after the colour, which left a theme without a
    /// wallpaper unpainted and only a failing command in the session log.
    #[test]
    fn smart_crops_close_shapes_and_blurs_far_ones() {
        // 16:9 picture
        assert!(smart_fills(3840, 2160, 1920, 1080)); // same shape
        assert!(smart_fills(3840, 2160, 1920, 1200)); // 16:10
        assert!(!smart_fills(3840, 2160, 3440, 1440)); // 21:9 ultrawide
        assert!(!smart_fills(3840, 2160, 1080, 1920)); // portrait
        assert!(!smart_fills(3840, 2160, 5120, 1440)); // 32:9
        assert!(smart_fills(0, 0, 1920, 1080));
    }

    #[test]
    fn monitors_get_their_own_part_of_one_root_picture() {
        if !which("ffmpeg") {
            return;
        }
        let dir = tmpdir("compose");
        std::env::set_var("XDG_STATE_HOME", &dir);
        let red = dir.join("red.png");
        let blue = dir.join("blue.png");
        for (f, c) in [(&red, "red"), (&blue, "blue")] {
            let ok = std::process::Command::new("ffmpeg")
                .args(["-nostdin", "-loglevel", "error", "-y", "-f", "lavfi", "-i"])
                .arg(format!("color=c={c}:s=64x32"))
                .args(["-frames:v", "1"])
                .arg(f)
                .status()
                .unwrap()
                .success();
            assert!(ok);
        }
        // A wide monitor on top, a smaller one below and to the right, as on
        // the laptop with an ultrawide screen.
        let wide = Output {
            name: "DP-1".into(),
            x: 0,
            y: 0,
            width: 64,
            height: 32,
        };
        let low = Output {
            name: "eDP-1".into(),
            x: 16,
            y: 32,
            width: 32,
            height: 20,
        };
        let a = prepare_output(&wide, Some(&red), "smart", "#000000").unwrap();
        let b = prepare_output(&low, Some(&blue), "smart", "#000000").unwrap();
        let root = compose_root(&[(low.clone(), b), (wide.clone(), a)], "#000000").unwrap();
        let decoder = png::Decoder::new(std::fs::File::open(&root).unwrap());
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (64, 52));
        let px = |x: usize, y: usize| {
            let n = info.color_type.samples();
            let i = (y * info.width as usize + x) * n;
            (buf[i], buf[i + 1], buf[i + 2])
        };
        let (r, _, bl) = px(32, 10);
        assert!(r > 200 && bl < 60, "wide monitor is red: {:?}", px(32, 10));
        let (r, _, bl) = px(30, 42);
        assert!(bl > 200 && r < 60, "low monitor is blue: {:?}", px(30, 42));
        let (r, g, bl) = px(2, 48);
        assert!(r < 20 && g < 20 && bl < 20, "the gap is the theme colour");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_colour_is_painted_with_arguments_each_tool_accepts() {
        assert_eq!(
            Tool::Xsetroot.colour_args("1920x1080+0+0", "#141414"),
            vec!["-solid", "#141414"]
        );
        // The image path depends on XDG_STATE_HOME/HOME, which other tests
        // change while this one runs; only its file name is fixed.
        let feh = Tool::Feh.colour_args("1920x1080+0+0", "#141414");
        assert_eq!(
            feh[..4],
            ["--no-fehbg", "--image-bg", "#141414", "--bg-fill"]
        );
        assert_eq!(feh.len(), 5);
        assert!(feh[4].ends_with("/niruwm/solid-141414.png"), "{feh:?}");
        for tool in TOOLS {
            let args = tool.colour_args("1920x1080+0+0", "#141414");
            assert!(
                args.iter().any(|a| a == "#141414"),
                "{} does not receive the colour: {args:?}",
                tool.binary()
            );
        }
    }

    #[test]
    fn signature_style_prefers_the_signature_picture() {
        let dir = std::env::temp_dir().join(format!("niruwm-sig-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        File::create(dir.join("nirux-wallpaper-nord-4k.png")).unwrap();
        let mut cfg = WallpaperConfig {
            enabled: true,
            theme_dir: dir.display().to_string(),
            ..WallpaperConfig::default()
        };
        // Signature chosen but missing here: the artwork is used, unless the
        // machine running the test has signature pictures in its own
        // wallpaper folders (they are searched too).
        cfg.theme_style = "signature".into();
        let chosen = Wallpaper::new(&cfg, "niru-nord").theme_image();
        assert!(
            chosen == Some(dir.join("nirux-wallpaper-nord-4k.png"))
                || chosen
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .is_some_and(|n| n.to_string_lossy().contains("signature-nord")),
            "{chosen:?}"
        );
        File::create(dir.join("nirux-wallpaper-signature-nord-4k.png")).unwrap();
        assert_eq!(
            Wallpaper::new(&cfg, "niru-nord").theme_image(),
            Some(dir.join("nirux-wallpaper-signature-nord-4k.png"))
        );
        // Art keeps the artwork even when a Signature picture exists.
        cfg.theme_style = "art".into();
        assert_eq!(
            Wallpaper::new(&cfg, "niru-nord").theme_image(),
            Some(dir.join("nirux-wallpaper-nord-4k.png"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn theme_wallpaper_uses_the_theme_slug() {
        let dir = tmpdir("slug");
        File::create(dir.join("nirux-wallpaper-nord-4k.png")).unwrap();
        File::create(dir.join("nirux-wallpaper-nord-8k.png")).unwrap();
        let mut cfg = config(&dir);
        cfg.theme_dir = dir.display().to_string();
        let w = Wallpaper::new(&cfg, "niru-nord");
        assert_eq!(
            w.theme_image(),
            Some(dir.join("nirux-wallpaper-nord-4k.png"))
        );
        let mut w = Wallpaper::new(&cfg, "niru-mytheme");
        File::create(dir.join("nirux-wallpaper-mytheme-4k.png")).unwrap();
        assert_eq!(
            w.theme_image(),
            Some(dir.join("nirux-wallpaper-mytheme-4k.png"))
        );
        let mut cfg = config(&dir);
        cfg.theme_dir = dir.display().to_string();
        w = Wallpaper::new(&cfg, "niru-test-missing-wallpaper");
        assert_eq!(w.theme_image(), None);
        fs::remove_dir_all(&dir).ok();
    }

    /// A theme that ships no wallpaper must show its colour, not the picture
    /// the previous theme chose. `fixed` mode caches that picture for the
    /// session, and the cache belongs to the theme it was chosen for.
    #[test]
    fn a_theme_without_a_picture_forgets_the_previous_picture() {
        let dir = tmpdir("no-picture");
        File::create(dir.join("nirux-wallpaper-nord-4k.png")).unwrap();
        let mut cfg = config(&dir);
        cfg.mode = "fixed".into();
        let mut w = Wallpaper::new(&cfg, "niru-nord");
        // No display here, so `apply_theme` stops at the setter; the picture it
        // would use is what this test is about.
        let _ = w.set_theme("niru-nord");
        assert_eq!(
            w.common_image(),
            Some(dir.join("nirux-wallpaper-nord-4k.png")),
            "the theme with a picture is shown"
        );
        // A full apply must keep following the theme instead of picking a
        // session picture; the colour is then what the screen shows.
        let _ = w.set_theme("niru-test-missing-wallpaper");
        assert_eq!(w.common_image(), None, "apply picked a picture again");
        assert_eq!(
            w.common_image(),
            None,
            "the old theme's picture must not stand in for the colour"
        );
        assert_eq!(
            w.plan_for("eDP-1").0,
            "colour",
            "the screen paints the theme colour"
        );
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_screen_entry_overrides_only_that_screen() {
        let dir = tmpdir("outputs");
        File::create(dir.join("nirux-wallpaper-nord-4k.png")).unwrap();
        let mut cfg = config(&dir);
        cfg.outputs = vec![OutputWallpaper {
            output: "DP-1".into(),
            mode: "single".into(),
            file: dir.join("mine.png").display().to_string(),
            scale: "fit".into(),
        }];
        let w = Wallpaper::new(&cfg, "niru-nord");
        assert!(!w.theme_enabled("DP-1"));
        assert!(w.theme_enabled("eDP-1"));
        assert_eq!(w.effective_scale("DP-1"), "fit");
        assert_eq!(w.effective_scale("eDP-1"), "smart");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn theme_override_keeps_the_theme_on_one_screen() {
        let dir = tmpdir("theme-output");
        let mut cfg = config(&dir);
        cfg.mode = "single".into();
        cfg.file = "/tmp/own.png".into();
        cfg.outputs = vec![OutputWallpaper {
            output: "HDMI-1".into(),
            mode: "theme".into(),
            file: String::new(),
            scale: String::new(),
        }];
        let w = Wallpaper::new(&cfg, "niru-nord");
        assert!(
            w.theme_enabled("HDMI-1"),
            "theme override follows the theme"
        );
        assert!(!w.theme_enabled("eDP-1"), "the common single image wins");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn duplicate_or_unknown_output_settings_are_rejected() {
        let mut cfg = WallpaperConfig {
            outputs: vec![
                OutputWallpaper {
                    output: "DP-1".into(),
                    mode: "bogus".into(),
                    ..OutputWallpaper::default()
                },
                OutputWallpaper {
                    output: "DP-1".into(),
                    ..OutputWallpaper::default()
                },
            ],
            ..WallpaperConfig::default()
        };
        assert!(crate::config::Config {
            wallpaper: cfg.clone(),
            ..Default::default()
        }
        .validate()
        .is_err());
        cfg.outputs = vec![OutputWallpaper {
            output: "eDP/1".into(),
            ..OutputWallpaper::default()
        }];
        assert!(crate::config::Config {
            wallpaper: cfg,
            ..Default::default()
        }
        .validate()
        .is_err());
    }

    #[test]
    fn every_tool_gets_this_screens_geometry() {
        let out = Output {
            name: "DP-1".into(),
            x: 1920,
            y: -40,
            width: 1080,
            height: 1920,
        };
        let path = Path::new("/w/a b.png");
        for tool in TOOLS {
            for scale in ["fill", "fit", "stretch", "center"] {
                let args = tool.image_args(scale, &out.geometry(), path);
                if *tool == Tool::Feh {
                    assert!(
                        !args.iter().any(|a| a == "1080x1920+1920+-40"),
                        "feh treats geometry as an image path"
                    );
                } else {
                    assert!(
                        args.iter().any(|a| a == "1080x1920+1920+-40"),
                        "{tool:?} {scale}"
                    );
                }
                assert!(args.iter().any(|a| a == "/w/a b.png"));
            }
        }
    }

    #[test]
    fn an_empty_or_inherit_entry_is_not_an_override() {
        assert!(OutputWallpaper::default().is_inherit());
        let scaled = OutputWallpaper {
            scale: "fit".into(),
            ..OutputWallpaper::default()
        };
        assert!(scaled.is_inherit());
        let theme = OutputWallpaper {
            mode: "theme".into(),
            ..OutputWallpaper::default()
        };
        assert!(!theme.is_inherit());
    }

    #[test]
    fn a_reload_keeps_each_screens_own_picture() {
        // A reload with no fake setter is checked through the plan: the own
        // picture wins on its screen and the theme on the other one.
        let cfg = WallpaperConfig {
            enabled: true,
            follow_theme: true,
            outputs: vec![OutputWallpaper {
                output: "DP-1".into(),
                mode: "single".into(),
                file: "/w/own.png".into(),
                scale: String::new(),
            }],
            ..WallpaperConfig::default()
        };
        let mut w = Wallpaper::new(&cfg, "niru-test-missing-wallpaper");
        w.set_outputs(vec![
            Output {
                name: "eDP-1".into(),
                x: 0,
                y: 0,
                width: 1600,
                height: 900,
            },
            Output {
                name: "DP-1".into(),
                x: 1600,
                y: 0,
                width: 1080,
                height: 1920,
            },
        ]);
        // Missing theme pictures fall back to the theme colour, which makes
        // the apply harmless without a background tool.
        let plan = w.plan();
        assert_eq!(plan[0].kind, "colour");
        assert_eq!(plan[1].kind, "image");
        assert!(plan[1].path.ends_with("own.png"));
    }

    #[test]
    fn a_screen_that_reappears_keeps_its_picture_between_changes() {
        let cfg = WallpaperConfig {
            enabled: true,
            outputs: vec![OutputWallpaper {
                output: "HDMI-1".into(),
                mode: "single".into(),
                file: "/w/a.png".into(),
                scale: String::new(),
            }],
            ..WallpaperConfig::default()
        };
        let mut w = Wallpaper::new(&cfg, "niru-nord");
        // Before the screen exists the remembered list is empty; when it
        // appears it is planned from its saved entry.
        w.set_outputs(vec![Output {
            name: "HDMI-1".into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        }]);
        let plan = w.plan();
        assert_eq!(plan[0].kind, "image");
        assert!(plan[0].path.ends_with("a.png"));
    }
}
