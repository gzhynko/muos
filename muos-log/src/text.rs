use core::fmt::{self, Write};

pub fn render_char<W: Write>(out: &mut W, ch: char) -> fmt::Result {
    match ch {
        '\n' => out.write_str("\\n")?,
        '\r' => out.write_str("\\r")?,
        '\t' => out.write_str("\\t")?,
        '\0' => out.write_str("\\0")?,
        '\\' => out.write_str("\\\\")?,
        c if c.is_control() => write!(out, "\\u{{{:x}}}", c as u32)?,
        c => out.write_char(c)?,
    }
    Ok(())
}

/// Renders a UTF-8 text payload, control characters escaped
pub fn render_text<W: Write>(out: &mut W, bytes: &[u8]) -> fmt::Result {
    for chunk in bytes.utf8_chunks() {
        for ch in chunk.valid().chars() {
            render_char(out, ch)?;
        }
        for &bad in chunk.invalid() {
            write!(out, "\\x{:02x}", bad)?;
        }
    }
    Ok(())
}