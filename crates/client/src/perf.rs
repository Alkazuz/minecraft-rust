//! Frame timing and process memory reporting for the debug overlay.

use std::time::Instant;

pub struct FpsCounter {
    frames: u32,
    window_start: Instant,
    average_ms: f32,
    fps: u32,
    elapsed_ms: f32,
}

impl Default for FpsCounter {
    fn default() -> Self {
        Self {
            frames: 0,
            window_start: Instant::now(),
            average_ms: 0.0,
            fps: 0,
            elapsed_ms: 0.0,
        }
    }
}

impl FpsCounter {
    pub fn frame(&mut self, frame_ms: f32) {
        self.frames += 1;
        self.average_ms = self.average_ms * 0.9 + frame_ms * 0.1;
        self.elapsed_ms += frame_ms;

        let elapsed = self.window_start.elapsed().as_secs_f32();
        if elapsed >= 0.5 {
            self.fps = (self.frames as f32 / elapsed).round() as u32;
            self.frames = 0;
            self.window_start = Instant::now();
        }
    }

    pub fn fps(&self) -> u32 {
        self.fps
    }

    pub fn average_ms(&self) -> f32 {
        self.average_ms
    }

    pub fn elapsed_ms(&self) -> f32 {
        self.elapsed_ms
    }
}

/// Resident set size of this process in MiB, or 0 when unavailable.
pub fn resident_mb() -> f32 {
    #[cfg(windows)]
    {
        // Read the process memory counters through the Win32 API.
        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentProcess() -> isize;
        }
        #[repr(C)]
        #[derive(Default)]
        struct ProcessMemoryCounters {
            cb: u32,
            page_fault_count: u32,
            peak_working_set_size: usize,
            working_set_size: usize,
            quota_peak_paged_pool_usage: usize,
            quota_paged_pool_usage: usize,
            quota_peak_non_paged_pool_usage: usize,
            quota_non_paged_pool_usage: usize,
            pagefile_usage: usize,
            peak_pagefile_usage: usize,
        }
        #[link(name = "psapi")]
        extern "system" {
            fn GetProcessMemoryInfo(
                process: isize,
                counters: *mut ProcessMemoryCounters,
                size: u32,
            ) -> i32;
        }
        unsafe {
            let mut counters = ProcessMemoryCounters {
                cb: std::mem::size_of::<ProcessMemoryCounters>() as u32,
                ..Default::default()
            };
            let handle = GetCurrentProcess();
            if GetProcessMemoryInfo(
                handle,
                &mut counters,
                std::mem::size_of::<ProcessMemoryCounters>() as u32,
            ) != 0
            {
                return counters.working_set_size as f32 / (1024.0 * 1024.0);
            }
        }
        0.0
    }
    #[cfg(not(windows))]
    {
        if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
            for line in status.lines() {
                if let Some(rest) = line.strip_prefix("VmRSS:") {
                    if let Some(kb) = rest.split_whitespace().next() {
                        return kb.parse::<f32>().unwrap_or(0.0) / 1024.0;
                    }
                }
            }
        }
        0.0
    }
}
