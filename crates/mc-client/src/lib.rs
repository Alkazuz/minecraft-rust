//! Client-side game logic: the fixed 20 Hz tick loop, local player movement,
//! network session handling and chunk meshing.

pub mod game;
pub mod hud;
pub mod mesh_sched;
pub mod player;
pub mod timer;

pub use game::{ConnectionState, Game};
pub use player::{InputState, Player};
pub use timer::Timer;
