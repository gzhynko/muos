use crate::ring::ReadMeta;
use crate::types::{Kind, Level};

pub const EXPORT_HEADER_SIZE: usize = 24;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct ExportHeader {
    pub seq: u64,
    pub ts_us: u64,
    pub tid: u16,
    pub kind: Kind,
    pub level: Level,
    pub flags: u8,
    pub cpu: u8,
    pub payload_len: u16,
}

impl ExportHeader {
    #[inline]
    pub const fn from_meta(meta: ReadMeta) -> Self {
        Self {
            seq: meta.seq,
            ts_us: meta.ts_us,
            tid: meta.tid,
            kind: meta.kind,
            level: meta.level,
            flags: meta.flags,
            cpu: meta.cpu,
            payload_len: meta.payload_len as u16,
        }
    }

    pub const fn encode(&self) -> [u8; EXPORT_HEADER_SIZE] {
        let seq = self.seq.to_le_bytes();
        let ts = self.ts_us.to_le_bytes();
        let tid = self.tid.to_le_bytes();
        let plen = self.payload_len.to_le_bytes();

        [
            seq[0], seq[1], seq[2], seq[3], seq[4], seq[5], seq[6], seq[7],
            ts[0], ts[1], ts[2], ts[3], ts[4], ts[5], ts[6], ts[7],
            tid[0], tid[1],
            self.kind as u8,
            self.level as u8,
            self.flags,
            self.cpu,
            plen[0], plen[1],
        ]
    }

    pub fn decode(buf: &[u8]) -> Result<Self, ()> {
        if buf.len() < EXPORT_HEADER_SIZE {
            return Err(());
        }
        let seq = u64::from_le_bytes(buf[0..8].try_into().unwrap());
        let ts_us = u64::from_le_bytes(buf[8..16].try_into().unwrap());
        let tid = u16::from_le_bytes(buf[16..18].try_into().unwrap());
        let kind = Kind::try_from(buf[18])?;
        let level = Level::try_from(buf[19])?;
        let flags = buf[20];
        let cpu = buf[21];
        let payload_len = u16::from_le_bytes(buf[22..24].try_into().unwrap());

        Ok(Self {
            seq,
            ts_us,
            tid,
            kind,
            level,
            flags,
            cpu,
            payload_len,
        })
    }
}

/// Encodes an export header + payload into `dst`, returning total bytes written.
pub fn encode_export_record(meta: ReadMeta, payload: &[u8], dst: &mut [u8]) -> Result<usize, ()> {
    let total = EXPORT_HEADER_SIZE + payload.len();
    if dst.len() < total {
        return Err(());
    }
    let hdr = ExportHeader {
        payload_len: payload.len() as u16,
        ..ExportHeader::from_meta(meta)
    };
    dst[..EXPORT_HEADER_SIZE].copy_from_slice(&hdr.encode());
    dst[EXPORT_HEADER_SIZE..total].copy_from_slice(payload);
    Ok(total)
}

/// Decodes a complete export record from a deframed buffer (TODO: rzCOBS)
pub fn decode_export_record(buf: &[u8]) -> Result<(ExportHeader, &[u8]), ()> {
    let hdr = ExportHeader::decode(buf)?;
    let end = EXPORT_HEADER_SIZE + hdr.payload_len as usize;
    if buf.len() < end {
        return Err(());
    }
    Ok((hdr, &buf[EXPORT_HEADER_SIZE..end]))
}
