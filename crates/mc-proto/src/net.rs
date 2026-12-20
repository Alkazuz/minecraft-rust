//! Blocking network thread: owns the socket, the cipher state and the
//! compression threshold. The game thread only sees decoded packets and can
//! push outgoing packets through a channel, so the tick loop never blocks on
//! I/O.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;

use crate::crypto::{self, StreamDecryptor, StreamEncryptor};
use crate::packet::{Clientbound, Serverbound};
use crate::varint::{read_varint, write_varint};
use crate::{ProtoError, Result, PROTOCOL_VERSION};

/// World state the socket can be in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Status,
    Login,
    Play,
}

/// Everything the game thread can learn from the network.
#[derive(Debug, Clone)]
pub enum NetEvent {
    /// Raw JSON from a server-list ping.
    StatusJson(String),
    CompressionSet(i32),
    LoggedIn { uuid: String, username: String },
    Packet(Clientbound),
    Disconnected(String),
}

/// Cheap, cloneable handle used by the game thread.
pub struct NetworkHandle {
    outbox: Sender<Vec<u8>>,
    alive: Arc<AtomicBool>,
}

impl NetworkHandle {
    /// Queues a packet for the writer thread.
    pub fn send(&self, packet: Serverbound) {
        let mut body = Vec::with_capacity(32);
        packet.encode(&mut body);
        let _ = self.outbox.send(body);
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Relaxed)
    }

    pub fn disconnect(&self) {
        self.alive.store(false, Ordering::Relaxed);
    }
}

struct Framed {
    stream: TcpStream,
    encryptor: Option<StreamEncryptor>,
    decryptor: Option<StreamDecryptor>,
    threshold: Option<usize>,
}

impl Framed {
    fn read_u8(&mut self) -> Result<u8> {
        let mut b = [0u8; 1];
        self.stream.read_exact(&mut b)?;
        if let Some(c) = self.decryptor.as_mut() {
            c.apply(&mut b);
        }
        Ok(b[0])
    }

    fn read_varint(&mut self) -> Result<i32> {
        let mut value: u32 = 0;
        let mut shift = 0;
        loop {
            let byte = self.read_u8()?;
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

    fn read_frame(&mut self) -> Result<Vec<u8>> {
        let length = self.read_varint()?;
        if length < 0 || length > 2 * 1024 * 1024 {
            return Err(ProtoError::Malformed("bad frame length"));
        }
        let mut payload = vec![0u8; length as usize];
        self.stream.read_exact(&mut payload)?;
        if let Some(c) = self.decryptor.as_mut() {
            c.apply(&mut payload);
        }

        if self.threshold.is_some() {
            let mut pos = 0;
            let data_length = read_varint(&payload, &mut pos)?;
            if data_length == 0 {
                return Ok(payload[pos..].to_vec());
            }
            if data_length < 0 {
                return Err(ProtoError::Malformed("negative uncompressed length"));
            }
            let mut out = Vec::with_capacity(data_length as usize);
            ZlibDecoder::new(&payload[pos..]).read_to_end(&mut out)?;
            Ok(out)
        } else {
            Ok(payload)
        }
    }

    fn write_packet(&mut self, body: &[u8]) -> Result<()> {
        let mut inner = Vec::with_capacity(body.len() + 8);
        match self.threshold {
            Some(threshold) if body.len() >= threshold => {
                write_varint(&mut inner, body.len() as i32);
                let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
                encoder.write_all(body)?;
                inner.extend_from_slice(&encoder.finish()?);
            }
            Some(_) => {
                write_varint(&mut inner, 0);
                inner.extend_from_slice(body);
            }
            None => inner.extend_from_slice(body),
        }

        let mut frame = Vec::with_capacity(inner.len() + 5);
        write_varint(&mut frame, inner.len() as i32);
        frame.extend_from_slice(&inner);
        if let Some(c) = self.encryptor.as_mut() {
            c.apply(&mut frame);
        }
        self.stream.write_all(&frame)?;
        Ok(())
    }
}

/// Splits `[id][payload]` into a decoded packet.
fn decode_packet(state: State, body: &[u8]) -> Result<Clientbound> {
    let mut pos = 0;
    let id = read_varint(body, &mut pos)?;
    let mut reader = crate::buffer::Reader::new(&body[pos..]);
    match state {
        State::Login => Clientbound::parse_login(id, &mut reader),
        State::Play => Clientbound::parse_play(id, &mut reader),
        State::Status => Ok(Clientbound::Unknown { id, payload: reader.read_rest().to_vec() }),
    }
}

/// Connects, logs in and then streams play packets into `events`.
///
/// `status_only` performs a server-list ping instead of a login and then
/// closes the connection.
pub fn spawn(
    host: String,
    port: u16,
    username: String,
    status_only: bool,
    events: Sender<NetEvent>,
) -> NetworkHandle {
    let (outbox, inbox): (Sender<Vec<u8>>, Receiver<Vec<u8>>) = channel();
    let alive = Arc::new(AtomicBool::new(true));
    let alive_thread = alive.clone();

    std::thread::Builder::new()
        .name("mc-net".into())
        .spawn(move || {
            let result = run(host, port, username, status_only, &events, &inbox, &alive_thread);
            alive_thread.store(false, Ordering::Relaxed);
            if let Err(err) = result {
                let _ = events.send(NetEvent::Disconnected(err.to_string()));
            }
        })
        .expect("spawn net thread");

    NetworkHandle { outbox, alive }
}

fn run(
    host: String,
    port: u16,
    username: String,
    status_only: bool,
    events: &Sender<NetEvent>,
    inbox: &Receiver<Vec<u8>>,
    alive: &Arc<AtomicBool>,
) -> Result<()> {
    let stream = TcpStream::connect((host.as_str(), port))?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(Duration::from_millis(500)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;

    let mut framed = Framed { stream, encryptor: None, decryptor: None, threshold: None };
    // --- handshake -------------------------------------------------------
    let mut state = if status_only { State::Status } else { State::Login };
    let next_state = if status_only { 1 } else { 2 };
    let mut body = Vec::new();
    Serverbound::Handshake {
        protocol: PROTOCOL_VERSION,
        host: host.clone(),
        port,
        next_state,
    }
    .encode(&mut body);
    framed.write_packet(&body)?;

    if status_only {
        let mut body = Vec::new();
        Serverbound::StatusRequest.encode(&mut body);
        framed.write_packet(&body)?;
    } else {
        let mut body = Vec::new();
        Serverbound::LoginStart(username.clone()).encode(&mut body);
        framed.write_packet(&body)?;
    }

    loop {
        if !alive.load(Ordering::Relaxed) {
            return Ok(());
        }

        // Drain outgoing packets.
        while let Ok(body) = inbox.try_recv() {
            framed.write_packet(&body)?;
        }

        let frame = match framed.read_frame() {
            Ok(f) => f,
            Err(ProtoError::Io(e))
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(e) => return Err(e),
        };

        if status_only {
            let mut pos = 0;
            let id = read_varint(&frame, &mut pos)?;
            let mut reader = crate::buffer::Reader::new(&frame[pos..]);
            match id {
                0x00 => {
                    let json = reader.read_string(32767)?;
                    let _ = events.send(NetEvent::StatusJson(json));
                    let mut body = Vec::new();
                    Serverbound::StatusPing(0).encode(&mut body);
                    framed.write_packet(&body)?;
                }
                0x01 => return Ok(()),
                _ => {}
            }
            continue;
        }

        // Login-state packets are handled here because they mutate the
        // transport itself.
        if state == State::Login {
            let mut pos = 0;
            let id = read_varint(&frame, &mut pos)?;
            let mut reader = crate::buffer::Reader::new(&frame[pos..]);
            match Clientbound::parse_login(id, &mut reader)? {
                Clientbound::SetCompression(_threshold) => {
                    // The login-state SetCompression has no body once decoded.
                    // Re-read the threshold from the frame.
                    let mut p2 = 0;
                    let _ = read_varint(&frame, &mut p2)?;
                    let mut r2 = crate::buffer::Reader::new(&frame[p2..]);
                    let threshold = r2.read_varint()?;
                    let _ = events.send(NetEvent::CompressionSet(threshold));
                    if threshold >= 0 {
                        framed.threshold = Some(threshold as usize);
                    }
                }
                Clientbound::EncryptionRequest { server_id, public_key, verify_token } => {
                    let secret = crypto::generate_secret();
                    let encrypted_secret = crypto::rsa_encrypt(&public_key, &secret)?;
                    let encrypted_token = crypto::rsa_encrypt(&public_key, &verify_token)?;
                    let mut body = Vec::new();
                    Serverbound::EncryptionResponse {
                        shared_secret: encrypted_secret,
                        verify_token: encrypted_token,
                    }
                    .encode(&mut body);

                    // The response itself still travels in the clear; the very
                    // next bytes in both directions are AES-CFB8.
                    let mut frame = Vec::with_capacity(body.len() + 5);
                    write_varint(&mut frame, body.len() as i32);
                    frame.extend_from_slice(&body);
                    framed.stream.write_all(&frame)?;

                    let (enc, dec) = crypto::new_ciphers(&secret);
                    framed.encryptor = Some(enc);
                    framed.decryptor = Some(dec);
                    log::info!(
                        "server requested encryption (server id {server_id:?}, session hash {})",
                        crypto::server_hash(&server_id, &secret, &public_key)
                    );
                }
                Clientbound::Disconnect(reason) => {
                    return Err(ProtoError::Crypto(reason));
                }
                Clientbound::LoginSuccess { uuid, username } => {
                    state = State::Play;
                    let _ = events.send(NetEvent::LoggedIn { uuid, username });
                }
                Clientbound::Unknown { .. } => {}
                other => {
                    log::debug!("login packet ignored: {other:?}");
                }
            }
            continue;
        }

        match decode_packet(state, &frame) {
            Ok(Clientbound::Disconnect(reason)) => {
                let _ = events.send(NetEvent::Disconnected(reason));
                return Ok(());
            }
            Ok(packet) => {
                if events.send(NetEvent::Packet(packet)).is_err() {
                    return Ok(());
                }
            }
            Err(e) => {
                let mut p = 0;
                let id = crate::varint::read_varint(&frame, &mut p).unwrap_or(-1);
                log::warn!("failed to decode packet 0x{id:02x} ({} bytes): {e}", frame.len());
            }
        }
    }
}
