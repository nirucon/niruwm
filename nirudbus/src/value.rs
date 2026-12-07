//! D-Bus values and their wire form.

/// One D-Bus value. Containers carry their element signature, so an empty
/// array still has a type.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Byte(u8),
    Bool(bool),
    I16(i16),
    U16(u16),
    I32(i32),
    U32(u32),
    I64(i64),
    U64(u64),
    Double(f64),
    Str(String),
    Path(String),
    Signature(String),
    /// A Unix file descriptor: an index into the message's descriptors.
    Fd(u32),
    Variant(Box<Value>),
    /// An array with the signature of one element (`s`, `(ss)`, `ay` ...).
    Array(String, Vec<Value>),
    /// A dictionary `a{kv}`: key signature, value signature, entries.
    Dict(String, String, Vec<(Value, Value)>),
    Struct(Vec<Value>),
}

/// Deepest nesting read from the wire (the specification's limit is 64).
const MAX_DEPTH: usize = 64;

impl Value {
    /// The type signature of this value.
    pub fn signature(&self) -> String {
        match self {
            Value::Byte(_) => "y".into(),
            Value::Bool(_) => "b".into(),
            Value::I16(_) => "n".into(),
            Value::U16(_) => "q".into(),
            Value::I32(_) => "i".into(),
            Value::U32(_) => "u".into(),
            Value::I64(_) => "x".into(),
            Value::U64(_) => "t".into(),
            Value::Double(_) => "d".into(),
            Value::Str(_) => "s".into(),
            Value::Path(_) => "o".into(),
            Value::Signature(_) => "g".into(),
            Value::Fd(_) => "h".into(),
            Value::Variant(_) => "v".into(),
            Value::Array(elem, _) => format!("a{elem}"),
            Value::Dict(k, v, _) => format!("a{{{k}{v}}}"),
            Value::Struct(fields) => {
                let inner: String = fields.iter().map(Value::signature).collect();
                format!("({inner})")
            }
        }
    }

    /// An object path.
    pub fn path(path: impl Into<String>) -> Self {
        Value::Path(path.into())
    }

    /// A value wrapped in a variant.
    pub fn variant(value: impl Into<Value>) -> Self {
        Value::Variant(Box::new(value.into()))
    }

    /// An array of strings.
    pub fn strings<S: AsRef<str>>(items: &[S]) -> Self {
        Value::Array(
            "s".into(),
            items
                .iter()
                .map(|s| Value::Str(s.as_ref().to_string()))
                .collect(),
        )
    }

    /// A byte array (`ay`).
    pub fn bytes(data: &[u8]) -> Self {
        Value::Array("y".into(), data.iter().map(|b| Value::Byte(*b)).collect())
    }

    /// A string-keyed dictionary of variants (`a{sv}`).
    pub fn dict_sv(entries: Vec<(String, Value)>) -> Self {
        Value::Dict(
            "s".into(),
            "v".into(),
            entries
                .into_iter()
                .map(|(k, v)| {
                    let v = match v {
                        Value::Variant(_) => v,
                        other => Value::Variant(Box::new(other)),
                    };
                    (Value::Str(k), v)
                })
                .collect(),
        )
    }

    /// The value inside any number of variants.
    pub fn unwrap_variant(self) -> Value {
        match self {
            Value::Variant(inner) => inner.unwrap_variant(),
            other => other,
        }
    }

    fn inner(&self) -> &Value {
        match self {
            Value::Variant(inner) => inner.inner(),
            other => other,
        }
    }

    /// A string, object path or signature (through variants).
    pub fn as_str(&self) -> Option<&str> {
        match self.inner() {
            Value::Str(s) | Value::Path(s) | Value::Signature(s) => Some(s),
            _ => None,
        }
    }

    /// An unsigned number up to 32 bits, or a boolean as 0/1.
    pub fn as_u32(&self) -> Option<u32> {
        match *self.inner() {
            Value::Byte(v) => Some(v.into()),
            Value::Bool(v) => Some(v.into()),
            Value::U16(v) => Some(v.into()),
            Value::U32(v) => Some(v),
            Value::I16(v) => u32::try_from(v).ok(),
            Value::I32(v) => u32::try_from(v).ok(),
            Value::I64(v) => u32::try_from(v).ok(),
            Value::U64(v) => u32::try_from(v).ok(),
            _ => None,
        }
    }

    /// Any integer as i64.
    pub fn as_i64(&self) -> Option<i64> {
        match *self.inner() {
            Value::Byte(v) => Some(v.into()),
            Value::U16(v) => Some(v.into()),
            Value::U32(v) => Some(v.into()),
            Value::I16(v) => Some(v.into()),
            Value::I32(v) => Some(v.into()),
            Value::I64(v) => Some(v),
            Value::U64(v) => i64::try_from(v).ok(),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match *self.inner() {
            Value::Bool(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match *self.inner() {
            Value::Double(v) => Some(v),
            _ => self.as_i64().map(|v| v as f64),
        }
    }

    /// The items of an array (through variants).
    pub fn as_array(&self) -> Option<&[Value]> {
        match self.inner() {
            Value::Array(_, items) => Some(items),
            _ => None,
        }
    }

    /// A byte array's bytes.
    pub fn as_bytes(&self) -> Option<Vec<u8>> {
        self.as_array()?
            .iter()
            .map(|v| match v {
                Value::Byte(b) => Some(*b),
                _ => None,
            })
            .collect()
    }

    /// The strings of an array of strings or object paths.
    pub fn as_strings(&self) -> Option<Vec<String>> {
        self.as_array()?
            .iter()
            .map(|v| v.as_str().map(str::to_string))
            .collect()
    }

    /// The fields of a struct.
    pub fn as_struct(&self) -> Option<&[Value]> {
        match self.inner() {
            Value::Struct(fields) => Some(fields),
            _ => None,
        }
    }

    /// The entries of a dictionary.
    pub fn as_dict(&self) -> Option<&[(Value, Value)]> {
        match self.inner() {
            Value::Dict(_, _, entries) => Some(entries),
            _ => None,
        }
    }

    /// The value of a string-keyed dictionary entry, variants unwrapped.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.as_dict()?
            .iter()
            .find(|(k, _)| k.as_str() == Some(key))
            .map(|(_, v)| v.inner())
    }

    /// A string-keyed dictionary as (key, unwrapped value) pairs.
    pub fn into_string_map(self) -> Vec<(String, Value)> {
        match self.unwrap_variant() {
            Value::Dict(_, _, entries) => entries
                .into_iter()
                .filter_map(|(k, v)| Some((k.as_str()?.to_string(), v.unwrap_variant())))
                .collect(),
            _ => Vec::new(),
        }
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Value::Str(s.to_string())
    }
}
impl From<String> for Value {
    fn from(s: String) -> Self {
        Value::Str(s)
    }
}
impl From<&String> for Value {
    fn from(s: &String) -> Self {
        Value::Str(s.clone())
    }
}
impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Value::Bool(v)
    }
}
impl From<u8> for Value {
    fn from(v: u8) -> Self {
        Value::Byte(v)
    }
}
impl From<u32> for Value {
    fn from(v: u32) -> Self {
        Value::U32(v)
    }
}
impl From<i32> for Value {
    fn from(v: i32) -> Self {
        Value::I32(v)
    }
}
impl From<u64> for Value {
    fn from(v: u64) -> Self {
        Value::U64(v)
    }
}
impl From<i64> for Value {
    fn from(v: i64) -> Self {
        Value::I64(v)
    }
}
impl From<f64> for Value {
    fn from(v: f64) -> Self {
        Value::Double(v)
    }
}

/// The alignment of the type a signature starts with.
fn alignment(code: u8) -> usize {
    match code {
        b'y' | b'g' | b'v' => 1,
        b'n' | b'q' => 2,
        b'b' | b'i' | b'u' | b'h' | b's' | b'o' | b'a' => 4,
        _ => 8, // x t d ( {
    }
}

/// Split a signature into its first complete type and the rest.
pub fn split_first(sig: &str) -> Option<(&str, &str)> {
    let end = complete_type_end(sig.as_bytes(), 0, 0)?;
    Some((&sig[..end], &sig[end..]))
}

fn complete_type_end(sig: &[u8], at: usize, depth: usize) -> Option<usize> {
    if depth > MAX_DEPTH {
        return None;
    }
    match *sig.get(at)? {
        b'y' | b'b' | b'n' | b'q' | b'i' | b'u' | b'x' | b't' | b'd' | b's' | b'o' | b'g'
        | b'h' | b'v' => Some(at + 1),
        b'a' => {
            if sig.get(at + 1) == Some(&b'{') {
                // A dict entry: one basic key, one complete value.
                let key = *sig.get(at + 2)?;
                if !b"ybnqiuxtdsogh".contains(&key) {
                    return None;
                }
                let value_end = complete_type_end(sig, at + 3, depth + 1)?;
                (sig.get(value_end) == Some(&b'}')).then_some(value_end + 1)
            } else {
                complete_type_end(sig, at + 1, depth + 1)
            }
        }
        b'(' => {
            let mut i = at + 1;
            if sig.get(i) == Some(&b')') {
                return None;
            }
            while *sig.get(i)? != b')' {
                i = complete_type_end(sig, i, depth + 1)?;
            }
            Some(i + 1)
        }
        _ => None,
    }
}

/// Builds the wire form, little endian. Alignment counts from offset 0, so
/// a body must be built in its own writer (the header ends 8-aligned).
#[derive(Default)]
pub struct Writer {
    pub buf: Vec<u8>,
}

impl Writer {
    pub fn pad(&mut self, n: usize) {
        while self.buf.len() % n != 0 {
            self.buf.push(0);
        }
    }

    fn u32(&mut self, v: u32) {
        self.pad(4);
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn string(&mut self, s: &str) {
        self.u32(s.len() as u32);
        self.buf.extend_from_slice(s.as_bytes());
        self.buf.push(0);
    }

    fn signature(&mut self, s: &str) {
        self.buf.push(s.len() as u8);
        self.buf.extend_from_slice(s.as_bytes());
        self.buf.push(0);
    }

    pub fn value(&mut self, v: &Value) {
        match v {
            Value::Byte(b) => self.buf.push(*b),
            Value::Bool(b) => self.u32(u32::from(*b)),
            Value::I16(n) => {
                self.pad(2);
                self.buf.extend_from_slice(&n.to_le_bytes());
            }
            Value::U16(n) => {
                self.pad(2);
                self.buf.extend_from_slice(&n.to_le_bytes());
            }
            Value::I32(n) => {
                self.pad(4);
                self.buf.extend_from_slice(&n.to_le_bytes());
            }
            Value::U32(n) | Value::Fd(n) => self.u32(*n),
            Value::I64(n) => {
                self.pad(8);
                self.buf.extend_from_slice(&n.to_le_bytes());
            }
            Value::U64(n) => {
                self.pad(8);
                self.buf.extend_from_slice(&n.to_le_bytes());
            }
            Value::Double(n) => {
                self.pad(8);
                self.buf.extend_from_slice(&n.to_le_bytes());
            }
            Value::Str(s) | Value::Path(s) => self.string(s),
            Value::Signature(s) => self.signature(s),
            Value::Variant(inner) => {
                self.signature(&inner.signature());
                self.value(inner);
            }
            Value::Array(elem, items) => {
                self.u32(0);
                let len_at = self.buf.len() - 4;
                self.pad(alignment(*elem.as_bytes().first().unwrap_or(&b'y')));
                let start = self.buf.len();
                for item in items {
                    self.value(item);
                }
                let len = (self.buf.len() - start) as u32;
                self.buf[len_at..len_at + 4].copy_from_slice(&len.to_le_bytes());
            }
            Value::Dict(_, _, entries) => {
                self.u32(0);
                let len_at = self.buf.len() - 4;
                self.pad(8);
                let start = self.buf.len();
                for (k, v) in entries {
                    self.pad(8);
                    self.value(k);
                    self.value(v);
                }
                let len = (self.buf.len() - start) as u32;
                self.buf[len_at..len_at + 4].copy_from_slice(&len.to_le_bytes());
            }
            Value::Struct(fields) => {
                self.pad(8);
                for f in fields {
                    self.value(f);
                }
            }
        }
    }
}

/// Reads values with D-Bus alignment from a byte slice.
pub struct Reader<'a> {
    data: &'a [u8],
    /// Offset of `data[0]` in the message, for alignment.
    base: usize,
    pub pos: usize,
    big: bool,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8], base: usize, big: bool) -> Self {
        Reader {
            data,
            base,
            pos: 0,
            big,
        }
    }

    pub fn align(&mut self, n: usize) -> Option<()> {
        let absolute = self.base + self.pos;
        let pad = (n - absolute % n) % n;
        if self.pos + pad > self.data.len() {
            return None;
        }
        self.pos += pad;
        Some(())
    }

    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let raw: [u8; N] = self.data.get(self.pos..self.pos + N)?.try_into().ok()?;
        self.pos += N;
        Some(if self.big {
            let mut r = raw;
            r.reverse();
            r
        } else {
            raw
        })
    }

    pub fn byte(&mut self) -> Option<u8> {
        let b = *self.data.get(self.pos)?;
        self.pos += 1;
        Some(b)
    }

    pub fn u32(&mut self) -> Option<u32> {
        self.align(4)?;
        Some(u32::from_le_bytes(self.take()?))
    }

    fn bytes_nul(&mut self, len: usize) -> Option<String> {
        let raw = self.data.get(self.pos..self.pos.checked_add(len)?)?;
        if self.data.get(self.pos + len) != Some(&0) {
            return None;
        }
        self.pos += len + 1;
        String::from_utf8(raw.to_vec()).ok()
    }

    /// Read one value of the single complete type `sig`.
    pub fn value(&mut self, sig: &str, depth: usize) -> Option<Value> {
        if depth > MAX_DEPTH {
            return None;
        }
        let bytes = sig.as_bytes();
        Some(match *bytes.first()? {
            b'y' => Value::Byte(self.byte()?),
            b'b' => match self.u32()? {
                0 => Value::Bool(false),
                1 => Value::Bool(true),
                _ => return None,
            },
            b'n' => {
                self.align(2)?;
                Value::I16(i16::from_le_bytes(self.take()?))
            }
            b'q' => {
                self.align(2)?;
                Value::U16(u16::from_le_bytes(self.take()?))
            }
            b'i' => {
                self.align(4)?;
                Value::I32(i32::from_le_bytes(self.take()?))
            }
            b'u' => Value::U32(self.u32()?),
            b'h' => Value::Fd(self.u32()?),
            b'x' => {
                self.align(8)?;
                Value::I64(i64::from_le_bytes(self.take()?))
            }
            b't' => {
                self.align(8)?;
                Value::U64(u64::from_le_bytes(self.take()?))
            }
            b'd' => {
                self.align(8)?;
                Value::Double(f64::from_le_bytes(self.take()?))
            }
            b's' => {
                let len = self.u32()? as usize;
                Value::Str(self.bytes_nul(len)?)
            }
            b'o' => {
                let len = self.u32()? as usize;
                Value::Path(self.bytes_nul(len)?)
            }
            b'g' => {
                let len = self.byte()? as usize;
                Value::Signature(self.bytes_nul(len)?)
            }
            b'v' => {
                let len = self.byte()? as usize;
                let inner = self.bytes_nul(len)?;
                let (one, rest) = split_first(&inner)?;
                if !rest.is_empty() {
                    return None;
                }
                Value::Variant(Box::new(self.value(one, depth + 1)?))
            }
            b'a' => {
                let len = self.u32()? as usize;
                let elem = &sig[1..];
                let dict = elem.starts_with('{');
                self.align(if dict {
                    8
                } else {
                    alignment(*elem.as_bytes().first()?)
                })?;
                let end = self.pos.checked_add(len)?;
                if end > self.data.len() {
                    return None;
                }
                if dict {
                    let inner = &elem[1..elem.len() - 1];
                    let (k, v) = split_first(inner)?;
                    let mut entries = Vec::new();
                    while self.pos < end {
                        self.align(8)?;
                        let key = self.value(k, depth + 1)?;
                        let value = self.value(v, depth + 1)?;
                        entries.push((key, value));
                    }
                    if self.pos != end {
                        return None;
                    }
                    Value::Dict(k.to_string(), v.to_string(), entries)
                } else {
                    let mut items = Vec::new();
                    while self.pos < end {
                        let before = self.pos;
                        items.push(self.value(elem, depth + 1)?);
                        if self.pos == before {
                            return None;
                        }
                    }
                    if self.pos != end {
                        return None;
                    }
                    Value::Array(elem.to_string(), items)
                }
            }
            b'(' => {
                self.align(8)?;
                let mut rest = &sig[1..sig.len() - 1];
                let mut fields = Vec::new();
                while !rest.is_empty() {
                    let (one, tail) = split_first(rest)?;
                    fields.push(self.value(one, depth + 1)?);
                    rest = tail;
                }
                Value::Struct(fields)
            }
            _ => return None,
        })
    }
}
