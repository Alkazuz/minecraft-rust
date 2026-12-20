//! First-person view model: the block (or flat item) the player is holding,
//! drawn a little in front of the camera and swinging with the arm.
//!
//! Geometry is built in world space relative to the eye each frame, so the
//! existing world pipeline and camera transform place it correctly and the
//! depth buffer sorts it against the terrain for free.

use mc_render::atlas::{Atlas, Rect};
use mc_render::Vertex;

/// How far in front of the eye the item sits, in blocks.
const FORWARD: f32 = 0.62;
const RIGHT: f32 = 0.44;
const DOWN: f32 = 0.46;
/// Size of the block on screen (a held block is bigger than one block unit).
const SCALE: f32 = 0.3;

/// Camera basis for `yaw`/`pitch` in degrees, matching the world renderer.
pub fn camera_basis(yaw: f32, pitch: f32) -> ([f32; 3], [f32; 3], [f32; 3]) {
    let y = (yaw as f64).to_radians();
    let p = (pitch as f64).to_radians();
    let forward = [
        (-y.sin() * p.cos()) as f32,
        (-p.sin()) as f32,
        (y.cos() * p.cos()) as f32,
    ];
    // Looking along +Z with +Y up, "right" is -X: cross(forward, up).
    let right = [-(y.cos()) as f32, 0.0, -(y.sin()) as f32];
    let up = [
        right[1] * forward[2] - right[2] * forward[1],
        right[2] * forward[0] - right[0] * forward[2],
        right[0] * forward[1] - right[1] * forward[0],
    ];
    let _ = p;
    (forward, right, up)
}

/// Per-face shading, in the mesher's face order (-Y, +Y, -Z, +Z, -X, +X).
const FACE_SHADE: [f32; 6] = [0.5, 1.0, 0.8, 0.8, 0.6, 0.6];

const FACE_CORNERS: [[[f32; 3]; 4]; 6] = [
    [[0.0, 0.0, 1.0], [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 0.0, 1.0]],
    [[0.0, 1.0, 0.0], [0.0, 1.0, 1.0], [1.0, 1.0, 1.0], [1.0, 1.0, 0.0]],
    [[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 1.0, 0.0], [1.0, 0.0, 0.0]],
    [[0.0, 0.0, 1.0], [1.0, 0.0, 1.0], [1.0, 1.0, 1.0], [0.0, 1.0, 1.0]],
    [[0.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 1.0], [0.0, 1.0, 0.0]],
    [[1.0, 0.0, 1.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [1.0, 1.0, 1.0]],
];

/// Builds the held block as a cube in front of the eye.
///
/// `swing` is the remaining fraction of the arm swing (0 = idle, 1 = the start
/// of the swing), which pushes the block down and away like vanilla.
pub fn emit_held_block(
    out: &mut Vec<Vertex>,
    atlas: &Atlas,
    state: u16,
    eye: [f64; 3],
    yaw: f32,
    pitch: f32,
    swing: f32,
) {
    let (forward, right, up) = camera_basis(yaw, pitch);

    // Vanilla's swing arc: the item dips and rotates forward, then returns.
    let arc = (swing * std::f32::consts::PI).sin();
    let dip = arc * 0.22;
    let push = arc * 0.12;

    let centre = [
        eye[0] as f32 + forward[0] * (FORWARD - push) + right[0] * RIGHT - up[0] * (DOWN - dip),
        eye[1] as f32 + forward[1] * (FORWARD - push) + right[1] * RIGHT - up[1] * (DOWN - dip),
        eye[2] as f32 + forward[2] * (FORWARD - push) + right[2] * RIGHT - up[2] * (DOWN - dip),
    ];

    let rects = &atlas.face_rects[(state & 0xFFF) as usize];
    let half = SCALE * 0.5;
    // A tilt so the cube reads as a block in hand rather than a flat card.
    let tilt = 0.35 + arc * 0.5;

    for face in 0..6 {
        let rect: Rect = match face {
            1 => rects[0],      // top
            0 => rects[1],      // bottom
            _ => rects[2],      // sides
        };
        if rect.w == 0 {
            continue;
        }
        let shade = FACE_SHADE[face];
        let color = [
            (shade * 255.0) as u8,
            (shade * 255.0) as u8,
            (shade * 255.0) as u8,
            255,
        ];
        let uvs = [
            [rect.u0, rect.v0],
            [rect.u1, rect.v0],
            [rect.u1, rect.v1],
            [rect.u0, rect.v1],
        ];

        let mut quad = [Vertex { pos: [0.0; 3], uv: [0.0; 2], color: [255; 4] }; 4];
        for (i, corner) in FACE_CORNERS[face].iter().enumerate() {
            // Local cube space, then rotated a little around the right axis.
            let mut local = [
                (corner[0] * 2.0 - 1.0) * half,
                (corner[1] * 2.0 - 1.0) * half,
                (corner[2] * 2.0 - 1.0) * half,
            ];
            let cos = tilt.cos();
            let sin = tilt.sin();
            let y = local[1] * cos - local[2] * sin;
            let z = local[1] * sin + local[2] * cos;
            local[1] = y;
            local[2] = z;

            quad[i] = Vertex {
                pos: [
                    centre[0] + right[0] * local[0] + up[0] * local[1] + forward[0] * local[2],
                    centre[1] + right[1] * local[0] + up[1] * local[1] + forward[1] * local[2],
                    centre[2] + right[2] * local[0] + up[2] * local[1] + forward[2] * local[2],
                ],
                uv: uvs[i],
                color,
            };
        }
        // Non-indexed: the renderer draws this batch with `draw`, not
        // `draw_indexed`, so each face is six vertices.
        for i in [0usize, 1, 2, 0, 2, 3] {
            out.push(quad[i]);
        }
    }
}

/// Builds a flat item sprite (non-block items) as a quad in front of the eye.
pub fn emit_held_sprite(
    out: &mut Vec<Vertex>,
    uv: [f32; 4],
    eye: [f64; 3],
    yaw: f32,
    pitch: f32,
    swing: f32,
) {
    let (forward, right, up) = camera_basis(yaw, pitch);
    let arc = (swing * std::f32::consts::PI).sin();
    let dip = arc * 0.22;

    let centre = [
        eye[0] as f32 + forward[0] * (FORWARD - 0.1) + right[0] * RIGHT - up[0] * (DOWN - dip),
        eye[1] as f32 + forward[1] * (FORWARD - 0.1) + right[1] * RIGHT - up[1] * (DOWN - dip),
        eye[2] as f32 + forward[2] * (FORWARD - 0.1) + right[2] * RIGHT - up[2] * (DOWN - dip),
    ];

    let half = SCALE * 0.6;
    // Slightly rotated in the hand, like a tool held at an angle.
    let tilt = 0.5 + arc * 0.6;
    let cos = tilt.cos();
    let sin = tilt.sin();

    let corners = [[-1.0, 1.0], [1.0, 1.0], [1.0, -1.0], [-1.0, -1.0]];
    let uvs = [
        [uv[0], uv[1]],
        [uv[2], uv[1]],
        [uv[2], uv[3]],
        [uv[0], uv[3]],
    ];

    let mut quad = [Vertex { pos: [0.0; 3], uv: [0.0; 2], color: [255; 4] }; 4];
    for (i, corner) in corners.iter().enumerate() {
        let x = corner[0] * half;
        let y = corner[1] * half;
        let (ry, rz) = (y * cos, y * sin);
        quad[i] = Vertex {
            pos: [
                centre[0] + right[0] * x + up[0] * ry + forward[0] * rz,
                centre[1] + right[1] * x + up[1] * ry + forward[1] * rz,
                centre[2] + right[2] * x + up[2] * ry + forward[2] * rz,
            ],
            uv: uvs[i],
            color: [255, 255, 255, 255],
        };
    }
    // Both windings, so the sprite is visible from either side.
    for i in [0usize, 1, 2, 0, 2, 3, 2, 1, 0, 3, 2, 0] {
        out.push(quad[i]);
    }
}

/// A floating cube at an arbitrary world position, spinning around Y.
/// Used for dropped block items.
pub fn emit_cube_at(
    out: &mut Vec<Vertex>,
    atlas: &Atlas,
    state: u16,
    centre: [f64; 3],
    spin: f32,
    size: f32,
) {
    let rects = &atlas.face_rects[(state & 0xFFF) as usize];
    let half = size * 0.5;
    let (sin, cos) = spin.sin_cos();

    for face in 0..6 {
        let rect: Rect = match face {
            1 => rects[0],
            0 => rects[1],
            _ => rects[2],
        };
        if rect.w == 0 {
            continue;
        }
        let shade = FACE_SHADE[face];
        let color = [(shade * 255.0) as u8, (shade * 255.0) as u8, (shade * 255.0) as u8, 255];
        let uvs = [
            [rect.u0, rect.v0],
            [rect.u1, rect.v0],
            [rect.u1, rect.v1],
            [rect.u0, rect.v1],
        ];

        let mut quad = [Vertex { pos: [0.0; 3], uv: [0.0; 2], color: [255; 4] }; 4];
        for (i, corner) in FACE_CORNERS[face].iter().enumerate() {
            let x = (corner[0] * 2.0 - 1.0) * half;
            let y = (corner[1] * 2.0 - 1.0) * half;
            let z = (corner[2] * 2.0 - 1.0) * half;
            quad[i] = Vertex {
                pos: [
                    centre[0] as f32 + x * cos - z * sin,
                    centre[1] as f32 + y,
                    centre[2] as f32 + x * sin + z * cos,
                ],
                uv: uvs[i],
                color,
            };
        }
        for i in [0usize, 1, 2, 0, 2, 3] {
            out.push(quad[i]);
        }
    }
}

/// A camera-facing quad, for dropped item sprites.
pub fn emit_billboard(
    out: &mut Vec<Vertex>,
    uv: [f32; 4],
    centre: [f64; 3],
    camera: [f64; 3],
    size: f32,
) {
    // Face the camera: build the right/up axes on screen.
    let dx = camera[0] - centre[0];
    let dz = camera[2] - centre[2];
    let len = (dx * dx + dz * dz).sqrt().max(0.0001);
    let right = [(-dz / len) as f32, 0.0, (dx / len) as f32];
    let up = [0.0f32, 1.0, 0.0];
    let half = size * 0.5;

    let corners = [(-1.0, 1.0), (1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)];
    let uvs = [[uv[0], uv[1]], [uv[2], uv[1]], [uv[2], uv[3]], [uv[0], uv[3]]];
    let mut quad = [Vertex { pos: [0.0; 3], uv: [0.0; 2], color: [255; 4] }; 4];
    for (i, (sx, sy)) in corners.iter().enumerate() {
        let (sx, sy) = (*sx, *sy);
        quad[i] = Vertex {
            pos: [
                centre[0] as f32 + right[0] * sx * half + up[0] * sy * half,
                centre[1] as f32 + right[1] * sx * half + up[1] * sy * half,
                centre[2] as f32 + right[2] * sx * half + up[2] * sy * half,
            ],
            uv: uvs[i],
            color: [255, 255, 255, 255],
        };
    }
    for i in [0usize, 1, 2, 0, 2, 3, 2, 1, 0, 3, 2, 0] {
        out.push(quad[i]);
    }
}
