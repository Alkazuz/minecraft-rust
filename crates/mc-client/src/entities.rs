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
        // Without a head-rotation packet the head simply follows the body.
        self.head_yaw = self.yaw;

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

/// Maps texture pixels onto a rectangle of the entity atlas.
#[derive(Clone, Copy)]
pub struct Skin {
    rect: Rect,
    /// Texture size in pixels (skin layouts differ between 64x32 and 64x64).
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

/// How a mob is drawn: which vanilla model, which texture and how big.
#[derive(Clone, Copy)]
pub struct Appearance {
    pub model: &'static str,
    pub texture: &'static str,
    /// Extra scale on top of the 0.9375 every living model gets.
    pub scale: f32,
    /// True for the models whose body is laid flat by `setRotationAngles`.
    pub quadruped: bool,
}

const fn appearance(model: &'static str, texture: &'static str, scale: f32) -> Appearance {
    Appearance { model, texture, scale, quadruped: false }
}

const fn quadruped(model: &'static str, texture: &'static str) -> Appearance {
    Appearance { model, texture, scale: 1.0, quadruped: true }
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
        let head_yaw = wrap_180(entity.head_yaw - yaw);

        match &entity.kind {
            EntityKind::Player { .. } => {
                if let Some(skin) = skins.get("steve") {
                    draw(out, skin, "biped", false, [px, py, pz], yaw, entity.limb_swing, entity.limb_amount, head_yaw, 1.0);
                }
            }
            EntityKind::Mob { mob_type, .. } => {
                let look = mob_appearance(*mob_type);
                if let Some(skin) = skins.get(look.texture) {
                    draw(out, skin, look.model, look.quadruped, [px, py, pz], yaw, entity.limb_swing, entity.limb_amount, head_yaw, look.scale);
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

/// Draws one model at `origin`.
#[allow(clippy::too_many_arguments)]
fn draw(
    out: &mut Vec<Vertex>,
    skin: &Skin,
    model_name: &str,
    quadruped: bool,
    origin: [f64; 3],
    yaw: f32,
    swing: f32,
    amount: f32,
    head_yaw: f32,
    scale_mul: f32,
) {
    let Some(def) = crate::models::model(model_name) else {
        return;
    };
    // `RendererLivingEntity.doRender` scales every living model by 0.9375.
    let scale = (1.0 / 16.0) * 0.9375 * scale_mul;
    let origin = [origin[0] as f32, origin[1] as f32, origin[2] as f32];
    let yaw = yaw.to_radians();

    for boxdef in def.boxes {
        // The hat/armor overlay copies the head and would z-fight with it.
        if boxdef.group.contains("wear") || boxdef.group.contains("Armor") {
            continue;
        }
        let [rx, ry] = group_rotation(boxdef.group, quadruped, swing, amount, head_yaw);
        emit_box(out, skin, def, boxdef, origin, yaw, scale, rx.to_radians(), ry.to_radians());
    }
}

/// Rotation of a model group, in degrees around X and Y.
///
/// Follows the vanilla `setRotationAngles` for the common families: the head
/// follows where the mob looks, arms and legs swing out of phase while walking
/// and a quadruped's body is turned 90 degrees so it lies flat.
fn group_rotation(group: &str, quadruped: bool, swing: f32, amount: f32, head_yaw: f32) -> [f32; 2] {
    let t = swing * 0.6662;
    let lower = group.to_ascii_lowercase();
    let right = lower.contains("right");
    let left = lower.contains("left");

    if lower.contains("head") {
        return [0.0, head_yaw];
    }
    if lower.contains("arm") {
        // `bipedRightArm` swings opposite to `bipedLeftArm`.
        let phase = if right { t + std::f32::consts::PI } else { t };
        return [phase.cos() * amount * 57.29578, 0.0];
    }
    if lower.contains("leg") {
        let phase = if right || lower.ends_with('2') || lower.ends_with('3') {
            t + std::f32::consts::PI
        } else {
            t
        };
        let _ = left;
        return [phase.cos() * 1.4 * amount * 57.29578, 0.0];
    }
    if lower.contains("body") || lower.contains("torso") {
        // `ModelQuadruped.setRotationAngles` lays the body down.
        return [if quadruped { 90.0 } else { 0.0 }, 0.0];
    }
    if lower.contains("wing") {
        return [0.0, 0.0];
    }
    [0.0, 0.0]
}

/// Emits the six faces of one box of a model.
///
/// `BoxDef` holds vanilla model-space numbers: y grows downwards and the box
/// corner is relative to the group's rotation point. The mapping to our space is
/// `(x, foot - y, -z)`, which turns the model around so that it faces +Z.
#[allow(clippy::too_many_arguments)]
fn emit_box(
    out: &mut Vec<Vertex>,
    skin: &Skin,
    def: &crate::models::ModelDef,
    b: &crate::models::BoxDef,
    origin: [f32; 3],
    yaw: f32,
    scale: f32,
    rx: f32,
    ry: f32,
) {
    let [px, py, pz] = b.pivot;
    let x1 = px + b.offset[0];
    let y1 = py + b.offset[1];
    let z1 = pz + b.offset[2];
    let x2 = x1 + b.size[0];
    let y2 = y1 + b.size[1];
    let z2 = z1 + b.size[2];

    // ModelBox vertex order.
    let a = [x1, y1, z1];
    let c = [x2, y1, z1];
    let d = [x2, y2, z1];
    let e = [x1, y2, z1];
    let f = [x1, y1, z2];
    let g = [x2, y1, z2];
    let h = [x2, y2, z2];
    let i = [x1, y2, z2];

    let (w, hh, dd) = (b.size[0], b.size[1], b.size[2]);
    let [u, v] = b.uv;
    // Quads of `ModelBox`: (vertices, u1, v1, u2, v2).
    let quads: [([ [f32; 3]; 4], f32, f32, f32, f32); 6] = [
        ([g, c, d, h], u + dd + w, v + dd, u + dd + w + dd, v + dd + hh),
        ([a, f, i, e], u, v + dd, u + dd, v + dd + hh),
        ([g, f, a, c], u + dd, v, u + dd + w, v + dd),
        ([d, e, i, h], u + dd + w, v + dd, u + dd + w + w, v),
        ([c, a, e, d], u + dd, v + dd, u + dd + w, v + dd + hh),
        ([f, g, h, i], u + 2.0 * dd + w, v + dd, u + 2.0 * dd + 2.0 * w, v + dd + hh),
    ];

    for (corners, u1, v1, u2, v2) in quads {
        // Corners get the texture coordinates in this fixed order.
        let uvs = [[u2, v1], [u1, v1], [u1, v2], [u2, v2]];
        let mut order = [0usize, 1, 2, 3];
        if b.mirror {
            // `flipFace` reverses the quad; undo it so the winding stays put.
            order.reverse();
        }
        let mut out_corners = [[0.0f32; 3]; 4];
        for (slot, index) in order.into_iter().enumerate() {
            out_corners[slot] = to_world(corners[index], b.pivot, def.foot, origin, yaw, scale, rx, ry);
        }
        for index in [0usize, 1, 2, 0, 2, 3] {
            let uv = skin.uv(uvs[index][0], uvs[index][1]);
            out.push(Vertex { pos: out_corners[index], uv, color: [255, 255, 255, 255] });
        }
    }
}

/// Rotates a model-space point around its group pivot and moves it into the
/// world: vanilla space -> our space (y up, feet at zero, facing +Z) -> yaw.
fn to_world(
    p: [f32; 3],
    pivot: [f32; 3],
    foot: f32,
    origin: [f32; 3],
    yaw: f32,
    scale: f32,
    rx: f32,
    ry: f32,
) -> [f32; 3] {
    let lx = p[0] - pivot[0];
    let ly = p[1] - pivot[1];
    let lz = p[2] - pivot[2];

    // Rotate X, then Y (the Z rotation of a few models is not needed here).
    let (sin_x, cos_x) = rx.sin_cos();
    let (y1, z1) = (ly * cos_x - lz * sin_x, ly * sin_x + lz * cos_x);
    let (sin_y, cos_y) = ry.sin_cos();
    let x1 = lx * cos_y + z1 * sin_y;
    let z2 = -lx * sin_y + z1 * cos_y;

    // Model space -> our space, scaled to blocks.
    let wx = (pivot[0] + x1) * scale;
    let wy = (foot - (pivot[1] + y1)) * scale;
    let wz = -(pivot[2] + z2) * scale;

    let (sin_a, cos_a) = yaw.sin_cos();
    [
        origin[0] + wx * cos_a - wz * sin_a,
        origin[1] + wy,
        origin[2] + wx * sin_a + wz * cos_a,
    ]
}

/// Model, texture and size for a mob type id from `S0F SpawnMob`.
fn mob_appearance(mob_type: u8) -> Appearance {
    match mob_type {
        50 => appearance("creeper", "creeper", 1.0),
        51 => appearance("skeleton", "skeleton", 1.0),
        52 => appearance("spider", "spider", 1.0),
        54 => appearance("zombie", "zombie", 1.0),
        55 => appearance("slime", "slime", 1.0),
        56 => appearance("ghast", "ghast", 4.5),
        57 => appearance("zombie", "zombie_pigman", 1.0),
        58 => appearance("enderman", "enderman", 1.0),
        59 => appearance("spider", "cave_spider", 0.7),
        60 => appearance("silverfish", "silverfish", 1.0),
        61 => appearance("blaze", "blaze", 1.0),
        62 => appearance("magmacube", "magma_cube", 1.0),
        65 => appearance("bat", "bat", 1.0),
        66 => appearance("witch", "witch", 1.0),
        67 => appearance("biped", "wither", 1.0),
        68 => appearance("biped", "guardian", 1.0),
        90 => quadruped("pig", "pig"),
        91 => quadruped("sheep1", "sheep"),
        92 => quadruped("cow", "cow"),
        93 => appearance("chicken", "chicken", 1.0),
        94 => appearance("squid", "squid", 1.0),
        95 => quadruped("wolf", "wolf"),
        96 => quadruped("cow", "mooshroom"),
        98 => quadruped("ocelot", "ocelot"),
        99 => appearance("irongolem", "iron_golem", 1.0),
        100 => quadruped("horse", "horse"),
        101 => appearance("rabbit", "rabbit", 1.0),
        120 => appearance("villager", "villager", 1.0),
        _ => appearance("biped", "steve", 1.0),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(model_type: u8) -> ([f32; 3], [f32; 3]) {
        let mut store = EntityStore::default();
        let look = mob_appearance(model_type);
        // A 64x64 white skin stands in for the real texture.
        let rect = Rect { u0: 0.0, v0: 0.0, u1: 1.0, v1: 1.0, x: 0, y: 0, w: 64, h: 64 };
        let skin = Skin { rect, tex_width: 64.0, tex_height: 64.0 };
        let skins = HashMap::from([(look.texture, skin), ("steve", skin)]);
        let _ = look.model;
        store.insert(RemoteEntity::new(
            -1,
            EntityKind::Mob { mob_type: model_type, name: String::new() },
            [0.0, 0.0, 0.0],
        ));
        let mut out = Vec::new();
        emit_entity(&mut out, &store, &skins, [0.0, 0.0, 0.0], 0.0, 1e9);
        let mut min = [f32::MAX; 3];
        let mut max = [f32::MIN; 3];
        for vertex in &out {
            for axis in 0..3 {
                min[axis] = min[axis].min(vertex.pos[axis]);
                max[axis] = max[axis].max(vertex.pos[axis]);
            }
        }
        (min, max)
    }

    #[test]
    fn zombie_stands_on_the_ground() {
        let (min, max) = bounds(54);
        assert!(min[1].abs() < 1e-3, "pés fora do chão: {}", min[1]);
        assert!((max[1] - 1.875).abs() < 1e-3, "altura do zumbi: {}", max[1]);
        // 8 units de corpo mais os bracos, tudo escalado por 0.9375/16.
        let width = max[0] - min[0];
        assert!((width - 0.9375).abs() < 1e-3, "largura: {width}");
    }

    #[test]
    fn quadrupeds_lie_along_z() {
        // `ModelQuadruped.setRotationAngles` deita o corpo: o animal fica mais
        // comprido no eixo z do que alto.
        for id in [90u8, 91, 92, 95] {
            let (min, max) = bounds(id);
            let length = max[2] - min[2];
            let height = max[1] - min[1];
            assert!(min[1].abs() < 1e-2, "mob {id} fora do chao: {}", min[1]);
            assert!(length > height, "mob {id}: comprimento {length} x altura {height}");
            assert!(length > 1.0, "mob {id} curto demais: {length}");
        }
    }

    #[test]
    fn iron_golem_is_tall() {
        let (min, max) = bounds(99);
        assert!(min[1].abs() < 1e-2, "pés fora do chão: {}", min[1]);
        assert!(max[1] > 2.0, "golem baixo demais: {}", max[1]);
    }

    #[test]
    fn mob_faces_the_camera() {
        // With yaw 0 the model's front must point at +Z, so the front face has
        // to be the one closest to a viewer standing at +Z.
        let mut store = EntityStore::default();
        let rect = Rect { u0: 0.0, v0: 0.0, u1: 1.0, v1: 1.0, x: 0, y: 0, w: 64, h: 64 };
        let skin = Skin { rect, tex_width: 64.0, tex_height: 64.0 };
        let skins = HashMap::from([("zombie", skin)]);
        let mut entity = RemoteEntity::new(
            -1,
            EntityKind::Mob { mob_type: 54, name: String::new() },
            [0.0, 0.0, 0.0],
        );
        entity.yaw = 0.0;
        entity.target_yaw = 0.0;
        store.insert(entity);
        let mut out = Vec::new();
        emit_entity(&mut out, &store, &skins, [0.0, 0.0, 0.0], 0.0, 1e9);
        // Head front face (uv 8..16 of a 64px skin) should sit at z = +0.1875.
        let front: Vec<_> = out
            .iter()
            .filter(|vertex| vertex.uv[0] > 0.12 && vertex.uv[0] < 0.26 && vertex.pos[1] > 1.5)
            .collect();
        assert!(!front.is_empty());
        let z = front.iter().map(|v| v.pos[2]).fold(f32::MIN, f32::max);
        assert!((z - 0.234375).abs() < 1e-3, "face frontal em z = {z}");
    }
}
