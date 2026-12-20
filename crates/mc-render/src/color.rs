//! Biome tint colours, read from vanilla's `colormap` textures.
//!
//! 1.8 multiplies grass, leaves and water by a colour looked up from a 256x256
//! texture indexed by the biome temperature and rainfall, exactly like
//! `ColorizerGrass` and `ColorizerFoliage` do.

use crate::assets::Assets;
use crate::Image;

pub struct Colorizer {
    grass: Option<Image>,
    foliage: Option<Image>,
}

impl Colorizer {
    /// Loads `textures/colormap/grass.png` and `foliage.png`, honouring
    /// resource packs.
    pub fn new(assets: &Assets) -> Self {
        Self {
            grass: assets.texture("colormap/grass"),
            foliage: assets.texture("colormap/foliage"),
        }
    }

    /// An empty colorizer; every lookup returns white.
    pub fn empty() -> Self {
        Self { grass: None, foliage: None }
    }

    /// `ColorizerGrass.getGrassColor`.
    pub fn grass(&self, temperature: f32, rainfall: f32) -> [f32; 3] {
        sample(self.grass.as_ref(), temperature, rainfall)
    }

    /// `ColorizerFoliage.getFoliageColor`.
    pub fn foliage(&self, temperature: f32, rainfall: f32) -> [f32; 3] {
        sample(self.foliage.as_ref(), temperature, rainfall)
    }
}

fn sample(image: Option<&Image>, temperature: f32, rainfall: f32) -> [f32; 3] {
    let Some(image) = image else { return [1.0, 1.0, 1.0] };
    let temperature = temperature.clamp(0.0, 1.0);
    let rainfall = rainfall.clamp(0.0, 1.0);
    // Vanilla: `rainfall *= temperature`, then indexes with
    // `((1 - rainfall * temperature) * 255) << 8 | ((1 - temperature) * 255)`.
    let x = ((1.0 - temperature) * 255.0) as u32;
    let y = ((1.0 - rainfall * temperature) * 255.0) as u32;
    let x = x.min(image.width.saturating_sub(1));
    let y = y.min(image.height.saturating_sub(1));
    let index = ((y * image.width + x) * 4) as usize;
    match image.pixels.get(index..index + 3) {
        Some(px) => [px[0] as f32 / 255.0, px[1] as f32 / 255.0, px[2] as f32 / 255.0],
        None => [1.0, 1.0, 1.0],
    }
}

/// `BiomeGenBase.getGrassColorAtPos` for every biome, including the ones that
/// ignore the colormap.
pub fn grass_color(biome: u8, x: i32, z: i32, colorizer: &Colorizer) -> [f32; 3] {
    let id = if biome >= 128 { biome - 128 } else { biome };
    match id {
        // Swamps alternate between two fixed greens; the patch noise is
        // cosmetic, so the dominant one is used.
        6 => rgb(6975545),
        // Roofed forest halves the colormap colour towards a dark green.
        29 => {
            let base = info_color(id, colorizer, false);
            let i = (as_u32(base) & 0x00FE_FEFE) + 2634762;
            rgb(i >> 1)
        }
        // Mesa has its own dry grass colour.
        37..=39 => rgb(9470285),
        _ => {
            let _ = (x, z);
            info_color(id, colorizer, false)
        }
    }
}

/// `BiomeGenBase.getFoliageColorAtPos`.
pub fn foliage_color(biome: u8, colorizer: &Colorizer) -> [f32; 3] {
    let id = if biome >= 128 { biome - 128 } else { biome };
    match id {
        6 => rgb(6975545),
        _ => info_color(id, colorizer, true),
    }
}

/// `BiomeGenBase.waterColorMultiplier`.
pub fn water_color(biome: u8) -> [f32; 3] {
    rgb(mc_world::biome::info(biome).water)
}

fn info_color(id: u8, colorizer: &Colorizer, foliage: bool) -> [f32; 3] {
    let info = mc_world::biome::info(id);
    if foliage {
        colorizer.foliage(info.temperature, info.rainfall)
    } else {
        colorizer.grass(info.temperature, info.rainfall)
    }
}

fn rgb(color: u32) -> [f32; 3] {
    [
        ((color >> 16) & 0xFF) as f32 / 255.0,
        ((color >> 8) & 0xFF) as f32 / 255.0,
        (color & 0xFF) as f32 / 255.0,
    ]
}

fn as_u32(color: [f32; 3]) -> u32 {
    let byte = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u32;
    byte(color[0]) << 16 | byte(color[1]) << 8 | byte(color[2])
}
