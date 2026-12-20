//! Movement replication.
//!
//! This module reproduces the vanilla 1.8 movement pipeline: the swept-AABB
//! resolution in `move_entity`, the sneak edge guard, step-up handling, the
//! per-tick friction/gravity application in `move_entity_with_heading`, and the
//! jump impulse. Constant values, operation order and the float/double split
//! are kept identical, because a server-side anticheat re-simulates these
//! values and compares them against the positions we report.

use crate::math::{clamp_double, floor_double, Aabb};
use crate::world::World;

/// State of a moving entity (the local player uses this directly).
#[derive(Debug, Clone)]
pub struct EntityMotion {
    pub pos: [f64; 3],
    pub motion: [f64; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub width: f64,
    pub height: f64,

    pub on_ground: bool,
    pub collided_horizontally: bool,
    pub collided_vertically: bool,
    pub step_height: f32,
    pub no_clip: bool,
    pub in_web: bool,
    pub fall_distance: f64,

    pub jump_ticks: i32,
    pub is_jumping: bool,
    pub move_strafe: f32,
    pub move_forward: f32,
    pub ai_move_speed: f32,
    pub jump_movement_factor: f32,

    pub sneaking: bool,
    pub sprinting: bool,
    pub flying: bool,
    pub allow_flying: bool,
    pub fly_speed: f32,
    pub walk_speed: f32,

    pub in_water: bool,
    pub in_lava: bool,
    pub on_ladder: bool,
    pub riding: bool,
}

impl Default for EntityMotion {
    fn default() -> Self {
        Self {
            pos: [0.0; 3],
            motion: [0.0; 3],
            yaw: 0.0,
            pitch: 0.0,
            width: 0.6,
            height: 1.8,
            on_ground: false,
            collided_horizontally: false,
            collided_vertically: false,
            step_height: 0.6,
            no_clip: false,
            in_web: false,
            fall_distance: 0.0,
            jump_ticks: 0,
            is_jumping: false,
            move_strafe: 0.0,
            move_forward: 0.0,
            ai_move_speed: 0.1,
            jump_movement_factor: 0.02,
            sneaking: false,
            sprinting: false,
            flying: false,
            allow_flying: false,
            fly_speed: 0.05,
            walk_speed: 0.1,
            in_water: false,
            in_lava: false,
            on_ladder: false,
            riding: false,
        }
    }
}

impl EntityMotion {
    /// Bounding box derived from the position, exactly like `setPosition`.
    #[inline]
    pub fn bounding_box(&self) -> Aabb {
        let half = self.width as f64 / 2.0;
        Aabb::new(
            self.pos[0] - half,
            self.pos[1],
            self.pos[2] - half,
            self.pos[0] + half,
            self.pos[1] + self.height as f64,
            self.pos[2] + half,
        )
    }

    /// Writes a resolved bounding box back into the position (`resetPositionToBB`).
    #[inline]
    pub fn reset_position_to_bb(&mut self, bb: &Aabb) {
        self.pos[0] = (bb.min_x + bb.max_x) * 0.5;
        self.pos[1] = bb.min_y;
        self.pos[2] = (bb.min_z + bb.max_z) * 0.5;
    }

    pub fn set_position(&mut self, x: f64, y: f64, z: f64) {
        self.pos = [x, y, z];
    }

    /// Refreshes the liquid/ladder/web flags from the world.
    pub fn update_environment(&mut self, world: &World) {
        let (x, y, z) = (self.pos[0], self.pos[1], self.pos[2]);
        let ix = floor_double(x);
        let iz = floor_double(z);
        // Sample the block the feet are inside and the one the body occupies.
        let feet_y = floor_double(y + 0.1);
        let body_y = floor_double(y + self.height as f64 * 0.5);
        self.in_water = world.is_water(ix, feet_y, iz) || world.is_water(ix, body_y, iz);
        self.in_lava = world.is_lava(ix, feet_y, iz) || world.is_lava(ix, body_y, iz);
        self.on_ladder = is_ladder(world.get_id(ix, feet_y, iz));
        self.in_web = world.is_web(ix, floor_double(y), iz);
    }

    /// The vanilla `moveEntity` collision resolution.
    pub fn move_entity(&mut self, world: &World, mut x: f64, mut y: f64, mut z: f64) {
        if self.no_clip {
            let bb = self.bounding_box().offset(x, y, z);
            self.reset_position_to_bb(&bb);
            return;
        }

        if self.in_web {
            self.in_web = false;
            x *= 0.25;
            y *= 0.05000000074505806;
            z *= 0.25;
            self.motion = [0.0; 3];
        }

        let mut d3 = x;
        let d4 = y;
        let mut d5 = z;

        // Sneaking on the ground: do not walk off an edge.
        let sneak_guard = self.on_ground && self.sneaking;
        let mut scratch: Vec<Aabb> = Vec::with_capacity(32);
        if sneak_guard {
            let step = 0.05;
            while x != 0.0 {
                let probe = self.bounding_box().offset(x, -1.0, 0.0);
                scratch.clear();
                world.colliding_boxes(&probe, &mut scratch);
                if !scratch.is_empty() {
                    break;
                }
                if x < step && x >= -step {
                    x = 0.0;
                } else if x > 0.0 {
                    x -= step;
                } else {
                    x += step;
                }
                d3 = x;
            }
            while z != 0.0 {
                let probe = self.bounding_box().offset(0.0, -1.0, z);
                scratch.clear();
                world.colliding_boxes(&probe, &mut scratch);
                if !scratch.is_empty() {
                    break;
                }
                if z < step && z >= -step {
                    z = 0.0;
                } else if z > 0.0 {
                    z -= step;
                } else {
                    z += step;
                }
                d5 = z;
            }
            while x != 0.0 && z != 0.0 {
                let probe = self.bounding_box().offset(x, -1.0, z);
                scratch.clear();
                world.colliding_boxes(&probe, &mut scratch);
                if !scratch.is_empty() {
                    break;
                }
                if x < step && x >= -step {
                    x = 0.0;
                } else if x > 0.0 {
                    x -= step;
                } else {
                    x += step;
                }
                d3 = x;
                if z < step && z >= -step {
                    z = 0.0;
                } else if z > 0.0 {
                    z -= step;
                } else {
                    z += step;
                }
                d5 = z;
            }
        }

        // `Entity.moveEntity`, line by line: collect the boxes for the swept
        // box once, then resolve Y, X and Z against the boxes that are actually
        // in the way.
        let start_bb = self.bounding_box();
        let swept = start_bb.add_coord(x, y, z);
        let mut boxes: Vec<Aabb> = Vec::with_capacity(32);
        world.colliding_boxes(&swept, &mut boxes);

        for b in &boxes {
            y = b.calculate_y_offset(&self.bounding_box(), y);
        }
        let bb = self.bounding_box().offset(0.0, y, 0.0);
        self.reset_position_to_bb(&bb);
        let stepped = self.on_ground || (d4 != y && d4 < 0.0);

        for b in &boxes {
            x = b.calculate_x_offset(&self.bounding_box(), x);
        }
        let bb = self.bounding_box().offset(x, 0.0, 0.0);
        self.reset_position_to_bb(&bb);

        for b in &boxes {
            z = b.calculate_z_offset(&self.bounding_box(), z);
        }
        let bb = self.bounding_box().offset(0.0, 0.0, z);
        self.reset_position_to_bb(&bb);

        if self.step_height > 0.0 && stepped && (d3 != x || d5 != z) {
            // Remember the clipped move, retry from the original box with a
            // step up, and keep whichever result travelled further.
            let clipped_x = x;
            let clipped_y = y;
            let clipped_z = z;
            let clipped_bb = self.bounding_box();

            self.reset_position_to_bb(&start_bb);
            y = self.step_height as f64;
            let step_swept = self.bounding_box().add_coord(d3, y, d5);
            let mut step_boxes: Vec<Aabb> = Vec::with_capacity(32);
            world.colliding_boxes(&step_swept, &mut step_boxes);

            // First candidate: step up, then move.
            let base = self.bounding_box();
            let sweep = base.add_coord(d3, 0.0, d5);
            let mut up = y;
            for b in &step_boxes {
                up = b.calculate_y_offset(&sweep, up);
            }
            let mut candidate_a = base.offset(0.0, up, 0.0);
            let mut ax = d3;
            for b in &step_boxes {
                ax = b.calculate_x_offset(&candidate_a, ax);
            }
            candidate_a = candidate_a.offset(ax, 0.0, 0.0);
            let mut az = d5;
            for b in &step_boxes {
                az = b.calculate_z_offset(&candidate_a, az);
            }
            candidate_a = candidate_a.offset(0.0, 0.0, az);

            // Second candidate: move on the ground plane first, then step up.
            let mut candidate_b = self.bounding_box();
            let mut up_b = y;
            for b in &step_boxes {
                up_b = b.calculate_y_offset(&candidate_b, up_b);
            }
            candidate_b = candidate_b.offset(0.0, up_b, 0.0);
            let mut bx = d3;
            for b in &step_boxes {
                bx = b.calculate_x_offset(&candidate_b, bx);
            }
            candidate_b = candidate_b.offset(bx, 0.0, 0.0);
            let mut bz = d5;
            for b in &step_boxes {
                bz = b.calculate_z_offset(&candidate_b, bz);
            }
            candidate_b = candidate_b.offset(0.0, 0.0, bz);

            if ax * ax + az * az > bx * bx + bz * bz {
                x = ax;
                z = az;
                y = -up;
                self.reset_position_to_bb(&candidate_a);
            } else {
                x = bx;
                z = bz;
                y = -up_b;
                self.reset_position_to_bb(&candidate_b);
            }

            for b in &step_boxes {
                y = b.calculate_y_offset(&self.bounding_box(), y);
            }
            let bb = self.bounding_box().offset(0.0, y, 0.0);
            self.reset_position_to_bb(&bb);

            if clipped_x * clipped_x + clipped_z * clipped_z >= x * x + z * z {
                x = clipped_x;
                y = clipped_y;
                z = clipped_z;
                self.reset_position_to_bb(&clipped_bb);
            }
        }

        self.collided_horizontally = d3 != x || d5 != z;
        self.collided_vertically = d4 != y;
        self.on_ground = self.collided_vertically && d4 < 0.0;

        if d3 != x {
            self.motion[0] = 0.0;
        }
        if d5 != z {
            self.motion[2] = 0.0;
        }
        if d4 != y {
            self.motion[1] = 0.0;
        }
    }

    /// Vanilla `moveFlying`: converts input into acceleration along the view yaw.
    pub fn move_flying(&mut self, strafe: f32, forward: f32, friction: f32) {
        let mut f = strafe * strafe + forward * forward;
        if f >= 1.0e-4 {
            f = f.sqrt();
            if f < 1.0 {
                f = 1.0;
            }
            f = friction / f;
            let strafe = strafe * f;
            let forward = forward * f;
            let f1 = (self.yaw * std::f32::consts::PI / 180.0).sin();
            let f2 = (self.yaw * std::f32::consts::PI / 180.0).cos();
            self.motion[0] += (strafe * f2 - forward * f1) as f64;
            self.motion[2] += (forward * f2 + strafe * f1) as f64;
        }
    }

    /// Vanilla `jump`.
    pub fn jump(&mut self) {
        self.motion[1] = 0.42;
        if self.sprinting {
            let f = self.yaw * 0.017453292f32;
            self.motion[0] -= (f.sin() * 0.2f32) as f64;
            self.motion[2] += (f.cos() * 0.2f32) as f64;
        }
    }

    /// Vanilla `moveEntityWithHeading`.
    pub fn move_with_heading(&mut self, world: &World, strafe: f32, forward: f32) {
        self.update_environment(world);

        if !self.in_water || self.allow_flying {
            if !self.in_lava || self.allow_flying {
                let mut friction = 0.91f32;
                if self.on_ground {
                    let ground_y = floor_double(self.bounding_box().min_y) - 1;
                    friction = world.slipperiness_at(
                        floor_double(self.pos[0]),
                        ground_y,
                        floor_double(self.pos[2]),
                    ) * 0.91f32;
                }

                let friction_cubed = friction * friction * friction;
                let accel = if self.on_ground {
                    0.16277136f32 / friction_cubed * self.ai_move_speed
                } else {
                    self.jump_movement_factor
                };

                self.move_flying(strafe, forward, accel);

                let mut friction2 = 0.91f32;
                if self.on_ground {
                    let ground_y = floor_double(self.bounding_box().min_y) - 1;
                    friction2 = world.slipperiness_at(
                        floor_double(self.pos[0]),
                        ground_y,
                        floor_double(self.pos[2]),
                    ) * 0.91f32;
                }

                if self.on_ladder {
                    let limit = 0.15f32;
                    self.motion[0] = clamp_double(self.motion[0], -limit as f64, limit as f64);
                    self.motion[2] = clamp_double(self.motion[2], -limit as f64, limit as f64);
                    self.fall_distance = 0.0;
                    if self.motion[1] < -0.15 {
                        self.motion[1] = -0.15;
                    }
                    if self.sneaking && self.motion[1] < 0.0 {
                        self.motion[1] = 0.0;
                    }
                }

                let (mx, my, mz) = (self.motion[0], self.motion[1], self.motion[2]);
                self.move_entity(world, mx, my, mz);

                if self.collided_horizontally && self.on_ladder {
                    self.motion[1] = 0.2;
                }

                let (bx, bz) = (floor_double(self.pos[0]), floor_double(self.pos[2]));
                if !world.is_loaded(bx, bz) {
                    // Unloaded chunk: vanilla sinks slowly instead of falling.
                    if self.pos[1] > 0.0 {
                        self.motion[1] = -0.1;
                    } else {
                        self.motion[1] = 0.0;
                    }
                } else {
                    self.motion[1] -= 0.08;
                }

                self.motion[1] *= 0.9800000190734863;
                self.motion[0] *= friction2 as f64;
                self.motion[2] *= friction2 as f64;
            } else {
                let start_y = self.pos[1];
                self.move_flying(strafe, forward, 0.02);
                let (mx, my, mz) = (self.motion[0], self.motion[1], self.motion[2]);
                self.move_entity(world, mx, my, mz);
                self.motion[0] *= 0.5;
                self.motion[1] *= 0.5;
                self.motion[2] *= 0.5;
                self.motion[1] -= 0.02;
                if self.collided_horizontally
                    && self.is_offset_position_in_liquid(
                        world,
                        self.motion[0],
                        self.motion[1] + 0.6000000238418579 - self.pos[1] + start_y,
                        self.motion[2],
                    )
                {
                    self.motion[1] = 0.30000001192092896;
                }
            }
        } else {
            let start_y = self.pos[1];
            let mut friction = 0.8f32;
            let mut accel = 0.02f32;
            self.move_flying(strafe, forward, accel);
            let (mx, my, mz) = (self.motion[0], self.motion[1], self.motion[2]);
            self.move_entity(world, mx, my, mz);
            self.motion[0] *= friction as f64;
            self.motion[1] *= 0.800000011920929;
            self.motion[2] *= friction as f64;
            self.motion[1] -= 0.02;
            if self.collided_horizontally
                && self.is_offset_position_in_liquid(
                    world,
                    self.motion[0],
                    self.motion[1] + 0.6000000238418579 - self.pos[1] + start_y,
                    self.motion[2],
                )
            {
                self.motion[1] = 0.30000001192092896;
            }
            let _ = &mut accel;
            let _ = &mut friction;
        }
    }

    fn is_offset_position_in_liquid(
        &self,
        world: &World,
        x: f64,
        y: f64,
        z: f64,
    ) -> bool {
        let bb = self.bounding_box().offset(x, y, z);
        let x0 = floor_double(bb.min_x);
        let x1 = floor_double(bb.max_x + 1.0) - 1;
        let y0 = floor_double(bb.min_y);
        let y1 = floor_double(bb.max_y + 1.0) - 1;
        let z0 = floor_double(bb.min_z);
        let z1 = floor_double(bb.max_z + 1.0) - 1;
        for bx in x0..=x1 {
            for by in y0..=y1 {
                for bz in z0..=z1 {
                    if world.is_water(bx, by, bz) || world.is_lava(bx, by, bz) {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Applies the per-tick flight push used by the local player.
    pub fn apply_fly_vertical(&mut self, up: bool, down: bool) {
        if self.flying {
            if down {
                self.motion[1] -= (self.fly_speed * 3.0) as f64;
            }
            if up {
                self.motion[1] += (self.fly_speed * 3.0) as f64;
            }
        }
    }
}

fn is_ladder(id: u16) -> bool {
    matches!(id, 65 | 106) // ladder, vine
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::ChunkColumn;
    use crate::world::World;

    /// Flat world of 3x3 columns: stone to y=14, grass at y=15, air above.
    fn flat_world() -> World {
        let world = World::new(0);
        for cx in -1..=1 {
            for cz in -1..=1 {
                let mut column = ChunkColumn::new(cx, cz);
                let mut body = Vec::new();
                for s in 0..2usize {
                    for y in 0..16 {
                        let world_y = s * 16 + y;
                        let id: u16 = if world_y < 15 {
                            1
                        } else if world_y == 15 {
                            2
                        } else {
                            0
                        };
                        for _ in 0..256 {
                            body.extend_from_slice(&(id << 4).to_le_bytes());
                        }
                    }
                }
                for _ in 0..2 {
                    body.extend(std::iter::repeat(0u8).take(2048));
                }
                for _ in 0..2 {
                    body.extend(std::iter::repeat(0xFFu8).take(2048));
                }
                body.extend(std::iter::repeat(1u8).take(256));
                column.fill(0b11, &body, true, true);
                world.insert_chunk(column);
            }
        }
        world
    }

    /// One tick of the client player's movement pipeline, in vanilla order:
    /// velocity damping, then the jump impulse, then travel with friction.
    fn tick(world: &World, e: &mut EntityMotion, forward: f32, jump: bool) {
        for i in 0..3 {
            if e.motion[i].abs() < 0.005 {
                e.motion[i] = 0.0;
            }
        }

        if jump && e.on_ground && e.jump_ticks == 0 {
            e.jump();
            e.jump_ticks = 10;
        } else if !jump {
            e.jump_ticks = 0;
        }

        e.ai_move_speed = 0.1;
        e.jump_movement_factor = 0.02;
        e.move_with_heading(world, 0.0, forward * 0.98);
    }

    #[test]
    fn lands_on_the_surface() {
        let world = flat_world();
        let mut entity = EntityMotion::default();
        entity.set_position(8.5, 30.0, 8.5);

        for _ in 0..80 {
            tick(&world, &mut entity, 0.0, false);
        }

        assert!(entity.on_ground, "should have landed");
        assert!(
            (entity.pos[1] - 16.0).abs() < 1e-9,
            "expected to stand on y=16, got {}",
            entity.pos[1]
        );
    }

    #[test]
    fn walls_stop_the_player() {
        // A stone wall one block thick in front of the player (+Z direction).
        let world = flat_world();
        for y in 16..19 {
            for x in 0..16 {
                world.set_state(x, y, 12, (1u16 << 4) | 0);
            }
        }

        let mut entity = EntityMotion::default();
        entity.set_position(8.5, 16.0, 10.5);
        entity.on_ground = true;

        for _ in 0..60 {
            tick(&world, &mut entity, 1.0, false);
        }

        // The body is 0.6 wide, so the closest legal position is 12.0 - 0.3.
        assert!(
            (entity.pos[2] - 11.7).abs() < 1e-9,
            "expected to stop at z=11.7, got {}",
            entity.pos[2]
        );
    }

    #[test]
    fn walking_speed_matches_vanilla() {
        let world = flat_world();
        let mut entity = EntityMotion::default();
        entity.set_position(8.5, 16.0, 8.5);
        entity.on_ground = true;

        // Settle the acceleration, then measure the displacement of one tick.
        for _ in 0..40 {
            tick(&world, &mut entity, 1.0, false);
        }
        let before = entity.pos[2];
        tick(&world, &mut entity, 1.0, false);
        let per_tick = entity.pos[2] - before;
        let per_second = per_tick * 20.0;
        println!("walking: {per_tick:.4} blocks/tick = {per_second:.3} blocks/s");
        // 0.2159 blocks/tick is exactly vanilla's documented 4.317 blocks/s:
        // a = 0.1 * 0.98 (input scaled by the 0.98 travel factor), friction
        // f = 0.6 * 0.91, displacement = a * f / (1 - f) + a.
        assert!(
            (per_second - 4.317).abs() < 0.01,
            "expected the vanilla 4.317 blocks/s, got {per_second:.3}"
        );
    }

    #[test]
    fn jump_height_matches_vanilla() {
        let world = flat_world();
        let mut entity = EntityMotion::default();
        entity.set_position(8.5, 16.0, 8.5);
        entity.on_ground = true;

        let mut peak: f64 = entity.pos[1];
        for i in 0..40 {
            tick(&world, &mut entity, 0.0, i == 0);
            peak = peak.max(entity.pos[1]);
        }
        let height = peak - 16.0;
        println!("jump height: {height:.4} blocks");
        assert!(
            (height - 1.2522).abs() < 0.02,
            "vanilla jump apex is 1.2522, got {height:.4}"
        );
        assert!(entity.on_ground, "should be back on the ground");
    }

    #[test]
    fn jumping_forward_gains_distance() {
        let world = flat_world();
        let mut entity = EntityMotion::default();
        entity.set_position(8.5, 16.0, 8.5);
        entity.on_ground = true;
        for _ in 0..40 {
            tick(&world, &mut entity, 1.0, false);
        }
        let start = entity.pos[2];
        for i in 0..20 {
            tick(&world, &mut entity, 1.0, i == 0);
        }
        let distance = entity.pos[2] - start;
        println!("jump distance over 1s: {distance:.3} blocks");
        assert!(distance > 3.5, "a running jump should cover more than walking");
    }
}
