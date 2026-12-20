//! Chunk section meshing.
//!
//! One pass converts a 16³ section into triangles: face culling against the
//! padding, per-vertex smooth lighting (block + sky light averaged over the four
//! cells touching each corner) and classic voxel ambient occlusion. Runs on the
//! rayon pool, never on the game thread.

use mc_world::block::{self, Kind};
use mc_world::math::Aabb;
use mc_world::world::PaddedSection;

use crate::atlas::{Atlas, Rect};

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub pos: [f32; 3],
    pub uv: [f32; 2],
    /// Premultiplied light * ambient-occlusion * biome tint.
    pub color: [u8; 4],
}

#[derive(Default)]
pub struct SectionMesh {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    pub bounds: Option<Aabb>,
}

impl SectionMesh {
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }
}

/// Face order: 0 -Y, 1 +Y, 2 -Z, 3 +Z, 4 -X, 5 +X (protocol convention).
const FACE_NORMALS: [[i32; 3]; 6] = [
    [0, -1, 0],
    [0, 1, 0],
    [0, 0, -1],
    [0, 0, 1],
    [-1, 0, 0],
    [1, 0, 0],
];

/// Corner positions per face (unit cube, counter-clockwise from outside).
const FACE_CORNERS: [[[f32; 3]; 4]; 6] = [
    // -Y
    [[0.0, 0.0, 1.0], [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 0.0, 1.0]],
    // +Y
    [[0.0, 1.0, 0.0], [0.0, 1.0, 1.0], [1.0, 1.0, 1.0], [1.0, 1.0, 0.0]],
    // -Z
    [[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 1.0, 0.0], [1.0, 0.0, 0.0]],
    // +Z
    [[0.0, 0.0, 1.0], [1.0, 0.0, 1.0], [1.0, 1.0, 1.0], [0.0, 1.0, 1.0]],
    // -X
    [[0.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 1.0], [0.0, 1.0, 0.0]],
    // +X
    [[1.0, 0.0, 1.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [1.0, 1.0, 1.0]],
];

/// Tangent axes used to walk the face plane for smooth lighting.
const FACE_TANGENTS: [[[i32; 3]; 2]; 6] = [
    [[1, 0, 0], [0, 0, 1]], // -Y
    [[1, 0, 0], [0, 0, 1]], // +Y
    [[1, 0, 0], [0, 1, 0]], // -Z
    [[1, 0, 0], [0, 1, 0]], // +Z
    [[0, 0, 1], [0, 1, 0]], // -X
    [[0, 0, 1], [0, 1, 0]], // +X
];

/// Ambient occlusion curve indexed by the number of occluding side cells.
const AO_BRIGHTNESS: [f32; 4] = [1.0, 0.8, 0.6, 0.45];

/// How much light each face direction receives, straight from vanilla's
/// `BlockModelRenderer` (`faceBrightness`): top, bottom, north/south, east/west.
const FACE_BRIGHTNESS: [f32; 6] = [
    0.5, // -Y
    1.0, // +Y
    0.8, // -Z
    0.8, // +Z
    0.6, // -X
    0.6, // +X
];

/// Vanilla's light brightness table: `level/(4-3*level)`, straight out of
/// `WorldProvider.generateLightBrightnessTable`.
#[inline]
fn brightness_table(level: u8) -> f32 {
    let level = (level.min(15) as f32) / 15.0;
    level / (4.0 - 3.0 * level)
}

/// The lightmap colour vanilla computes in `EntityRenderer.updateLightmap`.
///
/// It is a three-channel value: sky light is neutral, torch light is warm, and
/// after the gamma pass the sky term turns blue at night — which is why vanilla
/// nights look blue rather than grey.
#[inline]
fn vanilla_light(sky_light: u8, block_light: u8, sun: f32, gamma: f32) -> [f32; 3] {
    let f1 = sun * 0.95 + 0.05;
    let f2 = brightness_table(sky_light) * f1;
    // `torchFlickerX` averages to zero, so the block term keeps its 1.5 gain.
    let f3 = brightness_table(block_light) * 1.5;
    let f4 = f2 * (sun * 0.65 + 0.35);
    let f5 = f4;
    let f6 = f3 * ((f3 * 0.6 + 0.4) * 0.6 + 0.4);
    let f7 = f3 * (f3 * f3 * 0.6 + 0.4);

    let mut rgb = [f4 + f3, f5 + f6, f2 + f7];
    for channel in &mut rgb {
        *channel = *channel * 0.96 + 0.03;
    }
    // Brightness slider: vanilla applies `1 - (1-c)^4` blended by the setting.
    if gamma > 0.0 {
        for channel in &mut rgb {
            let inv = 1.0 - *channel;
            let curve = 1.0 - inv * inv * inv * inv;
            *channel = *channel * (1.0 - gamma) + curve * gamma;
        }
    }
    for channel in &mut rgb {
        *channel = (*channel * 0.96 + 0.03).clamp(0.0, 1.0);
    }
    rgb
}

struct MeshContext<'a> {
    atlas: &'a Atlas,
    /// Sun brightness (0.2 at night, 1.0 at noon) and the brightness slider.
    sun: f32,
    gamma: f32,
}

impl MeshContext<'_> {
    #[inline]
    fn atlas_rect(&self, state: u16) -> &[Rect; 3] {
        &self.atlas.face_rects[(state & 0xFFF) as usize]
    }
}

/// Meshes one section. `sy` is the section index (0..16).
pub fn mesh_section(
    padded: &PaddedSection,
    sy: usize,
    atlas: &Atlas,
    sun: f32,
    gamma: f32,
) -> SectionMesh {
    let ctx = MeshContext { atlas, sun, gamma };
    let mut mesh = SectionMesh {
        vertices: Vec::with_capacity(4096),
        indices: Vec::with_capacity(6144),
        bounds: None,
    };

    let origin_y = (sy as i32) * 16;

    for y in 0..16i32 {
        for z in 0..16i32 {
            for x in 0..16i32 {
                let state = padded.block(x, y, z);
                if state == 0 {
                    continue;
                }
                let id = state >> 4;
                let meta = (state & 15) as u8;
                let def = block::def(id);
                if matches!(def.kind, Kind::Air | Kind::Invisible) {
                    continue;
                }

                let world_x = padded.base_x + x;
                let world_y = origin_y + y;
                let world_z = padded.base_z + z;
                let biome = padded.biome_at(x, z);
                let rects = ctx.atlas_rect(state);
                let tint = biome_tint(def.tint, biome);

                match def.kind {
                    Kind::Cross | Kind::Cobweb => {
                        emit_cross(&mut mesh, &ctx, x, y, z, state, tint, padded);
                    }
                    _ => {
                        emit_boxes(
                            &mut mesh,
                            &ctx,
                            padded,
                            x,
                            y,
                            z,
                            state,
                            id,
                            meta,
                            world_x,
                            world_y,
                            world_z,
                            rects,
                            tint,
                        );
                    }
                }
                let _ = def;
            }
        }
    }

    if !mesh.indices.is_empty() {
        let mut min = [f32::MAX; 3];
        let mut max = [f32::MIN; 3];
        for v in &mesh.vertices {
            for i in 0..3 {
                min[i] = min[i].min(v.pos[i]);
                max[i] = max[i].max(v.pos[i]);
            }
        }
        mesh.bounds = Some(Aabb::new(
            min[0] as f64,
            min[1] as f64,
            min[2] as f64,
            max[0] as f64,
            max[1] as f64,
            max[2] as f64,
        ));
    }

    mesh
}

#[allow(clippy::too_many_arguments)]
fn emit_boxes(
    mesh: &mut SectionMesh,
    ctx: &MeshContext<'_>,
    padded: &PaddedSection,
    x: i32,
    y: i32,
    z: i32,
    state: u16,
    id: u16,
    meta: u8,
    world_x: i32,
    world_y: i32,
    world_z: i32,
    rects: &[Rect; 3],
    tint: [f32; 3],
) {
    // Geometry for the block as a list of axis-aligned boxes, in block space.
    let boxes = block_boxes(id, meta);
    let full_cube = boxes.len() == 1
        && boxes[0].min == [0.0, 0.0, 0.0]
        && boxes[0].max == [1.0, 1.0, 1.0];
    let self_cull = is_self_culling(id);

    for b in &boxes {
        for face in 0..6usize {
            if b.faces & (1 << face) == 0 {
                continue;
            }
            let normal = FACE_NORMALS[face];
            if full_cube {
                let nx = x + normal[0];
                let ny = y + normal[1];
                let nz = z + normal[2];
                let neighbor = padded.block(nx, ny, nz);
                let ndef = block::def(neighbor >> 4);
                if ndef.opaque {
                    continue;
                }
                if self_cull && neighbor == state {
                    continue;
                }
            }

            let texture = match face {
                0 => rects[1], // bottom
                1 => rects[0], // top
                _ => rects[2], // side
            };

            let overlay = if face == 0 || face == 1 {
                None
            } else {
                ctx.atlas.overlays[id as usize]
            };

            let base = mesh.vertices.len() as u32;
            let corners = FACE_CORNERS[face];
            let tangents = FACE_TANGENTS[face];

            for (corner_index, corner) in corners.iter().enumerate() {
                let lx = b.min[0] + (b.max[0] - b.min[0]) * corner[0];
                let ly = b.min[1] + (b.max[1] - b.min[1]) * corner[1];
                let lz = b.min[2] + (b.max[2] - b.min[2]) * corner[2];

                let (u, v) = face_uv(face, lx, ly, lz);
                let uv = map_uv(&texture, u, v);

                // Smooth lighting samples on the outside of the face.
                let (light, ao) = corner_light(
                    padded, x, y, z, normal, tangents, corner, ctx.sun, ctx.gamma,
                );
                // Vanilla multiplies the texture by the lightmap colour and the
                // biome tint in gamma space; our sampling is linear, so the
                // product is converted here and the sRGB target re-encodes it.
                let shade = ao * FACE_BRIGHTNESS[face];
                let color = [
                    (crate::srgb_to_linear(tint[0] * light[0] * shade) * 255.0).clamp(0.0, 255.0)
                        as u8,
                    (crate::srgb_to_linear(tint[1] * light[1] * shade) * 255.0).clamp(0.0, 255.0)
                        as u8,
                    (crate::srgb_to_linear(tint[2] * light[2] * shade) * 255.0).clamp(0.0, 255.0)
                        as u8,
                    255,
                ];

                mesh.vertices.push(Vertex {
                    pos: [
                        (world_x as f32) + lx,
                        (world_y as f32) + ly,
                        (world_z as f32) + lz,
                    ],
                    uv,
                    color,
                });
                let _ = (corner_index, overlay);
            }

            mesh.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_cross(
    mesh: &mut SectionMesh,
    ctx: &MeshContext<'_>,
    x: i32,
    y: i32,
    z: i32,
    state: u16,
    tint: [f32; 3],
    padded: &PaddedSection,
) {
    let rect = ctx.atlas_rect(state)[2];
    let light = vanilla_light(
        padded.sky_light(x, y, z),
        padded.block_light(x, y, z),
        ctx.sun,
        ctx.gamma,
    );
    // Cross-shaped plants are lit like an upward face in vanilla.
    let color = [
        (crate::srgb_to_linear(tint[0] * light[0] * FACE_BRIGHTNESS[1]) * 255.0).clamp(0.0, 255.0)
            as u8,
        (crate::srgb_to_linear(tint[1] * light[1] * FACE_BRIGHTNESS[1]) * 255.0).clamp(0.0, 255.0)
            as u8,
        (crate::srgb_to_linear(tint[2] * light[2] * FACE_BRIGHTNESS[1]) * 255.0).clamp(0.0, 255.0)
            as u8,
        255,
    ];

    let (fx, fy, fz) = (x as f32, y as f32, z as f32);
    // Two quads on the diagonals, drawn double sided.
    let quads: [[[f32; 3]; 4]; 2] = [
        [
            [fx + 0.15, fy, fz + 0.15],
            [fx + 0.15, fy + 1.0, fz + 0.15],
            [fx + 0.85, fy + 1.0, fz + 0.85],
            [fx + 0.85, fy, fz + 0.85],
        ],
        [
            [fx + 0.85, fy, fz + 0.15],
            [fx + 0.85, fy + 1.0, fz + 0.15],
            [fx + 0.15, fy + 1.0, fz + 0.85],
            [fx + 0.15, fy, fz + 0.85],
        ],
    ];
    let uvs = [[0.0, 1.0], [0.0, 0.0], [1.0, 0.0], [1.0, 1.0]];
    for quad in &quads {
        let base = mesh.vertices.len() as u32;
        for (i, corner) in quad.iter().enumerate() {
            let uv = map_uv(&rect, uvs[i][0], uvs[i][1]);
            mesh.vertices.push(Vertex { pos: *corner, uv, color });
        }
        mesh.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        // Back face so plants are visible from both sides.
        mesh.indices.extend_from_slice(&[base + 2, base + 1, base, base + 3, base + 2, base]);
    }
}

#[inline]
fn map_uv(rect: &Rect, u: f32, v: f32) -> [f32; 2] {
    [
        rect.u0 + (rect.u1 - rect.u0) * u,
        rect.v0 + (rect.v1 - rect.v0) * v,
    ]
}

#[inline]
fn face_uv(face: usize, x: f32, y: f32, z: f32) -> (f32, f32) {
    match face {
        0 => (x, z),           // -Y
        1 => (x, 1.0 - z),     // +Y
        2 => (x, 1.0 - y),     // -Z
        3 => (1.0 - x, 1.0 - y), // +Z
        4 => (1.0 - z, 1.0 - y), // -X
        _ => (z, 1.0 - y),     // +X
    }
}

#[allow(clippy::too_many_arguments)]
fn corner_light(
    padded: &PaddedSection,
    x: i32,
    y: i32,
    z: i32,
    normal: [i32; 3],
    tangents: [[i32; 3]; 2],
    corner: &[f32; 3],
    sun: f32,
    gamma: f32,
) -> ([f32; 3], f32) {
    // Which side of the face this corner sits on, along each tangent.
    let sign1 = if corner_in_positive(tangents[0], corner) { 1 } else { -1 };
    let sign2 = if corner_in_positive(tangents[1], corner) { 1 } else { -1 };

    let nx = x + normal[0];
    let ny = y + normal[1];
    let nz = z + normal[2];

    let sample = |dx: i32, dy: i32, dz: i32| -> (u8, u8, bool) {
        let sx = nx + dx;
        let sy = ny + dy;
        let sz = nz + dz;
        let state = padded.block(sx, sy, sz);
        let opaque = block::def(state >> 4).opaque;
        (padded.block_light(sx, sy, sz), padded.sky_light(sx, sy, sz), opaque)
    };

    let s1 = sample(tangents[0][0] * sign1, tangents[0][1] * sign1, tangents[0][2] * sign1);
    let s2 = sample(tangents[1][0] * sign2, tangents[1][1] * sign2, tangents[1][2] * sign2);
    let c = sample(
        tangents[0][0] * sign1 + tangents[1][0] * sign2,
        tangents[0][1] * sign1 + tangents[1][1] * sign2,
        tangents[0][2] * sign1 + tangents[1][2] * sign2,
    );

    let occluders = s1.2 as u8 + s2.2 as u8 + c.2 as u8;
    let ao_index = match occluders {
        0 => 0,
        1 => 1,
        2 => 2,
        _ => 3,
    };

    let mut bl_sum = 0u32;
    let mut sl_sum = 0u32;
    let mut count = 0u32;
    for (bl, sl, opaque) in [s1, s2, c] {
        if opaque && ao_index == 3 {
            continue;
        }
        bl_sum += bl as u32;
        sl_sum += sl as u32;
        count += 1;
    }
    let (avg_bl, avg_sl) = if count == 0 {
        (padded.block_light(nx, ny, nz), padded.sky_light(nx, ny, nz))
    } else {
        (
            (bl_sum / count) as u8,
            (sl_sum / count) as u8,
        )
    };

    (
        vanilla_light(avg_sl, avg_bl, sun, gamma),
        AO_BRIGHTNESS[ao_index],
    )
}

#[inline]
fn corner_in_positive(axis: [i32; 3], corner: &[f32; 3]) -> bool {
    axis[0] * (corner[0] as i32) + axis[1] * (corner[1] as i32) + axis[2] * (corner[2] as i32) > 0
        || (axis[0] == 0 && axis[1] == 0 && axis[2] == 0)
}

/// Blocks that should hide their own internal faces (like vanilla glass).
#[inline]
fn is_self_culling(id: u16) -> bool {
    matches!(
        id,
        20 | 79 | 95 | 18 | 8 | 9 | 159 | 101 | 102 | 158 | 160 | 163
    )
}

/// Render geometry for a block, in block space.
pub struct RenderBox {
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub faces: u8,
}

const ALL_FACES: u8 = 0b111111;

fn full() -> Vec<RenderBox> {
    vec![RenderBox { min: [0.0; 3], max: [1.0; 3], faces: ALL_FACES }]
}

fn block_boxes(id: u16, meta: u8) -> Vec<RenderBox> {
    let def = block::def(id);
    match def.kind {
        Kind::Cube | Kind::Piston => full(),
        Kind::Slab => {
            if meta & 0x8 != 0 {
                vec![RenderBox { min: [0.0, 0.5, 0.0], max: [1.0, 1.0, 1.0], faces: ALL_FACES }]
            } else {
                vec![RenderBox { min: [0.0, 0.0, 0.0], max: [1.0, 0.5, 1.0], faces: ALL_FACES }]
            }
        }
        Kind::Stairs => {
            let up = meta & 0x4 != 0;
            let mut boxes = Vec::with_capacity(2);
            if up {
                boxes.push(RenderBox { min: [0.0, 0.5, 0.0], max: [1.0, 1.0, 1.0], faces: ALL_FACES });
                let b = match meta & 0x3 {
                    0 => RenderBox { min: [0.0, 0.0, 0.5], max: [1.0, 0.5, 1.0], faces: ALL_FACES },
                    1 => RenderBox { min: [0.0, 0.0, 0.0], max: [1.0, 0.5, 0.5], faces: ALL_FACES },
                    2 => RenderBox { min: [0.5, 0.0, 0.0], max: [1.0, 0.5, 1.0], faces: ALL_FACES },
                    _ => RenderBox { min: [0.0, 0.0, 0.0], max: [0.5, 0.5, 1.0], faces: ALL_FACES },
                };
                boxes.push(b);
            } else {
                boxes.push(RenderBox { min: [0.0, 0.0, 0.0], max: [1.0, 0.5, 1.0], faces: ALL_FACES });
                let b = match meta & 0x3 {
                    0 => RenderBox { min: [0.0, 0.5, 0.5], max: [1.0, 1.0, 1.0], faces: ALL_FACES },
                    1 => RenderBox { min: [0.0, 0.5, 0.0], max: [1.0, 1.0, 0.5], faces: ALL_FACES },
                    2 => RenderBox { min: [0.5, 0.5, 0.0], max: [1.0, 1.0, 1.0], faces: ALL_FACES },
                    _ => RenderBox { min: [0.0, 0.5, 0.0], max: [0.5, 1.0, 1.0], faces: ALL_FACES },
                };
                boxes.push(b);
            }
            boxes
        }
        Kind::Fence | Kind::FenceGate => {
            vec![RenderBox { min: [0.375, 0.0, 0.375], max: [0.625, 1.5, 0.625], faces: ALL_FACES }]
        }
        Kind::Pane => {
            vec![RenderBox { min: [0.4375, 0.0, 0.4375], max: [0.5625, 1.0, 0.5625], faces: ALL_FACES }]
        }
        Kind::Torch => {
            vec![RenderBox { min: [0.4, 0.0, 0.4], max: [0.6, 0.625, 0.6], faces: ALL_FACES }]
        }
        Kind::Flat => {
            let h = match id {
                78 => (meta as f32 + 1.0) * 0.125,
                169 => 0.0625,
                93 | 94 | 147 | 148 => 0.125,
                _ => 0.0625,
            };
            vec![RenderBox { min: [0.0, 0.0, 0.0], max: [1.0, h, 1.0], faces: ALL_FACES }]
        }
        Kind::Cactus => {
            vec![RenderBox { min: [0.0625, 0.0, 0.0625], max: [0.9375, 0.9375, 0.9375], faces: ALL_FACES }]
        }
        Kind::Ladder => {
            vec![RenderBox { min: [0.0, 0.0, 0.9], max: [1.0, 1.0, 1.0], faces: 0b000100 }]
        }
        Kind::Door => {
            let open = meta & 0x4 != 0;
            if open {
                vec![RenderBox { min: [0.0, 0.0, 0.8125], max: [1.0, 1.0, 1.0], faces: ALL_FACES }]
            } else {
                vec![RenderBox { min: [0.0, 0.0, 0.0], max: [0.1875, 1.0, 1.0], faces: ALL_FACES }]
            }
        }
        Kind::Trapdoor => {
            if meta & 0x8 != 0 {
                vec![RenderBox { min: [0.0, 0.0, 0.0], max: [1.0, 0.1875, 1.0], faces: ALL_FACES }]
            } else {
                vec![RenderBox { min: [0.0, 0.8125, 0.0], max: [1.0, 1.0, 1.0], faces: ALL_FACES }]
            }
        }
        Kind::Liquid => full(),
        Kind::Fire | Kind::Cross | Kind::Cobweb | Kind::Invisible | Kind::Air => Vec::new(),
    }
}

/// Grass/foliage/water tints per biome, matching vanilla's palette closely
/// enough that plains/forest/desert read correctly.
#[inline]
pub fn biome_tint(tint: block::Tint, biome: u8) -> [f32; 3] {
    let (grass, foliage) = match biome {
        0 | 10 => ([0.56, 0.74, 0.35], [0.48, 0.68, 0.32]), // ocean, frozen ocean
        1 | 129 => ([0.56, 0.74, 0.35], [0.48, 0.68, 0.32]), // plains
        2..=4 | 132 | 30..=31 | 27 | 28 | 29 | 157 => {
            ([0.47, 0.65, 0.30], [0.38, 0.58, 0.26])
        } // forest/taiga
        5..=6 | 134 | 133 => ([0.47, 0.65, 0.30], [0.38, 0.58, 0.26]), // taiga
        7 | 11 => ([0.47, 0.65, 0.30], [0.38, 0.58, 0.26]),  // river
        8..=9 | 130 | 131 => ([0.56, 0.74, 0.35], [0.48, 0.68, 0.32]), // swamp
        12..=21 | 149 | 151 => ([0.63, 0.68, 0.31], [0.60, 0.66, 0.30]), // desert/savanna
        32..=39 | 160..=161 => ([0.65, 0.63, 0.30], [0.58, 0.58, 0.28]), // warm
        23..=26 | 152 | 153 => ([0.56, 0.74, 0.35], [0.48, 0.68, 0.32]), // jungle-ish
        _ => ([0.56, 0.74, 0.35], [0.48, 0.68, 0.32]),
    };
    let color = match tint {
        block::Tint::None => [1.0, 1.0, 1.0],
        block::Tint::Grass => grass,
        block::Tint::Foliage => foliage,
        block::Tint::Water => [0.25, 0.42, 0.90],
    };
    color
}
