// One mip level of the card radiance atlas (spec F3-06): fullscreen triangle that
// bilinearly downsamples the previous level into the next. Recorded by the card
// light pass after lighting, once per level.

@group(0) @binding(0) var t_src: texture_2d<f32>;
@group(0) @binding(1) var s_src: sampler;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs(@builtin(vertex_index) idx: u32) -> VsOut {
    var p = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0));
    let xy = p[idx];
    return VsOut(vec4<f32>(xy, 0.0, 1.0), vec2<f32>(xy.x, -xy.y) * 0.5 + 0.5);
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    return textureSampleLevel(t_src, s_src, in.uv, 0.0);
}
