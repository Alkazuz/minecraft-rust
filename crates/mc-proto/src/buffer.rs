//! Packet reading/writing primitives: a zero-copy reader over a received
//! frame and a growable writer that produces frames.

use crate::varint::{read_varint, write_varint};
use crate::{ProtoError, Result};

/// Cursor over a received packet payload (everything after the packet id).
#[derive(Clone)]
pub struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    pub fn position(&self) -> usize {
        self.pos
    }

    /// The full backing slice (used to copy raw sub-structures verbatim).
    pub fn buffer_slice(&self) -> &'a [u8] {
        self.buf
    }

    pub fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }

    pub fn is_empty(&self) -> bool {
        self.remaining() == 0
    }

    pub fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or(ProtoError::Malformed("length overflow"))?;
        if end > self.buf.len() {
            return Err(ProtoError::Malformed("truncated payload"));
        }
        let slice = &self.buf[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    pub fn skip(&mut self, n: usize) -> Result<()> {
        self.take(n).map(|_| ())
    }

    pub fn read_u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    pub fn read_bool(&mut self) -> Result<bool> {
        Ok(self.read_u8()? != 0)
    }

    pub fn read_i8(&mut self) -> Result<i8> {
        Ok(self.read_u8()? as i8)
    }

    pub fn read_i16(&mut self) -> Result<i16> {
        let b = self.take(2)?;
        Ok(i16::from_be_bytes([b[0], b[1]]))
    }

    pub fn read_u16(&mut self) -> Result<u16> {
        Ok(self.read_i16()? as u16)
    }

    pub fn read_i32(&mut self) -> Result<i32> {
        let b = self.take(4)?;
        Ok(i32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub fn read_i64(&mut self) -> Result<i64> {
        let b = self.take(8)?;
        Ok(i64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
    }

    pub fn read_f32(&mut self) -> Result<f32> {
        Ok(f32::from_bits(self.read_i32()? as u32))
    }

    pub fn read_f64(&mut self) -> Result<f64> {
        Ok(f64::from_bits(self.read_i64()? as u64))
    }

    pub fn read_varint(&mut self) -> Result<i32> {
        // The varint decoder works on the slice tail; keep `pos` authoritative.
        let mut local = 0usize;
        let value = read_varint(&self.buf[self.pos..], &mut local)?;
        self.pos += local;
        Ok(value)
    }

    pub fn read_varlong(&mut self) -> Result<i64> {
        let mut local = 0usize;
        let value = crate::varint::read_varlong(&self.buf[self.pos..], &mut local)?;
        self.pos += local;
        Ok(value)
    }

    /// VarInt-prefixed UTF-8 string. `max` follows the vanilla per-field limits
    /// (32767 for chat, 16 for usernames, ...).
    pub fn read_string(&mut self, max_chars: usize) -> Result<String> {
        let len_bytes = self.read_varint()?;
        if len_bytes < 0 {
            return Err(ProtoError::Malformed("negative string length"));
        }
        // UTF-8 can take up to 3 bytes per BMP char; the vanilla limit is in
        // chars but the wire length is in bytes. Reject absurd sizes early.
        if len_bytes as usize > max_chars * 3 + 3 {
            return Err(ProtoError::StringTooLong(len_bytes as usize, max_chars * 3));
        }
        let raw = self.take(len_bytes as usize)?;
        let s = std::str::from_utf8(raw).map_err(|_| ProtoError::Malformed("invalid utf-8"))?;
        if s.chars().count() > max_chars {
            return Err(ProtoError::StringTooLong(s.chars().count(), max_chars));
        }
        Ok(s.to_string())
    }

    /// Block position packed as `x(26) y(12) z(26)`.
    pub fn read_position(&mut self) -> Result<(i32, i32, i32)> {
        let v = self.read_i64()? as u64;
        let x = (v >> 38) as i32;
        let y = ((v >> 26) & 0xFFF) as i32;
        let z = (v & 0x3FF_FFFF) as i32;
        // Sign extension of the 26-bit fields.
        let x = if x >= 1 << 25 { x - (1 << 26) } else { x };
        let y = if y >= 1 << 11 { y - (1 << 12) } else { y };
        let z = if z >= 1 << 25 { z - (1 << 26) } else { z };
        Ok((x, y, z))
    }

    pub fn read_uuid(&mut self) -> Result<uuid::Uuid> {
        let b = self.take(16)?;
        let mut arr = [0u8; 16];
        arr.copy_from_slice(b);
        Ok(uuid::Uuid::from_bytes(arr))
    }

    /// Reads the rest of the payload.
    pub fn read_rest(&mut self) -> &'a [u8] {
        let rest = &self.buf[self.pos..];
        self.pos = self.buf.len();
        rest
    }
}

/// Growable packet writer. `buf` holds the frame body (id + payload) until the
/// framing layer prefixes it.
#[derive(Default, Clone)]
pub struct Writer {
    pub buf: Vec<u8>,
}

impl Writer {
    pub fn new() -> Self {
        Self { buf: Vec::new() }
    }

    pub fn with_capacity(cap: usize) -> Self {
        Self { buf: Vec::with_capacity(cap) }
    }

    pub fn len(&self) -> usize {
        self.buf.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    pub fn write_u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    pub fn write_bool(&mut self, v: bool) {
        self.buf.push(v as u8);
    }

    pub fn write_i8(&mut self, v: i8) {
        self.buf.push(v as u8);
    }

    pub fn write_i16(&mut self, v: i16) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    pub fn write_i32(&mut self, v: i32) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    pub fn write_i64(&mut self, v: i64) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    // The Java protocol is big-endian for every fixed-width number, floats
    // included. Little-endian here would corrupt every position packet.
    pub fn write_f32(&mut self, v: f32) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    pub fn write_f64(&mut self, v: f64) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    pub fn write_varint(&mut self, v: i32) {
        write_varint(&mut self.buf, v);
    }

    pub fn write_string(&mut self, s: &str) {
        let bytes = s.as_bytes();
        self.write_varint(bytes.len() as i32);
        self.buf.extend_from_slice(bytes);
    }

    pub fn write_bytes(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    pub fn write_position(&mut self, x: i32, y: i32, z: i32) {
        let v = (((x as i64) & 0x3FF_FFFF) << 38)
            | (((y as i64) & 0xFFF) << 26)
            | ((z as i64) & 0x3FF_FFFF);
        self.write_i64(v);
    }
}
