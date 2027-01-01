//! 0.60: the CPU at full speed while studio mode is on (`[studio]
//! cpu_performance`, on by default).
//!
//! Why: a CPU that clocks down between audio blocks needs about 20 ms to
//! come back up when the load jumps, and every block in between runs
//! long. NIRUDAW's benchmarks on othala (intel_pstate, powersave with the
//! energy preference balance_performance) went from 0.9 GHz between
//! blocks to 3.7 GHz, the worst block from 139 % to 77 %, with the energy
//! preference `performance`. Studio mode's power profile (`power_profile
//! = "performance"`) does that through power-profiles-daemon where it
//! runs; this does it directly, for machines without the daemon (Void,
//! Arch without it) and for a profile the daemon cannot give.
//!
//! What it changes, per online CPU: `energy_performance_preference` to
//! `performance` where the driver has one (intel_pstate and amd-pstate in
//! active mode, whose governor is then `powersave`), else
//! `scaling_governor` to `performance` when the driver offers it
//! (acpi-cpufreq, passive pstate). A CPU already there is left alone. The
//! files are root's; NIRUX installs a udev rule
//! (`/etc/udev/rules.d/70-nirux-cpu-performance.rules`) that gives the
//! audio group write access, the same way as for `/dev/cpu_dma_latency`.
//! Without it, nothing changes and the status says why: no new sudo.
//!
//! Like the shield, every change is recorded in a state file in
//! `XDG_RUNTIME_DIR` (per display) before it is made, with the value
//! before and the value set, and put back exactly when studio mode turns
//! off, the session ends, or a session daemon starts and finds the state
//! file while studio mode is off (after a crash). A value changed by
//! someone else meanwhile (power-profiles-daemon switching profiles) is
//! left as it is.

use std::path::{Path, PathBuf};

/// What is written.
pub const PERFORMANCE: &str = "performance";
/// The udev rule NIRUX installs (named in the status lines).
pub const RULE: &str = "/etc/udev/rules.d/70-nirux-cpu-performance.rules";

/// Where things are: the real system, or a test's folder.
#[derive(Clone, Debug)]
pub struct Env {
    /// `/sys/devices/system/cpu`.
    pub cpu: PathBuf,
    pub state: PathBuf,
}

fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(std::env::temp_dir)
}

/// The state file name for a display (":0" -> "niruwm-cpuperf-_0.state").
pub fn state_name(display: &str) -> String {
    let name: String = display
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!("niruwm-cpuperf-{name}.state")
}

impl Env {
    /// This machine, for the session on `display` (`NIRUWM_CPUPERF_SYS`
    /// and `NIRUWM_CPUPERF_STATE` replace the paths in tests).
    pub fn system(display: &str) -> Env {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        // Unit tests never touch the machine's CPUs.
        let real = if cfg!(test) {
            "/nonexistent/niruwm-test-cpu"
        } else {
            "/sys/devices/system/cpu"
        };
        Env {
            cpu: var("NIRUWM_CPUPERF_SYS")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(real)),
            state: var("NIRUWM_CPUPERF_STATE")
                .map(PathBuf::from)
                .unwrap_or_else(|| runtime_dir().join(state_name(display))),
        }
    }
}

fn read(p: &Path) -> Option<String> {
    std::fs::read_to_string(p)
        .ok()
        .map(|s| s.trim().to_string())
}

/// The online CPUs' `cpufreq` folders.
fn policies(cpu: &Path) -> Vec<(usize, PathBuf)> {
    let online = read(&cpu.join("online"))
        .map(|s| crate::shield::parse_list(&s))
        .unwrap_or_default();
    online
        .into_iter()
        .map(|n| (n, cpu.join(format!("cpu{n}/cpufreq"))))
        .filter(|(_, d)| d.is_dir())
        .collect()
}

/// One file to change: (path, value before, value to set).
type Change = (PathBuf, String, String);

/// What would change on this machine now, and the CPUs already there.
fn plan(cpu: &Path) -> (Vec<Change>, usize) {
    let mut changes = Vec::new();
    let mut there = 0;
    for (_, d) in policies(cpu) {
        let gov = read(&d.join("scaling_governor")).unwrap_or_default();
        let epp_path = d.join("energy_performance_preference");
        if gov == PERFORMANCE {
            // The performance governor fixes the preference too.
            there += 1;
        } else if let Some(epp) = read(&epp_path) {
            if epp == PERFORMANCE {
                there += 1;
            } else {
                changes.push((epp_path, epp, PERFORMANCE.into()));
            }
        } else if read(&d.join("scaling_available_governors"))
            .is_some_and(|a| a.split_whitespace().any(|g| g == PERFORMANCE))
        {
            changes.push((d.join("scaling_governor"), gov, PERFORMANCE.into()));
        }
    }
    (changes, there)
}

fn save(state: &Path, changes: &[Change]) -> std::io::Result<()> {
    let mut text = String::from("# niruwm studio cpu_performance: path, before, set\n");
    for (p, b, s) in changes {
        text.push_str(&format!("{}\t{b}\t{s}\n", p.display()));
    }
    let tmp = state.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, state)
}

fn load(state: &Path) -> Vec<Change> {
    read(state)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let mut f = l.split('\t');
            Some((
                PathBuf::from(f.next()?),
                f.next()?.to_string(),
                f.next()?.to_string(),
            ))
        })
        .collect()
}

fn what(p: &Path) -> &'static str {
    if p.ends_with("energy_performance_preference") {
        "energy preference"
    } else {
        "governor"
    }
}

/// Put the CPUs at full speed; lines for `studio on`. Adds to a state
/// file that is there already (it only ever holds what this changed).
pub fn apply(env: &Env) -> Vec<String> {
    let (changes, there) = plan(&env.cpu);
    if changes.is_empty() {
        // Nothing to say without CPU frequency control (a virtual
        // machine, the tests).
        return if there > 0 {
            vec![format!("CPU: already at {PERFORMANCE} on {there} CPUs")]
        } else {
            Vec::new()
        };
    }
    let mut held = load(&env.state);
    // Recorded before anything is written: a crash in between is put
    // back too (a value that was never written is left alone).
    for c in &changes {
        if !held.iter().any(|h| h.0 == c.0) {
            held.push(c.clone());
        }
    }
    if let Err(e) = save(&env.state, &held) {
        return vec![format!(
            "CPU: not changed (state file {}: {e})",
            env.state.display()
        )];
    }
    let (mut done, mut denied, mut failed) = (0, 0, Vec::new());
    for (p, _, set) in &changes {
        match std::fs::write(p, set) {
            Ok(()) => done += 1,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => denied += 1,
            Err(e) => failed.push(format!("{}: {e}", p.display())),
        }
    }
    // Keep only what holds the value set (a refused write is not held).
    held.retain(|(p, _, set)| read(p).as_deref() == Some(set.as_str()));
    if held.is_empty() {
        let _ = std::fs::remove_file(&env.state);
    } else {
        let _ = save(&env.state, &held);
    }
    let mut lines = Vec::new();
    if done > 0 {
        let (p, before, _) = &changes[0];
        lines.push(format!(
            "CPU: {} {PERFORMANCE} on {done} CPUs (was {before})",
            what(p)
        ));
    }
    if denied > 0 {
        lines.push(format!(
            "CPU: {denied} CPUs left as they are: the CPU's {} is root's (nirux update installs {RULE}; log out and in after joining the audio group)",
            what(&changes[0].0)
        ));
    }
    if let Some(f) = failed.first() {
        lines.push(format!("CPU: {f}"));
    }
    lines
}

/// Put back what `apply` changed (nothing without a state file).
pub fn restore(env: &Env) -> Vec<String> {
    let held = load(&env.state);
    if held.is_empty() {
        let _ = std::fs::remove_file(&env.state);
        return Vec::new();
    }
    let (mut back, mut left) = (0, 0);
    let mut first = None;
    for (p, before, set) in &held {
        if read(p).as_deref() == Some(set.as_str()) {
            if std::fs::write(p, before).is_ok() {
                back += 1;
                first.get_or_insert((what(p), before.clone()));
            }
        } else {
            left += 1;
        }
    }
    let _ = std::fs::remove_file(&env.state);
    let mut lines = Vec::new();
    if let Some((w, before)) = first {
        lines.push(format!("CPU: {w} {before} again on {back} CPUs"));
    }
    if left > 0 {
        lines.push(format!(
            "CPU: {left} CPUs changed meanwhile; left as they are"
        ));
    }
    lines
}

/// Lines for `niructl studio status`: what is held now.
pub fn describe(env: &Env) -> Vec<String> {
    let held = load(&env.state);
    if let Some((p, before, set)) = held.first() {
        return vec![format!(
            "CPU: {} {set} on {} CPUs (was {before})",
            what(p),
            held.len()
        )];
    }
    let (changes, there) = plan(&env.cpu);
    if changes.is_empty() && there > 0 {
        vec![format!("CPU: at {PERFORMANCE} on {there} CPUs")]
    } else if let Some((p, now, _)) = changes.first() {
        vec![format!("CPU: {} {now} (not held by studio mode)", what(p))]
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake(dir: &Path, cpus: usize, gov: &str, epp: Option<&str>) -> Env {
        let cpu = dir.join("cpu");
        std::fs::create_dir_all(&cpu).unwrap();
        std::fs::write(cpu.join("online"), format!("0-{}\n", cpus - 1)).unwrap();
        for n in 0..cpus {
            let d = cpu.join(format!("cpu{n}/cpufreq"));
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("scaling_governor"), format!("{gov}\n")).unwrap();
            std::fs::write(
                d.join("scaling_available_governors"),
                "conservative ondemand userspace powersave performance schedutil\n",
            )
            .unwrap();
            if let Some(e) = epp {
                std::fs::write(d.join("energy_performance_preference"), format!("{e}\n")).unwrap();
            }
        }
        Env {
            cpu,
            state: dir.join("cpuperf.state"),
        }
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("niruwm-cpuperf-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn val(env: &Env, n: usize, f: &str) -> String {
        read(&env.cpu.join(format!("cpu{n}/cpufreq/{f}"))).unwrap()
    }

    #[test]
    fn the_energy_preference_goes_to_performance_and_back_exactly() {
        let d = tmp("epp");
        let env = fake(&d, 4, "powersave", Some("balance_performance"));
        let lines = apply(&env);
        assert_eq!(
            lines,
            vec!["CPU: energy preference performance on 4 CPUs (was balance_performance)"]
        );
        for n in 0..4 {
            assert_eq!(val(&env, n, "energy_performance_preference"), "performance");
            assert_eq!(val(&env, n, "scaling_governor"), "powersave");
        }
        assert!(env.state.exists(), "recorded");
        assert_eq!(
            describe(&env)[0],
            "CPU: energy preference performance on 4 CPUs (was balance_performance)"
        );
        // Applying again (the daemon starts again) changes nothing more.
        apply(&env);
        assert_eq!(load(&env.state).len(), 4);
        let back = restore(&env);
        assert_eq!(
            back,
            vec!["CPU: energy preference balance_performance again on 4 CPUs"]
        );
        for n in 0..4 {
            assert_eq!(
                val(&env, n, "energy_performance_preference"),
                "balance_performance"
            );
        }
        assert!(!env.state.exists());
        assert!(restore(&env).is_empty(), "nothing held");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn without_a_preference_the_governor_changes() {
        let d = tmp("gov");
        let env = fake(&d, 2, "schedutil", None);
        assert_eq!(
            apply(&env),
            vec!["CPU: governor performance on 2 CPUs (was schedutil)"]
        );
        assert_eq!(val(&env, 1, "scaling_governor"), "performance");
        restore(&env);
        assert_eq!(val(&env, 0, "scaling_governor"), "schedutil");
        assert_eq!(val(&env, 1, "scaling_governor"), "schedutil");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_cpu_already_at_performance_is_left_and_nothing_is_recorded() {
        let d = tmp("there");
        // studio: the performance governor (reaper-suite's tuning).
        let env = fake(&d, 3, "performance", Some("performance"));
        assert_eq!(apply(&env), vec!["CPU: already at performance on 3 CPUs"]);
        assert!(!env.state.exists());
        assert!(restore(&env).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_value_changed_meanwhile_is_left_as_it_is() {
        let d = tmp("meanwhile");
        let env = fake(&d, 2, "powersave", Some("balance_power"));
        apply(&env);
        // power-profiles-daemon selected another profile on CPU 1.
        std::fs::write(
            env.cpu.join("cpu1/cpufreq/energy_performance_preference"),
            "power\n",
        )
        .unwrap();
        let lines = restore(&env);
        assert_eq!(
            lines,
            vec![
                "CPU: energy preference balance_power again on 1 CPUs",
                "CPU: 1 CPUs changed meanwhile; left as they are"
            ]
        );
        assert_eq!(
            val(&env, 0, "energy_performance_preference"),
            "balance_power"
        );
        assert_eq!(val(&env, 1, "energy_performance_preference"), "power");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_state_left_by_a_crash_is_put_back() {
        let d = tmp("crash");
        let env = fake(&d, 2, "powersave", Some("balance_performance"));
        apply(&env);
        // The daemon died; a new one restores from the file alone.
        let again = Env {
            cpu: env.cpu.clone(),
            state: env.state.clone(),
        };
        assert_eq!(restore(&again).len(), 1);
        assert_eq!(
            val(&env, 0, "energy_performance_preference"),
            "balance_performance"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn root_only_files_change_nothing_and_say_why() {
        use std::os::unix::fs::PermissionsExt;
        // SAFETY: a plain query.
        if unsafe { libc::geteuid() } == 0 {
            return; // root writes read-only files anyway
        }
        let d = tmp("denied");
        let env = fake(&d, 2, "powersave", Some("balance_performance"));
        for n in 0..2 {
            let p = env
                .cpu
                .join(format!("cpu{n}/cpufreq/energy_performance_preference"));
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o444)).unwrap();
        }
        let lines = apply(&env);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains(RULE), "{lines:?}");
        assert!(!env.state.exists(), "nothing held");
        assert_eq!(
            val(&env, 0, "energy_performance_preference"),
            "balance_performance"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn no_cpufreq_changes_nothing_and_says_nothing() {
        let d = tmp("none");
        std::fs::create_dir_all(d.join("cpu")).unwrap();
        std::fs::write(d.join("cpu/online"), "0-1\n").unwrap();
        let env = Env {
            cpu: d.join("cpu"),
            state: d.join("s"),
        };
        assert!(apply(&env).is_empty());
        assert!(!env.state.exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
