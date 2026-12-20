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
@group(0) @binding(1) var atlas: texture_2d<f32>;
@group(0) @binding(2) var atlas_sampler: sampler;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    // Camera-relative coordinates keep float precision usable far from spawn.
    let relative = in.pos - camera.camera_pos.xyz;
    out.clip = camera.view_proj * vec4<f32>(relative, 1.0);
    out.uv = in.uv;
    out.color = in.color;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let texel = textureSample(atlas, atlas_sampler, in.uv);
    if (texel.a < 0.1) {
        discard;
    }
    var rgb = texel.rgb * in.color.rgb;

    // Fog fades distant geometry into the sky colour, like vanilla.
    let dist = in.clip.w;
    let fog = clamp((dist - camera.params.x) / max(camera.params.y - camera.params.x, 1.0), 0.0, 1.0);
    rgb = mix(rgb, camera.fog_color.rgb, fog);

    return vec4<f32>(rgb, texel.a * in.color.a);
}
