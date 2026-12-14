// Linear HDR copy of the scene target into the capture target (reflection probe faces,
// spec F3-08): a fullscreen triangle that samples the HDR scene buffer unchanged — no
// tone mapping, bloom or TAA — so values above 1.0 survive into the probe cube.

@group(0) @binding(0) var t_hdr: texture_2d<f32>;
@group(0) @binding(1) var s_hdr: sampler;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs(@builtin(vertex_index) idx: u32) -> VsOut {
    var p = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0));
    let xy = p[idx];
    return VsOut(vec4<f32>(xy, 0.0, 1.0), xy * 0.5 + 0.5);
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    return textureSample(t_hdr, s_hdr, in.uv);
}
