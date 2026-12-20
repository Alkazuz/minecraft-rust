//! Block interaction: breaking, placing and the swing animation.
//!
//! The break rate uses the 1.8 formula so the server sees the same progress:
//! `damage_per_tick = efficiency / hardness / (can_harvest ? 30 : 100)`.

use mc_proto::packet::{Serverbound, Slot};
use mc_world::block;
use mc_world::world::{RayHit, World};

/// Interaction reach in blocks, matching the vanilla client.
pub const REACH: f64 = 4.5;

pub struct Breaking {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub progress: f32,
    pub id: u16,
}

pub struct Interaction {
    pub breaking: Option<Breaking>,
    /// Client-side cooldown between placements, like vanilla's right-click delay.
    pub place_delay: i32,
    /// Ticks left of the arm swing animation.
    pub swing_ticks: i32,
    /// Last block the player targeted, for the selection outline.
    pub last_target: Option<RayHit>,
}

impl Default for Interaction {
    fn default() -> Self {
        Self {
            breaking: None,
            place_delay: 0,
            swing_ticks: 0,
            last_target: None,
        }
    }
}

pub struct TickInput<'a> {
    pub world: &'a World,
    pub target: Option<RayHit>,
    pub eye: [f64; 3],
    pub look: [f64; 3],
    pub attack: bool,
    pub use_item: bool,
    pub held: Slot,
    pub on_ground: bool,
}

impl Interaction {
    /// Runs one tick of interaction, returning packets to send and an optional
    /// block to clear locally (instant client-side prediction of a break).
    pub fn tick(&mut self, input: &TickInput<'_>) -> (Vec<Serverbound>, Option<(i32, i32, i32)>) {
        let mut packets = Vec::new();
        self.last_target = input.target;
        if self.place_delay > 0 {
            self.place_delay -= 1;
        }
        if self.swing_ticks > 0 {
            self.swing_ticks -= 1;
        }

        let mut cleared = None;

        // --- breaking ------------------------------------------------------
        match (input.attack, input.target) {
            (true, Some(hit)) => {
                let state = input.world.get_state(hit.x, hit.y, hit.z);
                let id = state >> 4;
                let hardness = block::hardness(id);

                if hardness < 0.0 {
                    self.abort(&mut packets);
                } else {
                    let same_block = self
                        .breaking
                        .as_ref()
                        .map(|b| b.x == hit.x && b.y == hit.y && b.z == hit.z)
                        .unwrap_or(false);

                    if !same_block {
                        self.abort(&mut packets);
                        packets.push(Serverbound::PlayerDigging {
                            status: 0,
                            x: hit.x,
                            y: hit.y as i8,
                            z: hit.z,
                            face: hit.face as i8,
                        });
                        self.breaking = Some(Breaking {
                            x: hit.x,
                            y: hit.y,
                            z: hit.z,
                            progress: 0.0,
                            id,
                        });
                    }

                    let can_harvest = can_harvest(input.held.item_id, id);
                    let efficiency = block::tool_speed(input.held.item_id, id);
                    let divisor = if can_harvest { 30.0 } else { 100.0 };
                    let per_tick = efficiency / hardness.max(0.01) / divisor;

                    if let Some(breaking) = self.breaking.as_mut() {
                        breaking.progress += per_tick;
                        if breaking.progress >= 1.0 || block::is_instant(id) {
                            packets.push(Serverbound::PlayerDigging {
                                status: 2,
                                x: hit.x,
                                y: hit.y as i8,
                                z: hit.z,
                                face: hit.face as i8,
                            });
                            cleared = Some((hit.x, hit.y, hit.z));
                            self.breaking = None;
                        }
                    }
                }
            }
            (false, _) => {
                if self.breaking.is_some() {
                    self.abort(&mut packets);
                }
            }
            (true, None) => {
                if self.breaking.is_some() {
                    self.abort(&mut packets);
                }
                if self.swing_ticks == 0 {
                    packets.push(Serverbound::Animation);
                    self.swing_ticks = 6;
                }
            }
        }

        // --- placing -------------------------------------------------------
        if input.use_item && self.place_delay == 0 && !input.held.is_empty() {
            if let Some(hit) = input.target {
                let (px, py, pz, face) = placement_position(input.world, &hit);
                let point = [
                    input.eye[0] + input.look[0] * hit.distance,
                    input.eye[1] + input.look[1] * hit.distance,
                    input.eye[2] + input.look[2] * hit.distance,
                ];
                packets.push(Serverbound::BlockPlacement {
                    x: px,
                    y: py.max(0) as u8,
                    z: pz,
                    face,
                    held_item: input.held.clone(),
                    cursor_x: (point[0] - px as f64) as f32,
                    cursor_y: (point[1] - py as f64) as f32,
                    cursor_z: (point[2] - pz as f64) as f32,
                });
                packets.push(Serverbound::Animation);
                self.place_delay = 4;
                self.swing_ticks = 6;
            } else if self.swing_ticks == 0 {
                packets.push(Serverbound::Animation);
                self.swing_ticks = 6;
            }
        }

        (packets, cleared)
    }

    fn abort(&mut self, packets: &mut Vec<Serverbound>) {
        if let Some(breaking) = self.breaking.take() {
            packets.push(Serverbound::PlayerDigging {
                status: 1,
                x: breaking.x,
                y: breaking.y as i8,
                z: breaking.z,
                face: 0,
            });
        }
    }
}

/// Where a right-click would place a block, and with which face id.
fn placement_position(world: &World, hit: &RayHit) -> (i32, i32, i32, u8) {
    let id = world.get_id(hit.x, hit.y, hit.z);
    let replaceable = matches!(id, 0 | 8 | 9 | 31 | 32 | 37 | 38 | 39 | 40 | 51 | 78 | 106 | 115);
    if replaceable {
        return (hit.x, hit.y, hit.z, hit.face);
    }
    let (dx, dy, dz) = match hit.face {
        0 => (0, -1, 0),
        1 => (0, 1, 0),
        2 => (0, 0, -1),
        3 => (0, 0, 1),
        4 => (-1, 0, 0),
        _ => (1, 0, 0),
    };
    (hit.x + dx, hit.y + dy, hit.z + dz, hit.face)
}

/// Whether the held item can harvest the block (empty hand harvests hand-blocks).
fn can_harvest(held: i16, block_id: u16) -> bool {
    let wanted = block::tool_for(block_id);
    if wanted == block::Tool::None {
        return true;
    }
    block::tool_speed(held, block_id) > 1.0
}
