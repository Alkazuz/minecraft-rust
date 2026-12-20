//! Session state: network events in, world updates and HUD data out.

use std::sync::Arc;
use std::sync::mpsc::Receiver;

use mc_proto::net::{NetEvent, NetworkHandle};
use mc_proto::packet::{BulkChunk, Clientbound, Serverbound};
use mc_proto::PROTOCOL_VERSION;
use mc_render::Atlas;
use mc_world::chunk::ChunkColumn;
use mc_world::world::World;

use crate::mesh_sched::MeshScheduler;
use crate::player::Player;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    Disconnected,
    Connecting,
    Playing,
}

pub struct Game {
    pub world: World,
    pub player: Player,
    pub net: Option<NetworkHandle>,
    events: Option<Receiver<NetEvent>>,
    pub state: ConnectionState,
    pub view_distance: i32,

    pub tick_count: u64,
    pub world_time: i64,
    pub sky_light: f32,
    pub chat: Vec<String>,
    pub username: String,
    pub server_address: String,
    pub disconnect_reason: Option<String>,
    pub meshes: MeshScheduler,
    atlas: Arc<Atlas>,

    /// Chunks whose mesh must be rebuilt after a block change.
    dirty_sections: Vec<(i32, i32, u8)>,
}

impl Game {
    pub fn new(atlas: Arc<Atlas>, view_distance: i32, mesh_threads: usize) -> Self {
        Self {
            world: World::new(0),
            player: Player::new(),
            net: None,
            events: None,
            state: ConnectionState::Disconnected,
            view_distance,
            tick_count: 0,
            world_time: 0,
            sky_light: 1.0,
            chat: Vec::new(),
            username: String::new(),
            server_address: String::new(),
            disconnect_reason: None,
            meshes: MeshScheduler::new(mesh_threads),
            atlas,
            dirty_sections: Vec::new(),
        }
    }

    pub fn connect(
        &mut self,
        host: String,
        port: u16,
        username: String,
        events: Receiver<NetEvent>,
        net: NetworkHandle,
    ) {
        self.world.clear();
        self.player = Player::new();
        self.username = username;
        self.server_address = format!("{host}:{port}");
        self.net = Some(net);
        self.events = Some(events);
        self.state = ConnectionState::Connecting;
        self.disconnect_reason = None;
        self.chat.clear();
    }

    pub fn is_connected(&self) -> bool {
        self.state != ConnectionState::Disconnected
    }

    /// Drains network events into the world. Returns true when the player
    /// should be teleported (the camera follows automatically).
    pub fn poll_network(&mut self) {
        let Some(events) = self.events.take() else { return };
        let mut pending = Vec::new();
        while let Ok(event) = events.try_recv() {
            pending.push(event);
        }
        let keep = !pending.is_empty() || self.state == ConnectionState::Connecting;
        for event in pending {
            self.handle_event(event);
        }
        if self.state != ConnectionState::Disconnected || keep {
            self.events = Some(events);
        }
    }

    fn handle_event(&mut self, event: NetEvent) {
        match event {
            NetEvent::LoggedIn { username, .. } => {
                self.username = username;
                self.state = ConnectionState::Playing;
                // Announce ourselves like the vanilla client.
                if let Some(net) = &self.net {
                    net.send(Serverbound::ClientSettings {
                        locale: "en_US".into(),
                        view_distance: self.view_distance as i8,
                        chat_mode: 0,
                        chat_colors: true,
                        skin_parts: 0x7F,
                    });
                    net.send(Serverbound::ClientStatus(0));
                }
            }
            NetEvent::Disconnected(reason) => {
                self.state = ConnectionState::Disconnected;
                self.disconnect_reason = Some(strip_chat_formatting(&reason));
            }
            NetEvent::Packet(packet) => self.handle_packet(packet),
            NetEvent::CompressionSet(_) | NetEvent::StatusJson(_) => {}
        }
    }

    fn handle_packet(&mut self, packet: Clientbound) {
        match packet {
            Clientbound::JoinGame { entity_id, gamemode, dimension, .. } => {
                self.player.entity_id = entity_id;
                self.player.game_mode = gamemode;
                self.world = World::new(dimension);
                self.player.motion.allow_flying = gamemode == 1 || gamemode == 3;
                self.state = ConnectionState::Playing;
            }
            Clientbound::ChunkData { x, z, ground_up, primary_bit_mask, data } => {
                let mut column = ChunkColumn::new(x, z);
                column.fill(primary_bit_mask, &data, ground_up, self.world.has_sky_light);
                self.insert_column(column);
            }
            Clientbound::MapChunkBulk { sky_light, chunks } => {
                for BulkChunk { x, z, primary_bit_mask, data } in chunks {
                    let mut column = ChunkColumn::new(x, z);
                    column.fill(primary_bit_mask, &data, true, sky_light);
                    self.insert_column(column);
                }
            }
            Clientbound::BlockChange { x, y, z, block_state } => {
                self.world.set_state(x, y as i32, z, block_state);
                self.mark_dirty(x >> 4, z >> 4, (y >> 4) as i32);
            }
            Clientbound::MultiBlockChange { chunk_x, chunk_z, records } => {
                for record in records {
                    let x = (chunk_x << 4) + record.x as i32;
                    let z = (chunk_z << 4) + record.z as i32;
                    let y = record.y as i32;
                    self.world.set_state(x, y, z, record.block_state);
                    self.mark_dirty(chunk_x, chunk_z, y >> 4);
                }
            }
            Clientbound::PlayerPosLook { x, y, z, yaw, pitch, flags } => {
                self.player.apply_server_position(x, y, z, yaw, pitch, flags);
            }
            Clientbound::KeepAlive(id) => {
                if let Some(net) = &self.net {
                    net.send(Serverbound::KeepAlive(id));
                }
            }
            Clientbound::Chat { message, .. } => {
                let text = strip_chat_formatting(&message);
                if !text.is_empty() {
                    self.chat.push(text);
                    if self.chat.len() > 100 {
                        self.chat.remove(0);
                    }
                }
            }
            Clientbound::TimeUpdate { world_age, time_of_day } => {
                self.world_time = time_of_day;
                let _ = world_age;
            }
            Clientbound::UpdateHealth { health, food, saturation } => {
                self.player.health = health;
                self.player.food = food;
                self.player.saturation = saturation;
            }
            Clientbound::ChangeGameState { reason, value } => {
                // 7 = rise/fall of the moon (ambient darkness).
                if reason == 7 {
                    self.world.ambient_darkness = value.clamp(0.0, 1.0);
                }
            }
            Clientbound::Respawn { dimension, gamemode, .. } => {
                self.world = World::new(dimension as i8);
                self.player.game_mode = gamemode;
                self.player.motion.allow_flying = gamemode == 1 || gamemode == 3;
            }
            Clientbound::Disconnect(reason) => {
                self.state = ConnectionState::Disconnected;
                self.disconnect_reason = Some(strip_chat_formatting(&reason));
            }
            _ => {}
        }
    }

    fn insert_column(&mut self, column: ChunkColumn) {
        let (cx, cz) = (column.x, column.z);
        self.world.insert_chunk(column);
        // Neighbouring columns need their border faces rebuilt.
        for (dx, dz) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
            for sy in 0..16 {
                self.dirty_sections.push((cx + dx, cz + dz, sy));
            }
        }
    }

    fn mark_dirty(&mut self, cx: i32, cz: i32, sy: i32) {
        if (0..16).contains(&sy) {
            self.dirty_sections.push((cx, cz, sy as u8));
        }
    }

    /// Applies sky light / daylight factor from the world time.
    fn update_sky(&mut self) {
        // Vanilla daylight cycle: 24000 ticks per day, noon at 6000.
        let time = self.world_time.rem_euclid(24000);
        let mut light = if time < 12000 {
            1.0
        } else {
            let t = (time - 12000) as f32 / 12000.0;
            (1.0 - t).max(0.0) * 0.9 + 0.1
        };
        light *= 1.0 - self.world.ambient_darkness;
        self.sky_light = light.clamp(0.05, 1.0);
    }

    /// One 20 Hz tick.
    pub fn tick(&mut self) {
        self.tick_count += 1;
        self.update_sky();

        if self.state == ConnectionState::Playing {
            let mut packets = Vec::with_capacity(4);
            self.player.tick(&self.world, &mut packets);
            if let Some(net) = &self.net {
                for packet in packets {
                    net.send(packet);
                }
            }
        }
    }

    /// Sky colour for the current time of day, used for the clear colour and
    /// the fog.
    pub fn sky_color(&self) -> [f32; 3] {
        let light = self.sky_light;
        let base = [0.47, 0.65, 1.0];
        let night = [0.02, 0.02, 0.05];
        [
            night[0] + (base[0] - night[0]) * light,
            night[1] + (base[1] - night[1]) * light,
            night[2] + (base[2] - night[2]) * light,
        ]
    }

    /// Schedules chunk meshing around the player and uploads finished meshes.
    pub fn update_meshes(&mut self, renderer: &mut mc_render::Renderer) {
        let center = (self.player.motion.pos[0], self.player.motion.pos[2]);
        self.meshes.evict(renderer, center, self.view_distance);

        // Force stale sections (block edits, new chunks) back into the queue.
        let dirty = std::mem::take(&mut self.dirty_sections);
        for key in dirty {
            self.meshes.invalidate(key);
        }

        self.meshes.schedule(
            &self.world,
            self.atlas.clone(),
            center,
            self.view_distance,
            self.sky_light,
        );
        self.meshes.drain(renderer);
    }

    pub fn atlas_cell(&self) -> u32 {
        self.atlas.cell
    }
}

/// Strips `§x` colour codes and the JSON chat envelope to plain text.
fn strip_chat_formatting(input: &str) -> String {
    // Modern servers send JSON chat; pull out the "text"/"extra" strings.
    if input.starts_with('{') {
        let mut out = String::new();
        collect_json_text(input, &mut out);
        return out;
    }
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '§' {
            chars.next();
            continue;
        }
        out.push(c);
    }
    out
}

fn collect_json_text(input: &str, out: &mut String) {
    let mut depth = 0usize;
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth = depth.saturating_sub(1),
            b'"' => {
                // Read a string literal.
                let start = i + 1;
                let mut j = start;
                while j < bytes.len() && bytes[j] != b'"' {
                    j += 1;
                }
                let value = &input[start..j.min(bytes.len())];
                // Heuristic: keys are followed by ':' and start a key-value
                // pair; only "text" values are rendered.
                let after = input[j.min(bytes.len() - 1)..].chars().nth(1);
                if after == Some(':') {
                    // A key, skip.
                } else if !value.is_empty() && value.chars().next().map(|c| c.is_alphanumeric()).unwrap_or(false) {
                    out.push_str(value);
                }
                i = j;
            }
            _ => {}
        }
        i += 1;
    }
}

impl Game {
    pub fn protocol_version(&self) -> i32 {
        PROTOCOL_VERSION
    }
}
