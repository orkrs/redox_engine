// GPU screen-size measurement of HLOD cells (spec F3-02): per cell, the projected
// diameter of its bounding sphere in pixels. The CPU converts pixels back to a
// distance (`distance_from_screen_diameter`) and feeds the existing hysteresis
// state machine (`step_cell_lod`) — the projection runs on the GPU, the state
// machine stays where it is.

struct Params {
    view_proj: mat4x4<f32>,
    // x: proj[1][1], y: screen height px, z: cell count, w: pad.
    proj: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> cells: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> sizes: array<f32>;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if (f32(i) >= params.proj.z) {
        return;
    }
    let c = cells[i];
    let clip = params.view_proj * vec4<f32>(c.xyz, 1.0);
    var px = 0.0;
    if (clip.w > 0.0) {
        // Diameter in pixels: r * proj11 * screen_h / depth.
        px = c.w * params.proj.x * params.proj.y / clip.w;
    }
    sizes[i] = px;
}
