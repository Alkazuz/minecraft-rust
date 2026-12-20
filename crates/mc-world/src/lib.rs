//! World model and player physics for a 1.8.x server.
//!
//! The physics code in [`physics`] is a line-by-line port of the vanilla
//! collision/movement maths (same constants, same order of operations, same
//! float/double mix) so that server-side anticheats that compare our motion to
//! the motion the server simulates see no discrepancy.

pub mod biome;
pub mod block;
pub mod chunk;
pub mod math;
pub mod physics;
pub mod world;

pub use biome::BiomeInfo;
pub use block::{BlockDef, Kind};
pub use chunk::ChunkColumn;
pub use math::Aabb;
pub use physics::EntityMotion;
pub use world::World;
