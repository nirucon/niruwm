//! Reading the physical screens from RandR.
//!
//! Only the monitor list is taken from RandR; the rest of the window manager
//! works in plain screen coordinates that the monitor list maps back to a
//! screen. That keeps the tiling code free of protocol details.

use crate::{
    layout::Rect,
    monitor::{self, Monitor, MonitorConfig},
    wallpaper::Output as WallpaperOutput,
};
use x11rb::{protocol::randr::ConnectionExt as _, rust_connection::RustConnection};

/// Query the connected outputs and build the monitor list.
///
/// A server without RandR, or one that reports no active outputs, falls back to
/// a single monitor covering the whole screen: the window manager keeps working
/// instead of refusing to start.
pub fn read(
    c: &RustConnection,
    root: x11rb::protocol::xproto::Window,
    screen_w: u16,
    screen_h: u16,
    cfg: &MonitorConfig,
) -> (Vec<Monitor>, bool) {
    // The automated acceptance run supplies a layout so a plain Xvfb server
    // can exercise real cross-monitor moves. An ordinary session never sets
    // the variable and always reads RandR.
    if let Some(outputs) = emulated_monitors() {
        return monitor::build(outputs, cfg);
    }
    // RandR 1.5 monitors first: mirrored outputs are one monitor, and
    // `xrandr --setmonitor` can split a wide output in two. A server without
    // RandR 1.5 answers with its CRTCs, as before.
    let outputs = match read_monitors(c, root).or_else(|| read_crtc_monitors(c, root)) {
        Some(o) if !o.is_empty() => o,
        _ => Vec::new(),
    };
    if outputs.is_empty() {
        let (m, many) = monitor::build(
            vec![(
                "screen".into(),
                Rect {
                    x: 0,
                    y: 0,
                    w: screen_w,
                    h: screen_h,
                },
                true,
            )],
            cfg,
        );
        return (m, many);
    }
    monitor::build(outputs, cfg)
}

/// The monitors of RandR 1.5 (`GetMonitors`), named after their outputs or
/// as `xrandr --setmonitor` named them. `None` when the server has no RandR
/// 1.5, or reports no monitors.
fn read_monitors(
    c: &RustConnection,
    root: x11rb::protocol::xproto::Window,
) -> Option<Vec<(String, Rect, bool)>> {
    let version = c.randr_query_version(1, 5).ok()?.reply().ok()?;
    if (version.major_version, version.minor_version) < (1, 5) {
        return None;
    }
    let reply = c.randr_get_monitors(root, true).ok()?.reply().ok()?;
    let cookies: Vec<_> = reply
        .monitors
        .iter()
        .map(|m| x11rb::protocol::xproto::ConnectionExt::get_atom_name(c, m.name).ok())
        .collect();
    let mut out = Vec::new();
    for (m, cookie) in reply.monitors.iter().zip(cookies) {
        if m.width == 0 || m.height == 0 {
            continue;
        }
        let Some(name) = cookie
            .and_then(|cookie| cookie.reply().ok())
            .map(|r| String::from_utf8_lossy(&r.name).into_owned())
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        let rect = Rect {
            x: m.x,
            y: m.y,
            w: m.width,
            h: m.height,
        };
        add_unique(&mut out, name, rect, m.primary);
    }
    (!out.is_empty()).then(|| out.into_iter().map(|(n, r, _)| (n, r, true)).collect())
}

/// Add a screen unless another one covers the same rectangle: mirrored
/// outputs are one screen with one set of workspaces, named after the
/// primary output when either one is.
fn add_unique(list: &mut Vec<(String, Rect, bool)>, name: String, rect: Rect, primary: bool) {
    if let Some(existing) = list.iter_mut().find(|(_, r, _)| *r == rect) {
        if primary && !existing.2 {
            *existing = (name, rect, true);
        }
        return;
    }
    list.push((name, rect, primary));
}

fn read_randr(
    c: &RustConnection,
    root: x11rb::protocol::xproto::Window,
) -> Option<Vec<(String, Rect, bool)>> {
    let resources = c
        .randr_get_screen_resources_current(root)
        .ok()?
        .reply()
        .ok()?;
    let mut out = Vec::new();
    for output in resources.outputs {
        let info = c
            .randr_get_output_info(output, resources.config_timestamp)
            .ok()?
            .reply()
            .ok()?;
        // Only outputs with a current mode are usable.
        if info.connection != x11rb::protocol::randr::Connection::CONNECTED || info.crtc == 0 {
            continue;
        }
        let name = String::from_utf8_lossy(&info.name).to_string();
        let crtc = c
            .randr_get_crtc_info(info.crtc, resources.config_timestamp)
            .ok()?
            .reply()
            .ok()?;
        if crtc.width == 0 || crtc.height == 0 {
            continue;
        }
        out.push((
            name,
            Rect {
                x: crtc.x,
                y: crtc.y,
                w: crtc.width,
                h: crtc.height,
            },
            true,
        ));
    }
    Some(out)
}

/// The CRTC screens with mirrored ones merged, for the monitor list (the
/// wallpaper keeps every output).
fn read_crtc_monitors(
    c: &RustConnection,
    root: x11rb::protocol::xproto::Window,
) -> Option<Vec<(String, Rect, bool)>> {
    let primary = c
        .randr_get_output_primary(root)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .map(|reply| reply.output);
    let primary_name = primary.filter(|output| *output != 0).and_then(|output| {
        let info = c.randr_get_output_info(output, 0).ok()?.reply().ok()?;
        Some(String::from_utf8_lossy(&info.name).into_owned())
    });
    let mut out = Vec::new();
    for (name, rect, _) in read_randr(c, root)? {
        let is_primary = primary_name.as_deref() == Some(name.as_str());
        add_unique(&mut out, name, rect, is_primary);
    }
    Some(out.into_iter().map(|(n, r, _)| (n, r, true)).collect())
}

/// The connected outputs with their real geometry, in the server's order.
///
/// The wallpaper needs the output names and where each one sits; the monitor
/// list sorts them for tiling, which is not the same thing.
pub fn outputs(c: &RustConnection, root: x11rb::protocol::xproto::Window) -> Vec<WallpaperOutput> {
    if let Some(emulated) = emulated_outputs() {
        return emulated;
    }
    let Some(list) = read_randr(c, root) else {
        return Vec::new();
    };
    list.into_iter()
        .map(|(name, rect, _)| WallpaperOutput {
            name,
            x: i32::from(rect.x),
            y: i32::from(rect.y),
            width: u32::from(rect.w),
            height: u32::from(rect.h),
        })
        .collect()
}

/// Monitors from the same layout file used by the wallpaper acceptance run.
///
/// Returns `None` unless `NIRU_RANDR_EMU` names a file with at least one valid
/// rectangle, so an ordinary session never bypasses RandR.
fn emulated_monitors() -> Option<Vec<(String, Rect, bool)>> {
    let outputs = emulated_outputs()?;
    let mut monitors = Vec::new();
    for output in outputs {
        let (Ok(x), Ok(y), Ok(w), Ok(h)) = (
            i16::try_from(output.x),
            i16::try_from(output.y),
            u16::try_from(output.width),
            u16::try_from(output.height),
        ) else {
            continue;
        };
        if w == 0 || h == 0 {
            continue;
        }
        monitors.push((output.name, Rect { x, y, w, h }, true));
    }
    (!monitors.is_empty()).then_some(monitors)
}

/// Screens from a layout file, for the automated acceptance run.
///
/// Read only when `NIRU_RANDR_EMU` names an existing file, so an ordinary
/// session never consults it. The format is one `NAME WxH+X+Y` per line.
fn emulated_outputs() -> Option<Vec<WallpaperOutput>> {
    let path = std::env::var_os("NIRU_RANDR_EMU")?;
    let text = std::fs::read_to_string(path).ok()?;
    let mut out = Vec::new();
    for line in text.lines() {
        let Some((name, geometry)) = line.trim().split_once(' ') else {
            continue;
        };
        let Some((size, rest)) = geometry.split_once('+') else {
            continue;
        };
        let Some((w, h)) = size.split_once('x') else {
            continue;
        };
        let Some((x, y)) = rest.split_once('+') else {
            continue;
        };
        let (Ok(w), Ok(h), Ok(x), Ok(y)) = (
            w.parse::<u32>(),
            h.parse::<u32>(),
            x.parse::<i32>(),
            y.parse::<i32>(),
        ) else {
            continue;
        };
        out.push(WallpaperOutput {
            name: name.to_string(),
            x,
            y,
            width: w,
            height: h,
        });
    }
    Some(out)
}

/// Rebuild the monitor list, keeping each screen's active workspace where the
/// screen still exists. Hotplugging a cable must not send anyone back to
/// workspace 1 on the screen that stayed connected.
pub fn refresh(
    c: &RustConnection,
    root: x11rb::protocol::xproto::Window,
    screen_w: u16,
    screen_h: u16,
    cfg: &MonitorConfig,
    previous: &[Monitor],
) -> (Vec<Monitor>, bool) {
    let (mut monitors, many) = read(c, root, screen_w, screen_h, cfg);
    for m in monitors.iter_mut() {
        if let Some(old) = previous.iter().find(|p| p.name == m.name) {
            // Keep the workspace if it still exists on this screen.
            if old.active < m.workspaces.len() {
                m.active = old.active;
            }
            // Keep every workspace's tiling state: a hotplug or rotation must
            // not replace what the user chose with the config's older values.
            for (i, state) in old.states.iter().enumerate() {
                if i < m.states.len() {
                    m.states[i] = *state;
                }
            }
        }
    }
    (monitors, many)
}
