use super::*;
use std::os::unix::net::UnixListener;

#[test]
fn addresses_cover_paths_abstract_sockets_and_escapes() {
    assert_eq!(
        parse_address("unix:path=/run/user/1000/bus"),
        vec![Socket::Path(b"/run/user/1000/bus".to_vec())]
    );
    assert_eq!(
        parse_address("unix:abstract=/tmp/dbus-AbC,guid=0123"),
        vec![Socket::Abstract(b"/tmp/dbus-AbC".to_vec())]
    );
    assert_eq!(
        parse_address("tcp:host=x,port=1;unix:path=/tmp/a%20b"),
        vec![Socket::Path(b"/tmp/a b".to_vec())]
    );
    assert!(parse_address("").is_empty());
    assert!(parse_address("unix:path=%zz").is_empty());
}

#[test]
fn built_messages_parse_back() {
    let m = Message::method_call(
        "org.freedesktop.ScreenSaver",
        "/ScreenSaver",
        "org.freedesktop.ScreenSaver",
        "Inhibit",
    )
    .arg("mpv")
    .arg("video");
    let bytes = m.encode(42);
    let mut fixed = [0u8; 16];
    fixed.copy_from_slice(&bytes[..16]);
    assert_eq!(message_length(&fixed), Some(bytes.len()));
    let back = Message::decode(&bytes).unwrap();
    assert_eq!(back.serial, 42);
    assert_eq!(back.kind, METHOD_CALL);
    assert_eq!(back.path.as_deref(), Some("/ScreenSaver"));
    assert_eq!(back.member.as_deref(), Some("Inhibit"));
    assert_eq!(back.signature(), "ss");
    assert_eq!(back.str(0), Some("mpv"));
    assert_eq!(back.str(1), Some("video"));
    // Truncated input is refused, never read past its end.
    for cut in 0..bytes.len() {
        assert!(Message::decode(&bytes[..cut]).is_none() || cut == bytes.len());
    }
}

#[test]
fn every_type_round_trips() {
    let settings = Value::Dict(
        "s".into(),
        "a{sv}".into(),
        vec![(
            Value::from("802-11-wireless"),
            Value::dict_sv(vec![
                ("ssid".into(), Value::bytes(b"Home")),
                ("hidden".into(), Value::Bool(true)),
            ]),
        )],
    );
    let body = vec![
        Value::Byte(7),
        Value::Bool(true),
        Value::I16(-3),
        Value::U16(65000),
        Value::I32(-70000),
        Value::U32(4_000_000_000),
        Value::I64(-1 << 40),
        Value::U64(1 << 63),
        Value::Double(2.5),
        Value::from("text"),
        Value::path("/org/a/b"),
        Value::Signature("a{sv}".into()),
        Value::variant(Value::U32(9)),
        Value::strings(&["a", "", "c"]),
        Value::Array("s".into(), vec![]),
        Value::Array("(oa{sv})".into(), vec![]),
        settings,
        Value::Struct(vec![Value::Byte(1), Value::path("/x"), Value::U64(5)]),
        Value::Array(
            "(ss)".into(),
            vec![Value::Struct(vec![Value::from("k"), Value::from("v")])],
        ),
    ];
    let m = Message::signal("/p", "org.test", "All").args(body.clone());
    let back = Message::decode(&m.encode(3)).expect("parses");
    assert_eq!(back.body, body);
    assert_eq!(back.signature(), m.signature());
    let wifi = back.get(16).unwrap().get("802-11-wireless").unwrap();
    assert_eq!(wifi.get("ssid").unwrap().as_bytes().unwrap(), b"Home");
    assert_eq!(wifi.get("hidden").unwrap().as_bool(), Some(true));
}

#[test]
fn big_endian_messages_are_read() {
    // A signal with body (s) "hi" from a big-endian sender, built by hand.
    let mut b: Vec<u8> = vec![b'B', SIGNAL, 0, 1];
    b.extend_from_slice(&7u32.to_be_bytes()); // body length
    b.extend_from_slice(&9u32.to_be_bytes()); // serial
    let fields: Vec<u8> = {
        let mut f = vec![3, 1, b's', 0];
        f.extend_from_slice(&4u32.to_be_bytes());
        f.extend_from_slice(b"Ping\0");
        f.extend_from_slice(&[0, 0, 0]); // pad to 8
        f.extend_from_slice(&[8, 1, b'g', 0, 1, b's', 0]);
        f
    };
    b.extend_from_slice(&(fields.len() as u32).to_be_bytes());
    b.extend_from_slice(&fields);
    while b.len() % 8 != 0 {
        b.push(0);
    }
    b.extend_from_slice(&2u32.to_be_bytes());
    b.extend_from_slice(b"hi\0");
    let m = Message::decode(&b).unwrap();
    assert_eq!(m.serial, 9);
    assert_eq!(m.member.as_deref(), Some("Ping"));
    assert_eq!(m.str(0), Some("hi"));
}

#[test]
fn bad_signatures_and_nesting_are_refused() {
    for sig in ["a", "(", "()", "a{vs}", "a{s}", "(s", "z", "a{ss"] {
        assert!(value::split_first(sig).is_none(), "{sig}");
    }
    let deep = format!("{}y", "a".repeat(100));
    assert!(value::split_first(&deep).is_none());
    assert_eq!(value::split_first("a{sv}s"), Some(("a{sv}", "s")));
}

#[test]
fn error_replies_become_errors() {
    let call = Message::method_call("x.y", "/", "x.y", "M");
    let e = Message::error(&call, "org.freedesktop.DBus.Error.AccessDenied", "no")
        .into_result()
        .unwrap_err();
    assert_eq!(e.name(), Some("org.freedesktop.DBus.Error.AccessDenied"));
    assert_eq!(e.to_string(), "org.freedesktop.DBus.Error.AccessDenied: no");
}

/// A bus that does just enough: authentication, Hello, an echo method that
/// returns its arguments and descriptors, and a signal before the reply.
fn fake_bus(dir: &std::path::Path) -> String {
    let path = dir.join("bus");
    let listener = UnixListener::bind(&path).unwrap();
    std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let mut nul = [0u8; 1];
        s.read_exact(&mut nul).unwrap();
        let auth = read_line(&mut s).unwrap();
        assert!(auth.starts_with("AUTH EXTERNAL "));
        s.write_all(b"OK 0123456789abcdef0123456789abcdef\r\n")
            .unwrap();
        assert_eq!(read_line(&mut s).unwrap(), "NEGOTIATE_UNIX_FD");
        s.write_all(b"AGREE_UNIX_FD\r\n").unwrap();
        assert_eq!(read_line(&mut s).unwrap(), "BEGIN");
        let mut c = Connection {
            stream: s,
            serial: 100,
            unique_name: "bus".into(),
            unix_fds: true,
            input: Vec::new(),
            input_fds: VecDeque::new(),
            queue: VecDeque::new(),
            discard: 0,
        };
        loop {
            let Ok(m) = c.receive() else { return };
            match m.member.as_deref() {
                Some("Hello") => {
                    c.send(Message::method_return(&m).arg(":1.7")).unwrap();
                }
                Some("Echo") => {
                    let mut sig = Message::signal("/", "org.test", "Before");
                    sig.destination = m.sender.clone();
                    c.send(sig).unwrap();
                    let mut r = Message::method_return(&m);
                    r.body = m.body.clone();
                    r.fds = m.fds;
                    c.send(r).unwrap();
                }
                Some("Fail") => {
                    c.send(Message::error(&m, "org.test.Error.Nope", "refused"))
                        .unwrap();
                }
                _ => return,
            }
        }
    });
    format!("unix:path={}", path.display())
}

#[test]
fn a_connection_calls_queues_signals_and_passes_descriptors() {
    let dir = std::env::temp_dir().join(format!("nirudbus-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut c = Connection::open(&fake_bus(&dir)).unwrap();
    assert_eq!(c.unique_name(), ":1.7");
    assert!(c.unix_fds());
    let (a, mut b) = UnixStream::pair().unwrap();
    let mut call = Message::method_call("org.test", "/", "org.test", "Echo")
        .arg(Value::Fd(0))
        .arg("x");
    call.fds.push(OwnedFd::from(a));
    let mut reply = c.call(call, Some(Duration::from_secs(5))).unwrap();
    assert_eq!(reply.str(1), Some("x"));
    let fd = reply.take_fd(0).expect("a descriptor came back");
    let mut back = UnixStream::from(fd);
    back.write_all(b"ok").unwrap();
    let mut got = [0u8; 2];
    b.read_exact(&mut got).unwrap();
    assert_eq!(&got, b"ok");
    // The signal that arrived before the reply waits for receive.
    assert!(c.has_pending());
    let sig = c
        .receive_timeout(Some(Duration::from_secs(1)))
        .unwrap()
        .unwrap();
    assert!(sig.is_signal("org.test", "Before"));
    let err = c
        .call(
            Message::method_call("org.test", "/", "org.test", "Fail"),
            Some(Duration::from_secs(5)),
        )
        .unwrap_err();
    assert_eq!(err.name(), Some("org.test.Error.Nope"));
    // Nothing more arrives: a short wait times out.
    let _ = c.receive_timeout(Some(Duration::from_millis(20))).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
