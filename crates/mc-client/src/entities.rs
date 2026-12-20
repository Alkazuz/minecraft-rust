//! Remote entities: players and mobs.
//!
//! Positions are interpolated over three ticks exactly like the vanilla client
//! (`newPosRotationIncrements`), so other players glide instead of teleporting.
//! Geometry is rebuilt per frame into one dynamic buffer: a humanoid model with
//! the real skin layout for players, a quadruped block model for mobs.

use std::collections::HashMap;

use mc_render::atlas::Rect;
use mc_render::Vertex;

/// What an entity id refers to.
#[derive(Debug, Clone)]
pub enum EntityKind {
    Player { uuid: uuid::Uuid, name: String },
    Mob { mob_type: u8, name: String },
    Object { object_type: i8 },
    Other,
}

pub struct RemoteEntity {
    pub id: i32,
    pub kind: EntityKind,
    /// Interpolated position (what gets drawn).
    pub pos: [f64; 3],
    /// Where the server says it is.
    pub target: [f64; 3],
    pub interp_ticks: i32,
    pub yaw: f32,
    pub target_yaw: f32,
    pub prev_yaw: f32,
    pub pitch: f32,
    pub target_pitch: f32,
    pub head_yaw: f32,
    pub velocity: [f64; 3],
    pub on_ground: bool,
    /// Set on the tick the entity was last touched by a packet.
    pub seen_this_tick: bool,
    /// Client-side animation phase for the walk cycle.
    pub limb_swing: f32,
    pub limb_amount: f32,
    /// Stack carried by a dropped item or a falling block.
    pub item: Option<mc_proto::packet::Slot>,
    /// Custom name from the metadata, shown as a name tag.
    pub name: Option<String>,
}

impl RemoteEntity {
    pub fn new(id: i32, kind: EntityKind, pos: [f64; 3]) -> Self {
        Self {
            id,
            kind,
            pos,
            target: pos,
            interp_ticks: 0,
            yaw: 0.0,
            target_yaw: 0.0,
            prev_yaw: 0.0,
            pitch: 0.0,
            target_pitch: 0.0,
            head_yaw: 0.0,
            velocity: [0.0; 3],
            on_ground: true,
            seen_this_tick: false,
            limb_swing: 0.0,
            limb_amount: 0.0,
            item: None,
            name: None,
        }
    }

    pub fn set_target(&mut self, pos: [f64; 3], ticks: i32) {
        self.target = pos;
        self.interp_ticks = ticks.max(1);
    }

    /// One 20 Hz tick: interpolate towards the server position.
    pub fn tick(&mut self) {
        self.prev_yaw = self.yaw;

        // Projectile/object motion is client-side in vanilla.
        if matches!(self.kind, EntityKind::Object { .. }) && self.velocity != [0.0; 3] {
            self.target[0] += self.velocity[0];
            self.target[1] += self.velocity[1];
            self.target[2] += self.velocity[2];
            self.velocity[1] -= 0.04;
            self.velocity[0] *= 0.98;
            self.velocity[1] *= 0.98;
            self.velocity[2] *= 0.98;
        }

        if self.interp_ticks > 0 {
            let steps = self.interp_ticks as f64;
            for axis in 0..3 {
                self.pos[axis] += (self.target[axis] - self.pos[axis]) / steps;
            }
            self.yaw += wrap_180(self.target_yaw - self.yaw) / steps as f32;
            self.pitch += (self.target_pitch - self.pitch) / steps as f32;
            self.interp_ticks -= 1;
        } else {
            self.pos = self.target;
            self.yaw = self.target_yaw;
        }
        self.head_yaw = wrap_180(self.head_yaw - self.yaw).abs() + self.yaw;

        // Walk cycle amplitude from horizontal speed.
        let speed = (self.velocity[0] * self.velocity[0] + self.velocity[2] * self.velocity[2]).sqrt();
        let target_amount = (speed * 4.0).min(1.0) as f32;
        self.limb_amount += (target_amount - self.limb_amount) * 0.4;
        self.limb_swing += self.limb_amount * 0.6 + 0.05;
    }
}

fn wrap_180(angle: f32) -> f32 {
    let mut a = angle % 360.0;
    if a >= 180.0 {
        a -= 360.0;
    }
    if a < -180.0 {
        a += 360.0;
    }
    a
}

/// Entity store keyed by server id.
#[derive(Default)]
pub struct EntityStore {
    pub entities: HashMap<i32, RemoteEntity>,
}

impl EntityStore {
    pub fn iter(&self) -> impl Iterator<Item = &RemoteEntity> {
        self.entities.values()
    }

    pub fn get(&self, id: i32) -> Option<&RemoteEntity> {
        self.entities.get(&id)
    }

    pub fn get_mut(&mut self, id: i32) -> Option<&mut RemoteEntity> {
        self.entities.get_mut(&id)
    }

    pub fn insert(&mut self, entity: RemoteEntity) {
        self.entities.insert(entity.id, entity);
    }

    pub fn remove(&mut self, id: i32) {
        self.entities.remove(&id);
    }

    pub fn clear(&mut self) {
        self.entities.clear();
    }

    pub fn tick(&mut self) {
        for entity in self.entities.values_mut() {
            entity.tick();
            entity.seen_this_tick = false;
        }
    }

    pub fn len(&self) -> usize {
        self.entities.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entities.is_empty()
    }
}

/// Maps model-space UVs (in 16ths of a block) onto an atlas rectangle.
#[derive(Clone, Copy)]
pub struct Skin {
    rect: Rect,
    /// Texture width in pixels (skin layouts differ between 64x32 and 64x64).
    tex_width: f32,
    tex_height: f32,
}

impl Skin {
    /// UV rectangle of a region of the skin, in skin pixels.
    pub fn face_rect(&self, x: f32, y: f32, w: f32, h: f32) -> [f32; 4] {
        let [u0, v0] = self.uv(x, y);
        let [u1, v1] = self.uv(x + w, y + h);
        [u0, v0, u1, v1]
    }

    #[inline]
    fn uv(&self, px: f32, py: f32) -> [f32; 2] {
        [
            self.rect.u0 + (px / self.tex_width) * (self.rect.u1 - self.rect.u0),
            self.rect.v0 + (py / self.tex_height) * (self.rect.v1 - self.rect.v0),
        ]
    }
}

/// One box of the model: size and position in model units (1 unit = 1/16 block),
/// plus the skin rectangle that covers each face.
struct Part {
    /// Centre of the box in model space.
    centre: [f32; 3],
    size: [f32; 3],
    /// Texture origin of the standard "box unwrap" layout.
    uv: [f32; 2],
    /// Rotation around the X axis in degrees (limbs swing while walking).
    swing: f32,
    /// Extra rotation around the Y axis, used by the head.
    turn: f32,
    /// Pivot for the swing rotation, in model space.
    pivot: [f32; 3],
}

/// Renders a set of entity models into `out`.
pub struct EntityRenderer;

#[allow(clippy::too_many_arguments)]
pub fn emit_entity(
    out: &mut Vec<Vertex>,
    entities: &EntityStore,
    skins: &HashMap<&'static str, Skin>,
    camera: [f64; 3],
    partial_ticks: f32,
    max_distance_sq: f64,
) {
    for entity in entities.entities.values() {
        let dx = entity.pos[0] - camera[0];
        let dy = entity.pos[1] - camera[1];
        let dz = entity.pos[2] - camera[2];
        if dx * dx + dy * dy + dz * dz > max_distance_sq {
            continue;
        }

        // Interpolate between ticks for smooth motion.
        let px = entity.pos[0];
        let py = entity.pos[1];
        let pz = entity.pos[2];

        let yaw = entity.yaw + wrap_180(entity.target_yaw - entity.yaw) * partial_ticks;
        let swing = entity.limb_swing;
        let head_yaw = wrap_180(entity.head_yaw - yaw);

        match &entity.kind {
            EntityKind::Player { .. } => {
                if let Some(skin) = skins.get("steve") {
                    emit_humanoid(out, skin, px, py, pz, yaw, swing, entity.limb_amount, head_yaw);
                }
            }
            EntityKind::Mob { mob_type, .. } => {
                let (key, scale) = mob_appearance(*mob_type);
                if let Some(skin) = skins.get(key) {
                    emit_quadruped(out, skin, px, py, pz, yaw, swing, entity.limb_amount, scale);
                }
            }
            EntityKind::Object { .. } => {
                // Dropped items and other objects carry their own texture: they
                // are drawn by `emit_dropped_item` with the block or item atlas.
            }
            EntityKind::Other => {}
        }
    }
}

/// Humanoid: head, body, two arms, two legs, using the vanilla 64x64 skin layout.
fn emit_humanoid(
    out: &mut Vec<Vertex>,
    skin: &Skin,
    x: f64,
    y: f64,
    z: f64,
    yaw: f32,
    swing: f32,
    amount: f32,
    head_yaw: f32,
) {
    // `RendererLivingEntity.doRender` scales every living model by 0.9375, so a
    // 32-unit model stands 1.875 blocks tall instead of 2.
    let scale = (1.0 / 16.0) * 0.9375;
    let origin = [x as f32, y as f32, z as f32];
    let yaw_rad = yaw.to_radians();

    // `ModelBiped.setRotationAngles`: arms and legs swing out of phase.
    let phase = (swing * 0.6662).sin_cos();
    let (sin_s, cos_s) = phase;
    let arm_r = (cos_s * amount * 57.29578).max(-60.0).min(60.0);
    let arm_l = (-cos_s * amount * 57.29578).max(-60.0).min(60.0);
    let _ = sin_s;
    let parts = [
        // head: 8x8x8 at the top, turned towards where the entity is looking
        Part { centre: [0.0, 28.0, 0.0], size: [8.0, 8.0, 8.0], uv: [0.0, 0.0], swing: 0.0, turn: head_yaw, pivot: [0.0, 24.0, 0.0] },
        // body: 8x12x4
        Part { centre: [0.0, 18.0, 0.0], size: [8.0, 12.0, 4.0], uv: [16.0, 16.0], swing: 0.0, turn: 0.0, pivot: [0.0, 24.0, 0.0] },
        // right arm
        Part { centre: [-6.0, 18.0, 0.0], size: [4.0, 12.0, 4.0], uv: [40.0, 16.0], swing: arm_r, turn: 0.0, pivot: [-6.0, 22.0, 0.0] },
        // left arm
        Part { centre: [6.0, 18.0, 0.0], size: [4.0, 12.0, 4.0], uv: [32.0, 48.0], swing: arm_l, turn: 0.0, pivot: [6.0, 22.0, 0.0] },
        // right leg
        Part { centre: [-2.0, 6.0, 0.0], size: [4.0, 12.0, 4.0], uv: [0.0, 16.0], swing: arm_l, turn: 0.0, pivot: [-2.0, 12.0, 0.0] },
        // left leg
        Part { centre: [2.0, 6.0, 0.0], size: [4.0, 12.0, 4.0], uv: [16.0, 48.0], swing: arm_r, turn: 0.0, pivot: [2.0, 12.0, 0.0] },
    ];

    for part in &parts {
        emit_part(out, skin, origin, yaw_rad, scale, part);
    }
}

/// Quadruped used for mobs: body, head and four legs.
fn emit_quadruped(
    out: &mut Vec<Vertex>,
    skin: &Skin,
    x: f64,
    y: f64,
    z: f64,
    yaw: f32,
    swing: f32,
    amount: f32,
    scale_mul: f32,
) {
    let scale = (1.0 / 16.0) * scale_mul * 0.9375;
    let origin = [x as f32, y as f32, z as f32];
    let yaw_rad = yaw.to_radians();
    let limb = amount * 45.0;
    let _ = swing;

    let parts = [
        Part { centre: [0.0, 14.0, 0.0], size: [8.0, 8.0, 16.0], uv: [28.0, 8.0], swing: 0.0, turn: 0.0, pivot: [0.0, 14.0, 0.0] },
        Part { centre: [0.0, 17.0, -10.0], size: [8.0, 8.0, 8.0], uv: [0.0, 0.0], swing: 0.0, turn: 0.0, pivot: [0.0, 17.0, -6.0] },
        Part { centre: [-3.0, 6.0, -6.0], size: [4.0, 12.0, 4.0], uv: [0.0, 16.0], swing: limb, turn: 0.0, pivot: [-3.0, 12.0, -6.0] },
        Part { centre: [3.0, 6.0, -6.0], size: [4.0, 12.0, 4.0], uv: [0.0, 16.0], swing: -limb, turn: 0.0, pivot: [3.0, 12.0, -6.0] },
        Part { centre: [-3.0, 6.0, 6.0], size: [4.0, 12.0, 4.0], uv: [0.0, 16.0], swing: -limb, turn: 0.0, pivot: [-3.0, 12.0, 6.0] },
        Part { centre: [3.0, 6.0, 6.0], size: [4.0, 12.0, 4.0], uv: [0.0, 16.0], swing: limb, turn: 0.0, pivot: [3.0, 12.0, 6.0] },
    ];

    for part in &parts {
        emit_part(out, skin, origin, yaw_rad, scale, part);
    }
}


/// Emits the six faces of one model part.
///
/// The UV layout follows the standard Minecraft box unwrap: from `uv`, the box
/// occupies a rectangle of width `2*(depth + width)` and height `depth + height`.
fn emit_part(out: &mut Vec<Vertex>, skin: &Skin, origin: [f32; 3], yaw: f32, scale: f32, part: &Part) {
    let [cx, cy, cz] = part.centre;
    let [sx, sy, sz] = part.size;
    let half = [sx * 0.5, sy * 0.5, sz * 0.5];

    let [ux, uy] = part.uv;
    let w = sx;
    let h = sy;
    let d = sz;

    // Face rectangles in texture pixels, following the vanilla unwrap order.
    let faces: [([f32; 3], [[f32; 2]; 4]); 6] = [
        // front (+Z)
        ([0.0, 0.0, 1.0], [[ux + d, uy + d], [ux + d + w, uy + d], [ux + d + w, uy + d + h], [ux + d, uy + d + h]]),
        // back (-Z)
        ([0.0, 0.0, -1.0], [[ux + 2.0 * d + w, uy + d], [ux + 2.0 * d + 2.0 * w, uy + d], [ux + 2.0 * d + 2.0 * w, uy + d + h], [ux + 2.0 * d + w, uy + d + h]]),
        // right (+X)
        ([1.0, 0.0, 0.0], [[ux, uy + d], [ux + d, uy + d], [ux + d, uy + d + h], [ux, uy + d + h]]),
        // left (-X)
        ([-1.0, 0.0, 0.0], [[ux + d + w, uy + d], [ux + 2.0 * d + w, uy + d], [ux + 2.0 * d + w, uy + d + h], [ux + d + w, uy + d + h]]),
        // top (+Y)
        ([0.0, 1.0, 0.0], [[ux + d, uy], [ux + d + w, uy], [ux + d + w, uy + d], [ux + d, uy + d]]),
        // bottom (-Y)
        ([0.0, -1.0, 0.0], [[ux + d + w, uy], [ux + 2.0 * d + w, uy], [ux + 2.0 * d + w, uy + d], [ux + d + w, uy + d]]),
    ];

    let (sin_yaw, cos_yaw) = (yaw.sin(), yaw.cos());
    let (sin_swing, cos_swing) = (part.swing.to_radians().sin(), part.swing.to_radians().cos());
    let (sin_turn, cos_turn) = (part.turn.to_radians().sin(), part.turn.to_radians().cos());

    // Rotate a model-space point: swing around the pivot (X axis), then yaw.
    let transform = |p: [f32; 3]| -> [f32; 3] {
        let mut local = [p[0] - part.pivot[0], p[1] - part.pivot[1], p[2] - part.pivot[2]];
        // Head turn around the pivot's Y axis.
        if part.turn != 0.0 {
            local = [
                local[0] * cos_turn + local[2] * sin_turn,
                local[1],
                -local[0] * sin_turn + local[2] * cos_turn,
            ];
        }
        // Swing around the pivot's X axis.
        let y1 = local[1] * cos_swing - local[2] * sin_swing;
        let z1 = local[1] * sin_swing + local[2] * cos_swing;
        let local = [local[0], y1, z1];
        // Yaw around the entity origin.
        let x2 = local[0] * cos_yaw - local[2] * sin_yaw;
        let z2 = local[0] * sin_yaw + local[2] * cos_yaw;
        [
            origin[0] + (part.pivot[0] + x2) * scale,
            origin[1] + (part.pivot[1] + local[1]) * scale,
            origin[2] + (part.pivot[2] + z2) * scale,
        ]
    };

    for (normal, uvs) in faces {
        // Corner positions of this face on the box, counter-clockwise.
        let corners = face_corners(normal, [cx, cy, cz], half);
        let base = out.len() as u32;
        let _ = base;
        // Two triangles per face, emitted in draw order (no index buffer).
        for index in [0usize, 1, 2, 0, 2, 3] {
            let corner = corners[index];
            let pos = transform(corner);
            let uv = skin.uv(uvs[index][0], uvs[index][1]);
            out.push(Vertex { pos, uv, color: [255, 255, 255, 255] });
        }
    }
}

fn face_corners(normal: [f32; 3], centre: [f32; 3], half: [f32; 3]) -> [[f32; 3]; 4] {
    let [cx, cy, cz] = centre;
    let [hx, hy, hz] = half;
    let (x0, x1) = (cx - hx, cx + hx);
    let (y0, y1) = (cy - hy, cy + hy);
    let (z0, z1) = (cz - hz, cz + hz);
    if normal[2] > 0.0 {
        [[x0, y1, z1], [x1, y1, z1], [x1, y0, z1], [x0, y0, z1]]
    } else if normal[2] < 0.0 {
        [[x1, y1, z0], [x0, y1, z0], [x0, y0, z0], [x1, y0, z0]]
    } else if normal[0] > 0.0 {
        [[x1, y1, z1], [x1, y1, z0], [x1, y0, z0], [x1, y0, z1]]
    } else if normal[0] < 0.0 {
        [[x0, y1, z0], [x0, y1, z1], [x0, y0, z1], [x0, y0, z0]]
    } else if normal[1] > 0.0 {
        [[x0, y1, z0], [x1, y1, z0], [x1, y1, z1], [x0, y1, z1]]
    } else {
        [[x0, y0, z1], [x1, y0, z1], [x1, y0, z0], [x0, y0, z0]]
    }
}

/// Texture and scale for a mob type id from `S0F SpawnMob`.
fn mob_appearance(mob_type: u8) -> (&'static str, f32) {
    match mob_type {
        54 => ("zombie", 1.0),
        50 => ("creeper", 0.9),
        51 => ("skeleton", 1.0),
        52 => ("spider", 0.9),
        90 => ("pig", 0.9),
        91 => ("sheep", 0.9),
        92 => ("cow", 1.1),
        93 => ("chicken", 0.7),
        95 => ("wolf", 0.9),
        120 => ("villager", 1.0),
        _ => ("zombie", 1.0),
    }
}

/// The skin rectangles the models need, built from an entity texture atlas.
pub fn skins_from_atlas(
    rects: &HashMap<&'static str, (Rect, u32, u32)>,
) -> HashMap<&'static str, Skin> {
    rects
        .iter()
        .map(|(name, (rect, width, height))| {
            (
                *name,
                Skin {
                    rect: *rect,
                    tex_width: *width as f32,
                    tex_height: *height as f32,
                },
            )
        })
        .collect()
}
