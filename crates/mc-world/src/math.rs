//! Maths helpers that mirror `net.minecraft.util.MathHelper` and the axis
//! aligned bounding box used by the collision code.
//!
//! The `*_float` helpers are deliberately written with `f32` intermediates:
//! the vanilla movement maths is done in `float` in several places and the
//! rounding differences are visible to a strict server-side check.

#[inline]
pub fn floor_double(v: f64) -> i32 {
    v.floor() as i32
}

#[inline]
pub fn floor_float(v: f32) -> i32 {
    v.floor() as i32
}

#[inline]
pub fn sqrt_float(v: f32) -> f32 {
    v.sqrt()
}

#[inline]
pub fn sqrt_double(v: f64) -> f64 {
    v.sqrt()
}

#[inline]
pub fn sin(v: f32) -> f32 {
    // Vanilla uses a lookup table; the error is below 1e-6 degrees, which is
    // far smaller than a network tick of movement.
    v.sin()
}

#[inline]
pub fn cos(v: f32) -> f32 {
    v.cos()
}

#[inline]
pub fn clamp_float(v: f32, min: f32, max: f32) -> f32 {
    v.clamp(min, max)
}

#[inline]
pub fn clamp_double(v: f64, min: f64, max: f64) -> f64 {
    v.clamp(min, max)
}

#[inline]
pub fn wrap_angle_to_180_float(angle: f32) -> f32 {
    let mut a = angle % 360.0;
    if a >= 180.0 {
        a -= 360.0;
    }
    if a < -180.0 {
        a += 360.0;
    }
    a
}

#[inline]
pub fn wrap_angle_to_180_double(angle: f64) -> f64 {
    let mut a = angle % 360.0;
    if a >= 180.0 {
        a -= 360.0;
    }
    if a < -180.0 {
        a += 360.0;
    }
    a
}

#[inline]
pub fn atan2(y: f64, x: f64) -> f32 {
    y.atan2(x) as f32
}

/// Version of `toString`-style rounding used by vanilla's F3 screen.
pub fn fmt2(v: f64) -> String {
    format!("{v:.2}")
}

/// Axis aligned bounding box, same semantics as `net.minecraft.util.AxisAlignedBB`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    pub min_x: f64,
    pub min_y: f64,
    pub min_z: f64,
    pub max_x: f64,
    pub max_y: f64,
    pub max_z: f64,
}

impl Aabb {
    pub const fn new(min_x: f64, min_y: f64, min_z: f64, max_x: f64, max_y: f64, max_z: f64) -> Self {
        Self { min_x, min_y, min_z, max_x, max_y, max_z }
    }

    pub fn block(x: i32, y: i32, z: i32) -> Self {
        Self::new(
            x as f64,
            y as f64,
            z as f64,
            x as f64 + 1.0,
            y as f64 + 1.0,
            z as f64 + 1.0,
        )
    }

    pub fn offset(self, x: f64, y: f64, z: f64) -> Self {
        Self::new(
            self.min_x + x,
            self.min_y + y,
            self.min_z + z,
            self.max_x + x,
            self.max_y + y,
            self.max_z + z,
        )
    }

    pub fn expand(self, x: f64, y: f64, z: f64) -> Self {
        Self::new(
            self.min_x - x,
            self.min_y - y,
            self.min_z - z,
            self.max_x + x,
            self.max_y + y,
            self.max_z + z,
        )
    }

    pub fn add_coord(self, x: f64, y: f64, z: f64) -> Self {
        // "addCoord" grows the box in the direction of travel only.
        let mut min_x = self.min_x;
        let mut min_y = self.min_y;
        let mut min_z = self.min_z;
        let mut max_x = self.max_x;
        let mut max_y = self.max_y;
        let mut max_z = self.max_z;
        if x < 0.0 {
            min_x += x;
        } else if x > 0.0 {
            max_x += x;
        }
        if y < 0.0 {
            min_y += y;
        } else if y > 0.0 {
            max_y += y;
        }
        if z < 0.0 {
            min_z += z;
        } else if z > 0.0 {
            max_z += z;
        }
        Self::new(min_x, min_y, min_z, max_x, max_y, max_z)
    }

    pub fn intersects(self, other: &Aabb) -> bool {
        self.max_x > other.min_x
            && self.min_x < other.max_x
            && self.max_y > other.min_y
            && self.min_y < other.max_y
            && self.max_z > other.min_z
            && self.min_z < other.max_z
    }

    /// Sweep a moving box (`other`) against `self` along X, returning the
    /// allowed offset. Identical to `calculateXOffset`.
    pub fn calculate_x_offset(&self, other: &Aabb, mut offset: f64) -> f64 {
        if other.max_y > self.min_y && other.min_y < self.max_y {
            if other.max_z > self.min_z && other.min_z < self.max_z {
                if offset > 0.0 && other.max_x <= self.min_x {
                    let d = self.min_x - other.max_x;
                    if d < offset {
                        offset = d;
                    }
                } else if offset < 0.0 && other.min_x >= self.max_x {
                    let d = self.max_x - other.min_x;
                    if d > offset {
                        offset = d;
                    }
                }
            }
        }
        offset
    }

    pub fn calculate_y_offset(&self, other: &Aabb, mut offset: f64) -> f64 {
        if other.max_x > self.min_x && other.min_x < self.max_x {
            if other.max_z > self.min_z && other.min_z < self.max_z {
                if offset > 0.0 && other.max_y <= self.min_y {
                    let d = self.min_y - other.max_y;
                    if d < offset {
                        offset = d;
                    }
                } else if offset < 0.0 && other.min_y >= self.max_y {
                    let d = self.max_y - other.min_y;
                    if d > offset {
                        offset = d;
                    }
                }
            }
        }
        offset
    }

    pub fn calculate_z_offset(&self, other: &Aabb, mut offset: f64) -> f64 {
        if other.max_x > self.min_x && other.min_x < self.max_x {
            if other.max_y > self.min_y && other.min_y < self.max_y {
                if offset > 0.0 && other.max_z <= self.min_z {
                    let d = self.min_z - other.max_z;
                    if d < offset {
                        offset = d;
                    }
                } else if offset < 0.0 && other.min_z >= self.max_z {
                    let d = self.max_z - other.min_z;
                    if d > offset {
                        offset = d;
                    }
                }
            }
        }
        offset
    }

    pub fn center_x(self) -> f64 {
        (self.min_x + self.max_x) * 0.5
    }

    pub fn center_z(self) -> f64 {
        (self.min_z + self.max_z) * 0.5
    }
}

/// Signed 26/12/26 block position packing used by the protocol.
pub fn pack_position(x: i32, y: i32, z: i32) -> i64 {
    (((x as i64) & 0x3FF_FFFF) << 38) | (((y as i64) & 0xFFF) << 26) | ((z as i64) & 0x3FF_FFFF)
}
