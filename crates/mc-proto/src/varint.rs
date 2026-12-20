//! VarInt / VarLong encoding used everywhere in the protocol.

use crate::{ProtoError, Result};

/// Reads a VarInt from `bytes` starting at `*pos`.
pub fn read_varint(bytes: &[u8], pos: &mut usize) -> Result<i32> {
    let mut value: u32 = 0;
    let mut shift = 0u32;
    loop {
        let byte = *bytes.get(*pos).ok_or(ProtoError::Malformed("truncated varint"))?;
        *pos += 1;
        value |= ((byte & 0x7F) as u32) << shift;
        if byte & 0x80 == 0 {
            return Ok(value as i32);
        }
        shift += 7;
        if shift >= 35 {
            return Err(ProtoError::Malformed("varint too long"));
        }
    }
}

/// Reads a VarLong from `bytes` starting at `*pos`.
pub fn read_varlong(bytes: &[u8], pos: &mut usize) -> Result<i64> {
    let mut value: u64 = 0;
    let mut shift = 0u32;
    loop {
        let byte = *bytes.get(*pos).ok_or(ProtoError::Malformed("truncated varlong"))?;
        *pos += 1;
        value |= ((byte & 0x7F) as u64) << shift;
        if byte & 0x80 == 0 {
            return Ok(value as i64);
        }
        shift += 7;
        if shift >= 70 {
            return Err(ProtoError::Malformed("varlong too long"));
        }
    }
}

/// Number of bytes a VarInt occupies on the wire.
pub fn varint_len(value: i32) -> usize {
    let v = value as u32;
    if v & 0xFFFF_FF80 == 0 {
        1
    } else if v & 0xFFFF_C000 == 0 {
        2
    } else if v & 0xFFE0_0000 == 0 {
        3
    } else if v & 0xF000_0000 == 0 {
        4
    } else {
        5
    }
}

/// Appends a VarInt to `out`.
pub fn write_varint(out: &mut Vec<u8>, value: i32) {
    let mut v = value as u32;
    loop {
        if v & !0x7F == 0 {
            out.push(v as u8);
            return;
        }
        out.push(((v & 0x7F) | 0x80) as u8);
        v >>= 7;
    }
}

/// Appends a VarLong to `out`.
pub fn write_varlong(out: &mut Vec<u8>, value: i64) {
    let mut v = value as u64;
    loop {
        if v & !0x7F == 0 {
            out.push(v as u8);
            return;
        }
        out.push(((v & 0x7F) | 0x80) as u8);
        v >>= 7;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        for v in [0, 1, 127, 128, 255, 300, 25565, -1, i32::MAX, i32::MIN] {
            let mut buf = Vec::new();
            write_varint(&mut buf, v);
            assert_eq!(buf.len(), varint_len(v), "length mismatch for {v}");
            let mut pos = 0;
            assert_eq!(read_varint(&buf, &mut pos).unwrap(), v);
            assert_eq!(pos, buf.len());
        }
    }
}
