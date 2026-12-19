use super::*;
use crate::bindings::{Action, LayoutId};
use std::os::fd::{AsRawFd, RawFd};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};

/// The longest the event loop sleeps when nothing is due: the session log
/// size check. Everything else wakes it by itself (X events, a child that
/// exited, a resume from sleep) or has a deadline (see [`Wm::next_wake`]).
const IDLE_TICK: Duration = Duration::from_secs(60);

/// A deadline that has passed but was not cleared by its tick (a busy
/// helper pool, say) is retried after this long instead of spinning.
const RETRY: Duration = Duration::from_millis(250);

/// The write end of the SIGCHLD self-pipe, for the signal handler.
static CHILD_PIPE: AtomicI32 = AtomicI32::new(-1);

extern "C" fn on_child_exit(_: libc::c_int) {
    let fd = CHILD_PIPE.load(Ordering::Relaxed);
    if fd < 0 {
        return;
    }
    // SAFETY: write(2) is async-signal-safe; errno is restored so the
    // interrupted code sees its own value.
    unsafe {
        let errno = *libc::__errno_location();
        let byte = 1u8;
        libc::write(fd, (&byte as *const u8).cast(), 1);
        *libc::__errno_location() = errno;
    }
}

/// A non-blocking pipe that becomes readable when a child exits, so a bar
/// that died is restarted (and helpers are reaped) without a polling tick.
/// Installed once per process; the read end is returned.
fn child_exit_pipe() -> Option<RawFd> {
    static READ: std::sync::OnceLock<Option<RawFd>> = std::sync::OnceLock::new();
    *READ.get_or_init(|| {
        let mut fds = [0 as libc::c_int; 2];
        // SAFETY: `fds` has room for the two descriptors.
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) } != 0 {
            return None;
        }
        CHILD_PIPE.store(fds[1], Ordering::Relaxed);
        // SAFETY: a zeroed sigaction with a plain handler; SA_RESTART keeps
        // ordinary blocking calls going, and stopped children do not count.
        let installed = unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_child_exit as extern "C" fn(libc::c_int) as usize;
            action.sa_flags = libc::SA_RESTART | libc::SA_NOCLDSTOP;
            libc::sigemptyset(&mut action.sa_mask);
            libc::sigaction(libc::SIGCHLD, &action, std::ptr::null_mut()) == 0
        };
        installed.then_some(fds[0])
    })
}

/// Read everything a non-blocking descriptor has.
fn drain(fd: RawFd) {
    let mut buf = [0u8; 64];
    // SAFETY: reads into a local buffer until the pipe is empty.
    while unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) } > 0 {}
}

/// Milliseconds until `due`, rounded up, for poll(2).
fn timeout_ms(now: Instant, due: Instant) -> i32 {
    let wait = if due <= now { RETRY } else { due - now };
    i32::try_from(wait.as_nanos().div_ceil(1_000_000)).unwrap_or(i32::MAX)
}

impl Wm {
    /// Once a minute: keep the session log under its size cap.
    fn cap_session_log(&mut self) {
        let now = std::time::Instant::now();
        if self
            .log_checked
            .is_some_and(|at| now.duration_since(at).as_secs() < 60)
        {
            return;
        }
        self.log_checked = Some(now);
        let log = crate::logcap::session_log();
        if !crate::logcap::stderr_is(&log) {
            return;
        }
        match crate::logcap::rotate_in_place(&log, crate::logcap::MAX_BYTES, crate::logcap::KEEP) {
            Ok(true) => eprintln!(
                "niruwm: session log rotated (over {} MB; older lines in session.log.1)",
                crate::logcap::MAX_BYTES / 1024 / 1024
            ),
            Ok(false) => {}
            Err(e) => eprintln!("niruwm: could not rotate the session log: {e}"),
        }
    }

    /// When the event loop has to look again without an event: the
    /// earliest deadline of the timed work, at most [`IDLE_TICK`] away.
    pub(crate) fn next_wake(&self, now: Instant) -> Instant {
        let mut due = now + IDLE_TICK;
        let mut at = |t: Option<Instant>| {
            if let Some(t) = t {
                due = due.min(t);
            }
        };
        at(self.wallpaper.next_due());
        // A bar that died within ten seconds of its start is restarted once
        // the pacing allows it (see `restart_bars`).
        at(self
            .bar_active()
            .then(|| self.last_bar_start + Duration::from_secs(10))
            .filter(|t| *t > now || self.bars.is_empty()));
        at(self
            .tray_pending
            .values()
            .min()
            .map(|since| *since + super::clients::TRAY_DOCK_GRACE));
        at(self.restore_deadline);
        at(self.placement_deadline);
        // With a DAW open, the automatic studio-off waits for its window to
        // close, which is an X event.
        at(self.studio_off_at.filter(|_| self.studio_daws.is_empty()));
        at(self
            .present_watching
            .then(|| self.present_checked + Duration::from_secs(1)));
        at(self.session_hooks.next_due());
        at(self.display_wake.next_due());
        // A chord or mark prompt waiting for its key.
        at(self.pending.as_ref().map(|p| p.deadline));
        at(self.log_checked.map(|t| t + IDLE_TICK));
        // A desktop mode with an end time, and a Scroll view on the move.
        at(self.desk_next_due());
        at((!self.scroll_anim.is_empty()).then(|| now + super::tiling::SCROLL_FRAME));
        due
    }

    pub(crate) fn run(&mut self) -> Result<()> {
        let child_exits = child_exit_pipe();
        let clock_change = session_hooks::ClockChange::new();
        loop {
            self.reap_children();
            // Drain everything already queued first: a burst of events (a tag
            // switch unmap/map sequence) must be handled before sleeping.
            let mut handled = false;
            while let Some(event) = self.c.poll_for_event()? {
                handled = true;
                // A bug in one event handler must not end the session. The
                // panic message is in the session log; the window manager
                // carries on. Many in a row mean the state is broken: leave
                // with an error, and niruwm-session starts a fresh manager
                // that keeps the open windows.
                let outcome =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.handle(event)));
                match outcome {
                    Ok(keep_going) => {
                        if !keep_going? {
                            return Ok(());
                        }
                    }
                    Err(_) => {
                        let now = std::time::Instant::now();
                        self.panics
                            .retain(|at| now.duration_since(*at).as_secs() < 60);
                        self.panics.push(now);
                        eprintln!(
                            "niruwm: internal error while handling an event ({} in the last minute); continuing",
                            self.panics.len()
                        );
                        if self.panics.len() >= 5 {
                            return Err("five internal errors within a minute".into());
                        }
                    }
                }
            }
            if handled {
                // `niructl present` announces itself with a root property.
                self.present_recheck();
            }

            // A chord or mark prompt whose key did not come in time lets
            // the keyboard go (its deadline is in `next_wake`).
            self.pending_tick();
            if self.wallpaper.tick() {
                eprintln!("niruwm: wallpaper changed");
            }
            self.cap_session_log();
            // A bar that died is noticed through SIGCHLD (the self-pipe
            // below wakes the loop) and restarted here.
            self.restart_bars();
            // A window that looked like a tray icon and that no tray took
            // is managed after all.
            self.tray_pending_tick()?;
            // A restored program may open fewer windows than it did when the
            // session was saved. Stop waiting after the deadline.
            self.finish_restore_if_due()?;
            // Handoff placements expire on the same tick.
            self.finish_placements_if_due()?;
            self.studio_tick();
            self.present_tick();
            self.desk_tick()?;
            self.scroll_anim_tick()?;
            self.session_hooks_tick();
            // The screens after a DPMS wake or a resume.
            self.display_wake_tick();
            self.c.flush()?;

            // Nothing queued. Sleep until X has something for us, a child
            // exits, the machine resumes, or the next timed step is due.
            // An idle desktop wakes the window manager once a minute.
            let now = Instant::now();
            let timeout = timeout_ms(now, self.next_wake(now));
            let x = self.c.stream().as_raw_fd();
            let mut fds = [
                libc::pollfd {
                    fd: x,
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: child_exits.unwrap_or(-1),
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: clock_change.as_ref().map_or(-1, |c| c.raw_fd()),
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            // SAFETY: three valid pollfd entries (a negative fd is ignored).
            unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };
            if fds[1].revents != 0 {
                if let Some(fd) = child_exits {
                    drain(fd);
                }
            }
            if fds[2].revents != 0 {
                if let Some(change) = &clock_change {
                    change.rearm();
                }
            }
        }
    }

    /// Handle one event. Returns `false` when the WM should exit.
    pub(crate) fn handle(&mut self, event: Event) -> Result<bool> {
        // A client that withdraws a window it cannot unmap (one the WM
        // already hid on another workspace) says so with a synthetic
        // UnmapNotify on the root (ICCCM 4.1.4).
        let synthetic = event.sent_event();
        let outcome: Result<bool> = (|| {
            match event {
                Event::MapRequest(e) => self.manage(e.window)?,
                Event::DestroyNotify(e) => {
                    self.lock_marker_destroyed(e.window);
                    // Helpers create and destroy small unmanaged windows all
                    // the time. Only a window the manager knew about changes
                    // the layout; re-arranging for the others restacked
                    // floating windows and scratchpads over open bar panels.
                    let known = self.clients.iter().any(|c| c.win == e.window)
                        || self.docks.contains(&e.window)
                        || self.withdrawn.contains(&e.window)
                        || self.hidden.contains(&e.window);
                    self.withdrawn.remove(&e.window);
                    self.note_closed(e.window);
                    self.unmanage(e.window);
                    if known {
                        self.arrange()?;
                    }
                }
                Event::UnmapNotify(e) => {
                    // Only a window this WM does not manage, or is not
                    // currently hiding, can withdraw itself.
                    //
                    // Our own tag hiding produces an UnmapNotify as well, and
                    // X does not guarantee one event per UnmapWindow request:
                    // a long burst of workspace switches delivers far fewer
                    // notifications than requests (measured: 78 unmap requests,
                    // 25 notifications). Any bookkeeping that counts events
                    // therefore drifts, and once it drifts the next notification
                    // is read as a client withdrawal and the live client is
                    // dropped from _NET_CLIENT_LIST while its process keeps
                    // running.
                    //
                    // A managed client that is visible must not be unmapped by
                    // its client without us hearing a MapRequest first, so a
                    // notification for such a window is discarded. A window
                    // that is gone from the client list is unknown and is
                    // dropped as before.
                    if self.kept.contains(&e.window) {
                        // Hidden but kept mapped outside the screens: we did
                        // not unmap it, so its client did (or a stale event
                        // from before it was kept, then it is still mapped).
                        let unmapped = self
                            .c
                            .get_window_attributes(e.window)
                            .ok()
                            .and_then(|cookie| cookie.reply().ok())
                            .map(|a| a.map_state == MapState::UNMAPPED);
                        match unmapped {
                            Some(true) => {
                                self.kept.remove(&e.window);
                                self.hidden.remove(&e.window);
                                self.withdraw(e.window);
                                self.arrange()?;
                            }
                            Some(false) => {}
                            None => {
                                self.unmanage(e.window);
                                self.arrange()?;
                            }
                        }
                    } else if self.hidden.contains(&e.window) {
                        // Normally ours: we unmapped it to hide its workspace.
                        // A synthetic one is its client withdrawing it while
                        // hidden (a tray app closing its window). The real
                        // unmap made no event because the window was already
                        // unmapped, so without this the next visit to that
                        // workspace mapped it again, empty, in a tile.
                        if synthetic && self.clients.iter().any(|c| c.win == e.window) {
                            self.hidden.remove(&e.window);
                            self.kept.remove(&e.window);
                            if self.withdraw(e.window) {
                                self.arrange()?;
                            }
                        }
                    } else if self.clients.iter().any(|c| c.win == e.window) {
                        // A visible managed client that is now unmapped withdrew
                        // itself (a tray hide or a minimized main window). Record
                        // that fact; a stale notification from our own hide has
                        // already been remapped and is still VIEWABLE.
                        match self
                            .c
                            .get_window_attributes(e.window)
                            .ok()
                            .and_then(|cookie| cookie.reply().ok())
                        {
                            Some(attributes) if attributes.map_state == MapState::UNMAPPED => {
                                // Its tile is free now: the windows left on the
                                // workspace take the space at once (a window
                                // closed to a tray used to leave a hole until
                                // the next workspace switch).
                                if self.withdraw(e.window) {
                                    self.arrange()?;
                                }
                            }
                            Some(_) => {}
                            None => {
                                // Destroyed between the UnmapNotify and the
                                // reply. Remove it now; DestroyNotify may
                                // already have been consumed by the race.
                                self.note_closed(e.window);
                                self.unmanage(e.window);
                                self.arrange()?;
                            }
                        }
                    } else if self.dismissed.contains(&e.window) && !synthetic {
                        // Our own unmap of a popup kept off the screen. Only
                        // its client withdrawing it (or destroying it) ends
                        // that record.
                    } else {
                        self.unmanage(e.window);
                        self.arrange()?;
                    }
                }
                // A managed window taken into another one (a tray icon the
                // bar docks) leaves the layout at once.
                Event::ReparentNotify(e) if e.parent != self.root => {
                    // A tray icon the tray docked: nothing to wait for.
                    self.tray_pending.remove(&e.window);
                    self.dismissed.remove(&e.window);
                    let known = self.clients.iter().any(|c| c.win == e.window)
                        || self.withdrawn.contains(&e.window)
                        || self.hidden.contains(&e.window)
                        || self.kept.contains(&e.window);
                    if known {
                        eprintln!(
                            "niruwm: window {:#x} went into {:#x}; no longer managed",
                            e.window, e.parent
                        );
                        self.unmanage(e.window);
                        self.arrange()?;
                    }
                }
                Event::ConfigureRequest(e) => self.configure_request(e)?,
                Event::PropertyNotify(e)
                    if e.window == self.root
                        && e.atom == self.atom(nirux_ipc::prop::LOCK_READY.name) =>
                {
                    self.lock_marker = Some(self.read_lock_marker());
                }
                // Studio or presenting turned on or off: the desktop mode
                // follows (`desktop_mode.rs`).
                Event::PropertyNotify(e)
                    if e.window == self.root
                        && (e.atom == self.atom(nirux_ipc::prop::STUDIO.name)
                            || e.atom == self.atom(nirux_ipc::prop::STUDIO_SAVED.name)
                            || e.atom == self.atom(nirux_ipc::prop::PRESENTING.name)) =>
                {
                    self.desk_observe()?;
                }
                // NIRUBAR's PipeWire reader saw the microphone or a camera
                // change hands: a call may have started or ended.
                Event::PropertyNotify(e)
                    if e.window == self.root
                        && e.atom == self.atom(crate::auto_meeting::PROPERTY) =>
                {
                    self.meeting_read();
                }
                // A window asks for attention, or stops asking.
                Event::PropertyNotify(e) if e.atom == u32::from(AtomEnum::WM_HINTS) => {
                    self.note_attention(e.window)?;
                }
                Event::PropertyNotify(e) if e.atom == self.atom("_NIRUWM_KEEP_MAPPED") => {
                    let keep = self.keep_mapped_property(e.window);
                    let changed = self
                        .clients
                        .iter_mut()
                        .find(|c| c.win == e.window)
                        .filter(|c| c.keep_mapped != keep)
                        .map(|c| c.keep_mapped = keep)
                        .is_some();
                    if changed {
                        eprintln!(
                            "niruwm: window {:#x} {} mapped while hidden",
                            e.window,
                            if keep { "stays" } else { "no longer stays" }
                        );
                        self.arrange()?;
                    }
                }
                // Moving between two empty desktops stays inside the root
                // window, so no EnterNotify arrives at the boundary. Follow
                // root-level motion as well, otherwise keys keep going to the
                // screen the pointer left.
                Event::MotionNotify(e) if e.event == self.root => {
                    self.focus_screen_at(e.root_x, e.root_y)?;
                }
                // Pointer enters empty desktop of a screen: focus that screen.
                Event::EnterNotify(e) if e.event == self.root => {
                    let (px, py) = self.pointer_position_now();
                    self.focus_screen_at(px, py)?;
                }
                Event::EnterNotify(e) => {
                    // Pointer enters a window: focus it and the screen it is on.
                    if let Some(c) = self.clients.iter().find(|c| c.win == e.event) {
                        let (monitor, tag) = (c.monitor, c.tag);
                        // Moving onto another screen makes that screen the
                        // focused one. Without this the keyboard stayed on the
                        // screen the pointer left, which is the opposite of
                        // focus-follows-mouse.
                        // Showing or hiding a scratchpad uncovers or covers
                        // the window under the pointer. That crossing is the
                        // window manager's doing, not the user's, and must not
                        // take the focus from the window it is given back to.
                        let ours = self
                            .scratch_enter_quiet
                            .is_some_and(|until| std::time::Instant::now() < until);
                        // After a focus loop was noticed the pointer stops
                        // moving the focus for a moment, which breaks it.
                        let paused = self
                            .pointer_focus_paused
                            .is_some_and(|until| std::time::Instant::now() < until);
                        // A window that the layout moved under a pointer
                        // that stood still: without this, swapping into the
                        // spot under the pointer handed it the focus, and the
                        // next swap moved that window instead (the centered
                        // layout's middle got stuck between two windows).
                        let moved_under = layout_crossing(self.layout_pointer, e.root_x, e.root_y);
                        if ours || paused || moved_under {
                            return Ok(true);
                        }
                        if monitor != self.focused_monitor {
                            self.focused_monitor = monitor;
                        }
                        if tag == self.active_tag() {
                            let target = self.modal_for(e.event).unwrap_or(e.event);
                            // Already focused, and the keyboard is in it or
                            // in a window inside it: nothing to do. A plugin
                            // editor embedded in a REAPER window takes the
                            // keyboard into its own child window (a text
                            // field); the pointer moving from that child
                            // onto the frame around it, or a menu letting go
                            // of the pointer, crosses into the top-level
                            // again, and focusing it once more took the keys
                            // away from the plugin and restacked every window
                            // above it.
                            if self.focus == Some(target) && self.keyboard_within(target) {
                                return Ok(true);
                            }
                            self.set_focus(target)?;
                        }
                    }
                }
                Event::ButtonPress(e) => {
                    if e.event == self.root && e.child == x11rb::NONE {
                        self.desktop_clicked()?;
                    }
                    if !self.mouse_button(e)? {
                        return Ok(false);
                    }
                }
                Event::KeyPress(e) => return self.key(e),
                Event::MappingNotify(_) => {
                    self.cancel_pending();
                    self.resolve_bindings()?;
                    self.grab()?;
                }
                Event::ConfigureNotify(e) if e.window == self.root => {
                    let g = self.c.get_geometry(self.root)?.reply()?;
                    self.screen_w = g.width;
                    self.screen_h = g.height;
                    // `xrandr --setmonitor` and `--delmonitor` announce a
                    // RandR 1.5 monitor change this way only.
                    self.refresh_monitors_if_changed()?;
                    self.arrange()?;
                }
                // A cable was plugged in or out, or a resolution changed.
                // The root geometry is the authoritative new size; refresh
                // would otherwise rebuild the monitors from the old width.
                Event::RandrScreenChangeNotify(_) => {
                    let g = self.c.get_geometry(self.root)?.reply()?;
                    self.screen_w = g.width;
                    self.screen_h = g.height;
                    self.refresh_monitors()?;
                }
                // An output or CRTC changed (a hotplug sends a few of these,
                // and the screen change after them): only a monitor list that
                // really changed is applied.
                Event::RandrNotify(_) => {
                    self.refresh_monitors_if_changed()?;
                }
                // The display went off or came back (DPMS 1.2).
                Event::DpmsInfoNotify(e) => self.dpms_notify(&e),
                Event::ClientMessage(e) => {
                    if !self.client_message(e)? {
                        return Ok(false);
                    }
                }
                Event::Error(e) => match self.repair_x11_error(&e) {
                    true => {}
                    false => eprintln!("niruwm: X11 error: {e:?}"),
                },
                _ => (),
            }
            if std::mem::take(&mut self.scratch_hide_pending) {
                self.hide_scratch_after_focus_loss()?;
            }
            self.c.flush()?;
            Ok(true)
        })();
        match outcome {
            Ok(keep_going) => Ok(keep_going),
            Err(e) => {
                eprintln!("niruwm: {e}");
                Ok(true)
            }
        }
    }

    pub(super) fn configure_request(&mut self, e: ConfigureRequestEvent) -> Result<()> {
        let Some(c) = self.clients.iter().find(|c| c.win == e.window) else {
            // Unmanaged (override-redirect or a panel): honour it as-is.
            self.c
                .configure_window(e.window, &ConfigureWindowAux::from_configure_request(&e))?;
            return Ok(());
        };
        if self.dragging == Some(e.window) {
            // The WM owns the geometry for the duration of a Super+drag. A
            // toolkit's own ConfigureRequest must not overwrite the rectangle
            // the pointer is currently moving.
            return Ok(());
        }
        if c.pip.is_some() {
            let mask = e.value_mask;
            let asked = (mask.contains(ConfigWindow::WIDTH) || mask.contains(ConfigWindow::HEIGHT))
                .then_some((e.width, e.height));
            self.pip_configure(e.window, asked)?;
            return Ok(());
        }
        if c.floating {
            let hints = c.size_hints;
            let border = self.cfg.border_width;
            self.c
                .configure_window(e.window, &ConfigureWindowAux::from_configure_request(&e))?;
            let g = self.c.get_geometry(e.window)?.reply()?;
            let geom = hints.clamp(Rect {
                x: g.x,
                y: g.y,
                w: g.width.saturating_add(border * 2),
                h: g.height.saturating_add(border * 2),
            });
            if geom.w != g.width.saturating_add(border * 2)
                || geom.h != g.height.saturating_add(border * 2)
            {
                self.c.configure_window(
                    e.window,
                    &ConfigureWindowAux::new()
                        .x(i32::from(geom.x))
                        .y(i32::from(geom.y))
                        .width(u32::from(geom.w.saturating_sub(border * 2)))
                        .height(u32::from(geom.h.saturating_sub(border * 2))),
                )?;
            }
            if let Some(c) = self.clients.iter_mut().find(|c| c.win == e.window) {
                c.geom = geom;
            }
        } else {
            // Tiled clients are told the real geometry so they do not
            // redraw at a size they never got.
            let g = self.c.get_geometry(e.window)?.reply()?;
            self.c.send_event(
                false,
                e.window,
                EventMask::STRUCTURE_NOTIFY,
                ConfigureNotifyEvent {
                    response_type: CONFIGURE_NOTIFY_EVENT,
                    sequence: 0,
                    event: e.window,
                    window: e.window,
                    above_sibling: 0,
                    x: g.x,
                    y: g.y,
                    width: g.width,
                    height: g.height,
                    border_width: g.border_width,
                    override_redirect: false,
                },
            )?;
        }
        Ok(())
    }

    /// Returns `false` when the WM should exit.
    fn client_message(&mut self, e: ClientMessageEvent) -> Result<bool> {
        let d = e.data.as_data32();
        if e.type_ == self.atom("_NET_WM_DESKTOP") {
            self.move_window_to_global(e.window, d[0])?;
            return Ok(true);
        }
        if e.type_ == self.atom("_NIRUWM_COMMAND") {
            if d[0] == 8 {
                self.start_bar();
                self.c.change_property32(
                    PropMode::REPLACE,
                    self.root,
                    self.atom("_NIRUWM_BAR_RESTART_SERIAL"),
                    AtomEnum::CARDINAL,
                    &[d[1]],
                )?;
                self.c.flush()?;
                return Ok(true);
            }
            if d[0] == 23 {
                // `niructl do`: d[1] is the caller's window with the request.
                let keep_going = self.do_request(d[1])?;
                if keep_going {
                    self.arrange()?;
                }
                return Ok(keep_going);
            }
            if d[0] == 24 {
                // `niructl debug windows`: d[1] is the caller's window.
                let report = self.debug_windows();
                let _ = self.c.change_property8(
                    PropMode::REPLACE,
                    d[1],
                    self.atom("_NIRUWM_DEBUG_RESULT"),
                    self.atom("UTF8_STRING"),
                    report.as_bytes(),
                );
                self.c.flush()?;
                return Ok(true);
            }
            if d[0] == 25 {
                // `nirulink` / `niructl session-dump`: d[1] is the caller's
                // window, which gets the session as JSON.
                self.session_dump_request(d[1])?;
                return Ok(true);
            }
            if d[0] == 26 {
                // `nirulink` / `niructl handoff-place`: placements for windows that
                // are about to map, read from the caller's window d[1].
                self.place_request(d[1])?;
                return Ok(true);
            }
            if d[0] == 22 {
                // `niructl restart-wm`: d[1] is the serial it waits for. The
                // answer is published before leaving; the high bit says no.
                let accepted = super::restart::session_supports_restart() && self.prepare_restart();
                let _ = self.c.change_property32(
                    PropMode::REPLACE,
                    self.root,
                    self.atom("_NIRUWM_RESTART_ACK"),
                    AtomEnum::CARDINAL,
                    &[if accepted { d[1] } else { d[1] | 0x8000_0000 }],
                );
                self.c.flush()?;
                return Ok(!accepted);
            }
            // The control channel speaks the same actions as the key table,
            // so `niructl` and a binding can never drift apart.
            // The protocol carries zero-based indices (as EWMH does), while
            // the binding table uses the numbers a user types. Convert here
            // so both paths land on the same workspace.
            let mut reload_ack = None;
            let mut layout_ack = None;
            let action = match d[0] {
                // The control channel carries zero-based *global* desktops.
                1 => {
                    self.view_global(d[1])?;
                    None
                }
                2 => {
                    self.move_to_global(d[1])?;
                    None
                }
                9 => {
                    self.view_global(d[1])?;
                    None
                }
                // Local workspace commands from `niructl tag`/`movetotag`.
                // Action 1 and 9 stay global for autostart and NIRUBAR, but a
                // user-facing `tag N` must mean workspace N on the focused
                // screen, exactly like Super+N.
                13 => {
                    self.view_tag_or_back(d[1])?;
                    None
                }
                14 => {
                    self.move_to_tag(d[1], false)?;
                    None
                }
                3 => Some(Action::SetLayout(
                    LayoutId::from_code(d[1]).unwrap_or(LayoutId::Tile),
                )),
                11 => {
                    if d[1] == 0 {
                        Some(Action::ToggleScrollColumns)
                    } else {
                        crate::layout::ScrollColumns::from_count(d[1]).map(Action::SetScrollColumns)
                    }
                }
                4 => {
                    // d[1] is the serial `niructl` is waiting for. A key
                    // binding sends zero and needs no acknowledgement.
                    let applied = self.reload()?;
                    if d[1] != 0 {
                        reload_ack = Some((d[1], applied));
                    }
                    None
                }
                // Scratchpads, for `niructl scratchpad` and NIRUBAR:
                // 15 show/hide slot d[1] (0 default, 1-9) with d[2] 0 toggle,
                // 1 show, 2 hide; 16 send the focused window to slot d[1];
                // 17 make the focused scratchpad a normal window again;
                // 18 send window d[2] to slot d[1] (whatever has the focus).
                15 => {
                    if let Ok(slot) = u8::try_from(d[1]) {
                        self.scratchpad(slot, super::ScratchOp::from_code(d[2]))?;
                    }
                    None
                }
                16 => u8::try_from(d[1])
                    .ok()
                    .filter(|n| (1..=9).contains(n))
                    .map(Action::ScratchpadSend),
                17 => Some(Action::Unscratch),
                // 20: go to the window that asked for attention most recently.
                20 => Some(Action::FocusUrgent),
                // 21: window swallowing, d[1] 0 toggle, 1 on, 2 off.
                21 => {
                    let on = match d[1] {
                        1 => true,
                        2 => false,
                        _ => !self.swallow_enabled,
                    };
                    self.set_swallow(on);
                    eprintln!(
                        "niruwm: window swallowing {}",
                        if on { "on" } else { "off" }
                    );
                    None
                }
                // 19: run the binding on modifiers d[1] + keysym d[2].
                19 => self.bound_action(d[1], d[2]),
                18 => {
                    if let Ok(slot) = u8::try_from(d[1]) {
                        self.send_named_to_scratch(d[2], slot)?;
                    }
                    None
                }
                5 => {
                    eprintln!(
                        "niruwm: quit requested through _NIRUWM_COMMAND (niructl quit) by window {}; the session ends",
                        e.window
                    );
                    Some(Action::Quit)
                }
                6 => Some(Action::SaveSession),
                7 => Some(Action::ClearSession),
                12 => Some(match d[1] {
                    1 => Action::BarTop,
                    2 => Action::BarBottom,
                    3 => Action::BarHide,
                    4 => Action::BarShow,
                    5 => Action::BarToggle,
                    _ => Action::BarCycle,
                }),
                10 => {
                    // Write every workspace's layout to the config, then
                    // acknowledge so `niructl layout save` reports the truth.
                    // A serial of zero does not mean "no acknowledgement"
                    // here: this command has no key binding, so every call
                    // states one and waits for the answer.
                    let saved = self.remember_layouts();
                    layout_ack = Some((d[1], saved.is_ok()));
                    None
                }
                _ => None,
            };
            if let Some(action) = action {
                let keep_going = self.dispatch(action)?;
                if !keep_going {
                    return Ok(false);
                }
            }
            self.arrange()?;
            if let Some((serial, saved)) = layout_ack {
                self.c.change_property32(
                    PropMode::REPLACE,
                    self.root,
                    self.atom("_NIRUWM_LAYOUT_SAVE_ACK"),
                    AtomEnum::CARDINAL,
                    &[if saved { serial } else { serial | 0x8000_0000 }],
                )?;
                self.c.flush()?;
            }
            if let Some((serial, applied)) = reload_ack {
                // The high bit marks a rejected reload, so the caller gets a
                // completion signal either way and never treats "rejected" as
                // success after an arbitrary delay.
                let value = if applied {
                    serial
                } else {
                    serial | 0x8000_0000
                };
                self.prop(
                    self.root,
                    "_NIRUWM_CONFIG_ACK",
                    AtomEnum::CARDINAL.into(),
                    &[value],
                )?;
                self.c.flush()?;
            }
        } else if e.type_ == self.atom(nirux_ipc::prop::WM_LOCK.name) {
            // A lock screen has taken the keyboard and asks for the key grabs
            // to be released. d[0] = 1 means "locked", 0 means "unlocked".
            if d[0] == 1 {
                // A chord or mark prompt holding the keyboard lets go, and
                // the screen unlocks to the normal keys.
                self.reset_keys_for_lock();
                self.keys_released = true;
                // Screen content must not linger behind a lock.
                self.overview_locked();
                // Every modifier, every key: a grab left behind here would be
                // answered by the window manager instead of the lock screen
                // after the unlock, which looks like a dead keyboard.
                for extra in [0u16, 8, 16, 24] {
                    self.c.ungrab_key(0, self.root, ModMask::from(extra))?;
                }
                // A Super+drag owns an active pointer grab. The locker cannot
                // ungrab another client's grab, so cancel the drag and release
                // ours before it retries the lock grab.
                if self.dragging.take().is_some() {
                    let _ = self.c.ungrab_pointer(x11rb::CURRENT_TIME);
                    eprintln!("niruwm: cancelled drag for lock takeover");
                }
            } else {
                self.keys_released = false;
                self.grab()?;
                // A tip may be due (`niructl tip --auto` decides).
                self.session_hooks.unlocked(std::time::Instant::now());
                // A NIRUX update may wait to be loaded (NIRUWM 0.52).
                self.reload_after_unlock();
            }
            self.c.flush()?;
        } else if e.type_ == self.atom("_NET_CURRENT_DESKTOP") {
            // From an external pager: a zero-based global desktop.
            self.view_global(d[0])?;
        } else if e.type_ == self.atom("_NET_ACTIVE_WINDOW") {
            // NIRUWM honours every activation request (a pager, a window
            // switcher, a notification): it switches to the window's screen
            // and workspace, or shows its scratchpad. See `activate`.
            if self.clients.iter().any(|c| c.win == e.window) {
                self.activate(e.window)?;
            } else if self.dismissed.contains(&e.window) {
                // A window kept off the screen that its client wants up
                // again (it never noticed it was not shown): treat the
                // request as the map request it would have sent.
                self.manage(e.window)?;
            }
        } else if e.type_ == self.atom("_NET_WM_STATE") {
            self.handle_wm_state(e)?;
        }
        Ok(true)
    }

    fn handle_wm_state(&mut self, e: ClientMessageEvent) -> Result<()> {
        let d = e.data.as_data32();
        let attention = self.atom("_NET_WM_STATE_DEMANDS_ATTENTION");
        if (d[1] == attention || d[2] == attention)
            && self.clients.iter().any(|c| c.win == e.window)
        {
            // EWMH: the window manager keeps `_NET_WM_STATE`; the mark itself
            // follows from it (and from WM_HINTS) in `note_attention`.
            let existing = self.values(e.window, "_NET_WM_STATE");
            let has = existing.contains(&attention);
            let wanted = match d[0] {
                0 => false,
                1 => true,
                _ => !has,
            };
            if wanted != has {
                let state = next_state_atoms(&existing, attention, wanted);
                self.prop(e.window, "_NET_WM_STATE", AtomEnum::ATOM.into(), &state)?;
            }
            self.note_attention(e.window)?;
        }
        let is_fullscreen = d[1] == self.atom("_NET_WM_STATE_FULLSCREEN")
            || d[2] == self.atom("_NET_WM_STATE_FULLSCREEN");
        if !is_fullscreen {
            return Ok(());
        }
        let Some(c) = self.clients.iter_mut().find(|c| c.win == e.window) else {
            return Ok(());
        };
        let fullscreen = match d[0] {
            0 => false,
            1 => true,
            _ => !c.fullscreen,
        };
        c.fullscreen = fullscreen;
        let full = self.atom("_NET_WM_STATE_FULLSCREEN");
        let existing = self.values(e.window, "_NET_WM_STATE");
        let state = next_state_atoms(&existing, full, fullscreen);
        self.prop(e.window, "_NET_WM_STATE", AtomEnum::ATOM.into(), &state)?;
        self.arrange()
    }
}

/// Add or remove one state atom (fullscreen, demands-attention) without
/// erasing unrelated EWMH state atoms.
pub(super) fn next_state_atoms(existing: &[u32], atom: u32, enabled: bool) -> Vec<u32> {
    let mut state: Vec<u32> = existing.iter().copied().filter(|a| *a != atom).collect();
    if enabled {
        state.push(atom);
    }
    state
}

#[cfg(test)]
mod state_tests {
    use super::next_state_atoms;

    #[test]
    fn fullscreen_transition_preserves_unrelated_state_atoms() {
        let states = next_state_atoms(&[7, 11, 13], 11, true);
        assert_eq!(states, vec![7, 13, 11]);
        assert_eq!(next_state_atoms(&states, 11, false), vec![7, 13]);
        assert_eq!(next_state_atoms(&states, 11, true), vec![7, 13, 11]);
    }
}

/// True when a crossing happened where the pointer already stood at the last
/// layout, so the window moved, not the mouse.
pub(crate) fn layout_crossing(at_layout: Option<(i16, i16)>, x: i16, y: i16) -> bool {
    at_layout == Some((x, y))
}

#[cfg(test)]
mod layout_crossing_tests {
    use super::layout_crossing;

    #[test]
    fn a_window_moved_under_a_still_pointer_does_not_take_the_focus() {
        assert!(layout_crossing(Some((960, 540)), 960, 540));
        assert!(
            !layout_crossing(Some((960, 540)), 961, 540),
            "the mouse moved"
        );
        assert!(!layout_crossing(None, 960, 540), "nothing laid out yet");
    }
}

impl Wm {
    /// The window `_NIRU_LOCK_READY` names on the root, if any.
    fn read_lock_marker(&self) -> Option<Window> {
        let atom = self.atom(nirux_ipc::prop::LOCK_READY.name);
        self.c
            .get_property(false, self.root, atom, AtomEnum::ANY, 0, 1)
            .ok()?
            .reply()
            .ok()?
            .value32()
            .and_then(|mut v| v.next())
            .filter(|w| *w != x11rb::NONE)
    }

    /// A killed NIRULOCK leaves `_NIRU_LOCK_READY` behind, naming a window
    /// that no longer exists (the X server destroys the window with the
    /// connection, but not the root property). The lock window is a child
    /// of the root, so its DestroyNotify reaches the manager: delete the
    /// stale marker then, so no reader can take a reused window id for a
    /// ready lock.
    pub(crate) fn lock_marker_destroyed(&mut self, window: Window) {
        let marker = match self.lock_marker {
            Some(m) => m,
            None => {
                let m = self.read_lock_marker();
                self.lock_marker = Some(m);
                m
            }
        };
        if marker != Some(window) || self.read_lock_marker() != Some(window) {
            return;
        }
        let atom = self.atom(nirux_ipc::prop::LOCK_READY.name);
        if self.c.delete_property(self.root, atom).is_ok() {
            let _ = self.c.flush();
            eprintln!("niruwm: lock window {window:#x} is gone; cleared _NIRU_LOCK_READY");
        }
        self.lock_marker = Some(None);
    }
}
