/// Maximum total ring record size in bytes (including the 12-byte header).
pub const MAX_RECORD: usize = 128;
/// Ring record header size in bytes.
pub const RING_HEADER_SIZE: usize = 12;
/// Maximum payload bytes stored in a single ring record.
pub const MAX_PAYLOAD: usize = MAX_RECORD - RING_HEADER_SIZE; // 116 bytes

/// ELF INFO section name holding the deferred log string table.
pub const SECTION_NAME: &str = ".muos_log";
/// String table header magic (`"MLOG"`).
pub const STRTAB_MAGIC: [u8; 4] = *b"MLOG";
/// String table format version.
pub const STRTAB_VERSION: u16 = 1;
/// Total string table header size (4-byte magic + 2-byte version), making `id == 0` invalid.
pub const STRTAB_HEADER_SIZE: usize = 6;

/// Kernel TID sentinel value.
pub const TID_KERNEL: u16 = 0xFFFF;

#[repr(u8)]
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Level {
    Error = 1,
    Warn = 2,
    Info = 3,
    Debug = 4,
    Trace = 5,
}

impl TryFrom<u8> for Level {
    type Error = ();

    #[inline]
    fn try_from(val: u8) -> Result<Self, <Level as TryFrom<u8>>::Error> { // the ugly TryFrom Error access is needed because Level::Error in the enum is a thing
        match val {
            1 => Ok(Self::Error),
            2 => Ok(Self::Warn),
            3 => Ok(Self::Info),
            4 => Ok(Self::Debug),
            5 => Ok(Self::Trace),
            _ => Err(()),
        }
    }
}

#[repr(u8)]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Kind {
    Padding = 1,
    Text = 2,
    Deferred = 3,
}

impl TryFrom<u8> for Kind {
    type Error = ();

    #[inline]
    fn try_from(val: u8) -> Result<Self, Self::Error> {
        match val {
            1 => Ok(Self::Padding),
            2 => Ok(Self::Text),
            3 => Ok(Self::Deferred),
            _ => Err(()),
        }
    }
}

pub mod flags {
    /// Payload was clamped by the encoder or kernel.
    pub const TRUNCATED: u8 = 1 << 0;
}

pub mod tags {
    pub const INVALID: u8 = 0x00;
    pub const U8: u8 = 0x01;
    pub const U16: u8 = 0x02;
    pub const U32: u8 = 0x03;
    pub const U64: u8 = 0x04;
    pub const I8: u8 = 0x05;
    pub const I16: u8 = 0x06;
    pub const I32: u8 = 0x07;
    pub const I64: u8 = 0x08;
    pub const F32: u8 = 0x09;
    pub const BOOL: u8 = 0x0A;
    pub const CHAR: u8 = 0x0B;
    pub const STR: u8 = 0x0C;
    pub const BYTES: u8 = 0x0D;
}
