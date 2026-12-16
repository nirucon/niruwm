//! NIRUX hooks the window manager runs on its own clock, without a thread:
//!
//! - `nirux whats-new --notify`, once, about 8 s after a fresh session start
//!   (not after a restart in place or a crash), when nirunotify is up;
//! - `nirux resume-check --notify`, 3 s after the machine woke from sleep,
//!   at most once a minute, also while the screen is locked;
//! - `niructl tip --auto` (NIRUWM 0.51), 90 s after a fresh session start
//!   and 20 s after each unlock: it shows a NIRUX tip when one is due and the
//!   moment is quiet, and otherwise exits at once (at most one a day).
//!
//! Sleep is noticed without logind: CLOCK_BOOTTIME counts suspended time and
//! CLOCK_MONOTONIC does not, so their difference only grows across a suspend.
//! One pair of clock reads per event-loop wake-up is all it costs; a
//! `TFD_TIMER_CANCEL_ON_SET` timer wakes the loop when the machine resumes.
//! Without `nirux` in PATH nothing is started and nothing is said.

use std::time::{Duration, Instant};

/// Delay after a fresh session start before `nirux whats-new --notify`.
pub(crate) const WHATS_NEW_DELAY: Duration = Duration::from_secs(8);
/// Delay after a fresh session start before `niructl tip --auto`: after the
/// login's own notices (whats-new at 8 s, the session restore).
pub(crate) const TIP_LOGIN_DELAY: Duration = Duration::from_secs(90);
/// Delay after an unlock before `niructl tip --auto`.
pub(crate) const TIP_UNLOCK_DELAY: Duration = Duration::from_secs(20);
/// A growth of BOOTTIME minus MONOTONIC above this means the machine slept.
pub(crate) const SLEEP_JUMP: Duration = Duration::from_secs(5);
/// Delay after the wake-up is noticed before `nirux resume-check --notify`.
pub(crate) const RESUME_DELAY: Duration = Duration::from_secs(3);
/// At most one resume check per this much awake time.
pub(crate) const RESUME_DEBOUNCE: Duration = Duration::from_secs(60);

/// True when the suspended time grew by more than [`SLEEP_JUMP`] between two
/// readings of BOOTTIME minus MONOTONIC.
pub(crate) fn slept(previous: Duration, current: Duration) -> bool {
    current.saturating_sub(previous) > SLEEP_JUMP
}

/// The state behind both hooks. Times are monotonic instants (awake time).
#[derive(Debug, Default)]
pub(crate) struct SessionHooks {
    /// When to run `nirux whats-new --notify`; `None` once done or never.
    whats_new_at: Option<Instant>,
    /// The last BOOTTIME minus MONOTONIC reading.
    last_offset: Option<Duration>,
    /// When to run the pending resume check.
    resume_at: Option<Instant>,
    /// When the last resume check was started.
    last_resume: Option<Instant>,
    /// When to run `niructl tip --auto`.
    tip_at: Option<Instant>,
    /// How long the machine slept, noticed on the last tick (for the
    /// weekly report's event log); taken by the window manager.
    pub(crate) slept_for: Option<Duration>,
}

/// What a tick asks the window manager to start.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Hook {
    WhatsNew,
    ResumeCheck,
    /// `niructl tip --auto` (not a `nirux` command).
    Tip,
}

impl SessionHooks {
    /// `fresh` is a real session start, not a restart in place or a crash.
    pub(crate) fn new(fresh: bool, now: Instant) -> Self {
        Self {
            whats_new_at: fresh.then(|| now + WHATS_NEW_DELAY),
            tip_at: fresh.then(|| now + TIP_LOGIN_DELAY),
            ..Self::default()
        }
    }

    /// The next instant a tick has something to start, if any. A wake-up
    /// from sleep is noticed by the clock-change timer (see
    /// [`ClockChange`]) or, at the latest, on the event loop's idle tick.
    pub(crate) fn next_due(&self) -> Option<Instant> {
        [self.whats_new_at, self.resume_at, self.tip_at]
            .into_iter()
            .flatten()
            .min()
    }

    /// The screen was unlocked: a tip may be due a little later. A tip
    /// already waiting (the login's) keeps its time.
    pub(crate) fn unlocked(&mut self, now: Instant) {
        if self.tip_at.is_none() {
            self.tip_at = Some(now + TIP_UNLOCK_DELAY);
        }
    }

    /// One tick: `offset` is BOOTTIME minus MONOTONIC now (`None` when the
    /// clocks cannot be read). Returns the hooks that are due.
    pub(crate) fn tick(&mut self, now: Instant, offset: Option<Duration>) -> Vec<Hook> {
        let mut due = Vec::new();
        if self.whats_new_at.is_some_and(|at| now >= at) {
            self.whats_new_at = None;
            due.push(Hook::WhatsNew);
        }
        if let Some(offset) = offset {
            if let Some(previous) = self.last_offset {
                if slept(previous, offset) {
                    self.slept_for = Some(offset.saturating_sub(previous));
                    if self.resume_at.is_none() {
                        self.resume_at = Some(now + RESUME_DELAY);
                    }
                }
            }
            self.last_offset = Some(offset);
        }
        if self.tip_at.is_some_and(|at| now >= at) {
            self.tip_at = None;
            due.push(Hook::Tip);
        }
        if self.resume_at.is_some_and(|at| now >= at) {
            self.resume_at = None;
            let recent = self
                .last_resume
                .is_some_and(|last| now.duration_since(last) < RESUME_DEBOUNCE);
            if !recent {
                self.last_resume = Some(now);
                due.push(Hook::ResumeCheck);
            }
        }
        due
    }
}

/// CLOCK_BOOTTIME minus CLOCK_MONOTONIC: the time spent suspended since boot.
pub(crate) fn suspended_offset() -> Option<Duration> {
    fn read(clock: libc::clockid_t) -> Option<Duration> {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `ts` is a valid, writable timespec for the call.
        if unsafe { libc::clock_gettime(clock, &mut ts) } != 0 {
            return None;
        }
        Some(Duration::new(
            u64::try_from(ts.tv_sec).ok()?,
            u32::try_from(ts.tv_nsec).ok()?,
        ))
    }
    let boot = read(libc::CLOCK_BOOTTIME)?;
    let mono = read(libc::CLOCK_MONOTONIC)?;
    Some(boot.saturating_sub(mono))
}

/// A file descriptor that becomes readable when the wall clock is set or
/// the machine resumes from sleep: a `CLOCK_REALTIME` timerfd armed far in
/// the future with `TFD_TIMER_CANCEL_ON_SET`. The kernel cancels such a timer
/// (read fails with `ECANCELED`) on every discontinuous change of the wall
/// clock, and resuming from suspend is one. The event loop sleeps without a
/// one-second tick, so this is how a resume is noticed at once.
pub(crate) struct ClockChange {
    fd: std::os::fd::OwnedFd,
}

impl ClockChange {
    pub(crate) fn new() -> Option<Self> {
        use std::os::fd::FromRawFd;
        // SAFETY: plain syscall; the result is checked before use.
        let raw = unsafe {
            libc::timerfd_create(libc::CLOCK_REALTIME, libc::TFD_NONBLOCK | libc::TFD_CLOEXEC)
        };
        if raw < 0 {
            return None;
        }
        // SAFETY: `raw` is a fresh descriptor owned by nothing else.
        let change = Self {
            fd: unsafe { std::os::fd::OwnedFd::from_raw_fd(raw) },
        };
        change.arm().then_some(change)
    }

    /// Arm (again) an absolute timer about a century from now.
    fn arm(&self) -> bool {
        use std::os::fd::AsRawFd;
        let mut now = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `now` is a valid, writable timespec.
        if unsafe { libc::clock_gettime(libc::CLOCK_REALTIME, &mut now) } != 0 {
            return false;
        }
        let spec = libc::itimerspec {
            it_interval: libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            },
            it_value: libc::timespec {
                tv_sec: now.tv_sec.saturating_add(100 * 365 * 24 * 3600),
                tv_nsec: 0,
            },
        };
        // SAFETY: valid descriptor and itimerspec; the old value is not wanted.
        unsafe {
            libc::timerfd_settime(
                self.fd.as_raw_fd(),
                libc::TFD_TIMER_ABSTIME | libc::TFD_TIMER_CANCEL_ON_SET,
                &spec,
                std::ptr::null_mut(),
            ) == 0
        }
    }

    pub(crate) fn raw_fd(&self) -> std::os::fd::RawFd {
        use std::os::fd::AsRawFd;
        self.fd.as_raw_fd()
    }

    /// After the descriptor was readable: consume the cancellation and arm
    /// the timer again.
    pub(crate) fn rearm(&self) {
        let mut buf = [0u8; 8];
        // SAFETY: reading at most 8 bytes into a local buffer.
        unsafe { libc::read(self.raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
        self.arm();
    }
}

/// `nirux` from PATH, if there is one.
pub(crate) fn find_nirux() -> Option<std::path::PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|dir| dir.join("nirux"))
        .find(|path| {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(path)
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

impl Hook {
    /// The `nirux` arguments for this hook.
    pub(crate) fn args(&self) -> &'static [&'static str] {
        match self {
            Hook::WhatsNew => &["whats-new", "--notify"],
            Hook::ResumeCheck => &["resume-check", "--notify"],
            Hook::Tip => &["tip", "--auto"],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn a_jump_above_five_seconds_is_sleep() {
        assert!(!slept(s(100), s(100)));
        assert!(!slept(s(100), s(105)));
        assert!(slept(s(100), s(106)));
        assert!(slept(s(0), s(3600)));
        // The offset never shrinks; if it did, it is not sleep.
        assert!(!slept(s(100), s(10)));
    }

    #[test]
    fn whats_new_runs_once_after_a_fresh_start_only() {
        let t0 = Instant::now();
        let mut fresh = SessionHooks::new(true, t0);
        assert!(fresh.tick(t0 + s(7), Some(s(0))).is_empty());
        assert_eq!(fresh.tick(t0 + s(8), Some(s(0))), vec![Hook::WhatsNew]);
        assert!(fresh.tick(t0 + s(9), Some(s(0))).is_empty());
        assert_eq!(fresh.tick(t0 + s(90), Some(s(0))), vec![Hook::Tip]);
        assert!(fresh.tick(t0 + s(600), Some(s(0))).is_empty());

        let mut restarted = SessionHooks::new(false, t0);
        for n in 0..30 {
            assert!(restarted.tick(t0 + s(n), Some(s(0))).is_empty());
        }
    }

    #[test]
    fn a_tip_may_follow_each_unlock() {
        let t0 = Instant::now();
        let mut h = SessionHooks::new(false, t0);
        assert_eq!(h.next_due(), None);
        h.unlocked(t0 + s(5));
        // A second unlock before it ran keeps the first time.
        h.unlocked(t0 + s(10));
        assert_eq!(h.next_due(), Some(t0 + s(25)));
        assert!(h.tick(t0 + s(24), Some(s(0))).is_empty());
        assert_eq!(h.tick(t0 + s(25), Some(s(0))), vec![Hook::Tip]);
        assert_eq!(h.next_due(), None);
        h.unlocked(t0 + s(100));
        assert_eq!(h.tick(t0 + s(120), Some(s(0))), vec![Hook::Tip]);
        assert_eq!(Hook::Tip.args(), ["tip", "--auto"]);
    }

    #[test]
    fn resume_check_follows_a_jump_after_three_seconds() {
        let t0 = Instant::now();
        let mut h = SessionHooks::new(false, t0);
        assert!(h.tick(t0, Some(s(10))).is_empty());
        // Woke up: an hour was spent suspended.
        assert!(h.tick(t0 + s(1), Some(s(3610))).is_empty());
        assert!(h.tick(t0 + s(3), Some(s(3610))).is_empty());
        assert_eq!(h.tick(t0 + s(4), Some(s(3610))), vec![Hook::ResumeCheck]);
        assert!(h.tick(t0 + s(5), Some(s(3610))).is_empty());
    }

    #[test]
    fn resume_checks_are_at_most_one_a_minute() {
        let t0 = Instant::now();
        let mut h = SessionHooks::new(false, t0);
        h.tick(t0, Some(s(0)));
        h.tick(t0 + s(1), Some(s(100)));
        assert_eq!(h.tick(t0 + s(4), Some(s(100))), vec![Hook::ResumeCheck]);
        // A second sleep 20 s later: debounced.
        h.tick(t0 + s(20), Some(s(200)));
        assert!(h.tick(t0 + s(23), Some(s(200))).is_empty());
        assert!(h.tick(t0 + s(30), Some(s(200))).is_empty());
        // A third, well over a minute after the first check: runs again.
        h.tick(t0 + s(70), Some(s(300)));
        assert_eq!(h.tick(t0 + s(73), Some(s(300))), vec![Hook::ResumeCheck]);
    }

    #[test]
    fn small_drift_and_unreadable_clocks_do_nothing() {
        let t0 = Instant::now();
        let mut h = SessionHooks::new(false, t0);
        for n in 0..100 {
            // A few milliseconds of drift per tick never adds up to a jump.
            let drift = Duration::from_millis(n * 3);
            assert!(h.tick(t0 + s(n), Some(drift)).is_empty());
        }
        let mut blind = SessionHooks::new(false, t0);
        for n in 0..100 {
            assert!(blind.tick(t0 + s(n), None).is_empty());
        }
    }

    #[test]
    fn both_hooks_can_be_due_on_the_same_tick() {
        let t0 = Instant::now();
        let mut h = SessionHooks::new(true, t0);
        h.tick(t0, Some(s(0)));
        h.tick(t0 + s(5), Some(s(30)));
        assert_eq!(
            h.tick(t0 + s(8), Some(s(30))),
            vec![Hook::WhatsNew, Hook::ResumeCheck]
        );
    }

    #[test]
    fn the_offset_reads_on_linux() {
        assert!(suspended_offset().is_some());
    }
}
