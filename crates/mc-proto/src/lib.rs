//! Wire-level implementation of the Minecraft Java Edition 1.8.x protocol
//! (protocol version 47): varints, packet buffers, framing/compression,
//! AES-CFB8 encryption, the RSA handshake and the packet definitions the
//! client needs.
//!
//! Everything here is transport-only: no game logic lives in this crate so the
//! tick loop can stay allocation-light and deterministic.

pub mod buffer;
pub mod crypto;
pub mod net;
pub mod packet;
pub mod varint;

pub use buffer::{Reader, Writer};
pub use packet::{Clientbound, Serverbound};

/// Protocol version spoken by the 1.8.x family.
pub const PROTOCOL_VERSION: i32 = 47;

/// Default TCP port of a Minecraft server.
pub const DEFAULT_PORT: u16 = 25565;

#[derive(Debug, thiserror::Error)]
pub enum ProtoError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("malformed packet: {0}")]
    Malformed(&'static str),
    #[error("string too long: {0} > {1}")]
    StringTooLong(usize, usize),
    #[error("unexpected packet id 0x{0:02x}")]
    UnknownPacket(i32),
    #[error("crypto: {0}")]
    Crypto(String),
    #[error("connection closed")]
    Closed,
}

pub type Result<T> = std::result::Result<T, ProtoError>;
