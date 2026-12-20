//! Resource pack loading test: a Java-style pack that overrides a vanilla
//! texture must win, and its pixels must end up in the atlas.

use std::path::PathBuf;

use mc_render::assets::Assets;
use mc_render::atlas;

/// Writes a solid-colour RGBA PNG using the same encoder the client links.
fn write_png(path: &std::path::Path, size: u32, rgba: [u8; 4]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let file = std::fs::File::create(path).unwrap();
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), size, size);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for _ in 0..size * size {
        pixels.extend_from_slice(&rgba);
    }
    writer.write_image_data(&pixels).unwrap();
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rustcraft-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn pack_overrides_vanilla_texture() {
    let root = temp_dir("pack");
    let pack = root.join("my_pack");
    write_png(
        &pack.join("assets/minecraft/textures/blocks/stone.png"),
        32,
        [255, 0, 0, 255],
    );

    let assets = Assets::new(&root.join("game"), &[pack.clone()]);
    assert_eq!(assets.pack_names().len(), 1);

    let image = assets.texture("stone").expect("stone texture from the pack");
    assert_eq!((image.width, image.height), (32, 32));
    assert_eq!(&image.pixels[0..4], &[255, 0, 0, 255]);

    // The atlas must use the pack's 32px texture, scaled into its cell.
    let atlas = atlas::build(&assets, &[]);
    let rect = atlas.face_rects[(1 << 4) as usize][2];
    let x = rect.x + rect.w / 2;
    let y = rect.y + rect.h / 2;
    let index = ((y * atlas.width + x) * 4) as usize;
    assert_eq!(
        &atlas.pixels[index..index + 4],
        &[255, 0, 0, 255],
        "atlas cell for stone should come from the resource pack"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn missing_textures_fall_back_to_the_checker() {
    let root = temp_dir("missing");
    let assets = Assets::new(&root.join("game"), &[]);
    // Nothing is installed, so every lookup misses.
    assert!(assets.texture("stone").is_none());

    let atlas = atlas::build(&assets, &[]);
    // The magenta/black placeholder must still produce a usable atlas.
    assert!(atlas.width >= 16 && atlas.height >= 16);
    assert_eq!(atlas.face_rects.len(), 4096);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn animated_texture_keeps_all_frames() {
    let root = temp_dir("anim");
    let pack = root.join("anim_pack");
    // A Java animated texture is a vertical strip; 4 frames of 16x16.
    let file = pack.join("assets/minecraft/textures/blocks/water_still.png");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let mut encoder = png::Encoder::new(
        std::io::BufWriter::new(std::fs::File::create(&file).unwrap()),
        16,
        64,
    );
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    let mut pixels = Vec::new();
    for frame in 0..4u8 {
        for _ in 0..16 * 16 {
            pixels.extend_from_slice(&[frame * 60, 0, 0, 255]);
        }
    }
    writer.write_image_data(&pixels).unwrap();
    drop(writer);

    let assets = Assets::new(&root.join("game"), &[pack]);
    let image = assets.texture("water_still").unwrap();
    assert_eq!(image.frame_count(), 4);
    assert_eq!(image.frame(2)[0], 120);

    let atlas = atlas::build(&assets, &[]);
    assert!(
        atlas.animated.iter().any(|a| a.frames.len() == 4),
        "the animation strip should be registered as an animated texture"
    );

    let _ = std::fs::remove_dir_all(&root);
}
