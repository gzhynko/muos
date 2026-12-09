use crate::types::{MAX_PAYLOAD, tags};

pub trait Encode {
    const TAG: u8;
    fn encode_into(&self, dst: &mut [u8]) -> Option<(usize, bool)>;
}

macro_rules! impl_encode_int {
    ($ty:ty, $tag:expr) => {
        impl Encode for $ty {
            const TAG: u8 = $tag;

            #[inline]
            fn encode_into(&self, dst: &mut [u8]) -> Option<(usize, bool)> {
                let bytes = self.to_le_bytes();
                let dst = dst.get_mut(..bytes.len())?;
                dst.copy_from_slice(&bytes);
                Some((bytes.len(), false))
            }
        }
    };
}

impl_encode_int!(u8, tags::U8);
impl_encode_int!(u16, tags::U16);
impl_encode_int!(u32, tags::U32);
impl_encode_int!(u64, tags::U64);
impl_encode_int!(i8, tags::I8);
impl_encode_int!(i16, tags::I16);
impl_encode_int!(i32, tags::I32);
impl_encode_int!(i64, tags::I64);
impl_encode_int!(f32, tags::F32);

impl Encode for usize {
    const TAG: u8 = tags::U32;
    #[inline]
    fn encode_into(&self, dst: &mut [u8]) -> Option<(usize, bool)> {
        (*self as u32).encode_into(dst)
    }
}

impl Encode for isize {
    const TAG: u8 = tags::I32;
    #[inline]
    fn encode_into(&self, dst: &mut [u8]) -> Option<(usize, bool)> {
        (*self as u32).encode_into(dst)
    }
}

impl Encode for bool {
    const TAG: u8 = tags::BOOL;
    #[inline]
    fn encode_into(&self, dst: &mut [u8]) -> Option<(usize, bool)> {
        *dst.first_mut()? = *self as u8;
        Some((1, false))
    }
}

impl Encode for char {
    const TAG: u8 = tags::CHAR;
    #[inline]
    fn encode_into(&self, dst: &mut [u8]) -> Option<(usize, bool)> {
        (*self as u32).encode_into(dst)
    }
}

impl Encode for str {
    const TAG: u8 = tags::STR;
    #[inline]
    fn encode_into(&self, dst: &mut [u8]) -> Option<(usize, bool)> {
        // need at least 1 byte for the u8 length prefix
        let max_payload = dst.len().checked_sub(1)?.min(u8::MAX as usize);
        let mut n = self.len().min(max_payload);
        while !self.is_char_boundary(n) {
            n -= 1;
        }
        dst[0] = n as u8;
        dst[1..1 + n].copy_from_slice(&self.as_bytes()[..n]);
        Some((1 + n, n < self.len()))
    }
}

impl Encode for [u8] {
    const TAG: u8 = tags::BYTES;
    #[inline]
    fn encode_into(&self, dst: &mut [u8]) -> Option<(usize, bool)> {
        // need at least 1 byte for the u8 length prefix
        let max_payload = dst.len().checked_sub(1)?.min(u8::MAX as usize);
        let n = self.len().min(max_payload);
        dst[0] = n as u8;
        dst[1..1 + n].copy_from_slice(&self[..n]);
        Some((1 + n, n < self.len()))
    }}

impl<T: Encode + ?Sized> Encode for &T {
    const TAG: u8 = T::TAG;
    #[inline]
    fn encode_into(&self, dst: &mut [u8]) -> Option<(usize, bool)> {
        (*self).encode_into(dst)
    }}

/// Fixed-capacity deferred payload encoder (`[id: u16, (tag, value)*]`).
/// Leaves 4 bytes of headroom in `MAX_PAYLOAD` for the kernel-prepended `image` ID.
pub struct DeferredWriter<const CAP: usize = { MAX_PAYLOAD - 4 }> {
    buf: [u8; CAP],
    pos: usize,
    truncated: bool,
    stopped: bool,
}

impl<const CAP: usize> DeferredWriter<CAP> {
    pub fn new(string_id: u16) -> Self {
        const {
            assert!(CAP >= 2);
        }

        let mut buf = [0u8; CAP];
        buf[..2].copy_from_slice(&string_id.to_le_bytes());
        Self {
            buf,
            pos: 2,
            truncated: false,
            stopped: false,
        }
    }

    /// Writes an argument into the remaining space.
    pub fn arg<T: Encode>(&mut self, val: &T) {
        if self.stopped {
            return;
        }

        // need at least 1 byte for the tag itself
        if self.pos + 1 > CAP {
            self.truncated = true;
            self.stopped = true;
            return;
        }

        match val.encode_into(&mut self.buf[self.pos + 1..]) {
            Some((written, clamped)) => {
                self.buf[self.pos] = T::TAG;
                self.pos += 1 + written;
                if clamped {
                    self.truncated = true;
                }
            }
            None => {
                self.truncated = true;
                self.stopped = true;
            }
        }
    }

    #[inline]
    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.pos]
    }

    #[inline]
    pub const fn is_truncated(&self) -> bool {
        self.truncated
    }
}

/// Compile-time placeholder counter for `log!` macros
pub const fn count_placeholders(fmt: &str) -> usize {
    let b = fmt.as_bytes();
    let mut i = 0;
    let mut count = 0;

    while i < b.len() {
        if b[i] == b'{' {
            if i + 1 < b.len() && b[i + 1] == b'{' {
                i += 2;
                continue;
            }
            while i < b.len() && b[i] != b'}' {
                i += 1;
            }
            assert!(i < b.len(), "unclosed '{{'`' in log format string");
            count += 1;
            i += 1;
        } else if b[i] == b'}' {
            assert!(
                i + 1 < b.len() && b[i + 1] == b'}',
                "unmatched '}}' in log format string"
            );
            i += 2;
        } else {
            i += 1;
        }
    }
    count
}

/// Computes the exact byte length of a `.muos_log` entry (`fmt \0 file:line \0`).
pub const fn strtab_entry_len(fmt: &str, file: &str, line: u32) -> usize {
    fmt.len() + 1 + file.len() + 1 + decimal_len(line) + 1
}

const fn decimal_len(mut n: u32) -> usize {
    let mut digits = 1;
    while n >= 10 {
        n /= 10;
        digits += 1;
    }
    digits
}

/// Builds a `.muos_log` entry (`fmt \0 file:line \0`) into a `const` byte array.
pub const fn build_strtab_entry<const N: usize>(fmt: &str, file: &str, line: u32) -> [u8; N] {
    assert!(N == strtab_entry_len(fmt, file, line));
    let mut out = [0u8; N];
    let mut pos = 0;

    let fmt_b = fmt.as_bytes();
    let mut i = 0;
    while i < fmt_b.len() {
        out[pos] = fmt_b[i];
        pos += 1;
        i += 1;
    }
    out[pos] = 0;
    pos += 1;

    let file_b = file.as_bytes();
    i = 0;
    while i < file_b.len() {
        out[pos] = file_b[i];
        pos += 1;
        i += 1;
    }
    out[pos] = b':';
    pos += 1;

    let d_len = decimal_len(line);
    let mut val = line;
    let mut d = d_len;
    while d > 0 {
        d -= 1;
        out[pos + d] = b'0' + (val % 10) as u8;
        val /= 10;
    }
    pos += d_len;
    out[pos] = 0;
    out
}
