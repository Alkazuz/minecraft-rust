//! Camera maths: view-projection matrix and frustum extraction for culling.

use mc_world::math::Aabb;

/// Column-major 4x4 matrix, matching the layout WGSL expects.
#[derive(Clone, Copy)]
pub struct Mat4(pub [[f32; 4]; 4]);

impl Mat4 {
    pub fn to_cols_array_2d(self) -> [[f32; 4]; 4] {
        self.0
    }

    pub fn mul(self, other: Mat4) -> Mat4 {
        let mut out = [[0.0f32; 4]; 4];
        for (c, out_col) in out.iter_mut().enumerate() {
            for (r, value) in out_col.iter_mut().enumerate() {
                let mut sum = 0.0;
                for k in 0..4 {
                    sum += self.0[k][r] * other.0[c][k];
                }
                *value = sum;
            }
        }
        Mat4(out)
    }

    pub fn perspective(fov_y_degrees: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
        let f = 1.0 / (fov_y_degrees.to_radians() / 2.0).tan();
        let mut m = [[0.0f32; 4]; 4];
        m[0][0] = f / aspect.max(0.0001);
        m[1][1] = f;
        m[2][2] = (far + near) / (near - far);
        m[2][3] = -1.0;
        m[3][2] = 2.0 * far * near / (near - far);
        Mat4(m)
    }

    /// Rotation-only view matrix; the translation is applied by moving the
    /// world relative to the camera.
    pub fn view(forward: [f32; 3], up: [f32; 3]) -> Mat4 {
        let f = normalize(forward);
        let s = normalize(cross(f, up));
        let u = cross(s, f);
        // Rows are the camera basis; negate the forward row for a right-handed
        // look direction.
        let mut m = [[0.0f32; 4]; 4];
        m[0][0] = s[0];
        m[1][0] = s[1];
        m[2][0] = s[2];
        m[0][1] = u[0];
        m[1][1] = u[1];
        m[2][1] = u[2];
        m[0][2] = -f[0];
        m[1][2] = -f[1];
        m[2][2] = -f[2];
        m[3][3] = 1.0;
        Mat4(m)
    }
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-6);
    [v[0] / len, v[1] / len, v[2] / len]
}

#[derive(Clone, Copy)]
pub struct Plane {
    normal: [f32; 3],
    distance: f32,
}

#[derive(Clone, Copy)]
pub struct Frustum {
    planes: [Plane; 6],
}

impl Frustum {
    pub fn intersects_aabb(&self, aabb: &Aabb) -> bool {
        for plane in &self.planes {
            // Positive-vertex test.
            let px = if plane.normal[0] >= 0.0 { aabb.max_x } else { aabb.min_x } as f32;
            let py = if plane.normal[1] >= 0.0 { aabb.max_y } else { aabb.min_y } as f32;
            let pz = if plane.normal[2] >= 0.0 { aabb.max_z } else { aabb.min_z } as f32;
            if plane.normal[0] * px + plane.normal[1] * py + plane.normal[2] * pz + plane.distance < 0.0 {
                return false;
            }
        }
        true
    }
}

pub struct Camera {
    pub pos: [f64; 3],
    /// Degrees, vanilla convention: 0 looks toward +Z, 90 toward -X.
    pub yaw: f32,
    pub pitch: f32,
    pub fov: f32,
    pub aspect: f32,
    pub near: f32,
    pub far: f32,
    pub fog_start: f64,
    pub fog_end: f64,
    view_proj: Mat4,
    frustum: Frustum,
}

impl Camera {
    pub fn new() -> Self {
        Self {
            pos: [0.0; 3],
            yaw: 0.0,
            pitch: 0.0,
            fov: 70.0,
            aspect: 16.0 / 9.0,
            near: 0.05,
            far: 512.0,
            fog_start: 96.0,
            fog_end: 256.0,
            view_proj: Mat4::perspective(70.0, 1.0, 0.05, 512.0),
            frustum: Frustum {
                planes: [Plane { normal: [0.0; 3], distance: 0.0 }; 6],
            },
        }
    }

    pub fn forward(&self) -> [f32; 3] {
        let yaw = self.yaw.to_radians();
        let pitch = self.pitch.to_radians();
        [
            -yaw.sin() * pitch.cos(),
            -pitch.sin(),
            yaw.cos() * pitch.cos(),
        ]
    }

    /// Recomputes the matrices; call once per frame after moving the camera.
    pub fn update(&mut self) {
        let forward = self.forward();
        let view = Mat4::view(forward, [0.0, 1.0, 0.0]);
        let proj = Mat4::perspective(self.fov, self.aspect, self.near, self.far);

        // The shader subtracts the camera position from every vertex, so the
        // matrix stays rotation+projection only. That keeps float precision
        // usable far away from the spawn chunk.
        self.view_proj = proj.mul(view);
        self.frustum = extract_frustum(&self.view_proj);
    }

    pub fn view_projection(&self) -> Mat4 {
        self.view_proj
    }

    pub fn frustum(&self) -> Frustum {
        self.frustum
    }
}

impl Default for Camera {
    fn default() -> Self {
        Self::new()
    }
}

fn extract_frustum(m: &Mat4) -> Frustum {
    let row = |i: usize| [m.0[0][i], m.0[1][i], m.0[2][i], m.0[3][i]];
    let r0 = row(0);
    let r1 = row(1);
    let r2 = row(2);
    let r3 = row(3);

    let mut planes = [Plane { normal: [0.0; 3], distance: 0.0 }; 6];
    let combos = [
        [r3[0] + r0[0], r3[1] + r0[1], r3[2] + r0[2], r3[3] + r0[3]], // left
        [r3[0] - r0[0], r3[1] - r0[1], r3[2] - r0[2], r3[3] - r0[3]], // right
        [r3[0] + r1[0], r3[1] + r1[1], r3[2] + r1[2], r3[3] + r1[3]], // bottom
        [r3[0] - r1[0], r3[1] - r1[1], r3[2] - r1[2], r3[3] - r1[3]], // top
        [r3[0] + r2[0], r3[1] + r2[1], r3[2] + r2[2], r3[3] + r2[3]], // near
        [r3[0] - r2[0], r3[1] - r2[1], r3[2] - r2[2], r3[3] - r2[3]], // far
    ];

    for (plane, c) in planes.iter_mut().zip(combos) {
        let len = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt().max(1e-6);
        plane.normal = [c[0] / len, c[1] / len, c[2] / len];
        plane.distance = c[3] / len;
    }

    Frustum { planes }
}
