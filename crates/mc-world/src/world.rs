//! Chunk container and the collision queries the physics needs.

use std::collections::HashMap;
use std::sync::Arc;

use parking_lot::RwLock;

use crate::block::{self, Kind};
use crate::chunk::ChunkColumn;
use crate::math::{floor_double, Aabb};

pub type SharedChunk = Arc<RwLock<ChunkColumn>>;

/// 18x18x18 block neighbourhood of one section, with world offsets.
pub struct PaddedSection {
    pub blocks: [u16; 18 * 18 * 18],
    pub block_light: [u8; 18 * 18 * 18],
    pub sky_light: [u8; 18 * 18 * 18],
    pub biome: [u8; 256],
    pub base_x: i32,
    pub base_y: i32,
    pub base_z: i32,
}

impl PaddedSection {
    /// Padded index for section-local coordinates, clamped to the 18³ window.
    /// Callers may probe one block outside the section (corner lighting), and
    /// clamping keeps that in bounds at the world edge.
    #[inline]
    fn index(x: i32, y: i32, z: i32) -> usize {
        let x = (x + 1).clamp(0, 17) as usize;
        let y = (y + 1).clamp(0, 17) as usize;
        let z = (z + 1).clamp(0, 17) as usize;
        (y * 18 + z) * 18 + x
    }

    /// Block state at section-local coordinates, accepting -1..=16.
    #[inline]
    pub fn block(&self, x: i32, y: i32, z: i32) -> u16 {
        self.blocks[Self::index(x, y, z)]
    }

    #[inline]
    pub fn block_light(&self, x: i32, y: i32, z: i32) -> u8 {
        self.block_light[Self::index(x, y, z)]
    }

    #[inline]
    pub fn sky_light(&self, x: i32, y: i32, z: i32) -> u8 {
        self.sky_light[Self::index(x, y, z)]
    }

    #[inline]
    pub fn biome_at(&self, x: i32, z: i32) -> u8 {
        self.biome[((z & 15) * 16 + (x & 15)) as usize]
    }
}

#[inline]
fn key(x: i32, z: i32) -> i64 {
    ((x as i64) << 32) ^ ((z as i64) & 0xFFFF_FFFF)
}

/// Ray hit result for block targeting.
#[derive(Debug, Clone, Copy)]
pub struct RayHit {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub face: u8,
    pub distance: f64,
}

pub struct World {
    chunks: RwLock<HashMap<i64, SharedChunk>>,
    pub dimension: i8,
    /// Overworld and End have sky light; the Nether does not.
    pub has_sky_light: bool,
    /// Server-provided ambient light level (0..1) from `ChangeGameState`.
    pub ambient_darkness: f32,
}

impl Default for World {
    fn default() -> Self {
        Self::new(0)
    }
}

impl World {
    pub fn new(dimension: i8) -> Self {
        Self {
            chunks: RwLock::new(HashMap::new()),
            dimension,
            has_sky_light: dimension != -1,
            ambient_darkness: 0.0,
        }
    }

    pub fn set_dimension(&mut self, dimension: i8) {
        self.dimension = dimension;
        self.has_sky_light = dimension != -1;
    }

    pub fn clear(&self) {
        self.chunks.write().clear();
    }

    pub fn insert_chunk(&self, column: ChunkColumn) -> SharedChunk {
        let shared = Arc::new(RwLock::new(column));
        self.chunks.write().insert(key(shared.read().x, shared.read().z), shared.clone());
        shared
    }

    pub fn chunk(&self, cx: i32, cz: i32) -> Option<SharedChunk> {
        self.chunks.read().get(&key(cx, cz)).cloned()
    }

    pub fn chunk_count(&self) -> usize {
        self.chunks.read().len()
    }

    /// Snapshot used by the mesh workers.
    pub fn snapshot(&self) -> Vec<(i32, i32, u32, SharedChunk)> {
        self.chunks
            .read()
            .values()
            .filter_map(|c| {
                let g = c.read();
                Some((g.x, g.z, g.revision, c.clone()))
            })
            .collect()
    }

    /// Resident chunk memory in bytes.
    pub fn chunk_bytes(&self) -> usize {
        self.chunks.read().values().map(|c| c.read().bytes()).sum()
    }

    #[inline]
    pub fn get_state(&self, x: i32, y: i32, z: i32) -> u16 {
        if y < 0 || y > 255 {
            return 0;
        }
        let (cx, cz) = (x >> 4, z >> 4);
        let Some(chunk) = self.chunk(cx, cz) else {
            return 0;
        };
        let chunk = chunk.read();
        chunk.get_state((x & 15) as usize, y as usize, (z & 15) as usize)
    }

    #[inline]
    pub fn get_id(&self, x: i32, y: i32, z: i32) -> u16 {
        self.get_state(x, y, z) >> 4
    }

    pub fn set_state(&self, x: i32, y: i32, z: i32, state: u16) {
        if y < 0 || y > 255 {
            return;
        }
        let (cx, cz) = (x >> 4, z >> 4);
        if let Some(chunk) = self.chunk(cx, cz) {
            let mut chunk = chunk.write();
            chunk.set_state((x & 15) as usize, y as usize, (z & 15) as usize, state, self.has_sky_light);
        }
    }

    #[inline]
    pub fn is_loaded(&self, x: i32, z: i32) -> bool {
        self.chunk(x >> 4, z >> 4).is_some()
    }

    /// Biome id at a block column, plains (1) before the column arrives.
    #[inline]
    pub fn biome(&self, x: i32, z: i32) -> u8 {
        match self.chunk(x >> 4, z >> 4) {
            Some(chunk) => chunk.read().biome[((z & 15) * 16 + (x & 15)) as usize],
            None => 1,
        }
    }

    /// True for the overworld, the only dimension with a sky.
    #[inline]
    pub fn is_surface(&self) -> bool {
        self.dimension == 0
    }

    #[inline]
    pub fn block_light(&self, x: i32, y: i32, z: i32) -> u8 {
        let (cx, cz) = (x >> 4, z >> 4);
        match self.chunk(cx, cz) {
            Some(chunk) => chunk.read().block_light((x & 15) as usize, y.max(0) as usize, (z & 15) as usize),
            None => 0,
        }
    }

    #[inline]
    pub fn sky_light(&self, x: i32, y: i32, z: i32) -> u8 {
        let (cx, cz) = (x >> 4, z >> 4);
        match self.chunk(cx, cz) {
            Some(chunk) => chunk.read().sky_light((x & 15) as usize, y.max(0) as usize, (z & 15) as usize),
            None => 15,
        }
    }

    /// All collision boxes of loaded blocks that intersect `bb`.
    ///
    /// Matching vanilla, unloaded blocks do not collide, but the player is
    /// never placed in unloaded terrain.
    pub fn colliding_boxes(&self, bb: &Aabb, out: &mut Vec<Aabb>) {
        let min_x = floor_double(bb.min_x) - 1;
        let max_x = floor_double(bb.max_x) + 1;
        let min_y = floor_double(bb.min_y) - 1;
        let max_y = floor_double(bb.max_y) + 1;
        let min_z = floor_double(bb.min_z) - 1;
        let max_z = floor_double(bb.max_z) + 1;

        for cx in (min_x >> 4)..=(max_x >> 4) {
            for cz in (min_z >> 4)..=(max_z >> 4) {
                let Some(chunk) = self.chunk(cx, cz) else { continue };
                let chunk = chunk.read();
                let x0 = min_x.max(cx << 4);
                let x1 = max_x.min((cx << 4) + 15);
                let z0 = min_z.max(cz << 4);
                let z1 = max_z.min((cz << 4) + 15);
                for x in x0..=x1 {
                    for z in z0..=z1 {
                        for y in min_y..=max_y {
                            if y < 0 || y > 255 {
                                continue;
                            }
                            let state = chunk.get_state((x & 15) as usize, y as usize, (z & 15) as usize);
                            if state == 0 {
                                continue;
                            }
                            let id = state >> 4;
                            let meta = (state & 15) as u8;
                            let d = block::def(id);
                            if !d.solid {
                                continue;
                            }
                            let mut boxes = Vec::with_capacity(2);
                            block::collision_boxes(id, meta, x, y, z, &mut boxes);
                            for b in boxes {
                                if b.intersects(bb) {
                                    out.push(b);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// Sampled for the "in water"/"in lava"/"in web" checks.
    pub fn block_kind_at(&self, x: i32, y: i32, z: i32) -> Kind {
        block::def(self.get_id(x, y, z)).kind
    }

    pub fn is_water(&self, x: i32, y: i32, z: i32) -> bool {
        matches!(self.get_id(x, y, z), 8 | 9)
    }

    pub fn is_lava(&self, x: i32, y: i32, z: i32) -> bool {
        matches!(self.get_id(x, y, z), 10 | 11)
    }

    pub fn is_web(&self, x: i32, y: i32, z: i32) -> bool {
        self.get_id(x, y, z) == 30
    }

    /// Slipperiness of the block under the given position.
    pub fn slipperiness_at(&self, x: i32, y: i32, z: i32) -> f32 {
        block::def(self.get_id(x, y, z)).slippery
    }

    /// Copies an 18x18x18 padded neighbourhood of one 16³ section so mesh
    /// workers can build geometry without touching locks per block.
    pub fn padded_section(&self, cx: i32, cz: i32, sy: usize) -> Option<PaddedSection> {
        const S: usize = 18;
        let base_x = cx << 4;
        let base_y = (sy as i32) << 4;
        let base_z = cz << 4;

        // Grab the up-to-9 columns that the padded region touches, in a stable
        // order to avoid lock-order inversions between worker threads.
        let mut columns: Vec<(i32, i32, SharedChunk)> = Vec::with_capacity(9);
        for dx in -1..=1 {
            for dz in -1..=1 {
                if let Some(chunk) = self.chunk(cx + dx, cz + dz) {
                    columns.push((cx + dx, cz + dz, chunk));
                }
            }
        }
        columns.sort_by_key(|(x, z, _)| (*x, *z));
        if !columns.iter().any(|(x, z, _)| *x == cx && *z == cz) {
            return None;
        }

        let mut blocks = [0u16; S * S * S];
        let mut block_light = [0u8; S * S * S];
        let mut sky_light = [15u8; S * S * S];
        let mut biome = [1u8; 256];

        let find = |x: i32, z: i32| {
            columns
                .iter()
                .find(|(cxx, czz, _)| *cxx == x && *czz == z)
                .map(|(_, _, c)| c.clone())
        };

        if let Some(chunk) = find(cx, cz) {
            biome.copy_from_slice(&chunk.read().biome);
        }

        for ly in -1i32..17 {
            let wy = base_y + ly;
            for lz in -1i32..17 {
                let wz = base_z + lz;
                for lx in -1i32..17 {
                    let wx = base_x + lx;
                    let idx = (((ly + 1) as usize) * S + ((lz + 1) as usize)) * S + ((lx + 1) as usize);
                    if wy < 0 || wy > 255 {
                        blocks[idx] = 0;
                        sky_light[idx] = 15;
                        continue;
                    }
                    let Some((_, _, chunk)) = columns
                        .iter()
                        .find(|(cxx, czz, _)| *cxx == (wx >> 4) && *czz == (wz >> 4))
                    else {
                        continue;
                    };
                    let guard = chunk.read();
                    let (x, y, z) = ((wx & 15) as usize, wy as usize, (wz & 15) as usize);
                    blocks[idx] = guard.get_state(x, y, z);
                    block_light[idx] = guard.block_light(x, y, z);
                    sky_light[idx] = guard.sky_light(x, y, z);
                }
            }
        }

        Some(PaddedSection { blocks, block_light, sky_light, biome, base_x, base_y, base_z })
    }

    /// Voxel raycast matching the vanilla block-picking behaviour closely
    /// enough for placement/breaking packets.
    pub fn raycast(&self, origin: [f64; 3], dir: [f64; 3], max_distance: f64) -> Option<RayHit> {
        let mut x = origin[0].floor() as i32;
        let mut y = origin[1].floor() as i32;
        let mut z = origin[2].floor() as i32;

        let step_x = if dir[0] > 0.0 { 1 } else { -1 };
        let step_y = if dir[1] > 0.0 { 1 } else { -1 };
        let step_z = if dir[2] > 0.0 { 1 } else { -1 };

        let t_delta_x = if dir[0] == 0.0 { f64::INFINITY } else { (1.0 / dir[0]).abs() };
        let t_delta_y = if dir[1] == 0.0 { f64::INFINITY } else { (1.0 / dir[1]).abs() };
        let t_delta_z = if dir[2] == 0.0 { f64::INFINITY } else { (1.0 / dir[2]).abs() };

        let mut t_max_x = if dir[0] == 0.0 {
            f64::INFINITY
        } else if dir[0] > 0.0 {
            (x as f64 + 1.0 - origin[0]) / dir[0]
        } else {
            (origin[0] - x as f64) / -dir[0]
        };
        let mut t_max_y = if dir[1] == 0.0 {
            f64::INFINITY
        } else if dir[1] > 0.0 {
            (y as f64 + 1.0 - origin[1]) / dir[1]
        } else {
            (origin[1] - y as f64) / -dir[1]
        };
        let mut t_max_z = if dir[2] == 0.0 {
            f64::INFINITY
        } else if dir[2] > 0.0 {
            (z as f64 + 1.0 - origin[2]) / dir[2]
        } else {
            (origin[2] - z as f64) / -dir[2]
        };

        let mut face = 0u8;
        for _ in 0..512 {
            let id = self.get_id(x, y, z);
            if id != 0 {
                let d = block::def(id);
                if d.kind != Kind::Air && d.kind != Kind::Liquid && d.kind != Kind::Invisible {
                    let distance = match face {
                        0 => t_max_x,
                        1 => t_max_y,
                        2 => t_max_z,
                        _ => 0.0,
                    };
                    return Some(RayHit { x, y, z, face, distance: distance.min(max_distance) });
                }
            }
            if t_max_x < t_max_y && t_max_x < t_max_z {
                if t_max_x > max_distance {
                    return None;
                }
                x += step_x;
                t_max_x += t_delta_x;
                face = if step_x > 0 { 4 } else { 5 };
            } else if t_max_y < t_max_z {
                if t_max_y > max_distance {
                    return None;
                }
                y += step_y;
                t_max_y += t_delta_y;
                face = if step_y > 0 { 0 } else { 1 };
            } else {
                if t_max_z > max_distance {
                    return None;
                }
                z += step_z;
                t_max_z += t_delta_z;
                face = if step_z > 0 { 2 } else { 3 };
            }
        }
        None
    }
}
