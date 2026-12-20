//! Headless mode: runs the tick loop and the network session without a window.
//!
//! Useful for validating protocol behaviour, chunk decoding and movement
//! against a real server on a machine without a GPU (CI, servers, debugging).

use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use mc_client::Game;
use mc_proto::net;
use mc_render::assets::Assets;
use mc_render::atlas;

pub fn run(
    assets_dir: &std::path::Path,
    resource_packs: &[std::path::PathBuf],
    server: (String, u16),
    username: String,
    view_distance: i32,
    duration: Duration,
    auto_walk: bool,
) -> anyhow::Result<()> {
    let assets = Assets::new(assets_dir, resource_packs);
    let atlas = std::sync::Arc::new(atlas::build(&assets, &[]));
    let entity_atlas = atlas::build_entity_atlas(&assets);
    println!(
        "atlas: {}x{} ({}px cells, {} animated textures, {} resource packs)",
        atlas.width,
        atlas.height,
        atlas.cell,
        atlas.animated.len(),
        assets.pack_names().len()
    );

    let gui_atlas = std::sync::Arc::new(atlas::build_gui_atlas(&assets));
    let item_atlas = std::sync::Arc::new(atlas::build_item_atlas(&assets));
    let colorizer = std::sync::Arc::new(mc_render::Colorizer::new(&assets));
    let mut game = Game::new(
        atlas,
        &entity_atlas.rects,
        gui_atlas,
        item_atlas,
        view_distance,
        2,
        colorizer,
    );
    let (tx, rx) = channel();
    let handle = net::spawn(server.0.clone(), server.1, username.clone(), false, tx);
    game.connect(server.0.clone(), server.1, username, rx, handle);

    let tick = Duration::from_millis(50);
    let start = Instant::now();
    let mut last_tick = Instant::now();
    let mut last_report = Instant::now();

    while start.elapsed() < duration {
        let now = Instant::now();
        if now.duration_since(last_tick) >= tick {
            last_tick += tick;

            if auto_walk {
                game.player.input.forward = true;
            }

            game.tick();
            game.poll_network();
        }

        if now.duration_since(last_report) >= Duration::from_secs(1) {
            last_report = now;
            let p = &game.player.motion;
            println!(
                "t={:>5.1}s chunks={:<4} ents={:<3} pos=({:>9.3},{:>8.3},{:>9.3}) yaw={:>7.2} ground={} state={:?} chat={}",
                start.elapsed().as_secs_f32(),
                game.world.chunk_count(),
                game.entities.len(),
                p.pos[0],
                p.pos[1],
                p.pos[2],
                p.yaw,
                p.on_ground,
                game.state,
                game.chat.len(),
            );
        }

        std::thread::sleep(Duration::from_millis(2));
    }

    if let Some(reason) = &game.disconnect_reason {
        println!("disconnected: {reason}");
    }

    Ok(())
}
