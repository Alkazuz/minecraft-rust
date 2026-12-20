//! Off-thread chunk meshing.
//!
//! Sections are meshed on a rayon pool and uploaded to the GPU on the game
//! thread when they are ready. Only sections inside the view distance are
//! meshed, nearest first, with a per-frame budget so frame time stays flat
//! while flying into new terrain.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use mc_render::{mesh_section, Atlas, Colorizer, Renderer, SectionMesh};
use mc_world::world::World;

type SectionKey = (i32, i32, u8);

struct MeshResult {
    key: SectionKey,
    revision: u32,
    mesh: SectionMesh,
}

pub struct MeshScheduler {
    tx: Sender<MeshResult>,
    rx: Receiver<MeshResult>,
    in_flight: HashSet<SectionKey>,
    /// Revision of the geometry currently on the GPU.
    uploaded: HashMap<SectionKey, u32>,
    pool: rayon::ThreadPool,
    /// Biome tint lookup shared by the mesh threads.
    colorizer: Arc<Colorizer>,
    /// Sections queued per frame.
    pub budget: usize,
    pub sections_meshed_last_frame: usize,
}

impl MeshScheduler {
    pub fn new(threads: usize, colorizer: Arc<Colorizer>) -> Self {
        let (tx, rx) = channel();
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads.max(1))
            .thread_name(|i| format!("mesh-{i}"))
            .build()
            .expect("mesh pool");
        Self {
            tx,
            rx,
            in_flight: HashSet::new(),
            uploaded: HashMap::new(),
            pool,
            colorizer,
            budget: 8,
            sections_meshed_last_frame: 0,
        }
    }

    pub fn in_flight(&self) -> usize {
        self.in_flight.len()
    }

    /// Queues sections that are missing or stale, nearest to `center` first.
    pub fn schedule(
        &mut self,
        world: &World,
        atlas: Arc<Atlas>,
        center: (f64, f64),
        view_distance: i32,
        sun: f32,
        gamma: f32,
    ) {
        let pcx = (center.0 as i32) >> 4;
        let pcz = (center.1 as i32) >> 4;

        let mut candidates: Vec<(i32, i32, usize, u32)> = Vec::new();
        for cx in (pcx - view_distance)..=(pcx + view_distance) {
            for cz in (pcz - view_distance)..=(pcz + view_distance) {
                let dx = cx - pcx;
                let dz = cz - pcz;
                if dx * dx + dz * dz > view_distance * view_distance {
                    continue;
                }
                let Some(chunk) = world.chunk(cx, cz) else { continue };
                let guard = chunk.read();
                let revision = guard.revision;
                for sy in 0..16usize {
                    if guard.section_empty(sy) {
                        continue;
                    }
                    let key = (cx, cz, sy as u8);
                    if self.uploaded.get(&key) == Some(&revision) || self.in_flight.contains(&key) {
                        continue;
                    }
                    candidates.push((cx, cz, sy, revision));
                }
            }
        }

        candidates.sort_by_key(|(cx, cz, sy, _)| {
            let dx = cx - pcx;
            let dz = cz - pcz;
            dx * dx + dz * dz + ((*sy as i32) - 4).abs()
        });

        for (cx, cz, sy, revision) in candidates.into_iter().take(self.budget) {
            let Some(padded) = world.padded_section(cx, cz, sy) else { continue };
            let key = (cx, cz, sy as u8);
            self.in_flight.insert(key);
            let atlas = atlas.clone();
            let colorizer = self.colorizer.clone();
            let tx = self.tx.clone();
            self.pool.spawn(move || {
                let mesh = mesh_section(&padded, sy, &atlas, sun, gamma, &colorizer);
                let _ = tx.send(MeshResult { key, revision, mesh });
            });
        }
    }

    /// Uploads finished meshes; returns how many were uploaded.
    pub fn drain(&mut self, renderer: &mut Renderer) -> usize {
        let mut count = 0;
        while let Ok(result) = self.rx.try_recv() {
            self.in_flight.remove(&result.key);
            if result.mesh.is_empty() {
                renderer.remove_section(result.key);
                self.uploaded.remove(&result.key);
                continue;
            }
            renderer.upload_section(result.key, &result.mesh, result.revision);
            self.uploaded.insert(result.key, result.revision);
            count += 1;
        }
        self.sections_meshed_last_frame = count;
        count
    }

    /// Drops geometry for chunks that are far away or unloaded.
    pub fn evict(&mut self, renderer: &mut Renderer, center: (f64, f64), view_distance: i32) {
        let pcx = (center.0 as i32) >> 4;
        let pcz = (center.1 as i32) >> 4;
        let limit = view_distance + 2;
        let mut dropped = Vec::new();
        for key in self.uploaded.keys() {
            let dx = key.0 - pcx;
            let dz = key.1 - pcz;
            if dx * dx + dz * dz > limit * limit {
                dropped.push(*key);
            }
        }
        for key in dropped {
            renderer.remove_section(key);
            self.uploaded.remove(&key);
        }
    }

    pub fn uploaded_sections(&self) -> usize {
        self.uploaded.len()
    }

    /// Forces a section to be re-meshed on the next scheduling pass.
    pub fn invalidate(&mut self, key: SectionKey) {
        self.uploaded.remove(&key);
    }

    /// Re-meshes everything: used when the sky light changes, because the light
    /// level is baked into the vertex colours (vanilla only swaps a lightmap
    /// texture, we have geometry to rebuild).
    pub fn invalidate_all(&mut self) {
        self.uploaded.clear();
    }
}
