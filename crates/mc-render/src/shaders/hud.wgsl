struct Camera {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    fog_color: vec4<f32>,
    params: vec4<f32>,
    screen: vec4<f32>,
};

@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var hud: texture_2d<f32>;
@group(0) @binding(2) var hud_sampler: sampler;

struct VsIn {
    @location(0) pos: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) textured: f32,
};

@vertex
fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    // Screen size travels in the dedicated screen uniform.
    let screen = camera.screen.xy;
    let ndc_x = (in.pos.x / screen.x) * 2.0 - 1.0;
    let ndc_y = 1.0 - (in.pos.y / screen.y) * 2.0;
    out.clip = vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
    out.uv = in.uv;
    out.color = in.color;
    // Negative UV marks an untextured solid quad.
    out.textured = select(1.0, 0.0, in.uv.x < 0.0);
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    var texel = vec4<f32>(1.0, 1.0, 1.0, 1.0);
    if (in.textured > 0.5) {
        texel = textureSample(hud, hud_sampler, in.uv);
        if (texel.a < 0.02) {
            discard;
        }
    }
    return texel * in.color;
}
