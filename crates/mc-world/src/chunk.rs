//! Chunk storage in the 1.8 layout: 16 sections of 16x16x16 block states plus
//! nibble-packed block light and sky light, and a 16x16 biome column.

pub const SECTION_COUNT: usize = 16;
pub const SECTION_VOLUME: usize = 16 * 16 * 16;

/// One 16³ vertical slice of a chunk column.
pub struct Section {
    /// `id << 4 | meta` for every block, indexed `(y << 8) | (z << 4) | x`.
    pub states: Box<[u16; SECTION_VOLUME]>,
    /// Nibble-packed light, 2048 bytes.
    pub block_light: Vec<u8>,
    pub sky_light: Vec<u8>,
    /// Fast reject for the mesher.
    pub non_air_count: u32,
}

impl Section {
    fn new(with_sky: bool) -> Self {
        Self {
            states: Box::new([0u16; SECTION_VOLUME]),
            block_light: vec![0u8; 2048],
            sky_light: if with_sky { vec![0xFFu8; 2048] } else { Vec::new() },
            non_air_count: 0,
        }
    }

    #[inline]
    pub fn get(&self, x: usize, y: usize, z: usize) -> u16 {
        self.states[(y << 8) | (z << 4) | x]
    }

    #[inline]
    pub fn set(&mut self, x: usize, y: usize, z: usize, state: u16) {
        let idx = (y << 8) | (z << 4) | x;
        let old = self.states[idx];
        if old == 0 && state != 0 {
            self.non_air_count += 1;
        } else if old != 0 && state == 0 {
            self.non_air_count = self.non_air_count.saturating_sub(1);
        }
        self.states[idx] = state;
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.non_air_count == 0
    }

    #[inline]
    pub fn block_light(&self, x: usize, y: usize, z: usize) -> u8 {
        let idx = (y << 8) | (z << 4) | x;
        let byte = self.block_light[idx >> 1];
        if idx & 1 == 0 {
            byte & 0x0F
        } else {
            byte >> 4
        }
    }

    #[inline]
    pub fn sky_light(&self, x: usize, y: usize, z: usize) -> u8 {
        if self.sky_light.is_empty() {
            return 15;
        }
        let idx = (y << 8) | (z << 4) | x;
        let byte = self.sky_light[idx >> 1];
        if idx & 1 == 0 {
            byte & 0x0F
        } else {
            byte >> 4
        }
    }
}

/// A 16x256x16 column of world data.
pub struct ChunkColumn {
    pub x: i32,
    pub z: i32,
    pub sections: Vec<Option<Section>>,
    pub biome: [u8; 256],
    /// Set when the server sent the full column (not a partial update).
    pub full: bool,
    /// Bumped whenever block data changes, used to invalidate meshes.
    pub revision: u32,
    /// Highest non-air block per horizontal position, -1 when empty.
    pub heightmap: [i16; 256],
}

impl ChunkColumn {
    pub fn new(x: i32, z: i32) -> Self {
        let mut sections = Vec::with_capacity(SECTION_COUNT);
        for _ in 0..SECTION_COUNT {
            sections.push(None);
        }
        Self {
            x,
            z,
            sections,
            biome: [1; 256], // plains
            full: false,
            revision: 0,
            heightmap: [-1; 256],
        }
    }

    /// Parses the wire format of `S21`/`S26` into this column.
    pub fn fill(
        &mut self,
        primary_bit_mask: u16,
        data: &[u8],
        ground_up: bool,
        has_sky_light: bool,
    ) {
        let mut offset = 0usize;
        let sections_present: Vec<usize> = (0..SECTION_COUNT)
            .filter(|s| primary_bit_mask & (1 << s) != 0)
            .collect();

        // Block states first for every section, then light arrays.
        for &s in &sections_present {
            if self.sections[s].is_none() {
                self.sections[s] = Some(Section::new(has_sky_light));
            }
            let section = self.sections[s].as_mut().unwrap();
            let mut non_air = 0u32;
            for i in 0..SECTION_VOLUME {
                if offset + 2 > data.len() {
                    return;
                }
                let state = u16::from_le_bytes([data[offset], data[offset + 1]]);
                offset += 2;
                section.states[i] = state;
                if state != 0 {
                    non_air += 1;
                }
            }
            section.non_air_count = non_air;
        }

        if ground_up {
            for s in 0..SECTION_COUNT {
                if primary_bit_mask & (1 << s) == 0 {
                    self.sections[s] = None;
                }
            }
        }

        for &s in &sections_present {
            if let Some(section) = self.sections[s].as_mut() {
                let len = section.block_light.len();
                if offset + len > data.len() {
                    return;
                }
                section.block_light.copy_from_slice(&data[offset..offset + len]);
                offset += len;
            }
        }

        if has_sky_light {
            for &s in &sections_present {
                if let Some(section) = self.sections[s].as_mut() {
                    let len = section.sky_light.len();
                    if len == 0 {
                        section.sky_light = vec![0xFF; 2048];
                    }
                    if offset + len > data.len() {
                        return;
                    }
                    section.sky_light.copy_from_slice(&data[offset..offset + len]);
                    offset += len;
                }
            }
        }

        if ground_up && offset + 256 <= data.len() {
            self.biome.copy_from_slice(&data[offset..offset + 256]);
        }

        self.full |= ground_up;
        self.recompute_heightmap();
        self.revision = self.revision.wrapping_add(1);
    }

    fn recompute_heightmap(&mut self) {
        for z in 0..16usize {
            for x in 0..16usize {
                let mut height = -1i16;
                for s in (0..SECTION_COUNT).rev() {
                    if let Some(section) = self.sections[s].as_ref() {
                        if section.is_empty() {
                            continue;
                        }
                        for y in (0..16usize).rev() {
                            if section.get(x, y, z) != 0 {
                                height = (s * 16 + y) as i16;
                                break;
                            }
                        }
                        if height >= 0 {
                            break;
                        }
                    }
                }
                self.heightmap[z * 16 + x] = height;
            }
        }
    }

    #[inline]
    pub fn get_state(&self, x: usize, y: usize, z: usize) -> u16 {
        if y >= SECTION_COUNT * 16 {
            return 0;
        }
        let s = y >> 4;
        match &self.sections[s] {
            Some(section) => section.get(x, y & 15, z),
            None => 0,
        }
    }

    pub fn set_state(&mut self, x: usize, y: usize, z: usize, state: u16, has_sky_light: bool) {
        if y >= SECTION_COUNT * 16 {
            return;
        }
        let s = y >> 4;
        if self.sections[s].is_none() {
            if state == 0 {
                return;
            }
            self.sections[s] = Some(Section::new(has_sky_light));
        }
        self.sections[s].as_mut().unwrap().set(x, y & 15, z, state);
        self.revision = self.revision.wrapping_add(1);
    }

    #[inline]
    pub fn block_light(&self, x: usize, y: usize, z: usize) -> u8 {
        if y >= SECTION_COUNT * 16 {
            return 0;
        }
        match &self.sections[y >> 4] {
            Some(section) => section.block_light(x, y & 15, z),
            None => 0,
        }
    }

    #[inline]
    pub fn sky_light(&self, x: usize, y: usize, z: usize) -> u8 {
        if y >= SECTION_COUNT * 16 {
            return 15;
        }
        let s = y >> 4;
        match &self.sections[s] {
            Some(section) => section.sky_light(x, y & 15, z),
            // An absent section is fully transparent sky.
            None => 15,
        }
    }

    /// True when the section holds no geometry at all.
    #[inline]
    pub fn section_empty(&self, s: usize) -> bool {
        match &self.sections[s] {
            None => true,
            Some(section) => section.is_empty(),
        }
    }

    /// Approximate resident bytes, reported by the F3 overlay.
    pub fn bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self
                .sections
                .iter()
                .map(|s| match s {
                    None => 0,
                    Some(section) => {
                        std::mem::size_of::<Section>()
                            + section.states.len() * 2
                            + section.block_light.len()
                            + section.sky_light.len()
                    }
                })
                .sum::<usize>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds the same layout the protocol uses for a flat world: two sections,
    /// stone up to y=14, grass at y=15, air above.
    fn flat_body(sections: usize) -> Vec<u8> {
        let mut body = Vec::new();
        for s in 0..sections {
            for y in 0..16 {
                let world_y = s * 16 + y;
                let id = if world_y < 15 {
                    1u16
                } else if world_y == 15 {
                    2u16
                } else {
                    0u16
                };
                for _ in 0..256 {
                    body.extend_from_slice(&(id << 4).to_le_bytes());
                }
            }
        }
        for _ in 0..sections {
            body.extend(std::iter::repeat(0u8).take(2048));
        }
        for _ in 0..sections {
            body.extend(std::iter::repeat(0xFFu8).take(2048));
        }
        body.extend(std::iter::repeat(1u8).take(256));
        body
    }

    #[test]
    fn parses_flat_column() {
        let body = flat_body(2);
        let mut column = ChunkColumn::new(0, 0);
        column.fill(0b11, &body, true, true);

        assert_eq!(column.get_state(0, 0, 0), 1 << 4, "stone at the bottom");
        assert_eq!(column.get_state(5, 14, 7), 1 << 4, "stone below the surface");
        assert_eq!(column.get_state(5, 15, 7), 2 << 4, "grass surface");
        assert_eq!(column.get_state(5, 16, 7), 0, "air above the surface");
        assert_eq!(column.get_state(5, 255, 7), 0, "air at the top");
        assert_eq!(column.sky_light(5, 20, 7), 15);
        assert_eq!(column.biome[0], 1);
        assert_eq!(column.heightmap[7 * 16 + 5], 15);
    }

    #[test]
    fn empty_section_is_skipped() {
        let column = ChunkColumn::new(0, 0);
        for s in 0..SECTION_COUNT {
            assert!(column.section_empty(s));
        }
        assert_eq!(column.get_state(0, 0, 0), 0);
    }
}
