//! Packet definitions for protocol 47 (Minecraft 1.8.x).
//!
//! Only the packets the client actually consumes are decoded into typed
//! values; anything else is passed through as `Clientbound::Unknown` so a
//! newer server cannot break us.

use crate::buffer::{Reader, Writer};
use crate::{ProtoError, Result};

/// Item stack as sent in 1.8 (`id == -1` means empty).
#[derive(Debug, Clone, PartialEq)]
pub struct Slot {
    pub item_id: i16,
    pub count: i8,
    pub damage: i16,
    pub nbt: Vec<u8>,
}

impl Default for Slot {
    fn default() -> Self {
        Self { item_id: -1, count: 0, damage: 0, nbt: Vec::new() }
    }
}

impl Slot {
    pub fn is_empty(&self) -> bool {
        self.item_id == -1
    }

    fn read(r: &mut Reader<'_>) -> Result<Slot> {
        let item_id = r.read_i16()?;
        if item_id == -1 {
            return Ok(Slot::default());
        }
        let count = r.read_i8()?;
        let damage = r.read_i16()?;
        let nbt = read_nbt_raw(r)?;
        Ok(Slot { item_id, count, damage, nbt })
    }
}

/// Reads an NBT tag and returns the raw bytes (we keep them untouched so the
/// payload can be re-sent when the player moves items).
fn read_nbt_raw(r: &mut Reader<'_>) -> Result<Vec<u8>> {
    let start = r.position();
    if r.read_u8()? == 0 {
        let mut v = Vec::new();
        v.extend_from_slice(&r.buffer_slice()[start..start + 1]);
        return Ok(v);
    }
    // Re-read the type byte, then skip the named payload recursively.
    let mut probe = Reader::new(r.buffer_slice());
    probe.skip(start)?;
    skip_tag_payload(&mut probe)?;
    let end = probe.position();
    Ok(r.buffer_slice()[start..end].to_vec())
}

fn skip_string(r: &mut Reader<'_>) -> Result<()> {
    let len = r.read_u16()? as usize;
    r.skip(len)
}

fn skip_tag_payload(r: &mut Reader<'_>) -> Result<()> {
    // Called with the cursor positioned on the tag *type* byte.
    let tag = r.read_u8()?;
    // Every named tag carries a name except TAG_End.
    if tag == 0 {
        return Ok(());
    }
    skip_string(r)?;
    skip_tag_body(r, tag)
}

fn skip_tag_body(r: &mut Reader<'_>, tag: u8) -> Result<()> {
    match tag {
        1 => r.skip(1),
        2 => r.skip(2),
        3 => r.skip(4),
        4 => r.skip(8),
        5 => r.skip(4),
        6 => r.skip(8),
        7 => {
            let len = r.read_i32()?;
            if len < 0 {
                return Err(ProtoError::Malformed("negative byte array"));
            }
            r.skip(len as usize)
        }
        8 => skip_string(r),
        9 => {
            let inner = r.read_u8()?;
            let len = r.read_i32()?;
            if len < 0 || len > 1 << 20 {
                return Err(ProtoError::Malformed("bad list length"));
            }
            for _ in 0..len {
                skip_tag_body(r, inner)?;
            }
            Ok(())
        }
        10 => loop {
            let inner = r.read_u8()?;
            if inner == 0 {
                return Ok(());
            }
            skip_string(r)?;
            skip_tag_body(r, inner)?;
        },
        11 => {
            let len = r.read_i32()?;
            if len < 0 || len > 1 << 20 {
                return Err(ProtoError::Malformed("bad int array length"));
            }
            r.skip(len as usize * 4)
        }
        _ => Err(ProtoError::Malformed("unknown nbt tag")),
    }
}

/// One entry of an `EntityMetadata` packet.
#[derive(Debug, Clone)]
pub enum MetaValue {
    Byte(i8),
    Short(i16),
    Int(i32),
    Float(f32),
    String(String),
    Slot(Slot),
    Vector([i32; 3]),
    Rotation([f32; 3]),
}

/// One chunk inside a `MapChunkBulk` packet.
#[derive(Debug, Clone)]
pub struct BulkChunk {
    pub x: i32,
    pub z: i32,
    pub primary_bit_mask: u16,
    pub data: Vec<u8>,
}

/// One changed block inside a `MultiBlockChange` packet.
#[derive(Debug, Clone, Copy)]
pub struct BlockChangeRecord {
    pub x: u8,
    pub y: u8,
    pub z: u8,
    pub block_state: u16,
}

#[derive(Debug, Clone)]
pub enum Clientbound {
    KeepAlive(i32),
    JoinGame {
        entity_id: i32,
        gamemode: u8,
        dimension: i8,
        difficulty: u8,
        max_players: u8,
        level_type: String,
        reduced_debug: bool,
    },
    Chat {
        message: String,
        position: u8,
    },
    TimeUpdate {
        world_age: i64,
        time_of_day: i64,
    },
    SpawnPosition {
        x: i32,
        y: i32,
        z: i32,
    },
    UpdateHealth {
        health: f32,
        food: i32,
        saturation: f32,
    },
    SetExperience {
        bar: f32,
        level: i32,
        total: i32,
    },
    Respawn {
        dimension: i32,
        difficulty: u8,
        gamemode: u8,
        level_type: String,
    },
    PlayerPosLook {
        x: f64,
        y: f64,
        z: f64,
        yaw: f32,
        pitch: f32,
        flags: u8,
    },
    HeldItemChange(i8),
    Animation {
        entity_id: i32,
        animation: u8,
    },
    SpawnPlayer {
        entity_id: i32,
        x: i32,
        y: i32,
        z: i32,
        yaw: u8,
        pitch: u8,
    },
    SpawnObject {
        entity_id: i32,
        object_type: i8,
        x: i32,
        y: i32,
        z: i32,
        yaw: u8,
        pitch: u8,
    },
    SpawnMob {
        entity_id: i32,
        mob_type: u8,
        x: i32,
        y: i32,
        z: i32,
        yaw: u8,
        pitch: u8,
        head_pitch: u8,
        vx: i16,
        vy: i16,
        vz: i16,
    },
    EntityVelocity {
        entity_id: i32,
        vx: i16,
        vy: i16,
        vz: i16,
    },
    DestroyEntities(Vec<i32>),
    EntityRelativeMove {
        entity_id: i32,
        dx: i8,
        dy: i8,
        dz: i8,
    },
    EntityLook {
        entity_id: i32,
        yaw: i8,
        pitch: i8,
    },
    EntityLookAndRelativeMove {
        entity_id: i32,
        dx: i8,
        dy: i8,
        dz: i8,
        yaw: i8,
        pitch: i8,
    },
    EntityTeleport {
        entity_id: i32,
        x: i32,
        y: i32,
        z: i32,
        yaw: i8,
        pitch: i8,
    },
    EntityHeadLook {
        entity_id: i32,
        head_yaw: i8,
    },
    EntityStatus {
        entity_id: i32,
        status: i8,
    },
    EntityMetadata {
        entity_id: i32,
        entries: Vec<(u8, MetaValue)>,
    },
    ChunkData {
        x: i32,
        z: i32,
        ground_up: bool,
        primary_bit_mask: u16,
        data: Vec<u8>,
    },
    MultiBlockChange {
        chunk_x: i32,
        chunk_z: i32,
        records: Vec<BlockChangeRecord>,
    },
    BlockChange {
        x: i32,
        y: u8,
        z: i32,
        block_state: u16,
    },
    MapChunkBulk {
        sky_light: bool,
        chunks: Vec<BulkChunk>,
    },
    ChangeGameState {
        reason: u8,
        value: f32,
    },
    SetSlot {
        window_id: i8,
        slot: i16,
        item: Slot,
    },
    OpenWindow {
        window_id: u8,
        inventory_type: u8,
        title: String,
        slot_count: u8,
        entity_id: i32,
    },
    CloseWindow {
        window_id: i8,
    },
    WindowProperty {
        window_id: i8,
        property: i16,
        value: i16,
    },
    ConfirmTransaction {
        window_id: i8,
        action_id: i16,
        accepted: bool,
    },
    WindowItems {
        window_id: i8,
        items: Vec<Slot>,
    },
    LoginSuccess {
        uuid: String,
        username: String,
    },
    EncryptionRequest {
        server_id: String,
        public_key: Vec<u8>,
        verify_token: Vec<u8>,
    },
    SetCompression(i32),
    Disconnect(String),
    Unknown {
        id: i32,
        payload: Vec<u8>,
    },
}

impl Clientbound {
    /// Decodes a play-state packet body (payload excludes the packet id).
    pub fn parse_play(id: i32, r: &mut Reader<'_>) -> Result<Clientbound> {
        Ok(match id {
            0x00 => Clientbound::KeepAlive(r.read_varint()?),
            0x01 => Clientbound::JoinGame {
                entity_id: r.read_i32()?,
                gamemode: r.read_u8()?,
                dimension: r.read_i8()?,
                difficulty: r.read_u8()?,
                max_players: r.read_u8()?,
                level_type: r.read_string(16)?,
                reduced_debug: r.read_bool()?,
            },
            0x02 => Clientbound::Chat {
                message: r.read_string(32767)?,
                position: r.read_u8()?,
            },
            0x03 => Clientbound::TimeUpdate {
                world_age: r.read_i64()?,
                time_of_day: r.read_i64()?,
            },
            0x05 => {
                let (x, y, z) = r.read_position()?;
                Clientbound::SpawnPosition { x, y, z }
            }
            0x06 => Clientbound::UpdateHealth {
                health: r.read_f32()?,
                food: r.read_varint()?,
                saturation: r.read_f32()?,
            },
            0x1F => Clientbound::SetExperience {
                bar: r.read_f32()?,
                level: r.read_varint()?,
                total: r.read_varint()?,
            },
            0x07 => Clientbound::Respawn {
                dimension: r.read_i32()?,
                difficulty: r.read_u8()?,
                gamemode: r.read_u8()?,
                level_type: r.read_string(16)?,
            },
            0x08 => Clientbound::PlayerPosLook {
                x: r.read_f64()?,
                y: r.read_f64()?,
                z: r.read_f64()?,
                yaw: r.read_f32()?,
                pitch: r.read_f32()?,
                flags: r.read_u8()?,
            },
            0x09 => Clientbound::HeldItemChange(r.read_i8()?),
            0x0B => Clientbound::Animation {
                entity_id: r.read_varint()?,
                animation: r.read_u8()?,
            },
            0x0C => Clientbound::SpawnPlayer {
                entity_id: r.read_varint()?,
                x: r.read_i32()?,
                y: r.read_i32()?,
                z: r.read_i32()?,
                yaw: r.read_u8()?,
                pitch: r.read_u8()?,
            },
            0x0E => Clientbound::SpawnObject {
                entity_id: r.read_varint()?,
                object_type: r.read_i8()?,
                x: r.read_i32()?,
                y: r.read_i32()?,
                z: r.read_i32()?,
                pitch: r.read_u8()?,
                yaw: r.read_u8()?,
            },
            0x0F => Clientbound::SpawnMob {
                entity_id: r.read_varint()?,
                mob_type: r.read_u8()?,
                x: r.read_i32()?,
                y: r.read_i32()?,
                z: r.read_i32()?,
                pitch: r.read_u8()?,
                yaw: r.read_u8()?,
                head_pitch: r.read_u8()?,
                vx: r.read_i16()?,
                vy: r.read_i16()?,
                vz: r.read_i16()?,
            },
            0x12 => Clientbound::EntityVelocity {
                entity_id: r.read_varint()?,
                vx: r.read_i16()?,
                vy: r.read_i16()?,
                vz: r.read_i16()?,
            },
            0x13 => {
                let count = r.read_varint()?;
                let mut ids = Vec::with_capacity(count.max(0) as usize);
                for _ in 0..count {
                    ids.push(r.read_varint()?);
                }
                Clientbound::DestroyEntities(ids)
            }
            0x14 => {
                // S14PacketEntity: entity id only (base class, no movement).
                let entity_id = r.read_varint()?;
                Clientbound::EntityRelativeMove { entity_id, dx: 0, dy: 0, dz: 0 }
            }
            0x15 => Clientbound::EntityRelativeMove {
                entity_id: r.read_varint()?,
                dx: r.read_i8()?,
                dy: r.read_i8()?,
                dz: r.read_i8()?,
            },
            0x16 => Clientbound::EntityLook {
                entity_id: r.read_varint()?,
                yaw: r.read_i8()?,
                pitch: r.read_i8()?,
            },
            0x17 => Clientbound::EntityLookAndRelativeMove {
                entity_id: r.read_varint()?,
                dx: r.read_i8()?,
                dy: r.read_i8()?,
                dz: r.read_i8()?,
                yaw: r.read_i8()?,
                pitch: r.read_i8()?,
            },
            0x18 => Clientbound::EntityTeleport {
                entity_id: r.read_varint()?,
                x: r.read_i32()?,
                y: r.read_i32()?,
                z: r.read_i32()?,
                yaw: r.read_i8()?,
                pitch: r.read_i8()?,
            },
            0x19 => Clientbound::EntityHeadLook {
                entity_id: r.read_varint()?,
                head_yaw: r.read_i8()?,
            },
            0x1A => Clientbound::EntityStatus {
                entity_id: r.read_i32()?,
                status: r.read_i8()?,
            },
            0x1C => {
                let entity_id = r.read_varint()?;
                let mut entries = Vec::new();
                while r.remaining() > 0 {
                    let index = r.read_u8()?;
                    if index == 0x7F {
                        break;
                    }
                    let kind = r.read_u8()?;
                    let value = match kind {
                        0 => MetaValue::Byte(r.read_i8()?),
                        1 => MetaValue::Short(r.read_i16()?),
                        2 => MetaValue::Int(r.read_i32()?),
                        3 => MetaValue::Float(r.read_f32()?),
                        4 => MetaValue::String(r.read_string(32767)?),
                        5 => MetaValue::Slot(Slot::read(r)?),
                        6 => MetaValue::Vector([
                            r.read_i32()?,
                            r.read_i32()?,
                            r.read_i32()?,
                        ]),
                        7 => MetaValue::Rotation([
                            r.read_f32()?,
                            r.read_f32()?,
                            r.read_f32()?,
                        ]),
                        other => {
                            return Err(ProtoError::Malformed(if other > 7 {
                                "unknown metadata type"
                            } else {
                                "bad metadata"
                            }))
                        }
                    };
                    entries.push((index, value));
                }
                Clientbound::EntityMetadata { entity_id, entries }
            }
            0x21 => {
                let x = r.read_i32()?;
                let z = r.read_i32()?;
                let ground_up = r.read_bool()?;
                let primary_bit_mask = r.read_u16()?;
                let _data_size = r.read_i16()?;
                let len = r.read_varint()?;
                if len < 0 {
                    return Err(ProtoError::Malformed("negative chunk length"));
                }
                let data = r.take(len as usize)?.to_vec();
                Clientbound::ChunkData { x, z, ground_up, primary_bit_mask, data }
            }
            0x22 => {
                let chunk_x = r.read_i32()?;
                let chunk_z = r.read_i32()?;
                let count = r.read_varint()?;
                let mut records = Vec::with_capacity(count.max(0) as usize);
                for _ in 0..count {
                    let horizontal = r.read_u8()?;
                    let y = r.read_u8()?;
                    let block_state = r.read_u16()?;
                    records.push(BlockChangeRecord {
                        x: (horizontal & 0x0F) << 4 >> 4,
                        z: (horizontal >> 4) << 4 >> 4,
                        y,
                        block_state,
                    });
                }
                Clientbound::MultiBlockChange { chunk_x, chunk_z, records }
            }
            0x23 => {
                let (x, y, z) = r.read_position()?;
                Clientbound::BlockChange {
                    x,
                    y: y as u8,
                    z,
                    block_state: r.read_varint()? as u16,
                }
            }
            0x26 => {
                let sky_light = r.read_bool()?;
                let count = r.read_varint()?;
                let mut metas = Vec::with_capacity(count.max(0) as usize);
                for _ in 0..count {
                    // 1.8 bulk chunks carry only the bitmask here; the payload
                    // size is derived from it, unlike the single-chunk packet.
                    let x = r.read_i32()?;
                    let z = r.read_i32()?;
                    let mask = r.read_u16()?;
                    metas.push((x, z, mask));
                }
                let mut chunks = Vec::with_capacity(metas.len());
                for (x, z, mask) in metas {
                    let sections = mask.count_ones() as usize;
                    // Per section: 4096 block states (2 bytes each) + 2048 block
                    // light + 2048 sky light, then a 256-byte biome array
                    // because bulk chunks are always ground-up.
                    let mut len = sections * (4096 * 2 + 2048);
                    if sky_light {
                        len += sections * 2048;
                    }
                    len += 256;
                    let data = r.take(len)?.to_vec();
                    chunks.push(BulkChunk { x, z, primary_bit_mask: mask, data });
                }
                Clientbound::MapChunkBulk { sky_light, chunks }
            }
            0x2B => Clientbound::ChangeGameState {
                reason: r.read_u8()?,
                value: r.read_f32()?,
            },
            0x2D => {
                let window_id = r.read_u8()?;
                let inventory_type = r.read_u8()?;
                let title = r.read_string(32767)?;
                let slot_count = r.read_u8()?;
                // Only horse windows carry an entity id.
                let entity_id = if inventory_type == 11 { r.read_i32()? } else { 0 };
                Clientbound::OpenWindow { window_id, inventory_type, title, slot_count, entity_id }
            }
            0x2E => Clientbound::CloseWindow { window_id: r.read_i8()? },
            0x2F => {
                let window_id = r.read_i8()?;
                let slot = r.read_i16()?;
                let item = Slot::read(r)?;
                Clientbound::SetSlot { window_id, slot, item }
            }
            0x30 => {
                let window_id = r.read_i8()?;
                let count = r.read_i16()?;
                let mut items = Vec::with_capacity(count.max(0) as usize);
                for _ in 0..count {
                    items.push(Slot::read(r)?);
                }
                Clientbound::WindowItems { window_id, items }
            }
            0x31 => Clientbound::WindowProperty {
                window_id: r.read_i8()?,
                property: r.read_i16()?,
                value: r.read_i16()?,
            },
            0x32 => Clientbound::ConfirmTransaction {
                window_id: r.read_i8()?,
                action_id: r.read_i16()?,
                accepted: r.read_bool()?,
            },
            0x40 => Clientbound::Disconnect(r.read_string(32767)?),
            other => Clientbound::Unknown { id: other, payload: r.read_rest().to_vec() },
        })
    }

    /// Decodes a login-state packet body.
    pub fn parse_login(id: i32, r: &mut Reader<'_>) -> Result<Clientbound> {
        Ok(match id {
            0x00 => Clientbound::Disconnect(r.read_string(32767)?),
            0x01 => {
                let server_id = r.read_string(20)?;
                let key_len = r.read_varint()?;
                let public_key = r.take(key_len.max(0) as usize)?.to_vec();
                let token_len = r.read_varint()?;
                let verify_token = r.take(token_len.max(0) as usize)?.to_vec();
                Clientbound::EncryptionRequest { server_id, public_key, verify_token }
            }
            0x02 => Clientbound::LoginSuccess {
                uuid: r.read_string(36)?,
                username: r.read_string(16)?,
            },
            0x03 => Clientbound::SetCompression(r.read_varint()?),
            other => Clientbound::Unknown { id: other, payload: r.read_rest().to_vec() },
        })
    }
}

/// Packets the client sends. `encode` writes id + payload.
#[derive(Debug, Clone)]
pub enum Serverbound {
    Handshake {
        protocol: i32,
        host: String,
        port: u16,
        next_state: i32,
    },
    StatusRequest,
    StatusPing(i64),
    LoginStart(String),
    EncryptionResponse {
        shared_secret: Vec<u8>,
        verify_token: Vec<u8>,
    },
    KeepAlive(i32),
    ChatMessage(String),
    Player {
        on_ground: bool,
    },
    PlayerPosition {
        x: f64,
        y: f64,
        z: f64,
        on_ground: bool,
    },
    PlayerLook {
        yaw: f32,
        pitch: f32,
        on_ground: bool,
    },
    PlayerPositionLook {
        x: f64,
        y: f64,
        z: f64,
        yaw: f32,
        pitch: f32,
        on_ground: bool,
    },
    PlayerDigging {
        status: i8,
        x: i32,
        y: i8,
        z: i32,
        face: i8,
    },
    BlockPlacement {
        x: i32,
        y: u8,
        z: i32,
        face: u8,
        held_item: Slot,
        cursor_x: f32,
        cursor_y: f32,
        cursor_z: f32,
    },
    HeldItemChange(i16),
    Animation,
    EntityAction {
        entity_id: i32,
        action: i32,
        jump_boost: i32,
    },
    ClientSettings {
        locale: String,
        view_distance: i8,
        chat_mode: u8,
        chat_colors: bool,
        skin_parts: u8,
    },
    ClientStatus(i32),
    PluginMessage {
        channel: String,
        data: Vec<u8>,
    },
    ClickWindow {
        window_id: i8,
        slot: i16,
        button: i8,
        action_number: i16,
        mode: i8,
        clicked_item: Slot,
    },
    CloseWindow(i8),
    ConfirmTransaction {
        window_id: i8,
        action_number: i16,
        accepted: bool,
    },
    CreativeInventoryAction {
        slot: i16,
        clicked_item: Slot,
    },
}

impl Serverbound {
    /// Encodes the packet into `out` as `[id][payload]` (frame body).
    pub fn encode(&self, out: &mut Vec<u8>) {
        let mut w = Writer::with_capacity(64);
        match self {
            Serverbound::Handshake { protocol, host, port, next_state } => {
                w.write_varint(0x00);
                w.write_varint(*protocol);
                w.write_string(host);
                w.write_i16(*port as i16);
                w.write_varint(*next_state);
            }
            Serverbound::StatusRequest => w.write_varint(0x00),
            Serverbound::StatusPing(payload) => {
                w.write_varint(0x01);
                w.write_i64(*payload);
            }
            Serverbound::LoginStart(name) => {
                w.write_varint(0x00);
                w.write_string(name);
            }
            Serverbound::EncryptionResponse { shared_secret, verify_token } => {
                w.write_varint(0x01);
                w.write_varint(shared_secret.len() as i32);
                w.write_bytes(shared_secret);
                w.write_varint(verify_token.len() as i32);
                w.write_bytes(verify_token);
            }
            Serverbound::KeepAlive(id) => {
                w.write_varint(0x00);
                w.write_varint(*id);
            }
            Serverbound::ChatMessage(msg) => {
                w.write_varint(0x01);
                w.write_string(msg);
            }
            Serverbound::Player { on_ground } => {
                w.write_varint(0x03);
                w.write_bool(*on_ground);
            }
            Serverbound::PlayerPosition { x, y, z, on_ground } => {
                w.write_varint(0x04);
                w.write_f64(*x);
                w.write_f64(*y);
                w.write_f64(*z);
                w.write_bool(*on_ground);
            }
            Serverbound::PlayerLook { yaw, pitch, on_ground } => {
                w.write_varint(0x05);
                w.write_f32(*yaw);
                w.write_f32(*pitch);
                w.write_bool(*on_ground);
            }
            Serverbound::PlayerPositionLook { x, y, z, yaw, pitch, on_ground } => {
                w.write_varint(0x06);
                w.write_f64(*x);
                w.write_f64(*y);
                w.write_f64(*z);
                w.write_f32(*yaw);
                w.write_f32(*pitch);
                w.write_bool(*on_ground);
            }
            Serverbound::PlayerDigging { status, x, y, z, face } => {
                w.write_varint(0x07);
                w.write_i8(*status);
                w.write_position(*x, *y as i32, *z);
                w.write_i8(*face);
            }
            Serverbound::BlockPlacement { x, y, z, face, held_item, cursor_x, cursor_y, cursor_z } => {
                w.write_varint(0x08);
                w.write_position(*x, *y as i32, *z);
                w.write_u8(*face);
                write_slot(&mut w, held_item);
                w.write_f32(*cursor_x);
                w.write_f32(*cursor_y);
                w.write_f32(*cursor_z);
            }
            Serverbound::HeldItemChange(slot) => {
                w.write_varint(0x09);
                w.write_i16(*slot);
            }
            Serverbound::Animation => w.write_varint(0x0A),
            Serverbound::EntityAction { entity_id, action, jump_boost } => {
                w.write_varint(0x0B);
                w.write_varint(*entity_id);
                w.write_varint(*action);
                w.write_varint(*jump_boost);
            }
            Serverbound::ClientSettings { locale, view_distance, chat_mode, chat_colors, skin_parts } => {
                w.write_varint(0x15);
                w.write_string(locale);
                w.write_i8(*view_distance);
                w.write_u8(*chat_mode);
                w.write_bool(*chat_colors);
                w.write_u8(*skin_parts);
            }
            Serverbound::ClientStatus(action) => {
                w.write_varint(0x16);
                w.write_varint(*action);
            }
            Serverbound::PluginMessage { channel, data } => {
                w.write_varint(0x17);
                w.write_string(channel);
                w.write_bytes(data);
            }
            Serverbound::ClickWindow { window_id, slot, button, action_number, mode, clicked_item } => {
                w.write_varint(0x0E);
                w.write_i8(*window_id);
                w.write_i16(*slot);
                w.write_i8(*button);
                w.write_i16(*action_number);
                w.write_i8(*mode);
                write_slot(&mut w, clicked_item);
            }
            Serverbound::CloseWindow(window_id) => {
                w.write_varint(0x0D);
                w.write_i8(*window_id);
            }
            Serverbound::ConfirmTransaction { window_id, action_number, accepted } => {
                w.write_varint(0x0F);
                w.write_i8(*window_id);
                w.write_i16(*action_number);
                w.write_bool(*accepted);
            }
            Serverbound::CreativeInventoryAction { slot, clicked_item } => {
                w.write_varint(0x10);
                w.write_i16(*slot);
                write_slot(&mut w, clicked_item);
            }
        }
        out.extend_from_slice(&w.buf);
    }
}

fn write_slot(w: &mut Writer, slot: &Slot) {
    if slot.is_empty() {
        w.write_i16(-1);
        return;
    }
    w.write_i16(slot.item_id);
    w.write_i8(slot.count);
    w.write_i16(slot.damage);
    w.write_bytes(&slot.nbt);
}

/// Appends a raw NBT end tag (used for empty stacks when crafting).
pub fn write_empty_nbt(w: &mut Writer) {
    w.write_u8(0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::Writer;

    fn frame_body(packet: &Serverbound) -> Vec<u8> {
        let mut buf = Vec::new();
        packet.encode(&mut buf);
        buf
    }

    #[test]
    fn handshake_encodes_protocol_47() {
        let body = frame_body(&Serverbound::Handshake {
            protocol: crate::PROTOCOL_VERSION,
            host: "localhost".into(),
            port: 25565,
            next_state: 2,
        });
        assert_eq!(body[0], 0x00);
        let mut pos = 1;
        assert_eq!(crate::varint::read_varint(&body, &mut pos).unwrap(), 47);
    }

    #[test]
    fn position_packet_layout() {
        let body = frame_body(&Serverbound::PlayerPositionLook {
            x: 1.5,
            y: 64.0,
            z: -3.25,
            yaw: 90.0,
            pitch: 12.5,
            on_ground: true,
        });
        assert_eq!(body[0], 0x06);
        // id + 3 doubles + 2 floats + bool
        assert_eq!(body.len(), 1 + 24 + 8 + 1);
        let mut r = Reader::new(&body[1..]);
        assert_eq!(r.read_f64().unwrap(), 1.5);
        assert_eq!(r.read_f64().unwrap(), 64.0);
        assert_eq!(r.read_f64().unwrap(), -3.25);
        assert!(r.read_bool().unwrap());
    }

    /// The bulk chunk packet carries a 256-byte biome array per chunk; missing
    /// it desynchronises every following chunk (this was a real bug).
    #[test]
    fn bulk_chunk_includes_biome_array() {
        let sections = 2usize;
        let mask: u16 = 0b11;
        let payload_len = sections * (4096 * 2 + 2048 + 2048) + 256;

        let mut w = Writer::new();
        w.write_varint(0x26);
        w.write_bool(true); // sky light present
        w.write_varint(1); // one chunk
        w.write_i32(7);
        w.write_i32(-2);
        w.write_i16(mask as i16);
        let mut data = vec![0u8; payload_len];
        // Grass on the top layer of section 0 and a biome id at the tail.
        data[15 * 256 * 2] = (2u16 << 4) as u8;
        data[payload_len - 256] = 4;
        w.write_bytes(&data);

        let mut r = Reader::new(&w.buf[1..]);
        let parsed = Clientbound::parse_play(0x26, &mut r).expect("bulk chunk parses");
        match parsed {
            Clientbound::MapChunkBulk { sky_light, chunks } => {
                assert!(sky_light);
                assert_eq!(chunks.len(), 1);
                let chunk = &chunks[0];
                assert_eq!((chunk.x, chunk.z), (7, -2));
                assert_eq!(chunk.primary_bit_mask, mask);
                assert_eq!(chunk.data.len(), payload_len);
                assert_eq!(chunk.data[payload_len - 256], 4, "biome array is present");
            }
            other => panic!("unexpected packet: {other:?}"),
        }
    }

    #[test]
    fn entity_movement_ids_match_18() {
        // 0x17 is look+relative-move, 0x18 is teleport.
        let mut w = Writer::new();
        w.write_varint(5);
        w.write_i8(1);
        w.write_i8(2);
        w.write_i8(3);
        w.write_i8(10);
        w.write_i8(20);
        let mut r = Reader::new(&w.buf);
        match Clientbound::parse_play(0x17, &mut r).unwrap() {
            Clientbound::EntityLookAndRelativeMove { entity_id, dx, dy, dz, yaw, pitch } => {
                assert_eq!((entity_id, dx, dy, dz, yaw, pitch), (5, 1, 2, 3, 10, 20));
            }
            other => panic!("unexpected packet: {other:?}"),
        }
    }

    #[test]
    fn slot_default_is_empty() {
        assert!(Slot::default().is_empty());
        assert_eq!(Slot::default().item_id, -1);
    }
}
