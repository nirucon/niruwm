//! Real X11 integration. Run in an isolated server: xvfb-run cargo test --test x11 -- --ignored
use std::{
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use x11rb::{
    connection::Connection, protocol::xproto::*, rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};
struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn atom(c: &RustConnection, n: &str) -> Atom {
    c.intern_atom(false, n.as_bytes())
        .unwrap()
        .reply()
        .unwrap()
        .atom
}
fn values(c: &RustConnection, w: Window, n: &str) -> Vec<u32> {
    c.get_property(false, w, atom(c, n), AtomEnum::ANY, 0, 1024)
        .unwrap()
        .reply()
        .unwrap()
        .value32()
        .map(|v| v.collect())
        .unwrap_or_default()
}
fn text(c: &RustConnection, w: Window, n: &str) -> String {
    c.get_property(false, w, atom(c, n), AtomEnum::ANY, 0, 1024)
        .unwrap()
        .reply()
        .unwrap()
        .value
        .into_iter()
        .map(char::from)
        .collect::<String>()
        .trim()
        .to_string()
}
fn wait(mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !f() {
        assert!(Instant::now() < end, "X11 condition timed out");
        thread::sleep(Duration::from_millis(20));
    }
}
fn message(c: &RustConnection, root: Window, w: Window, name: &str, data: [u32; 5]) {
    c.send_event(
        false,
        root,
        EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
        ClientMessageEvent::new(32, w, atom(c, name), data),
    )
    .unwrap();
    c.flush().unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn hiding_bar_sends_term_before_forced_cleanup() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("niruwm-bar-term-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        "[bar]\nenabled = true\n[wallpaper]\nenabled = false\n",
    )
    .unwrap();
    let bar = dir.join("bin/nirubar");
    // The window manager asks the bar's version first (one process for
    // every monitor needs NIRUBAR 0.37.0); then the bar records how it was
    // started.
    std::fs::write(&bar, "#!/bin/sh\n[ \"$1\" = --version ] && { echo 'NIRUBAR 0.37.0'; exit 0; }\ntrap 'printf term > \"$BAR_TERM_TEST\"; exit 0' TERM\nprintf '%s' \"$*\" > \"$BAR_START_TEST\"\nwhile :; do sleep 0.05; done\n").unwrap();
    std::fs::set_permissions(&bar, std::fs::Permissions::from_mode(0o755)).unwrap();
    let started = dir.join("started");
    let stopped = dir.join("stopped");
    let _wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", dir.join("bin").display()),
            )
            .env("BAR_START_TEST", &started)
            .env("BAR_TERM_TEST", &stopped)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let (c, screen) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[screen].root;
    wait(|| std::fs::read_to_string(&started).is_ok_and(|args| args.contains("--position")));
    // One bar process for every monitor.
    assert_eq!(
        std::fs::read_to_string(&started).unwrap(),
        "--all-monitors --position top"
    );
    message(&c, root, root, "_NIRUWM_COMMAND", [12, 3, 0, 0, 0]);
    wait(|| stopped.is_file());
    assert_eq!(std::fs::read_to_string(&stopped).unwrap(), "term");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn unchanged_desktop_properties_do_not_emit_repeated_notifications() {
    let dir = std::env::temp_dir().join(format!("niruwm-property-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let _wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("PATH", "/nonexistent")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    c.change_window_attributes(
        root,
        &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
    )
    .unwrap()
    .check()
    .unwrap();
    wait(|| {
        values(&c, root, "_NET_SUPPORTING_WM_CHECK")
            .first()
            .copied()
            .is_some_and(|window| {
                c.get_window_attributes(window)
                    .ok()
                    .and_then(|cookie| cookie.reply().ok())
                    .is_some()
                    && values(&c, window, "_NET_SUPPORTING_WM_CHECK") == vec![window]
            })
    });
    wait(|| !values(&c, root, "_NET_NUMBER_OF_DESKTOPS").is_empty());
    thread::sleep(Duration::from_millis(200));
    while c.poll_for_event().unwrap().is_some() {}
    let monitored: Vec<Atom> = [
        "_NET_CURRENT_DESKTOP",
        "_NET_NUMBER_OF_DESKTOPS",
        "_NET_CLIENT_LIST",
        "_NET_CLIENT_LIST_STACKING",
        "_NET_DESKTOP_NAMES",
        "_NIRUWM_MONITORS",
    ]
    .iter()
    .map(|name| atom(&c, name))
    .collect();
    for _ in 0..3 {
        message(&c, root, root, "_NIRUWM_COMMAND", [1, 0, 0, 0, 0]);
    }
    thread::sleep(Duration::from_millis(300));
    while let Some(event) = c.poll_for_event().unwrap() {
        if let x11rb::protocol::Event::PropertyNotify(event) = event {
            assert!(
                !monitored.contains(&event.atom),
                "unchanged desktop property was republished"
            );
        }
    }
    message(&c, root, root, "_NIRUWM_COMMAND", [1, 1, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![1]);
    let window = c.generate_id().unwrap();
    c.create_window(
        0,
        window,
        root,
        20,
        20,
        200,
        150,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new(),
    )
    .unwrap();
    c.map_window(window).unwrap();
    c.flush().unwrap();
    wait(|| values(&c, root, "_NET_CLIENT_LIST") == vec![window]);
    while c.poll_for_event().unwrap().is_some() {}
    let list_atom = atom(&c, "_NET_CLIENT_LIST");
    message(&c, root, window, "_NET_WM_DESKTOP", [0, 0, 0, 0, 0]);
    wait(|| values(&c, window, "_NET_WM_DESKTOP") == vec![0]);
    let mut saw_list_notification = false;
    wait(|| {
        while let Some(event) = c.poll_for_event().unwrap() {
            if matches!(event, x11rb::protocol::Event::PropertyNotify(e) if e.window == root && e.atom == list_atom)
            {
                saw_list_notification = true;
            }
        }
        saw_list_notification
    });
    c.destroy_window(window).unwrap();
    c.flush().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}
#[test]
#[ignore = "requires isolated X server"]
fn window_lifecycle_tags_fullscreen_and_ownership() {
    let dir = std::env::temp_dir().join(format!("niruwm-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("PATH", "/nonexistent")
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    // A previous WM may have left a root property pointing at a destroyed
    // window. Wait for the current WM's live self-referential check window,
    // otherwise the duplicate process can win the startup race and hang.
    wait(|| {
        values(&c, root, "_NET_SUPPORTING_WM_CHECK")
            .first()
            .copied()
            .is_some_and(|window| {
                c.get_window_attributes(window)
                    .ok()
                    .and_then(|cookie| cookie.reply().ok())
                    .is_some()
                    && values(&c, window, "_NET_SUPPORTING_WM_CHECK") == vec![window]
            })
    });
    let duplicate = Command::new(env!("CARGO_BIN_EXE_niruwm"))
        .env("XDG_CONFIG_HOME", &dir)
        .output()
        .unwrap();
    assert!(!duplicate.status.success());
    assert!(String::from_utf8_lossy(&duplicate.stderr).contains("Another window manager"));
    let mut windows = vec![];
    for _ in 0..3 {
        let w = c.generate_id().unwrap();
        c.create_window(
            0,
            w,
            root,
            20,
            40,
            320,
            240,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new(),
        )
        .unwrap();
        c.map_window(w).unwrap();
        windows.push(w);
    }
    c.flush().unwrap();
    wait(|| values(&c, root, "_NET_CLIENT_LIST").len() == 3);
    let g = c.get_geometry(windows[0]).unwrap().reply().unwrap();
    // The window sits below whatever the top bar reserves. A test PATH has no
    // bar, so the reservation is the configured bar height, never a whole
    // screen: a second screen's bar must not push its windows to the bottom.
    assert!(g.y > 0 && g.y <= 64, "tiled window started at {}", g.y);
    assert!(g.width > 320);
    message(&c, root, root, "_NET_CURRENT_DESKTOP", [1, 0, 0, 0, 0]);
    wait(|| {
        c.get_window_attributes(windows[0])
            .unwrap()
            .reply()
            .unwrap()
            .map_state
            == MapState::UNMAPPED
    });
    // Bursty tag switches previously exposed delayed UnmapNotify bookkeeping errors.
    for i in 0..50 {
        message(&c, root, root, "_NET_CURRENT_DESKTOP", [i % 2, 0, 0, 0, 0]);
    }
    message(&c, root, root, "_NET_CURRENT_DESKTOP", [0, 0, 0, 0, 0]);
    wait(|| {
        values(&c, root, "_NET_CURRENT_DESKTOP") == vec![0]
            && c.get_window_attributes(windows[0])
                .unwrap()
                .reply()
                .unwrap()
                .map_state
                == MapState::VIEWABLE
    });
    assert_eq!(values(&c, root, "_NET_CLIENT_LIST").len(), 3);
    let full = atom(&c, "_NET_WM_STATE_FULLSCREEN");
    message(&c, root, windows[0], "_NET_WM_STATE", [1, full, 0, 0, 0]);
    // The property is published before the geometry request is flushed. Wait
    // for the applied rectangle, not only for the state atom.
    wait(|| {
        let g = c.get_geometry(windows[0]).unwrap().reply().unwrap();
        g.y == 0 && g.width == c.setup().roots[s].width_in_pixels
    });
    let g = c.get_geometry(windows[0]).unwrap().reply().unwrap();
    assert_eq!(g.y, 0);
    assert_eq!(g.width, c.setup().roots[s].width_in_pixels);
    let dialog = c.generate_id().unwrap();
    c.create_window(
        0,
        dialog,
        root,
        100,
        100,
        400,
        300,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new(),
    )
    .unwrap();
    let transient = atom(&c, "WM_TRANSIENT_FOR");
    c.change_property32(
        PropMode::REPLACE,
        dialog,
        transient,
        AtomEnum::WINDOW,
        &[windows[0]],
    )
    .unwrap();
    c.map_window(dialog).unwrap();
    c.flush().unwrap();
    wait(|| values(&c, root, "_NET_CLIENT_LIST").len() == 4);
    let tree = c.query_tree(root).unwrap().reply().unwrap();
    let dialog_at = tree.children.iter().position(|w| *w == dialog).unwrap();
    let parent_at = tree.children.iter().position(|w| *w == windows[0]).unwrap();
    assert!(
        dialog_at > parent_at,
        "transient dialog was stacked below its fullscreen parent"
    );
    let stacking = values(&c, root, "_NET_CLIENT_LIST_STACKING");
    let dialog_at = stacking.iter().position(|w| *w == dialog).unwrap();
    let parent_at = stacking.iter().position(|w| *w == windows[0]).unwrap();
    assert!(
        dialog_at > parent_at,
        "_NET_CLIENT_LIST_STACKING did not match the X stacking order"
    );
    c.destroy_window(dialog).unwrap();
    c.flush().unwrap();
    wait(|| values(&c, root, "_NET_CLIENT_LIST").len() == 3);
    message(&c, root, windows[0], "_NET_WM_STATE", [0, full, 0, 0, 0]);
    wait(|| !values(&c, windows[0], "_NET_WM_STATE").contains(&full));
    c.destroy_window(windows[1]).unwrap();
    c.flush().unwrap();
    wait(|| values(&c, root, "_NET_CLIENT_LIST").len() == 2);
    message(&c, root, root, "_NET_CURRENT_DESKTOP", [1, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![1]);
    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| wm.0.try_wait().unwrap().is_some());
    assert_eq!(
        c.get_window_attributes(windows[0])
            .unwrap()
            .reply()
            .unwrap()
            .map_state,
        MapState::VIEWABLE
    );
    std::fs::remove_dir_all(dir).unwrap();
}

/// The lock key is a manual lock; `niructl lock` from a script is silent
/// unless it says `--manual`. A stand-in NIRULOCK records NIRULOCK_REASON.
#[test]
#[ignore = "requires isolated X server and xdotool"]
fn lock_reasons_reach_the_locker() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("niruwm-lock-reason-{}", std::process::id()));
    let bin = dir.join("home/.local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(dir.join("config/niruwm")).unwrap();
    std::fs::write(
        dir.join("config/niruwm/config.toml"),
        "[bar]\nenabled = false\n",
    )
    .unwrap();
    let log = dir.join("reasons");
    std::fs::write(
        bin.join("nirulock"),
        format!(
            "#!/bin/sh\nprintf '%s %s\\n' \"${{NIRULOCK_REASON:-none}}\" \"$*\" >> '{}'\n",
            log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(bin.join("nirulock"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let reasons = || std::fs::read_to_string(&log).unwrap_or_default();
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    let _wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("HOME", dir.join("home"))
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env("PATH", &path)
            .env_remove("NIRULOCK_REASON")
            .spawn()
            .unwrap(),
    );
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());
    assert!(Command::new("xdotool")
        .args(["key", "super+Escape"])
        .status()
        .unwrap()
        .success());
    wait(|| reasons().lines().count() == 1);
    // The reason travels in the environment: an older NIRULOCK rejects
    // unknown arguments, so none are passed.
    assert_eq!(reasons(), "manual \n");
    // The stand-in never publishes readiness, so each niructl call ends with
    // an error after its wait; only the recorded reason matters here.
    for (args, want) in [
        (&["lock"][..], "script"),
        (&["lock", "--silent"][..], "script"),
        (&["lock", "--manual"][..], "manual"),
        (&["lock", "--reason", "session"][..], "session"),
    ] {
        let before = reasons().lines().count();
        let _ = Command::new(env!("CARGO_BIN_EXE_niructl"))
            .args(args)
            .env("HOME", dir.join("home"))
            .env("PATH", &path)
            .env_remove("NIRULOCK_REASON")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        let lines = reasons();
        assert_eq!(lines.lines().count(), before + 1, "{args:?}");
        assert_eq!(
            lines.lines().last(),
            Some(format!("{want} ").as_str()),
            "{args:?}"
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server and xdotool"]
fn partial_key_overrides_preserve_defaults_and_helpers_are_reaped() {
    let dir = std::env::temp_dir().join(format!("niruwm-bindings-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::write(dir.join("niruwm/config.toml"),
        "[bar]\nenabled = false\n[[keys]]\nkeys = \"super+x\"\naction = \"tag 2\"\n[[keys]]\nkeys = \"super+z\"\naction = \"shell true\"\n[[keys]]\nkeys = \"super+p\"\naction = \"unbind\"\n").unwrap();
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    let mut wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .spawn()
            .unwrap(),
    );
    wait(|| {
        values(&c, root, "_NET_SUPPORTING_WM_CHECK")
            .first()
            .is_some_and(|owner| {
                c.get_window_attributes(*owner)
                    .ok()
                    .and_then(|r| r.reply().ok())
                    .is_some()
            })
    });
    let key = |key: &str| {
        assert!(Command::new("xdotool")
            .args(["key", key])
            .status()
            .unwrap()
            .success())
    };
    key("super+3");
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![2]);
    key("super+x");
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![1]);
    let setup = c.setup();
    let mapping = c
        .get_keyboard_mapping(setup.min_keycode, setup.max_keycode - setup.min_keycode + 1)
        .unwrap()
        .reply()
        .unwrap();
    let p = mapping
        .keysyms
        .chunks(mapping.keysyms_per_keycode as usize)
        .position(|symbols| symbols.contains(&0x70))
        .unwrap() as u8
        + setup.min_keycode;
    // An unbound key is genuinely available to another client, not a grabbed no-op.
    c.grab_key(
        false,
        root,
        ModMask::M4,
        p,
        GrabMode::ASYNC,
        GrabMode::ASYNC,
    )
    .unwrap()
    .check()
    .unwrap();
    c.ungrab_key(p, root, ModMask::M4).unwrap();
    for _ in 0..8 {
        key("super+z");
    }
    let children = format!("/proc/{0}/task/{0}/children", wm.0.id());
    wait(|| {
        std::fs::read_to_string(&children)
            .unwrap()
            .trim()
            .is_empty()
    });
    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| wm.0.try_wait().unwrap().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn reload_and_theme_acknowledge_applied_state() {
    let dir = std::env::temp_dir().join(format!("niruwm-ack-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    let config = dir.join("niruwm/config.toml");
    std::fs::write(&config, "theme = \"niru-noir\"\n[bar]\nenabled = false\n").unwrap();
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    let mut wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("XDG_STATE_HOME", &dir)
            .env("PATH", "/nonexistent")
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    // A property from the previous test survives its window manager. Wait for
    // a check window that actually exists before sending events to the root.
    wait(|| {
        values(&c, root, "_NET_SUPPORTING_WM_CHECK")
            .first()
            .is_some_and(|owner| {
                c.get_window_attributes(*owner)
                    .ok()
                    .and_then(|r| r.reply().ok())
                    .is_some()
            })
    });
    let theme = || {
        c.get_property(
            false,
            root,
            atom(&c, "_NIRUWM_THEME"),
            AtomEnum::ANY,
            0,
            128,
        )
        .unwrap()
        .reply()
        .unwrap()
        .value
    };
    wait(|| theme() == b"niru-noir");
    assert_eq!(values(&c, root, "_NIRUWM_ACK_CONTROL"), vec![1]);

    // A control reload carries a serial and is only acknowledged after the
    // configuration was actually applied.
    message(&c, root, root, "_NIRUWM_COMMAND", [4, 4242, 0, 0, 0]);
    wait(|| values(&c, root, "_NIRUWM_CONFIG_ACK") == vec![4242]);

    let niructl = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_niructl"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("XDG_STATE_HOME", &dir)
            .env("PATH", "/nonexistent")
            .args(args)
            .output()
            .unwrap()
    };
    let out = niructl(&["theme", "niru-nord"]);
    assert!(
        out.status.success(),
        "theme failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    wait(|| theme() == b"niru-nord");

    // The old implementation slept 30 ms and reported success even when the
    // window manager rejected the file. This must now fail observably while
    // the working theme stays in effect.
    std::fs::write(&config, "theme = \"niru-nord\"\n[bar\n").unwrap();
    let out = niructl(&["reload"]);
    assert!(!out.status.success(), "invalid config reported success");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("rejected"),
        "unexpected error: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let ack = values(&c, root, "_NIRUWM_CONFIG_ACK");
    assert!(ack.first().is_some_and(|v| v & 0x8000_0000 != 0));
    assert_eq!(theme(), b"niru-nord");

    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| wm.0.try_wait().unwrap().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server and xterm"]
fn session_restore_matches_windows_and_keeps_saved_focus() {
    let dir = std::env::temp_dir().join(format!("niruwm-restore-{}", std::process::id()));
    let state = dir.join("state");
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::create_dir_all(state.join("niruwm")).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        "theme = \"niru-noir\"\nrestore_session = true\n[bar]\nenabled = false\n",
    )
    .unwrap();
    // Two independent commands with different placements. The second one is
    // floating on workspace 1 and had focus; the first is tiled on workspace 3.
    let session = "xterm\u{1f}-title\u{1f}rest-two\u{1f}-e\u{1f}sleep\u{1f}3\t2\t0\t0\t1\n\
         xterm\u{1f}-title\u{1f}rest-zero\u{1f}-e\u{1f}sleep\u{1f}3\t0\t0\t1\t0\n";
    std::fs::write(state.join("niruwm/session.tsv"), session).unwrap();

    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    let mut wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("XDG_STATE_HOME", &state)
            .env("PATH", "/usr/bin:/bin")
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait(|| {
        values(&c, root, "_NET_SUPPORTING_WM_CHECK")
            .first()
            .is_some_and(|owner| {
                c.get_window_attributes(*owner)
                    .ok()
                    .and_then(|r| r.reply().ok())
                    .is_some()
            })
    });
    wait(|| values(&c, root, "_NET_CLIENT_LIST").len() == 2);
    // Restore waits for the mapped windows, then shows the saved focus.
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![2]);
    let clients = values(&c, root, "_NET_CLIENT_LIST");
    let desktop = |w: Window| values(&c, w, "_NET_WM_DESKTOP").first().copied();
    let focused = clients
        .iter()
        .copied()
        .find(|w| desktop(*w) == Some(2))
        .expect("the focused saved window on workspace 3");
    let floating = clients
        .iter()
        .copied()
        .find(|w| desktop(*w) == Some(0))
        .expect("the tiled saved window on workspace 1");
    assert_eq!(values(&c, root, "_NET_ACTIVE_WINDOW"), vec![focused]);
    let focused_width = c.get_geometry(focused).unwrap().reply().unwrap().width;
    let floating_width = c.get_geometry(floating).unwrap().reply().unwrap().width;
    let screen_width = c.setup().roots[s].width_in_pixels;
    assert_eq!(focused_width, screen_width, "focused window was not tiled");
    assert!(
        floating_width < screen_width / 2,
        "saved floating state was not restored (width {floating_width})"
    );
    // Stop the test applications before the next test starts its own manager.
    for window in [focused, floating] {
        if let Some(pid) = values(&c, window, "_NET_WM_PID").first() {
            let _ = Command::new("kill").arg(pid.to_string()).status();
        }
    }

    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| wm.0.try_wait().unwrap().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn bar_bottom_hides_and_returns_without_breaking_work_area() {
    let dir = std::env::temp_dir().join(format!("niruwm-bar-test-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        "[bar]\nenabled = true\nposition = \"bottom\"\n",
    )
    .unwrap();
    let _wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("PATH", "/nonexistent")
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    let screen_h = c.setup().roots[s].height_in_pixels;
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());
    let w = c.generate_id().unwrap();
    c.create_window(
        0,
        w,
        root,
        20,
        40,
        320,
        240,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new(),
    )
    .unwrap();
    c.map_window(w).unwrap();
    c.flush().unwrap();
    wait(|| values(&c, root, "_NET_CLIENT_LIST") == vec![w]);
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_niructl"))
            .env("XDG_CONFIG_HOME", &dir)
            .args(args)
            .output()
            .unwrap()
    };
    let bottom = c.get_geometry(w).unwrap().reply().unwrap();
    assert!(bottom.y < 20, "bottom bar window started at {}", bottom.y);
    assert!(
        bottom.y + i16::try_from(bottom.height).unwrap() < i16::try_from(screen_h).unwrap() - 20,
        "bottom bar did not reserve space"
    );
    assert!(run(&["bar", "hide"]).status.success());
    wait(|| text(&c, root, "_NIRUWM_BAR_STATE") == "hidden");
    // Bar state is published before the asynchronous geometry requests have
    // necessarily reached this independent X connection.
    wait(|| c.get_geometry(w).unwrap().reply().unwrap().height > bottom.height);
    let hidden = c.get_geometry(w).unwrap().reply().unwrap();
    assert!(
        hidden.height > bottom.height,
        "hidden bar did not free space"
    );
    assert!(run(&["bar", "show"]).status.success());
    wait(|| text(&c, root, "_NIRUWM_BAR_STATE") == "bottom");
    wait(|| c.get_geometry(w).unwrap().reply().unwrap().height < hidden.height);
    let shown = c.get_geometry(w).unwrap().reply().unwrap();
    assert!(
        shown.height < hidden.height,
        "shown bar did not reserve space"
    );
    assert!(run(&["bar", "top"]).status.success());
    wait(|| text(&c, root, "_NIRUWM_BAR_STATE") == "top");
    wait(|| c.get_geometry(w).unwrap().reply().unwrap().y > bottom.y);
    let top = c.get_geometry(w).unwrap().reply().unwrap();
    assert!(top.y > bottom.y, "top bar did not move the work area down");
}

#[test]
#[ignore = "requires isolated X server and xdotool"]
fn super_drag_tiles_a_window_on_the_target_monitor() {
    let dir = std::env::temp_dir().join(format!("niruwm-drag-test-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        "[bar]\nenabled = false\n[wallpaper]\nenabled = false\n",
    )
    .unwrap();

    // Get the real root geometry first, then describe two monitors that cover
    // it. Xvfb has one output, so the acceptance seam supplies RandR geometry.
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    let screen_w = c.setup().roots[s].width_in_pixels;
    let screen_h = c.setup().roots[s].height_in_pixels;
    let left_w = screen_w / 2;
    let right_w = screen_w.saturating_sub(left_w);
    let layouts = dir.join("monitors.txt");
    std::fs::write(
        &layouts,
        format!("LEFT {left_w}x{screen_h}+0+0\nRIGHT {right_w}x{screen_h}+{left_w}+0\n"),
    )
    .unwrap();

    let mut _wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("NIRU_RANDR_EMU", &layouts)
            .env("PATH", "/nonexistent")
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait(|| {
        let monitors = text(&c, root, "_NIRUWM_MONITORS");
        monitors.contains("LEFT") && monitors.contains("RIGHT")
    });

    let run = |args: &[&str]| {
        assert!(
            Command::new("xdotool")
                .args(args)
                .status()
                .unwrap()
                .success(),
            "xdotool {args:?} failed"
        );
    };
    let pause = || thread::sleep(Duration::from_millis(80));
    let create = |name: u32| {
        let w = c.generate_id().unwrap();
        c.create_window(
            0,
            w,
            root,
            20,
            40,
            320,
            240,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new(),
        )
        .unwrap();
        c.map_window(w).unwrap();
        c.flush().unwrap();
        assert!(name > 0);
        w
    };

    // A window opened under the pointer on the left screen.
    run(&["mousemove", "--sync", "100", "100"]);
    pause();
    let left = create(1);
    wait(|| values(&c, root, "_NET_CLIENT_LIST").contains(&left));
    wait(|| {
        let g = c.get_geometry(left).unwrap().reply().unwrap();
        g.width > left_w / 2 && g.height > screen_h / 2
    });

    // A second window on the right screen, so the drop has an existing tile
    // to join rather than an empty workspace.
    run(&[
        "mousemove",
        "--sync",
        &(left_w + right_w / 2).to_string(),
        "100",
    ]);
    pause();
    let right = create(2);
    wait(|| values(&c, root, "_NET_CLIENT_LIST").contains(&right));
    wait(|| values(&c, right, "_NET_WM_DESKTOP") == vec![10]);

    let before = c.get_geometry(left).unwrap().reply().unwrap();
    let start_x = before.x + i16::try_from(before.width / 2).unwrap();
    let start_y = before.y + i16::try_from(before.height / 2).unwrap();
    let target_x = left_w as i16 + i16::try_from(right_w / 4).unwrap();
    run(&[
        "mousemove",
        "--sync",
        &start_x.to_string(),
        &start_y.to_string(),
    ]);
    pause();
    run(&["keydown", "Super"]);
    pause();
    run(&["mousedown", "1"]);
    pause();
    // Cross the boundary with real motion events; xdotool emits ButtonPress,
    // MotionNotify and ButtonRelease exactly like a physical mouse.
    run(&[
        "mousemove",
        "--sync",
        &(start_x + 80).to_string(),
        &start_y.to_string(),
    ]);
    pause();
    let during_small = c.get_geometry(left).unwrap().reply().unwrap();
    let outer = |g: &x11rb::protocol::xproto::GetGeometryReply| {
        (g.width + g.border_width * 2, g.height + g.border_width * 2)
    };
    assert_eq!(
        outer(&during_small),
        outer(&before),
        "starting a drag restored the window's pre-tiling size"
    );
    run(&[
        "mousemove",
        "--sync",
        &target_x.to_string(),
        &start_y.to_string(),
    ]);
    pause();
    let during = c.get_geometry(left).unwrap().reply().unwrap();
    assert!(
        during.x > i16::try_from(left_w / 2).unwrap(),
        "the window did not follow the pointer across the boundary"
    );
    // Mapping an unrelated window delivers a MapRequest to the manager while
    // the pointer is still grabbed. arrange() must not clamp the dragged
    // window back to the source monitor when that happens.
    let extra = create(3);
    wait(|| values(&c, root, "_NET_CLIENT_LIST").contains(&extra));
    let after_map = c.get_geometry(left).unwrap().reply().unwrap();
    assert_eq!(
        (after_map.x, after_map.y, outer(&after_map)),
        (during.x, during.y, outer(&during)),
        "an unrelated MapRequest moved the window during the drag"
    );
    run(&["mouseup", "1"]);
    run(&["keyup", "Super"]);

    wait(|| values(&c, left, "_NET_WM_DESKTOP") == vec![10]);
    wait(|| values(&c, extra, "_NET_WM_DESKTOP") == vec![10]);
    let after = c.get_geometry(left).unwrap().reply().unwrap();
    assert!(
        after.x >= i16::try_from(left_w).unwrap(),
        "dragged window stayed on the left screen: x={} left_width={left_w}",
        after.x
    );
    assert!(
        after.width < right_w / 2,
        "dragged window did not join the target stack: width={} target_width={right_w}",
        after.width
    );
    assert!(
        after.height > screen_h / 4,
        "dragged window was not tiled to the target height: height={}",
        after.height
    );
    assert!(values(&c, right, "_NET_WM_DESKTOP") == vec![10]);

    // Destroy this test's clients before stopping the manager so the next
    // ignored test starts with an empty root window.
    for window in [left, right, extra] {
        c.destroy_window(window).unwrap();
    }
    c.flush().unwrap();
    wait(|| values(&c, root, "_NET_CLIENT_LIST").is_empty());

    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| _wm.0.try_wait().unwrap().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn a_client_that_withdrew_itself_stays_hidden() {
    let dir = std::env::temp_dir().join(format!("niruwm-withdrawn-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        "[bar]\nenabled = false\n[wallpaper]\nenabled = false\n",
    )
    .unwrap();
    let mut wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("PATH", "/nonexistent")
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());
    let w = c.generate_id().unwrap();
    c.create_window(
        0,
        w,
        root,
        20,
        40,
        320,
        240,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new(),
    )
    .unwrap();
    c.map_window(w).unwrap();
    c.flush().unwrap();
    wait(|| values(&c, root, "_NET_CLIENT_LIST") == vec![w]);
    wait(|| c.get_geometry(w).unwrap().reply().unwrap().width > 320);

    // The client hides itself, as a tray application does.
    c.unmap_window(w).unwrap();
    c.flush().unwrap();
    thread::sleep(Duration::from_millis(200));
    message(&c, root, root, "_NET_CURRENT_DESKTOP", [1, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![1]);
    message(&c, root, root, "_NET_CURRENT_DESKTOP", [0, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![0]);
    thread::sleep(Duration::from_millis(100));
    assert_eq!(
        c.get_window_attributes(w)
            .unwrap()
            .reply()
            .unwrap()
            .map_state,
        MapState::UNMAPPED,
        "a withdrawn client was remapped by a workspace round trip"
    );

    c.destroy_window(w).unwrap();
    c.flush().unwrap();
    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| wm.0.try_wait().unwrap().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn the_window_left_takes_the_space_of_one_closed_to_a_tray() {
    let dir = std::env::temp_dir().join(format!("niruwm-tray-close-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        "[bar]\nenabled = false\n[wallpaper]\nenabled = false\n",
    )
    .unwrap();
    let mut wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("PATH", "/nonexistent")
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    let screen_w = c.setup().roots[s].width_in_pixels;
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());
    let first = create(&c, root, b"teams\0Teams\0");
    wait(|| values(&c, root, "_NET_CLIENT_LIST") == vec![first]);
    wait(|| geometry(&c, first).2 > screen_w / 2);
    let whole = geometry(&c, first);
    let second = create(&c, root, b"tray\0Tray\0");
    wait(|| values(&c, root, "_NET_CLIENT_LIST").len() == 2);
    wait(|| geometry(&c, first).2 < whole.2 - 100);

    // The second window closes to its tray: it unmaps itself. The first gets
    // the whole screen back without a workspace switch, and the keyboard.
    c.unmap_window(second).unwrap();
    c.flush().unwrap();
    wait(|| geometry(&c, first) == whole);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![first]);

    // Opened again from the tray: both tile once more.
    c.map_window(second).unwrap();
    c.flush().unwrap();
    wait(|| mapped(&c, second));
    wait(|| geometry(&c, first).2 < whole.2 - 100);

    c.destroy_window(second).unwrap();
    c.destroy_window(first).unwrap();
    c.flush().unwrap();
    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| wm.0.try_wait().unwrap().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn coming_back_to_a_workspace_focuses_the_window_last_used_there() {
    let dir = std::env::temp_dir().join(format!("niruwm-last-focus-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        "[bar]\nenabled = false\n[wallpaper]\nenabled = false\n",
    )
    .unwrap();
    let mut wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("PATH", "/nonexistent")
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());
    let first = create(&c, root, b"first\0First\0");
    wait(|| values(&c, root, "_NET_CLIENT_LIST") == vec![first]);
    let second = create(&c, root, b"second\0Second\0");
    wait(|| values(&c, root, "_NET_CLIENT_LIST").len() == 2);
    // Use the first window, go to another workspace and come back.
    message(&c, root, first, "_NET_ACTIVE_WINDOW", [2, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![first]);
    message(&c, root, root, "_NET_CURRENT_DESKTOP", [1, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![1]);
    message(&c, root, root, "_NET_CURRENT_DESKTOP", [0, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![0]);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![first]);
    // And the other one.
    message(&c, root, second, "_NET_ACTIVE_WINDOW", [2, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![second]);
    message(&c, root, root, "_NET_CURRENT_DESKTOP", [1, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![1]);
    message(&c, root, root, "_NET_CURRENT_DESKTOP", [0, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![second]);
    // The remembered window closes: another one there takes the focus.
    c.destroy_window(second).unwrap();
    c.flush().unwrap();
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![first]);

    c.destroy_window(first).unwrap();
    c.flush().unwrap();
    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| wm.0.try_wait().unwrap().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn a_window_withdrawn_while_its_workspace_is_hidden_stays_hidden() {
    let dir = std::env::temp_dir().join(format!("niruwm-hidden-withdraw-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        "[bar]\nenabled = false\n[wallpaper]\nenabled = false\n",
    )
    .unwrap();
    let mut wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("PATH", "/nonexistent")
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    let screen_w = c.setup().roots[s].width_in_pixels;
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());
    let teams = create(&c, root, b"teams\0Teams\0");
    wait(|| values(&c, root, "_NET_CLIENT_LIST") == vec![teams]);
    wait(|| geometry(&c, teams).2 > screen_w / 2);
    let whole = geometry(&c, teams).2;
    let drive = create(&c, root, b"niruprodrive\0NIRUPRODRIVE\0");
    wait(|| values(&c, root, "_NET_CLIENT_LIST").len() == 2);
    wait(|| geometry(&c, teams).2 < whole - 100);
    let mapped = |w: Window| {
        c.get_window_attributes(w)
            .unwrap()
            .reply()
            .unwrap()
            .map_state
            == MapState::VIEWABLE
    };

    // Leave the workspace: the WM hides both windows.
    message(&c, root, root, "_NET_CURRENT_DESKTOP", [1, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![1]);
    wait(|| !mapped(drive));

    // The tray app closes its window meanwhile (ICCCM 4.1.4): the window is
    // already unmapped, so only the synthetic UnmapNotify tells the WM.
    c.unmap_window(drive).unwrap();
    let ev = UnmapNotifyEvent {
        response_type: UNMAP_NOTIFY_EVENT,
        sequence: 0,
        event: root,
        window: drive,
        from_configure: false,
    };
    c.send_event(
        false,
        root,
        EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
        ev,
    )
    .unwrap();
    c.flush().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));

    // Coming back shows Teams on the whole screen, not an empty window.
    message(&c, root, root, "_NET_CURRENT_DESKTOP", [0, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![0]);
    wait(|| mapped(teams));
    wait(|| geometry(&c, teams).2 == whole);
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(!mapped(drive), "the withdrawn window was shown again");

    // Opening it again works as before.
    c.map_window(drive).unwrap();
    c.flush().unwrap();
    wait(|| mapped(drive));

    c.destroy_window(drive).unwrap();
    c.destroy_window(teams).unwrap();
    c.flush().unwrap();
    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| wm.0.try_wait().unwrap().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn a_tray_icon_is_never_a_tile() {
    let dir = std::env::temp_dir().join(format!("niruwm-tray-icon-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        "[bar]\nenabled = false\n[wallpaper]\nenabled = false\n",
    )
    .unwrap();
    let mut wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("PATH", "/nonexistent")
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    let screen_w = c.setup().roots[s].width_in_pixels;
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());
    let teams = create(&c, root, b"teams\0Teams\0");
    wait(|| values(&c, root, "_NET_CLIENT_LIST") == vec![teams]);
    wait(|| geometry(&c, teams).2 > screen_w / 2);
    let whole = geometry(&c, teams);

    // An icon waiting for a tray (it has _XEMBED_INFO) is left alone.
    let icon = c.generate_id().unwrap();
    c.create_window(
        0,
        icon,
        root,
        0,
        0,
        22,
        22,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new(),
    )
    .unwrap();
    let xembed = atom(&c, "_XEMBED_INFO");
    c.change_property32(PropMode::REPLACE, icon, xembed, xembed, &[0, 1])
        .unwrap();
    c.map_window(icon).unwrap();
    c.flush().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(400));
    assert_eq!(values(&c, root, "_NET_CLIENT_LIST"), vec![teams]);
    assert_eq!(geometry(&c, teams), whole);

    // A managed window that a bar takes into itself leaves the layout.
    let late = create(&c, root, b"late\0Late\0");
    wait(|| values(&c, root, "_NET_CLIENT_LIST").len() == 2);
    wait(|| geometry(&c, teams).2 < whole.2 - 100);
    let bar = c.generate_id().unwrap();
    c.create_window(
        0,
        bar,
        root,
        0,
        0,
        200,
        24,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new().override_redirect(1),
    )
    .unwrap();
    c.map_window(bar).unwrap();
    c.reparent_window(late, bar, 0, 0).unwrap();
    c.flush().unwrap();
    wait(|| values(&c, root, "_NET_CLIENT_LIST") == vec![teams]);
    wait(|| geometry(&c, teams) == whole);

    for w in [icon, late, bar, teams] {
        c.destroy_window(w).unwrap();
    }
    c.flush().unwrap();
    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| wm.0.try_wait().unwrap().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server and xdotool"]
fn niructl_tag_and_root_pointer_motion_follow_the_focused_screen() {
    let dir = std::env::temp_dir().join(format!("niruwm-local-tag-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        "[bar]\nenabled = false\n[wallpaper]\nenabled = false\n",
    )
    .unwrap();
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    let screen_w = c.setup().roots[s].width_in_pixels;
    let screen_h = c.setup().roots[s].height_in_pixels;
    let left_w = screen_w / 2;
    let right_w = screen_w.saturating_sub(left_w);
    let layouts = dir.join("monitors.txt");
    std::fs::write(
        &layouts,
        format!("LEFT {left_w}x{screen_h}+0+0\nRIGHT {right_w}x{screen_h}+{left_w}+0\n"),
    )
    .unwrap();
    let mut wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("NIRU_RANDR_EMU", &layouts)
            .env("PATH", "/nonexistent")
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait(|| {
        let monitors = text(&c, root, "_NIRUWM_MONITORS");
        monitors.contains("LEFT") && monitors.contains("RIGHT")
    });
    let run = |args: &[&str]| {
        assert!(Command::new("xdotool")
            .args(args)
            .status()
            .unwrap()
            .success())
    };

    // Focus the right screen, then ask for local workspace 2.
    run(&["key", "--clearmodifiers", "super+alt+period"]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![10]);
    let output = Command::new(env!("CARGO_BIN_EXE_niructl"))
        .env("XDG_CONFIG_HOME", &dir)
        .args(["tag", "2"])
        .output()
        .unwrap();
    assert!(output.status.success(), "niructl tag failed: {output:?}");
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![11]);
    let monitors = text(&c, root, "_NIRUWM_MONITORS");
    let active = |monitors: &str, name: &str| {
        monitors
            .lines()
            .find(|line| line.starts_with(name))
            .and_then(|line| line.split('\t').nth(6))
            .map(str::to_string)
    };
    assert_eq!(active(&monitors, "LEFT"), Some("0".into()));
    assert_eq!(active(&monitors, "RIGHT"), Some("1".into()));

    // Focus the left screen, then move the pointer to the right screen while
    // both desktops are empty. No EnterNotify crosses that boundary, so root
    // motion must update the focused screen before Super+3.
    run(&["key", "--clearmodifiers", "super+comma"]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![0]);
    run(&["mousemove", "--sync", "100", "300"]);
    thread::sleep(Duration::from_millis(100));
    let right_x = (left_w + 100).to_string();
    run(&["mousemove", "--sync", &right_x, "300"]);
    thread::sleep(Duration::from_millis(200));
    run(&["key", "--clearmodifiers", "super+3"]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![12]);
    let monitors = text(&c, root, "_NIRUWM_MONITORS");
    assert_eq!(active(&monitors, "LEFT"), Some("0".into()));
    assert_eq!(active(&monitors, "RIGHT"), Some("2".into()));

    // `movetotag` is the same local command: the focused window joins local
    // workspace 4 on the focused (right) screen. Its global desktop is 13.
    let w = c.generate_id().unwrap();
    c.create_window(
        0,
        w,
        root,
        20,
        40,
        320,
        240,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new(),
    )
    .unwrap();
    c.map_window(w).unwrap();
    c.flush().unwrap();
    wait(|| values(&c, root, "_NET_CLIENT_LIST").contains(&w));
    let output = Command::new(env!("CARGO_BIN_EXE_niructl"))
        .env("XDG_CONFIG_HOME", &dir)
        .args(["movetotag", "4"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "niructl movetotag failed: {output:?}"
    );
    wait(|| values(&c, w, "_NET_WM_DESKTOP") == vec![13]);
    c.destroy_window(w).unwrap();
    c.flush().unwrap();
    wait(|| values(&c, root, "_NET_CLIENT_LIST").is_empty());

    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| wm.0.try_wait().unwrap().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn docks_stay_above_normal_clients_after_fullscreen() {
    let dir = std::env::temp_dir().join(format!("niruwm-dock-stack-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        "[bar]\nenabled = false\n[wallpaper]\nenabled = false\n",
    )
    .unwrap();
    let mut wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("PATH", "/nonexistent")
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());

    let dock = c.generate_id().unwrap();
    c.create_window(
        0,
        dock,
        root,
        0,
        0,
        640,
        28,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new(),
    )
    .unwrap();
    c.change_property32(
        PropMode::REPLACE,
        dock,
        atom(&c, "_NET_WM_WINDOW_TYPE"),
        AtomEnum::ATOM,
        &[atom(&c, "_NET_WM_WINDOW_TYPE_DOCK")],
    )
    .unwrap();
    c.map_window(dock).unwrap();
    c.flush().unwrap();
    wait(|| {
        c.get_window_attributes(dock)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .is_some_and(|attrs| attrs.map_state == MapState::VIEWABLE)
    });

    let client = c.generate_id().unwrap();
    c.create_window(
        0,
        client,
        root,
        20,
        40,
        320,
        240,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new(),
    )
    .unwrap();
    c.map_window(client).unwrap();
    c.flush().unwrap();
    wait(|| values(&c, root, "_NET_CLIENT_LIST") == vec![client]);

    let stacking = || {
        c.query_tree(root)
            .unwrap()
            .reply()
            .unwrap()
            .children
            .iter()
            .copied()
            .position(|w| w == dock)
            .zip(
                c.query_tree(root)
                    .unwrap()
                    .reply()
                    .unwrap()
                    .children
                    .iter()
                    .copied()
                    .position(|w| w == client),
            )
            .unwrap()
    };

    // A fullscreen client may cover the panel.
    let full = atom(&c, "_NET_WM_STATE_FULLSCREEN");
    message(&c, root, client, "_NET_WM_STATE", [1, full, 0, 0, 0]);
    // A lone tile already has the whole screen here (no bar, smart gaps):
    // the geometry alone does not say the request was handled. Until 0.38
    // this passed only because the pointer crossing into the tile raised it
    // over the panel once more, which is what must not happen to a tile.
    wait(|| values(&c, client, "_NET_WM_STATE").contains(&full));
    wait(|| {
        let g = c.get_geometry(client).unwrap().reply().unwrap();
        g.y == 0 && g.width == c.setup().roots[s].width_in_pixels
    });
    wait(|| {
        let (dock_at, client_at) = stacking();
        client_at > dock_at
    });

    // Leaving fullscreen must put the panel back above ordinary clients.
    message(&c, root, client, "_NET_WM_STATE", [0, full, 0, 0, 0]);
    wait(|| !values(&c, client, "_NET_WM_STATE").contains(&full));
    wait(|| {
        let (dock_at, client_at) = stacking();
        dock_at > client_at
    });

    c.destroy_window(client).unwrap();
    c.destroy_window(dock).unwrap();
    c.flush().unwrap();
    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| wm.0.try_wait().unwrap().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn utility_and_popup_windows_do_not_steal_focus() {
    let dir = std::env::temp_dir().join(format!("niruwm-focus-steal-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        "[bar]\nenabled = false\n[wallpaper]\nenabled = false\n",
    )
    .unwrap();
    let mut wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("PATH", "/nonexistent")
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());

    let create = |class: &str, kind: &str| {
        let w = c.generate_id().unwrap();
        c.create_window(
            0,
            w,
            root,
            40,
            60,
            320,
            240,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new(),
        )
        .unwrap();
        c.change_property8(
            PropMode::REPLACE,
            w,
            AtomEnum::WM_CLASS,
            AtomEnum::STRING,
            format!("{class}\0{class}\0").as_bytes(),
        )
        .unwrap();
        c.change_property32(
            PropMode::REPLACE,
            w,
            atom(&c, "_NET_WM_WINDOW_TYPE"),
            AtomEnum::ATOM,
            &[atom(&c, kind)],
        )
        .unwrap();
        c.map_window(w).unwrap();
        c.flush().unwrap();
        w
    };

    let normal = create("Steam", "_NET_WM_WINDOW_TYPE_NORMAL");
    wait(|| values(&c, root, "_NET_CLIENT_LIST") == vec![normal]);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![normal]);

    let utility = create("Steam", "_NET_WM_WINDOW_TYPE_UTILITY");
    wait(|| values(&c, root, "_NET_CLIENT_LIST").len() == 2);
    thread::sleep(Duration::from_millis(150));
    assert_eq!(
        values(&c, root, "_NET_ACTIVE_WINDOW"),
        vec![normal],
        "a utility helper stole focus on map"
    );

    let popup = create("Steam", "_NET_WM_WINDOW_TYPE_POPUP_MENU");
    wait(|| values(&c, root, "_NET_CLIENT_LIST").len() == 3);
    thread::sleep(Duration::from_millis(150));
    assert_eq!(
        values(&c, root, "_NET_ACTIVE_WINDOW"),
        vec![normal],
        "a managed popup stole focus on map"
    );

    c.destroy_window(popup).unwrap();
    c.destroy_window(utility).unwrap();
    c.flush().unwrap();
    wait(|| values(&c, root, "_NET_CLIENT_LIST") == vec![normal]);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![normal]);
    c.destroy_window(normal).unwrap();
    c.flush().unwrap();
    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| wm.0.try_wait().unwrap().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn input_only_helpers_are_not_managed_or_focused() {
    let dir = std::env::temp_dir().join(format!("niruwm-input-only-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        "[bar]\nenabled = false\n[wallpaper]\nenabled = false\n",
    )
    .unwrap();
    let mut wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("PATH", "/nonexistent")
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());

    let normal = c.generate_id().unwrap();
    c.create_window(
        0,
        normal,
        root,
        40,
        60,
        320,
        240,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new(),
    )
    .unwrap();
    c.map_window(normal).unwrap();
    c.flush().unwrap();
    wait(|| values(&c, root, "_NET_CLIENT_LIST") == vec![normal]);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![normal]);

    let helper = c.generate_id().unwrap();
    c.create_window(
        0,
        helper,
        root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        0,
        &CreateWindowAux::new(),
    )
    .unwrap();
    c.map_window(helper).unwrap();
    c.flush().unwrap();
    thread::sleep(Duration::from_millis(300));
    assert_eq!(
        values(&c, root, "_NET_CLIENT_LIST"),
        vec![normal],
        "an input-only helper entered the client list"
    );
    assert_eq!(
        values(&c, root, "_NET_ACTIVE_WINDOW"),
        vec![normal],
        "an input-only helper took focus"
    );

    c.destroy_window(helper).unwrap();
    c.destroy_window(normal).unwrap();
    c.flush().unwrap();
    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| wm.0.try_wait().unwrap().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

fn create(c: &RustConnection, root: Window, class: &[u8]) -> Window {
    let w = c.generate_id().unwrap();
    c.create_window(
        0,
        w,
        root,
        10,
        10,
        300,
        200,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new(),
    )
    .unwrap();
    c.change_property8(
        PropMode::REPLACE,
        w,
        AtomEnum::WM_CLASS,
        AtomEnum::STRING,
        class,
    )
    .unwrap();
    c.map_window(w).unwrap();
    c.flush().unwrap();
    w
}

fn geometry(c: &RustConnection, w: Window) -> (i16, i16, u16, u16) {
    let g = c.get_geometry(w).unwrap().reply().unwrap();
    (g.x, g.y, g.width, g.height)
}

fn mapped(c: &RustConnection, w: Window) -> bool {
    c.get_window_attributes(w)
        .unwrap()
        .reply()
        .unwrap()
        .map_state
        == MapState::VIEWABLE
}

#[test]
#[ignore = "requires isolated X server"]
fn scratchpads_never_resize_the_workspace_and_return_focus() {
    let dir = std::env::temp_dir().join(format!("niruwm-scratch-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        "[bar]\nenabled = false\n[wallpaper]\nenabled = false\n\
         [scratchpad]\ncommand = [\"xterm\", \"-class\", \"scratchpad\"]\n\
         [[scratchpad.slot]]\nnumber = 2\ncommand = [\"xterm\", \"-class\", \"scratch-two\"]\nwidth = 0.4\n",
    )
    .unwrap();
    let mut wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("PATH", "/nonexistent")
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    let screen_w = c.setup().roots[s].width_in_pixels;
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());

    // One ordinary window: it tiles at full width.
    let a = create(&c, root, b"term\0Term\0");
    wait(|| values(&c, root, "_NET_CLIENT_LIST") == vec![a]);
    wait(|| geometry(&c, a).2 > screen_w - 40);
    let full = geometry(&c, a);

    // The default scratchpad appears floating, focused, and changes nothing.
    let s0 = create(&c, root, b"scratchpad\0scratchpad\0");
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![s0]);
    thread::sleep(Duration::from_millis(150));
    assert_eq!(
        geometry(&c, a),
        full,
        "showing the scratchpad moved the window"
    );
    assert_eq!(
        values(&c, root, "_NET_CLIENT_LIST"),
        vec![a],
        "a scratchpad is not a workspace window"
    );
    assert!(text(&c, root, "_NIRUWM_SCRATCHPADS").contains(&format!("0\tshown\t{s0}")));

    // Hide: the 0.17.3 bug made the hidden scratchpad a tile, halving `a`.
    message(&c, root, root, "_NIRUWM_COMMAND", [15, 0, 0, 0, 0]);
    wait(|| !mapped(&c, s0));
    thread::sleep(Duration::from_millis(150));
    assert_eq!(
        geometry(&c, a),
        full,
        "hiding the scratchpad resized the window"
    );
    assert_eq!(
        values(&c, root, "_NET_ACTIVE_WINDOW"),
        vec![a],
        "focus returns"
    );
    assert!(text(&c, root, "_NIRUWM_SCRATCHPADS").contains(&format!("0\thidden\t{s0}")));

    // Show again, then switch workspace: the scratchpad follows, `a` stays.
    message(&c, root, root, "_NIRUWM_COMMAND", [15, 0, 0, 0, 0]);
    wait(|| mapped(&c, s0));
    assert_eq!(geometry(&c, a), full);
    message(&c, root, root, "_NIRUWM_COMMAND", [13, 1, 0, 0, 0]);
    wait(|| !mapped(&c, a));
    assert!(mapped(&c, s0), "a shown scratchpad follows the workspace");
    message(&c, root, root, "_NIRUWM_COMMAND", [15, 0, 2, 0, 0]);
    wait(|| !mapped(&c, s0));
    message(&c, root, root, "_NIRUWM_COMMAND", [13, 0, 0, 0, 0]);
    wait(|| mapped(&c, a));
    assert_eq!(geometry(&c, a), full);

    // Send `b` to slot 2: it hides and `a` gets the full width back.
    let b = create(&c, root, b"other\0Other\0");
    wait(|| values(&c, root, "_NET_CLIENT_LIST") == vec![a, b]);
    wait(|| geometry(&c, a).2 < full.2);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![b]);
    message(&c, root, root, "_NIRUWM_COMMAND", [16, 2, 0, 0, 0]);
    wait(|| !mapped(&c, b));
    wait(|| geometry(&c, a) == full);
    assert_eq!(values(&c, root, "_NET_CLIENT_LIST"), vec![a]);
    // Only one scratchpad is shown at a time.
    message(&c, root, root, "_NIRUWM_COMMAND", [15, 0, 1, 0, 0]);
    wait(|| mapped(&c, s0));
    message(&c, root, root, "_NIRUWM_COMMAND", [15, 2, 0, 0, 0]);
    wait(|| mapped(&c, b));
    wait(|| !mapped(&c, s0));
    assert_eq!(geometry(&c, a), full);
    // Slot 2's own width (0.4 of the screen) applies to a sent window too.
    let gb = geometry(&c, b);
    assert!(
        (i32::from(gb.2) - i32::from(screen_w) * 4 / 10).abs() < 8,
        "{gb:?}"
    );

    // Sending it to the same slot again makes it a normal tiled window.
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![b]);
    message(&c, root, root, "_NIRUWM_COMMAND", [16, 2, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_CLIENT_LIST") == vec![a, b]);
    wait(|| geometry(&c, a).2 < full.2);
    assert!(!text(&c, root, "_NIRUWM_SCRATCHPADS").contains(&format!("\t{b}\t")));

    // A named window goes to a slot whatever has the focus (command 18):
    // `b` keeps the focus, `a` disappears into slot 3 and stays there when
    // it is sent again.
    message(&c, root, root, "_NIRUWM_COMMAND", [13, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![b]);
    message(&c, root, root, "_NIRUWM_COMMAND", [18, 3, a, 0, 0]);
    wait(|| !mapped(&c, a));
    wait(|| text(&c, root, "_NIRUWM_SCRATCHPADS").contains(&format!("3\thidden\t{a}")));
    assert_eq!(
        values(&c, root, "_NET_ACTIVE_WINDOW"),
        vec![b],
        "the focus stays"
    );
    assert_eq!(values(&c, root, "_NET_CLIENT_LIST"), vec![b]);
    message(&c, root, root, "_NIRUWM_COMMAND", [18, 3, a, 0, 0]);
    thread::sleep(Duration::from_millis(150));
    assert!(text(&c, root, "_NIRUWM_SCRATCHPADS").contains(&format!("3\thidden\t{a}")));
    // An unknown window id changes nothing.
    message(
        &c,
        root,
        root,
        "_NIRUWM_COMMAND",
        [18, 4, 0x7fff_fff0, 0, 0],
    );
    message(&c, root, root, "_NIRUWM_COMMAND", [15, 3, 1, 0, 0]);
    wait(|| mapped(&c, a));
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![a]);
    message(&c, root, root, "_NIRUWM_COMMAND", [17, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_CLIENT_LIST").len() == 2);
    assert!(!text(&c, root, "_NIRUWM_SCRATCHPADS").contains(&format!("\t{a}\t")));

    // Closing a scratchpad frees its slot.
    c.destroy_window(s0).unwrap();
    c.flush().unwrap();
    wait(|| !text(&c, root, "_NIRUWM_SCRATCHPADS").starts_with("0\t"));
    // A new window of the class takes the free slot again.
    let s1 = create(&c, root, b"scratchpad\0scratchpad\0");
    wait(|| text(&c, root, "_NIRUWM_SCRATCHPADS").contains(&format!("0\tshown\t{s1}")));

    c.destroy_window(s1).unwrap();
    c.destroy_window(b).unwrap();
    c.destroy_window(a).unwrap();
    c.flush().unwrap();
    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| wm.0.try_wait().unwrap().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

/// A window with a WM_CLASS, a transient parent, a window type and states,
/// all set before it maps, the way a toolkit's dialog arrives.
fn create_dialog(
    c: &RustConnection,
    root: Window,
    class: &[u8],
    parent: Window,
    modal: bool,
) -> Window {
    let w = c.generate_id().unwrap();
    c.create_window(
        0,
        w,
        root,
        40,
        40,
        200,
        120,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new(),
    )
    .unwrap();
    c.change_property8(
        PropMode::REPLACE,
        w,
        AtomEnum::WM_CLASS,
        AtomEnum::STRING,
        class,
    )
    .unwrap();
    if parent != 0 {
        c.change_property32(
            PropMode::REPLACE,
            w,
            AtomEnum::WM_TRANSIENT_FOR,
            AtomEnum::WINDOW,
            &[parent],
        )
        .unwrap();
    }
    c.change_property32(
        PropMode::REPLACE,
        w,
        atom(c, "_NET_WM_WINDOW_TYPE"),
        AtomEnum::ATOM,
        &[atom(c, "_NET_WM_WINDOW_TYPE_DIALOG")],
    )
    .unwrap();
    if modal {
        c.change_property32(
            PropMode::REPLACE,
            w,
            atom(c, "_NET_WM_STATE"),
            AtomEnum::ATOM,
            &[atom(c, "_NET_WM_STATE_MODAL")],
        )
        .unwrap();
    }
    c.map_window(w).unwrap();
    c.flush().unwrap();
    w
}

/// Top-level windows from bottom to top.
fn stacking(c: &RustConnection, root: Window) -> Vec<Window> {
    c.query_tree(root).unwrap().reply().unwrap().children
}

fn above(c: &RustConnection, root: Window, upper: Window, lower: Window) -> bool {
    let order = stacking(c, root);
    let at = |w| order.iter().position(|x| *x == w);
    matches!((at(upper), at(lower)), (Some(u), Some(l)) if u > l)
}

fn warp(c: &RustConnection, root: Window, x: i16, y: i16) {
    c.warp_pointer(x11rb::NONE, root, 0, 0, 0, 0, x, y).unwrap();
    c.flush().unwrap();
}

fn scratch_wm(dir: &std::path::Path, extra: &str) -> Process {
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        format!(
            "[bar]\nenabled = false\n[wallpaper]\nenabled = false\n\
             [scratchpad]\ncommand = [\"xterm\", \"-class\", \"scratchpad\"]\n{extra}"
        ),
    )
    .unwrap();
    Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", dir)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("PATH", "/nonexistent")
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    )
}

#[test]
#[ignore = "requires isolated X server"]
fn scratchpad_dialogs_stay_above_it_follow_it_and_never_loop_focus() {
    let dir = std::env::temp_dir().join(format!("niruwm-scratch-dialog-{}", std::process::id()));
    let mut wm = scratch_wm(&dir, "");
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    let (sw, sh) = (
        c.setup().roots[s].width_in_pixels as i16,
        c.setup().roots[s].height_in_pixels as i16,
    );
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());
    let a = create(&c, root, b"term\0Term\0");
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![a]);
    let sp = create(&c, root, b"scratchpad\0scratchpad\0");
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![sp]);

    // Behave like Qt: whenever the scratchpad itself gets the focus while its
    // modal dialog is open, ask for the dialog to be activated again. 0.17.4
    // and this client then took turns about 9,000 times a second.
    let dialog = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let echo = {
        let (dialog, stop) = (dialog.clone(), stop.clone());
        thread::spawn(move || {
            let (q, qs) = x11rb::connect(None).unwrap();
            let qroot = q.setup().roots[qs].root;
            q.change_window_attributes(
                sp,
                &ChangeWindowAttributesAux::new().event_mask(EventMask::FOCUS_CHANGE),
            )
            .unwrap();
            q.flush().unwrap();
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                match q.poll_for_event().unwrap() {
                    Some(x11rb::protocol::Event::FocusIn(_)) => {
                        let d = dialog.load(std::sync::atomic::Ordering::Relaxed);
                        if d != 0 {
                            message(&q, qroot, d, "_NET_ACTIVE_WINDOW", [2, 0, 0, 0, 0]);
                        }
                    }
                    Some(_) => {}
                    None => thread::sleep(Duration::from_millis(1)),
                }
            }
        })
    };

    // The dialog has the scratchpad's class, as Qt dialogs do: it must not
    // become a scratchpad itself, nor join the workspace's window list.
    let d = create_dialog(&c, root, b"scratchpad\0scratchpad\0", sp, true);
    dialog.store(d, std::sync::atomic::Ordering::Relaxed);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![d]);
    wait(|| above(&c, root, d, sp));
    assert_eq!(values(&c, root, "_NET_CLIENT_LIST"), vec![a]);
    assert!(!text(&c, root, "_NIRUWM_SCRATCHPADS").contains(&format!("\t{d}\t")));

    // Count focus changes while the pointer crosses the scratchpad, the
    // dialog and back.
    let watcher = x11rb::connect(None).unwrap().0;
    watcher
        .change_window_attributes(
            root,
            &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )
        .unwrap();
    watcher.flush().unwrap();
    let active = atom(&watcher, "_NET_ACTIVE_WINDOW");
    let gs = geometry(&c, sp);
    let gd = geometry(&c, d);
    for _ in 0..5 {
        warp(&c, root, gs.0 + 5, gs.1 + 5);
        thread::sleep(Duration::from_millis(60));
        warp(&c, root, gd.0 + gd.2 as i16 / 2, gd.1 + gd.3 as i16 / 2);
        thread::sleep(Duration::from_millis(60));
    }
    thread::sleep(Duration::from_millis(500));
    let mut changes = 0;
    while let Some(event) = watcher.poll_for_event().unwrap() {
        if let x11rb::protocol::Event::PropertyNotify(p) = event {
            if p.atom == active {
                changes += 1;
            }
        }
    }
    assert!(changes < 40, "focus loop: {changes} focus changes");
    assert!(
        above(&c, root, d, sp),
        "the dialog went under its scratchpad"
    );
    // The pointer over the scratchpad focuses its modal dialog.
    assert_eq!(values(&c, root, "_NET_ACTIVE_WINDOW"), vec![d]);

    // Hidden and shown with its scratchpad, above it again.
    message(&c, root, root, "_NIRUWM_COMMAND", [15, 0, 0, 0, 0]);
    wait(|| !mapped(&c, sp) && !mapped(&c, d));
    assert_eq!(values(&c, root, "_NET_CLIENT_LIST"), vec![a]);
    message(&c, root, root, "_NIRUWM_COMMAND", [15, 0, 0, 0, 0]);
    wait(|| mapped(&c, sp) && mapped(&c, d));
    wait(|| above(&c, root, d, sp));
    // It follows the scratchpad to another workspace.
    message(&c, root, root, "_NIRUWM_COMMAND", [13, 2, 0, 0, 0]);
    wait(|| !mapped(&c, a));
    assert!(mapped(&c, sp) && mapped(&c, d));
    message(&c, root, root, "_NIRUWM_COMMAND", [13, 0, 0, 0, 0]);
    wait(|| mapped(&c, a));

    // The pointer leaving onto another window gives that window the focus,
    // but the scratchpad and its dialog stay on top (hide_on_focus_loss is
    // off by default).
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    echo.join().unwrap();
    c.destroy_window(d).unwrap();
    c.flush().unwrap();
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![sp]);

    // A dialog that names no parent (the portal's file chooser) opening
    // while the scratchpad has the focus belongs to it as well: above it,
    // hidden and shown with it.
    let g = create_dialog(
        &c,
        root,
        b"xdg-desktop-portal-gtk\0Xdg-desktop-portal-gtk\0",
        0,
        true,
    );
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![g]);
    wait(|| above(&c, root, g, sp));
    message(&c, root, root, "_NIRUWM_COMMAND", [15, 0, 0, 0, 0]);
    wait(|| !mapped(&c, sp) && !mapped(&c, g));
    message(&c, root, root, "_NIRUWM_COMMAND", [15, 0, 0, 0, 0]);
    wait(|| mapped(&c, sp) && mapped(&c, g));
    wait(|| above(&c, root, g, sp));
    c.destroy_window(g).unwrap();
    c.flush().unwrap();
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![sp]);
    thread::sleep(Duration::from_millis(400));
    warp(&c, root, sw / 2, sh / 2);
    thread::sleep(Duration::from_millis(100));
    warp(&c, root, 4, sh - 4);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![a]);
    thread::sleep(Duration::from_millis(150));
    assert!(mapped(&c, sp), "the scratchpad hid when the pointer left");
    assert!(
        above(&c, root, sp, a),
        "a window went over the shown scratchpad"
    );

    c.destroy_window(sp).unwrap();
    c.destroy_window(a).unwrap();
    c.flush().unwrap();
    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| wm.0.try_wait().unwrap().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn hide_on_focus_loss_hides_the_scratchpad_when_another_window_takes_focus() {
    let dir = std::env::temp_dir().join(format!("niruwm-scratch-hide-{}", std::process::id()));
    let mut wm = scratch_wm(&dir, "hide_on_focus_loss = true\n");
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    let (sw, sh) = (
        c.setup().roots[s].width_in_pixels as i16,
        c.setup().roots[s].height_in_pixels as i16,
    );
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());
    let a = create(&c, root, b"term\0Term\0");
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![a]);
    warp(&c, root, sw / 2, sh / 2);
    let sp = create(&c, root, b"scratchpad\0scratchpad\0");
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![sp]);
    // A dialog of the scratchpad is not a focus loss.
    let d = create_dialog(&c, root, b"dlg\0Dlg\0", sp, false);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![d]);
    thread::sleep(Duration::from_millis(400));
    assert!(mapped(&c, sp));
    c.destroy_window(d).unwrap();
    c.flush().unwrap();
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![sp]);
    // The pointer moving onto the window outside it is.
    warp(&c, root, 4, sh - 4);
    wait(|| !mapped(&c, sp));
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![a]);
    assert!(text(&c, root, "_NIRUWM_SCRATCHPADS").contains(&format!("0\thidden\t{sp}")));
    c.destroy_window(sp).unwrap();
    c.destroy_window(a).unwrap();
    c.flush().unwrap();
    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| wm.0.try_wait().unwrap().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn a_manager_started_again_after_a_crash_keeps_workspaces_and_scratchpads() {
    let dir = std::env::temp_dir().join(format!("niruwm-restart-{}", std::process::id()));
    let mut first = scratch_wm(&dir, "");
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());
    let a = create(&c, root, b"one\0One\0");
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![a]);
    let b = create(&c, root, b"two\0Two\0");
    wait(|| values(&c, root, "_NET_CLIENT_LIST") == vec![a, b]);
    // b goes to workspace 3, then a third window to scratchpad slot 4.
    message(&c, root, b, "_NET_WM_DESKTOP", [2, 0, 0, 0, 0]);
    wait(|| !mapped(&c, b));
    let k = create(&c, root, b"three\0Three\0");
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![k]);
    message(&c, root, root, "_NIRUWM_COMMAND", [16, 4, 0, 0, 0]);
    wait(|| !mapped(&c, k));
    let sp = create(&c, root, b"scratchpad\0scratchpad\0");
    wait(|| text(&c, root, "_NIRUWM_SCRATCHPADS").contains(&format!("0\tshown\t{sp}")));

    // The manager dies without cleaning up, as a crash would.
    let _ = first.0.kill();
    let _ = first.0.wait();
    let mut second = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("NIRUWM_RESTARTED", "1")
            .env("PATH", "/nonexistent")
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait(|| {
        let state = text(&c, root, "_NIRUWM_SCRATCHPADS");
        state.contains(&format!("4\thidden\t{k}")) && state.contains(&format!("\t{sp}\t"))
    });
    wait(|| values(&c, root, "_NET_CLIENT_LIST").len() == 2);
    let mut list = values(&c, root, "_NET_CLIENT_LIST");
    list.sort_unstable();
    let mut expected = vec![a, b];
    expected.sort_unstable();
    assert_eq!(list, expected, "scratchpads stay out of the window list");
    wait(|| mapped(&c, a) && !mapped(&c, b) && !mapped(&c, k));
    assert_eq!(
        values(&c, b, "_NET_WM_DESKTOP"),
        vec![2],
        "b kept its workspace"
    );
    for w in [a, b, k, sp] {
        c.destroy_window(w).unwrap();
    }
    c.flush().unwrap();
    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| second.0.try_wait().unwrap().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server and xdotool"]
fn cheat_sheet_keys_open_the_launcher_and_run_bound_actions_only() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("niruwm-keysheet-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        "[bar]\nenabled = false\n[wallpaper]\nenabled = false\n\n[[keys]]\nkeys = \"super+x\"\naction = \"layout monocle\"\ndescription = \"My monocle\"\n",
    )
    .unwrap();
    let log = dir.join("launcher.log");
    let stub = dir.join("bin/nirulauncher");
    std::fs::write(
        &stub,
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$LAUNCHER_LOG\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:/usr/bin:/bin", dir.join("bin").display());
    let _wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("PATH", &path)
            .env("LAUNCHER_LOG", &log)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait(|| !text(&c, root, "_NIRUWM_LAYOUT").is_empty());
    let niructl = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_niructl"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("XDG_DATA_HOME", dir.join("data"))
            .env("PATH", &path)
            .args(args)
            .output()
            .unwrap()
    };
    let launched = || std::fs::read_to_string(&log).unwrap_or_default();

    // The new default keys start the launcher views.
    assert!(Command::new("xdotool")
        .args(["key", "--clearmodifiers", "super+slash"])
        .status()
        .unwrap()
        .success());
    wait(|| launched().contains("--keys"));
    assert!(Command::new("xdotool")
        .args(["key", "--clearmodifiers", "super+period"])
        .status()
        .unwrap()
        .success());
    wait(|| launched().contains("--emoji"));

    // Enter in the sheet: run what a key is bound to.
    let out = niructl(&["keys", "run", "super+x"]);
    assert!(out.status.success(), "{out:?}");
    wait(|| text(&c, root, "_NIRUWM_LAYOUT").starts_with("monocle"));
    let out = niructl(&["keys", "run", "super+t"]);
    assert!(out.status.success(), "{out:?}");
    wait(|| text(&c, root, "_NIRUWM_LAYOUT").starts_with("tile"));

    // A key that is not bound is refused by niructl, and the manager ignores
    // a raw command 19 for it.
    assert!(!niructl(&["keys", "run", "super+z"]).status.success());
    message(&c, root, root, "_NIRUWM_COMMAND", [19, 1 << 6, 0x7a, 0, 0]);

    // While a lock screen holds the keyboard nothing runs through 19.
    message(&c, root, root, "_NIRUWM_LOCK", [1, 0, 0, 0, 0]);
    message(&c, root, root, "_NIRUWM_COMMAND", [19, 1 << 6, 0x78, 0, 0]);
    thread::sleep(Duration::from_millis(300));
    assert!(text(&c, root, "_NIRUWM_LAYOUT").starts_with("tile"));
    message(&c, root, root, "_NIRUWM_LOCK", [0, 0, 0, 0, 0]);
    message(&c, root, root, "_NIRUWM_COMMAND", [19, 1 << 6, 0x78, 0, 0]);
    wait(|| text(&c, root, "_NIRUWM_LAYOUT").starts_with("monocle"));

    // The sheet carries the user's words and marks the entry as config.
    let out = niructl(&["keys", "--json"]);
    assert!(out.status.success());
    let sheet: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let mine = sheet["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["keys"] == "super+x")
        .unwrap();
    assert_eq!(mine["description"], "My monocle");
    assert_eq!(mine["source"], "config");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore]
fn a_shifted_symbol_never_takes_over_the_workspace_key() {
    // Swedish layout: the 7 key types 7, and "/" with Shift. Super+/ was
    // grabbed on that key without Shift and turned Super+7 into the cheat
    // sheet. The workspace key must win (Super+F1 is the sheet's key on
    // every layout; that default is checked by a unit test).
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("niruwm-se-keys-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        "[bar]\nenabled = false\n[wallpaper]\nenabled = false\n",
    )
    .unwrap();
    let log = dir.join("launcher.log");
    let stub = dir.join("bin/nirulauncher");
    std::fs::write(
        &stub,
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$LAUNCHER_LOG\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();

    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    let min = c.setup().min_keycode;
    let count = c.setup().max_keycode - min + 1;
    let map = c.get_keyboard_mapping(min, count).unwrap().reply().unwrap();
    let per = map.keysyms_per_keycode as usize;
    let row = |code: u8| map.keysyms[(code - min) as usize * per..][..per].to_vec();
    // The key that types 7 now, and one with "/" that must not be used.
    let seven = (min..=c.setup().max_keycode)
        .find(|&k| row(k).first() == Some(&0x37))
        .unwrap();
    let slash = (min..=c.setup().max_keycode).find(|&k| row(k).contains(&0x2f));
    let saved: Vec<(u8, Vec<u32>)> = std::iter::once(seven)
        .chain(slash)
        .map(|k| (k, row(k)))
        .collect();
    // Put the keyboard back even when an assertion fails, so the next test
    // sees the normal map.
    struct Restore(Vec<(u8, Vec<u32>)>, usize);
    impl Drop for Restore {
        fn drop(&mut self) {
            match x11rb::connect(None) {
                Ok((c, _)) => {
                    for (code, syms) in &self.0 {
                        let r = c
                            .change_keyboard_mapping(1, *code, self.1 as u8, syms)
                            .map(|cookie| cookie.check());
                        eprintln!("se-keys: restore keycode {code}: {r:?}");
                    }
                    let _ = c.flush();
                }
                Err(e) => eprintln!("se-keys: restore: cannot connect: {e}"),
            }
        }
    }
    let _restore = Restore(saved, per);
    let set = |code: u8, syms: &[u32]| {
        let mut full = syms.to_vec();
        full.resize(per, 0);
        c.change_keyboard_mapping(1, code, per as u8, &full)
            .unwrap()
            .check()
            .unwrap();
    };
    set(seven, &[0x37, 0x2f, 0x37, 0x2f]);
    if let Some(k) = slash.filter(|&k| k != seven) {
        set(k, &[0x2d, 0x5f, 0x2d, 0x5f]);
    }
    c.flush().unwrap();
    let probe = || {
        let m = c.get_keyboard_mapping(min, count).unwrap().reply().unwrap();
        m.keysyms[(seven - min) as usize * per..][..per].to_vec()
    };
    eprintln!(
        "se-keys: per={per} seven={seven} slash={slash:?} row={:x?}",
        probe()
    );

    let path = format!("{}:/usr/bin:/bin", dir.join("bin").display());
    let wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("PATH", &path)
            .env("LAUNCHER_LOG", &log)
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(dir.join("wm.log")).unwrap())
            .spawn()
            .unwrap(),
    );
    wait(|| !text(&c, root, "_NIRUWM_LAYOUT").is_empty());
    let launched = || std::fs::read_to_string(&log).unwrap_or_default();
    let key = |k: &str| {
        assert!(Command::new("xdotool")
            .args(["key", "--clearmodifiers", k])
            .status()
            .unwrap()
            .success());
    };

    let until = |what: &str, f: &dyn Fn() -> bool| {
        let end = Instant::now() + Duration::from_secs(5);
        while !f() {
            assert!(
                Instant::now() < end,
                "{what}: desktop {:?}, launcher {:?}, key row {:x?}, F1 row {:x?}, niruwm: {}",
                values(&c, root, "_NET_CURRENT_DESKTOP"),
                launched(),
                probe(),
                {
                    let m = c.get_keyboard_mapping(min, count).unwrap().reply().unwrap();
                    (min..=c.setup().max_keycode)
                        .filter(|&k| m.keysyms[(k - min) as usize * per..][..per].contains(&0xffbe))
                        .collect::<Vec<u8>>()
                },
                std::fs::read_to_string(dir.join("wm.log")).unwrap_or_default()
            );
            thread::sleep(Duration::from_millis(25));
        }
    };
    key("super+7");
    until("Super+7 goes to workspace 7", &|| {
        values(&c, root, "_NET_CURRENT_DESKTOP") == vec![6]
    });
    thread::sleep(Duration::from_millis(300));
    assert!(
        !launched().contains("--keys"),
        "Super+7 opened the cheat sheet: {}",
        launched()
    );
    key("super+1");
    until("Super+1 goes back", &|| {
        values(&c, root, "_NET_CURRENT_DESKTOP") == vec![0]
    });

    drop(wm);
    std::fs::remove_dir_all(dir).unwrap();
}

/// A window with a WM_CLASS and the `_NET_WM_PID` of a given process, mapped.
fn create_for_pid(c: &RustConnection, root: Window, class: &[u8], pid: u32) -> Window {
    let w = c.generate_id().unwrap();
    c.create_window(
        0,
        w,
        root,
        10,
        10,
        300,
        200,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new(),
    )
    .unwrap();
    c.change_property8(
        PropMode::REPLACE,
        w,
        AtomEnum::WM_CLASS,
        AtomEnum::STRING,
        class,
    )
    .unwrap();
    c.change_property32(
        PropMode::REPLACE,
        w,
        atom(c, "_NET_WM_PID"),
        AtomEnum::CARDINAL,
        &[pid],
    )
    .unwrap();
    c.map_window(w).unwrap();
    c.flush().unwrap();
    w
}

#[test]
#[ignore = "requires isolated X server"]
fn a_program_started_from_a_terminal_swallows_it_and_gives_it_back() {
    let dir = std::env::temp_dir().join(format!("niruwm-swallow-{}", std::process::id()));
    let mut first = scratch_wm(&dir, "");
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());
    wait(|| text(&c, root, "_NIRUWM_SWALLOW") == "on");
    // The "terminal" belongs to this process; the "program" to a child of it.
    let other = create(&c, root, b"other\0Other\0");
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![other]);
    let term = create_for_pid(&c, root, b"xterm\0XTerm\0", std::process::id());
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![term]);
    wait(|| values(&c, root, "_NET_CLIENT_LIST") == vec![other, term]);
    let term_place = geometry(&c, term);
    let child = Process(Command::new("sleep").arg("60").spawn().unwrap());
    let gui = create_for_pid(&c, root, b"mpv\0mpv\0", child.0.id());
    wait(|| values(&c, root, "_NET_CLIENT_LIST") == vec![other, gui]);
    wait(|| mapped(&c, gui) && !mapped(&c, term));
    assert_eq!(values(&c, root, "_NET_ACTIVE_WINDOW"), vec![gui]);
    assert_eq!(
        geometry(&c, gui),
        term_place,
        "the program takes the terminal's tile"
    );
    assert_eq!(values(&c, term, "_NIRUWM_SWALLOWED_BY"), vec![gui]);
    // A terminal opened from the terminal is not swallowed.
    let child_term = Process(Command::new("sleep").arg("60").spawn().unwrap());
    let nested = create_for_pid(&c, root, b"xterm\0XTerm\0", child_term.0.id());
    wait(|| values(&c, root, "_NET_CLIENT_LIST") == vec![other, gui, nested]);
    c.destroy_window(nested).unwrap();
    c.flush().unwrap();
    wait(|| values(&c, root, "_NET_CLIENT_LIST") == vec![other, gui]);

    // The manager dies while the terminal is swallowed. The X server maps the
    // terminal again; the new manager hides it again behind the program.
    let _ = first.0.kill();
    let _ = first.0.wait();
    wait(|| mapped(&c, term));
    let mut second = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("NIRUWM_RESTARTED", "1")
            .env("PATH", "/nonexistent")
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait(|| {
        let mut list = values(&c, root, "_NET_CLIENT_LIST");
        list.sort_unstable();
        let mut want = vec![other, gui];
        want.sort_unstable();
        list == want
    });
    wait(|| mapped(&c, gui) && !mapped(&c, term));

    // Off brings the terminal back at once; on again swallows the next one.
    message(&c, root, root, "_NIRUWM_COMMAND", [21, 2, 0, 0, 0]);
    wait(|| text(&c, root, "_NIRUWM_SWALLOW") == "off");
    wait(|| mapped(&c, term) && mapped(&c, gui));
    assert!(values(&c, term, "_NIRUWM_SWALLOWED_BY").is_empty());
    c.destroy_window(gui).unwrap();
    c.flush().unwrap();
    wait(|| !values(&c, root, "_NET_CLIENT_LIST").contains(&gui));
    message(&c, root, root, "_NIRUWM_COMMAND", [21, 0, 0, 0, 0]);
    wait(|| text(&c, root, "_NIRUWM_SWALLOW") == "on");
    message(&c, root, term, "_NET_ACTIVE_WINDOW", [2, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![term]);
    let again = create_for_pid(&c, root, b"feh\0feh\0", child.0.id());
    wait(|| mapped(&c, again) && !mapped(&c, term));
    // Activating the hidden terminal shows the window in its place.
    message(&c, root, term, "_NET_ACTIVE_WINDOW", [2, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![again]);
    // The program closes: the terminal is back in its place with the focus.
    let again_place = geometry(&c, again);
    c.destroy_window(again).unwrap();
    c.flush().unwrap();
    wait(|| mapped(&c, term));
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![term]);
    assert!(values(&c, root, "_NET_CLIENT_LIST").contains(&term));
    assert_eq!(
        geometry(&c, term),
        again_place,
        "the terminal takes the tile back"
    );

    // A program without `_NET_WM_PID` (plain Xt and Xaw ones) is found
    // through the X-Resource client PID: here this test process, whose
    // parent plays the terminal.
    let outer = create_for_pid(
        &c,
        root,
        b"xterm\0XTerm\0",
        std::os::unix::process::parent_id(),
    );
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![outer]);
    let plain = create(&c, root, b"xclock\0XClock\0");
    wait(|| mapped(&c, plain) && !mapped(&c, outer));
    assert_eq!(values(&c, outer, "_NIRUWM_SWALLOWED_BY"), vec![plain]);
    c.destroy_window(plain).unwrap();
    c.flush().unwrap();
    wait(|| mapped(&c, outer));

    for w in [other, term, outer] {
        c.destroy_window(w).unwrap();
    }
    c.flush().unwrap();
    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| second.0.try_wait().unwrap().is_some());
    drop(child);
    drop(child_term);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn urgent_windows_are_marked_and_the_attention_key_goes_to_them() {
    let dir = std::env::temp_dir().join(format!("niruwm-urgent-{}", std::process::id()));
    let mut wm = scratch_wm(&dir, "");
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());
    let urgent_hint = |w: Window, on: bool| {
        let mut hints = x11rb::properties::WmHints::get(&c, w)
            .unwrap()
            .reply()
            .unwrap()
            .unwrap_or_default();
        hints.urgent = on;
        hints.set(&c, w).unwrap();
        c.flush().unwrap();
    };
    let hint_is_urgent = |w: Window| {
        x11rb::properties::WmHints::get(&c, w)
            .unwrap()
            .reply()
            .unwrap()
            .is_some_and(|h| h.urgent)
    };
    let a = create(&c, root, b"one\0One\0");
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![a]);
    let b = create(&c, root, b"two\0Two\0");
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![b]);
    // b goes to workspace 3 and asks for attention there.
    message(&c, root, b, "_NET_WM_DESKTOP", [2, 0, 0, 0, 0]);
    wait(|| !mapped(&c, b));
    urgent_hint(b, true);
    wait(|| values(&c, root, "_NIRUWM_URGENT") == vec![b]);
    // The focused window is never marked: its request is answered at once.
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![a]);
    urgent_hint(a, true);
    wait(|| !hint_is_urgent(a));
    assert_eq!(values(&c, root, "_NIRUWM_URGENT"), vec![b]);
    // _NET_WM_STATE_DEMANDS_ATTENTION marks an unfocused window as well.
    let k = create(&c, root, b"three\0Three\0");
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![k]);
    let attention = atom(&c, "_NET_WM_STATE_DEMANDS_ATTENTION");
    message(&c, root, a, "_NET_WM_STATE", [1, attention, 0, 1, 0]);
    wait(|| values(&c, root, "_NIRUWM_URGENT") == vec![b, a]);
    assert!(values(&c, a, "_NET_WM_STATE").contains(&attention));
    // The key goes to the newest request first, then to the older one on
    // another workspace, clearing each window's hints.
    message(&c, root, root, "_NIRUWM_COMMAND", [20, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![a]);
    wait(|| values(&c, root, "_NIRUWM_URGENT") == vec![b]);
    assert!(!values(&c, a, "_NET_WM_STATE").contains(&attention));
    message(&c, root, root, "_NIRUWM_COMMAND", [20, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![b]);
    wait(|| values(&c, root, "_NIRUWM_URGENT").is_empty());
    assert_eq!(values(&c, root, "_NET_CURRENT_DESKTOP"), vec![2]);
    assert!(!hint_is_urgent(b), "the urgency hint is cleared on focus");
    // A client that clears its own hint is unmarked too.
    message(&c, root, root, "_NIRUWM_COMMAND", [13, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![0]);
    urgent_hint(b, true);
    wait(|| values(&c, root, "_NIRUWM_URGENT") == vec![b]);
    urgent_hint(b, false);
    wait(|| values(&c, root, "_NIRUWM_URGENT").is_empty());

    for w in [a, b, k] {
        c.destroy_window(w).unwrap();
    }
    c.flush().unwrap();
    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| wm.0.try_wait().unwrap().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn focusing_a_tile_keeps_floating_windows_and_dialogs_above_it() {
    // A tile that took the focus (here under the pointer) used to go to the
    // very top, over a floating window spanning two tiles (NIRUSHOT's review
    // window) and over another window's Open/Save dialog: half under one
    // tile, half over the other.
    let dir = std::env::temp_dir().join(format!("niruwm-tile-stack-{}", std::process::id()));
    let mut wm = scratch_wm(&dir, "[[rules]]\nclass = \"floaty\"\nfloating = true\n");
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());
    let a = create(&c, root, b"tile-a\0Tile\0");
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![a]);
    let b = create(&c, root, b"tile-b\0Tile\0");
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![b]);
    let f = create(&c, root, b"floaty\0Floaty\0");
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![f]);
    let d = create_dialog(&c, root, b"tile-a\0Tile\0", a, false);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![d]);
    wait(|| above(&c, root, f, a) && above(&c, root, f, b) && above(&c, root, d, a));

    // A point near the bottom of a tile, away from the floating window and
    // the dialog in the top-left area.
    let spot = |w| {
        let g = geometry(&c, w);
        (g.0 + g.2 as i16 / 2, g.1 + g.3 as i16 - 12)
    };
    for _ in 0..3 {
        // b first: the pointer may already be inside a, and moving within a
        // window is no crossing. A tile with an open dialog may hand the
        // focus to that dialog; either way the tile itself must stay below.
        for t in [b, a] {
            let (x, y) = spot(t);
            warp(&c, root, x, y);
            wait(|| {
                let active = values(&c, root, "_NET_ACTIVE_WINDOW");
                active == vec![t] || (t == a && active == vec![d])
            });
            thread::sleep(Duration::from_millis(80));
            assert!(
                above(&c, root, f, t),
                "the focused tile went over the floating window"
            );
            assert!(above(&c, root, d, t), "the focused tile went over a dialog");
        }
    }
    // The tile's own dialog stays above it.
    assert!(above(&c, root, d, a));

    for w in [d, f, b, a] {
        c.destroy_window(w).unwrap();
    }
    c.flush().unwrap();
    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| wm.0.try_wait().unwrap().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn swapping_under_a_still_pointer_keeps_the_focus_on_the_moved_window() {
    // In the centered layout the middle is under the pointer. Swapping a
    // window into it handed the focus to whatever the layout put under the
    // still pointer, so the next swap moved that window back: the middle
    // flipped between two windows and the wanted one never got there.
    let dir = std::env::temp_dir().join(format!("niruwm-swap-pointer-{}", std::process::id()));
    let mut wm = scratch_wm(&dir, "[monitors]\nlayouts = [\"centered\"]\n");
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    let (sw, sh) = (
        c.setup().roots[s].width_in_pixels as i16,
        c.setup().roots[s].height_in_pixels as i16,
    );
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());
    let mut windows = Vec::new();
    // The X server is shared between the tests, so the previous manager's
    // check window can still be there: wait until each window is managed,
    // not until it is focused. The focus is set below.
    for _ in 0..6 {
        let w = create(&c, root, b"tile\0Tile\0");
        wait(|| values(&c, root, "_NET_CLIENT_LIST").contains(&w));
        windows.push(w);
    }
    let moved = *windows.last().unwrap();
    warp(&c, root, sw / 2, sh / 2);
    thread::sleep(Duration::from_millis(150));
    // Focus may have gone to the window under the pointer when it was warped
    // there; that is the user's own crossing. Give it back to `moved`.
    let ctl = |action: &str| {
        Command::new(env!("CARGO_BIN_EXE_niructl"))
            .args(["do", action])
            .env("XDG_CONFIG_HOME", &dir)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("PATH", "/nonexistent")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap()
    };
    for _ in 0..windows.len() {
        if values(&c, root, "_NET_ACTIVE_WINDOW") == vec![moved] {
            break;
        }
        ctl("focus_next");
        thread::sleep(Duration::from_millis(80));
    }
    assert_eq!(values(&c, root, "_NET_ACTIVE_WINDOW"), vec![moved]);
    let widest = |c: &RustConnection| *windows.iter().max_by_key(|w| geometry(c, **w).2).unwrap();
    let mut reached_middle = false;
    for step in 0..windows.len() * 2 {
        ctl("swap_prev");
        thread::sleep(Duration::from_millis(120));
        assert_eq!(
            values(&c, root, "_NET_ACTIVE_WINDOW"),
            vec![moved],
            "swap {step} gave the focus to the window under the pointer"
        );
        reached_middle |= widest(&c) == moved;
    }
    assert!(
        reached_middle,
        "the swapped window never reached the middle"
    );

    for w in windows {
        c.destroy_window(w).unwrap();
    }
    c.flush().unwrap();
    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| wm.0.try_wait().unwrap().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn rotating_the_stack_brings_every_window_into_the_middle_like_dwm() {
    // In the centered layout the middle is under the pointer. Swapping a
    // window into it handed the focus to whatever the layout put under the
    // still pointer, so the next swap moved that window back: the middle
    // flipped between two windows and the wanted one never got there.
    let dir = std::env::temp_dir().join(format!("niruwm-rotate-{}", std::process::id()));
    let mut wm = scratch_wm(&dir, "[monitors]\nlayouts = [\"centered\"]\n");
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    let (sw, sh) = (
        c.setup().roots[s].width_in_pixels as i16,
        c.setup().roots[s].height_in_pixels as i16,
    );
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());
    let mut windows = Vec::new();
    // The X server is shared between the tests, so the previous manager's
    // check window can still be there: wait until each window is managed,
    // not until it is focused. The focus is set below.
    for _ in 0..6 {
        let w = create(&c, root, b"tile\0Tile\0");
        wait(|| values(&c, root, "_NET_CLIENT_LIST").contains(&w));
        windows.push(w);
    }
    let moved = *windows.last().unwrap();
    warp(&c, root, sw / 2, sh / 2);
    thread::sleep(Duration::from_millis(150));
    // Focus may have gone to the window under the pointer when it was warped
    // there; that is the user's own crossing. Give it back to `moved`.
    let ctl = |action: &str| {
        Command::new(env!("CARGO_BIN_EXE_niructl"))
            .args(["do", action])
            .env("XDG_CONFIG_HOME", &dir)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("PATH", "/nonexistent")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap()
    };
    for _ in 0..windows.len() {
        if values(&c, root, "_NET_ACTIVE_WINDOW") == vec![moved] {
            break;
        }
        ctl("focus_next");
        thread::sleep(Duration::from_millis(80));
    }
    assert_eq!(values(&c, root, "_NET_ACTIVE_WINDOW"), vec![moved]);
    let widest = |c: &RustConnection| *windows.iter().max_by_key(|w| geometry(c, **w).2).unwrap();
    // dwm's rotatestack: every press turns the whole stack one place and
    // the focus stays where it was, so each window reaches the middle once
    // per round and the order is kept.
    let mut seen = Vec::new();
    for step in 0..windows.len() {
        ctl("rotate_prev");
        thread::sleep(Duration::from_millis(120));
        assert_eq!(
            values(&c, root, "_NET_ACTIVE_WINDOW"),
            vec![moved],
            "rotation {step} moved the focus"
        );
        seen.push(widest(&c));
    }
    let mut unique = seen.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(
        unique.len(),
        windows.len(),
        "not every window reached the middle: {seen:?}"
    );
    for _ in 0..windows.len() {
        ctl("rotate_next");
    }
    thread::sleep(Duration::from_millis(150));
    assert_eq!(
        widest(&c),
        seen[windows.len() - 1],
        "rotating back returns the same order"
    );

    for w in windows {
        c.destroy_window(w).unwrap();
    }
    c.flush().unwrap();
    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| wm.0.try_wait().unwrap().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

/// Stubs for studio mode: a notification daemon and power-profiles-daemon
/// that keep their state in files, and a "picom" (a copy of `sleep`, so the
/// process is really called picom and can be started again from its command
/// line). Nothing reaches the real session.
fn studio_stubs(dir: &std::path::Path) -> std::path::PathBuf {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let write = |name: &str, body: &str| {
        use std::os::unix::fs::PermissionsExt;
        let path = bin.join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    // Every niructl run, the window manager's included, is logged.
    write(
        "niructl",
        &format!(
            "#!/bin/sh\necho \"start $*\" >> {dir}/niructl.log\n{exe} \"$@\"\nrc=$?\necho \"end $* rc=$rc\" >> {dir}/niructl.log\nexit $rc\n",
            dir = dir.display(),
            exe = env!("CARGO_BIN_EXE_niructl")
        ),
    );
    write(
        "nirunotify",
        &format!(
            "#!/bin/sh\nPATH=/usr/bin:/bin\nS={dir}/dnd\necho \"nirunotify $*\" >> {dir}/calls\n\
             [ \"$1\" = --dnd ] || exit 1\n\
             case \"$2\" in on|off) echo \"$2\" > \"$S\";; status) echo \"dnd $(cat \"$S\")\";; *) exit 1;; esac\n",
            dir = dir.display()
        ),
    );
    write(
        "powerprofilesctl",
        &format!(
            "#!/bin/sh\nPATH=/usr/bin:/bin\nS={dir}/power\necho \"powerprofilesctl $*\" >> {dir}/calls\n\
             case \"$1\" in get) cat \"$S\";; list) a=$(cat \"$S\"); for p in performance balanced power-saver; do \
             if [ \"$p\" = \"$a\" ]; then echo \"* $p:\"; else echo \"  $p:\"; fi; done;; \
             set) echo \"$2\" > \"$S\";; *) exit 1;; esac\n",
            dir = dir.display()
        ),
    );
    // PipeWire's settings metadata, one "key value" line each in a file.
    write(
        "pw-metadata",
        &format!(
            "#!/bin/sh\nPATH=/usr/bin:/bin\nS={dir}/pw\necho \"pw-metadata $*\" >> {dir}/calls\n\
             touch \"$S\"\n[ \"$1\" = -n ] && [ \"$2\" = settings ] || exit 1\n\
             if [ $# -eq 2 ]; then echo 'Found \"settings\" metadata 32'; \
             while read -r k v; do echo \"update: id:0 key:'$k' value:'$v' type:''\"; done < \"$S\"; exit 0; fi\n\
             [ \"$3\" = 0 ] && [ $# -eq 5 ] || exit 1\n\
             grep -v \"^$4 \" \"$S\" > \"$S.tmp\"; echo \"$4 $5\" >> \"$S.tmp\"; mv \"$S.tmp\" \"$S\"\n",
            dir = dir.display()
        ),
    );
    // This test program itself, called picom: `sleep` can be a coreutils
    // multi-call binary that refuses another name.
    std::fs::copy(std::env::current_exe().unwrap(), bin.join("picom")).unwrap();
    bin
}

/// Arguments that make a copy of this test program named `picom` wait like
/// a compositor (see `picom_stand_in`).
const PICOM_ARGS: [&str; 4] = ["picom_stand_in", "--ignored", "--exact", "--quiet"];

#[test]
#[ignore = "a stand-in process for the studio test; returns at once otherwise"]
fn picom_stand_in() {
    let me = std::env::args().next().unwrap_or_default();
    if me.ends_with("/picom") {
        thread::sleep(Duration::from_secs(3600));
    }
}

/// "picom" processes on this test's display, with their command lines.
fn test_picoms() -> Vec<(u32, String)> {
    let display = std::env::var("DISPLAY").unwrap();
    let mut out = Vec::new();
    for entry in std::fs::read_dir("/proc").unwrap().flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        let comm = std::fs::read_to_string(entry.path().join("comm")).unwrap_or_default();
        let stat = std::fs::read_to_string(entry.path().join("stat")).unwrap_or_default();
        let zombie = stat
            .rsplit_once(')')
            .is_some_and(|(_, r)| r.trim_start().starts_with('Z'));
        let env = std::fs::read(entry.path().join("environ")).unwrap_or_default();
        let ours = env
            .split(|b| *b == 0)
            .any(|e| e == format!("DISPLAY={display}").as_bytes());
        if comm.trim() == "picom" && ours && !zombie {
            let cmd = std::fs::read(entry.path().join("cmdline")).unwrap_or_default();
            out.push((pid, String::from_utf8_lossy(&cmd).replace('\0', " ")));
        }
    }
    out
}

fn studio_ctl(dir: &std::path::Path, bin: &std::path::Path, args: &[&str]) -> String {
    let out = Command::new(bin.join("niructl"))
        .args(args)
        .env("PATH", bin)
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir)
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("XDG_RUNTIME_DIR", dir)
        // No battery unless the test makes one: the result must not depend
        // on the machine that runs it ([battery] auto_profile).
        .env("NIRUCTL_POWER_SUPPLY", dir.join("power_supply"))
        // Never this machine's USB devices or services in the notes.
        .env("NIRUWM_SYSFS_ROOT", dir.join("sys"))
        .env("NIRUWM_SYSTEM_ROOT", dir.join("root"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        out.status.success(),
        "niructl {args:?}: {text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    text
}

fn studio_wm(dir: &std::path::Path, bin: &std::path::Path, restarted: bool) -> Process {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_niruwm"));
    cmd.env("XDG_CONFIG_HOME", dir)
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("XDG_RUNTIME_DIR", dir)
        .env("NIRUCTL_POWER_SUPPLY", dir.join("power_supply"))
        .env("NIRUWM_SYSFS_ROOT", dir.join("sys"))
        .env("NIRUWM_SYSTEM_ROOT", dir.join("root"))
        .env("HOME", dir)
        .env("PATH", bin)
        .stdout(Stdio::null());
    if restarted {
        cmd.env("NIRUWM_RESTARTED", "1");
    }
    Process(cmd.spawn().unwrap())
}

#[test]
#[ignore = "requires isolated X server"]
fn studio_mode_pauses_and_restores_exactly_and_survives_a_restart() {
    let dir = std::env::temp_dir().join(format!("niruwm-studio-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let bin = studio_stubs(&dir);
    let read = |name: &str| {
        std::fs::read_to_string(dir.join(name))
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    let set =
        |name: &str, value: &str| std::fs::write(dir.join(name), format!("{value}\n")).unwrap();
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        "[bar]\nenabled = false\n[wallpaper]\nenabled = false\n\
         [studio]\ndaw_classes = [\"REAPER\"]\n",
    )
    .unwrap();
    let mut first = studio_wm(&dir, &bin, false);
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());
    // NIRUWM 0.20 says the session has studio mode.
    wait(|| text(&c, root, "_NIRUWM_STUDIO") == "off");
    assert_eq!(
        studio_ctl(&dir, &bin, &["studio", "status"]),
        "studio off\n"
    );

    // Before: DND off, balanced, PipeWire choosing its own buffer, picom
    // running with its own arguments.
    set("dnd", "off");
    set("power", "balanced");
    set("pw", "clock.rate 48000\nclock.force-quantum 0");
    let quantum = || {
        read("pw")
            .lines()
            .find_map(|l| l.strip_prefix("clock.force-quantum "))
            .unwrap_or_default()
            .to_string()
    };
    let picom = Process(
        Command::new(bin.join("picom"))
            .args(PICOM_ARGS)
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait(|| test_picoms().len() == 1);
    let picom_cmd = test_picoms()[0].1.clone();

    let out = studio_ctl(&dir, &bin, &["studio", "on"]);
    assert!(out.starts_with("studio on\n"), "{out}");
    assert_eq!(text(&c, root, "_NIRUWM_STUDIO"), "on");
    assert_eq!(text(&c, root, "_NIRU_IDLE_INHIBIT"), "studio");
    assert_eq!(read("dnd"), "on", "{out}");
    assert_eq!(read("power"), "performance", "{out} {}", read("calls"));
    assert_eq!(quantum(), "256", "{out}");
    assert!(
        out.contains("PipeWire buffer: 256 frames (was PipeWire's own)"),
        "{out}"
    );
    wait(|| test_picoms().is_empty());
    drop(picom);

    // The manager crashes and is started again: studio mode stays on.
    let _ = first.0.kill();
    let _ = first.0.wait();
    let mut second = studio_wm(&dir, &bin, true);
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());
    thread::sleep(Duration::from_millis(300));
    assert_eq!(text(&c, root, "_NIRUWM_STUDIO"), "on");
    let status = studio_ctl(&dir, &bin, &["studio", "status"]);
    assert!(
        status.starts_with("studio on\n") && status.contains("was balanced"),
        "{status}"
    );

    // Off puts back exactly what was there.
    let out = studio_ctl(&dir, &bin, &["studio", "toggle"]);
    assert!(out.starts_with("studio off\n"), "{out}");
    assert_eq!(text(&c, root, "_NIRUWM_STUDIO"), "off");
    assert_eq!(text(&c, root, "_NIRU_IDLE_INHIBIT"), "");
    assert_eq!(text(&c, root, "_NIRUWM_STUDIO_SAVED"), "");
    assert_eq!(read("dnd"), "off");
    assert_eq!(read("power"), "balanced");
    assert_eq!(quantum(), "0", "{out}");
    wait(|| test_picoms().len() == 1);
    assert_eq!(
        test_picoms()[0].1,
        picom_cmd,
        "picom runs again as it ran before"
    );
    let restarted_picom = test_picoms()[0].0;

    // Already DND, already performance, no compositor: nothing to undo.
    unsafe_kill(restarted_picom);
    wait(|| test_picoms().is_empty());
    set("dnd", "on");
    set("power", "performance");
    let _ = std::fs::remove_file(dir.join("calls"));
    studio_ctl(&dir, &bin, &["studio", "on"]);
    studio_ctl(&dir, &bin, &["studio", "off"]);
    assert_eq!(read("dnd"), "on", "DND that was on stays on");
    assert_eq!(read("power"), "performance");
    assert!(
        test_picoms().is_empty(),
        "no compositor is started that was not running"
    );
    assert!(!read("calls").contains("--dnd off") && !read("calls").contains("set "));

    // A change made while it is on is left alone.
    set("dnd", "off");
    set("power", "balanced");
    studio_ctl(&dir, &bin, &["studio", "on"]);
    set("power", "power-saver");
    set("dnd", "off");
    let out = studio_ctl(&dir, &bin, &["studio", "off"]);
    assert_eq!(read("power"), "power-saver", "{out}");
    assert_eq!(read("dnd"), "off");

    // [battery] auto_profile (on by default): unplugged, studio mode off
    // gives the battery's profile, not the one it found on AC.
    let supply = dir.join("power_supply");
    for (name, files) in [
        ("BAT0", &[("type", "Battery"), ("scope", "System")][..]),
        ("AC", &[("type", "Mains"), ("online", "0")]),
    ] {
        std::fs::create_dir_all(supply.join(name)).unwrap();
        for (k, v) in files {
            std::fs::write(supply.join(name).join(k), format!("{v}\n")).unwrap();
        }
    }
    set("power", "balanced");
    // On battery studio mode leaves the profile alone by default.
    let out = studio_ctl(&dir, &bin, &["studio", "on"]);
    assert_eq!(read("power"), "balanced", "{out}");
    assert!(out.contains("left alone on battery"), "{out}");
    studio_ctl(&dir, &bin, &["studio", "off"]);
    std::fs::write(
        dir.join("niruwm/config.toml"),
        "[bar]\nenabled = false\n[wallpaper]\nenabled = false\n\
         [studio]\ndaw_classes = [\"REAPER\"]\npower_profile_battery = \"performance\"\n",
    )
    .unwrap();
    set("power", "balanced");
    studio_ctl(&dir, &bin, &["studio", "on"]);
    assert_eq!(read("power"), "performance");
    let out = studio_ctl(&dir, &bin, &["studio", "off"]);
    assert_eq!(read("power"), "power-saver", "{out}");
    assert!(out.contains("follows the power source"), "{out}");
    // A profile chosen by hand holds until the next plug or unplug.
    studio_ctl(&dir, &bin, &["powerprofile", "set", "balanced"]);
    studio_ctl(&dir, &bin, &["studio", "on"]);
    let out = studio_ctl(&dir, &bin, &["studio", "off"]);
    assert_eq!(read("power"), "balanced", "{out}");
    // While studio mode is on, `powerprofile auto` leaves it alone.
    studio_ctl(&dir, &bin, &["studio", "on"]);
    let out = studio_ctl(&dir, &bin, &["powerprofile", "auto"]);
    assert!(out.contains("studio mode holds"), "{out}");
    assert_eq!(read("power"), "performance");
    studio_ctl(&dir, &bin, &["studio", "off"]);
    assert_eq!(read("power"), "power-saver");
    std::fs::remove_dir_all(&supply).unwrap();
    set("power", "power-saver");

    // A DAW window turns it on and closing the last one turns it off, after
    // a grace period: a splash screen closing before the main window opens
    // must not flip the mode off and on.
    let _ = std::fs::remove_file(dir.join("calls"));
    let splash = create(&c, root, b"reaper\0REAPER\0");
    wait(|| text(&c, root, "_NIRUWM_STUDIO") == "on");
    c.destroy_window(splash).unwrap();
    c.flush().unwrap();
    thread::sleep(Duration::from_millis(600));
    let daw = create(&c, root, b"reaper\0REAPER\0");
    let plugin = create(&c, root, b"reaper\0REAPER\0");
    wait(|| values(&c, root, "_NET_CLIENT_LIST").len() == 2);
    thread::sleep(Duration::from_millis(9500));
    assert_eq!(
        text(&c, root, "_NIRUWM_STUDIO"),
        "on",
        "no flip for a splash"
    );
    assert_eq!(
        read("calls").matches("--dnd on").count(),
        1,
        "calls {:?} saved {:?} log {}",
        read("calls"),
        text(&c, root, "_NIRUWM_STUDIO_SAVED"),
        read("niructl.log")
    );
    c.destroy_window(daw).unwrap();
    c.flush().unwrap();
    thread::sleep(Duration::from_millis(500));
    assert_eq!(
        text(&c, root, "_NIRUWM_STUDIO"),
        "on",
        "one DAW window is still open"
    );
    c.destroy_window(plugin).unwrap();
    c.flush().unwrap();
    let end = Instant::now() + Duration::from_secs(15);
    while text(&c, root, "_NIRUWM_STUDIO") != "off" {
        assert!(
            Instant::now() < end,
            "auto off: calls {:?} saved {:?}",
            read("calls"),
            text(&c, root, "_NIRUWM_STUDIO_SAVED")
        );
        thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(read("power"), "power-saver");
    // Turned on by hand, it stays on when the DAW closes.
    studio_ctl(&dir, &bin, &["studio", "on"]);
    let daw = create(&c, root, b"reaper\0REAPER\0");
    wait(|| values(&c, root, "_NET_CLIENT_LIST").contains(&daw));
    c.destroy_window(daw).unwrap();
    c.flush().unwrap();
    thread::sleep(Duration::from_millis(10_000));
    assert_eq!(text(&c, root, "_NIRUWM_STUDIO"), "on");
    assert_eq!(quantum(), "256");
    // The session end restores DND, power and the PipeWire buffer (PipeWire
    // can outlive the X session) without starting picom.
    studio_ctl(&dir, &bin, &["studio", "off", "--session-end"]);
    assert_eq!(text(&c, root, "_NIRUWM_STUDIO"), "off");
    assert_eq!(read("power"), "power-saver");
    assert_eq!(quantum(), "0");

    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| second.0.try_wait().unwrap().is_some());
    for (pid, _) in test_picoms() {
        unsafe_kill(pid);
    }
    // `niructl mode apply`, started by the manager, may still be writing.
    let _ = std::fs::remove_dir_all(dir);
}

fn unsafe_kill(pid: u32) {
    let _ = Command::new("kill").arg(pid.to_string()).status();
}

#[test]
#[ignore = "requires isolated X server"]
fn niruidle_honours_the_session_inhibition() {
    let dir = std::env::temp_dir().join(format!("niruwm-idle-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let log = std::fs::File::create(dir.join("log")).unwrap();
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    let mut idle = Process(
        Command::new(env!("CARGO_BIN_EXE_niruidle"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("HOME", &dir)
            .env("PATH", "/nonexistent")
            // Never the session bus of whoever runs the tests.
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .stderr(log)
            .spawn()
            .unwrap(),
    );
    wait(|| {
        text(&c, root, "_NIRUIDLE_FEATURES")
            .split_whitespace()
            .any(|f| f == "session-inhibit")
    });
    c.change_property8(
        PropMode::REPLACE,
        root,
        atom(&c, "_NIRU_IDLE_INHIBIT"),
        atom(&c, "UTF8_STRING"),
        b"studio",
    )
    .unwrap();
    c.flush().unwrap();
    let logged = |needle: &str| {
        std::fs::read_to_string(dir.join("log"))
            .unwrap_or_default()
            .contains(needle)
    };
    let end = Instant::now() + Duration::from_secs(12);
    while !logged("idle inhibition on (session)") {
        assert!(Instant::now() < end, "niruidle did not see the inhibition");
        thread::sleep(Duration::from_millis(100));
    }
    c.delete_property(root, atom(&c, "_NIRU_IDLE_INHIBIT"))
        .unwrap();
    c.flush().unwrap();
    let end = Instant::now() + Duration::from_secs(12);
    while !logged("idle inhibition off") {
        assert!(Instant::now() < end, "niruidle did not see the end");
        thread::sleep(Duration::from_millis(100));
    }
    let _ = idle.0.kill();
    let _ = idle.0.wait();
    std::fs::remove_dir_all(dir).unwrap();
}

/// Width, height and RGB bytes of a binary PPM.
fn read_ppm(path: &std::path::Path) -> (usize, usize, Vec<u8>) {
    let bytes = std::fs::read(path).unwrap();
    let mut fields = Vec::new();
    let mut i = 0;
    while fields.len() < 4 {
        while bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let start = i;
        while !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        fields.push(String::from_utf8_lossy(&bytes[start..i]).to_string());
    }
    assert_eq!(fields[0], "P6");
    let (w, h): (usize, usize) = (fields[1].parse().unwrap(), fields[2].parse().unwrap());
    let data = bytes[i + 1..].to_vec();
    assert_eq!(data.len(), w * h * 3);
    (w, h, data)
}

#[test]
#[ignore = "requires isolated X server"]
fn niructl_do_switches_workspaces_goes_to_windows_and_captures_thumbnails() {
    let dir = std::env::temp_dir().join(format!("niruwm-do-{}", std::process::id()));
    let run_dir = dir.join("run");
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::create_dir_all(&run_dir).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        "[bar]\nenabled = false\n[wallpaper]\nenabled = false\n",
    )
    .unwrap();
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    let screen_w = c.setup().roots[s].width_in_pixels;
    let screen_h = c.setup().roots[s].height_in_pixels;
    let left_w = screen_w / 2;
    let right_w = screen_w.saturating_sub(left_w);
    let layouts = dir.join("monitors.txt");
    std::fs::write(
        &layouts,
        format!("LEFT {left_w}x{screen_h}+0+0\nRIGHT {right_w}x{screen_h}+{left_w}+0\n"),
    )
    .unwrap();
    let mut wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("XDG_RUNTIME_DIR", &run_dir)
            .env("NIRU_RANDR_EMU", &layouts)
            .env("NIRUWM_OVERVIEW_TIMING", "1")
            .env("PATH", "/nonexistent")
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait(|| {
        let monitors = text(&c, root, "_NIRUWM_MONITORS");
        monitors.contains("LEFT") && monitors.contains("RIGHT")
    });
    let ctl = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_niructl"))
            .env("XDG_CONFIG_HOME", &dir)
            .arg("do")
            .args(args)
            .output()
            .unwrap()
    };
    // The pointer on the left screen, which has the focus: a window that
    // unmaps must not hand the focus to the screen under the pointer.
    warp(&c, root, 100, 300);
    assert!(ctl(&["goto", "0", "1"]).status.success());
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![0]);

    // A red window on workspace 1 of the left screen.
    let red = c.generate_id().unwrap();
    c.create_window(
        0,
        red,
        root,
        20,
        40,
        320,
        240,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new().background_pixel(0xff0000),
    )
    .unwrap();
    c.map_window(red).unwrap();
    c.flush().unwrap();
    wait(|| values(&c, root, "_NET_CLIENT_LIST").contains(&red));
    thread::sleep(Duration::from_millis(300));

    // `niructl do tag 2` is Super+2: workspace 2 on the focused screen.
    let out = ctl(&["tag", "2"]);
    assert!(out.status.success(), "niructl do tag 2: {out:?}");
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![1]);

    // Leaving workspace 1 left a thumbnail of the left screen, red where the
    // window was, right side up and in the right colours.
    let thumbs = run_dir.join("niruwm/overview");
    let thumb = thumbs.join("mon0-tag1.ppm");
    wait(|| thumb.exists());
    let (w, h, data) = read_ppm(&thumb);
    assert!(w.max(h) <= 384 && w > 0 && h > 0, "{w}x{h}");
    let scale = f64::from(left_w) / w as f64;
    let px = |x: f64, y: f64| {
        let (x, y) = ((x / scale) as usize, (y / scale) as usize);
        let i = (y * w + x) * 3;
        (data[i], data[i + 1], data[i + 2])
    };
    // The managed window is tiled over the whole left screen: its middle is
    // red, and the thumbnail has the screen's aspect ratio.
    assert_eq!(
        px(f64::from(left_w) / 2.0, f64::from(screen_h) / 2.0),
        (255, 0, 0)
    );
    let aspect = f64::from(left_w) / f64::from(screen_h);
    assert!((w as f64 / h as f64 - aspect).abs() < 0.05);
    let mode = std::fs::metadata(&thumb).unwrap().permissions();
    use std::os::unix::fs::PermissionsExt as _;
    assert_eq!(mode.mode() & 0o777, 0o600);

    // Programs and quit are refused with status 2, unknown actions 1.
    for refused in [&["shell", "xterm"][..], &["start", "xterm"], &["quit"]] {
        let out = ctl(refused);
        assert_eq!(out.status.code(), Some(2), "{refused:?}: {out:?}");
    }
    assert_eq!(ctl(&["frobnicate"]).status.code(), Some(1));
    assert!(
        wm.0.try_wait().unwrap().is_none(),
        "quit must not reach the WM"
    );

    // A blue window on workspace 1 of the right screen.
    warp(&c, root, i16::try_from(left_w).unwrap() + 100, 300);
    assert!(ctl(&["goto", "1", "1"]).status.success());
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![10]);
    let blue = c.generate_id().unwrap();
    c.create_window(
        0,
        blue,
        root,
        i16::try_from(left_w).unwrap() + 20,
        40,
        320,
        240,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new().background_pixel(0x0000ff),
    )
    .unwrap();
    c.map_window(blue).unwrap();
    c.flush().unwrap();
    wait(|| values(&c, root, "_NET_CLIENT_LIST").contains(&blue));
    assert_eq!(
        values(&c, blue, "_NET_WM_DESKTOP"),
        vec![10],
        "blue window placement"
    );
    thread::sleep(Duration::from_millis(300));

    // goto: screen 1 (RIGHT), workspace 3 = global desktop 12. The right
    // screen's thumbnail shows the right screen, not the left one.
    assert!(ctl(&["goto", "1", "3"]).status.success());
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![12]);
    let right_thumb = thumbs.join("mon1-tag1.ppm");
    wait(|| right_thumb.exists());
    let (rw, rh, rdata) = read_ppm(&right_thumb);
    let middle = ((rh / 2) * rw + rw / 2) * 3;
    assert_eq!(&rdata[middle..middle + 3], &[0, 0, 255]);
    // goto with a window: back to the red one, focused.
    warp(&c, root, 100, 300);
    let id = format!("{red:#x}");
    assert!(ctl(&["goto", "0", "1", &id]).status.success());
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![0]);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![red]);
    assert_eq!(ctl(&["goto", "5", "1"]).status.code(), Some(1));

    // The overview action writes state.json (nirulauncher is not on PATH).
    assert!(ctl(&["overview"]).status.success());
    let state_path = thumbs.join("state.json");
    wait(|| state_path.exists());
    let state: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
    assert_eq!(state["version"], 1);
    let left = &state["monitors"][0];
    assert_eq!(left["name"], "LEFT");
    assert_eq!(left["focused"], true);
    assert_eq!(left["current_tag"], 1);
    assert_eq!(left["tags"][0]["tag"], 1);
    assert_eq!(left["tags"][0]["thumbnail"], "mon0-tag1.ppm");
    assert_eq!(left["tags"][0]["windows"][0]["id"], id.as_str());
    assert_eq!(left["tags"][0]["windows"][0]["focused"], true);
    assert_eq!(state["monitors"][1]["current_tag"], 3);

    // A lock deletes every thumbnail and refuses `do`.
    message(&c, root, root, "_NIRUWM_LOCK", [1, 0, 0, 0, 0]);
    wait(|| !thumb.exists() && !state_path.exists());
    assert_eq!(ctl(&["tag", "3"]).status.code(), Some(2));
    assert_eq!(values(&c, root, "_NET_CURRENT_DESKTOP"), vec![0]);
    message(&c, root, root, "_NIRUWM_LOCK", [0, 0, 0, 0, 0]);
    thread::sleep(Duration::from_millis(200));
    assert!(ctl(&["tag", "3"]).status.success());
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![2]);

    // `--list --json` describes the accepted actions.
    let out = ctl(&["--list", "--json"]);
    let list: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(list
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a["name"] == "tag" && a["arg"] == "N"));

    c.destroy_window(red).unwrap();
    c.destroy_window(blue).unwrap();
    c.flush().unwrap();
    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| wm.0.try_wait().unwrap().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

fn set_keep_mapped(c: &RustConnection, w: Window, on: bool) {
    let a = atom(c, "_NIRUWM_KEEP_MAPPED");
    if on {
        c.change_property32(PropMode::REPLACE, w, a, AtomEnum::CARDINAL, &[1])
            .unwrap();
    } else {
        c.delete_property(w, a).unwrap();
    }
    c.flush().unwrap();
}

/// Entirely right of the screen: the parked place of a kept-mapped window.
fn parked(c: &RustConnection, w: Window, screen_w: u16) -> bool {
    let reply = c
        .translate_coordinates(w, c.setup().roots[0].root, 0, 0)
        .unwrap()
        .reply()
        .unwrap();
    i32::from(reply.dst_x) >= i32::from(screen_w)
}

#[test]
#[ignore = "requires isolated X server"]
fn keep_mapped_windows_stay_mapped_outside_the_screen_while_hidden() {
    let dir = std::env::temp_dir().join(format!("niruwm-keep-{}", std::process::id()));
    let mut wm = scratch_wm(&dir, "");
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    let screen_w = c.setup().roots[s].width_in_pixels;
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());

    // The audience window asks before it maps; a plain window beside it.
    let audience = c.generate_id().unwrap();
    c.create_window(
        0,
        audience,
        root,
        10,
        10,
        640,
        360,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new(),
    )
    .unwrap();
    c.change_property8(
        PropMode::REPLACE,
        audience,
        AtomEnum::WM_CLASS,
        AtomEnum::STRING,
        b"nirupres-audience\0NIRUPRES\0",
    )
    .unwrap();
    set_keep_mapped(&c, audience, true);
    c.map_window(audience).unwrap();
    c.flush().unwrap();
    let plain = create(&c, root, b"plain\0Plain\0");
    wait(|| values(&c, root, "_NET_CLIENT_LIST") == vec![audience, plain]);
    wait(|| mapped(&c, audience) && mapped(&c, plain));
    let shown = geometry(&c, audience);
    assert!(!parked(&c, audience, screen_w));

    // Workspace 2: the plain window unmaps, the audience window stays mapped
    // outside the screen at its own size, and has no focus.
    message(&c, root, root, "_NIRUWM_COMMAND", [13, 1, 0, 0, 0]);
    wait(|| !mapped(&c, plain));
    wait(|| parked(&c, audience, screen_w));
    assert!(mapped(&c, audience), "a kept window is never unmapped");
    let g = geometry(&c, audience);
    assert_eq!((g.2, g.3), (shown.2, shown.3), "parked at its own size");
    assert_ne!(values(&c, root, "_NET_ACTIVE_WINDOW"), vec![audience]);
    let focus = c.get_input_focus().unwrap().reply().unwrap().focus;
    assert_ne!(focus, audience, "keyboard focus left the hidden window");
    // Still a window of workspace 1 for everyone else.
    assert_eq!(values(&c, audience, "_NET_WM_DESKTOP"), vec![0]);

    // Back on workspace 1 it returns to its place in the layout.
    message(&c, root, root, "_NIRUWM_COMMAND", [13, 0, 0, 0, 0]);
    wait(|| mapped(&c, plain));
    wait(|| geometry(&c, audience) == shown);

    // The property removed while hidden: unmapped then. Set again while
    // hidden: mapped again, outside the screen.
    message(&c, root, root, "_NIRUWM_COMMAND", [13, 1, 0, 0, 0]);
    wait(|| parked(&c, audience, screen_w));
    set_keep_mapped(&c, audience, false);
    wait(|| !mapped(&c, audience));
    set_keep_mapped(&c, audience, true);
    wait(|| mapped(&c, audience));
    assert!(parked(&c, audience, screen_w), "mapped outside the screen");
    message(&c, root, root, "_NIRUWM_COMMAND", [13, 0, 0, 0, 0]);
    wait(|| geometry(&c, audience) == shown);

    // A hidden scratchpad with the property stays mapped too.
    message(&c, root, root, "_NIRUWM_COMMAND", [18, 2, audience, 0, 0]);
    wait(|| text(&c, root, "_NIRUWM_SCRATCHPADS").contains(&format!("2\thidden\t{audience}")));
    wait(|| parked(&c, audience, screen_w));
    assert!(mapped(&c, audience));
    message(&c, root, root, "_NIRUWM_COMMAND", [15, 2, 0, 0, 0]);
    wait(|| !parked(&c, audience, screen_w));
    message(&c, root, root, "_NIRUWM_COMMAND", [15, 2, 0, 0, 0]);
    wait(|| parked(&c, audience, screen_w));
    message(&c, root, root, "_NIRUWM_COMMAND", [15, 2, 1, 0, 0]);
    wait(|| !parked(&c, audience, screen_w));
    message(&c, root, root, "_NIRUWM_COMMAND", [17, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_CLIENT_LIST").len() == 2);

    // Its client withdraws it while it is parked: it is gone from the
    // workspace and does not come back by itself.
    message(&c, root, root, "_NIRUWM_COMMAND", [13, 1, 0, 0, 0]);
    wait(|| parked(&c, audience, screen_w));
    c.unmap_window(audience).unwrap();
    c.flush().unwrap();
    wait(|| !mapped(&c, audience));
    message(&c, root, root, "_NIRUWM_COMMAND", [13, 0, 0, 0, 0]);
    wait(|| mapped(&c, plain));
    thread::sleep(Duration::from_millis(200));
    assert!(!mapped(&c, audience), "a withdrawn window stays withdrawn");
    // Mapping it again brings it back.
    c.map_window(audience).unwrap();
    c.flush().unwrap();
    wait(|| mapped(&c, audience) && !parked(&c, audience, screen_w));

    c.destroy_window(audience).unwrap();
    c.destroy_window(plain).unwrap();
    c.flush().unwrap();
    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| wm.0.try_wait().unwrap().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn present_remembers_dnd_and_ends_when_the_watched_process_ends() {
    let dir = std::env::temp_dir().join(format!("niruwm-present-{}", std::process::id()));
    let bin = dir.join("bin");
    let runtime = dir.join("run");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&runtime).unwrap();
    // A notification provider that keeps DND in a file.
    let dnd = dir.join("dnd");
    std::fs::write(&dnd, "off").unwrap();
    std::fs::write(
        bin.join("nirunotify"),
        format!(
            "#!/bin/sh\nf='{}'\ncase \"$2\" in\n  on|off) printf %s \"$2\" > \"$f\" ;;\n  status) echo \"dnd $(cat \"$f\")\" ;;\nesac\n",
            dnd.display()
        ),
    )
    .unwrap();
    let niructl = std::path::PathBuf::from(env!("CARGO_BIN_EXE_niructl"));
    std::os::unix::fs::symlink(&niructl, bin.join("niructl")).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(
        bin.join("nirunotify"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let path = format!("{}:/usr/bin:/bin", bin.display());
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        "[bar]\nenabled = false\n[wallpaper]\nenabled = false\n",
    )
    .unwrap();
    let mut wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("XDG_RUNTIME_DIR", &runtime)
            .env("HOME", &dir)
            .env("PATH", &path)
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());
    let ctl = |args: &[&str]| -> String {
        let out = Command::new(&niructl)
            .args(args)
            .env("XDG_CONFIG_HOME", &dir)
            .env("XDG_RUNTIME_DIR", &runtime)
            .env("HOME", &dir)
            .env("PATH", &path)
            .output()
            .unwrap();
        assert!(out.status.success(), "niructl {args:?}: {out:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let dnd_now = || std::fs::read_to_string(&dnd).unwrap();

    assert_eq!(ctl(&["present", "status"]), "off");
    // By hand: DND on while presenting, off again after.
    ctl(&["present", "on"]);
    assert_eq!(ctl(&["present", "status"]), "on");
    assert_eq!(values(&c, root, "_NIRUWM_PRESENTING"), vec![1]);
    assert_eq!(dnd_now(), "on");
    ctl(&["present", "off"]);
    assert_eq!(ctl(&["present", "status"]), "off");
    assert!(values(&c, root, "_NIRUWM_PRESENTING").is_empty());
    assert_eq!(dnd_now(), "off");

    // DND that was on stays on.
    std::fs::write(&dnd, "on").unwrap();
    ctl(&["present", "on"]);
    ctl(&["present", "off"]);
    assert_eq!(dnd_now(), "on");
    std::fs::write(&dnd, "off").unwrap();

    // A process that is not running is refused.
    let out = Command::new(&niructl)
        .args(["present", "on", "--pid", "999999999"])
        .env("XDG_RUNTIME_DIR", &runtime)
        .env("PATH", &path)
        .output()
        .unwrap();
    assert!(!out.status.success());

    // Watched: ends by itself shortly after the process ends.
    let mut sleeper = Command::new("sleep").arg("60").spawn().unwrap();
    let pid = sleeper.id().to_string();
    ctl(&["present", "on", "--pid", &pid]);
    assert_eq!(dnd_now(), "on");
    thread::sleep(Duration::from_millis(2500));
    assert_eq!(ctl(&["present", "status"]), "on", "still running: still on");
    sleeper.kill().unwrap();
    sleeper.wait().unwrap();
    let end = Instant::now() + Duration::from_secs(8);
    while ctl(&["present", "status"]) != "off" {
        assert!(
            Instant::now() < end,
            "presenting did not end with its process"
        );
        thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(dnd_now(), "off", "DND restored");
    let leftovers: Vec<String> = std::fs::read_dir(runtime.join("niruwm"))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.starts_with("presenting-") && !n.ends_with(".lock"))
        .collect();
    assert!(leftovers.is_empty(), "state file removed: {leftovers:?}");

    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| wm.0.try_wait().unwrap().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

fn pip_wm(dir: &std::path::Path, extra: &str, restarted: bool) -> Process {
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        format!("{extra}[bar]\nenabled = false\n[wallpaper]\nenabled = false\n"),
    )
    .unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_niruwm"));
    cmd.env("XDG_CONFIG_HOME", dir)
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("XDG_RUNTIME_DIR", dir.join("run"))
        .env("PATH", "/nonexistent")
        .stdout(Stdio::null());
    if restarted {
        cmd.env("NIRUWM_RESTARTED", "1");
    }
    std::fs::create_dir_all(dir.join("run")).unwrap();
    Process(cmd.spawn().unwrap())
}

fn border(c: &RustConnection, w: Window) -> u16 {
    c.get_geometry(w).unwrap().reply().unwrap().border_width
}

#[test]
#[ignore = "requires isolated X server"]
fn picture_in_picture_corners_survive_a_crash_and_browser_pip_goes_there_by_itself() {
    let dir = std::env::temp_dir().join(format!("niruwm-pip-{}", std::process::id()));
    let mut wm = pip_wm(&dir, "", false);
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    let sw = c.setup().roots[s].width_in_pixels as i32;
    let sh = c.setup().roots[s].height_in_pixels as i32;
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());
    let ctl = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_niructl"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("XDG_RUNTIME_DIR", dir.join("run"))
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "niructl {args:?}: {out:?}");
    };
    // Smart gaps: one tiled window fills the screen without gap or border.
    let a = create(&c, root, b"one\0One\0");
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![a]);
    wait(|| geometry(&c, a) == (0, 0, sw as u16, sh as u16));
    assert_eq!(border(&c, a), 0);

    // Super+Alt+P: a quarter of the width, bottom right, 8 px from the edges.
    ctl(&["pip", "toggle"]);
    wait(|| values(&c, a, "_NIRUWM_PIP").len() == 7);
    let corner_ok = |w: Window, right: bool| {
        let (x, y, gw, gh) = geometry(&c, w);
        let b = i32::from(border(&c, w));
        let outer_w = i32::from(gw) + 2 * b;
        let outer_h = i32::from(gh) + 2 * b;
        let x_ok = if right {
            i32::from(x) + outer_w == sw - 8
        } else {
            i32::from(x) == 8
        };
        x_ok && i32::from(y) + outer_h == sh - 8 && i32::from(gw) == sw / 4 && b == 2
    };
    wait(|| corner_ok(a, true));

    // Another window tiles the whole screen below it and keeps the focus.
    let b = create(&c, root, b"two\0Two\0");
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![b]);
    wait(|| geometry(&c, b) == (0, 0, sw as u16, sh as u16));
    wait(|| above(&c, root, a, b));

    // On workspace 2 the PiP window is still there, without the focus.
    message(&c, root, a, "_NET_ACTIVE_WINDOW", [2, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![a]);
    ctl(&["do", "tag", "2"]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![1]);
    wait(|| !mapped(&c, b));
    assert!(mapped(&c, a), "the PiP window follows the workspace");
    assert_ne!(
        values(&c, root, "_NET_ACTIVE_WINDOW"),
        vec![a],
        "a workspace switch never focuses the PiP window"
    );

    // Super+Ctrl+P: the next corner (bottom left), also without the focus.
    ctl(&["pip", "corner"]);
    wait(|| corner_ok(a, false));

    // A crash: the next manager still has it in its corner and knows how
    // to put it back.
    let _ = wm.0.kill();
    let _ = wm.0.wait();
    let mut wm = pip_wm(&dir, "", true);
    wait(|| values(&c, root, "_NET_CLIENT_LIST").len() == 2);
    thread::sleep(Duration::from_millis(300));
    assert!(mapped(&c, a));
    wait(|| corner_ok(a, false));
    message(&c, root, a, "_NET_ACTIVE_WINDOW", [2, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![a]);
    ctl(&["pip", "toggle"]);
    wait(|| values(&c, a, "_NIRUWM_PIP").is_empty());
    // Back as it was, tiled, on the workspace that is showing (the new
    // manager starts on workspace 1, where b is): the two share the screen.
    wait(|| values(&c, a, "_NET_WM_DESKTOP") == values(&c, root, "_NET_CURRENT_DESKTOP"));
    wait(|| {
        let (ax, ay, aw, ah) = geometry(&c, a);
        let (bx, _, bw, _) = geometry(&c, b);
        mapped(&c, b)
            && ay == 8
            && i32::from(ah) == sh - 16 - 4
            && aw + bw > sw as u16 / 2
            && ax != bx
    });

    // A browser's own picture-in-picture window (Chromium/Helium: always on
    // top, on every desktop) goes to the corner and leaves the focus alone.
    let pip = c.generate_id().unwrap();
    c.create_window(
        0,
        pip,
        root,
        100,
        100,
        480,
        270,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new(),
    )
    .unwrap();
    c.change_property8(
        PropMode::REPLACE,
        pip,
        AtomEnum::WM_CLASS,
        AtomEnum::STRING,
        b"helium\0Helium\0",
    )
    .unwrap();
    c.change_property8(
        PropMode::REPLACE,
        pip,
        atom(&c, "_NET_WM_NAME"),
        atom(&c, "UTF8_STRING"),
        "Bild-i-bild".as_bytes(),
    )
    .unwrap();
    c.change_property32(
        PropMode::REPLACE,
        pip,
        atom(&c, "_NET_WM_STATE"),
        AtomEnum::ATOM,
        &[
            atom(&c, "_NET_WM_STATE_ABOVE"),
            atom(&c, "_NET_WM_STATE_STICKY"),
        ],
    )
    .unwrap();
    c.change_property32(
        PropMode::REPLACE,
        pip,
        atom(&c, "_NET_WM_DESKTOP"),
        AtomEnum::CARDINAL,
        &[0xFFFF_FFFF],
    )
    .unwrap();
    c.map_window(pip).unwrap();
    c.flush().unwrap();
    wait(|| values(&c, pip, "_NIRUWM_PIP").len() == 7);
    wait(|| corner_ok(pip, true));
    assert_eq!(geometry(&c, pip).3 as i32, sw / 4 * 270 / 480, "keeps 16:9");
    assert_eq!(values(&c, root, "_NET_ACTIVE_WINDOW"), vec![a]);
    wait(|| above(&c, root, pip, a));

    for w in [a, b, pip] {
        c.destroy_window(w).unwrap();
    }
    c.flush().unwrap();
    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| wm.0.try_wait().unwrap().is_some());

    // smart_gaps = false: the lone window keeps its gap and border.
    let mut wm = pip_wm(&dir, "smart_gaps = false\n", false);
    let one = create(&c, root, b"one\0One\0");
    wait(|| geometry(&c, one).0 == 8 && border(&c, one) == 2);
    assert_eq!(
        geometry(&c, one),
        (8, 8, (sw - 16 - 4) as u16, (sh - 16 - 4) as u16)
    );
    c.destroy_window(one).unwrap();
    c.flush().unwrap();
    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| wm.0.try_wait().unwrap().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn modal_dialog_of_a_hidden_group_leader_is_shown_but_a_popup_is_not() {
    let dir = std::env::temp_dir().join(format!("niruwm-orphan-modal-{}", std::process::id()));
    let mut wm = scratch_wm(&dir, "");
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait_ready(&c, root, &wm);
    let viewable = |w: Window| {
        c.get_window_attributes(w)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .is_some_and(|attrs| attrs.map_state == MapState::VIEWABLE)
    };
    // Qt's group leader: a 1x1 window that is never mapped. Parentless Qt
    // dialogs name it as their transient parent.
    let leader = c.generate_id().unwrap();
    c.create_window(
        0,
        leader,
        root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new(),
    )
    .unwrap();
    c.flush().unwrap();
    // A non-modal popup of a hidden tray app stays hidden (no tray click).
    let popup = create_dialog(&c, root, b"nextcloud\0Nextcloud\0", leader, false);
    // The account wizard is modal: it waits for the user and must be shown.
    let wizard = create_dialog(&c, root, b"nextcloud\0Nextcloud\0", leader, true);
    wait(|| viewable(wizard));
    thread::sleep(Duration::from_millis(300));
    assert!(
        !viewable(popup),
        "a non-modal popup of a hidden parent was shown"
    );
    // Shown again after the toolkit hid it (the wizard does this around the
    // browser login), it comes back.
    c.unmap_window(wizard).unwrap();
    c.flush().unwrap();
    wait(|| !viewable(wizard));
    c.map_window(wizard).unwrap();
    c.flush().unwrap();
    wait(|| viewable(wizard));
    for w in [wizard, popup, leader] {
        c.destroy_window(w).unwrap();
    }
    c.flush().unwrap();
    message(&c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| wm.0.try_wait().unwrap().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

// ---------------------------------------------------------------------------
// Tray popups and dialogs of a never-mapped group leader (NIRUWM 0.37.17).
//
// Qt (the Nextcloud client) gives every window `_XEMBED_INFO`, points every
// parentless dialog at a 1x1 group leader that is never mapped, and believes
// a window is shown once it called show(): a manager that keeps it off the
// screen without telling it makes every later show() a no-op.

fn plain_wm(dir: &std::path::Path, envs: &[(&str, &std::path::Path)], restarted: bool) -> Process {
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        "[bar]\nenabled = false\n[wallpaper]\nenabled = false\n",
    )
    .unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_niruwm"));
    cmd.env("XDG_CONFIG_HOME", dir)
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("PATH", "/nonexistent")
        .stdout(Stdio::null());
    if std::env::var_os("NIRUWM_TEST_LOG").is_none() {
        cmd.stderr(Stdio::null());
    }
    for (k, v) in envs {
        cmd.env(k, v);
    }
    if restarted {
        cmd.env("NIRUWM_RESTARTED", "1");
    }
    Process(cmd.spawn().unwrap())
}

fn viewable(c: &RustConnection, w: Window) -> bool {
    c.get_window_attributes(w)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .is_some_and(|attrs| attrs.map_state == MapState::VIEWABLE)
}

fn now_secs() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as u32
}

/// What NIRUBAR does on a tray click (`ago` seconds back).
fn tray_click(c: &RustConnection, root: Window, ago: u32) {
    c.change_property32(
        PropMode::REPLACE,
        root,
        atom(c, "_NIRU_TRAY_ACTIVATE"),
        AtomEnum::CARDINAL,
        &[now_secs() - ago],
    )
    .unwrap();
    c.flush().unwrap();
}

/// Qt's group leader: 1x1, never mapped, `_XEMBED_INFO` like every Qt window.
fn qt_leader(c: &RustConnection, root: Window) -> Window {
    let w = c.generate_id().unwrap();
    c.create_window(
        0,
        w,
        root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new(),
    )
    .unwrap();
    let xembed = atom(c, "_XEMBED_INFO");
    c.change_property32(PropMode::REPLACE, w, xembed, xembed, &[0, 1])
        .unwrap();
    c.flush().unwrap();
    w
}

/// A Qt window as the Nextcloud client creates it, not yet mapped.
/// `leader`: transient for it and a DIALOG (`popup` adds Qt's frameless
/// `_KDE_NET_WM_WINDOW_TYPE_OVERRIDE`); 0 for a main window (no type).
fn qt_window(
    c: &RustConnection,
    root: Window,
    leader: Window,
    popup: bool,
    pid: u32,
    delete: bool,
) -> Window {
    let w = c.generate_id().unwrap();
    c.create_window(
        0,
        w,
        root,
        40,
        40,
        420,
        500,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new(),
    )
    .unwrap();
    c.change_property8(
        PropMode::REPLACE,
        w,
        AtomEnum::WM_CLASS,
        AtomEnum::STRING,
        b"nextcloud\0Nextcloud\0",
    )
    .unwrap();
    let xembed = atom(c, "_XEMBED_INFO");
    c.change_property32(PropMode::REPLACE, w, xembed, xembed, &[0, 1])
        .unwrap();
    c.change_property32(
        PropMode::REPLACE,
        w,
        atom(c, "_NET_WM_PID"),
        AtomEnum::CARDINAL,
        &[pid],
    )
    .unwrap();
    if delete {
        c.change_property32(
            PropMode::REPLACE,
            w,
            atom(c, "WM_PROTOCOLS"),
            AtomEnum::ATOM,
            &[atom(c, "WM_DELETE_WINDOW")],
        )
        .unwrap();
    }
    if leader != 0 {
        c.change_property32(
            PropMode::REPLACE,
            w,
            AtomEnum::WM_TRANSIENT_FOR,
            AtomEnum::WINDOW,
            &[leader],
        )
        .unwrap();
        c.change_property32(
            PropMode::REPLACE,
            w,
            atom(c, "WM_CLIENT_LEADER"),
            AtomEnum::WINDOW,
            &[leader],
        )
        .unwrap();
        let mut types = vec![atom(c, "_NET_WM_WINDOW_TYPE_DIALOG")];
        if popup {
            types.insert(0, atom(c, "_KDE_NET_WM_WINDOW_TYPE_OVERRIDE"));
        }
        c.change_property32(
            PropMode::REPLACE,
            w,
            atom(c, "_NET_WM_WINDOW_TYPE"),
            AtomEnum::ATOM,
            &types,
        )
        .unwrap();
    }
    c.flush().unwrap();
    w
}

/// Withdraw a window as ICCCM 4.1.4 says (and Qt does on hide()).
fn withdraw(c: &RustConnection, root: Window, w: Window) {
    c.unmap_window(w).unwrap();
    let event = UnmapNotifyEvent {
        response_type: UNMAP_NOTIFY_EVENT,
        sequence: 0,
        event: root,
        window: w,
        from_configure: false,
    };
    c.send_event(
        false,
        root,
        EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
        event,
    )
    .unwrap();
    c.flush().unwrap();
}

/// Whether the manager asked this connection to close `w` since the last
/// call (events of other kinds are dropped).
fn asked_to_close(c: &RustConnection, w: Window) -> bool {
    let protocols = atom(c, "WM_PROTOCOLS");
    let delete = atom(c, "WM_DELETE_WINDOW");
    let mut asked = false;
    while let Some(event) = c.poll_for_event().unwrap() {
        if let x11rb::protocol::Event::ClientMessage(m) = event {
            if m.window == w && m.type_ == protocols && m.data.as_data32()[0] == delete {
                asked = true;
            }
        }
    }
    asked
}

fn wait_for(limit: Duration, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + limit;
    while Instant::now() < end {
        if f() {
            return true;
        }
        thread::sleep(Duration::from_millis(20));
    }
    f()
}

fn debug_windows() -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_niructl"))
        .args(["debug", "windows"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn quit_wm(c: &RustConnection, root: Window, wm: &mut Process) {
    message(c, root, root, "_NIRUWM_COMMAND", [5, 0, 0, 0, 0]);
    wait(|| wm.0.try_wait().unwrap().is_some());
    forget_tray_click(c, root);
}

/// A server that is not reset between tests (`-noreset`) keeps root
/// properties: a tray click of one test must not count in the next.
fn forget_tray_click(c: &RustConnection, root: Window) {
    c.delete_property(root, atom(c, "_NIRU_TRAY_ACTIVATE"))
        .unwrap();
    c.flush().unwrap();
}

/// This test's manager runs and owns the display: its check window names
/// its process (the root properties of a previous manager can linger on a
/// server that is not reset), and it has published its own client list.
fn wait_ready(c: &RustConnection, root: Window, wm: &Process) {
    forget_tray_click(c, root);
    let pid = wm.0.id();
    wait(|| {
        values(c, root, "_NET_SUPPORTING_WM_CHECK")
            .first()
            .and_then(|check| {
                c.get_property(false, *check, atom(c, "_NET_WM_PID"), AtomEnum::ANY, 0, 1)
                    .ok()?
                    .reply()
                    .ok()
            })
            .and_then(|reply| reply.value32().and_then(|mut v| v.next()))
            == Some(pid)
    });
    thread::sleep(Duration::from_millis(100));
}

#[test]
#[ignore = "requires isolated X server"]
fn qt_windows_carrying_xembed_info_are_managed_and_a_tray_popup_shows_on_every_click() {
    let dir = std::env::temp_dir().join(format!("niruwm-qt-tray-{}", std::process::id()));
    let mut wm = plain_wm(&dir, &[], false);
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait_ready(&c, root, &wm);

    // A Qt main window: _XEMBED_INFO, no window type. 0.37.12 to 0.37.16
    // took it for a tray icon and never mapped it.
    let main = qt_window(&c, root, 0, false, 5151, true);
    c.map_window(main).unwrap();
    c.flush().unwrap();
    assert!(
        wait_for(Duration::from_millis(1500), || viewable(&c, main)),
        "a Qt main window was not mapped"
    );
    wait(|| values(&c, root, "_NET_CLIENT_LIST").contains(&main));

    // The tray popup: shown, hidden by its client, shown again, three times.
    let leader = qt_leader(&c, root);
    let popup = qt_window(&c, root, leader, true, 4242, true);
    for round in 0..3 {
        tray_click(&c, root, 0);
        c.map_window(popup).unwrap();
        c.flush().unwrap();
        assert!(
            wait_for(Duration::from_millis(1500), || viewable(&c, popup)),
            "round {round}: the tray popup did not show"
        );
        wait(|| values(&c, root, "_NET_CLIENT_LIST").contains(&popup));
        withdraw(&c, root, popup);
        wait(|| !viewable(&c, popup));
    }
    // The settings dialog the popup opens (Qt: another DIALOG transient for
    // the leader) shows too.
    let settings = qt_window(&c, root, leader, false, 4242, true);
    tray_click(&c, root, 0);
    c.map_window(settings).unwrap();
    c.flush().unwrap();
    assert!(wait_for(Duration::from_millis(1500), || viewable(
        &c, settings
    )));

    for w in [settings, popup, leader, main] {
        c.destroy_window(w).unwrap();
    }
    c.flush().unwrap();
    quit_wm(&c, root, &mut wm);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn a_tray_popup_left_on_another_workspace_is_closed_and_shows_on_the_next_click() {
    let dir = std::env::temp_dir().join(format!("niruwm-tray-dismiss-{}", std::process::id()));
    let mut wm = plain_wm(&dir, &[], false);
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait_ready(&c, root, &wm);
    let leader = qt_leader(&c, root);
    let popup = qt_window(&c, root, leader, true, 4242, true);
    tray_click(&c, root, 0);
    c.map_window(popup).unwrap();
    c.flush().unwrap();
    wait(|| viewable(&c, popup));
    asked_to_close(&c, popup);

    // The click is long past; the user goes to workspace 2.
    tray_click(&c, root, 60);
    message(&c, root, root, "_NET_CURRENT_DESKTOP", [1, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![1]);
    wait(|| !viewable(&c, popup));
    // The client is told, so it knows the popup is gone.
    assert!(
        wait_for(Duration::from_secs(2), || asked_to_close(&c, popup)),
        "the client was not asked to close its dismissed popup"
    );
    // It hides the popup, as Qt does on close.
    withdraw(&c, root, popup);
    message(&c, root, root, "_NET_CURRENT_DESKTOP", [0, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![0]);
    thread::sleep(Duration::from_millis(300));
    assert!(
        !viewable(&c, popup),
        "a dismissed popup came back by itself"
    );
    // The next tray click shows it, on the workspace the user is on.
    tray_click(&c, root, 0);
    c.map_window(popup).unwrap();
    c.flush().unwrap();
    assert!(wait_for(Duration::from_millis(1500), || viewable(
        &c, popup
    )));
    assert_eq!(values(&c, popup, "_NET_WM_DESKTOP"), vec![0]);

    // A client that cannot be asked to close (no WM_DELETE_WINDOW) and
    // never noticed its popup went away asks for it with an activation.
    let old = qt_window(&c, root, leader, true, 4343, false);
    c.map_window(old).unwrap();
    c.flush().unwrap();
    wait(|| viewable(&c, old));
    tray_click(&c, root, 60);
    message(&c, root, root, "_NET_CURRENT_DESKTOP", [1, 0, 0, 0, 0]);
    wait(|| !viewable(&c, old));
    message(&c, root, root, "_NET_CURRENT_DESKTOP", [0, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![0]);
    thread::sleep(Duration::from_millis(200));
    assert!(!viewable(&c, old));
    tray_click(&c, root, 0);
    message(&c, root, old, "_NET_ACTIVE_WINDOW", [1, 0, 0, 0, 0]);
    assert!(
        wait_for(Duration::from_millis(1500), || viewable(&c, old)),
        "an activation did not bring back a popup kept off the screen"
    );

    for w in [old, popup, leader] {
        c.destroy_window(w).unwrap();
    }
    c.flush().unwrap();
    quit_wm(&c, root, &mut wm);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn a_dialog_of_a_never_mapped_leader_is_refused_politely_unless_asked_for() {
    let dir = std::env::temp_dir().join(format!("niruwm-leader-dialog-{}", std::process::id()));
    let mut wm = plain_wm(&dir, &[], false);
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait_ready(&c, root, &wm);
    let leader = qt_leader(&c, root);

    // Nobody asked for it: it is kept off the screen, and its client is
    // told so instead of believing it is shown.
    tray_click(&c, root, 60);
    let unasked = qt_window(&c, root, leader, true, 4242, true);
    c.map_window(unasked).unwrap();
    c.flush().unwrap();
    assert!(wait_for(Duration::from_secs(2), || asked_to_close(
        &c, unasked
    )));
    assert!(!viewable(&c, unasked));

    // The program is in use (one of its windows has the focus): a dialog
    // it opens now was asked for by the user, with no tray click at all.
    let main = qt_window(&c, root, 0, false, 4242, true);
    c.map_window(main).unwrap();
    c.flush().unwrap();
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![main]);
    let settings = qt_window(&c, root, leader, false, 4242, true);
    c.map_window(settings).unwrap();
    c.flush().unwrap();
    assert!(
        wait_for(Duration::from_millis(1500), || viewable(&c, settings)),
        "a dialog opened from the program's own window was not shown"
    );
    // Not a popup: it stays on its workspace like any dialog.
    message(&c, root, root, "_NET_CURRENT_DESKTOP", [1, 0, 0, 0, 0]);
    wait(|| !viewable(&c, settings));
    message(&c, root, root, "_NET_CURRENT_DESKTOP", [0, 0, 0, 0, 0]);
    assert!(wait_for(Duration::from_millis(1500), || viewable(
        &c, settings
    )));
    assert!(!asked_to_close(&c, settings));

    for w in [settings, main, unasked, leader] {
        c.destroy_window(w).unwrap();
    }
    c.flush().unwrap();
    quit_wm(&c, root, &mut wm);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn a_recycled_window_id_starts_clean() {
    let dir = std::env::temp_dir().join(format!("niruwm-id-reuse-{}", std::process::id()));
    let mut wm = plain_wm(&dir, &[], false);
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait_ready(&c, root, &wm);

    // A first program: its first window is managed, closed to a tray (the
    // manager records it as withdrawn), and its popup is left behind on
    // another workspace. Then the program exits.
    let (first_ids, base) = {
        let (a, _) = x11rb::connect(None).unwrap();
        let tray = qt_window(&a, root, 0, false, 1111, false);
        a.map_window(tray).unwrap();
        a.flush().unwrap();
        wait(|| viewable(&c, tray));
        wait(|| values(&c, root, "_NET_CLIENT_LIST").contains(&tray));
        withdraw(&a, root, tray);
        wait(|| !viewable(&c, tray));
        let leader = qt_leader(&a, root);
        let popup = qt_window(&a, root, leader, true, 1111, false);
        tray_click(&c, root, 0);
        a.map_window(popup).unwrap();
        a.flush().unwrap();
        wait(|| viewable(&c, popup));
        tray_click(&c, root, 60);
        message(&c, root, root, "_NET_CURRENT_DESKTOP", [1, 0, 0, 0, 0]);
        wait(|| !viewable(&c, popup));
        message(&c, root, root, "_NET_CURRENT_DESKTOP", [0, 0, 0, 0, 0]);
        wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![0]);
        ((tray, leader, popup), a.setup().resource_id_base)
    };
    // The X server reuses the program's resource base for the next client,
    // so a restarted program gets the very same window ids.
    wait(|| values(&c, root, "_NET_CLIENT_LIST").is_empty());
    let (b, _) = x11rb::connect(None).unwrap();
    assert_eq!(
        b.setup().resource_id_base,
        base,
        "the X server did not reuse the resource base; the test proves nothing"
    );
    // This time the first id is the never-mapped group leader, which the
    // first program's withdrawn window had: its dialogs must still show.
    let leader = qt_leader(&b, root);
    assert_eq!(leader, first_ids.0);
    let popup = qt_window(&b, root, leader, true, 2222, true);
    let dialog = qt_window(&b, root, leader, false, 2222, true);
    assert_eq!(popup, first_ids.1);
    assert_eq!(dialog, first_ids.2);
    tray_click(&c, root, 0);
    b.map_window(popup).unwrap();
    b.map_window(dialog).unwrap();
    b.flush().unwrap();
    assert!(
        wait_for(Duration::from_millis(1500), || viewable(&c, popup)
            && viewable(&c, dialog)),
        "windows with recycled ids were kept off the screen"
    );
    let report = debug_windows();
    assert!(
        report.contains("stale records (a bug if not none): none"),
        "{report}"
    );
    assert!(
        report.contains(&format!("{popup:#x} nextcloud")),
        "{report}"
    );
    drop(b);
    quit_wm(&c, root, &mut wm);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn a_restart_in_place_keeps_withdrawn_windows_withdrawn_and_tray_popups_shown() {
    let dir = std::env::temp_dir().join(format!("niruwm-restart-tray-{}", std::process::id()));
    let run = dir.join("run");
    std::fs::create_dir_all(&run).unwrap();
    std::fs::set_permissions(&run, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let mut first = plain_wm(
        &dir,
        &[
            ("XDG_RUNTIME_DIR", &run),
            ("NIRUWM_SESSION_RESTART", std::path::Path::new("1")),
        ],
        false,
    );
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait_ready(&c, root, &first);
    let main = qt_window(&c, root, 0, false, 3131, true);
    c.map_window(main).unwrap();
    c.flush().unwrap();
    wait(|| viewable(&c, main));
    // Closed to the tray on the workspace that is shown.
    let closed = qt_window(&c, root, 0, false, 3232, true);
    c.map_window(closed).unwrap();
    c.flush().unwrap();
    wait(|| values(&c, root, "_NET_CLIENT_LIST").contains(&closed));
    withdraw(&c, root, closed);
    wait(|| !viewable(&c, closed));
    // A tray popup that is up when the restart happens.
    let leader = qt_leader(&c, root);
    let popup = qt_window(&c, root, leader, true, 3333, true);
    tray_click(&c, root, 0);
    c.map_window(popup).unwrap();
    c.flush().unwrap();
    wait(|| viewable(&c, popup));
    tray_click(&c, root, 60);

    message(&c, root, root, "_NIRUWM_COMMAND", [22, 77, 0, 0, 0]);
    wait(|| first.0.try_wait().unwrap().is_some());
    let mut second = plain_wm(&dir, &[("XDG_RUNTIME_DIR", &run)], true);
    wait_ready(&c, root, &second);
    wait(|| values(&c, root, "_NET_CLIENT_LIST").contains(&main));
    thread::sleep(Duration::from_millis(500));
    if std::env::var_os("NIRUWM_TEST_LOG").is_some() {
        eprintln!("{}", debug_windows());
    }
    assert!(viewable(&c, main));
    assert!(
        !viewable(&c, closed),
        "a window closed to the tray came back after the restart"
    );
    assert!(
        viewable(&c, popup),
        "a tray popup that was up was taken off the screen by the restart"
    );
    assert!(!asked_to_close(&c, popup));
    // The closed window comes back when its client shows it.
    c.map_window(closed).unwrap();
    c.flush().unwrap();
    assert!(wait_for(Duration::from_millis(1500), || viewable(
        &c, closed
    )));

    for w in [popup, leader, closed, main] {
        c.destroy_window(w).unwrap();
    }
    c.flush().unwrap();
    quit_wm(&c, root, &mut second);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn an_icon_no_tray_takes_is_managed_after_a_moment() {
    let dir = std::env::temp_dir().join(format!("niruwm-icon-grace-{}", std::process::id()));
    let mut wm = plain_wm(&dir, &[], false);
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait_ready(&c, root, &wm);
    let icon = c.generate_id().unwrap();
    c.create_window(
        0,
        icon,
        root,
        0,
        0,
        22,
        22,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new(),
    )
    .unwrap();
    let xembed = atom(&c, "_XEMBED_INFO");
    c.change_property32(PropMode::REPLACE, icon, xembed, xembed, &[0, 1])
        .unwrap();
    c.map_window(icon).unwrap();
    c.flush().unwrap();
    thread::sleep(Duration::from_millis(500));
    assert!(values(&c, root, "_NET_CLIENT_LIST").is_empty());
    assert!(
        wait_for(Duration::from_secs(5), || viewable(&c, icon)),
        "a window that only looked like a tray icon stayed invisible"
    );
    c.destroy_window(icon).unwrap();
    c.flush().unwrap();
    quit_wm(&c, root, &mut wm);
    std::fs::remove_dir_all(dir).unwrap();
}

/// The first value of WM_STATE (1 Normal, 0 Withdrawn), if any.
fn wm_state(c: &RustConnection, w: Window) -> Option<u32> {
    values(c, w, "WM_STATE").first().copied()
}

#[test]
#[ignore = "requires isolated X server"]
fn a_window_closed_to_a_tray_is_gone_from_lists_and_stays_closed_when_the_manager_crashes() {
    let dir = std::env::temp_dir().join(format!("niruwm-tray-ghost-{}", std::process::id()));
    let mut wm = plain_wm(&dir, &[], false);
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait_ready(&c, root, &wm);

    // A window on workspace 2, hidden by the manager: the control case.
    message(&c, root, root, "_NET_CURRENT_DESKTOP", [1, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![1]);
    let other = create(&c, root, b"other\0Other\0");
    wait(|| values(&c, root, "_NET_CLIENT_LIST").contains(&other));
    message(&c, root, root, "_NET_CURRENT_DESKTOP", [0, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![0]);
    wait(|| !viewable(&c, other));

    // A tray program's window, shown and then closed to the tray.
    let drive = create(&c, root, b"niruprodrive\0NIRUPRODRIVE\0");
    wait(|| values(&c, root, "_NET_CLIENT_LIST").contains(&drive));
    assert_eq!(wm_state(&c, drive), Some(1));
    withdraw(&c, root, drive);
    // Gone for everybody outside the manager: no workspace for NIRUBAR to
    // mark as occupied, nothing for a window list to activate.
    wait(|| !values(&c, root, "_NET_CLIENT_LIST").contains(&drive));
    wait(|| wm_state(&c, drive) == Some(0));
    assert!(values(&c, drive, "_NET_WM_DESKTOP").is_empty());
    assert!(values(&c, root, "_NET_CLIENT_LIST").contains(&other));
    // Still known inside: it comes back when its client maps it.
    c.map_window(drive).unwrap();
    c.flush().unwrap();
    wait(|| viewable(&c, drive));
    wait(|| values(&c, root, "_NET_CLIENT_LIST").contains(&drive));
    wait(|| wm_state(&c, drive) == Some(1));
    assert_eq!(values(&c, drive, "_NET_WM_DESKTOP"), vec![0]);
    withdraw(&c, root, drive);
    wait(|| wm_state(&c, drive) == Some(0));

    // The manager crashes. The server maps every window of its save-set
    // again: the hidden one comes back (a new manager adopts it on its
    // workspace), the one closed to the tray must not. Before 0.37.19 it
    // came up as an empty window its program did not know was shown.
    let _ = wm.0.kill();
    let _ = wm.0.wait();
    wait(|| viewable(&c, other));
    thread::sleep(Duration::from_millis(300));
    assert!(
        !viewable(&c, drive),
        "a window closed to the tray came back when the manager crashed"
    );

    for w in [drive, other] {
        c.destroy_window(w).unwrap();
    }
    c.flush().unwrap();
    forget_tray_click(&c, root);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn a_window_shown_again_from_the_tray_opens_where_the_user_is() {
    let dir = std::env::temp_dir().join(format!("niruwm-tray-here-{}", std::process::id()));
    let mut wm = plain_wm(&dir, &[], false);
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait_ready(&c, root, &wm);

    // A Qt tray popup and a main window, both closed on workspace 1.
    let leader = qt_leader(&c, root);
    let popup = qt_window(&c, root, leader, true, 4242, true);
    let main = qt_window(&c, root, 0, false, 4242, true);
    tray_click(&c, root, 0);
    for w in [popup, main] {
        c.map_window(w).unwrap();
        c.flush().unwrap();
        wait(|| viewable(&c, w));
        withdraw(&c, root, w);
        wait(|| !viewable(&c, w));
    }

    // The user goes to workspace 3 and clicks the tray icon at once (the
    // popup is still recorded on workspace 1). Qt maps the same windows
    // again and asks for the focus.
    message(&c, root, root, "_NET_CURRENT_DESKTOP", [2, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![2]);
    for w in [popup, main] {
        tray_click(&c, root, 0);
        c.map_window(w).unwrap();
        c.flush().unwrap();
        message(&c, root, w, "_NET_ACTIVE_WINDOW", [2, 0, 0, 0, 0]);
        assert!(
            wait_for(Duration::from_millis(1500), || viewable(&c, w)),
            "a window shown again from the tray stayed on the workspace it was closed on"
        );
        wait(|| values(&c, w, "_NET_WM_DESKTOP") == vec![2]);
        wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![w]);
        assert_eq!(
            values(&c, root, "_NET_CURRENT_DESKTOP"),
            vec![2],
            "showing a window from the tray switched the workspace"
        );
        withdraw(&c, root, w);
        wait(|| !viewable(&c, w));
    }

    // Activating a window its client withdrew does nothing: it used to
    // switch the screen to the workspace the window was closed on.
    message(&c, root, root, "_NET_CURRENT_DESKTOP", [0, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![0]);
    message(&c, root, main, "_NET_ACTIVE_WINDOW", [2, 0, 0, 0, 0]);
    thread::sleep(Duration::from_millis(300));
    assert_eq!(values(&c, root, "_NET_CURRENT_DESKTOP"), vec![0]);
    assert!(!viewable(&c, main));

    for w in [main, popup, leader] {
        c.destroy_window(w).unwrap();
    }
    c.flush().unwrap();
    quit_wm(&c, root, &mut wm);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn a_click_on_the_empty_desktop_closes_a_focused_tray_popup() {
    let dir = std::env::temp_dir().join(format!("niruwm-tray-desktop-{}", std::process::id()));
    let mut wm = plain_wm(&dir, &[], false);
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait_ready(&c, root, &wm);
    let leader = qt_leader(&c, root);
    let popup = qt_window(&c, root, leader, true, 4242, true);
    tray_click(&c, root, 0);
    c.map_window(popup).unwrap();
    c.flush().unwrap();
    wait(|| viewable(&c, popup));
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![popup]);
    asked_to_close(&c, popup);

    // A click on the desktop, outside every window: no window takes the
    // focus, so only the manager can tell the popup it was left.
    let click = ButtonPressEvent {
        response_type: BUTTON_PRESS_EVENT,
        detail: 1,
        sequence: 0,
        time: x11rb::CURRENT_TIME,
        root,
        event: root,
        child: x11rb::NONE,
        root_x: 900,
        root_y: 700,
        event_x: 900,
        event_y: 700,
        state: KeyButMask::default(),
        same_screen: true,
    };
    c.send_event(false, root, EventMask::BUTTON_PRESS, click)
        .unwrap();
    c.flush().unwrap();
    assert!(
        wait_for(Duration::from_secs(2), || asked_to_close(&c, popup)),
        "a click on the desktop left the tray popup up"
    );

    for w in [popup, leader] {
        c.destroy_window(w).unwrap();
    }
    c.flush().unwrap();
    quit_wm(&c, root, &mut wm);
    std::fs::remove_dir_all(dir).unwrap();
}

/// One top-level window built the way REAPER (SWELL on GDK) builds its
/// windows on Linux, as read from a real REAPER 7 with xprop: WM_CLASS
/// "REAPER", type NORMAL, a client leader, WM_TAKE_FOCUS, and for every FX,
/// plugin, mixer or dialog window WM_TRANSIENT_FOR the main window and
/// SKIP_TASKBAR. An FX window says nothing about its position in
/// WM_NORMAL_HINTS (or PPosition 0,0) but is created where REAPER remembers
/// it. A plugin editor is a child window inside (here at 0,28 under REAPER's
/// own strip). Returns the window and its embedded child.
#[allow(clippy::too_many_arguments)]
fn daw_window(
    c: &RustConnection,
    root: Window,
    class: &[u8],
    parent: Window,
    (x, y, w, h): (i16, i16, u16, u16),
    pposition: bool,
    editor: bool,
    kind: &str,
) -> (Window, Window) {
    daw_window_with(
        c,
        root,
        class,
        parent,
        (x, y, w, h),
        pposition,
        editor,
        kind,
        &[],
    )
}

/// `daw_window` with more `_NET_WM_STATE` atoms (REAPER's modal message
/// boxes carry `_NET_WM_STATE_MODAL` and `_NET_WM_STATE_ABOVE`).
#[allow(clippy::too_many_arguments)]
fn daw_window_with(
    c: &RustConnection,
    root: Window,
    class: &[u8],
    parent: Window,
    (x, y, w, h): (i16, i16, u16, u16),
    pposition: bool,
    editor: bool,
    kind: &str,
    states: &[&str],
) -> (Window, Window) {
    let win = c.generate_id().unwrap();
    c.create_window(
        0,
        win,
        root,
        x,
        y,
        w,
        h,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new().background_pixel(0x202020),
    )
    .unwrap();
    c.change_property8(
        PropMode::REPLACE,
        win,
        AtomEnum::WM_CLASS,
        AtomEnum::STRING,
        class,
    )
    .unwrap();
    c.change_property32(
        PropMode::REPLACE,
        win,
        atom(c, "_NET_WM_WINDOW_TYPE"),
        AtomEnum::ATOM,
        &[atom(c, kind)],
    )
    .unwrap();
    c.change_property32(
        PropMode::REPLACE,
        win,
        atom(c, "WM_PROTOCOLS"),
        AtomEnum::ATOM,
        &[atom(c, "WM_DELETE_WINDOW"), atom(c, "WM_TAKE_FOCUS")],
    )
    .unwrap();
    // WM_NORMAL_HINTS: PPosition (4) when asked for, PSize (8).
    let flags = if pposition { 4 | 8 } else { 8 };
    let mut hints = [0u32; 18];
    hints[0] = flags;
    hints[3] = u32::from(w);
    hints[4] = u32::from(h);
    c.change_property32(
        PropMode::REPLACE,
        win,
        AtomEnum::WM_NORMAL_HINTS,
        AtomEnum::WM_SIZE_HINTS,
        &hints,
    )
    .unwrap();
    if parent != 0 {
        c.change_property32(
            PropMode::REPLACE,
            win,
            AtomEnum::WM_TRANSIENT_FOR,
            AtomEnum::WINDOW,
            &[parent],
        )
        .unwrap();
        let mut state = vec![atom(c, "_NET_WM_STATE_SKIP_TASKBAR")];
        state.extend(states.iter().map(|name| atom(c, name)));
        c.change_property32(
            PropMode::REPLACE,
            win,
            atom(c, "_NET_WM_STATE"),
            AtomEnum::ATOM,
            &state,
        )
        .unwrap();
    }
    let child = c.generate_id().unwrap();
    if editor {
        c.create_window(
            0,
            child,
            win,
            0,
            28,
            w,
            h.saturating_sub(28).max(1),
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new()
                .background_pixel(0x406080)
                .event_mask(EventMask::KEY_PRESS | EventMask::ENTER_WINDOW),
        )
        .unwrap();
        c.map_window(child).unwrap();
    }
    c.map_window(win).unwrap();
    c.flush().unwrap();
    (win, if editor { child } else { 0 })
}

fn input_focus(c: &RustConnection) -> Window {
    c.get_input_focus().unwrap().reply().unwrap().focus
}

#[test]
#[ignore = "requires isolated X server"]
fn reaper_and_its_plugin_windows_float_in_place_stay_opaque_and_keep_the_keyboard() {
    let dir = std::env::temp_dir().join(format!("niruwm-daw-{}", std::process::id()));
    let mut wm = scratch_wm(&dir, "");
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait_ready(&c, root, &wm);
    let opaque = vec![u32::MAX];
    // Focus follows the mouse: the pointer rests where the main window's
    // tile will be, away from every dialog and plugin window.
    warp(&c, root, 1270, 790);

    // Ordinary programs first: a terminal and its dialog.
    let term = create(&c, root, b"xterm\0XTerm\0");
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![term]);
    let term_dialog = create_dialog(&c, root, b"xterm\0XTerm\0", term, false);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![term_dialog]);
    // A dialog that says where it goes keeps that place, even at 0,0.
    let (placed, _) = daw_window(
        &c,
        root,
        b"xterm\0XTerm\0",
        term,
        (0, 0, 220, 100),
        true,
        false,
        "_NET_WM_WINDOW_TYPE_DIALOG",
    );
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![placed]);

    // REAPER: the main window, then three FX windows where REAPER put them.
    let (main, _) = daw_window(
        &c,
        root,
        b"REAPER\0REAPER\0",
        0,
        (0, 0, 900, 600),
        true,
        false,
        "_NET_WM_WINDOW_TYPE_NORMAL",
    );
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![main]);
    let mut fx = Vec::new();
    for (i, pos) in [(232i16, 88i16), (264, 120), (296, 152)]
        .into_iter()
        .enumerate()
    {
        let (w, child) = daw_window(
            &c,
            root,
            b"REAPER\0REAPER\0",
            main,
            (pos.0, pos.1, 420, 300),
            i == 0,
            true,
            "_NET_WM_WINDOW_TYPE_NORMAL",
        );
        // Opening a plugin window gives it the focus.
        wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![w]);
        fx.push((w, child, pos));
    }
    thread::sleep(Duration::from_millis(150));

    // The main window tiles (beside the terminal); the FX windows float
    // exactly where REAPER put them, above the main window, newest on top.
    let mg = geometry(&c, main);
    assert_ne!(
        (mg.2, mg.3),
        (900, 600),
        "the main window did not tile: {mg:?}"
    );
    for (w, _, pos) in &fx {
        let g = geometry(&c, *w);
        assert_eq!(
            (g.0, g.1, g.2, g.3),
            (pos.0, pos.1, 420, 300),
            "FX window moved"
        );
        assert!(above(&c, root, *w, main));
    }
    assert!(above(&c, root, fx[2].0, fx[1].0) && above(&c, root, fx[1].0, fx[0].0));

    // Opaque and marked, every REAPER window; nothing else.
    for w in [main, fx[0].0, fx[1].0, fx[2].0] {
        assert_eq!(values(&c, w, "_NET_WM_WINDOW_OPACITY"), opaque);
        assert_eq!(values(&c, w, "_NIRUWM_DAW"), vec![1]);
    }
    for w in [term, term_dialog, placed] {
        assert!(values(&c, w, "_NET_WM_WINDOW_OPACITY").is_empty());
        assert!(values(&c, w, "_NIRUWM_DAW").is_empty());
    }
    // The ordinary windows are where they were before this change.
    assert_eq!(geometry(&c, term_dialog).0, 40);
    assert_eq!(geometry(&c, term_dialog).1, 40);
    assert_eq!((geometry(&c, placed).0, geometry(&c, placed).1), (0, 0));

    // Keyboard: the plugin editor takes the keys into its own child window
    // (a text field). The pointer moving from the editor onto REAPER's strip
    // above it, in the same top-level window, must leave them there.
    let (top, editor, pos) = fx[2];
    warp(&c, root, pos.0 + 200, pos.1 + 150);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![top]);
    c.set_input_focus(InputFocus::PARENT, editor, x11rb::CURRENT_TIME)
        .unwrap();
    c.flush().unwrap();
    wait(|| input_focus(&c) == editor);
    for _ in 0..3 {
        warp(&c, root, pos.0 + 200, pos.1 + 10);
        thread::sleep(Duration::from_millis(60));
        warp(&c, root, pos.0 + 200, pos.1 + 150);
        thread::sleep(Duration::from_millis(60));
    }
    thread::sleep(Duration::from_millis(150));
    assert_eq!(
        input_focus(&c),
        editor,
        "the window manager took the keys from the plugin"
    );

    // The pointer brings the first FX window to the front (its uncovered
    // corner); crossing REAPER's main window and opening a dialog must not
    // shuffle the plugin windows back into the order they were opened in.
    let (first, _, p0) = fx[0];
    warp(&c, root, p0.0 + 10, p0.1 + 10);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![first]);
    wait(|| above(&c, root, first, fx[2].0));
    let spot = (mg.0 + mg.2 as i16 - 20, mg.1 + mg.3 as i16 - 20);
    warp(&c, root, spot.0, spot.1);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![main]);
    thread::sleep(Duration::from_millis(100));
    assert!(
        above(&c, root, first, fx[2].0) && above(&c, root, first, fx[1].0),
        "focusing the main window restacked the plugin windows"
    );
    for (w, ..) in &fx {
        assert!(above(&c, root, *w, main));
    }

    // A message box that leaves its place to the window manager (0,0, no
    // position hint: "Error opening devices") opens centred over the main
    // window, focused; closing it gives the focus back to the main window.
    let (message_box, _) = daw_window(
        &c,
        root,
        b"REAPER\0REAPER\0",
        main,
        (0, 0, 300, 120),
        false,
        false,
        "_NET_WM_WINDOW_TYPE_NORMAL",
    );
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![message_box]);
    let bg = geometry(&c, message_box);
    let mg = geometry(&c, main);
    let centre =
        |g: (i16, i16, u16, u16)| (g.0 as i32 + g.2 as i32 / 2, g.1 as i32 + g.3 as i32 / 2);
    let (bx, by) = centre(bg);
    let (mx, my) = centre(mg);
    assert!(
        (bx - mx).abs() <= 4 && (by - my).abs() <= 4,
        "box {bg:?} over {mg:?}"
    );
    assert!(above(&c, root, message_box, first));
    assert!(
        above(&c, root, first, fx[2].0),
        "a new dialog restacked the plugin windows"
    );

    // A modal message box beside it ("ReaScript Error": MODAL and ABOVE),
    // overlapping it. REAPER hands the keyboard straight back to the modal
    // one; focusing the other one under the pointer raised it over the modal
    // one, and the two took the focus from each other in a loop. The modal
    // box blocks the other windows of its parent: the pointer over any of
    // them focuses the modal box and raises nothing over it.
    let (modal, _) = daw_window_with(
        &c,
        root,
        b"REAPER\0REAPER\0",
        main,
        (bg.0 + 150, bg.1 + 60, 340, 220),
        true,
        false,
        "_NET_WM_WINDOW_TYPE_NORMAL",
        &["_NET_WM_STATE_MODAL", "_NET_WM_STATE_ABOVE"],
    );
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![modal]);
    for _ in 0..4 {
        // Over the uncovered part of the other box, over both, over the
        // main window only.
        for (x, y) in [(bg.0 + 30, bg.1 + 30), (bg.0 + 200, bg.1 + 90), spot] {
            warp(&c, root, x, y);
            thread::sleep(Duration::from_millis(40));
            assert_eq!(
                values(&c, root, "_NET_ACTIVE_WINDOW"),
                vec![modal],
                "the focus left the modal message box"
            );
            assert!(
                above(&c, root, modal, message_box),
                "raised over the modal box"
            );
        }
    }
    assert!(above(&c, root, modal, message_box));
    c.destroy_window(modal).unwrap();
    c.flush().unwrap();
    c.destroy_window(message_box).unwrap();
    c.flush().unwrap();
    warp(&c, root, spot.0, spot.1);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![main]);

    // They follow REAPER to another workspace and back.
    message(&c, root, main, "_NET_WM_DESKTOP", [1, 0, 0, 0, 0]);
    wait(|| !viewable(&c, main));
    for (w, ..) in &fx {
        wait(|| values(&c, *w, "_NET_WM_DESKTOP") == vec![1] && !viewable(&c, *w));
    }
    assert!(viewable(&c, term), "the terminal went along");
    message(&c, root, root, "_NET_CURRENT_DESKTOP", [1, 0, 0, 0, 0]);
    wait(|| viewable(&c, main));
    for (w, ..) in &fx {
        wait(|| viewable(&c, *w));
        assert!(above(&c, root, *w, main));
    }
    message(&c, root, main, "_NET_WM_DESKTOP", [0, 0, 0, 0, 0]);
    message(&c, root, root, "_NET_CURRENT_DESKTOP", [0, 0, 0, 0, 0]);
    wait(|| viewable(&c, main) && viewable(&c, term));

    // Fullscreen REAPER keeps its plugin windows above it.
    let full = atom(&c, "_NET_WM_STATE_FULLSCREEN");
    message(&c, root, main, "_NET_WM_STATE", [1, full, 0, 0, 0]);
    let screen = c.setup().roots[s].width_in_pixels;
    wait(|| geometry(&c, main).2 == screen);
    thread::sleep(Duration::from_millis(100));
    for (w, ..) in &fx {
        assert!(
            viewable(&c, *w) && above(&c, root, *w, main),
            "a plugin window went under"
        );
    }
    message(&c, root, main, "_NET_WM_STATE", [0, full, 0, 0, 0]);
    wait(|| geometry(&c, main).2 != screen);

    for w in [fx[0].0, fx[1].0, fx[2].0, main, placed, term_dialog, term] {
        c.destroy_window(w).unwrap();
    }
    c.flush().unwrap();
    quit_wm(&c, root, &mut wm);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn plugin_windows_of_a_fullscreen_daw_stay_shown_in_the_scroll_layout() {
    let dir = std::env::temp_dir().join(format!("niruwm-daw-scroll-{}", std::process::id()));
    let mut wm = scratch_wm(&dir, "[monitors]\nlayouts = [\"scroll\"]\n");
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait_ready(&c, root, &wm);
    let other = create(&c, root, b"xterm\0XTerm\0");
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![other]);
    let (main, _) = daw_window(
        &c,
        root,
        b"REAPER\0REAPER\0",
        0,
        (0, 0, 900, 600),
        true,
        false,
        "_NET_WM_WINDOW_TYPE_NORMAL",
    );
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![main]);
    let (plugin, _) = daw_window(
        &c,
        root,
        b"REAPER\0REAPER\0",
        main,
        (300, 200, 400, 300),
        false,
        true,
        "_NET_WM_WINDOW_TYPE_NORMAL",
    );
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![plugin]);
    let full = atom(&c, "_NET_WM_STATE_FULLSCREEN");
    message(&c, root, main, "_NET_WM_STATE", [1, full, 0, 0, 0]);
    let screen = c.setup().roots[s].width_in_pixels;
    wait(|| geometry(&c, main).2 == screen);
    // Another window's tile is hidden behind the fullscreen window as
    // before; the plugin window of the fullscreen one stays.
    wait(|| !viewable(&c, other));
    thread::sleep(Duration::from_millis(100));
    assert!(viewable(&c, plugin), "the plugin window was hidden");
    assert!(above(&c, root, plugin, main));
    for w in [plugin, main, other] {
        c.destroy_window(w).unwrap();
    }
    c.flush().unwrap();
    quit_wm(&c, root, &mut wm);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Send a handoff request (`_NIRUWM_COMMAND` 25 or 26) the way `nirulink`
/// does and return the answer from the caller's window.
fn handoff_request(
    c: &RustConnection,
    root: Window,
    command: u32,
    request: Option<&str>,
    result: &str,
) -> String {
    let win = c.generate_id().unwrap();
    c.create_window(
        0,
        win,
        root,
        -1,
        -1,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        0,
        &CreateWindowAux::new(),
    )
    .unwrap();
    if let Some(text) = request {
        c.change_property8(
            PropMode::REPLACE,
            win,
            atom(c, "_NIRUWM_PLACE"),
            atom(c, "UTF8_STRING"),
            text.as_bytes(),
        )
        .unwrap();
    }
    message(c, root, root, "_NIRUWM_COMMAND", [command, win, 0, 0, 0]);
    let mut answer = String::new();
    wait(|| {
        let reply = c
            .get_property(false, win, atom(c, result), AtomEnum::ANY, 0, 1 << 20)
            .unwrap()
            .reply()
            .unwrap();
        answer = String::from_utf8_lossy(&reply.value).to_string();
        reply.type_ != 0
    });
    c.destroy_window(win).unwrap();
    c.flush().unwrap();
    answer
}

#[test]
#[ignore = "requires isolated X server and xterm"]
fn session_dump_and_handoff_placements_put_windows_back() {
    let dir = std::env::temp_dir().join(format!("niruwm-handoff-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        "theme = \"niru-noir\"\n[bar]\nenabled = false\n[wallpaper]\nenabled = false\n",
    )
    .unwrap();
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    let mut wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("PATH", "/usr/bin:/bin")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    // The check window of a previous test's manager may linger on the root
    // of a server that is not reset, and windows may go while we look:
    // read without failing on a window that is gone.
    let read = |w: Window, name: &str| -> Option<x11rb::protocol::xproto::GetPropertyReply> {
        c.get_property(false, w, atom(&c, name), AtomEnum::ANY, 0, 1024)
            .ok()?
            .reply()
            .ok()
    };
    wait(|| {
        values(&c, root, "_NET_SUPPORTING_WM_CHECK")
            .first()
            .and_then(|check| read(*check, "_NIRUWM_HANDOFF_CONTROL"))
            .and_then(|r| r.value32().and_then(|mut v| v.next()))
            == Some(1)
    });
    let by_instance = |name: &str| -> Option<Window> {
        values(&c, root, "_NET_CLIENT_LIST")
            .into_iter()
            .find(|w| read(*w, "WM_CLASS").is_some_and(|r| r.value.starts_with(name.as_bytes())))
    };
    let xterm = |name: &str| {
        Command::new("xterm")
            .args(["-name", name, "-e", "sleep", "60"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    };
    let outer = |w: Window| {
        let g = c.get_geometry(w).unwrap().reply().unwrap();
        let b = 2 * g.border_width;
        (g.x, g.y, g.width + b, g.height + b)
    };

    // Register, then start: the windows open where the placements say.
    let first = r#"{"v":1,"placements":[
        {"instance":"hoA","tag":2,"floating":true,"geometry":{"x":100,"y":120,"w":400,"h":300}},
        {"instance":"hoB","tag":4,"focused":true,"unknown":"ignored"}
    ],"view":[{"monitor":0,"tag":4}]}"#;
    assert_eq!(
        handoff_request(&c, root, 26, Some(first), "_NIRUWM_PLACE_RESULT"),
        "ok 2"
    );
    let mut a = xterm("hoA");
    let mut b = xterm("hoB");
    wait(|| by_instance("hoA").is_some() && by_instance("hoB").is_some());
    let wa = by_instance("hoA").unwrap();
    let wb = by_instance("hoB").unwrap();
    assert_eq!(values(&c, wa, "_NET_WM_DESKTOP"), vec![2]);
    assert_eq!(values(&c, wb, "_NET_WM_DESKTOP"), vec![4]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![4]);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![wb]);

    // The dump describes both windows as they are.
    let dump: serde_json::Value =
        serde_json::from_str(&handoff_request(&c, root, 25, None, "_NIRUWM_SESSION_DUMP")).unwrap();
    assert_eq!(dump["v"], 1);
    assert_eq!(dump["monitors"][0]["active_tag"], 4);
    assert_eq!(dump["monitors"][0]["tags"][0]["layout"], "tile");
    let windows = dump["windows"].as_array().unwrap().clone();
    assert_eq!(windows.len(), 2, "{dump}");
    let find = |name: &str| {
        windows
            .iter()
            .find(|w| w["instance"] == name)
            .cloned()
            .unwrap()
    };
    let da = find("hoA");
    let db = find("hoB");
    assert_eq!(da["class"], "XTerm");
    assert_eq!(da["tag"], 2);
    assert_eq!(da["floating"], true);
    assert_eq!(
        da["geometry"],
        serde_json::json!({"x":100,"y":120,"w":400,"h":300})
    );
    assert_eq!(db["tag"], 4);
    assert_eq!(db["floating"], false);
    assert_eq!(db["focused"], true);
    assert_eq!(da["command"][0], "xterm");
    assert!(da["title"].is_string());

    // Close both, look elsewhere, and rebuild them from the dump.
    let _ = a.kill();
    let _ = b.kill();
    let _ = a.wait();
    let _ = b.wait();
    wait(|| values(&c, root, "_NET_CLIENT_LIST").is_empty());
    message(&c, root, root, "_NIRUWM_COMMAND", [13, 0, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![0]);
    let placements: Vec<serde_json::Value> = windows
        .iter()
        .map(|w| {
            serde_json::json!({
                "class": w["class"], "instance": w["instance"], "monitor": w["monitor"],
                "tag": w["tag"], "floating": w["floating"], "fullscreen": w["fullscreen"],
                "geometry": w["geometry"], "focused": w["focused"],
            })
        })
        .collect();
    let request = serde_json::json!({
        "v": 1,
        "placements": placements,
        "view": [{"monitor": 0, "tag": dump["monitors"][0]["active_tag"]}],
    });
    assert_eq!(
        handoff_request(
            &c,
            root,
            26,
            Some(&request.to_string()),
            "_NIRUWM_PLACE_RESULT"
        ),
        "ok 2"
    );
    let mut relaunched: Vec<_> = windows
        .iter()
        .map(|w| {
            let argv: Vec<String> = w["command"]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| a.as_str().unwrap().to_string())
                .collect();
            Command::new(&argv[0])
                .args(&argv[1..])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    wait(|| by_instance("hoA").is_some() && by_instance("hoB").is_some());
    let wa = by_instance("hoA").unwrap();
    let wb = by_instance("hoB").unwrap();
    assert_eq!(values(&c, wa, "_NET_WM_DESKTOP"), vec![2]);
    assert_eq!(values(&c, wb, "_NET_WM_DESKTOP"), vec![4]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![4]);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![wb]);
    // The floating window is where it was once its workspace is shown.
    message(&c, root, root, "_NIRUWM_COMMAND", [13, 2, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![2]);
    wait(|| outer(wa) == (100, 120, 400, 300));
    message(&c, root, root, "_NIRUWM_COMMAND", [13, 4, 0, 0, 0]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![4]);

    // With nothing pending, a new window opens on the current workspace as
    // always: the placements were used up.
    let mut plain = xterm("hoA");
    wait(|| values(&c, root, "_NET_CLIENT_LIST").len() == 3);
    let newest = *values(&c, root, "_NET_CLIENT_LIST").last().unwrap();
    assert_eq!(values(&c, newest, "_NET_WM_DESKTOP"), vec![4]);

    // A broken request is answered, not fatal.
    assert!(
        handoff_request(&c, root, 26, Some("nope"), "_NIRUWM_PLACE_RESULT").starts_with("error: ")
    );

    for child in relaunched.iter_mut().chain(std::iter::once(&mut plain)) {
        let _ = child.kill();
        let _ = child.wait();
    }
    quit_wm(&c, root, &mut wm);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn a_killed_lockers_ready_marker_is_cleared() {
    let dir = std::env::temp_dir().join(format!("niruwm-lock-marker-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let _wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("PATH", "/nonexistent")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait(|| !values(&c, root, "_NET_NUMBER_OF_DESKTOPS").is_empty());
    let ready = atom(&c, "_NIRU_LOCK_READY");

    // A stand-in NIRULOCK on its own connection: an override-redirect child
    // of the root, mapped, then named by the marker, as NIRULOCK does.
    let locker = |c: &RustConnection| {
        let w = c.generate_id().unwrap();
        c.create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            w,
            root,
            0,
            0,
            64,
            64,
            0,
            WindowClass::INPUT_OUTPUT,
            x11rb::COPY_FROM_PARENT,
            &CreateWindowAux::new().override_redirect(1),
        )
        .unwrap();
        c.map_window(w).unwrap();
        c.change_property32(PropMode::REPLACE, root, ready, AtomEnum::WINDOW, &[w])
            .unwrap();
        c.sync().unwrap();
        w
    };

    // An unrelated window going away leaves a live lock's marker alone.
    let (lc, _) = x11rb::connect(None).unwrap();
    let lock = locker(&lc);
    let (other, _) = x11rb::connect(None).unwrap();
    let w = other.generate_id().unwrap();
    other
        .create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            w,
            root,
            0,
            0,
            8,
            8,
            0,
            WindowClass::INPUT_OUTPUT,
            x11rb::COPY_FROM_PARENT,
            &CreateWindowAux::new().override_redirect(1),
        )
        .unwrap();
    other.sync().unwrap();
    drop(other);
    thread::sleep(Duration::from_millis(200));
    assert_eq!(values(&c, root, "_NIRU_LOCK_READY"), vec![lock]);

    // The locker dies (its connection closes, as with SIGKILL): the X
    // server destroys the window but not the root property. The manager
    // removes the stale marker within 100 ms.
    drop(lc);
    let end = Instant::now() + Duration::from_millis(100);
    while !values(&c, root, "_NIRU_LOCK_READY").is_empty() {
        assert!(
            Instant::now() < end,
            "the marker still names the destroyed lock window after 100 ms"
        );
        thread::sleep(Duration::from_millis(5));
    }

    // A new lock is published and kept as before.
    let (lc2, _) = x11rb::connect(None).unwrap();
    let lock2 = locker(&lc2);
    thread::sleep(Duration::from_millis(200));
    assert_eq!(values(&c, root, "_NIRU_LOCK_READY"), vec![lock2]);
    drop(lc2);
    wait(|| values(&c, root, "_NIRU_LOCK_READY").is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

// ── NIRUWM 0.41: directions, back-and-forth, marks, modes, subscribe ────────

/// A NIRUWM on two emulated screens, LEFT and RIGHT, each half the root.
fn two_screen_wm(dir: &std::path::Path, extra: &str) -> (Process, u16, u16) {
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        format!("[bar]\nenabled = false\n[wallpaper]\nenabled = false\n{extra}"),
    )
    .unwrap();
    let (c, s) = x11rb::connect(None).unwrap();
    let w = c.setup().roots[s].width_in_pixels;
    let h = c.setup().roots[s].height_in_pixels;
    let left = w / 2;
    let screens = dir.join("screens.txt");
    std::fs::write(
        &screens,
        format!("LEFT {left}x{h}+0+0\nRIGHT {}x{h}+{left}+0\n", w - left),
    )
    .unwrap();
    let wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", dir)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("NIRU_RANDR_EMU", &screens)
            .env("PATH", "/nonexistent")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let root = c.setup().roots[s].root;
    wait(|| {
        let m = text(&c, root, "_NIRUWM_MONITORS");
        m.contains("LEFT") && m.contains("RIGHT")
    });
    (wm, left, h)
}

/// `niructl ARGS` against the test's configuration: (success, stdout).
fn niructl(dir: &std::path::Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_niructl"))
        .args(args)
        .env("XDG_CONFIG_HOME", dir)
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("PATH", "/nonexistent")
        .stderr(Stdio::null())
        .output()
        .unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).trim().to_string(),
    )
}

fn active(c: &RustConnection, root: Window) -> Option<Window> {
    values(c, root, "_NET_ACTIVE_WINDOW").first().copied()
}

fn activate(c: &RustConnection, root: Window, w: Window) {
    message(c, root, w, "_NET_ACTIVE_WINDOW", [2, 0, 0, 0, 0]);
    wait(|| active(c, root) == Some(w));
}

fn xdotool(args: &[&str]) {
    assert!(Command::new("xdotool")
        .args(args)
        .status()
        .unwrap()
        .success());
}

#[test]
#[ignore = "requires isolated X server"]
fn directional_focus_and_swap_follow_the_layout_and_cross_screens() {
    let dir = std::env::temp_dir().join(format!("niruwm-direction-{}", std::process::id()));
    let (mut wm, left_w, h) = two_screen_wm(&dir, "");
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    // The pointer rests on the left screen's top edge, so new windows open
    // there and pointer crossings never decide the focus below.
    warp(&c, root, 5, 2);
    let ctl = |args: &[&str]| assert!(niructl(&dir, args).0, "niructl {args:?} failed");
    let mut windows = Vec::new();
    for _ in 0..3 {
        let w = create(&c, root, b"dir\0Dir\0");
        wait(|| values(&c, root, "_NET_CLIENT_LIST").contains(&w));
        windows.push(w);
    }
    wait(|| windows.iter().all(|w| geometry(&c, *w).2 > 10));
    thread::sleep(Duration::from_millis(150));
    // Tile: the master is the one on the left, the stack on the right.
    let by_geometry = |c: &RustConnection| {
        let mut list: Vec<(Window, (i16, i16, u16, u16))> =
            windows.iter().map(|w| (*w, geometry(c, *w))).collect();
        list.sort_by_key(|(_, g)| (g.0, g.1));
        list
    };
    let tiles = by_geometry(&c);
    let (master, top, bottom) = (tiles[0].0, tiles[1].0, tiles[2].0);
    assert!(tiles[1].1 .0 > tiles[0].1 .0 && tiles[1].1 .1 < tiles[2].1 .1);
    activate(&c, root, master);
    ctl(&["focus", "right"]);
    wait(|| matches!(active(&c, root), Some(w) if w == top || w == bottom));
    activate(&c, root, top);
    ctl(&["focus", "down"]);
    wait(|| active(&c, root) == Some(bottom));
    ctl(&["focus", "up"]);
    wait(|| active(&c, root) == Some(top));
    ctl(&["focus", "left"]);
    wait(|| active(&c, root) == Some(master));
    // Nothing above the master and no screen there: the focus stays.
    ctl(&["focus", "up"]);
    thread::sleep(Duration::from_millis(100));
    assert_eq!(active(&c, root), Some(master));

    // A window on the right screen.
    ctl(&["do", "focusmon", "1"]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![10]);
    warp(&c, root, (left_w + 5) as i16, 2);
    let far = create(&c, root, b"far\0Far\0");
    wait(|| values(&c, far, "_NET_WM_DESKTOP") == vec![10]);
    warp(&c, root, 5, 2);
    activate(&c, root, bottom);
    // From the stack (the right edge of LEFT) right is the other screen.
    ctl(&["focus", "right"]);
    wait(|| active(&c, root) == Some(far));
    assert_eq!(values(&c, root, "_NET_CURRENT_DESKTOP"), vec![10]);
    // And back: the stack window nearest the edge it comes in at.
    ctl(&["focus", "left"]);
    wait(|| matches!(active(&c, root), Some(w) if w == top || w == bottom));
    assert_eq!(values(&c, root, "_NET_CURRENT_DESKTOP"), vec![0]);

    // Swap: the master trades places with the stack window to its right
    // and keeps the focus.
    activate(&c, root, master);
    let master_rect = geometry(&c, master);
    ctl(&["swap", "right"]);
    wait(|| geometry(&c, master).0 > master_rect.0);
    assert_eq!(active(&c, root), Some(master));
    // At the right edge the window moves to the right screen, first tile.
    ctl(&["swap", "right"]);
    wait(|| values(&c, master, "_NET_WM_DESKTOP") == vec![10]);
    assert_eq!(active(&c, root), Some(master));
    assert_eq!(values(&c, root, "_NET_CURRENT_DESKTOP"), vec![10]);
    wait(|| geometry(&c, master).0 < geometry(&c, far).0);

    // Monocle goes by the stack order, then to the next screen.
    ctl(&["layout", "monocle"]);
    ctl(&["focus", "right"]);
    wait(|| active(&c, root) == Some(far));
    ctl(&["focus", "left"]);
    wait(|| active(&c, root) == Some(master));
    ctl(&["focus", "left"]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![0]);

    // Floating: two floating windows trade positions; sizes stay.
    let (a, b) = (top, bottom);
    for w in [a, b] {
        activate(&c, root, w);
        ctl(&["do", "toggle_float"]);
    }
    c.configure_window(
        a,
        &ConfigureWindowAux::new()
            .x(20)
            .y(100)
            .width(200)
            .height(150),
    )
    .unwrap();
    c.configure_window(
        b,
        &ConfigureWindowAux::new()
            .x(300)
            .y(120)
            .width(180)
            .height(120),
    )
    .unwrap();
    c.flush().unwrap();
    wait(|| geometry(&c, a).0 == 20 && geometry(&c, b).0 == 300);
    activate(&c, root, a);
    ctl(&["focus", "right"]);
    wait(|| active(&c, root) == Some(b));
    ctl(&["swap", "left"]);
    wait(|| geometry(&c, b).0 == 20 && geometry(&c, a).0 == 300);
    assert_eq!((geometry(&c, b).2, geometry(&c, a).2), (180, 200));
    assert_eq!(active(&c, root), Some(b));
    // A resize grows the floating window.
    ctl(&["resize", "right"]);
    wait(|| geometry(&c, b).2 == 200);
    let _ = h;

    for w in windows.into_iter().chain([far]) {
        c.destroy_window(w).unwrap();
    }
    c.flush().unwrap();
    quit_wm(&c, root, &mut wm);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server and xdotool"]
fn back_and_forth_goes_to_the_previous_workspace_and_is_opt_in_for_the_same_key() {
    let dir = std::env::temp_dir().join(format!("niruwm-back-{}", std::process::id()));
    let (mut wm, left_w, _) = two_screen_wm(&dir, "");
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    let desktop = |c: &RustConnection| values(c, root, "_NET_CURRENT_DESKTOP");
    let ctl = |args: &[&str]| assert!(niructl(&dir, args).0, "niructl {args:?} failed");
    warp(&c, root, 5, 2);
    ctl(&["tag", "1"]);
    ctl(&["tag", "3"]);
    wait(|| desktop(&c) == vec![2]);
    ctl(&["tag", "back"]);
    wait(|| desktop(&c) == vec![0]);
    ctl(&["tag", "back"]);
    wait(|| desktop(&c) == vec![2]);
    // Off by default: the key of the shown workspace stays there.
    ctl(&["tag", "3"]);
    thread::sleep(Duration::from_millis(150));
    assert_eq!(desktop(&c), vec![2]);
    // Across screens: the right screen's workspace 2, then back.
    ctl(&["do", "focusmon", "1"]);
    ctl(&["tag", "2"]);
    wait(|| desktop(&c) == vec![11]);
    ctl(&["do", "tag_back"]);
    wait(|| desktop(&c) == vec![10]);
    ctl(&["do", "tag_back"]);
    wait(|| desktop(&c) == vec![11]);
    ctl(&["do", "focusmon", "-1"]);
    wait(|| desktop(&c) == vec![2]);
    ctl(&["do", "tag_back"]);
    wait(|| desktop(&c) == vec![11]);
    let _ = left_w;

    // `[monitors] back_and_forth = true`: Super+N on the shown workspace
    // goes back, as i3's workspace_auto_back_and_forth.
    std::fs::write(
        dir.join("niruwm/config.toml"),
        "[bar]\nenabled = false\n[wallpaper]\nenabled = false\n[monitors]\nback_and_forth = true\n",
    )
    .unwrap();
    ctl(&["reload"]);
    ctl(&["do", "focusmon", "-1"]);
    wait(|| desktop(&c) == vec![2]);
    ctl(&["tag", "5"]);
    wait(|| desktop(&c) == vec![4]);
    ctl(&["tag", "5"]);
    wait(|| desktop(&c) == vec![2]);
    xdotool(&["key", "--clearmodifiers", "super+3"]);
    wait(|| desktop(&c) == vec![4]);
    quit_wm(&c, root, &mut wm);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server and xdotool"]
fn marks_go_swap_read_a_key_and_survive_a_crash() {
    let dir = std::env::temp_dir().join(format!("niruwm-marks-{}", std::process::id()));
    let mut wm = scratch_wm(&dir, "");
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());
    let ctl = |args: &[&str]| niructl(&dir, args);
    let desktop = |c: &RustConnection| values(c, root, "_NET_CURRENT_DESKTOP");
    warp(&c, root, 5, 2);
    assert!(ctl(&["tag", "1"]).0);
    let a = create(&c, root, b"marka\0MarkA\0");
    wait(|| active(&c, root) == Some(a));
    assert!(ctl(&["mark", "set", "a"]).0);
    assert_eq!(text(&c, a, "_NIRUWM_MARK"), "a");
    assert!(ctl(&["tag", "2"]).0);
    let b = create(&c, root, b"markb\0MarkB\0");
    wait(|| active(&c, root) == Some(b));
    // The mark prompt: Super+Alt+K, then the letter.
    xdotool(&["key", "--clearmodifiers", "super+alt+k"]);
    wait(|| text(&c, root, "_NIRUWM_MODE") == "mark set");
    xdotool(&["key", "b"]);
    wait(|| text(&c, b, "_NIRUWM_MARK") == "b");
    assert_eq!(text(&c, root, "_NIRUWM_MODE"), "");
    // Go to a mark on another workspace.
    assert!(ctl(&["mark", "goto", "a"]).0);
    wait(|| desktop(&c) == vec![0] && active(&c, root) == Some(a));
    // A mark nobody has is an error, not a silent success.
    assert!(!ctl(&["mark", "goto", "z"]).0);
    // Setting a used mark moves it.
    activate(&c, root, a);
    assert!(ctl(&["mark", "set", "b"]).0);
    assert_eq!(text(&c, a, "_NIRUWM_MARK"), "b");
    assert_eq!(text(&c, b, "_NIRUWM_MARK"), "");
    assert!(ctl(&["mark", "set", "c"]).0);
    activate(&c, root, a);
    assert!(ctl(&["do", "goto", "0", "2"]).0);
    wait(|| active(&c, root) == Some(b));
    assert!(ctl(&["mark", "set", "m"]).0);
    // Swap: on workspace 1, fetch the window marked m (on workspace 2).
    assert!(ctl(&["tag", "1"]).0);
    wait(|| active(&c, root) == Some(a));
    assert!(ctl(&["mark", "swap", "m"]).0);
    wait(|| values(&c, b, "_NET_WM_DESKTOP") == vec![0]);
    assert_eq!(values(&c, a, "_NET_WM_DESKTOP"), vec![1]);
    wait(|| active(&c, root) == Some(b));
    let (ok, list) = ctl(&["mark", "list"]);
    assert!(ok);
    assert!(list.contains("c ") && list.contains("m "), "{list}");

    // A crash: the next manager keeps every mark and starts in the
    // normal keys, even though a mode was in effect.
    xdotool(&["key", "--clearmodifiers", "super+alt+r"]);
    wait(|| text(&c, root, "_NIRUWM_MODE") == "resize");
    let _ = wm.0.kill();
    let _ = wm.0.wait();
    std::fs::create_dir_all(dir.join("state")).unwrap();
    let mut wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("NIRUWM_RESTARTED", "1")
            .env("PATH", "/nonexistent")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait(|| text(&c, root, "_NIRUWM_MODE").is_empty());
    wait(|| values(&c, root, "_NET_CLIENT_LIST").len() == 2);
    assert!(ctl(&["mark", "goto", "c"]).0);
    wait(|| active(&c, root) == Some(a));
    assert!(ctl(&["mark", "goto", "m"]).0);
    wait(|| active(&c, root) == Some(b));
    assert_eq!(ctl(&["keymode"]).1, "default");
    c.destroy_window(a).unwrap();
    c.destroy_window(b).unwrap();
    c.flush().unwrap();
    quit_wm(&c, root, &mut wm);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Whether another client can take the keyboard now (nobody holds it).
fn keyboard_free(c: &RustConnection, root: Window) -> bool {
    let status = c
        .grab_keyboard(
            false,
            root,
            x11rb::CURRENT_TIME,
            GrabMode::ASYNC,
            GrabMode::ASYNC,
        )
        .unwrap()
        .reply()
        .unwrap()
        .status;
    c.ungrab_keyboard(x11rb::CURRENT_TIME).unwrap();
    c.flush().unwrap();
    status == GrabStatus::SUCCESS
}

#[test]
#[ignore = "requires isolated X server and xdotool"]
fn binding_modes_and_chords_grab_only_while_they_last() {
    let dir = std::env::temp_dir().join(format!("niruwm-modes-{}", std::process::id()));
    let mut wm = scratch_wm(
        &dir,
        "[[keys]]\nkeys = \"super+x t\"\naction = \"tag 3\"\n\
         [[keys]]\nkeys = \"super+x g g\"\naction = \"tag 4\"\n\
         [[keys]]\nkeys = \"super+alt+w\"\naction = \"mode windows\"\n\
         [[keys]]\nkeys = \"n\"\naction = \"tag_next\"\nmode = \"windows\"\n",
    );
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());
    let desktop = |c: &RustConnection| values(c, root, "_NET_CURRENT_DESKTOP");
    let mode = |c: &RustConnection| text(c, root, "_NIRUWM_MODE");
    let ctl = |args: &[&str]| niructl(&dir, args);
    warp(&c, root, 5, 2);
    assert!(ctl(&["tag", "1"]).0);
    wait(|| desktop(&c) == vec![0]);
    let w = create(&c, root, b"modes\0Modes\0");
    let w2 = create(&c, root, b"modes\0Modes\0");
    wait(|| values(&c, root, "_NET_CLIENT_LIST").len() == 2);
    activate(&c, root, w);
    wait(|| geometry(&c, w).2 > 10 && geometry(&c, w2).2 > 10);

    // A chord: Super+X, then T.
    xdotool(&["key", "--clearmodifiers", "super+x"]);
    wait(|| mode(&c) == "chord");
    xdotool(&["key", "t"]);
    wait(|| desktop(&c) == vec![2]);
    assert_eq!(mode(&c), "");
    assert!(keyboard_free(&c, root));
    // Three keys.
    xdotool(&["key", "--clearmodifiers", "super+x", "g", "g"]);
    wait(|| desktop(&c) == vec![3]);
    // A key that continues no chord ends it, and does nothing.
    xdotool(&["key", "--clearmodifiers", "super+x", "q"]);
    wait(|| mode(&c).is_empty());
    assert_eq!(desktop(&c), vec![3]);
    assert!(keyboard_free(&c, root));
    // The time runs out: the keyboard is free again after two seconds.
    xdotool(&["key", "--clearmodifiers", "super+x"]);
    wait(|| mode(&c) == "chord");
    assert!(!keyboard_free(&c, root), "the chord holds the keyboard");
    thread::sleep(Duration::from_millis(2300));
    assert_eq!(mode(&c), "");
    assert!(keyboard_free(&c, root));

    // The resize mode: Super+Alt+R, L widens the master, Escape leaves.
    assert!(ctl(&["tag", "1"]).0);
    wait(|| desktop(&c) == vec![0]);
    activate(&c, root, w);
    let before = geometry(&c, w).2;
    xdotool(&["key", "--clearmodifiers", "super+alt+r"]);
    wait(|| mode(&c) == "resize");
    assert_eq!(ctl(&["keymode"]).1, "resize");
    xdotool(&["key", "l"]);
    wait(|| geometry(&c, w).2 > before);
    // The normal keys are not grabbed in a mode: Super+2 does nothing.
    xdotool(&["key", "--clearmodifiers", "super+2"]);
    thread::sleep(Duration::from_millis(150));
    assert_eq!(desktop(&c), vec![0]);
    xdotool(&["key", "Escape"]);
    wait(|| mode(&c).is_empty());
    xdotool(&["key", "--clearmodifiers", "super+2"]);
    wait(|| desktop(&c) == vec![1]);

    // A mode of the config file, and a lock screen leaving every mode.
    xdotool(&["key", "--clearmodifiers", "super+alt+w"]);
    wait(|| mode(&c) == "windows");
    xdotool(&["key", "n"]);
    wait(|| desktop(&c) == vec![2]);
    let check = values(&c, root, "_NET_SUPPORTING_WM_CHECK")[0];
    message(&c, root, check, "_NIRUWM_LOCK", [1, 0, 0, 0, 0]);
    wait(|| mode(&c).is_empty());
    message(&c, root, check, "_NIRUWM_LOCK", [0, 0, 0, 0, 0]);
    // An unknown mode is refused.
    assert!(!ctl(&["keymode", "nosuchmode"]).0);
    assert!(ctl(&["keymode", "windows"]).0);
    assert_eq!(mode(&c), "windows");
    assert!(ctl(&["keymode", "default"]).0);
    assert!(mode(&c).is_empty());

    c.destroy_window(w).unwrap();
    c.destroy_window(w2).unwrap();
    c.flush().unwrap();
    quit_wm(&c, root, &mut wm);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Voluntary plus involuntary context switches of a process so far.
fn context_switches(pid: u32) -> u64 {
    std::fs::read_to_string(format!("/proc/{pid}/status"))
        .unwrap_or_default()
        .lines()
        .filter(|l| l.contains("ctxt_switches"))
        .filter_map(|l| l.split(':').nth(1)?.trim().parse::<u64>().ok())
        .sum()
}

#[test]
#[ignore = "requires isolated X server"]
fn subscribe_streams_desktop_events_and_sleeps_between_them() {
    use std::io::BufRead;
    let dir = std::env::temp_dir().join(format!("niruwm-subscribe-{}", std::process::id()));
    let mut wm = scratch_wm(&dir, "");
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());
    warp(&c, root, 5, 2);
    assert!(niructl(&dir, &["tag", "1"]).0);
    let mut sub = Command::new(env!("CARGO_BIN_EXE_niructl"))
        .args(["subscribe", "--json"])
        .env("XDG_CONFIG_HOME", &dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pid = sub.id();
    let (tx, rx) = std::sync::mpsc::channel::<serde_json::Value>();
    let stdout = sub.stdout.take().unwrap();
    thread::spawn(move || {
        for line in std::io::BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            let value: serde_json::Value =
                serde_json::from_str(&line).expect("one JSON object a line");
            if tx.send(value).is_err() {
                break;
            }
        }
    });
    // Events that came but were not asked for yet: the order of two events
    // from one change (a new window and its focus) is not part of the
    // contract.
    let seen = std::cell::RefCell::new(Vec::<serde_json::Value>::new());
    let next = |want: &dyn Fn(&serde_json::Value) -> bool| -> serde_json::Value {
        let found = seen.borrow().iter().position(want);
        if let Some(i) = found {
            return seen.borrow_mut().remove(i);
        }
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let v = rx.recv_timeout(left).expect("the event did not come");
            if want(&v) {
                return v;
            }
            seen.borrow_mut().push(v);
        }
    };
    // The current state first.
    let first = next(&|v| v["event"] == "hello");
    assert_eq!(first["version"], 1);
    assert_eq!(first["state"]["monitors"][0]["workspace"], 1);
    assert_eq!(first["state"]["mode"]["active"], "default");
    next(&|v| v["event"] == "binding_mode" && v["mode"] == "default");
    next(&|v| v["event"] == "frugal");

    // Idle: no events, no wake-ups.
    thread::sleep(Duration::from_millis(300));
    while rx.try_recv().is_ok() {}
    seen.borrow_mut().clear();
    let before = context_switches(pid);
    thread::sleep(Duration::from_secs(2));
    let idle = context_switches(pid) - before;
    assert!(idle <= 1, "subscribe woke {idle} times in 2 s of quiet");

    assert!(niructl(&dir, &["tag", "2"]).0);
    let e = next(&|v| v["event"] == "workspace");
    assert_eq!(
        (e["workspace"].as_u64(), e["focused"].as_bool()),
        (Some(2), Some(true))
    );
    let w = create(&c, root, b"subs\0Subs\0");
    let e = next(&|v| v["event"] == "window" && v["change"] == "new");
    assert_eq!(e["window"], w);
    assert_eq!(e["class"], "Subs");
    assert_eq!(e["workspace"], 2);
    let e = next(&|v| v["event"] == "focus");
    assert_eq!(e["window"], w);
    c.change_property8(
        PropMode::REPLACE,
        w,
        atom(&c, "_NET_WM_NAME"),
        atom(&c, "UTF8_STRING"),
        "Hello, world".as_bytes(),
    )
    .unwrap();
    c.flush().unwrap();
    let e = next(&|v| v["event"] == "window" && v["change"] == "title");
    assert_eq!(e["title"], "Hello, world");
    assert!(niructl(&dir, &["layout", "monocle"]).0);
    // A workspace switch reports its layout too: wait for this one.
    let e = next(&|v| v["event"] == "layout" && v["layout"] == "monocle");
    assert_eq!(e["workspace"], 2);
    assert!(niructl(&dir, &["keymode", "resize"]).0);
    next(&|v| v["event"] == "binding_mode" && v["mode"] == "resize");
    assert!(niructl(&dir, &["keymode", "default"]).0);
    next(&|v| v["event"] == "binding_mode" && v["mode"] == "default");
    c.destroy_window(w).unwrap();
    c.flush().unwrap();
    let e = next(&|v| v["event"] == "window" && v["change"] == "close");
    assert_eq!(e["window"], w);
    // Only the events asked for.
    let filtered = Command::new(env!("CARGO_BIN_EXE_niructl"))
        .args(["subscribe", "nosuch"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(!filtered.success());

    let _ = sub.kill();
    let _ = sub.wait();
    assert!(niructl(&dir, &["layout", "tile"]).0);
    quit_wm(&c, root, &mut wm);
    std::fs::remove_dir_all(dir).unwrap();
}

// ── NIRUWM 0.43: layouts, tabs, marks, Scroll columns, desktop modes ──────

/// `niructl subscribe` in the background, its lines as JSON values.
struct Sub {
    _child: Process,
    rx: std::sync::mpsc::Receiver<serde_json::Value>,
    seen: Vec<serde_json::Value>,
}

impl Sub {
    fn start(dir: &std::path::Path, args: &[&str]) -> Sub {
        use std::io::BufRead;
        let mut child = Command::new(env!("CARGO_BIN_EXE_niructl"))
            .arg("subscribe")
            .args(args)
            .env("XDG_CONFIG_HOME", dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        thread::spawn(move || {
            for line in std::io::BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                let v: serde_json::Value = serde_json::from_str(&line).expect("JSON lines");
                if tx.send(v).is_err() {
                    break;
                }
            }
        });
        Sub {
            _child: Process(child),
            rx,
            seen: Vec::new(),
        }
    }

    /// The next event `want` accepts; others are kept for later asks.
    fn next(&mut self, what: &str, want: impl Fn(&serde_json::Value) -> bool) -> serde_json::Value {
        if let Some(i) = self.seen.iter().position(&want) {
            return self.seen.remove(i);
        }
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok(v) if want(&v) => return v,
                Ok(v) => self.seen.push(v),
                Err(_) => panic!("no {what} event; seen: {:?}", self.seen),
            }
        }
    }

    fn forget(&mut self) {
        while self.rx.try_recv().is_ok() {}
        self.seen.clear();
    }
}

fn hexid(w: Window) -> String {
    format!("{w:#x}")
}

fn niru_state(c: &RustConnection, root: Window) -> serde_json::Value {
    let reply = c
        .get_property(
            false,
            root,
            atom(c, "_NIRUWM_STATE"),
            AtomEnum::ANY,
            0,
            1 << 20,
        )
        .unwrap()
        .reply()
        .unwrap();
    serde_json::from_slice(&reply.value).unwrap_or(serde_json::Value::Null)
}

fn p9_wm(
    dir: &std::path::Path,
    extra: &str,
    envs: &[(&str, &std::path::Path)],
    restarted: bool,
) -> Process {
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        format!("[bar]\nenabled = false\n[wallpaper]\nenabled = false\n{extra}"),
    )
    .unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_niruwm"));
    cmd.env("XDG_CONFIG_HOME", dir)
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("PATH", "/nonexistent")
        .stdout(Stdio::null());
    if std::env::var_os("NIRUWM_TEST_LOG").is_none() {
        cmd.stderr(Stdio::null());
    }
    for (k, v) in envs {
        cmd.env(k, v);
    }
    if restarted {
        cmd.env("NIRUWM_RESTARTED", "1");
    }
    Process(cmd.spawn().unwrap())
}

#[test]
#[ignore = "requires isolated X server"]
fn every_layout_tabs_marks_and_window_commands_reach_subscribers() {
    let dir = std::env::temp_dir().join(format!("niruwm-p9-layouts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut wm = scratch_wm(&dir, "");
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());
    warp(&c, root, 5, 2);
    let mut sub = Sub::start(&dir, &[]);
    let hello = sub.next("hello", |v| v["event"] == "hello");
    assert_eq!(hello["state"]["monitors"][0]["layout"], "tile");
    assert_eq!(
        hello["state"]["mode"]["available"]
            .as_array()
            .unwrap()
            .len(),
        8
    );

    let mut made = Vec::new();
    for class in [&b"one\0One\0"[..], b"two\0Two\0", b"three\0Three\0"] {
        let w = create(&c, root, class);
        wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![w]);
        made.push(w);
    }
    let (a, b, w3) = (made[0], made[1], made[2]);
    assert!(
        wait_for(Duration::from_secs(5), || values(
            &c,
            root,
            "_NET_ACTIVE_WINDOW"
        ) == vec![w3]),
        "active {:?}, managed {:?}, new {:?}",
        values(&c, root, "_NET_ACTIVE_WINDOW"),
        values(&c, root, "_NET_CLIENT_LIST"),
        [a, b, w3]
    );
    for w in [a, b, w3] {
        sub.next("window new", |v| {
            v["event"] == "window" && v["change"] == "new" && v["id"] == hexid(w)
        });
    }

    // `layouts --json` lists all of them, in display order.
    let (ok, out) = niructl(&dir, &["layouts", "--json"]);
    assert!(ok);
    let list: serde_json::Value = serde_json::from_str(&out).unwrap();
    let names: Vec<String> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        names,
        [
            "tile",
            "left",
            "bstack",
            "bstack-horizontal",
            "monocle",
            "deck",
            "centered",
            "centeredfloat",
            "grid",
            "gaplessgrid",
            "fibonacci",
            "floating",
            "scroll"
        ]
    );
    for l in list.as_array().unwrap() {
        for k in ["label", "key", "icon", "description"] {
            assert!(l[k].is_string(), "{l}");
        }
    }

    // Every layout: the event, and the shape where it is distinctive.
    let g = |w| geometry(&c, w);
    // Tile is the layout already; it comes again at the end.
    for name in names.iter().skip(1) {
        assert!(niructl(&dir, &["layout", "set", name]).0, "{name}");
        let e = sub.next("layout", |v| {
            v["event"] == "layout" && v["layout"] == name.as_str()
        });
        assert_eq!(e["monitor"], 0);
        assert_eq!(e["workspace"], 1);
        if name == "scroll" {
            assert_eq!(e["scroll"]["column_width"], "1/2", "{e}");
        } else {
            assert!(e["scroll"].is_null());
        }
        thread::sleep(Duration::from_millis(150));
        match name.as_str() {
            "bstack" => {
                // The master on top across the width, the stack side by side below.
                let (m, s1, s2) = (g(a), g(b), g(w3));
                assert!(m.1 < s1.1 && s1.1 == s2.1, "{m:?} {s1:?} {s2:?}");
                assert!(m.2 > s1.2 && s1.0 != s2.0);
            }
            "bstack-horizontal" => {
                let (m, s1, s2) = (g(a), g(b), g(w3));
                assert!(m.1 < s1.1 && s1.1 < s2.1, "{m:?} {s1:?} {s2:?}");
                assert_eq!(s1.0, s2.0);
                assert_eq!(s1.2, s2.2);
            }
            "monocle" => {
                let e = sub.next("tabs", |v| v["event"] == "tabs" && v["layout"] == "monocle");
                let tabs = e["windows"].as_array().unwrap();
                assert_eq!(tabs.len(), 3, "{e}");
                assert!(tabs
                    .iter()
                    .any(|t| t["focused"] == true && t["id"] == hexid(w3)));
                assert_eq!(tabs.iter().filter(|t| t["class"] == "Two").count(), 1);
                // Next tab: the focus-stack keys (Super+J) go through them.
                assert!(niructl(&dir, &["do", "focus_next"]).0);
                let e = sub.next("tabs focus", |v| {
                    v["event"] == "tabs"
                        && v["windows"].as_array().is_some_and(|t| {
                            t.iter()
                                .any(|t| t["focused"] == true && t["id"] != hexid(w3))
                        })
                });
                assert_eq!(e["windows"].as_array().unwrap().len(), 3);
                assert!(niructl(&dir, &["do", "focus_prev"]).0);
                wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![w3]);
            }
            "deck" => {
                let e = sub.next("tabs", |v| v["event"] == "tabs" && v["layout"] == "deck");
                let tabs = e["windows"].as_array().unwrap();
                assert_eq!(tabs.len(), 2, "the master is not a tab: {e}");
                assert_eq!(tabs.iter().filter(|t| t["visible"] == true).count(), 1);
                assert!(tabs.iter().all(|t| t["id"] != hexid(a)), "{e}");
                assert_eq!(g(w3).0, g(b).0);
                assert_eq!(g(w3).2, g(b).2, "the stack shares one place");
            }
            "centered" => {
                let e = sub.next("tabs gone", |v| {
                    v["event"] == "tabs" && v["layout"] == "centered"
                });
                assert!(e["windows"].as_array().unwrap().is_empty(), "{e}");
            }
            "grid" | "gaplessgrid" => {
                let r = [g(a), g(b), g(w3)];
                for i in 0..3 {
                    for j in i + 1..3 {
                        let (p, q) = (r[i], r[j]);
                        let apart = p.0 + p.2 as i16 <= q.0
                            || q.0 + q.2 as i16 <= p.0
                            || p.1 + p.3 as i16 <= q.1
                            || q.1 + q.3 as i16 <= p.1;
                        assert!(apart, "{name}: {p:?} overlaps {q:?}");
                    }
                }
            }
            _ => {}
        }
    }

    // Master ratio, master count and cfacts.
    assert!(niructl(&dir, &["layout", "set", "tile"]).0);
    sub.next("layout tile", |v| {
        v["event"] == "layout" && v["layout"] == "tile"
    });
    assert!(niructl(&dir, &["layout", "ratio", "set", "0.7"]).0);
    let e = sub.next("ratio", |v| {
        v["event"] == "layout" && v["master_ratio"] == 0.7
    });
    assert_eq!(e["master_count"], 1);
    assert!(niructl(&dir, &["layout", "master", "set", "2"]).0);
    sub.next("master", |v| {
        v["event"] == "layout" && v["master_count"] == 2
    });
    assert!(niructl(&dir, &["layout", "master", "set", "1"]).0);
    sub.next("master", |v| {
        v["event"] == "layout" && v["master_count"] == 1
    });
    thread::sleep(Duration::from_millis(150));
    // The stack is b and w3 (new windows go to the end of the stack).
    let (h_a, h_b) = (g(w3).3, g(b).3);
    assert!(h_a.abs_diff(h_b) <= 2, "equal weights: {h_a} {h_b}");
    assert!(niructl(&dir, &["window", "focus", &hexid(b)]).0);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![b]);
    assert!(niructl(&dir, &["layout", "cfact", "2"]).0);
    wait(|| g(b).3 > g(w3).3 + 50);
    let ratio = f64::from(g(b).3) / f64::from(g(w3).3);
    assert!(
        (1.8..2.2).contains(&ratio),
        "cfact 2 gives twice the height: {ratio}"
    );
    assert!(niructl(&dir, &["do", "cfact", "reset"]).0);
    wait(|| g(w3).3.abs_diff(g(b).3) <= 2);

    // Marks: set, jump from another workspace, clear.
    sub.forget();
    assert!(niructl(&dir, &["mark", "set", "q"]).0);
    let e = sub.next("mark", |v| v["event"] == "mark");
    assert_eq!(
        (e["mark"].as_str(), e["id"].as_str()),
        (Some("q"), Some(hexid(b).as_str()))
    );
    assert!(debug_windows()
        .lines()
        .any(|l| l.contains(&hexid(b)) && l.ends_with("mark q")));
    assert!(niructl(&dir, &["tag", "3"]).0);
    sub.next("workspace 3", |v| {
        v["event"] == "workspace" && v["workspace"] == 3
    });
    assert!(niructl(&dir, &["mark", "jump", "q"]).0);
    sub.next("workspace 1", |v| {
        v["event"] == "workspace" && v["workspace"] == 1
    });
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![b]);
    assert!(niructl(&dir, &["mark", "clear", "q"]).0);
    let e = sub.next("mark cleared", |v| v["event"] == "mark");
    assert!(e["id"].is_null(), "{e}");

    // window focus and window close, by id, from any workspace.
    let (c2, _) = x11rb::connect(None).unwrap();
    let other = create(&c2, root, b"other\0Other\0");
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![other]);
    assert!(niructl(&dir, &["do", "movetotag", "4"]).0 || niructl(&dir, &["movetotag", "4"]).0);
    sub.next("move", |v| {
        v["event"] == "window" && v["change"] == "move" && v["workspace"] == 4
    });
    assert!(niructl(&dir, &["window", "focus", &hexid(other)]).0);
    sub.next("workspace 4", |v| {
        v["event"] == "workspace" && v["workspace"] == 4
    });
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![other]);
    assert!(niructl(&dir, &["window", "close", &hexid(other)]).0);
    sub.next("close", |v| {
        v["event"] == "window" && v["change"] == "close" && v["id"] == hexid(other)
    });
    assert!(!niructl(&dir, &["window", "focus", "nonsense"]).0);
    drop(c2);

    // The stream ends with the window manager, status 0.
    for w in [a, b, w3] {
        c.destroy_window(w).unwrap();
    }
    c.flush().unwrap();
    let mut s2 = Command::new(env!("CARGO_BIN_EXE_niructl"))
        .args(["subscribe", "--events", "mode"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    thread::sleep(Duration::from_millis(300));
    quit_wm(&c, root, &mut wm);
    let end = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(st) = s2.try_wait().unwrap() {
            break st;
        }
        assert!(
            Instant::now() < end,
            "subscribe outlived the window manager"
        );
        thread::sleep(Duration::from_millis(20));
    };
    assert!(status.success());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn scroll_columns_widths_consume_expel_and_every_layout_survive_restart_wm() {
    let dir = std::env::temp_dir().join(format!("niruwm-p9-scroll-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let run = dir.join("run");
    std::fs::create_dir_all(&run).unwrap();
    std::fs::set_permissions(&run, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let extra = "[scroll]\nanimation_ms = 0\n";
    let restart_env: [(&str, &std::path::Path); 2] = [
        ("XDG_RUNTIME_DIR", &run),
        ("NIRUWM_SESSION_RESTART", std::path::Path::new("1")),
    ];
    let mut wm = p9_wm(&dir, extra, &restart_env, false);
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    let sw = c.setup().roots[s].width_in_pixels;
    wait_ready(&c, root, &wm);
    warp(&c, root, 5, 2);
    let restart = |wm: &mut Process| {
        message(&c, root, root, "_NIRUWM_COMMAND", [22, 77, 0, 0, 0]);
        wait(|| wm.0.try_wait().unwrap().is_some());
        *wm = p9_wm(&dir, extra, &restart_env, true);
        wait_ready(&c, root, wm);
        thread::sleep(Duration::from_millis(300));
    };
    let mut made = Vec::new();
    for class in [&b"one\0One\0"[..], b"two\0Two\0", b"three\0Three\0"] {
        let w = create(&c, root, class);
        wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![w]);
        made.push(w);
    }
    let (a, b, w3) = (made[0], made[1], made[2]);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![w3]);
    assert!(niructl(&dir, &["layout", "set", "scroll"]).0);
    let g = |w| geometry(&c, w);
    // The default look: half-width columns, two on the screen.
    wait(|| g(w3).2 > sw / 3 && g(w3).2 < sw * 2 / 3);
    let col = |s: &serde_json::Value| {
        s["monitors"][0]["scroll"]["column_width"]
            .as_str()
            .map(str::to_string)
    };
    wait(|| col(&niru_state(&c, root)).as_deref() == Some("1/2"));
    for (width, lo, hi) in [
        ("1/3", 0.28, 0.36),
        ("2/3", 0.6, 0.7),
        ("full", 0.9, 1.01),
        ("1/2", 0.45, 0.52),
    ] {
        assert!(
            niructl(&dir, &["layout", "scroll", "width", width]).0,
            "{width}"
        );
        wait(|| col(&niru_state(&c, root)).as_deref() == Some(width));
        let share = f64::from(g(w3).2) / f64::from(sw);
        assert!((lo..hi).contains(&share), "{width}: {share}");
    }
    assert!(niructl(&dir, &["layout", "scroll", "width", "next"]).0);
    wait(|| col(&niru_state(&c, root)).as_deref() == Some("2/3"));
    assert!(niructl(&dir, &["layout", "scroll", "width", "prev"]).0);
    wait(|| col(&niru_state(&c, root)).as_deref() == Some("1/2"));

    // A floating window (a picker such as NIRULAYOUT) has the focus: the
    // width goes to the column focused last.
    let picker = create(&c, root, b"picker\0Picker\0");
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![picker]);
    assert!(niructl(&dir, &["do", "toggle_float"]).0);
    wait(|| {
        niru_state(&c, root)["windows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["id"] == hexid(picker) && w["floating"] == true)
    });
    let before = g(w3).2;
    assert!(
        niructl(&dir, &["layout", "scroll", "width", "1/3"]).0,
        "with a floating window focused"
    );
    wait(|| g(w3).2 < before);
    assert!(niructl(&dir, &["layout", "scroll", "width", "1/2"]).0);
    wait(|| g(w3).2 == before);
    c.destroy_window(picker).unwrap();
    c.flush().unwrap();
    assert!(niructl(&dir, &["window", "focus", &hexid(w3)]).0);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![w3]);

    // Consume: the next column's window joins the focused column, one above
    // the other; expel puts it back in a column of its own.
    let columns = || niru_state(&c, root)["monitors"][0]["scroll"]["columns"].as_u64();
    assert_eq!(columns(), Some(3));
    assert!(niructl(&dir, &["do", "scroll_consume"]).0);
    wait(|| columns() == Some(2));
    let joined: Vec<Window> = [a, b, w3]
        .into_iter()
        .filter(|w| *w != w3 && g(*w).0 == g(w3).0)
        .collect();
    assert_eq!(joined.len(), 1, "one window shares the column");
    let mate = joined[0];
    assert_eq!(g(mate).2, g(w3).2);
    assert_ne!(g(mate).1, g(w3).1, "stacked, not on top of each other");
    assert!(niructl(&dir, &["do", "scroll_expel"]).0);
    wait(|| columns() == Some(3));
    assert!(niructl(&dir, &["do", "scroll_consume"]).0);
    wait(|| columns() == Some(2));
    assert!(niructl(&dir, &["layout", "scroll", "width", "2/3"]).0);
    wait(|| col(&niru_state(&c, root)).as_deref() == Some("2/3"));

    // The overview state has the whole strip; the column that does not
    // fit (2/3 + 1/2) is marked for a placeholder.
    assert!(niructl(&dir, &["do", "overview"]).0);
    let state_file = run.join("niruwm/overview/state.json");
    wait(|| state_file.exists());
    let ov: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&state_file).unwrap()).unwrap();
    let strip = &ov["monitors"][0]["tags"][0]["scroll"];
    let cols = strip["columns"].as_array().expect("a Scroll strip");
    assert_eq!(cols.len(), 2, "{strip}");
    assert!(
        cols.iter()
            .any(|c| c["visible"] == true && c["preset"] == "2/3"),
        "{strip}"
    );
    assert!(cols.iter().any(|c| c["visible"] == false), "{strip}");
    assert!(cols
        .iter()
        .all(|c| !c["windows"].as_array().unwrap().is_empty()));
    assert!(strip["total"].as_i64().unwrap() > strip["view"].as_i64().unwrap());

    // A restart in place keeps the columns and the width.
    restart(&mut wm);
    assert!(niructl(&dir, &["window", "focus", &hexid(w3)]).0);
    let st = niru_state(&c, root);
    assert_eq!(st["monitors"][0]["layout"], "scroll", "{st}");
    assert_eq!(columns(), Some(2), "{st}");
    wait(|| col(&niru_state(&c, root)).as_deref() == Some("2/3"));
    wait(|| g(mate).0 == g(w3).0 && g(mate).2 == g(w3).2);

    // A cfact in tile survives as well (b and w3 form the stack).
    assert!(niructl(&dir, &["layout", "set", "tile"]).0);
    assert!(niructl(&dir, &["window", "focus", &hexid(b)]).0);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![b]);
    assert!(niructl(&dir, &["layout", "cfact", "2"]).0);
    wait(|| g(b).3 > g(w3).3 + 50);
    let before = (g(b).3, g(w3).3);
    restart(&mut wm);
    wait(|| (g(b).3, g(w3).3) == before);

    // Every layout, one restart each, comes back as it was.
    let (_, out) = niructl(&dir, &["layouts", "--json"]);
    let list: serde_json::Value = serde_json::from_str(&out).unwrap();
    for l in list.as_array().unwrap() {
        let name = l["name"].as_str().unwrap();
        assert!(niructl(&dir, &["layout", "set", name]).0, "{name}");
        wait(|| niru_state(&c, root)["monitors"][0]["layout"] == name);
        restart(&mut wm);
        let st = niru_state(&c, root);
        assert_eq!(st["monitors"][0]["layout"], name, "{name} after restart-wm");
        let list = values(&c, root, "_NET_CLIENT_LIST");
        for w in [a, b, w3] {
            assert!(list.contains(&w), "{name}: window lost in the restart");
        }
    }

    for w in [a, b, w3] {
        c.destroy_window(w).unwrap();
    }
    c.flush().unwrap();
    quit_wm(&c, root, &mut wm);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn desktop_modes_switch_restore_and_yield_to_auto_studio() {
    let dir = std::env::temp_dir().join(format!("niruwm-p9-modes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let bin = studio_stubs(&dir);
    let read = |name: &str| {
        std::fs::read_to_string(dir.join(name))
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    let set =
        |name: &str, value: &str| std::fs::write(dir.join(name), format!("{value}\n")).unwrap();
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        "[bar]\nenabled = false\n[wallpaper]\nenabled = false\n\
         [studio]\ndaw_classes = [\"REAPER\"]\ncompositor = false\n",
    )
    .unwrap();
    set("dnd", "off");
    set("power", "balanced");
    set("pw", "clock.rate 48000\nclock.force-quantum 0");
    let mut wm = studio_wm(&dir, &bin, false);
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());
    wait(|| text(&c, root, "_NIRUWM_STUDIO") == "off");
    let mut sub = Sub::start(&dir, &["--events", "mode"]);
    let hello = sub.next("hello", |v| v["event"] == "hello");
    assert_eq!(hello["state"]["mode"]["active"], "default");
    let ctl = |args: &[&str]| studio_ctl(&dir, &bin, args);
    let idle = || text(&c, root, "_NIRU_IDLE_INHIBIT");
    let wait_long = |f: &dyn Fn() -> bool| assert!(wait_for(Duration::from_secs(15), f));

    // Focus: DND on; back to normal: DND off again.
    ctl(&["mode", "set", "focus", "--minutes", "30"]);
    let e = sub.next("focus", |v| v["active"] == "focus");
    assert_eq!(e["source"], "manual");
    let until = e["until"].as_u64().expect("a time limit");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    assert!(until.abs_diff(now + 1800) < 10);
    wait(|| read("dnd") == "on");
    assert_eq!(idle(), "", "focus does not keep the screen awake");

    // Game: performance and keep-awake as well; DND stays.
    ctl(&["mode", "set", "game"]);
    sub.next("game", |v| v["active"] == "game");
    wait(|| read("power") == "performance");
    wait(|| idle() == "mode");
    assert_eq!(read("dnd"), "on");

    // Clear: everything as it was.
    ctl(&["mode", "clear"]);
    sub.next("default", |v| v["active"] == "default");
    wait(|| read("power") == "balanced" && read("dnd") == "off" && idle().is_empty());

    // NIRUWM 0.47: the baseline taken at the first mode decides; DND set
    // by hand meanwhile goes back to the baseline's off at default.
    let baseline = std::fs::read_to_string(dir.join("niruwm/mode-baseline.toml")).unwrap();
    assert!(baseline.contains("dnd = \"off\""), "{baseline}");
    assert!(
        baseline.contains("power_profile = \"balanced\""),
        "{baseline}"
    );
    set("dnd", "on");
    ctl(&["mode", "set", "focus"]);
    sub.next("focus", |v| v["active"] == "focus");
    ctl(&["mode", "clear"]);
    sub.next("default", |v| v["active"] == "default");
    wait(|| read("dnd") == "off");

    // Meeting without NIRUIO: no check, no complaint; DND and keep-awake.
    ctl(&["mode", "set", "meeting"]);
    sub.next("meeting", |v| v["active"] == "meeting");
    wait(|| read("dnd") == "on" && idle() == "mode");

    // REAPER opens: automatic studio comes first, the meeting stays below.
    let daw = create(&c, root, b"reaper\0REAPER\0");
    let e = sub.next("auto studio", |v| v["active"] == "studio");
    assert_eq!(e["source"], "auto:reaper", "{e}");
    assert!(
        e["layers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l == "meeting"),
        "{e}"
    );
    wait(|| idle() == "studio" && read("power") == "performance");
    assert_eq!(read("dnd"), "on");
    // REAPER closes: after the grace period studio ends and the meeting's
    // effects are back.
    c.destroy_window(daw).unwrap();
    c.flush().unwrap();
    wait_long(&|| text(&c, root, "_NIRUWM_STUDIO") == "off");
    let e = sub.next("meeting again", |v| v["active"] == "meeting");
    assert_eq!(e["source"], "manual");
    wait(|| idle() == "mode" && read("power") == "balanced");
    assert_eq!(read("dnd"), "on");
    ctl(&["mode", "clear"]);
    wait(|| read("dnd") == "off" && idle().is_empty());

    // Present through the engine and through the old command.
    ctl(&["mode", "set", "present"]);
    sub.next("present", |v| v["active"] == "present");
    wait(|| values(&c, root, "_NIRUWM_PRESENTING") == vec![1]);
    ctl(&["mode", "clear"]);
    sub.next("default", |v| v["active"] == "default");
    wait(|| {
        values(&c, root, "_NIRUWM_PRESENTING")
            .first()
            .copied()
            .unwrap_or(0)
            == 0
    });
    ctl(&["present", "on"]);
    let e = sub.next("present by hand", |v| v["active"] == "present");
    assert_eq!(e["source"], "manual");
    ctl(&["present", "off"]);
    sub.next("default", |v| v["active"] == "default");

    // Studio by hand is the manual choice; `mode clear` turns it off.
    ctl(&["studio", "on"]);
    let e = sub.next("studio", |v| v["active"] == "studio");
    assert_eq!(e["source"], "manual");
    ctl(&["mode", "clear"]);
    wait(|| text(&c, root, "_NIRUWM_STUDIO") == "off");
    wait(|| read("power") == "balanced" && read("dnd") == "off");

    // The 0.42 forms.
    ctl(&["mode", "focus", "5"]);
    sub.next("old focus", |v| v["active"] == "focus");
    ctl(&["mode", "stop"]);
    sub.next("old stop", |v| v["active"] == "default");
    let list: serde_json::Value = serde_json::from_str(&ctl(&["mode", "list", "--json"])).unwrap();
    let list = list.as_array().unwrap();
    assert_eq!(list.len(), 8);
    assert!(list
        .iter()
        .any(|m| m["name"] == "strict" && m["bar"] == "strict" && m["nirufont"] == "eye-off"));
    assert!(list
        .iter()
        .any(|m| m["name"] == "default" && m["active"] == true));
    assert!(list
        .iter()
        .all(|m| m["takes_minutes"].is_boolean() && m["icon"].is_string()));

    // A restart (here a crash) keeps the choice.
    ctl(&["mode", "set", "focus"]);
    sub.next("focus", |v| v["active"] == "focus");
    let _ = wm.0.kill();
    let _ = wm.0.wait();
    let mut wm = studio_wm(&dir, &bin, true);
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());
    let mut again = Sub::start(&dir, &["--events", "mode"]);
    let hello = again.next("hello", |v| v["event"] == "hello");
    assert_eq!(hello["state"]["mode"]["active"], "focus");
    // The session ends: everything goes back.
    ctl(&["mode", "clear", "--session-end", "--quiet"]);
    wait(|| read("dnd") == "off");
    quit_wm(&c, root, &mut wm);
    // A helper the manager started may still be writing its log.
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
#[ignore = "requires isolated X server, xterm and xdotool"]
fn super_shift_t_reopens_the_last_closed_window_on_its_workspace() {
    let dir = std::env::temp_dir().join(format!("niruwm-reopen-{}", std::process::id()));
    let work = dir.join("work dir");
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        "[bar]\nenabled = false\n[wallpaper]\nenabled = false\n",
    )
    .unwrap();
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    // The server is not reset between tests: start without a list another
    // manager left on the root window.
    c.delete_property(root, atom(&c, "_NIRUWM_CLOSED")).unwrap();
    c.flush().unwrap();
    let mut wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("PATH", "/usr/bin:/bin")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait(|| !values(&c, root, "_NET_SUPPORTING_WM_CHECK").is_empty());
    let clients = || values(&c, root, "_NET_CLIENT_LIST");
    let desktop = |w: Window| values(&c, w, "_NET_WM_DESKTOP").first().copied();
    let cwd_of = |w: Window| {
        values(&c, w, "_NET_WM_PID")
            .first()
            .and_then(|pid| std::fs::read_link(format!("/proc/{pid}/cwd")).ok())
    };
    let kill_window = |w: Window| {
        if let Some(pid) = values(&c, w, "_NET_WM_PID").first() {
            let _ = Command::new("kill").arg(pid.to_string()).status();
        }
    };
    let niructl = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_niructl"))
            .args(args)
            .output()
            .unwrap()
    };

    // A terminal on workspace 3, started in a directory of its own.
    xdotool(&["key", "super+3"]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![2]);
    let mut term = Command::new("xterm")
        .args(["-title", "reopen-me", "-e", "sleep", "60"])
        .current_dir(&work)
        .spawn()
        .unwrap();
    wait(|| clients().len() == 1);
    let first = clients()[0];
    wait(|| desktop(first) == Some(2));
    // Closed with Super+Q, then away to workspace 1.
    xdotool(&["key", "super+q"]);
    wait(|| clients().is_empty());
    let _ = term.wait();
    wait(|| text(&c, root, "_NIRUWM_CLOSED").contains("reopen-me"));
    xdotool(&["key", "super+1"]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![0]);

    // Super+Shift+T: the same command, in the same directory, on
    // workspace 3, which is shown with the window focused.
    xdotool(&["key", "super+shift+t"]);
    wait(|| clients().len() == 1);
    let again = clients()[0];
    wait(|| desktop(again) == Some(2));
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![2]);
    wait(|| values(&c, root, "_NET_ACTIVE_WINDOW") == vec![again]);
    assert_eq!(cwd_of(again), Some(work.clone()));
    wait(|| !text(&c, root, "_NIRUWM_CLOSED").contains("reopen-me"));

    // A second press has nothing left: no duplicate of the same entry.
    xdotool(&["key", "super+shift+t"]);
    thread::sleep(Duration::from_millis(1500));
    assert_eq!(clients(), vec![again]);
    let nothing = niructl(&["reopen-closed"]);
    assert!(!nothing.status.success(), "nothing to reopen is an error");

    // Closed again (its program ends): `niructl closed` lists it and
    // `niructl reopen-closed` brings it back.
    kill_window(again);
    wait(|| clients().is_empty());
    let listed = niructl(&["closed", "--json"]);
    assert!(listed.status.success());
    let listed: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    let entry = &listed["closed"][0];
    assert_eq!(entry["tag"], 2);
    assert_eq!(entry["command"][0], "xterm");
    assert_eq!(entry["cwd"], work.to_string_lossy().as_ref());
    xdotool(&["key", "super+2"]);
    wait(|| values(&c, root, "_NET_CURRENT_DESKTOP") == vec![1]);
    assert!(niructl(&["reopen-closed"]).status.success());
    wait(|| clients().len() == 1);
    let third = clients()[0];
    wait(|| desktop(third) == Some(2));
    kill_window(third);
    wait(|| clients().is_empty());

    quit_wm(&c, root, &mut wm);
    c.delete_property(root, atom(&c, "_NIRUWM_CLOSED")).unwrap();
    c.flush().unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
#[ignore = "requires isolated X server"]
fn a_server_without_dpms_events_is_said_once_and_the_manager_runs_on() {
    // Xvfb has no DPMS extension: the wake check after DPMS wakes cannot
    // hear them, says so in the session log, and the manager keeps working.
    let dir = std::env::temp_dir().join(format!("niruwm-dpms-wake-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        "[bar]\nenabled = false\n[wallpaper]\nenabled = false\n",
    )
    .unwrap();
    let log = std::fs::File::create(dir.join("log")).unwrap();
    let _wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("PATH", "/nonexistent")
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap(),
    );
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    let logged = || std::fs::read_to_string(dir.join("log")).unwrap_or_default();
    wait(|| logged().contains("niruwm: display wake: no DPMS 1.2 events"));
    // Still managing: a new window is mapped and focused.
    let w = create(&c, root, b"dpms-wake-test");
    wait(|| mapped(&c, w));
    assert_eq!(
        logged().matches("display wake").count(),
        1,
        "said once: {}",
        logged()
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires isolated X server"]
fn a_screen_that_did_not_wake_is_re_set_once_with_the_same_mode() {
    use x11rb::protocol::randr::ConnectionExt as _;
    // NIRUWM_WAKE_TEST=1 assumes a wake and a Bad link on every screen:
    // the manager turns the CRTC off and on again, once, looks again only
    // to report, and the screen ends where it was.
    let dir = std::env::temp_dir().join(format!("niruwm-wake-reset-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        "[bar]\nenabled = false\n[wallpaper]\nenabled = false\n",
    )
    .unwrap();
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    let crtcs = || {
        let res = c
            .randr_get_screen_resources_current(root)
            .unwrap()
            .reply()
            .unwrap();
        res.crtcs
            .iter()
            .map(|&crtc| {
                let i = c
                    .randr_get_crtc_info(crtc, res.config_timestamp)
                    .unwrap()
                    .reply()
                    .unwrap();
                (crtc, i.mode, i.x, i.y, i.width, i.height, i.outputs)
            })
            .filter(|v| v.1 != 0)
            .collect::<Vec<_>>()
    };
    let before = crtcs();
    assert!(!before.is_empty(), "the server drives a screen");
    let log = std::fs::File::create(dir.join("log")).unwrap();
    let _wm = Process(
        Command::new(env!("CARGO_BIN_EXE_niruwm"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("PATH", "/nonexistent")
            .env("NIRUWM_WAKE_TEST", "1")
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap(),
    );
    let logged = || std::fs::read_to_string(dir.join("log")).unwrap_or_default();
    wait(|| logged().contains("re-setting it once (link-status is Bad)"));
    let end = Instant::now() + Duration::from_secs(10);
    while !logged().contains("display wake: after the re-set") {
        assert!(
            Instant::now() < end,
            "no report after the re-set: {}",
            logged()
        );
        thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(crtcs(), before, "the same mode, place and outputs");
    // The report does not re-set again (the screen still reads as Bad only
    // on the first look): one re-set per wake.
    thread::sleep(Duration::from_millis(500));
    assert_eq!(logged().matches("re-setting it once").count(), before.len());
    assert!(!logged().contains("could not re-set"), "{}", logged());
    // The manager still manages windows on that screen.
    let w = create(&c, root, b"wake-reset-test");
    wait(|| mapped(&c, w));
    std::fs::remove_dir_all(dir).unwrap();
}

/// 0.59 buffer: `niructl studio buffer` chooses the forced buffer while
/// studio mode is on: record and play sizes, a program's request, the
/// recording hold (whoever records wins, by hand always wins), and the
/// end of studio mode puts PipeWire's own back, a leftover too.
#[test]
#[ignore = "requires isolated X server"]
fn studio_buffer_record_play_hold_and_restore() {
    let dir = std::env::temp_dir().join(format!("niruwm-studiobuf-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let bin = studio_stubs(&dir);
    let read = |name: &str| {
        std::fs::read_to_string(dir.join(name))
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    let set =
        |name: &str, value: &str| std::fs::write(dir.join(name), format!("{value}\n")).unwrap();
    let pw = |key: &str| {
        read("pw")
            .lines()
            .find_map(|l| l.strip_prefix(&format!("{key} ")))
            .unwrap_or_default()
            .to_string()
    };
    std::fs::create_dir_all(dir.join("niruwm")).unwrap();
    std::fs::write(
        dir.join("niruwm/config.toml"),
        "[bar]\nenabled = false\n[wallpaper]\nenabled = false\n\
         [studio]\ndaw_classes = [\"REAPER\"]\ncompositor = false\n\
         pipewire_quantum = 128\npipewire_quantum_play = 256\n",
    )
    .unwrap();
    let mut wm = studio_wm(&dir, &bin, false);
    let (c, s) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[s].root;
    wait(|| text(&c, root, "_NIRUWM_STUDIO") == "off");
    set("dnd", "off");
    set("power", "balanced");
    set("pw", "clock.rate 48000\nclock.force-quantum 0");
    let run = |args: &[&str]| {
        let out = Command::new(bin.join("niructl"))
            .args(args)
            .env("PATH", &bin)
            .env("HOME", &dir)
            .env("XDG_CONFIG_HOME", &dir)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("XDG_RUNTIME_DIR", &dir)
            .env("NIRUCTL_POWER_SUPPLY", dir.join("power_supply"))
            .env("NIRUWM_SYSFS_ROOT", dir.join("sys"))
            .env("NIRUWM_SYSTEM_ROOT", dir.join("root"))
            .output()
            .unwrap();
        (
            out.status.success(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        )
    };
    // Off: a program is told to use its own buffer.
    let (ok, out) = run(&["studio", "buffer", "play", "--by", "nirudaw"]);
    assert!(!ok && out.contains("studio mode is off"), "{out}");

    studio_ctl(&dir, &bin, &["studio", "on"]);
    assert_eq!(pw("clock.force-quantum"), "128", "the record size first");
    let out = studio_ctl(&dir, &bin, &["studio", "buffer"]);
    assert!(out.starts_with("buffer 128\n"), "{out}");
    assert!(out.contains("2.7 ms at 48 kHz"), "{out}");
    assert!(out.contains("record 128 / play 256"), "{out}");

    // NIRUDAW plays: the play size.
    let out = studio_ctl(&dir, &bin, &["studio", "buffer", "play", "--by", "nirudaw"]);
    assert!(out.starts_with("buffer 256\n"), "{out}");
    assert_eq!(pw("clock.force-quantum"), "256");
    // It arms a track: the record size, held for the recording.
    let out = studio_ctl(
        &dir,
        &bin,
        &[
            "studio",
            "buffer",
            "record",
            "--by",
            "nirudaw",
            "--recording",
        ],
    );
    assert!(out.starts_with("buffer 128\n"), "{out}");
    assert!(out.contains("held for recording"), "{out}");
    // Another program cannot take it meanwhile.
    let (ok, out) = run(&["studio", "buffer", "512", "--by", "other"]);
    assert!(
        !ok && out.contains("held: the buffer stays at 128 frames: NIRUDAW records"),
        "{out}"
    );
    assert_eq!(pw("clock.force-quantum"), "128");
    // By hand always wins (REAPER users switch this way).
    let out = studio_ctl(&dir, &bin, &["studio", "buffer", "toggle"]);
    assert!(out.starts_with("buffer 256\n"), "{out}");
    let out = studio_ctl(&dir, &bin, &["studio", "buffer", "toggle"]);
    assert!(out.starts_with("buffer 128\n"), "{out}");
    assert!(
        out.contains("chosen by you (by hand) (held for recording)"),
        "{out}"
    );
    // NIRUDAW lets go of what it no longer holds: left as it is.
    let out = studio_ctl(
        &dir,
        &bin,
        &["studio", "buffer", "release", "--by", "nirudaw"],
    );
    assert!(out.contains("left as it is"), "{out}");
    let status = studio_ctl(&dir, &bin, &["studio", "status"]);
    assert!(status.contains("PipeWire buffer: 128 frames"), "{status}");
    // Off: PipeWire's own again.
    studio_ctl(&dir, &bin, &["studio", "off"]);
    assert_eq!(pw("clock.force-quantum"), "0");
    assert_eq!(pw("nirux.studio.quantum"), "0");

    // A buffer left forced by an earlier studio session (it never turned
    // off) is not taken for somebody's choice: it ends with studio mode.
    set(
        "pw",
        "clock.rate 48000\nclock.force-quantum 128\nnirux.studio.quantum 128",
    );
    let out = studio_ctl(&dir, &bin, &["studio", "on"]);
    assert!(out.contains("left from an earlier studio session"), "{out}");
    studio_ctl(&dir, &bin, &["studio", "off"]);
    assert_eq!(pw("clock.force-quantum"), "0");
    // Someone else's force (no mark) stays theirs.
    set("pw", "clock.rate 48000\nclock.force-quantum 512");
    studio_ctl(&dir, &bin, &["studio", "on"]);
    studio_ctl(&dir, &bin, &["studio", "off"]);
    assert_eq!(pw("clock.force-quantum"), "512");

    let _ = wm.0.kill();
    let _ = wm.0.wait();
    // A helper the session started may still write its last file while the
    // folder goes: try again a few times, then give up quietly (cleanup only).
    for _ in 0..20 {
        if std::fs::remove_dir_all(&dir).is_ok() || !dir.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}
