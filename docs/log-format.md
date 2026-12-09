## muos - Log format
Essentially two ways to log - direct text (formatted at log time) or deferred (formatted at read time). A log entry's header's `kind` distinguishes between the two.

### Formats overview
Three formats are involved, only two of which are ABI:

|format|what|dependencies|ABI?|
|-|-|-|-|
|submit|what a program passes to the log syscall: `(kind, level, flags, payload ptr/len)`|programs, `log!`|yes|
|ring record|how the kernel stores a record internally|kernel|NO; free to change|
|export record|what readers get (syscall for `dmesg`, binary console to a host decoder)|decoders|yes|

The kernel converts ring -> export on read, so the ring layout can be tight while the export layout stays wide and simple.

### Spec
#### Log levels
|level|value|
|-|-|
|(invalid)|0|
|error|1|
|warn|2|
|info|3|
|debug|4|
|trace|5|

#### Kinds
|kind|value|
|-|-|
|(invalid)|0|
|padding|1|
|text|2|
|deferred|3|
|(reserved)|4-7|

#### Ring record header (kernel-private)
All little-endian, unaligned reads (`from_le_bytes`).

|byte offset|field|meaning/req|=> width (bits)|
|-|-|-|-|
|0|`len`|whole record incl. header, unrounded. next record starts at `round_up(len, 4)`. `u16` so a bigger MAX_RECORD never forces a format change|16|
|2|`info`|`kind:3 \| level:3 \| truncated:1 \| (spare):1`|8|
|3|`cpu`|core that wrote the record (0 while single-core)|8|
|4|`tid`|full tid (slot in low bits, generation bits later). `0xFFFF` = kernel (0 is a real slot)|16|
|6|`ts_us`|µs since boot from TIMER0 (not `tick_count`: too coarse, wraps after 49 days). 48 bits = 8.9 years|48|
|12|payload|see below|-|

#### seq
The ring keeps `seq` (u64) counters in its metadata (`tail_seq` + record count), dropping the oldest record increments `tail_seq`.
- reader cursor = `(pos, seq)`
- lapped iff `cursor.seq < tail_seq`; `tail_seq - cursor.seq` records lost -> reset cursor to tail
- `u64` -> never wraps
- the export record carries `seq`, computed while walking

Valid only because all ring ops (writes and cursor reads) happen under one lock that excludes both cores - see [Concurrency](#concurrency).

#### Ring layout rules
- ring size is a multiple of 4; every record is rounded up to 4 -> space left before the end is always 0 or >= 4
- record doesn't fit before the end -> write a padding record (only `len` + `info` needed, i.e. 4 bytes) and wrap
- overwriting drops whole records, oldest first
- MAX_RECORD ~128 B; longer payloads are cut and `truncated` is set
- encode outside the lock, then commit (copy) inside it - lock hold time is bounded by one MAX_RECORD copy

#### Flags
- truncated - set by the kernel when it clamps a payload to MAX_PAYLOAD

#### Text payload
UTF-8 bytes, no terminator; length comes from `len`. Control bytes are escaped when rendered, not when stored.

#### Deferred payload
|field|width|meaning|
|-|-|-|
|`image`|32|first 4 bytes of the ELF's GNU build-id (`--build-id`). This is prepended by the kernel from `Thread` (set at spawn), not by the program. Needed because we reuse tid slots, so `tid` alone can't identify which ELF holds the strings|
|`id`|16|offset of the string table entry in the INFO section|
|args|-|`(tag: u8, value)*`|

Note: deliberately not in the record: the format string, presentation hints, file/line, arg count.

##### Arg tags
Tags are mandatory: a `macro_rules` macro can't see types, so the tag (from each type's `Encode` impl) is the only way type info reaches the decoder. They also let a decoder detect a wrong ELF (tags don't match placeholders) and dump raw args when there's no ELF at all.

|tag|type|value encoding|
|-|-|-|
|0x00|(invalid)|-|
|0x01-0x04|u8, u16, u32, u64|fixed-width LE|
|0x05-0x08|i8, i16, i32, i64|fixed-width LE|
|0x09|f32|LE|
|0x0A|bool|1 byte|
|0x0B|char|u32 LE|
|0x0C|str|`u8` len + UTF-8 bytes|
|0x0D|bytes|`u8` len + bytes|
|0x0E-0xFF|reserved|future (e.g. varint ints) - adding tags never breaks old records|

`usize`/`isize` are encoded as u32/i32.

##### Truncation
Records are atomic, so there are no short writes: the kernel caps at MAX_PAYLOAD and sets `truncated`. MAX_PAYLOAD is an ABI constant so the encoder can stop before splitting an arg. Decoders must still handle a payload ending mid-arg and render missing placeholders as `<?>`.

##### String table (INFO section `.muos_log`)
- not loaded (`(INFO)` section), stays in the ELF
- starts with a header: magic + format version -> also makes `id` 0 invalid
- entry: `fmt \0 file:line \0` (e.g. via `concat!(fmt, "\0", file!(), ":", line!(), "\0")`) - metadata here costs nothing at runtime
- presentation hints (`{:x}`, `{:08x}`, ...) are parsed from `fmt` by decoders; types come from tags
- linker script: `ASSERT(SIZEOF(.muos_log) <= 65536)` (`id` is `u16`)

Expected size: `log!("x={}", 5u32)` = 12 + 4 + 2 + 5 = 23 -> 24 B, vs ~30-80 B as text (~2-3.5x).

#### Export record (ABI)
Wide fields; on a binary wire each record is framed with rzCOBS (frame boundaries + resync, and it squeezes out the zero bytes of the wide fields). A text console just gets formatted lines.

|field|width|
|-|-|
|`seq`|64|
|`ts_us`|64|
|`tid`|16|
|`kind`|8|
|`level`|8|
|`flags`|8|
|`cpu`|8|
|`payload_len`|16|
|payload (deferred: includes `image`)|-|

rzCOBS is **not** used in the ring: dropping the oldest record would need a scan for `0x00` instead of a jump by `len`, the kernel would need to decode to read `len`/`level`, compressed size makes MAX_RECORD/truncation fuzzy, and text grows by 1/7 - all to save ~3-5 B per header.

### Concurrency
`cortex_m::interrupt::free` only masks the current core.
- ring ops go through the kernel lock abstraction: mask interrupts + cross-core lock. never a bare `interrupt::free`
- lock records its owner core: a fault handler that finds its own core holding the lock skips it and goes to raw panic output (HardFault/NMI aren't masked by PRIMASK - applies single-core too)
- timestamp is read inside the lock, so seq order and time order agree (TIMER0 is shared by both cores)
- panic: stop the other core, take the lock with a timeout, drain anyway on timeout; the drain sanity-checks `len`/`kind` to survive a torn record
