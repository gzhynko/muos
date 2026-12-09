use crate::types::{Kind, Level, MAX_PAYLOAD, MAX_RECORD, RING_HEADER_SIZE, flags};

#[inline]
pub const fn round_up_4(n: usize) -> usize {
    (n + 3) & !3
}

/// Unpacked 12-byte ring record header
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct Header {
    pub len: u16,
    pub kind: Kind,
    pub level: Level,
    pub truncated: bool,
    pub cpu: u8,
    pub tid: u16,
    pub ts_us: u64,
}

impl Header {
    #[inline]
    pub const fn pack_info(kind: Kind, level: Level, truncated: bool) -> u8 {
        (kind as u8 & 0x07) | ((level as u8 & 0x07) << 3) | ((truncated as u8) << 6)
    }

    pub const fn encode(&self) -> [u8; RING_HEADER_SIZE] {
        let len_b = self.len.to_le_bytes();
        let tid_b = self.tid.to_le_bytes();
        let ts_b = self.ts_us.to_le_bytes();
        [
            len_b[0],
            len_b[1],
            Self::pack_info(self.kind, self.level, self.truncated),
            self.cpu,
            tid_b[0],
            tid_b[1],
            ts_b[0],
            ts_b[1],
            ts_b[2],
            ts_b[3],
            ts_b[4],
            ts_b[5],
        ]
    }

    /// Decodes a header progressively (len + info first)
    pub fn decode_progressive(buf: &[u8]) -> Result<Self, ()> {
        let (prefix, rest) = buf.split_first_chunk::<3>().ok_or(())?;

        let len = u16::from_le_bytes([prefix[0], prefix[1]]);
        let info = prefix[2];
        let kind = Kind::try_from(info & 0x07)?;
        let truncated = (info & (1 << 6)) != 0;

        if kind == Kind::Padding {
            return Ok(Self::new_padding(len));
        }
        // not a padding, keep reading header

        let level = Level::try_from((info >> 3) & 0x07)?;
        let (body, _) = rest.split_first_chunk::<9>().ok_or(())?;

        let cpu = body[0];
        let tid = u16::from_le_bytes([body[1], body[2]]);
        let ts_us = u64::from_le_bytes([body[3], body[4], body[5], body[6], body[7], body[8], 0, 0]);

        Ok(Self {
            len,
            kind,
            level,
            truncated,
            cpu,
            tid,
            ts_us,
        })
    }

    pub fn validate_len(&self) -> bool {
        let min_len = if self.kind == Kind::Padding {
            4
        } else {
            RING_HEADER_SIZE
        };

        (self.len as usize) >= min_len && (self.len as usize) <= MAX_RECORD
    }

    pub fn new_padding(len: u16) -> Self {
        Self {
            len,
            kind: Kind::Padding,
            // below are unused for padding
            level: Level::Error,
            truncated: false,
            cpu: 0,
            tid: 0,
            ts_us: 0,
        }
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct Cursor {
    pub pos: usize,
    pub seq: u64,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct ReadMeta {
    pub seq: u64,
    pub ts_us: u64,
    pub tid: u16,
    pub kind: Kind,
    pub level: Level,
    pub flags: u8,
    pub cpu: u8,
    pub payload_len: usize,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum ReadError {
    Empty,
    Lapped { lost: u64 },
    Corrupt,
    BufferTooSmall,
}

pub struct Ring<const N: usize> {
    buf: [u8; N],
    head: usize,   // write offset (4byte aligned)
    tail: usize,   // oldest valid record offset (4byte aligned)
    len: usize,    // occupied bytes in ring (0, N]
    tail_seq: u64, // sequence number of record at tail
    count: u64,    // number of live non-padding records currently in ring
}

impl<const N: usize> Ring<N> {
    pub const fn new() -> Self {
        const {
            assert!(N >= MAX_RECORD, "ring capacity must be >= MAX_RECORD");
            assert!(N % 4 == 0, "ring capacity must be a multiple of 4");
        }

        Self {
            buf: [0; N],
            head: 0,
            tail: 0,
            len: 0,
            tail_seq: 0,
            count: 0,
        }
    }

    #[inline]
    pub const fn tail_cursor(&self) -> Cursor {
        Cursor {
            pos: self.tail,
            seq: self.tail_seq,
        }
    }

    #[inline]
    pub const fn head_cursor(&self) -> Cursor {
        Cursor {
            pos: self.head,
            seq: self.tail_seq + self.count,
        }
    }

    /// Appends a record composed of `parts`, clamping total payload to `MAX_PAYLOAD`.
    pub fn push(
        &mut self,
        kind: Kind,
        level: Level,
        mut caller_flags: u8,
        cpu: u8,
        tid: u16,
        ts_us: u64,
        parts: &[&[u8]],
    ) {
        debug_assert!(kind != Kind::Padding);

        let total_in: usize = parts.iter().map(|p| p.len()).sum();
        let payload_len = if total_in > MAX_PAYLOAD {
            caller_flags |= flags::TRUNCATED;
            MAX_PAYLOAD
        } else {
            total_in
        };

        let raw_len = RING_HEADER_SIZE + payload_len;
        let slot_len = round_up_4(raw_len);

        // If the record doesn't fit before the end of the buffer, insert a padding record and wrap.
        let space_to_end = N - self.head;
        if space_to_end < slot_len {
            self.ensure_free(space_to_end);
            let pad_hdr = Header::new_padding(space_to_end as u16).encode();
            self.buf[self.head..self.head + 4].copy_from_slice(&pad_hdr[..4]);
            self.head = 0;
            self.len += space_to_end;
        }

        self.ensure_free(slot_len);

        let hdr = Header {
            len: raw_len as u16,
            kind,
            level,
            truncated: (caller_flags & flags::TRUNCATED) != 0,
            cpu,
            tid,
            ts_us,
        }
        .encode();

        let mut cursor = self.head;
        self.buf[cursor..cursor + RING_HEADER_SIZE].copy_from_slice(&hdr);
        cursor += RING_HEADER_SIZE;

        let mut rem = payload_len;
        for part in parts {
            if rem == 0 {
                break;
            }
            let take = part.len().min(rem);
            self.buf[cursor..cursor + take].copy_from_slice(&part[..take]);
            cursor += take;
            rem -= take;
        }

        // Zero any alignment padding bytes at the tail of the slot.
        let pad_bytes = slot_len - raw_len;
        if pad_bytes > 0 {
            self.buf[cursor..cursor + pad_bytes].fill(0);
        }

        self.head = (self.head + slot_len) % N;
        self.len += slot_len;
        self.count += 1;
    }

    fn ensure_free(&mut self, needed: usize) {
        while N - self.len < needed {
            let (hdr, slot_len) = self.get_header_and_validate(self.tail).expect("corrupt ring: corrupt header at tail");

            self.tail = (self.tail + slot_len) % N;
            self.len -= slot_len;
            if hdr.kind != Kind::Padding {
                if self.count == 0 {
                    panic!("corrupt ring: non-padding record but count is 0");
                }
                self.tail_seq += 1;
                self.count -= 1;
            }
        }
    }

    /// Reads the next record at `cursor`, copying its payload into `out` and advancing `cursor`.
    pub fn read(&self, cursor: &mut Cursor, out: &mut [u8]) -> Result<ReadMeta, ReadError> {
        if cursor.seq < self.tail_seq {
            let lost = self.tail_seq - cursor.seq;
            *cursor = self.tail_cursor();
            return Err(ReadError::Lapped { lost });
        }

        let head_seq = self.tail_seq + self.count;
        if cursor.seq >= head_seq {
            return Err(ReadError::Empty);
        }

        if cursor.seq == self.tail_seq {
            cursor.pos = self.tail;
        }

        loop {
            if cursor.pos >= N || cursor.pos % 4 != 0 {
                // corrupt cursor state; snap to tail
                *cursor = self.tail_cursor();
                return Err(ReadError::Corrupt);
            }

            let (hdr, slot_len) = self.get_header_and_validate(cursor.pos)?;

            if hdr.kind == Kind::Padding {
                cursor.pos = (cursor.pos + slot_len) % N;
                continue;
            }

            let payload_len = (hdr.len as usize).saturating_sub(RING_HEADER_SIZE);
            if out.len() < payload_len {
                return Err(ReadError::BufferTooSmall);
            }

            let p_start = cursor.pos + RING_HEADER_SIZE;
            out[..payload_len].copy_from_slice(&self.buf[p_start..p_start + payload_len]);

            let seq = cursor.seq;
            cursor.pos = (cursor.pos + slot_len) % N;
            cursor.seq += 1;

            return Ok(ReadMeta {
                seq,
                ts_us: hdr.ts_us,
                tid: hdr.tid,
                kind: hdr.kind,
                level: hdr.level,
                flags: if hdr.truncated { flags::TRUNCATED } else { 0 },
                cpu: hdr.cpu,
                payload_len,
            });
        }
    }

    /// Tolerant walk for panic/crash dumps: inspects `len` and `kind` at every step,
    /// skipping padding and halting cleanly on corrupt headers rather than panicking.
    pub fn drain_tolerant<F: FnMut(ReadMeta, &[u8])>(&self, mut on_record: F) {
        let mut pos = self.tail;
        let mut visited = 0usize;
        let mut seq = self.tail_seq;

        while visited < self.len && pos + 4 <= N && pos % 4 == 0 {
            let Ok((hdr, slot_len)) = self.get_header_and_validate(pos) else {
                break;
            };
            if visited + slot_len > self.len {
                break;
            }

            if hdr.kind != Kind::Padding {
                let payload_len = (hdr.len as usize) - RING_HEADER_SIZE;
                let payload = &self.buf[pos + RING_HEADER_SIZE..pos + (hdr.len as usize)];
                on_record(
                    ReadMeta {
                        seq,
                        ts_us: hdr.ts_us,
                        tid: hdr.tid,
                        kind: hdr.kind,
                        level: hdr.level,
                        flags: if hdr.truncated { flags::TRUNCATED } else { 0 },
                        cpu: hdr.cpu,
                        payload_len,
                    },
                    payload,
                );
                seq += 1;
            }
            pos = (pos + slot_len) % N;
            visited += slot_len;
        }
    }

    fn get_header_and_validate(&self, pos: usize) -> Result<(Header, usize), ReadError> {
        let hdr_cursor = &self.buf[pos..];
        let hdr = Header::decode_progressive(hdr_cursor).map_err(|_| ReadError::Corrupt)?;
        // ensure header's claimed len is within [min_len, MAX_RECORD]
        hdr.validate_len().ok_or(ReadError::Corrupt)?;

        let slot_len = round_up_4(hdr.len as usize);

        // must not exceed end of the buffer + claimed len must fit inside buffer
        if pos + slot_len > N || slot_len > self.len {
            return Err(ReadError::Corrupt);
        }

        if hdr.kind == Kind::Padding {
            // padding cannot be at pos 0
            if pos == 0 {
                return Err(ReadError::Corrupt);
            }
            // padding must run until the end of the ring buf
            if pos + slot_len != N {
                return Err(ReadError::Corrupt);
            }
        }

        Ok((hdr, slot_len))
    }
}

#[cfg(test)]
mod tests;
