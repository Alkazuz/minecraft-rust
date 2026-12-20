//! The local player: input, the exact 1.8 tick order and the position packets.
//!
//! Tick order mirrors `EntityPlayerSP.onLivingUpdate` → `EntityLivingBase`
//! movement → `onUpdateWalkingPlayer`, including the sprint toggle timer, the
//! flight toggle and the `9e-4` / `20 ticks` thresholds that decide which
//! position packet shape is sent.

use mc_proto::packet::Serverbound;
use mc_world::physics::EntityMotion;
use mc_world::world::World;

#[derive(Debug, Clone, Copy, Default)]
pub struct InputState {
    pub forward: bool,
    pub back: bool,
    pub left: bool,
    pub right: bool,
    pub jump: bool,
    pub sneak: bool,
    pub sprint: bool,
}

pub struct Player {
    pub entity_id: i32,
    pub motion: EntityMotion,

    pub input: InputState,
    /// Movement input after sneak scaling, consumed by the physics step.
    pub move_forward: f32,
    pub move_strafe: f32,
    pub is_jumping: bool,

    pub sprinting_ticks_left: i32,
    pub sprint_toggle_timer: i32,
    pub fly_toggle_timer: i32,

    pub position_update_ticks: i32,
    pub last_reported_pos: [f64; 3],
    pub last_reported_yaw: f32,
    pub last_reported_pitch: f32,
    pub server_sprint_state: bool,
    pub server_sneak_state: bool,

    pub health: f32,
    pub food: i32,
    pub saturation: f32,
    pub game_mode: u8,

    /// Previous tick position, used for interpolation and the speed display.
    pub prev_pos: [f64; 3],
    pub prev_yaw: f32,
    pub prev_pitch: f32,
    pub on_ground_prev: bool,
}

impl Player {
    pub fn new() -> Self {
        let mut motion = EntityMotion::default();
        motion.width = 0.6;
        motion.height = 1.8;
        motion.step_height = 0.6;
        motion.ai_move_speed = 0.1;
        motion.jump_movement_factor = 0.02;
        motion.walk_speed = 0.1;
        motion.fly_speed = 0.05;

        Self {
            entity_id: 0,
            motion,
            input: InputState::default(),
            move_forward: 0.0,
            move_strafe: 0.0,
            is_jumping: false,
            sprinting_ticks_left: 0,
            sprint_toggle_timer: 0,
            fly_toggle_timer: 0,
            position_update_ticks: 0,
            last_reported_pos: [0.0; 3],
            last_reported_yaw: 0.0,
            last_reported_pitch: 0.0,
            server_sprint_state: false,
            server_sneak_state: false,
            health: 20.0,
            food: 20,
            saturation: 5.0,
            game_mode: 0,
            prev_pos: [0.0; 3],
            prev_yaw: 0.0,
            prev_pitch: 0.0,
            on_ground_prev: false,
        }
    }

    pub fn set_position(&mut self, x: f64, y: f64, z: f64) {
        self.motion.set_position(x, y, z);
        self.prev_pos = [x, y, z];
        self.last_reported_pos = [x, y, z];
        self.position_update_ticks = 0;
    }

    /// `EntityLivingBase.setAngles`: the mouse turns the player, and the
    /// camera follows the player's rotation every frame.
    pub fn turn(&mut self, yaw: f32, pitch: f32) {
        let before_pitch = self.motion.pitch;
        let before_yaw = self.motion.yaw;
        self.motion.yaw += yaw * 0.15;
        self.motion.pitch -= pitch * 0.15;
        self.motion.pitch = self.motion.pitch.clamp(-90.0, 90.0);
        self.prev_pitch += self.motion.pitch - before_pitch;
        self.prev_yaw += self.motion.yaw - before_yaw;
    }

    /// Runs one client tick. Packets are appended to `out` in the same order
    /// vanilla sends them.
    pub fn tick(&mut self, world: &World, out: &mut Vec<Serverbound>) {
        self.prev_pos = self.motion.pos;
        self.prev_yaw = self.motion.yaw;
        self.prev_pitch = self.motion.pitch;
        self.on_ground_prev = self.motion.on_ground;

        // --- sprint / sneak timers ---------------------------------------
        if self.sprinting_ticks_left > 0 {
            self.sprinting_ticks_left -= 1;
            if self.sprinting_ticks_left == 0 {
                self.set_sprinting(false);
            }
        }
        if self.sprint_toggle_timer > 0 {
            self.sprint_toggle_timer -= 1;
        }

        let jump_pressed = self.input.jump;
        let sneak_pressed = self.input.sneak;
        const SPRINT_THRESHOLD: f32 = 0.8;
        let was_moving_forward = self.move_forward >= SPRINT_THRESHOLD;

        // --- MovementInput.updatePlayerMoveState -------------------------
        let mut strafe = 0.0f32;
        let mut forward = 0.0f32;
        if self.input.forward {
            forward += 1.0;
        }
        if self.input.back {
            forward -= 1.0;
        }
        if self.input.left {
            strafe += 1.0;
        }
        if self.input.right {
            strafe -= 1.0;
        }
        self.motion.sneaking = sneak_pressed;
        self.is_jumping = jump_pressed;
        if sneak_pressed {
            strafe *= 0.3;
            forward *= 0.3;
        }
        self.move_forward = forward;
        self.move_strafe = strafe;

        let can_sprint = self.food as f32 > 6.0 || self.motion.allow_flying;

        if self.motion.on_ground
            && !sneak_pressed
            && !was_moving_forward
            && self.move_forward >= SPRINT_THRESHOLD
            && !self.motion.sprinting
            && can_sprint
        {
            if self.sprint_toggle_timer <= 0 && !self.input.sprint {
                self.sprint_toggle_timer = 7;
            } else {
                self.set_sprinting(true);
            }
        }

        if !self.motion.sprinting
            && self.move_forward >= SPRINT_THRESHOLD
            && can_sprint
            && self.input.sprint
        {
            self.set_sprinting(true);
        }

        if self.motion.sprinting
            && (self.move_forward < SPRINT_THRESHOLD || self.motion.collided_horizontally || !can_sprint)
        {
            self.set_sprinting(false);
        }

        // --- flight toggle -------------------------------------------------
        if self.motion.allow_flying {
            if !jump_pressed && self.input.jump {
                if self.fly_toggle_timer == 0 {
                    self.fly_toggle_timer = 7;
                } else {
                    self.motion.flying = !self.motion.flying;
                    self.fly_toggle_timer = 0;
                }
            }
        }

        if self.motion.flying {
            if sneak_pressed {
                self.motion.motion[1] -= (self.motion.fly_speed * 3.0) as f64;
            }
            if jump_pressed {
                self.motion.motion[1] += (self.motion.fly_speed * 3.0) as f64;
            }
        }

        self.living_update(world);
        self.update_walking_player(out);

        if self.motion.on_ground && self.motion.flying {
            self.motion.flying = false;
        }
    }

    fn set_sprinting(&mut self, sprinting: bool) {
        self.motion.sprinting = sprinting;
    }

    /// `EntityLivingBase.onLivingUpdate` plus the player's air/fly factor.
    fn living_update(&mut self, world: &World) {
        if self.motion.jump_ticks > 0 {
            self.motion.jump_ticks -= 1;
        }

        // Note: the local player reports `isServerWorld() == true` in vanilla,
        // so it does NOT get the 0.98 velocity damping other client-side
        // entities receive. Removing it is what makes the jump apex land on
        // 1.2522 and walking land on 0.22 blocks/tick.
        for i in 0..3 {
            if self.motion.motion[i].abs() < 0.005 {
                self.motion.motion[i] = 0.0;
            }
        }

        // --- jump ---------------------------------------------------------
        if self.is_jumping {
            self.motion.update_environment(world);
            if self.motion.in_water {
                self.motion.motion[1] += 0.03999999910593033;
            } else if self.motion.in_lava {
                self.motion.motion[1] += 0.03999999910593033;
            } else if self.motion.on_ground && self.motion.jump_ticks == 0 {
                self.motion.jump();
                self.motion.jump_ticks = 10;
            }
        } else {
            self.motion.jump_ticks = 0;
        }

        // --- travel -------------------------------------------------------
        let mut strafe = self.move_strafe * 0.98;
        let mut forward = self.move_forward * 0.98;

        // EntityPlayer.moveEntityWithHeading: flight overrides the factor and
        // damps vertical motion afterwards.
        // Sprinting applies the vanilla +30% movement-speed modifier.
        self.motion.ai_move_speed = if self.motion.sprinting {
            self.motion.walk_speed * 1.3
        } else {
            self.motion.walk_speed
        };
        self.motion.jump_movement_factor = if self.motion.sprinting {
            0.02 * 1.3
        } else {
            0.02
        };

        if self.motion.flying && !self.motion.riding {
            let saved = self.motion.motion[1];
            let factor_before = self.motion.jump_movement_factor;
            self.motion.jump_movement_factor =
                self.motion.fly_speed * if self.motion.sprinting { 2.0 } else { 1.0 };
            self.motion.move_with_heading(world, strafe, forward);
            self.motion.motion[1] = saved * 0.6;
            self.motion.jump_movement_factor = factor_before;
        } else {
            self.motion.move_with_heading(world, strafe, forward);
        }

        strafe *= 0.98;
        forward *= 0.98;
        let _ = (strafe, forward);
    }

    /// `onUpdateWalkingPlayer`: sprint/sneak state changes and the position
    /// packet, with vanilla's change thresholds.
    fn update_walking_player(&mut self, out: &mut Vec<Serverbound>) {
        if self.motion.sprinting != self.server_sprint_state {
            out.push(Serverbound::EntityAction {
                entity_id: self.entity_id,
                action: if self.motion.sprinting { 3 } else { 4 },
                jump_boost: 0,
            });
            self.server_sprint_state = self.motion.sprinting;
        }

        if self.motion.sneaking != self.server_sneak_state {
            out.push(Serverbound::EntityAction {
                entity_id: self.entity_id,
                action: if self.motion.sneaking { 0 } else { 1 },
                jump_boost: 0,
            });
            self.server_sneak_state = self.motion.sneaking;
        }

        let bb = self.motion.bounding_box();
        let dx = self.motion.pos[0] - self.last_reported_pos[0];
        let dy = bb.min_y - self.last_reported_pos[1];
        let dz = self.motion.pos[2] - self.last_reported_pos[2];
        let dyaw = self.motion.yaw - self.last_reported_yaw;
        let dpitch = self.motion.pitch - self.last_reported_pitch;

        let moved = dx * dx + dy * dy + dz * dz > 9.0e-4 || self.position_update_ticks >= 20;
        let turned = dyaw != 0.0 || dpitch != 0.0;

        if self.motion.riding {
            out.push(Serverbound::PlayerPositionLook {
                x: self.motion.motion[0],
                y: -999.0,
                z: self.motion.motion[2],
                yaw: self.motion.yaw,
                pitch: self.motion.pitch,
                on_ground: self.motion.on_ground,
            });
        } else if moved && turned {
            out.push(Serverbound::PlayerPositionLook {
                x: self.motion.pos[0],
                y: bb.min_y,
                z: self.motion.pos[2],
                yaw: self.motion.yaw,
                pitch: self.motion.pitch,
                on_ground: self.motion.on_ground,
            });
        } else if moved {
            out.push(Serverbound::PlayerPosition {
                x: self.motion.pos[0],
                y: bb.min_y,
                z: self.motion.pos[2],
                on_ground: self.motion.on_ground,
            });
        } else if turned {
            out.push(Serverbound::PlayerLook {
                yaw: self.motion.yaw,
                pitch: self.motion.pitch,
                on_ground: self.motion.on_ground,
            });
        } else {
            out.push(Serverbound::Player { on_ground: self.motion.on_ground });
        }

        self.position_update_ticks += 1;

        if moved {
            self.last_reported_pos = [self.motion.pos[0], bb.min_y, self.motion.pos[2]];
            self.position_update_ticks = 0;
        }
        if turned {
            self.last_reported_yaw = self.motion.yaw;
            self.last_reported_pitch = self.motion.pitch;
        }
    }

    /// Eye height used by the camera (vanilla: 1.62 standing, 1.54 sneaking).
    pub fn eye_height(&self) -> f64 {
        if self.motion.sneaking {
            1.54
        } else {
            1.62
        }
    }

    /// Applies server-authoritative position from `S08PlayerPosLook`.
    pub fn apply_server_position(
        &mut self,
        x: f64,
        y: f64,
        z: f64,
        yaw: f32,
        pitch: f32,
        flags: u8,
    ) {
        let mut new_x = x;
        let mut new_y = y;
        let mut new_z = z;
        let mut new_yaw = yaw;
        let mut new_pitch = pitch;

        if flags & 0x01 != 0 {
            new_x += self.motion.pos[0];
        }
        if flags & 0x02 != 0 {
            new_y += self.motion.pos[1];
        }
        if flags & 0x04 != 0 {
            new_z += self.motion.pos[2];
        }
        if flags & 0x08 != 0 {
            new_yaw += self.motion.yaw;
        }
        if flags & 0x10 != 0 {
            new_pitch += self.motion.pitch;
        }

        self.motion.pos = [new_x, new_y, new_z];
        self.motion.motion = [0.0; 3];
        self.motion.yaw = new_yaw;
        self.motion.pitch = new_pitch;
        self.last_reported_pos = [new_x, new_y, new_z];
        self.last_reported_yaw = new_yaw;
        self.last_reported_pitch = new_pitch;
        self.position_update_ticks = 0;
        self.prev_pos = [new_x, new_y, new_z];
        self.prev_yaw = new_yaw;
        self.prev_pitch = new_pitch;
    }
}

impl Default for Player {
    fn default() -> Self {
        Self::new()
    }
}
