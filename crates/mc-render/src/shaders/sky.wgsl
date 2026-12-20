// Sky gradient.
//
// Vanilla draws two horizontal planes 16 blocks above and below the eye with
// the ordinary linear fog (`GlStateManager.enableFog()` before the sky box), so
// looking up the plane is `16 / sin(elevation)` away and the sky fades from the
// zenith colour towards the fog colour as the view approaches the horizon. We
// reproduce the same curve analytically for every pixel.

struct Camera {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    fog_color: vec4<f32>,
    params: vec4<f32>,
    screen: vec4<f32>,
    sky_color: vec4<f32>,
    fog_srgb: vec4<f32>,
    forward: vec4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
    proj: vec4<f32>,
};

@group(0) @binding(0) var<uniform> camera: Camera;

fn to_linear(c: f32) -> f32 {
    if (c <= 0.04045) {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) ndc: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VsOut {
    // A single oversized triangle covers the whole viewport.
    var corners = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>(-1.0, 1.0),
        vec2<f32>(3.0, 1.0),
    );
    let p = corners[index];
    var out: VsOut;
    out.clip = vec4<f32>(p, 1.0, 1.0);
    out.ndc = p;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let tan_half = camera.proj.x;
    let dir = normalize(
        camera.forward.xyz
            + camera.right.xyz * (in.ndc.x * camera.proj.y * tan_half)
            + camera.up.xyz * (in.ndc.y * tan_half),
    );

    // Distance to the sky plane, then vanilla's linear fog over it.
    let distance = 16.0 / max(abs(dir.y), 0.0005);
    let t = clamp(distance / max(camera.params.y, 1.0), 0.0, 1.0);

    // The mix happens in gamma space, like the fixed-function pipeline does.
    let rgb = mix(camera.sky_color.rgb, camera.fog_srgb.rgb, t);
    return vec4<f32>(to_linear(rgb.r), to_linear(rgb.g), to_linear(rgb.b), 1.0);
}
