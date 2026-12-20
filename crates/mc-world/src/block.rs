//! The 1.8 block registry: collision shape, render kind, slipperiness and the
//! texture names used by the mesher.
//!
//! Block states arrive from the server as `id << 4 | meta`. Instead of a
//! dedicated table per state we keep one definition per id plus a variant list
//! selected by metadata, which is how vanilla's block models work anyway.

use std::sync::LazyLock;

use crate::math::Aabb;

/// How a block is turned into geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Air,
    /// Full opaque/transparent cube.
    Cube,
    /// Two crossed quads (plants, saplings, flowers).
    Cross,
    Slab,
    Stairs,
    Fence,
    FenceGate,
    /// Glass pane, iron bars: thin quad cross-section.
    Pane,
    Torch,
    /// Thin flat layer (snow, carpet, redstone wire, rails).
    Flat,
    Liquid,
    Cactus,
    Ladder,
    Door,
    Trapdoor,
    Piston,
    Cobweb,
    Fire,
    /// No geometry at all (barrier, portal, light).
    Invisible,
}

/// Biome tint applied by the mesher.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tint {
    None,
    Grass,
    Foliage,
    Water,
}

#[derive(Debug, Clone, Copy)]
pub struct Variant {
    pub top: &'static str,
    pub bottom: &'static str,
    pub side: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct BlockDef {
    pub name: &'static str,
    pub kind: Kind,
    pub solid: bool,
    pub opaque: bool,
    pub liquid: bool,
    pub slippery: f32,
    pub variants: &'static [Variant],
    pub tint: Tint,
    /// Light emitted by the block, used for the held-item/ambient pass.
    pub emissive: bool,
    /// Extra texture drawn on top of the side faces (grass/foliage overlay).
    pub side_overlay: Option<&'static str>,
}

impl BlockDef {
    const fn air() -> Self {
        Self {
            name: "air",
            kind: Kind::Air,
            solid: false,
            opaque: false,
            liquid: false,
            slippery: 0.6,
            variants: &[Variant { top: "stone", bottom: "stone", side: "stone" }],
            tint: Tint::None,
            emissive: false,
            side_overlay: None,
        }
    }

    /// Texture variant for a metadata value, clamped to the list.
    pub fn variant(&self, meta: u8) -> &Variant {
        let idx = (meta as usize).min(self.variants.len().saturating_sub(1));
        &self.variants[idx]
    }
}

macro_rules! one {
    ($t:expr) => {
        &[Variant { top: $t, bottom: $t, side: $t }]
    };
}

macro_rules! tbs {
    ($t:expr, $b:expr, $s:expr) => {
        &[Variant { top: $t, bottom: $b, side: $s }]
    };
}

macro_rules! many {
    ($($t:expr),+ $(,)?) => {
        &[$(Variant { top: $t, bottom: $t, side: $t }),+]
    };
}

const fn b(
    name: &'static str,
    kind: Kind,
    solid: bool,
    opaque: bool,
    variants: &'static [Variant],
) -> BlockDef {
    BlockDef {
        name,
        kind,
        solid,
        opaque,
        liquid: false,
        slippery: 0.6,
        variants,
        tint: Tint::None,
        emissive: false,
        side_overlay: None,
    }
}

const fn liquid(name: &'static str, variants: &'static [Variant]) -> BlockDef {
    BlockDef {
        name,
        kind: Kind::Liquid,
        solid: false,
        opaque: false,
        liquid: true,
        slippery: 0.6,
        variants,
        tint: Tint::Water,
        emissive: false,
        side_overlay: None,
    }
}

const fn cross(name: &'static str, variants: &'static [Variant], tint: Tint) -> BlockDef {
    BlockDef {
        name,
        kind: Kind::Cross,
        solid: false,
        opaque: false,
        liquid: false,
        slippery: 0.6,
        variants,
        tint,
        emissive: false,
        side_overlay: None,
    }
}

const fn glass(name: &'static str, variants: &'static [Variant]) -> BlockDef {
    BlockDef {
        name,
        kind: Kind::Cube,
        solid: true,
        opaque: false,
        liquid: false,
        slippery: 0.6,
        variants,
        tint: Tint::None,
        emissive: false,
        side_overlay: None,
    }
}

const WOOL: [&str; 16] = [
    "wool_colored_white",
    "wool_colored_orange",
    "wool_colored_magenta",
    "wool_colored_light_blue",
    "wool_colored_yellow",
    "wool_colored_lime",
    "wool_colored_pink",
    "wool_colored_gray",
    "wool_colored_silver",
    "wool_colored_cyan",
    "wool_colored_purple",
    "wool_colored_blue",
    "wool_colored_brown",
    "wool_colored_green",
    "wool_colored_red",
    "wool_colored_black",
];

const GLASS_COLORS: [&str; 16] = [
    "glass_white",
    "glass_orange",
    "glass_magenta",
    "glass_light_blue",
    "glass_yellow",
    "glass_lime",
    "glass_pink",
    "glass_gray",
    "glass_silver",
    "glass_cyan",
    "glass_purple",
    "glass_blue",
    "glass_brown",
    "glass_green",
    "glass_red",
    "glass_black",
];


const CLAY_COLORS: [&str; 16] = [
    "hardened_clay_stained_white",
    "hardened_clay_stained_orange",
    "hardened_clay_stained_magenta",
    "hardened_clay_stained_light_blue",
    "hardened_clay_stained_yellow",
    "hardened_clay_stained_lime",
    "hardened_clay_stained_pink",
    "hardened_clay_stained_gray",
    "hardened_clay_stained_silver",
    "hardened_clay_stained_cyan",
    "hardened_clay_stained_purple",
    "hardened_clay_stained_blue",
    "hardened_clay_stained_brown",
    "hardened_clay_stained_green",
    "hardened_clay_stained_red",
    "hardened_clay_stained_black",
];

static REGISTRY: LazyLock<Box<[BlockDef; 256]>> = LazyLock::new(|| build());

/// Look up a block id. Unknown ids behave like stone so that a server running
/// custom content still gives us correct collision.
pub fn def(id: u16) -> &'static BlockDef {
    let idx = (id & 0xFF) as usize;
    let d = &REGISTRY[idx];
    if d.kind == Kind::Air && id != 0 {
        &REGISTRY[1]
    } else {
        d
    }
}

fn build() -> Box<[BlockDef; 256]> {
    let mut t: Box<[BlockDef; 256]> = Box::new([BlockDef::air(); 256]);
    let mut set = |id: usize, d: BlockDef| t[id] = d;

    set(0, BlockDef::air());
    set(
        1,
        b(
            "stone",
            Kind::Cube,
            true,
            true,
            &[
                Variant { top: "stone", bottom: "stone", side: "stone" },
                Variant { top: "stone_granite", bottom: "stone_granite", side: "stone_granite" },
                Variant {
                    top: "stone_granite_smooth",
                    bottom: "stone_granite_smooth",
                    side: "stone_granite_smooth",
                },
                Variant { top: "stone_diorite", bottom: "stone_diorite", side: "stone_diorite" },
                Variant {
                    top: "stone_diorite_smooth",
                    bottom: "stone_diorite_smooth",
                    side: "stone_diorite_smooth",
                },
                Variant { top: "stone_andesite", bottom: "stone_andesite", side: "stone_andesite" },
                Variant {
                    top: "stone_andesite_smooth",
                    bottom: "stone_andesite_smooth",
                    side: "stone_andesite_smooth",
                },
            ],
        ),
    );
    set(2, {
        let mut d = b("grass", Kind::Cube, true, true, tbs!("grass_top", "dirt", "grass_side"));
        d.tint = Tint::Grass;
        d.side_overlay = Some("grass_side_overlay");
        d
    });
    set(
        3,
        b(
            "dirt",
            Kind::Cube,
            true,
            true,
            &[
                Variant { top: "dirt", bottom: "dirt", side: "dirt" },
                Variant { top: "coarse_dirt", bottom: "coarse_dirt", side: "coarse_dirt" },
                Variant { top: "dirt_podzol_top", bottom: "dirt", side: "dirt_podzol_side" },
            ],
        ),
    );
    set(4, b("cobblestone", Kind::Cube, true, true, one!("cobblestone")));
    set(5, {
        let mut v = Vec::new();
        for name in ["planks_oak", "planks_spruce", "planks_birch", "planks_jungle", "planks_acacia", "planks_big_oak"] {
            v.push(Variant { top: name, bottom: name, side: name });
        }
        b("planks", Kind::Cube, true, true, v.leak())
    });
    set(6, cross("sapling", many!("sapling_oak", "sapling_spruce", "sapling_birch", "sapling_jungle", "sapling_acacia", "sapling_roofed_oak"), Tint::Foliage));
    set(7, b("bedrock", Kind::Cube, true, true, one!("bedrock")));
    set(8, liquid("flowing_water", one!("water_flow")));
    set(9, liquid("water", one!("water_still")));
    set(10, liquid("flowing_lava", one!("lava_flow")));
    set(11, liquid("lava", one!("lava_still")));
    set(
        12,
        b(
            "sand",
            Kind::Cube,
            true,
            true,
            &[
                Variant { top: "sand", bottom: "sand", side: "sand" },
                Variant { top: "red_sand", bottom: "red_sand", side: "red_sand" },
            ],
        ),
    );
    set(13, b("gravel", Kind::Cube, true, true, one!("gravel")));
    set(14, b("gold_ore", Kind::Cube, true, true, one!("gold_ore")));
    set(15, b("iron_ore", Kind::Cube, true, true, one!("iron_ore")));
    set(16, b("coal_ore", Kind::Cube, true, true, one!("coal_ore")));
    set(
        17,
        b(
            "log",
            Kind::Cube,
            true,
            true,
            &[
                Variant { top: "log_oak_top", bottom: "log_oak_top", side: "log_oak" },
                Variant { top: "log_spruce_top", bottom: "log_spruce_top", side: "log_spruce" },
                Variant { top: "log_birch_top", bottom: "log_birch_top", side: "log_birch" },
                Variant { top: "log_jungle_top", bottom: "log_jungle_top", side: "log_jungle" },
            ],
        ),
    );
    set(18, {
        // Leaves are drawn with the foliage colormap on top of a grey texture.
        let mut d = glass("leaves", many!("leaves_oak", "leaves_spruce", "leaves_birch", "leaves_jungle"));
        d.tint = Tint::Foliage;
        d
    });
    set(19, b("sponge", Kind::Cube, true, true, one!("sponge")));
    set(20, glass("glass", one!("glass")));
    set(21, b("lapis_ore", Kind::Cube, true, true, one!("lapis_ore")));
    set(22, b("lapis_block", Kind::Cube, true, true, one!("lapis_block")));
    set(23, b("dispenser", Kind::Cube, true, true, tbs!("furnace_top", "furnace_top", "dispenser_front_horizontal")));
    set(
        24,
        b(
            "sandstone",
            Kind::Cube,
            true,
            true,
            &[
                Variant { top: "sandstone_top", bottom: "sandstone_bottom", side: "sandstone_normal" },
                Variant { top: "sandstone_top", bottom: "sandstone_bottom", side: "sandstone_carved" },
                Variant { top: "sandstone_top", bottom: "sandstone_bottom", side: "sandstone_smooth" },
            ],
        ),
    );
    set(25, b("noteblock", Kind::Cube, true, true, one!("noteblock")));
    set(26, b("bed", Kind::Flat, false, false, one!("bed_feet_top")));
    set(27, b("golden_rail", Kind::Flat, false, false, one!("golden_rail_on")));
    set(28, b("detector_rail", Kind::Flat, false, false, one!("detector_rail_on")));
    set(29, b("sticky_piston", Kind::Piston, true, true, tbs!("piston_top_sticky", "piston_bottom", "piston_side")));
    set(30, b("web", Kind::Cobweb, false, false, one!("web")));
    set(31, cross("tallgrass", many!("tallgrass", "tallgrass", "fern"), Tint::Grass));
    set(32, cross("deadbush", one!("deadbush"), Tint::None));
    set(33, b("piston", Kind::Piston, true, true, tbs!("piston_top_normal", "piston_bottom", "piston_side")));
    set(34, b("piston_head", Kind::Piston, true, true, tbs!("piston_top_normal", "piston_top_normal", "piston_side")));
    set(35, {
        let mut v = Vec::new();
        for name in WOOL {
            v.push(Variant { top: name, bottom: name, side: name });
        }
        b("wool", Kind::Cube, true, true, v.leak())
    });
    set(36, b("piston_extension", Kind::Invisible, false, false, one!("piston_top_normal")));
    set(37, cross("yellow_flower", one!("flower_dandelion"), Tint::None));
    set(
        38,
        cross(
            "red_flower",
            many!("flower_rose", "flower_blue_orchid", "flower_allium", "flower_houstonia", "flower_tulip_red", "flower_tulip_orange", "flower_tulip_white", "flower_tulip_pink", "flower_oxeye_daisy"),
            Tint::None,
        ),
    );
    set(39, cross("brown_mushroom", one!("mushroom_brown"), Tint::None));
    set(40, cross("red_mushroom", one!("mushroom_red"), Tint::None));
    set(41, b("gold_block", Kind::Cube, true, true, one!("gold_block")));
    set(42, b("iron_block", Kind::Cube, true, true, one!("iron_block")));
    set(43, {
        let names = [
            ("stone_slab_side", "stone_slab_top"),
            ("sandstone_normal", "sandstone_top"),
            ("planks_oak", "planks_oak"),
            ("cobblestone", "cobblestone"),
            ("brick", "brick"),
            ("stonebrick", "stonebrick"),
            ("nether_brick", "nether_brick"),
            ("quartz_block_side", "quartz_block_top"),
        ];
        let mut v = Vec::new();
        for (side, top) in names {
            v.push(Variant { top, bottom: top, side });
        }
        b("double_stone_slab", Kind::Cube, true, true, v.leak())
    });
    set(
        44,
        b(
            "stone_slab",
            Kind::Slab,
            true,
            false,
            &[
                Variant { top: "stone_slab_top", bottom: "stone_slab_top", side: "stone_slab_side" },
                Variant { top: "sandstone_top", bottom: "sandstone_top", side: "sandstone_normal" },
                Variant { top: "planks_oak", bottom: "planks_oak", side: "planks_oak" },
                Variant { top: "cobblestone", bottom: "cobblestone", side: "cobblestone" },
                Variant { top: "brick", bottom: "brick", side: "brick" },
                Variant { top: "stonebrick", bottom: "stonebrick", side: "stonebrick" },
                Variant { top: "nether_brick", bottom: "nether_brick", side: "nether_brick" },
                Variant { top: "quartz_block_top", bottom: "quartz_block_top", side: "quartz_block_side" },
            ],
        ),
    );
    set(45, b("brick_block", Kind::Cube, true, true, one!("brick")));
    set(46, b("tnt", Kind::Cube, true, true, tbs!("tnt_top", "tnt_bottom", "tnt_side")));
    set(47, b("bookshelf", Kind::Cube, true, true, tbs!("planks_oak", "planks_oak", "bookshelf")));
    set(48, b("mossy_cobblestone", Kind::Cube, true, true, one!("cobblestone_mossy")));
    set(49, b("obsidian", Kind::Cube, true, true, one!("obsidian")));
    set(50, b("torch", Kind::Torch, false, false, one!("torch_on")));
    set(51, b("fire", Kind::Fire, false, false, one!("fire_layer_0")));
    set(52, b("mob_spawner", Kind::Cube, true, false, one!("mob_spawner")));
    set(53, b("oak_stairs", Kind::Stairs, true, false, tbs!("planks_oak", "planks_oak", "planks_oak")));
    set(54, b("chest", Kind::Cube, true, false, tbs!("chest_top", "chest_top", "chest_side")));
    set(55, b("redstone_wire", Kind::Flat, false, false, one!("redstone_dust_cross")));
    set(56, b("diamond_ore", Kind::Cube, true, true, one!("diamond_ore")));
    set(57, b("diamond_block", Kind::Cube, true, true, one!("diamond_block")));
    set(58, b("crafting_table", Kind::Cube, true, true, tbs!("crafting_table_top", "planks_oak", "crafting_table_side")));
    set(59, cross("wheat", many!("wheat_stage_7", "wheat_stage_7", "wheat_stage_7", "wheat_stage_7", "wheat_stage_7", "wheat_stage_7", "wheat_stage_7", "wheat_stage_7"), Tint::None));
    set(60, b("farmland", Kind::Cube, true, true, tbs!("farmland_dry", "dirt", "dirt")));
    set(61, b("furnace", Kind::Cube, true, true, tbs!("furnace_top", "furnace_top", "furnace_side")));
    set(62, b("lit_furnace", Kind::Cube, true, true, tbs!("furnace_top", "furnace_top", "furnace_front_on")));
    set(63, b("standing_sign", Kind::Invisible, false, false, one!("planks_oak")));
    set(64, b("wooden_door", Kind::Door, true, false, one!("door_wood_upper")));
    set(65, b("ladder", Kind::Ladder, false, false, one!("ladder")));
    set(66, b("rail", Kind::Flat, false, false, one!("rail_normal")));
    set(67, b("stone_stairs", Kind::Stairs, true, false, one!("cobblestone")));
    set(68, b("wall_sign", Kind::Invisible, false, false, one!("planks_oak")));
    set(69, b("lever", Kind::Torch, false, false, one!("lever")));
    set(70, b("stone_pressure_plate", Kind::Flat, false, false, one!("stone")));
    set(71, b("iron_door", Kind::Door, true, false, one!("door_iron_upper")));
    set(72, b("wooden_pressure_plate", Kind::Flat, false, false, one!("planks_oak")));
    set(73, b("redstone_ore", Kind::Cube, true, true, one!("redstone_ore")));
    set(74, b("lit_redstone_ore", Kind::Cube, true, true, one!("redstone_ore")));
    set(75, b("unlit_redstone_torch", Kind::Torch, false, false, one!("redstone_torch_off")));
    set(76, b("redstone_torch", Kind::Torch, false, false, one!("redstone_torch_on")));
    set(77, b("stone_button", Kind::Torch, false, false, one!("stone")));
    set(78, b("snow_layer", Kind::Flat, false, false, one!("snow")));
    set(79, glass("ice", one!("ice")));
    set(80, b("snow", Kind::Cube, true, true, one!("snow")));
    set(81, b("cactus", Kind::Cactus, true, false, tbs!("cactus_top", "cactus_bottom", "cactus_side")));
    set(82, b("clay", Kind::Cube, true, true, one!("clay")));
    set(83, cross("reeds", one!("reeds"), Tint::None));
    set(84, b("jukebox", Kind::Cube, true, true, tbs!("jukebox_top", "jukebox_side", "jukebox_side")));
    set(85, b("fence", Kind::Fence, true, false, one!("planks_oak")));
    set(86, b("pumpkin", Kind::Cube, true, true, tbs!("pumpkin_top", "pumpkin_top", "pumpkin_side")));
    set(87, b("netherrack", Kind::Cube, true, true, one!("netherrack")));
    set(88, b("soul_sand", Kind::Cube, true, true, one!("soul_sand")));
    set(89, b("glowstone", Kind::Cube, true, true, one!("glowstone")));
    set(90, b("portal", Kind::Invisible, false, false, one!("portal")));
    set(91, b("lit_pumpkin", Kind::Cube, true, true, tbs!("pumpkin_top", "pumpkin_top", "pumpkin_face_on")));
    set(92, b("cake", Kind::Flat, false, false, one!("cake_top")));
    set(93, b("unpowered_repeater", Kind::Flat, false, false, one!("repeater_off")));
    set(94, b("powered_repeater", Kind::Flat, false, false, one!("repeater_on")));
    set(95, {
        let mut v = Vec::new();
        for name in GLASS_COLORS {
            v.push(Variant { top: name, bottom: name, side: name });
        }
        glass("stained_glass", v.leak())
    });
    set(96, b("trapdoor", Kind::Trapdoor, true, false, one!("trapdoor")));
    set(97, b("monster_egg", Kind::Cube, true, true, one!("stone")));
    set(
        98,
        b(
            "stonebrick",
            Kind::Cube,
            true,
            true,
            many!("stonebrick", "stonebrick_mossy", "stonebrick_cracked", "stonebrick_carved"),
        ),
    );
    set(99, b("brown_mushroom_block", Kind::Cube, true, true, tbs!("mushroom_block_inside", "mushroom_block_inside", "mushroom_block_skin_brown")));
    set(100, b("red_mushroom_block", Kind::Cube, true, true, tbs!("mushroom_block_inside", "mushroom_block_inside", "mushroom_block_skin_red")));
    set(101, b("iron_bars", Kind::Pane, true, false, one!("iron_bars")));
    set(102, b("glass_pane", Kind::Pane, true, false, one!("glass_pane_top")));
    set(103, b("melon_block", Kind::Cube, true, true, tbs!("melon_top", "melon_top", "melon_side")));
    set(104, cross("pumpkin_stem", one!("pumpkin_stem_connected"), Tint::None));
    set(105, cross("melon_stem", one!("melon_stem_connected"), Tint::None));
    set(106, b("vine", Kind::Ladder, false, false, one!("vine")));
    set(107, b("fence_gate", Kind::FenceGate, true, false, one!("planks_oak")));
    set(108, b("brick_stairs", Kind::Stairs, true, false, one!("brick")));
    set(109, b("stone_brick_stairs", Kind::Stairs, true, false, one!("stonebrick")));
    set(110, b("mycelium", Kind::Cube, true, true, tbs!("mycelium_top", "dirt", "mycelium_side")));
    set(111, b("waterlily", Kind::Flat, false, false, one!("waterlily")));
    set(112, b("nether_brick", Kind::Cube, true, true, one!("nether_brick")));
    set(113, b("nether_brick_fence", Kind::Fence, true, false, one!("nether_brick")));
    set(114, b("nether_brick_stairs", Kind::Stairs, true, false, one!("nether_brick")));
    set(115, cross("nether_wart", one!("nether_wart_stage_2"), Tint::None));
    set(116, b("enchanting_table", Kind::Cube, true, false, tbs!("enchanting_table_top", "enchanting_table_bottom", "enchanting_table_side")));
    set(117, b("end_portal", Kind::Invisible, false, false, one!("end_portal")));
    set(118, b("end_portal_frame", Kind::Cube, true, false, tbs!("endframe_top", "endframe_side", "endframe_side")));
    set(119, b("end_stone", Kind::Cube, true, true, one!("end_stone")));
    set(120, b("dragon_egg", Kind::Cube, true, false, one!("dragon_egg")));
    set(121, b("redstone_lamp", Kind::Cube, true, true, one!("redstone_lamp_off")));
    set(122, b("lit_redstone_lamp", Kind::Cube, true, true, one!("redstone_lamp_on")));
    set(123, b("double_wooden_slab", Kind::Cube, true, true, many!("planks_oak", "planks_spruce", "planks_birch", "planks_jungle", "planks_acacia", "planks_big_oak")));
    set(124, b("wooden_slab", Kind::Slab, true, false, many!("planks_oak", "planks_spruce", "planks_birch", "planks_jungle", "planks_acacia", "planks_big_oak")));
    set(125, b("cocoa", Kind::Cross, false, false, one!("cocoa_stage_2")));
    set(126, b("sandstone_stairs", Kind::Stairs, true, false, tbs!("sandstone_top", "sandstone_bottom", "sandstone_normal")));
    set(127, b("emerald_ore", Kind::Cube, true, true, one!("emerald_ore")));
    set(128, b("ender_chest", Kind::Cube, true, false, tbs!("ender_chest_top", "ender_chest_top", "ender_chest_side")));
    set(129, b("tripwire_hook", Kind::Torch, false, false, one!("trip_wire_source")));
    set(130, b("tripwire", Kind::Flat, false, false, one!("trip_wire")));
    set(131, b("emerald_block", Kind::Cube, true, true, one!("emerald_block")));
    set(132, b("spruce_stairs", Kind::Stairs, true, false, one!("planks_spruce")));
    set(133, b("birch_stairs", Kind::Stairs, true, false, one!("planks_birch")));
    set(134, b("jungle_stairs", Kind::Stairs, true, false, one!("planks_jungle")));
    set(135, b("command_block", Kind::Cube, true, true, one!("command_block")));
    set(136, b("beacon", Kind::Cube, true, false, one!("beacon")));
    set(137, b("cobblestone_wall", Kind::Fence, true, false, many!("cobblestone", "cobblestone_mossy")));
    set(138, b("flower_pot", Kind::Invisible, false, false, one!("flower_pot")));
    set(139, cross("carrots", one!("carrots_stage_3"), Tint::None));
    set(140, cross("potatoes", one!("potatoes_stage_3"), Tint::None));
    set(141, b("wooden_button", Kind::Torch, false, false, one!("planks_oak")));
    set(142, b("skull", Kind::Invisible, false, false, one!("stone")));
    set(143, b("anvil", Kind::Slab, true, false, one!("anvil_base")));
    set(144, b("trapped_chest", Kind::Cube, true, false, tbs!("chest_top", "chest_top", "chest_side")));
    set(145, b("light_weighted_pressure_plate", Kind::Flat, false, false, one!("gold_block")));
    set(146, b("heavy_weighted_pressure_plate", Kind::Flat, false, false, one!("iron_block")));
    set(147, b("unpowered_comparator", Kind::Flat, false, false, one!("comparator_off")));
    set(148, b("powered_comparator", Kind::Flat, false, false, one!("comparator_on")));
    set(149, b("daylight_detector", Kind::Slab, true, false, tbs!("daylight_detector_top", "daylight_detector_side", "daylight_detector_side")));
    set(150, b("redstone_block", Kind::Cube, true, true, one!("redstone_block")));
    set(151, b("quartz_ore", Kind::Cube, true, true, one!("quartz_ore")));
    set(152, b("hopper", Kind::Cube, true, false, tbs!("hopper_top", "hopper_outside", "hopper_outside")));
    set(153, b("quartz_block", Kind::Cube, true, true, tbs!("quartz_block_top", "quartz_block_bottom", "quartz_block_side")));
    set(154, b("quartz_stairs", Kind::Stairs, true, false, tbs!("quartz_block_top", "quartz_block_bottom", "quartz_block_side")));
    set(155, b("activator_rail", Kind::Flat, false, false, one!("activator_rail_on")));
    set(156, b("dropper", Kind::Cube, true, true, tbs!("furnace_top", "furnace_top", "dropper_front_horizontal")));
    set(157, b("stained_hardened_clay", Kind::Cube, true, true, {
        let mut v = Vec::new();
        for name in CLAY_COLORS {
            v.push(Variant { top: name, bottom: name, side: name });
        }
        v.leak()
    }));
    set(158, {
        let mut v = Vec::new();
        for name in GLASS_COLORS {
            v.push(Variant { top: "glass_pane_top", bottom: "glass_pane_top", side: name });
        }
        b("stained_glass_pane", Kind::Pane, true, false, v.leak())
    });
    set(159, glass("leaves2", many!("leaves_acacia", "leaves_big_oak")));
    set(
        160,
        b(
            "log2",
            Kind::Cube,
            true,
            true,
            &[
                Variant { top: "log_acacia_top", bottom: "log_acacia_top", side: "log_acacia" },
                Variant { top: "log_big_oak_top", bottom: "log_big_oak_top", side: "log_big_oak" },
            ],
        ),
    );
    set(161, b("acacia_stairs", Kind::Stairs, true, false, one!("planks_acacia")));
    set(162, b("dark_oak_stairs", Kind::Stairs, true, false, one!("planks_big_oak")));
    set(163, b("slime", Kind::Cube, true, false, one!("slime")));
    set(164, b("barrier", Kind::Invisible, true, false, one!("stone")));
    set(165, b("iron_trapdoor", Kind::Trapdoor, true, false, one!("iron_trapdoor")));
    set(166, b("prismarine", Kind::Cube, true, true, many!("prismarine_rough", "prismarine_bricks", "prismarine_dark")));
    set(167, b("sea_lantern", Kind::Cube, true, true, one!("sea_lantern")));
    set(168, b("hay_block", Kind::Cube, true, true, tbs!("hay_block_top", "hay_block_top", "hay_block_side")));
    set(169, b("carpet", Kind::Flat, false, false, {
        let mut v = Vec::new();
        for name in WOOL {
            v.push(Variant { top: name, bottom: name, side: name });
        }
        v.leak()
    }));
    set(170, b("hardened_clay", Kind::Cube, true, true, one!("hardened_clay")));
    set(171, b("coal_block", Kind::Cube, true, true, one!("coal_block")));
    set(172, b("packed_ice", Kind::Cube, true, true, one!("ice_packed")));
    set(173, cross("double_plant", many!("double_plant_sunflower_bottom", "double_plant_syringa_bottom", "double_plant_grass_bottom", "double_plant_fern_bottom", "double_plant_rose_bottom", "double_plant_paeonia_bottom"), Tint::Grass));
    set(174, b("standing_banner", Kind::Invisible, false, false, one!("planks_oak")));
    set(175, b("wall_banner", Kind::Invisible, false, false, one!("planks_oak")));
    set(176, b("daylight_detector_inverted", Kind::Slab, true, false, tbs!("daylight_detector_inverted_top", "daylight_detector_side", "daylight_detector_side")));
    set(177, b("red_sandstone", Kind::Cube, true, true, tbs!("red_sandstone_top", "red_sandstone_bottom", "red_sandstone_normal")));
    set(178, b("red_sandstone_stairs", Kind::Stairs, true, false, tbs!("red_sandstone_top", "red_sandstone_bottom", "red_sandstone_normal")));
    set(179, b("double_stone_slab2", Kind::Cube, true, true, tbs!("red_sandstone_top", "red_sandstone_top", "red_sandstone_normal")));
    set(180, b("stone_slab2", Kind::Slab, true, false, tbs!("red_sandstone_top", "red_sandstone_top", "red_sandstone_normal")));
    set(181, b("spruce_fence_gate", Kind::FenceGate, true, false, one!("planks_spruce")));
    set(182, b("birch_fence_gate", Kind::FenceGate, true, false, one!("planks_birch")));
    set(183, b("jungle_fence_gate", Kind::FenceGate, true, false, one!("planks_jungle")));
    set(184, b("dark_oak_fence_gate", Kind::FenceGate, true, false, one!("planks_big_oak")));
    set(185, b("acacia_fence_gate", Kind::FenceGate, true, false, one!("planks_acacia")));
    set(186, b("spruce_fence", Kind::Fence, true, false, one!("planks_spruce")));
    set(187, b("birch_fence", Kind::Fence, true, false, one!("planks_birch")));
    set(188, b("jungle_fence", Kind::Fence, true, false, one!("planks_jungle")));
    set(189, b("dark_oak_fence", Kind::Fence, true, false, one!("planks_big_oak")));
    set(190, b("acacia_fence", Kind::Fence, true, false, one!("planks_acacia")));
    set(191, b("spruce_door", Kind::Door, true, false, one!("door_spruce_upper")));
    set(192, b("birch_door", Kind::Door, true, false, one!("door_birch_upper")));
    set(193, b("jungle_door", Kind::Door, true, false, one!("door_jungle_upper")));
    set(194, b("acacia_door", Kind::Door, true, false, one!("door_acacia_upper")));
    set(195, b("dark_oak_door", Kind::Door, true, false, one!("door_dark_oak_upper")));

    // Slipperiness affects ground friction, so it must match the server.
    t[79].slippery = 0.98; // ice
    t[172].slippery = 0.98; // packed ice
    t[163].slippery = 0.8; // slime block

    // Emissive blocks for the simple ambient term.
    for id in [50, 51, 62, 74, 76, 89, 91, 94, 116, 119, 122, 136, 138, 166, 169, 167, 49] {
        t[id].emissive = true;
    }
    t[165].slippery = 0.6;

    t
}

/// Collision boxes for a block state at a world position. Emits into `out`.
pub fn collision_boxes(id: u16, meta: u8, x: i32, y: i32, z: i32, out: &mut Vec<Aabb>) {
    let d = def(id);
    if !d.solid || d.kind == Kind::Air {
        return;
    }
    let (fx, fy, fz) = (x as f64, y as f64, z as f64);
    match d.kind {
        Kind::Cube | Kind::Piston => out.push(Aabb::block(x, y, z)),
        Kind::Slab => {
            if meta & 0x8 != 0 {
                out.push(Aabb::new(fx, fy + 0.5, fz, fx + 1.0, fy + 1.0, fz + 1.0));
            } else {
                out.push(Aabb::new(fx, fy, fz, fx + 1.0, fy + 0.5, fz + 1.0));
            }
        }
        Kind::Stairs => {
            let up = meta & 0x4 != 0;
            if up {
                out.push(Aabb::new(fx, fy + 0.5, fz, fx + 1.0, fy + 1.0, fz + 1.0));
                match meta & 0x3 {
                    0 => out.push(Aabb::new(fx, fy, fz + 0.5, fx + 1.0, fy + 0.5, fz + 1.0)),
                    1 => out.push(Aabb::new(fx, fy, fz, fx + 1.0, fy + 0.5, fz + 0.5)),
                    2 => out.push(Aabb::new(fx + 0.5, fy, fz, fx + 1.0, fy + 0.5, fz + 1.0)),
                    _ => out.push(Aabb::new(fx, fy, fz, fx + 0.5, fy + 0.5, fz + 1.0)),
                }
            } else {
                out.push(Aabb::new(fx, fy, fz, fx + 1.0, fy + 0.5, fz + 1.0));
                match meta & 0x3 {
                    0 => out.push(Aabb::new(fx, fy + 0.5, fz + 0.5, fx + 1.0, fy + 1.0, fz + 1.0)),
                    1 => out.push(Aabb::new(fx, fy + 0.5, fz, fx + 1.0, fy + 1.0, fz + 0.5)),
                    2 => out.push(Aabb::new(fx + 0.5, fy + 0.5, fz, fx + 1.0, fy + 1.0, fz + 1.0)),
                    _ => out.push(Aabb::new(fx, fy + 0.5, fz, fx + 0.5, fy + 1.0, fz + 1.0)),
                }
            }
        }
        Kind::Fence | Kind::FenceGate => {
            out.push(Aabb::new(fx + 0.375, fy, fz + 0.375, fx + 0.625, fy + 1.5, fz + 0.625));
        }
        Kind::Pane => out.push(Aabb::new(
            fx + 0.4375,
            fy,
            fz + 0.4375,
            fx + 0.5625,
            fy + 1.0,
            fz + 0.5625,
        )),
        Kind::Torch => out.push(Aabb::new(
            fx + 0.4,
            fy,
            fz + 0.4,
            fx + 0.6,
            fy + 0.6,
            fz + 0.6,
        )),
        Kind::Flat => {
            let h = match id {
                78 => (meta as f64 + 1.0) * 0.125, // snow layers
                169 => 0.0625,
                93 | 94 | 147 | 148 => 0.125,
                _ => 0.0625,
            };
            out.push(Aabb::new(fx, fy, fz, fx + 1.0, fy + h, fz + 1.0));
        }
        Kind::Cactus => out.push(Aabb::new(
            fx + 0.0625,
            fy,
            fz + 0.0625,
            fx + 0.9375,
            fy + 0.9375,
            fz + 0.9375,
        )),
        Kind::Ladder => out.push(Aabb::new(fx, fy, fz, fx + 1.0, fy + 1.0, fz + 1.0)),
        Kind::Door => {
            let open = meta & 0x4 != 0;
            let (min_x, max_x, min_z, max_z) = if open {
                (0.0, 1.0, 0.8125, 1.0)
            } else {
                (0.0, 0.1875, 0.0, 1.0)
            };
            out.push(Aabb::new(fx + min_x, fy, fz + min_z, fx + max_x, fy + 1.0, fz + max_z));
        }
        Kind::Trapdoor => {
            if meta & 0x8 != 0 {
                out.push(Aabb::new(fx, fy, fz, fx + 1.0, fy + 0.1875, fz + 1.0));
            } else {
                out.push(Aabb::new(fx, fy + 0.8125, fz, fx + 1.0, fy + 1.0, fz + 1.0));
            }
        }
        Kind::Cobweb | Kind::Fire | Kind::Cross | Kind::Liquid | Kind::Invisible | Kind::Air => {}
    }
}

/// Tool that harvests a block fastest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    None,
    Pickaxe,
    Axe,
    Shovel,
}

/// Vanilla block hardness (time to break by hand, in seconds). Negative means
/// unbreakable. Values line up with the 1.8 block table closely enough that
/// mining times match what the server expects.
pub fn hardness(id: u16) -> f32 {
    match id {
        // Unbreakable.
        7 | 34 | 36 | 51 | 90 | 117 | 164 => -1.0,
        // Instant (plants, torches, redstone components, plates, crops).
        0 | 6 | 26 | 27 | 28 | 30 | 31 | 32 | 37 | 38 | 39 | 40 | 50 | 59 | 63 | 65 | 68
        | 69 | 75 | 76 | 77 | 78 | 83 | 93 | 94 | 104 | 105 | 106 | 111 | 115 | 125 | 128
        | 130 | 138 | 139 | 140 | 141 | 147 | 148 | 149 | 155 | 157 | 161 | 162 | 173 | 175
        | 181..=185 => 0.0,
        8 | 9 | 10 | 11 => -1.0,
        // Soft ground.
        2 | 3 | 12 | 13 | 35 | 60 | 79 | 80 | 82 | 88 | 110 | 168 | 172 | 174 => 0.5,
        // Wood.
        5 | 17 | 18 | 20 | 43 | 44 | 47 | 53 | 54 | 58 | 61 | 62 | 64 | 66 | 72 | 84
        | 85 | 95 | 96 | 101 | 102 | 107 | 123 | 124 | 126 | 132 | 133 | 134 | 153 | 154
        | 158 | 163 | 165 | 169 | 186..=197 => 0.8,
        // Stone family.
        1 | 4 | 21 | 22 | 41 | 42 | 45 | 48 | 57 | 67 | 87 | 89 | 98 | 108 | 109 | 112
        | 113 | 114 | 121 | 122 | 131 | 137 | 150 | 152 | 156 | 159 | 160 | 166 | 167 | 170
        | 171 | 179 | 180 => 1.5,
        23 | 25 | 29 | 33 | 99 | 100 | 103 | 143 | 145 | 146 => 2.0,
        // Ores and dense stone.
        14 | 15 | 16 | 56 | 73 | 74 | 118 | 119 | 127 | 129 | 151 => 3.0,
        52 => 5.0,
        49 => 10.0,
        _ => 1.0,
    }
}

/// Which tool gets the vanilla speed bonus for a block.
pub fn tool_for(id: u16) -> Tool {
    match id {
        // Pickaxe: stone, ores and the mineral blocks.
        1 | 4 | 14 | 15 | 16 | 21 | 22 | 23 | 41 | 42 | 44 | 45 | 48 | 49 | 52 | 56 | 57
        | 61 | 62 | 67 | 73 | 74 | 77 | 79 | 97 | 98 | 101 | 108 | 109 | 113 | 116 | 117
        | 118 | 119 | 121 | 122 | 127 | 129 | 131 | 137 | 150 | 151 | 152 | 153 | 154
        | 156 | 159 | 163 | 166 | 167 => Tool::Pickaxe,
        // Axe: wood, plants and wooden blocks.
        5 | 17 | 25 | 26 | 29 | 33 | 34 | 43 | 47 | 53 | 54 | 58 | 63 | 64 | 65 | 68 | 69
        | 70 | 71 | 72 | 84 | 85 | 86 | 91 | 96 | 99 | 100 | 103 | 107 | 123 | 124 | 125
        | 132 | 133 | 134 | 135 | 143 | 144 | 161 | 162 | 168 | 173 | 181..=189 => Tool::Axe,
        // Shovel: dirt, sand, snow, gravel.
        2 | 3 | 12 | 13 | 24 | 60 | 80 | 82 | 88 | 110 | 172 => Tool::Shovel,
        _ => Tool::None,
    }
}

/// Efficiency bonus of the held item against a block, as the vanilla client
/// applies it (bare hand = 1.0).
pub fn tool_speed(item_id: i16, block_id: u16) -> f32 {
    let wanted = tool_for(block_id);
    if wanted == Tool::None {
        return 1.0;
    }
    let (kind, speed) = match item_id {
        // wooden
        270 => (Tool::Pickaxe, 2.0),
        271 => (Tool::Axe, 2.0),
        269 => (Tool::Shovel, 2.0),
        // stone
        274 => (Tool::Pickaxe, 4.0),
        275 => (Tool::Axe, 4.0),
        273 => (Tool::Shovel, 4.0),
        // iron
        257 => (Tool::Pickaxe, 6.0),
        258 => (Tool::Axe, 6.0),
        256 => (Tool::Shovel, 6.0),
        // diamond
        278 => (Tool::Pickaxe, 8.0),
        279 => (Tool::Axe, 8.0),
        277 => (Tool::Shovel, 8.0),
        // gold
        285 => (Tool::Pickaxe, 12.0),
        286 => (Tool::Axe, 12.0),
        284 => (Tool::Shovel, 12.0),
        _ => return 1.0,
    };
    if kind == wanted {
        speed
    } else {
        1.0
    }
}

/// True when the block is harvested by hand quickly (plants, torches, ...).
pub fn is_instant(id: u16) -> bool {
    matches!(id, 31 | 32 | 37 | 38 | 39 | 40 | 50 | 51 | 59 | 63 | 65 | 69 | 75 | 76 | 78 | 83 | 106 | 111 | 115 | 130 | 139 | 140 | 141 | 175)
}

/// Vanilla sound group for a block, used for dig/step/place sounds.
pub fn sound_group(id: u16) -> &'static str {
    match id {
        1 | 4 | 7 | 14 | 15 | 16 | 21 | 22 | 23 | 41 | 42 | 45 | 48 | 49 | 52 | 56 | 57 | 61
        | 62 | 67 | 73 | 74 | 87 | 89 | 98 | 108 | 109 | 112 | 113 | 114 | 121 | 122 | 127
        | 129 | 131 | 137 | 150 | 151 | 152 | 153 | 154 | 156 | 166 | 167 | 170 | 171 | 180 => {
            "stone"
        }
        5 | 17 | 25 | 26 | 27 | 28 | 43 | 47 | 53 | 54 | 58 | 63 | 64 | 65 | 66 | 68 | 69
        | 70 | 72 | 75 | 76 | 77 | 84 | 85 | 93 | 94 | 107 | 123 | 124 | 126 | 132 | 133 | 134
        | 135 | 141 | 143 | 144 | 147 | 148 | 155 | 161 | 162 | 163 | 181..=197 => "wood",
        2 | 3 | 6 | 31 | 32 | 37 | 38 | 39 | 40 | 60 | 110 | 111 | 173 | 175 => "grass",
        12 | 24 | 88 | 179 => "sand",
        13 | 82 => "gravel",
        18 | 19 | 20 | 30 | 35 | 95 | 96 | 101 | 102 | 106 | 158 | 159 | 160 => "cloth",
        78 | 79 | 80 | 172 | 174 => "snow",
        _ => "stone",
    }
}
