//! Session state: network events in, world/entity updates out.

use std::collections::HashMap;
use std::sync::mpsc::Receiver;
use std::sync::Arc;

use mc_proto::net::{NetEvent, NetworkHandle};
use mc_proto::packet::{BulkChunk, Clientbound, MetaValue, Serverbound, Slot};
use mc_proto::PROTOCOL_VERSION;
use mc_render::atlas::{GuiAtlas, ItemAtlas, Rect};
use mc_render::{Atlas, Vertex};
use mc_world::chunk::ChunkColumn;
use mc_world::math::Aabb;
use mc_world::world::{RayHit, World};

use crate::container::{ClickRequest, Container, ContainerKind, Snapshot};
use crate::entities::{self, EntityKind, EntityStore, RemoteEntity, Skin};
use crate::interaction::{Interaction, TickInput, REACH};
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
    /// World time as the client sees it: always non-negative. The server marks a
    /// frozen daylight cycle by sending a negative value, which
    /// `WorldClient.setWorldTime` turns back into `-time`.
    pub world_time: i64,
    /// Local `doDaylightCycle` gamerule: when set the client advances
    /// `world_time` by one every tick, like `WorldClient.tick`.
    pub daylight_cycle: bool,
    /// Pins the clock (`--time`), so two clients can be compared at the same
    /// time of day.
    pub time_override: Option<i64>,
    pub sky_light: f32,
    pub chat: Vec<String>,
    pub username: String,
    pub server_address: String,
    pub disconnect_reason: Option<String>,
    pub meshes: MeshScheduler,
    atlas: Arc<Atlas>,
    /// Container backgrounds and item sprites for the GUI.
    pub gui_atlas: Arc<GuiAtlas>,
    pub item_atlas: Arc<ItemAtlas>,

    /// Other players and mobs.
    pub entities: EntityStore,
    skins: HashMap<&'static str, Skin>,

    /// Block the crosshair is on, refreshed every tick.
    pub target: Option<RayHit>,
    pub interaction: Interaction,

    /// Player inventory slots as the server reports them (window 0, 45 slots).
    pub inventory: Vec<Slot>,
    pub held_slot: i8,
    /// Experience bar (0..1) and level, from `SetExperience`.
    pub xp_bar: f32,
    pub xp_level: i32,

    /// The window the player is looking at: their own inventory, a chest, ...
    pub window: Option<Container>,
    /// Clicks sent but not yet confirmed, keyed by transaction id.
    pending_clicks: HashMap<i16, Snapshot>,

    /// Sound events produced this tick, drained by the audio engine.
    pub sounds: Vec<(String, f32)>,
    /// Distance walked since the last footstep sound.
    step_distance: f64,

    /// Held mouse buttons, feed by the window layer.
    pub attack: bool,
    pub use_item: bool,

    /// Chunks whose mesh must be rebuilt after a block change.
    dirty_sections: Vec<(i32, i32, u8)>,
    /// Sun brightness the uploaded meshes were lit with.
    meshed_sun: f32,
    /// Brightness slider, the same value vanilla's `gammaSetting` holds.
    pub gamma: f32,
}

impl Game {
    pub fn new(
        atlas: Arc<Atlas>,
        entity_rects: &HashMap<&'static str, (Rect, u32, u32)>,
        gui_atlas: Arc<GuiAtlas>,
        item_atlas: Arc<ItemAtlas>,
        view_distance: i32,
        mesh_threads: usize,
        colorizer: Arc<mc_render::Colorizer>,
    ) -> Self {
        Self {
            world: World::new(0),
            player: Player::new(),
            net: None,
            events: None,
            state: ConnectionState::Disconnected,
            view_distance,
            tick_count: 0,
            world_time: 0,
            daylight_cycle: true,
            time_override: None,
            sky_light: 1.0,
            chat: Vec::new(),
            username: String::new(),
            server_address: String::new(),
            disconnect_reason: None,
            meshes: MeshScheduler::new(mesh_threads, colorizer),
            atlas,
            gui_atlas,
            item_atlas,
            entities: EntityStore::default(),
            skins: entities::skins_from_atlas(entity_rects),
            target: None,
            interaction: Interaction::default(),
            inventory: vec![Slot::default(); 45],
            held_slot: 0,
            xp_bar: 0.0,
            xp_level: 0,
            window: None,
            pending_clicks: HashMap::new(),
            sounds: Vec::new(),
            step_distance: 0.0,
            attack: false,
            use_item: false,
            dirty_sections: Vec::new(),
            meshed_sun: -1.0,
            gamma: 1.0,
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
        self.entities.clear();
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

    pub fn held_item(&self) -> Slot {
        let index = 36 + self.held_slot.clamp(0, 8) as usize;
        self.inventory.get(index).cloned().unwrap_or_default()
    }

    /// Top and side UVs of a block, for the isometric icon the interface uses.
    pub fn block_face_uvs(&self, item_id: i16, damage: i16) -> Option<([f32; 4], [f32; 4])> {
        if !(1..=197).contains(&item_id) {
            return None;
        }
        let state = ((item_id as u16) << 4) | (damage as u16 & 0x0F);
        let rects = &self.atlas.face_rects[state as usize];
        let (top, side) = (rects[0], rects[2]);
        Some((
            [top.u0, top.v0, top.u1, top.v1],
            [side.u0, side.v0, side.u1, side.v1],
        ))
    }

    /// Whether a block item should be drawn as a cube rather than a flat face.
    pub fn block_is_cube(&self, item_id: i16) -> bool {
        (1..=197).contains(&item_id) && mc_world::block::def(item_id as u16).kind == mc_world::block::Kind::Cube
    }

    /// UVs of the local player's head faces (front, top, side) for the
    /// inventory preview.
    pub fn player_head_faces(&self) -> Option<[[f32; 4]; 3]> {
        let skin = self.skins.get("steve")?;
        Some([
            skin.face_rect(8.0, 8.0, 8.0, 8.0),
            skin.face_rect(8.0, 0.0, 8.0, 8.0),
            skin.face_rect(0.0, 8.0, 8.0, 8.0),
        ])
    }

    /// UV rectangle of an item sprite (non-block items), if the atlas has it.
    pub fn item_icon_uv(&self, item_id: i16, damage: i16) -> Option<[f32; 4]> {
        self.item_atlas.icon(item_id, damage)
    }

    /// Armour points from the four armour slots, following the 1.8 values.
    pub fn armor_points(&self) -> i32 {
        // Slots 5..8 are helmet, chestplate, leggings, boots.
        let mut points = 0;
        for slot in 5..=8 {
            let Some(item) = self.inventory.get(slot) else { continue };
            if item.is_empty() {
                continue;
            }
            // 298..317 are the five armour materials, four pieces each.
            let index = ((item.item_id as i32 - 298).clamp(0, 19) / 4) as usize;
            // Materials in id order: leather, chainmail, iron, diamond, gold.
            let base = match index {
                0 => [1, 3, 2, 1], // helmet, chestplate, leggings, boots
                1 => [2, 5, 4, 1],
                2 => [2, 6, 5, 2],
                3 => [3, 8, 6, 3],
                _ => [2, 5, 3, 1],
            };
            points += base[(slot - 5) as usize];
        }
        points.min(20)
    }

    /// UV rectangle of a block item icon, for the hotbar and the windows.
    ///
    /// The stack's damage value is the block metadata, so colour variants
    /// (wool, stained clay, wood types) show the right texture.
    pub fn block_icon_uv(&self, item_id: i16, damage: i16) -> Option<[f32; 4]> {
        if !(1..=197).contains(&item_id) {
            return None;
        }
        let state = ((item_id as u16) << 4) | (damage as u16 & 0x0F);
        let rect = self.atlas.face_rects[state as usize][2];
        Some([rect.u0, rect.v0, rect.u1, rect.v1])
    }

    pub fn select_slot(&mut self, slot: i8) {
        let slot = slot.clamp(0, 8);
        if slot != self.held_slot {
            self.held_slot = slot;
            if let Some(net) = &self.net {
                net.send(Serverbound::HeldItemChange(slot as i16));
            }
        }
    }

    /// True while a container GUI is on screen (the hotbar is hidden then).
    pub fn window_open(&self) -> bool {
        self.window.is_some()
    }

    /// Fills the hotbar and the main inventory with a spread of items so the
    /// icon atlas can be checked without a server handing anything out.
    pub fn fill_demo_inventory(&mut self) {
        use mc_proto::packet::Slot;
        let demo: &[(i16, i16, i8)] = &[
            (1, 0, 64),      // stone
            (276, 0, 1),     // diamond sword
            (260, 0, 5),     // apple
            (263, 0, 32),    // coal
            (50, 0, 12),     // torch
            (265, 0, 48),    // iron ingot
            (35, 14, 64),    // red wool
            (20, 0, 30),     // glass
            (4, 0, 64),      // cobblestone
            (264, 0, 9),     // diamond
            (331, 0, 16),    // redstone
            (345, 0, 1),     // compass
            (348, 0, 24),    // glowstone dust
            (297, 0, 3),     // bread
            (368, 0, 4),     // ender pearl
            (388, 0, 6),     // nether brick
            (264, 1, 2),     // (unused id variant)
            (373, 0, 1),     // potion
        ];
        for (index, (id, damage, count)) in demo.iter().enumerate() {
            let slot = index % 36;
            let target = if slot < 9 { 36 + slot } else { slot };
            if let Some(entry) = self.inventory.get_mut(target) {
                *entry = Slot { item_id: *id, count: *count, damage: *damage, nbt: vec![0] };
            }
        }
    }

    /// Puts a few dropped items in front of the player, so the renderer can be
    /// checked without a server that hands things out.
    pub fn spawn_demo_items(&mut self) {
        let base = self.player.motion.pos;
        let demo: [(i16, i16); 4] = [(1, 0), (276, 0), (264, 0), (50, 0)];
        for (index, (id, damage)) in demo.iter().enumerate() {
            let mut entity = RemoteEntity::new(
                9000 + index as i32,
                EntityKind::Object { object_type: 2 },
                [base[0] - 1.5 + index as f64 * 1.0, base[1], base[2] + 3.0],
            );
            entity.item = Some(Slot {
                item_id: *id,
                count: 1,
                damage: *damage,
                nbt: vec![0],
            });
            self.entities.insert(entity);
        }
    }

    /// Opens the player's own inventory (window 0) without asking the server,
    /// exactly like pressing E in vanilla.
    pub fn open_player_inventory(&mut self) {
        if self.window.is_some() {
            return;
        }
        let mut window = Container::player();
        window.slots.clone_from(&self.inventory);
        self.window = Some(window);
    }

    /// Closes the open window, telling the server when it was its own.
    pub fn close_window(&mut self) {
        if let Some(window) = self.window.take() {
            if window.id != 0 {
                if let Some(net) = &self.net {
                    net.send(Serverbound::CloseWindow(window.id));
                }
            }
        }
        self.pending_clicks.clear();
    }

    /// Handles one mouse click inside the open window.
    ///
    /// `mode` follows vanilla (0 normal, 1 quick move, 2 swap, 4 drop,
    /// 6 gather); `slot` is `-999` for a click outside the slot grid.
    pub fn click_slot(&mut self, slot: i16, button: i8, mode: i8) {
        let Some(window) = self.window.as_mut() else { return };
        let Some(request) = window.click(slot, button, mode) else { return };
        let window_id = window.id;
        let ClickRequest { slot, button, mode, action_number, clicked_item, snapshot } = request;
        self.pending_clicks.insert(action_number, snapshot);
        // Keep the hotbar and the held item in step with the prediction.
        if window_id == 0 {
            self.inventory.clone_from(&self.window.as_ref().unwrap().slots);
        }
        if let Some(net) = &self.net {
            net.send(Serverbound::ClickWindow {
                window_id,
                slot,
                button,
                action_number,
                mode,
                clicked_item,
            });
            // The server answers with ConfirmTransaction and the client echoes
            // it back (vanilla `handleConfirmTransaction`); sending it here
            // would put our transaction counter out of step with the server.
        }
    }

    /// Drops the held stack or a single item from the cursor (Q in a GUI).
    pub fn drop_from_window(&mut self, all: bool) {
        self.click_slot(-999, if all { 1 } else { 0 }, 0);
    }

    /// Swaps the hovered slot with a hotbar slot (number keys in a GUI).
    pub fn swap_with_hotbar(&mut self, slot: i16, hotbar: i8) {
        self.click_slot(slot, hotbar, 2);
    }

    pub fn send_chat(&mut self, message: &str) {
        if message.is_empty() {
            return;
        }
        if let Some(net) = &self.net {
            net.send(Serverbound::ChatMessage(message.to_string()));
        }
        self.chat.push(format!("<{}> {}", self.username, message));
    }

    /// Eye position and look direction of the local player.
    pub fn eye_and_look(&self) -> ([f64; 3], [f64; 3]) {
        let p = &self.player.motion;
        let eye = [p.pos[0], p.pos[1] + self.player.eye_height(), p.pos[2]];
        let yaw = (p.yaw as f64).to_radians();
        let pitch = (p.pitch as f64).to_radians();
        let look = [
            -yaw.sin() * pitch.cos(),
            -pitch.sin(),
            yaw.cos() * pitch.cos(),
        ];
        (eye, look)
    }

    /// Drains network events into the world.
    pub fn poll_network(&mut self) {
        let Some(events) = self.events.take() else { return };
        let mut pending = Vec::new();
        while let Ok(event) = events.try_recv() {
            pending.push(event);
        }
        for event in pending {
            self.handle_event(event);
        }
        if self.state != ConnectionState::Disconnected {
            self.events = Some(events);
        }
    }

    fn handle_event(&mut self, event: NetEvent) {
        match event {
            NetEvent::LoggedIn { username, .. } => {
                self.username = username;
                self.state = ConnectionState::Playing;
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
                if let Some(t) = self.time_override {
                    self.world_time = t;
                    self.daylight_cycle = false;
                    let _ = world_age;
                    return;
                }
                // `WorldClient.setWorldTime`: a negative time means the server
                // froze the daylight cycle. The sign is a flag, not a value —
                // the real time is its absolute value.
                if time_of_day < 0 {
                    self.world_time = -time_of_day;
                    self.daylight_cycle = false;
                } else {
                    self.world_time = time_of_day;
                    self.daylight_cycle = true;
                }
                let _ = world_age;
            }
            Clientbound::UpdateHealth { health, food, saturation } => {
                self.player.health = health;
                self.player.food = food;
                self.player.saturation = saturation;
            }
            Clientbound::SetExperience { bar, level, total } => {
                self.xp_bar = bar.clamp(0.0, 1.0);
                self.xp_level = level;
                let _ = total;
            }
            Clientbound::ChangeGameState { reason, value } => {
                if reason == 7 {
                    self.world.ambient_darkness = value.clamp(0.0, 1.0);
                }
            }
            Clientbound::Respawn { dimension, gamemode, .. } => {
                self.world = World::new(dimension as i8);
                self.entities.clear();
                self.player.game_mode = gamemode;
                self.player.motion.allow_flying = gamemode == 1 || gamemode == 3;
            }
            Clientbound::SpawnPlayer { entity_id, x, y, z, yaw, pitch } => {
                let mut entity = RemoteEntity::new(
                    entity_id,
                    EntityKind::Player { uuid: uuid::Uuid::nil(), name: String::new() },
                    [x as f64 / 32.0, y as f64 / 32.0, z as f64 / 32.0],
                );
                entity.yaw = yaw as f32 * 360.0 / 256.0;
                entity.target_yaw = entity.yaw;
                entity.pitch = pitch as f32 * 360.0 / 256.0;
                entity.target_pitch = entity.pitch;
                self.entities.insert(entity);
            }
            Clientbound::SpawnMob { entity_id, mob_type, x, y, z, yaw, pitch, head_pitch, vx, vy, vz } => {
                let mut entity = RemoteEntity::new(
                    entity_id,
                    EntityKind::Mob { mob_type, name: String::new() },
                    [x as f64 / 32.0, y as f64 / 32.0, z as f64 / 32.0],
                );
                entity.yaw = yaw as f32 * 360.0 / 256.0;
                entity.target_yaw = entity.yaw;
                entity.pitch = pitch as f32 * 360.0 / 256.0;
                entity.head_yaw = head_pitch as f32 * 360.0 / 256.0;
                entity.velocity = [vx as f64 / 8000.0, vy as f64 / 8000.0, vz as f64 / 8000.0];
                self.entities.insert(entity);
            }
            Clientbound::SpawnObject { entity_id, object_type, x, y, z, .. } => {
                let entity = RemoteEntity::new(
                    entity_id,
                    EntityKind::Object { object_type },
                    [x as f64 / 32.0, y as f64 / 32.0, z as f64 / 32.0],
                );
                self.entities.insert(entity);
            }
            Clientbound::EntityRelativeMove { entity_id, dx, dy, dz } => {
                if let Some(entity) = self.entities.get_mut(entity_id) {
                    let target = [
                        entity.target[0] + dx as f64 / 32.0,
                        entity.target[1] + dy as f64 / 32.0,
                        entity.target[2] + dz as f64 / 32.0,
                    ];
                    entity.set_target(target, 3);
                    entity.seen_this_tick = true;
                }
            }
            Clientbound::EntityLook { entity_id, yaw, pitch } => {
                if let Some(entity) = self.entities.get_mut(entity_id) {
                    entity.target_yaw = yaw as f32 * 360.0 / 256.0;
                    entity.target_pitch = pitch as f32 * 360.0 / 256.0;
                    entity.seen_this_tick = true;
                }
            }
            Clientbound::EntityLookAndRelativeMove { entity_id, dx, dy, dz, yaw, pitch } => {
                if let Some(entity) = self.entities.get_mut(entity_id) {
                    let target = [
                        entity.target[0] + dx as f64 / 32.0,
                        entity.target[1] + dy as f64 / 32.0,
                        entity.target[2] + dz as f64 / 32.0,
                    ];
                    entity.set_target(target, 3);
                    entity.target_yaw = yaw as f32 * 360.0 / 256.0;
                    entity.target_pitch = pitch as f32 * 360.0 / 256.0;
                    entity.seen_this_tick = true;
                }
            }
            Clientbound::EntityTeleport { entity_id, x, y, z, yaw, pitch } => {
                if let Some(entity) = self.entities.get_mut(entity_id) {
                    entity.set_target(
                        [x as f64 / 32.0, y as f64 / 32.0, z as f64 / 32.0],
                        3,
                    );
                    entity.target_yaw = yaw as f32 * 360.0 / 256.0;
                    entity.target_pitch = pitch as f32 * 360.0 / 256.0;
                    entity.seen_this_tick = true;
                }
            }
            Clientbound::EntityVelocity { entity_id, vx, vy, vz } => {
                if let Some(entity) = self.entities.get_mut(entity_id) {
                    entity.velocity = [vx as f64 / 8000.0, vy as f64 / 8000.0, vz as f64 / 8000.0];
                }
            }
            Clientbound::EntityMetadata { entity_id, entries } => {
                if let Some(entity) = self.entities.get_mut(entity_id) {
                    for (index, value) in entries {
                        match value {
                            // Slot 10 carries the stack of a dropped item.
                            MetaValue::Slot(slot) if index == 10 => entity.item = Some(slot),
                            MetaValue::String(text) if index == 2 => entity.name = Some(text),
                            _ => {}
                        }
                    }
                }
            }
            Clientbound::DestroyEntities(ids) => {
                for id in ids {
                    self.entities.remove(id);
                }
            }
            Clientbound::WindowItems { window_id, items } => {
                if window_id == 0 {
                    for (index, item) in items.iter().enumerate() {
                        if let Some(slot) = self.inventory.get_mut(index) {
                            *slot = item.clone();
                        }
                    }
                }
                if let Some(window) = self.window.as_mut() {
                    if window.id == window_id {
                        window.set_items(items);
                    }
                }
            }
            Clientbound::SetSlot { window_id, slot, item } => {
                if window_id == 0 {
                    if let Some(entry) = self.inventory.get_mut(slot.max(0) as usize) {
                        *entry = item.clone();
                    }
                }
                if let Some(window) = self.window.as_mut() {
                    if window.id == window_id {
                        window.set_slot(slot.max(0) as usize, item);
                    }
                }
            }
            Clientbound::OpenWindow { window_id, inventory_type, title, slot_count, entity_id } => {
                let _ = entity_id;
                let kind = ContainerKind::from_open(inventory_type, slot_count);
                let name = if title.trim().is_empty() {
                    kind.fallback_title().to_string()
                } else {
                    strip_chat_formatting(&title)
                };
                self.window = Some(Container::new(window_id as i8, kind, name, slot_count as usize));
                self.pending_clicks.clear();
            }
            Clientbound::CloseWindow { window_id } => {
                if self.window.as_ref().map(|w| w.id) == Some(window_id) {
                    self.window = None;
                }
            }
            Clientbound::WindowProperty { window_id, property, value } => {
                if let Some(window) = self.window.as_mut() {
                    if window.id == window_id && property >= 0 {
                        let index = property as usize;
                        if window.properties.len() <= index {
                            window.properties.resize(index + 1, 0);
                        }
                        window.properties[index] = value;
                    }
                }
            }
            Clientbound::ConfirmTransaction { window_id, action_id, accepted } => {
                // Echo the server's verdict, exactly like the Java client.
                if let Some(net) = &self.net {
                    net.send(Serverbound::ConfirmTransaction {
                        window_id,
                        action_number: action_id,
                        accepted,
                    });
                }
                let snapshot = self.pending_clicks.remove(&action_id);
                if !accepted {
                    // The server rejected the prediction: put the window back
                    // the way it was and let its own SetSlot packets resync.
                    if let (Some(window), Some(snapshot)) = (self.window.as_mut(), snapshot) {
                        if window.id == window_id {
                            window.restore(&snapshot);
                            if window.id == 0 {
                                self.inventory.clone_from(&window.slots);
                            }
                        }
                    }
                }
            }
            Clientbound::HeldItemChange(slot) => {
                self.held_slot = slot.clamp(0, 8);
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

    /// Vanilla `WorldProvider.calculateCelestialAngle(worldTime, 1.0F)`:
    /// 0.0 at noon, 0.5 at midnight.
    pub fn celestial_angle(&self) -> f32 {
        // Java's `%` truncates towards zero, so a negative time would stay
        // negative — but the time update already folded the sign into the
        // daylight-cycle flag.
        let i = self.world_time % 24000;
        let mut angle = (i as f32 + 1.0) / 24000.0 - 0.25;
        if angle < 0.0 {
            angle += 1.0;
        }
        if angle > 1.0 {
            angle -= 1.0;
        }
        let blended = 1.0 - ((angle * std::f32::consts::PI).cos() + 1.0) * 0.5;
        angle + (blended - angle) / 3.0
    }

    /// Vanilla `World.getSunBrightness(1.0)`: 1.0 at noon, 0.2 at midnight.
    pub fn sun_brightness(&self) -> f32 {
        let angle = self.celestial_angle();
        let mut brightness = 1.0 - ((angle * std::f32::consts::TAU).cos() * 2.0 + 0.2);
        brightness = brightness.clamp(0.0, 1.0);
        brightness = 1.0 - brightness;
        (brightness * 0.8 + 0.2) * (1.0 - self.world.ambient_darkness)
    }

    /// Daylight factor shared by the sky and cloud colours:
    /// `cos(angle * 2pi) * 2 + 0.5`, clamped.
    fn daylight(&self) -> f32 {
        ((self.celestial_angle() * std::f32::consts::TAU).cos() * 2.0 + 0.5).clamp(0.0, 1.0)
    }

    /// Vanilla `World.getSkyColor`: the biome sky colour scaled by daylight.
    pub fn sky_color(&self) -> [f32; 3] {
        let temp = mc_world::biome::info(self.player_biome()).temperature;
        let base = biome_sky_color(temp);
        let f = self.daylight();
        [base[0] * f, base[1] * f, base[2] * f]
    }

    /// Vanilla `EntityRenderer.updateFogColor` without rain or underwater fog.
    pub fn fog_color(&self) -> [f32; 3] {
        // `f = 0.25 + 0.75 * renderDistance / 32`, then `1 - f^0.25`.
        let f = 0.25 + 0.75 * self.view_distance as f32 / 32.0;
        let blend = 1.0 - f.powf(0.25);
        let angle = self.celestial_angle();
        let day = self.daylight();
        // `WorldProvider.getFogColor`.
        let mut fog = [0.752_941_2, 0.847_058_8, 1.0];
        fog[0] *= day * 0.94 + 0.06;
        fog[1] *= day * 0.94 + 0.06;
        fog[2] *= day * 0.91 + 0.09;
        let _ = angle;
        let sky = self.sky_color();
        [
            fog[0] + (sky[0] - fog[0]) * blend,
            fog[1] + (sky[1] - fog[1]) * blend,
            fog[2] + (sky[2] - fog[2]) * blend,
        ]
    }

    /// Vanilla `World.getCloudColour`, gamma space.
    pub fn cloud_color(&self) -> [f32; 3] {
        let f = self.daylight();
        [f * 0.9 + 0.1, f * 0.9 + 0.1, f * 0.85 + 0.15]
    }

    pub fn player_biome(&self) -> u8 {
        let p = &self.player.motion.pos;
        self.world.biome(p[0].floor() as i32, p[2].floor() as i32)
    }

    /// The colours the sky pass draws with this frame.
    pub fn sky(&self) -> mc_render::Sky {
        mc_render::Sky {
            color: self.sky_color(),
            fog: self.fog_color(),
            light: self.sky_light,
        }
    }

    /// Vanilla `RenderGlobal.renderSky`'s sun and moon quads.
    ///
    /// The quads live in a space rotated `celestialAngle * 360` about X and
    /// then -90 degrees about Y, at ±100 blocks from the eye.
    pub fn build_celestial(&self, camera: &mc_render::Camera) -> (Vec<mc_render::Vertex>, Vec<mc_render::Vertex>) {
        use mc_render::Vertex;
        if !self.world.is_surface() {
            return (Vec::new(), Vec::new());
        }
        let angle = (self.celestial_angle() * 360.0).to_radians();
        let (sin, cos) = angle.sin_cos();
        let eye = [camera.pos[0] as f32, camera.pos[1] as f32, camera.pos[2] as f32];

        // Sky-space (x, y, z) -> world offset, matching Rx(angle) * then
        // Ry(-90).
        let rotate = |x: f32, y: f32, z: f32| {
            let yy = y * cos - z * sin;
            let zz = y * sin + z * cos;
            [eye[0] - zz, eye[1] + yy, eye[2] + x]
        };

        let quad = |size: f32, height: f32, uv0: [f32; 2], uv1: [f32; 2], alpha: u8| {
            let color = [255, 255, 255, alpha];
            let corners = [
                (rotate(-size, height, -size), [uv0[0], uv0[1]]),
                (rotate(size, height, -size), [uv1[0], uv0[1]]),
                (rotate(size, height, size), [uv1[0], uv1[1]]),
                (rotate(-size, height, size), [uv0[0], uv1[1]]),
            ];
            let mut out = Vec::with_capacity(12);
            // Both windings: culling is off in the sky, like vanilla.
            for order in [[0, 1, 2, 0, 2, 3], [0, 2, 1, 0, 3, 2]] {
                for i in order {
                    let (pos, uv) = corners[i];
                    out.push(Vertex { pos, uv, color });
                }
            }
            out
        };

        let sun = quad(30.0, 100.0, [0.0, 0.0], [1.0, 1.0], 255);

        // The moon texture holds eight phases in a 4x2 grid.
        let phase = (self.world_time / 24000).rem_euclid(8) as u32;
        let k = phase % 4;
        let row = phase / 4 % 2;
        let u0 = k as f32 / 4.0;
        let v0 = row as f32 / 2.0;
        let u1 = (k + 1) as f32 / 4.0;
        let v1 = (row + 1) as f32 / 2.0;
        let moon = quad(20.0, -100.0, [u0, v0], [u1, v1], 255);

        (sun, moon)
    }

    /// Builds vanilla's flat cloud layer (`RenderGlobal.renderClouds`).
    ///
    /// The layer covers a 512×512 block square around the camera and samples a
    /// 2048 block period of `clouds.png`, which is why the texture needs a
    /// repeating sampler.
    pub fn build_clouds(&self) -> Vec<mc_render::Vertex> {
        use mc_render::Vertex;
        let mut out = Vec::new();
        // `shouldRenderClouds` and `isSurfaceWorld`.
        if !self.world.is_surface() {
            return out;
        }

        let eye = self.eye_and_look().0;
        let ticks = self.tick_count as f64;
        let height = 128.0f32 + 0.33;
        // Vanilla scrolls the layer east and wraps it every 2048 blocks.
        let scroll_x = (eye[0] + ticks * 0.03) / 2048.0;
        let scroll_z = eye[2] / 2048.0;
        let u0 = (scroll_x - scroll_x.floor()) as f32;
        let v0 = (scroll_z - scroll_z.floor()) as f32;

        let c = self.cloud_color();
        let color = [
            (mc_render::srgb_to_linear(c[0]) * 255.0).round().clamp(0.0, 255.0) as u8,
            (mc_render::srgb_to_linear(c[1]) * 255.0).round().clamp(0.0, 255.0) as u8,
            (mc_render::srgb_to_linear(c[2]) * 255.0).round().clamp(0.0, 255.0) as u8,
            204, // vanilla's 0.8 alpha
        ];
        // Each quad covers 32 blocks; 512 blocks of texture period.
        let step = 32.0f32;
        let scale = 1.0 / 2048.0;
        let mut quad = |x: f32, z: f32| {
            let u = u0 + x * scale;
            let v = v0 + z * scale;
            let du = step * scale;
            let (x0, x1) = (eye[0] as f32 + x, eye[0] as f32 + x + step);
            let (z0, z1) = (eye[2] as f32 + z, eye[2] as f32 + z + step);
            let corners = [
                ([x0, height, z1], [u, v + du]),
                ([x1, height, z1], [u + du, v + du]),
                ([x1, height, z0], [u + du, v]),
                ([x0, height, z0], [u, v]),
            ];
            // Vanilla disables culling for the cloud layer, so emit both
            // windings and let it be visible from below.
            for order in [[0, 1, 2, 0, 2, 3], [0, 2, 1, 0, 3, 2]] {
                for i in order {
                    let (pos, uv) = corners[i];
                    out.push(Vertex { pos, uv, color });
                }
            }
        };

        let mut x = -256.0;
        while x < 256.0 {
            let mut z = -256.0;
            while z < 256.0 {
                quad(x, z);
                z += step;
            }
            x += step;
        }
        out
    }

    fn update_sky(&mut self) {
        let sun = self.sun_brightness();
        // The clear colour and the fog follow the sky light.
        self.sky_light = (0.05 + sun * 0.95).clamp(0.05, 1.0);

        // Light is baked into the vertex colours, so a change in daylight means
        // the geometry has to be rebuilt.
        if (sun - self.meshed_sun).abs() > 0.02 {
            self.meshed_sun = sun;
            self.meshes.invalidate_all();
        }
    }

    /// One 20 Hz tick.
    pub fn tick(&mut self) {
        self.tick_count += 1;
        // `WorldClient.tick` advances its own clock unless the server froze it.
        if self.daylight_cycle && self.time_override.is_none() {
            self.world_time = self.world_time.wrapping_add(1);
        }
        self.update_sky();

        if self.state != ConnectionState::Playing {
            return;
        }

        let mut packets: Vec<Serverbound> = Vec::with_capacity(6);

        // Targeting happens before movement, like the vanilla client.
        let (eye, look) = self.eye_and_look();
        self.target = self.world.raycast(eye, look, REACH);

        self.player.tick(&self.world, &mut packets);

        // A container GUI swallows clicks, so the crosshair never swings.
        if self.window.is_some() {
            self.attack = false;
            self.use_item = false;
        }

        let held = self.held_item();
        let input = TickInput {
            world: &self.world,
            target: self.target,
            eye,
            look,
            attack: self.attack,
            use_item: self.use_item,
            held,
            on_ground: self.player.motion.on_ground,
        };
        let (interaction_packets, cleared) = self.interaction.tick(&input);
        packets.extend(interaction_packets);

        if let Some((x, y, z)) = cleared {
            let id = self.world.get_id(x, y, z);
            self.push_dig_sound(id);
            self.world.set_state(x, y, z, 0);
            self.mark_dirty(x >> 4, z >> 4, y >> 4);
        }

        // Placement sounds are client-side too.
        if self.interaction.place_delay == 3 {
            let held = self.held_item();
            if !held.is_empty() {
                self.push_step_sound(held.item_id as u16);
            }
        }

        self.update_footsteps();

        self.entities.tick();

        if let Some(net) = &self.net {
            for packet in packets {
                net.send(packet);
            }
        }
    }

    fn push_dig_sound(&mut self, id: u16) {
        let group = mc_world::block::sound_group(id);
        let variant = (self.tick_count % 4) + 1;
        self.sounds.push((
            format!("minecraft/sounds/dig/{group}{variant}.ogg"),
            0.5,
        ));
    }

    fn push_step_sound(&mut self, id: u16) {
        let group = mc_world::block::sound_group(id);
        let variant = (self.tick_count % 4) + 1;
        self.sounds.push((
            format!("minecraft/sounds/step/{group}{variant}.ogg"),
            0.35,
        ));
    }

    /// Plays a footstep every ~1.6 blocks travelled on the ground.
    fn update_footsteps(&mut self) {
        let moved = {
            let p = &self.player.motion;
            let dx = p.pos[0] - self.player.prev_pos[0];
            let dz = p.pos[2] - self.player.prev_pos[2];
            (dx * dx + dz * dz).sqrt()
        };
        if self.player.motion.on_ground && moved > 0.0 {
            self.step_distance += moved;
            if self.step_distance > 1.6 {
                self.step_distance = 0.0;
                let p = self.player.motion.pos;
                let below = [
                    p[0].floor() as i32,
                    (p[1] - 0.2).floor() as i32,
                    p[2].floor() as i32,
                ];
                let id = self.world.get_id(below[0], below[1], below[2]);
                self.push_step_sound(id);
            }
        }
    }

    pub fn update_meshes(&mut self, renderer: &mut mc_render::Renderer) {
        let center = (self.player.motion.pos[0], self.player.motion.pos[2]);
        self.meshes.evict(renderer, center, self.view_distance);

        let dirty = std::mem::take(&mut self.dirty_sections);
        for key in dirty {
            self.meshes.invalidate(key);
        }

        self.meshes.schedule(
            &self.world,
            self.atlas.clone(),
            center,
            self.view_distance,
            self.meshed_sun,
            self.gamma,
        );
        self.meshes.drain(renderer);
    }

    /// Builds this frame's entity geometry.
    pub fn build_entity_geometry(&self, camera: [f64; 3], partial_ticks: f32) -> Vec<Vertex> {
        let mut vertices = Vec::with_capacity(self.entities.len() * 512);
        let far = (self.view_distance as f64 * 16.0 + 32.0).powi(2);
        entities::emit_entity(&mut vertices, &self.entities, &self.skins, camera, partial_ticks, far);
        vertices
    }

    /// Geometry of dropped items and falling blocks, split by texture: blocks
    /// go to the block atlas list, everything else to the item atlas list.
    pub fn build_item_entities(
        &self,
        camera: [f64; 3],
        block_out: &mut Vec<Vertex>,
        item_out: &mut Vec<Vertex>,
        ticks: u64,
    ) {
        for entity in self.entities.iter() {
            let Some(slot) = entity.item.as_ref() else { continue };
            if slot.is_empty() {
                continue;
            }
            // Items bob and spin on the ground like vanilla.
            let age = (ticks as f32 * 0.1) + entity.id as f32;
            let bob = (age).sin() * 0.06 + 0.18;
            let centre = [entity.pos[0], entity.pos[1] + bob as f64, entity.pos[2]];
            if slot.item_id < 256 && self.block_is_cube(slot.item_id) {
                let state = ((slot.item_id as u16) << 4) | (slot.damage as u16 & 0x0F);
                crate::view_model::emit_cube_at(
                    block_out,
                    &self.atlas,
                    state,
                    centre,
                    age,
                    0.25,
                );
            } else if let Some(uv) = self.item_icon_uv(slot.item_id, slot.damage) {
                crate::view_model::emit_billboard(item_out, uv, centre, camera, 0.4);
            } else if let Some(uv) = self.block_icon_uv(slot.item_id, slot.damage) {
                crate::view_model::emit_billboard(item_out, uv, centre, camera, 0.4);
            }
        }
    }

    /// Geometry of the first-person view model for this frame.
    ///
    /// Returns the held block (block atlas), the held item sprite (item atlas)
    /// and the bare arm, which is drawn with the entity textures.
    pub fn build_held_item(&self, camera: [f64; 3]) -> (Vec<Vertex>, Vec<Vertex>, Vec<Vertex>) {
        let mut block = Vec::new();
        let mut item = Vec::new();
        let mut arm = Vec::new();
        let held = self.held_item();
        let (yaw, pitch) = (self.player.motion.yaw, self.player.motion.pitch);
        let swing = if self.interaction.swing_ticks > 0 {
            1.0 - self.interaction.swing_ticks as f32 / 6.0
        } else {
            0.0
        };

        if held.is_empty() {
            // Empty hand: the player's own arm, from the skin texture.
            if let Some(skin) = self.skins.get("steve") {
                let uv = skin.face_rect(44.0, 20.0, 4.0, 12.0);
                crate::view_model::emit_held_sprite(
                    &mut arm,
                    uv,
                    camera,
                    yaw + 18.0,
                    pitch + 22.0,
                    swing,
                );
            }
        } else if held.item_id < 256 && self.block_is_cube(held.item_id) {
            let state = ((held.item_id as u16) << 4) | (held.damage as u16 & 0x0F);
            crate::view_model::emit_held_block(
                &mut block,
                &self.atlas,
                state,
                camera,
                yaw,
                pitch,
                swing,
            );
        } else if let Some(uv) = self.item_icon_uv(held.item_id, held.damage) {
            crate::view_model::emit_held_sprite(&mut item, uv, camera, yaw, pitch, swing);
        } else if let Some(uv) = self.block_icon_uv(held.item_id, held.damage) {
            crate::view_model::emit_held_sprite(&mut item, uv, camera, yaw, pitch, swing);
        }
        (block, item, arm)
    }

    /// Selection outline around the targeted block.
    pub fn build_outline(&self) -> Vec<Vertex> {
        let Some(hit) = self.target else { return Vec::new() };
        let rect = self.atlas.white_rect;
        let uv = [[rect.u0, rect.v0], [rect.u1, rect.v0], [rect.u1, rect.v1], [rect.u0, rect.v1]];
        let color = [0, 0, 0, 110];
        let e = 0.0035;

        let Aabb { min_x, min_y, min_z, max_x, max_y, max_z } = Aabb::new(
            hit.x as f64 - e,
            hit.y as f64 - e,
            hit.z as f64 - e,
            hit.x as f64 + 1.0 + e,
            hit.y as f64 + 1.0 + e,
            hit.z as f64 + 1.0 + e,
        );

        let corners = [
            [min_x, min_y, min_z],
            [max_x, min_y, min_z],
            [max_x, min_y, max_z],
            [min_x, min_y, max_z],
            [min_x, max_y, min_z],
            [max_x, max_y, min_z],
            [max_x, max_y, max_z],
            [min_x, max_y, max_z],
        ];
        // Six faces, two triangles each.
        let faces = [
            [0, 1, 2, 3], // bottom
            [4, 5, 6, 7], // top
            [0, 1, 5, 4], // -Z
            [3, 2, 6, 7], // +Z
            [0, 3, 7, 4], // -X
            [1, 2, 6, 5], // +X
        ];

        let mut out = Vec::with_capacity(72);
        for face in faces {
            for index in [0usize, 1, 2, 0, 2, 3] {
                let c = corners[face[index]];
                out.push(Vertex {
                    pos: [c[0] as f32, c[1] as f32, c[2] as f32],
                    uv: uv[index],
                    color,
                });
            }
        }
        out
    }

    pub fn protocol_version(&self) -> i32 {
        PROTOCOL_VERSION
    }
}

/// `BiomeGenBase.getSkyColorByTemp`: an HSV hue that shifts with the
/// temperature, converted to RGB.
fn biome_sky_color(temp: f32) -> [f32; 3] {
    let t = (temp / 3.0).clamp(-1.0, 1.0);
    hsv_to_rgb(0.622_222_24 - t * 0.05, 0.5 + t * 0.1, 1.0)
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h = (h.fract() + 1.0).fract() * 6.0;
    let i = h.floor();
    let f = h - i;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));
    match i as i32 % 6 {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

/// Strips `§x` colour codes and the JSON chat envelope to plain text.
fn strip_chat_formatting(input: &str) -> String {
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
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            let start = i + 1;
            let mut j = start;
            while j < bytes.len() && bytes[j] != b'"' {
                j += 1;
            }
            let value = &input[start..j.min(bytes.len())];
            let after = input.get(j.min(bytes.len().saturating_sub(1))..).and_then(|s| s.chars().nth(1));
            if after != Some(':')
                && !value.is_empty()
                && value.chars().next().map(|c| c.is_alphanumeric()).unwrap_or(false)
            {
                out.push_str(value);
            }
            i = j;
        }
        i += 1;
    }
}
