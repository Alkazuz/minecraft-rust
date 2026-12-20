//! Container windows: the player inventory, chests, crafting tables and the
//! click rules that go with them.
//!
//! The server owns the contents; the client predicts each click locally and
//! sends it with an incrementing action number. The server answers with
//! `ConfirmTransaction`; when it refuses, the window is rolled back to the
//! snapshot taken before that click (the same contract vanilla's
//! `InventoryPlayer` relies on, so anti-cheat plugins see exactly the traffic
//! they expect).

use mc_proto::packet::Slot;

/// Slot id used by the protocol for "outside any slot" (drops on the cursor).
pub const SLOT_OUTSIDE: i16 = -999;

/// Stack size for an item id (1.8 rules, close enough for prediction).
pub fn max_stack(item_id: i16) -> i8 {
    match item_id {
        // Tools, armour, buckets and other single items.
        256..=259 | 261 | 267..=279 | 282 | 283..=286 | 290..=294 | 298..=317 | 322 | 323
        | 325..=330 | 333 | 335 | 342 | 343 | 346 | 347 | 354 | 355 | 359 | 373 | 374
        | 379 | 380 | 386 | 387 | 398 | 399 | 406 | 418..=425 => 1,
        // Sixteen-stacks.
        332 | 344 | 349 | 350 | 357 | 375 | 376 | 383 | 384 | 385 | 401..=405 | 407..=417 => 16,
        _ => 64,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerKind {
    Player,
    /// A chest-like window; `rows` is 1..=6.
    Chest { rows: usize },
    Crafting,
    Furnace,
    Hopper,
    Dropper,
    BrewingStand,
    Enchanting,
    Anvil,
    Beacon,
    Villager,
    Unknown,
}

impl ContainerKind {
    pub fn from_open(inventory_type: u8, slot_count: u8) -> Self {
        let slots = slot_count as usize;
        match inventory_type {
            0 => ContainerKind::Chest { rows: (slots.saturating_sub(36) / 9).clamp(1, 6) },
            1 => ContainerKind::Crafting,
            2 => ContainerKind::Furnace,
            3 | 10 => ContainerKind::Dropper,
            4 => ContainerKind::Enchanting,
            5 => ContainerKind::BrewingStand,
            6 => ContainerKind::Villager,
            7 => ContainerKind::Beacon,
            8 => ContainerKind::Anvil,
            9 => ContainerKind::Hopper,
            _ => ContainerKind::Unknown,
        }
    }

    /// Slots that belong to the container itself, before the player's 36.
    pub fn container_slots(&self, total: usize) -> usize {
        total.saturating_sub(36)
    }

    /// Background sheet name, and how its slots are laid out.
    pub fn background(&self) -> (&'static str, u32) {
        match self {
            ContainerKind::Player => ("inventory", 166),
            ContainerKind::Chest { rows } => ("generic_54", 114 + (*rows as u32) * 18),
            ContainerKind::Crafting => ("crafting_table", 166),
            ContainerKind::Furnace => ("furnace", 166),
            ContainerKind::Hopper => ("hopper", 133),
            ContainerKind::Dropper => ("dispenser", 166),
            ContainerKind::BrewingStand => ("brewing_stand", 166),
            ContainerKind::Enchanting => ("enchanting_table", 166),
            ContainerKind::Anvil => ("anvil", 166),
            ContainerKind::Beacon => ("beacon", 219),
            ContainerKind::Villager => ("villager", 166),
            ContainerKind::Unknown => ("inventory", 166),
        }
    }

    pub fn fallback_title(&self) -> &'static str {
        match self {
            ContainerKind::Player => "Inventory",
            ContainerKind::Chest { .. } => "Chest",
            ContainerKind::Crafting => "Crafting",
            ContainerKind::Furnace => "Furnace",
            ContainerKind::Hopper => "Hopper",
            ContainerKind::Dropper => "Dispenser",
            ContainerKind::BrewingStand => "Brewing Stand",
            ContainerKind::Enchanting => "Enchanting",
            ContainerKind::Anvil => "Repair",
            ContainerKind::Beacon => "Beacon",
            ContainerKind::Villager => "Trading",
            ContainerKind::Unknown => "Container",
        }
    }
}

/// What the client must send for a click, plus the state snapshot used to roll
/// it back if the server refuses it.
#[derive(Clone)]
pub struct ClickRequest {
    pub slot: i16,
    pub button: i8,
    pub mode: i8,
    pub action_number: i16,
    pub clicked_item: Slot,
    pub snapshot: Snapshot,
}

#[derive(Clone)]
pub struct Snapshot {
    pub slots: Vec<Slot>,
    pub cursor: Slot,
}

/// An open window.
pub struct Container {
    pub id: i8,
    pub kind: ContainerKind,
    pub title: String,
    pub slots: Vec<Slot>,
    /// The stack held by the mouse cursor.
    pub cursor: Slot,
    /// Furnace burn time, progress and friends.
    pub properties: Vec<i16>,
    action: i16,
}

impl Container {
    pub fn player() -> Self {
        Self::new(0, ContainerKind::Player, "Inventory".into(), 45)
    }

    pub fn new(id: i8, kind: ContainerKind, title: String, slot_count: usize) -> Self {
        Self {
            id,
            kind,
            title,
            slots: vec![Slot::default(); slot_count.max(1)],
            cursor: Slot::default(),
            properties: Vec::new(),
            action: 0,
        }
    }

    pub fn slot_count(&self) -> usize {
        self.slots.len()
    }

    pub fn set_items(&mut self, items: Vec<Slot>) {
        self.slots.clear();
        self.slots.extend(items);
    }

    pub fn set_slot(&mut self, index: usize, item: Slot) {
        if let Some(slot) = self.slots.get_mut(index) {
            *slot = item;
        }
    }

    /// Player inventory ranges `(main, hotbar)` inside this window.
    pub fn player_ranges(&self) -> ((usize, usize), (usize, usize)) {
        let base = self.slots.len().saturating_sub(36);
        ((base, base + 27), (base + 27, base + 36))
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot { slots: self.slots.clone(), cursor: self.cursor.clone() }
    }

    pub fn restore(&mut self, snapshot: &Snapshot) {
        self.slots.clone_from(&snapshot.slots);
        self.cursor = snapshot.cursor.clone();
    }

    /// Applies one click locally and returns the packet to send, or `None`
    /// when the click changed nothing.
    ///
    /// `mode` follows vanilla: 0 normal, 1 quick move, 2 swap with hotbar,
    /// 4 drop, 6 double-click gather.
    pub fn click(&mut self, slot: i16, button: i8, mode: i8) -> Option<ClickRequest> {
        let snapshot = self.snapshot();

        let index = if slot >= 0 && (slot as usize) < self.slots.len() {
            Some(slot as usize)
        } else if slot >= 0 {
            return None; // Out of range for this window.
        } else {
            None
        };

        match mode {
            0 => self.click_normal(index, button),
            1 => self.click_quick_move(index),
            2 => self.click_swap_hotbar(index, button),
            4 => self.click_drop(index, button),
            6 => self.click_gather(index),
            _ => {}
        }

        if self.slots == snapshot.slots && self.cursor == snapshot.cursor {
            return None;
        }

        self.action = self.action.wrapping_add(1);
        Some(ClickRequest {
            slot,
            button,
            mode,
            action_number: self.action,
            clicked_item: self.cursor.clone(),
            snapshot,
        })
    }

    fn click_normal(&mut self, index: Option<usize>, button: i8) {
        let Some(index) = index else {
            // Clicked outside the window: drop from the cursor.
            if self.cursor.is_empty() {
                return;
            }
            if button == 1 {
                self.cursor.count -= 1;
                if self.cursor.count <= 0 {
                    self.cursor = Slot::default();
                }
            } else {
                self.cursor = Slot::default();
            }
            return;
        };

        let cursor = self.cursor.clone();
        let slot = self.slots[index].clone();

        if button == 0 {
            if !cursor.is_empty() && slot.is_empty() {
                self.slots[index] = cursor;
                self.cursor = Slot::default();
            } else if !cursor.is_empty() && !slot.is_empty() {
                if cursor.item_id == slot.item_id && cursor.damage == slot.damage {
                    let space = max_stack(slot.item_id) as i32 - slot.count as i32;
                    if space > 0 {
                        let moved = space.min(cursor.count as i32);
                        self.slots[index].count += moved as i8;
                        let left = cursor.count as i32 - moved;
                        self.cursor = if left <= 0 {
                            Slot::default()
                        } else {
                            Slot { count: left as i8, ..cursor }
                        };
                    }
                } else {
                    self.slots[index] = cursor;
                    self.cursor = slot;
                }
            } else if cursor.is_empty() && !slot.is_empty() {
                self.cursor = slot;
                self.slots[index] = Slot::default();
            }
        } else if button == 1 {
            if !cursor.is_empty() && slot.is_empty() {
                let mut placed = cursor.clone();
                placed.count = 1;
                self.slots[index] = placed;
                let left = cursor.count - 1;
                self.cursor = if left <= 0 { Slot::default() } else { Slot { count: left, ..cursor } };
            } else if !cursor.is_empty() && !slot.is_empty() {
                if cursor.item_id == slot.item_id
                    && cursor.damage == slot.damage
                    && slot.count < max_stack(slot.item_id)
                {
                    self.slots[index].count += 1;
                    let left = cursor.count - 1;
                    self.cursor =
                        if left <= 0 { Slot::default() } else { Slot { count: left, ..cursor } };
                } else {
                    self.slots[index] = cursor;
                    self.cursor = slot;
                }
            } else if cursor.is_empty() && !slot.is_empty() {
                let half = (slot.count + 1) / 2;
                let mut taken = slot.clone();
                taken.count = half;
                self.cursor = taken;
                self.slots[index].count -= half;
                if self.slots[index].count <= 0 {
                    self.slots[index] = Slot::default();
                }
            }
        }
    }

    fn click_quick_move(&mut self, index: Option<usize>) {
        let Some(index) = index else { return };
        let stack = self.slots[index].clone();
        if stack.is_empty() {
            return;
        }
        let container_end = self.kind.container_slots(self.slots.len());
        let ((main_start, main_end), (hot_start, hot_end)) = self.player_ranges();

        let targets: Vec<(usize, usize)> = if index < container_end {
            vec![(main_start, main_end), (hot_start, hot_end)]
        } else if index >= main_start && index < main_end {
            if container_end > 0 {
                vec![(hot_start, hot_end), (0, container_end)]
            } else {
                vec![(hot_start, hot_end)]
            }
        } else if container_end > 0 {
            vec![(main_start, main_end), (0, container_end)]
        } else {
            vec![(main_start, main_end)]
        };

        self.slots[index] = Slot::default();
        let mut rest = stack;
        for (start, end) in targets {
            if rest.is_empty() {
                break;
            }
            rest = self.insert_into(start, end, rest);
        }
        if !rest.is_empty() {
            // Nothing fitted: put it back where it was.
            self.slots[index] = rest;
        }
    }

    /// Merges `stack` into a slot range; returns what did not fit.
    fn insert_into(&mut self, start: usize, end: usize, stack: Slot) -> Slot {
        if stack.is_empty() {
            return stack;
        }
        let end = end.min(self.slots.len());
        let max = max_stack(stack.item_id) as i32;
        let mut rest = stack;

        for i in start..end {
            if rest.is_empty() {
                return Slot::default();
            }
            let target = &self.slots[i];
            if !target.is_empty() && target.item_id == rest.item_id && target.damage == rest.damage {
                let space = max - target.count as i32;
                if space > 0 {
                    let moved = space.min(rest.count as i32);
                    self.slots[i].count += moved as i8;
                    rest.count -= moved as i8;
                }
            }
        }
        for i in start..end {
            if rest.is_empty() {
                return Slot::default();
            }
            if self.slots[i].is_empty() {
                let moved = max.min(rest.count as i32) as i8;
                let mut placed = rest.clone();
                placed.count = moved;
                self.slots[i] = placed;
                rest.count -= moved;
            }
        }
        if rest.count <= 0 {
            Slot::default()
        } else {
            rest
        }
    }

    fn click_swap_hotbar(&mut self, index: Option<usize>, button: i8) {
        let Some(index) = index else { return };
        if !(0..9).contains(&button) {
            return;
        }
        let (_, (hot_start, hot_end)) = self.player_ranges();
        let hot_index = hot_start + button as usize;
        if hot_index >= hot_end || hot_index >= self.slots.len() || hot_index == index {
            return;
        }
        self.slots.swap(index, hot_index);
    }

    fn click_drop(&mut self, index: Option<usize>, button: i8) {
        let Some(index) = index else { return };
        let stack = &mut self.slots[index];
        if stack.is_empty() {
            return;
        }
        stack.count = if button == 0 { stack.count - 1 } else { 0 };
        if stack.count <= 0 {
            self.slots[index] = Slot::default();
        }
    }

    /// Double-click: pull every matching stack into the cursor, like vanilla.
    fn click_gather(&mut self, index: Option<usize>) {
        let Some(index) = index else { return };
        let Some(reference) = self.slots.get(index).cloned() else { return };
        if reference.is_empty() {
            return;
        }
        if !self.cursor.is_empty() && self.cursor.item_id != reference.item_id {
            return;
        }
        let max = max_stack(reference.item_id) as i32;
        let mut want = max - self.cursor.count as i32;
        if want <= 0 {
            return;
        }
        for i in 0..self.slots.len() {
            if want <= 0 {
                break;
            }
            if i == index {
                continue;
            }
            let slot = &mut self.slots[i];
            if slot.is_empty()
                || slot.item_id != reference.item_id
                || slot.damage != reference.damage
            {
                continue;
            }
            let moved = want.min(slot.count as i32);
            slot.count -= moved as i8;
            want -= moved;
            if self.cursor.is_empty() {
                let mut taken = reference.clone();
                taken.count = moved as i8;
                self.cursor = taken;
            } else {
                self.cursor.count += moved as i8;
            }
            if slot.count <= 0 {
                *slot = Slot::default();
            }
        }
    }
}

/// Screen layout of a window, in GUI pixels (before the GUI scale is applied).
pub struct ContainerLayout {
    pub width: f32,
    pub height: f32,
    /// `(slot index, x, y)` of the 16x16 icon area of each slot.
    pub slots: Vec<(usize, f32, f32)>,
}

impl Container {
    /// Slot grid of this window, matching the vanilla `Container` classes.
    pub fn layout(&self) -> ContainerLayout {
        let mut slots = Vec::with_capacity(self.slots.len());
        let mut push = |index: usize, x: f32, y: f32| slots.push((index, x, y));

        match self.kind {
            ContainerKind::Player => {
                // Result, 2x2 crafting grid, armour, main inventory, hotbar.
                push(0, 144.0, 36.0);
                for i in 0..4usize {
                    let x = 98.0 + (i % 2) as f32 * 18.0;
                    let y = 18.0 + (i / 2) as f32 * 18.0;
                    push(1 + i, x, y);
                }
                for i in 0..4usize {
                    push(5 + i, 8.0, 8.0 + i as f32 * 18.0);
                }
                for i in 0..27usize {
                    let x = 8.0 + (i % 9) as f32 * 18.0;
                    let y = 84.0 + (i / 9) as f32 * 18.0;
                    push(9 + i, x, y);
                }
                for i in 0..9usize {
                    push(36 + i, 8.0 + i as f32 * 18.0, 142.0);
                }
                ContainerLayout { width: 176.0, height: 166.0, slots }
            }
            ContainerKind::Chest { rows } => {
                let container = rows * 9;
                for i in 0..container {
                    let x = 8.0 + (i % 9) as f32 * 18.0;
                    let y = 18.0 + (i / 9) as f32 * 18.0;
                    push(i, x, y);
                }
                let base_y = 18.0 + rows as f32 * 18.0 + 14.0;
                for i in 0..27usize {
                    let x = 8.0 + (i % 9) as f32 * 18.0;
                    let y = base_y + (i / 9) as f32 * 18.0;
                    push(container + i, x, y);
                }
                for i in 0..9usize {
                    push(container + 27 + i, 8.0 + i as f32 * 18.0, base_y + 58.0);
                }
                ContainerLayout { width: 176.0, height: rows as f32 * 18.0 + 114.0, slots }
            }
            ContainerKind::Crafting => {
                push(0, 124.0, 35.0);
                for i in 0..9usize {
                    let x = 30.0 + (i % 3) as f32 * 18.0;
                    let y = 17.0 + (i / 3) as f32 * 18.0;
                    push(1 + i, x, y);
                }
                for i in 0..27usize {
                    let x = 8.0 + (i % 9) as f32 * 18.0;
                    let y = 84.0 + (i / 9) as f32 * 18.0;
                    push(10 + i, x, y);
                }
                for i in 0..9usize {
                    push(37 + i, 8.0 + i as f32 * 18.0, 142.0);
                }
                ContainerLayout { width: 176.0, height: 166.0, slots }
            }
            ContainerKind::Furnace => {
                push(0, 56.0, 17.0);
                push(1, 56.0, 53.0);
                push(2, 116.0, 31.0);
                for i in 0..27usize {
                    let x = 8.0 + (i % 9) as f32 * 18.0;
                    let y = 84.0 + (i / 9) as f32 * 18.0;
                    push(3 + i, x, y);
                }
                for i in 0..9usize {
                    push(30 + i, 8.0 + i as f32 * 18.0, 142.0);
                }
                ContainerLayout { width: 176.0, height: 166.0, slots }
            }
            ContainerKind::Hopper => {
                for i in 0..5usize {
                    push(i, 44.0 + i as f32 * 18.0, 20.0);
                }
                for i in 0..27usize {
                    let x = 8.0 + (i % 9) as f32 * 18.0;
                    let y = 51.0 + (i / 9) as f32 * 18.0;
                    push(5 + i, x, y);
                }
                for i in 0..9usize {
                    push(32 + i, 8.0 + i as f32 * 18.0, 109.0);
                }
                ContainerLayout { width: 176.0, height: 133.0, slots }
            }
            _ => {
                // Any other window: a 9-wide grid of its own slots, then the
                // player's inventory underneath.
                let container = self.kind.container_slots(self.slots.len());
                let rows = container.div_ceil(9).max(1);
                for i in 0..container {
                    let x = 8.0 + (i % 9) as f32 * 18.0;
                    let y = 18.0 + (i / 9) as f32 * 18.0;
                    push(i, x, y);
                }
                let base_y = 18.0 + rows as f32 * 18.0 + 14.0;
                for i in 0..27usize {
                    let x = 8.0 + (i % 9) as f32 * 18.0;
                    let y = base_y + (i / 9) as f32 * 18.0;
                    push(container + i, x, y);
                }
                for i in 0..9usize {
                    push(container + 27 + i, 8.0 + i as f32 * 18.0, base_y + 58.0);
                }
                ContainerLayout { width: 176.0, height: rows as f32 * 18.0 + 114.0, slots }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stack(id: i16, count: i8) -> Slot {
        Slot { item_id: id, count, damage: 0, nbt: vec![0] }
    }

    fn chest(rows: usize) -> Container {
        Container::new(1, ContainerKind::Chest { rows }, "Chest".into(), rows * 9 + 36)
    }

    #[test]
    fn player_window_layout_matches_window_zero() {
        let window = Container::player();
        let layout = window.layout();
        assert_eq!(window.slot_count(), 45);
        // Output, 2x2 grid, 4 armour, 27 main, 9 hotbar.
        assert_eq!(layout.slots.len(), 45);
        let hotbar_x: Vec<f32> = layout
            .slots
            .iter()
            .filter(|(i, _, y)| *i >= 36 && *y == 142.0)
            .map(|(_, x, _)| *x)
            .collect();
        assert_eq!(hotbar_x.len(), 9);
        assert_eq!(hotbar_x[0], 8.0);
    }

    #[test]
    fn left_click_picks_up_and_places_a_stack() {
        let mut window = chest(3);
        window.set_slot(0, stack(1, 10));
        let click = window.click(0, 0, 0).expect("click changes something");
        assert_eq!(window.cursor.count, 10);
        assert!(window.slots[0].is_empty());
        assert_eq!(click.clicked_item.count, 10);

        let _ = window.click(27, 0, 0).expect("place into the player slot");
        assert!(window.cursor.is_empty());
        assert_eq!(window.slots[27].count, 10);
    }

    #[test]
    fn right_click_splits_a_stack_in_half() {
        let mut window = chest(1);
        window.set_slot(0, stack(4, 9));
        let _ = window.click(0, 1, 0).expect("split");
        assert_eq!(window.cursor.count, 5);
        assert_eq!(window.slots[0].count, 4);
    }

    #[test]
    fn shift_click_moves_a_stack_to_the_player_inventory() {
        let mut window = chest(3);
        window.set_slot(2, stack(5, 32));
        let _ = window.click(2, 0, 1).expect("quick move");
        assert!(window.slots[2].is_empty());
        // First free player slot after the chest grid.
        assert_eq!(window.slots[27].item_id, 5);
        assert_eq!(window.slots[27].count, 32);
    }

    #[test]
    fn shift_click_merges_into_existing_stacks() {
        let mut window = chest(1);
        window.set_slot(0, stack(6, 40));
        window.set_slot(9, stack(6, 40));
        let _ = window.click(0, 0, 1).expect("quick move");
        assert_eq!(window.slots[9].count, 64);
        // The rest lands in the next free slot.
        assert_eq!(window.slots[10].count, 16);
        assert!(window.slots[0].is_empty());
    }

    #[test]
    fn rejected_transaction_rolls_the_window_back() {
        let mut window = chest(1);
        window.set_slot(0, stack(7, 3));
        let snapshot = window.snapshot();
        let _ = window.click(0, 0, 0);
        assert!(window.slots[0].is_empty());
        window.restore(&snapshot);
        assert_eq!(window.slots[0].count, 3);
        assert!(window.cursor.is_empty());
    }

    #[test]
    fn number_keys_swap_with_the_hotbar() {
        let mut window = Container::player();
        window.set_slot(9, stack(8, 1));
        window.set_slot(36, stack(9, 1));
        let _ = window.click(9, 0, 2).expect("swap");
        assert_eq!(window.slots[9].item_id, 9);
        assert_eq!(window.slots[36].item_id, 8);
    }

    #[test]
    fn clicking_outside_drops_from_the_cursor() {
        let mut window = chest(1);
        window.set_slot(0, stack(10, 5));
        let _ = window.click(0, 0, 0);
        let _ = window.click(SLOT_OUTSIDE, 0, 0);
        assert!(window.cursor.is_empty());
    }

    #[test]
    fn empty_click_sends_nothing() {
        let mut window = chest(1);
        assert!(window.click(0, 0, 0).is_none());
    }
}
