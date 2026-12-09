use crate::text::{render_char, render_text};
use crate::types::{STRTAB_HEADER_SIZE, STRTAB_MAGIC, STRTAB_VERSION, tags};
use core::fmt::{self, Write};

#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Arg<'a> {
    U8(u8),
    U16(u16),
    U32(u32),
    U64(u64),
    I8(i8),
    I16(i16),
    I32(i32),
    I64(i64),
    F32(f32),
    Bool(bool),
    Char(char),
    Str(&'a str),
    Bytes(&'a [u8]),
}

/// Iterator over `(tag, value)` pairs inside a deferred payload's `args` slice.
/// Stops cleanly if a payload is truncated mid-argument or encounters an unknown tag.
pub struct ArgIter<'a> {
    buf: &'a [u8],
}

impl<'a> ArgIter<'a> {
    #[inline]
    pub const fn new(args_bytes: &'a [u8]) -> Self {
        Self { buf: args_bytes }
    }

    #[inline]
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.buf.split_at_checked(n)?;
        self.buf = tail;
        Some(head)
    }

    /// Take and return n bytes (keeping the rest in buf). If requested more bytes than available, reset buf to an empty slice
    /// (e.g. if an arg is cut off, [Arg::U8, 0x01, Arg::U32, 0x02], clear the 0x02 instead of making it seem like there are more args)
    #[inline]
    fn take_or_clear(&mut self, n: usize) -> Option<&'a [u8]> {
        match self.take(n) {
            Some(bytes) => Some(bytes),
            None => {
                self.buf = &[];
                None
            }
        }
    }
}

impl<'a> Iterator for ArgIter<'a> {
    type Item = Arg<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let tag = self.take_or_clear(1)?[0];

        let arg = match tag {
            tags::U8 => Arg::U8(self.take_or_clear(1)?[0]),
            tags::U16 => Arg::U16(u16::from_le_bytes(self.take_or_clear(2)?.try_into().ok()?)),
            tags::U32 => Arg::U32(u32::from_le_bytes(self.take_or_clear(4)?.try_into().ok()?)),
            tags::U64 => Arg::U64(u64::from_le_bytes(self.take_or_clear(8)?.try_into().ok()?)),
            tags::I8 => Arg::I8(self.take_or_clear(1)?[0] as i8),
            tags::I16 => Arg::I16(i16::from_le_bytes(self.take_or_clear(2)?.try_into().ok()?)),
            tags::I32 => Arg::I32(i32::from_le_bytes(self.take_or_clear(4)?.try_into().ok()?)),
            tags::I64 => Arg::I64(i64::from_le_bytes(self.take_or_clear(8)?.try_into().ok()?)),
            tags::F32 => Arg::F32(f32::from_le_bytes(self.take_or_clear(4)?.try_into().ok()?)),
            tags::BOOL => Arg::Bool(self.take_or_clear(1)?[0] != 0),
            tags::CHAR => {
                let code = u32::from_le_bytes(self.take_or_clear(4)?.try_into().ok()?);
                Arg::Char(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER))
            }
            tags::STR => {
                let len = self.take_or_clear(1)?[0] as usize;
                let raw = self.take_or_clear(len)?;

                match core::str::from_utf8(raw) {
                    Ok(str) => Arg::Str(str),
                    Err(_) => Arg::Bytes(raw), // fallback to raw bytes
                }
            }
            tags::BYTES => {
                let len = self.take_or_clear(1)?[0] as usize;
                Arg::Bytes(self.take_or_clear(len)?)
            }
            _ => {
                self.buf = &[];
                return None;
            }
        };
        Some(arg)
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum FormatSpec {
    Default,
    Binary { alt: bool, zero: bool, width: u8 },
    Hex { alt: bool, zero: bool, width: u8, upper: bool },
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Segment<'a> {
    Literal(&'a str),
    Placeholder(FormatSpec),
}

pub struct FmtParser<'a> {
    rem: &'a str,
}

impl<'a> FmtParser<'a> {
    #[inline]
    pub const fn new(fmt: &'a str) -> Self {
        Self { rem: fmt }
    }

    fn parse_spec(spec: &str) -> FormatSpec {
        let Some(body) = spec.strip_prefix(':') else {
            return FormatSpec::Default;
        };
        let (alt, body) = match body.strip_prefix('#') {
            Some(r) => (true, r),
            None => (false, body),
        };
        let (zero, body) = match body.strip_prefix('0') {
            Some(r) => (true, r),
            None => (false, body),
        };

        let (width, body) = Self::split_leading_digits(body);
        let width = match width {
            None => 0u8,
            Some(Ok(w)) => w,
            Some(Err(_)) => return FormatSpec::Default,
        };
        let typ = body; // this is now x | X | b

        match typ {
            "b" => FormatSpec::Binary { alt, zero, width },
            "x" => FormatSpec::Hex { alt, zero, width, upper: false },
            "X" => FormatSpec::Hex { alt, zero, width, upper: true },
            _ => FormatSpec::Default,
        }
    }

    /// Split a leading run of ASCII digits from s.
    /// NOTE: width over
    fn split_leading_digits(s: &str) -> (Option<Result<u8, ()>>, &str) {
        let end = s
            .as_bytes()
            .iter()
            .position(|b| !b.is_ascii_digit())
            .unwrap_or(s.len());
        let (w_str, rest) = s.split_at(end);
        let width = if w_str.is_empty() {
            None
        } else {
            Some(w_str.parse::<u8>().map_err(|_| ()))
        };

        (width, rest)
    }
}

impl<'a> Iterator for FmtParser<'a> {
    type Item = Segment<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.rem.is_empty() {
            return None;
        }

        if let Some(rest) = self.rem.strip_prefix("{{") {
            self.rem = rest;
            return Some(Segment::Literal("{"));
        }
        if let Some(rest) = self.rem.strip_prefix("}}") {
            self.rem = rest;
            return Some(Segment::Literal("}"));
        }
        if let Some(rest) = self.rem.strip_prefix('}') {
            self.rem = rest;
            return Some(Segment::Literal("}"));
        }
        if let Some(rest) = self.rem.strip_prefix('{') {
            if let Some(end) = rest.find('}') {
                let spec = Self::parse_spec(&rest[..end]);
                self.rem = &rest[end + 1..];
                return Some(Segment::Placeholder(spec));
            }
            // Malformed unclosed brace: emit remainder literally.
            let lit = self.rem;
            self.rem = "";
            return Some(Segment::Literal(lit));
        }

        let next_brace = self.rem.find(['{', '}']).unwrap_or(self.rem.len());
        let (lit, rest) = self.rem.split_at(next_brace);
        self.rem = rest;
        Some(Segment::Literal(lit))
    }
}

/// Renders a deferred format string + encoded args into `out`.
pub fn render_deferred<W: Write>(out: &mut W, fmt: &str, args_bytes: &[u8]) -> fmt::Result {
    let mut args = ArgIter::new(args_bytes);

    for seg in FmtParser::new(fmt) {
        match seg {
            Segment::Literal(lit) => out.write_str(lit)?,
            Segment::Placeholder(spec) => match args.next() {
                None => out.write_str("<?>")?,
                Some(arg) => render_arg(out, spec, arg)?,
            },
        }
    }
    Ok(())
}

fn render_arg<W: Write>(out: &mut W, spec: FormatSpec, arg: Arg<'_>) -> fmt::Result {
    match spec {
        FormatSpec::Default => match arg {
            Arg::U8(v) => write!(out, "{v}"),
            Arg::U16(v) => write!(out, "{v}"),
            Arg::U32(v) => write!(out, "{v}"),
            Arg::U64(v) => write!(out, "{v}"),
            Arg::I8(v) => write!(out, "{v}"),
            Arg::I16(v) => write!(out, "{v}"),
            Arg::I32(v) => write!(out, "{v}"),
            Arg::I64(v) => write!(out, "{v}"),
            Arg::F32(v) => write!(out, "{v}"),
            Arg::Bool(v) => write!(out, "{v}"),
            Arg::Char(v) => render_char(out, v),
            Arg::Str(s) => render_text(out, s.as_bytes()),
            Arg::Bytes(b) => write!(out, "{b:02x?}"),
        },
        _ => {
            // Hex/binary specifiers require an integer (or char) argument.
            let val: u64 = match arg {
                Arg::U8(v) => v as u64,
                Arg::U16(v) => v as u64,
                Arg::U32(v) => v as u64,
                Arg::U64(v) => v,
                Arg::I8(v) => v as u8 as u64,
                Arg::I16(v) => v as u16 as u64,
                Arg::I32(v) => v as u32 as u64,
                Arg::I64(v) => v as u64,
                Arg::Char(c) => c as u32 as u64,
                _ => return out.write_str("<!type>"),
            };

            match spec {
                FormatSpec::Hex { alt, zero, width, upper } => {
                    let w = width as usize;
                    match (alt, zero, upper) {
                        (false, false, false) => write!(out, "{val:w$x}"),
                        (false, false, true)  => write!(out, "{val:w$X}"),
                        (true,  false, false) => write!(out, "{val:#w$x}"),
                        (true,  false, true)  => write!(out, "{val:#w$X}"),
                        (false, true,  false) => write!(out, "{val:0w$x}"),
                        (false, true,  true)  => write!(out, "{val:0w$X}"),
                        (true,  true,  false) => write!(out, "{val:#0w$x}"),
                        (true,  true,  true)  => write!(out, "{val:#0w$X}"),
                    }
                }
                FormatSpec::Binary { alt, zero, width } => {
                    let w = width as usize;
                    match (alt, zero) {
                        (false, false) => write!(out, "{val:w$b}"),
                        (true,  false) => write!(out, "{val:#w$b}"),
                        (false, true)  => write!(out, "{val:0w$b}"),
                        (true,  true)  => write!(out, "{val:#0w$b}"),
                    }
                }
                FormatSpec::Default => unreachable!(),
            }
        }
    }
}

/// Looks up `(fmt, location)` in `.muos_log` section bytes after verifying magic and version.
pub fn lookup_string(section: &[u8], id: u16) -> Option<(&str, &str)> {
    if section.len() < STRTAB_HEADER_SIZE {
        return None;
    }
    if section[..4] != STRTAB_MAGIC {
        return None;
    }
    let ver = u16::from_le_bytes([section[4], section[5]]);
    if ver != STRTAB_VERSION {
        return None;
    }

    let offset = id as usize;
    if offset < STRTAB_HEADER_SIZE || offset >= section.len() {
        return None;
    }

    let rest = &section[offset..];
    let fmt_end = rest.iter().position(|&b| b == 0)?;
    let fmt = core::str::from_utf8(&rest[..fmt_end]).ok()?;

    let after_fmt = &rest[fmt_end + 1..];
    let loc_end = after_fmt.iter().position(|&b| b == 0)?;
    let loc = core::str::from_utf8(&after_fmt[..loc_end]).ok()?;

    Some((fmt, loc))
}
