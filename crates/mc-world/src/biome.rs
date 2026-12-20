//! The 1.8 biome table: temperature, rainfall and water tint.
//!
//! Vanilla stores these on each `BiomeGenBase`; the grass and foliage colours
//! are looked up from the `colormap` textures with them.

/// Per-biome values baked into 1.8.9's `BiomeGenBase`.
#[derive(Debug, Clone, Copy)]
pub struct BiomeInfo {
    /// `BiomeGenBase.temperature`.
    pub temperature: f32,
    /// `BiomeGenBase.rainfall`.
    pub rainfall: f32,
    /// `BiomeGenBase.waterColorMultiplier`, 0xRRGGBB.
    pub water: u32,
}

const DEFAULT: BiomeInfo = BiomeInfo { temperature: 0.5, rainfall: 0.5, water: 0xFFFFFF };

/// Values for one biome id. Ids 128+ are the mutated variants of 128 less.
pub fn info(id: u8) -> BiomeInfo {
    let id = if id >= 128 { id - 128 } else { id };
    match id {
        // Ocean, river, deep ocean.
        0 | 7 | 24 => DEFAULT,
        1 | 16 => BiomeInfo { temperature: 0.8, rainfall: 0.4, ..DEFAULT },
        2 | 17 => BiomeInfo { temperature: 2.0, rainfall: 0.0, ..DEFAULT },
        3 | 20 | 25 | 34 => BiomeInfo { temperature: 0.2, rainfall: 0.3, ..DEFAULT },
        4 | 18 | 29 => BiomeInfo { temperature: 0.7, rainfall: 0.8, ..DEFAULT },
        5 | 19 | 32 | 33 => BiomeInfo { temperature: 0.25, rainfall: 0.8, ..DEFAULT },
        6 => BiomeInfo { temperature: 0.8, rainfall: 0.9, water: 0xE0FF70 },
        8 => BiomeInfo { temperature: 2.0, rainfall: 0.0, ..DEFAULT },
        10 | 11 | 12 | 13 => BiomeInfo { temperature: 0.0, rainfall: 0.5, ..DEFAULT },
        14 | 15 => BiomeInfo { temperature: 0.9, rainfall: 1.0, ..DEFAULT },
        21 | 22 => BiomeInfo { temperature: 0.95, rainfall: 0.9, ..DEFAULT },
        23 => BiomeInfo { temperature: 0.95, rainfall: 0.8, ..DEFAULT },
        26 => BiomeInfo { temperature: 0.05, rainfall: 0.3, ..DEFAULT },
        27 | 28 => BiomeInfo { temperature: 0.6, rainfall: 0.6, ..DEFAULT },
        30 | 31 => BiomeInfo { temperature: -0.5, rainfall: 0.4, ..DEFAULT },
        35 => BiomeInfo { temperature: 1.2, rainfall: 0.0, ..DEFAULT },
        36 => BiomeInfo { temperature: 1.0, rainfall: 0.0, ..DEFAULT },
        37..=39 => BiomeInfo { temperature: 2.0, rainfall: 0.0, ..DEFAULT },
        _ => DEFAULT,
    }
}
