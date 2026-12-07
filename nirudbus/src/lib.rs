//! A small, synchronous D-Bus client for the NIRU suite.
//!
//! One Unix socket, EXTERNAL authentication, the whole type system (basic
//! types, arrays, dictionaries, structs, variants and Unix file descriptors)
//! and nothing else: no runtime, no threads, no proc macros. A process that
//! needs the bus blocks in a read (or hands [`Connection::as_raw_fd`] to its
//! own `poll`), so it costs nothing while nothing happens.
//!
//! This grew out of NIRUIDLE's `org.freedesktop.ScreenSaver` service and is
//! used by NIRUIDLE, `niructl session` (logind inhibitors and
//! `PrepareForSleep`) and NIRULAUNCHER (NetworkManager, iwd and ConnMan).
//!
//! ```no_run
//! use nirudbus::{Connection, Message, Value};
//! let mut bus = Connection::system()?;
//! let mut reply = bus.call(
//!     Message::method_call(
//!         "org.freedesktop.login1",
//!         "/org/freedesktop/login1",
//!         "org.freedesktop.login1.Manager",
//!         "Inhibit",
//!     )
//!     .arg("sleep")
//!     .arg("NIRU")
//!     .arg("Lock before suspend")
//!     .arg("delay"),
//!     None,
//! )?;
//! let inhibitor = reply.take_fd(0);
//! # Ok::<(), nirudbus::Error>(())
//! ```

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

mod value;
pub use value::Value;

pub const METHOD_CALL: u8 = 1;
pub const METHOD_RETURN: u8 = 2;
pub const ERROR: u8 = 3;
pub const SIGNAL: u8 = 4;
/// Header flag: the caller does not want a reply.
pub const NO_REPLY_EXPECTED: u8 = 1;
/// Header flag: do not start a service to receive this call.
pub const NO_AUTO_START: u8 = 2;

pub const BUS_NAME: &str = "org.freedesktop.DBus";
pub const BUS_PATH: &str = "/org/freedesktop/DBus";
pub const BUS_INTERFACE: &str = "org.freedesktop.DBus";

/// A message larger than this is read and dropped, never kept in memory.
pub const MAX_MESSAGE: usize = 1 << 24;
/// File descriptors one received message may carry.
const MAX_FDS: usize = 16;

// ── Errors ─────────────────────────────────────────────────────────────────

/// What can go wrong: the connection, or an error reply from the peer.
#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    /// An `ERROR` reply: its name (`org.freedesktop.DBus.Error.AccessDenied`)
    /// and its message, if it carried one.
    Remote {
        name: String,
        message: String,
    },
    /// No reply within the timeout.
    Timeout,
}

impl Error {
    /// The D-Bus error name of a remote error.
    pub fn name(&self) -> Option<&str> {
        match self {
            Error::Remote { name, .. } => Some(name),
            _ => None,
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Remote { name, message } if message.is_empty() => write!(f, "{name}"),
            Error::Remote { name, message } => write!(f, "{name}: {message}"),
            Error::Timeout => write!(f, "no reply from the bus in time"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

impl From<Error> for std::io::Error {
    fn from(e: Error) -> Self {
        match e {
            Error::Io(e) => e,
            Error::Timeout => std::io::Error::new(std::io::ErrorKind::TimedOut, e.to_string()),
            other => std::io::Error::other(other.to_string()),
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

fn invalid(what: &str) -> Error {
    Error::Io(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        what.to_string(),
    ))
}

// ── Messages ────────────────────────────────────────────────────────────────

/// One message, sent or received.
#[derive(Debug, Default)]
pub struct Message {
    pub kind: u8,
    pub flags: u8,
    pub serial: u32,
    pub path: Option<String>,
    pub interface: Option<String>,
    pub member: Option<String>,
    pub error_name: Option<String>,
    pub reply_serial: Option<u32>,
    pub destination: Option<String>,
    pub sender: Option<String>,
    /// The body, one value per top-level argument.
    pub body: Vec<Value>,
    /// File descriptors that came with (or go with) the message. A
    /// [`Value::Fd`] in the body is an index into this list.
    pub fds: Vec<OwnedFd>,
}

impl Message {
    pub fn method_call(destination: &str, path: &str, interface: &str, member: &str) -> Self {
        Message {
            kind: METHOD_CALL,
            destination: (!destination.is_empty()).then(|| destination.to_string()),
            path: Some(path.to_string()),
            interface: (!interface.is_empty()).then(|| interface.to_string()),
            member: Some(member.to_string()),
            ..Message::default()
        }
    }

    pub fn signal(path: &str, interface: &str, member: &str) -> Self {
        Message {
            kind: SIGNAL,
            path: Some(path.to_string()),
            interface: Some(interface.to_string()),
            member: Some(member.to_string()),
            ..Message::default()
        }
    }

    /// The reply to a method call.
    pub fn method_return(call: &Message) -> Self {
        Message {
            kind: METHOD_RETURN,
            reply_serial: Some(call.serial),
            destination: call.sender.clone(),
            ..Message::default()
        }
    }

    /// An error reply to a method call.
    pub fn error(call: &Message, name: &str, text: &str) -> Self {
        Message {
            kind: ERROR,
            error_name: Some(name.to_string()),
            reply_serial: Some(call.serial),
            destination: call.sender.clone(),
            body: vec![Value::Str(text.to_string())],
            ..Message::default()
        }
    }

    /// Append one argument.
    pub fn arg(mut self, value: impl Into<Value>) -> Self {
        self.body.push(value.into());
        self
    }

    /// Append several arguments.
    pub fn args(mut self, values: impl IntoIterator<Item = Value>) -> Self {
        self.body.extend(values);
        self
    }

    pub fn with_flags(mut self, flags: u8) -> Self {
        self.flags |= flags;
        self
    }

    /// The body's signature.
    pub fn signature(&self) -> String {
        self.body.iter().map(Value::signature).collect()
    }

    /// Whether the caller wants no reply.
    pub fn no_reply(&self) -> bool {
        self.flags & NO_REPLY_EXPECTED != 0
    }

    pub fn is_signal(&self, interface: &str, member: &str) -> bool {
        self.kind == SIGNAL
            && self.interface.as_deref() == Some(interface)
            && self.member.as_deref() == Some(member)
    }

    /// Argument `n` of the body.
    pub fn get(&self, n: usize) -> Option<&Value> {
        self.body.get(n)
    }

    /// Argument `n` as a string (also an object path or a signature).
    pub fn str(&self, n: usize) -> Option<&str> {
        self.body.get(n)?.as_str()
    }

    /// Argument `n` as an unsigned number (`y`, `q`, `u`, `b`).
    pub fn u32(&self, n: usize) -> Option<u32> {
        self.body.get(n)?.as_u32()
    }

    pub fn bool(&self, n: usize) -> Option<bool> {
        self.body.get(n)?.as_bool()
    }

    /// Take the file descriptor that argument `n` (a `h`) refers to.
    pub fn take_fd(&mut self, n: usize) -> Option<OwnedFd> {
        let Some(Value::Fd(index)) = self.body.get(n) else {
            return None;
        };
        let index = *index as usize;
        if index >= self.fds.len() {
            return None;
        }
        // Keep the indices of the others valid: swap in a closed placeholder
        // only when this is not the last one.
        if index + 1 == self.fds.len() {
            return self.fds.pop();
        }
        // SAFETY: duplicating a valid descriptor this message owns.
        let fd = unsafe { libc::fcntl(self.fds[index].as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
        // SAFETY: fcntl returned a new descriptor that nothing else owns.
        (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
    }

    /// Turn an `ERROR` reply into an [`Error`]; any other message passes.
    pub fn into_result(self) -> Result<Message> {
        if self.kind != ERROR {
            return Ok(self);
        }
        Err(Error::Remote {
            name: self.error_name.clone().unwrap_or_default(),
            message: self.str(0).unwrap_or_default().to_string(),
        })
    }

    /// The wire form with this serial.
    pub fn encode(&self, serial: u32) -> Vec<u8> {
        let mut body = value::Writer::default();
        for v in &self.body {
            body.value(v);
        }
        let signature = self.signature();
        let mut fields: Vec<Value> = Vec::new();
        let mut field = |code: u8, v: Value| {
            fields.push(Value::Struct(vec![
                Value::Byte(code),
                Value::Variant(Box::new(v)),
            ]))
        };
        if let Some(v) = &self.path {
            field(1, Value::Path(v.clone()));
        }
        if let Some(v) = &self.interface {
            field(2, Value::Str(v.clone()));
        }
        if let Some(v) = &self.member {
            field(3, Value::Str(v.clone()));
        }
        if let Some(v) = &self.error_name {
            field(4, Value::Str(v.clone()));
        }
        if let Some(v) = self.reply_serial {
            field(5, Value::U32(v));
        }
        if let Some(v) = &self.destination {
            field(6, Value::Str(v.clone()));
        }
        if let Some(v) = &self.sender {
            field(7, Value::Str(v.clone()));
        }
        if !signature.is_empty() {
            field(8, Value::Signature(signature));
        }
        if !self.fds.is_empty() {
            field(9, Value::U32(self.fds.len() as u32));
        }
        let mut h = value::Writer::default();
        h.value(&Value::Byte(b'l'));
        h.value(&Value::Byte(self.kind));
        h.value(&Value::Byte(self.flags));
        h.value(&Value::Byte(1));
        h.value(&Value::U32(body.buf.len() as u32));
        h.value(&Value::U32(serial));
        h.value(&Value::Array("(yv)".into(), fields));
        h.pad(8);
        h.buf.extend_from_slice(&body.buf);
        h.buf
    }

    /// Parse one complete message. `None` for anything malformed; it never
    /// reads past the end of `data`.
    pub fn decode(data: &[u8]) -> Option<Message> {
        let big = match *data.first()? {
            b'l' => false,
            b'B' => true,
            _ => return None,
        };
        let mut r = value::Reader::new(data, 0, big);
        r.pos = 1;
        let kind = r.byte()?;
        let flags = r.byte()?;
        let _version = r.byte()?;
        let body_len = r.u32()? as usize;
        let serial = r.u32()?;
        let fields = r.value("a(yv)", 0)?;
        let mut m = Message {
            kind,
            flags,
            serial,
            ..Message::default()
        };
        let mut signature = String::new();
        let Value::Array(_, fields) = fields else {
            return None;
        };
        for f in fields {
            let Value::Struct(parts) = f else { continue };
            let (Some(Value::Byte(code)), Some(Value::Variant(v))) = (parts.first(), parts.get(1))
            else {
                continue;
            };
            match (*code, &**v) {
                (1, Value::Path(s)) => m.path = Some(s.clone()),
                (2, Value::Str(s)) => m.interface = Some(s.clone()),
                (3, Value::Str(s)) => m.member = Some(s.clone()),
                (4, Value::Str(s)) => m.error_name = Some(s.clone()),
                (5, Value::U32(n)) => m.reply_serial = Some(*n),
                (6, Value::Str(s)) => m.destination = Some(s.clone()),
                (7, Value::Str(s)) => m.sender = Some(s.clone()),
                (8, Value::Signature(s)) => signature = s.clone(),
                _ => {}
            }
        }
        r.align(8)?;
        let body_start = r.pos;
        let body = data.get(body_start..body_start.checked_add(body_len)?)?;
        let mut b = value::Reader::new(body, body_start, big);
        let mut rest = signature.as_str();
        while !rest.is_empty() {
            let (one, tail) = value::split_first(rest)?;
            m.body.push(b.value(one, 0)?);
            rest = tail;
        }
        Some(m)
    }
}

/// The length of the whole message from its first 16 bytes.
pub fn message_length(fixed: &[u8; 16]) -> Option<usize> {
    let big = match fixed[0] {
        b'l' => false,
        b'B' => true,
        _ => return None,
    };
    let get = |at: usize| {
        let raw: [u8; 4] = fixed[at..at + 4].try_into().unwrap();
        if big {
            u32::from_be_bytes(raw)
        } else {
            u32::from_le_bytes(raw)
        }
    };
    let body = get(4) as usize;
    let fields = get(12) as usize;
    let header = (16usize.checked_add(fields)?).checked_add(7)? / 8 * 8;
    header.checked_add(body)
}

/// The number of file descriptors a message's header announces (field 9).
fn announced_fds(data: &[u8]) -> usize {
    // Cheap: decode only the header fields.
    let Some(&first) = data.first() else { return 0 };
    let big = first == b'B';
    let mut r = value::Reader::new(data, 0, big);
    r.pos = 12;
    let Some(Value::Array(_, fields)) = r.value("a(yv)", 0) else {
        return 0;
    };
    for f in fields {
        if let Value::Struct(parts) = f {
            if let (Some(Value::Byte(9)), Some(Value::Variant(v))) = (parts.first(), parts.get(1)) {
                if let Value::U32(n) = **v {
                    return n as usize;
                }
            }
        }
    }
    0
}

// ── Addresses ──────────────────────────────────────────────────────────────

/// Decode the `%xx` escapes of a D-Bus address value.
fn unescape(value: &str) -> Option<Vec<u8>> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(out)
}

/// A socket this client can connect to.
#[derive(Debug, PartialEq, Eq)]
pub enum Socket {
    Path(Vec<u8>),
    Abstract(Vec<u8>),
}

/// The Unix sockets of a bus address, in order (`;` separates choices).
pub fn parse_address(address: &str) -> Vec<Socket> {
    let mut found = Vec::new();
    for entry in address.split(';') {
        let Some(params) = entry.strip_prefix("unix:") else {
            continue;
        };
        for param in params.split(',') {
            let Some((key, value)) = param.split_once('=') else {
                continue;
            };
            let Some(value) = unescape(value) else {
                continue;
            };
            match key {
                "path" => found.push(Socket::Path(value)),
                "abstract" => found.push(Socket::Abstract(value)),
                _ => {}
            }
        }
    }
    found
}

/// The session bus address, if this process has one.
pub fn session_address() -> Option<String> {
    std::env::var("DBUS_SESSION_BUS_ADDRESS")
        .ok()
        .filter(|a| !a.is_empty())
}

/// The system bus address: `DBUS_SYSTEM_BUS_ADDRESS` or the standard socket.
pub fn system_address() -> String {
    std::env::var("DBUS_SYSTEM_BUS_ADDRESS")
        .ok()
        .filter(|a| !a.is_empty())
        .unwrap_or_else(|| "unix:path=/var/run/dbus/system_bus_socket".into())
}

fn connect_socket(address: &str) -> std::io::Result<UnixStream> {
    use std::os::unix::ffi::OsStrExt;
    let mut last = std::io::Error::new(
        std::io::ErrorKind::NotFound,
        "no unix socket in the bus address",
    );
    for socket in parse_address(address) {
        let attempt = match &socket {
            Socket::Path(path) => UnixStream::connect(std::ffi::OsStr::from_bytes(path)),
            Socket::Abstract(name) => {
                use std::os::linux::net::SocketAddrExt;
                std::os::unix::net::SocketAddr::from_abstract_name(name)
                    .and_then(|addr| UnixStream::connect_addr(&addr))
            }
        };
        match attempt {
            Ok(stream) => return Ok(stream),
            Err(e) => last = e,
        }
    }
    Err(last)
}

// ── The connection ─────────────────────────────────────────────────────────

/// One authenticated connection to a bus.
pub struct Connection {
    stream: UnixStream,
    serial: u32,
    unique_name: String,
    unix_fds: bool,
    /// Bytes read but not yet a whole message.
    input: Vec<u8>,
    /// Descriptors received but not yet given to a message.
    input_fds: VecDeque<OwnedFd>,
    /// Messages that arrived while waiting for a reply.
    queue: VecDeque<Message>,
    /// Bytes still to drop of a message that was too large to keep.
    discard: usize,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("unique_name", &self.unique_name)
            .field("unix_fds", &self.unix_fds)
            .finish()
    }
}

impl AsRawFd for Connection {
    fn as_raw_fd(&self) -> RawFd {
        self.stream.as_raw_fd()
    }
}

fn read_line(stream: &mut UnixStream) -> std::io::Result<String> {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    while !line.ends_with(b"\r\n") {
        stream.read_exact(&mut byte)?;
        line.push(byte[0]);
        if line.len() > 512 {
            return Err(std::io::Error::other("authentication line too long"));
        }
    }
    line.truncate(line.len() - 2);
    Ok(String::from_utf8_lossy(&line).into_owned())
}

/// Wait until `fd` is readable; false on timeout.
fn wait_readable(fd: RawFd, timeout: Option<Duration>) -> std::io::Result<bool> {
    let deadline = timeout.map(|t| Instant::now() + t);
    loop {
        let millis = match deadline {
            None => -1,
            Some(at) => {
                let left = at.saturating_duration_since(Instant::now());
                // Round up, so a short wait never turns into a busy loop.
                (left.as_micros().div_ceil(1000)).min(i32::MAX as u128) as i32
            }
        };
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd.
        let n = unsafe { libc::poll(&mut pfd, 1, millis) };
        if n > 0 {
            return Ok(true);
        }
        if n == 0 {
            return Ok(false);
        }
        let e = std::io::Error::last_os_error();
        if e.kind() != std::io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

impl Connection {
    /// The session bus of this login.
    pub fn session() -> Result<Self> {
        let address = session_address().ok_or_else(|| {
            Error::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "no session bus (DBUS_SESSION_BUS_ADDRESS is unset)",
            ))
        })?;
        Self::open(&address)
    }

    /// The system bus.
    pub fn system() -> Result<Self> {
        Self::open(&system_address())
    }

    /// Connect to `address`, authenticate and say Hello.
    pub fn open(address: &str) -> Result<Self> {
        let mut stream = connect_socket(address)?;
        // SAFETY: getuid has no preconditions and cannot fail.
        let uid = unsafe { libc::getuid() }.to_string();
        let hex: String = uid.bytes().map(|b| format!("{b:02x}")).collect();
        stream.write_all(b"\0")?;
        stream.write_all(format!("AUTH EXTERNAL {hex}\r\n").as_bytes())?;
        let reply = read_line(&mut stream)?;
        if !reply.starts_with("OK ") {
            return Err(Error::Io(std::io::Error::other(format!(
                "the bus refused authentication: {reply}"
            ))));
        }
        stream.write_all(b"NEGOTIATE_UNIX_FD\r\n")?;
        let unix_fds = read_line(&mut stream)?.starts_with("AGREE_UNIX_FD");
        stream.write_all(b"BEGIN\r\n")?;
        let mut c = Connection {
            stream,
            serial: 0,
            unique_name: String::new(),
            unix_fds,
            input: Vec::new(),
            input_fds: VecDeque::new(),
            queue: VecDeque::new(),
            discard: 0,
        };
        let hello = c.call(
            Message::method_call(BUS_NAME, BUS_PATH, BUS_INTERFACE, "Hello"),
            Some(Duration::from_secs(25)),
        )?;
        c.unique_name = hello.str(0).unwrap_or_default().to_string();
        Ok(c)
    }

    /// This connection's unique name (`:1.42`).
    pub fn unique_name(&self) -> &str {
        &self.unique_name
    }

    /// Whether the bus passes Unix file descriptors on this connection.
    pub fn unix_fds(&self) -> bool {
        self.unix_fds
    }

    /// Send a message; returns its serial.
    pub fn send(&mut self, mut m: Message) -> Result<u32> {
        if !m.fds.is_empty() && !self.unix_fds {
            return Err(invalid("this bus does not pass file descriptors"));
        }
        self.serial = self.serial.wrapping_add(1).max(1);
        let serial = self.serial;
        m.serial = serial;
        let bytes = m.encode(serial);
        self.write_with_fds(&bytes, &m.fds)?;
        Ok(serial)
    }

    fn write_with_fds(&mut self, bytes: &[u8], fds: &[OwnedFd]) -> std::io::Result<()> {
        if fds.is_empty() {
            return self.stream.write_all(bytes);
        }
        let raw: Vec<RawFd> = fds.iter().map(|f| f.as_raw_fd()).collect();
        let payload = std::mem::size_of_val(raw.as_slice());
        // SAFETY: CMSG_SPACE only computes a size.
        let space = unsafe { libc::CMSG_SPACE(payload as u32) } as usize;
        let mut control = vec![0u8; space];
        let mut iov = libc::iovec {
            iov_base: bytes.as_ptr() as *mut libc::c_void,
            iov_len: bytes.len(),
        };
        // SAFETY: a zeroed msghdr is a valid empty header.
        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = control.as_mut_ptr() as *mut libc::c_void;
        msg.msg_controllen = space as _;
        // SAFETY: the control buffer has room for one header with `raw`.
        unsafe {
            let cmsg = libc::CMSG_FIRSTHDR(&msg);
            (*cmsg).cmsg_level = libc::SOL_SOCKET;
            (*cmsg).cmsg_type = libc::SCM_RIGHTS;
            (*cmsg).cmsg_len = libc::CMSG_LEN(payload as u32) as _;
            std::ptr::copy_nonoverlapping(
                raw.as_ptr() as *const u8,
                libc::CMSG_DATA(cmsg),
                payload,
            );
        }
        let sent = loop {
            // SAFETY: msg points at valid buffers for the duration of the call.
            let n = unsafe { libc::sendmsg(self.stream.as_raw_fd(), &msg, libc::MSG_NOSIGNAL) };
            if n >= 0 {
                break n as usize;
            }
            let e = std::io::Error::last_os_error();
            if e.kind() != std::io::ErrorKind::Interrupted {
                return Err(e);
            }
        };
        self.stream.write_all(&bytes[sent..])
    }

    /// Read what the socket has (blocking once when `block`). Returns false
    /// when nothing could be read without blocking.
    fn fill(&mut self, block: bool) -> std::io::Result<bool> {
        let mut chunk = [0u8; 8192];
        let mut control = [0u8; 512];
        let mut iov = libc::iovec {
            iov_base: chunk.as_mut_ptr() as *mut libc::c_void,
            iov_len: chunk.len(),
        };
        // SAFETY: a zeroed msghdr is a valid empty header.
        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = control.as_mut_ptr() as *mut libc::c_void;
        msg.msg_controllen = control.len() as _;
        let flags = libc::MSG_CMSG_CLOEXEC | if block { 0 } else { libc::MSG_DONTWAIT };
        let n = loop {
            // SAFETY: msg points at valid buffers for the duration of the call.
            let n = unsafe { libc::recvmsg(self.stream.as_raw_fd(), &mut msg, flags) };
            if n >= 0 {
                break n as usize;
            }
            let e = std::io::Error::last_os_error();
            match e.kind() {
                std::io::ErrorKind::Interrupted => continue,
                std::io::ErrorKind::WouldBlock if !block => return Ok(false),
                _ => return Err(e),
            }
        };
        // SAFETY: walking the control messages the kernel filled in.
        unsafe {
            let mut cmsg = libc::CMSG_FIRSTHDR(&msg);
            while !cmsg.is_null() {
                if (*cmsg).cmsg_level == libc::SOL_SOCKET && (*cmsg).cmsg_type == libc::SCM_RIGHTS {
                    let data = libc::CMSG_DATA(cmsg);
                    let len = (*cmsg).cmsg_len as usize - (data as usize - cmsg as usize);
                    let count = len / std::mem::size_of::<RawFd>();
                    for i in 0..count {
                        let mut fd: RawFd = 0;
                        std::ptr::copy_nonoverlapping(
                            data.add(i * std::mem::size_of::<RawFd>()),
                            &mut fd as *mut RawFd as *mut u8,
                            std::mem::size_of::<RawFd>(),
                        );
                        let owned = OwnedFd::from_raw_fd(fd);
                        if self.input_fds.len() < 4 * MAX_FDS {
                            self.input_fds.push_back(owned);
                        }
                    }
                }
                cmsg = libc::CMSG_NXTHDR(&msg, cmsg);
            }
        }
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "the bus closed the connection",
            ));
        }
        let skip = self.discard.min(n);
        self.discard -= skip;
        self.input.extend_from_slice(&chunk[skip..n]);
        Ok(true)
    }

    /// A whole message from the input buffer, if one is there. A message
    /// too large or malformed is dropped (and its descriptors closed).
    fn take_buffered(&mut self) -> std::io::Result<Option<Option<Message>>> {
        if self.input.len() < 16 {
            return Ok(None);
        }
        let mut fixed = [0u8; 16];
        fixed.copy_from_slice(&self.input[..16]);
        let total = message_length(&fixed)
            .filter(|t| *t >= 16)
            .ok_or_else(|| std::io::Error::other("the bus sent an invalid message"))?;
        if total > MAX_MESSAGE {
            // Read and dropped, so the stream stays in step.
            let have = self.input.len().min(total);
            self.input.drain(..have);
            self.discard = total - have;
            self.input_fds.clear();
            return Ok(Some(None));
        }
        if self.input.len() < total {
            return Ok(None);
        }
        let data: Vec<u8> = self.input.drain(..total).collect();
        let wanted = announced_fds(&data).min(MAX_FDS);
        let fds: Vec<OwnedFd> = (0..wanted)
            .filter_map(|_| self.input_fds.pop_front())
            .collect();
        Ok(Some(Message::decode(&data).map(|mut m| {
            m.fds = fds;
            m
        })))
    }

    /// The next message: queued, buffered, or read within `timeout` (None
    /// waits for ever). Ok(None) when the time ran out.
    pub fn receive_timeout(&mut self, timeout: Option<Duration>) -> Result<Option<Message>> {
        if let Some(m) = self.queue.pop_front() {
            return Ok(Some(m));
        }
        self.receive_wire(timeout)
    }

    /// The next message from the socket (never from the queue).
    fn receive_wire(&mut self, timeout: Option<Duration>) -> Result<Option<Message>> {
        let deadline = timeout.map(|t| Instant::now() + t);
        loop {
            match self.take_buffered()? {
                Some(Some(m)) => return Ok(Some(m)),
                Some(None) => continue,
                None => {}
            }
            let left = deadline.map(|at| at.saturating_duration_since(Instant::now()));
            if !wait_readable(self.stream.as_raw_fd(), left)? {
                return Ok(None);
            }
            self.fill(false)?;
        }
    }

    /// The next message, waiting as long as it takes.
    pub fn receive(&mut self) -> Result<Message> {
        loop {
            if let Some(m) = self.receive_timeout(None)? {
                return Ok(m);
            }
        }
    }

    /// A message that is already here, without waiting. Call it until it
    /// returns None after the socket polled readable: a read may bring
    /// several messages.
    pub fn try_receive(&mut self) -> Result<Option<Message>> {
        if let Some(m) = self.queue.pop_front() {
            return Ok(Some(m));
        }
        loop {
            match self.take_buffered()? {
                Some(Some(m)) => return Ok(Some(m)),
                Some(None) => continue,
                None => {}
            }
            if !self.fill(false)? {
                return Ok(None);
            }
        }
    }

    /// Whether messages wait in this connection's buffers (they do not
    /// make the socket readable again).
    pub fn has_pending(&self) -> bool {
        if !self.queue.is_empty() {
            return true;
        }
        if self.input.len() < 16 {
            return false;
        }
        let mut fixed = [0u8; 16];
        fixed.copy_from_slice(&self.input[..16]);
        // A malformed header counts as pending, so the caller reads it and
        // sees the error.
        message_length(&fixed).map_or(true, |total| self.input.len() >= total)
    }

    /// Call a method and wait for its reply. Messages that arrive meanwhile
    /// are kept for [`Connection::receive`]. An `ERROR` reply is an
    /// [`Error::Remote`].
    pub fn call(&mut self, m: Message, timeout: Option<Duration>) -> Result<Message> {
        self.call_with(m, timeout, &mut |c, other| {
            c.queue.push_back(other);
            Ok(())
        })
    }

    /// Like [`Connection::call`], but every other message that arrives while
    /// waiting goes to `other` at once: a service that is called back during
    /// its own call (an iwd or ConnMan agent) can answer.
    pub fn call_with(
        &mut self,
        m: Message,
        timeout: Option<Duration>,
        other: &mut dyn FnMut(&mut Connection, Message) -> Result<()>,
    ) -> Result<Message> {
        let serial = self.send(m)?;
        let deadline = timeout.map(|t| Instant::now() + t);
        loop {
            let left = deadline.map(|at| at.saturating_duration_since(Instant::now()));
            if left.is_some_and(|l| l.is_zero()) {
                return Err(Error::Timeout);
            }
            let Some(reply) = self.receive_wire(left)? else {
                return Err(Error::Timeout);
            };
            if reply.reply_serial == Some(serial)
                && (reply.kind == METHOD_RETURN || reply.kind == ERROR)
            {
                return reply.into_result();
            }
            other(self, reply)?;
        }
    }

    /// Call a method of the bus itself.
    pub fn call_bus(&mut self, member: &str, args: Vec<Value>) -> Result<Message> {
        self.call(
            Message::method_call(BUS_NAME, BUS_PATH, BUS_INTERFACE, member).args(args),
            Some(Duration::from_secs(25)),
        )
    }

    /// Receive the signals `rule` matches
    /// (`type='signal',interface='...',member='...'`).
    pub fn add_match(&mut self, rule: &str) -> Result<()> {
        self.call_bus("AddMatch", vec![Value::from(rule)])
            .map(|_| ())
    }

    /// Ask for a well-known name. Returns the bus's answer: 1 primary
    /// owner, 2 in the queue, 3 exists, 4 already the owner.
    pub fn request_name(&mut self, name: &str, flags: u32) -> Result<u32> {
        let reply = self.call_bus("RequestName", vec![Value::from(name), Value::U32(flags)])?;
        Ok(reply.u32(0).unwrap_or(0))
    }

    /// Whether a name has an owner on the bus.
    pub fn name_has_owner(&mut self, name: &str) -> Result<bool> {
        let reply = self.call_bus("NameHasOwner", vec![Value::from(name)])?;
        Ok(reply.bool(0).unwrap_or(false))
    }

    /// `org.freedesktop.DBus.Properties.Get`, the variant unwrapped.
    pub fn get_property(
        &mut self,
        destination: &str,
        path: &str,
        interface: &str,
        name: &str,
    ) -> Result<Value> {
        let reply = self.call(
            Message::method_call(destination, path, "org.freedesktop.DBus.Properties", "Get")
                .arg(interface)
                .arg(name),
            Some(Duration::from_secs(25)),
        )?;
        reply
            .body
            .into_iter()
            .next()
            .map(Value::unwrap_variant)
            .ok_or_else(|| invalid("Properties.Get returned nothing"))
    }

    /// `org.freedesktop.DBus.Properties.GetAll`: name to (unwrapped) value.
    pub fn get_all_properties(
        &mut self,
        destination: &str,
        path: &str,
        interface: &str,
    ) -> Result<Vec<(String, Value)>> {
        let reply = self.call(
            Message::method_call(
                destination,
                path,
                "org.freedesktop.DBus.Properties",
                "GetAll",
            )
            .arg(interface),
            Some(Duration::from_secs(25)),
        )?;
        Ok(reply
            .body
            .into_iter()
            .next()
            .map(Value::into_string_map)
            .unwrap_or_default())
    }

    /// `org.freedesktop.DBus.Properties.Set` with `value` wrapped in a variant.
    pub fn set_property(
        &mut self,
        destination: &str,
        path: &str,
        interface: &str,
        name: &str,
        value: Value,
    ) -> Result<()> {
        self.call(
            Message::method_call(destination, path, "org.freedesktop.DBus.Properties", "Set")
                .arg(interface)
                .arg(name)
                .arg(Value::Variant(Box::new(value))),
            Some(Duration::from_secs(25)),
        )
        .map(|_| ())
    }
}

#[cfg(test)]
mod tests;
