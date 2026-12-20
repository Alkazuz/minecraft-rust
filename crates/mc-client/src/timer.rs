//! Fixed-timestep accumulator with the same semantics as the vanilla client:
//! up to 10 catch-up ticks per frame and a partial-tick value used to
//! interpolate rendering between ticks.

use std::time::Instant;

pub struct Timer {
    /// Ticks per second; 20 for Minecraft.
    ticks_per_second: f32,
    last_update: Instant,
    pub elapsed_ticks: u32,
    pub render_partial_ticks: f32,
    elapsed_partial_ticks: f32,
    /// Multiplier for slow-motion / fast-forward debugging.
    pub timer_speed: f32,
}

impl Timer {
    pub fn new(ticks_per_second: f32) -> Self {
        Self {
            ticks_per_second,
            last_update: Instant::now(),
            elapsed_ticks: 0,
            render_partial_ticks: 0.0,
            elapsed_partial_ticks: 0.0,
            timer_speed: 1.0,
        }
    }

    /// Advances the accumulator. `elapsed_ticks` is the number of full ticks
    /// the caller must run this frame (capped at 10, as in vanilla).
    pub fn update(&mut self) {
        let now = Instant::now();
        let delta = now.duration_since(self.last_update).as_secs_f64();
        self.last_update = now;

        // Clamp a single frame to 1 second so an alt-tab does not fast-forward
        // the world through a hundred ticks.
        let delta = delta.min(1.0);

        self.elapsed_partial_ticks +=
            (delta * self.timer_speed as f64 * self.ticks_per_second as f64) as f32;
        self.elapsed_ticks = self.elapsed_partial_ticks as u32;
        self.elapsed_partial_ticks -= self.elapsed_ticks as f32;

        if self.elapsed_ticks > 10 {
            self.elapsed_ticks = 10;
        }

        self.render_partial_ticks = self.elapsed_partial_ticks;
    }

    /// Forces the accumulator forward, used when the window was unfocused.
    pub fn reset(&mut self) {
        self.last_update = Instant::now();
        self.elapsed_partial_ticks = 0.0;
        self.elapsed_ticks = 0;
    }
}
