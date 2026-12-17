struct Camera {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
};

struct Model {
    model: mat4x4<f32>,
    normal_matrix: mat3x3<f32>,
    color: vec4<f32>,
    // w of bounds_min = roughness and w of bounds_extent = metallic (see scene_sync.rs).
    bounds_min: vec4<f32>,
    bounds_extent: vec4<f32>,
};

@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var<storage, read> models: array<Model>;

struct MaskMaterial {
    base_color: vec4<f32>,
    emissive: vec4<f32>,
    metallic: f32,
    roughness: f32,
    flags: u32,
    sheen: f32,
    _material_layers: array<vec4<f32>, 7>,
    sss_params: vec4<f32>,
};
@group(1) @binding(0) var<uniform> mask_material: MaskMaterial;
@group(1) @binding(1) var mask_layers: texture_2d_array<f32>;
@group(1) @binding(2) var mask_sampler: sampler;

struct VertexOutput {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_normal: vec3<f32>,
    @location(1) world_pos: vec3<f32>,
    @location(2) @interpolate(flat) surface: vec3<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) @interpolate(flat) instance_alpha: f32,
};

struct FragmentOutput {
    @location(0) normal_depth: vec4<f32>,
    @location(1) surface: vec4<f32>,
};

// View distance that maps to 1.0 in the alpha channel. Must match NORMAL_DEPTH_RANGE in pass/normal.rs.
const FAR: f32 = 1000.0;

@vertex
fn vs_main(in: CompressedVertIn, @builtin(instance_index) instance_idx: u32) -> VertexOutput {
    var out: VertexOutput;
    let mdl = models[instance_idx];
    let local_pos = decode_local_position(in.pos_q, mdl.bounds_min.xyz, mdl.bounds_extent.xyz);
    let world_pos = mdl.model * vec4<f32>(local_pos, 1.0);
    out.clip_pos = camera.view_proj * world_pos;
    out.world_pos = world_pos.xyz;
    out.uv = in.uv;
    out.instance_alpha = mdl.color.a;
    let nm = mdl.normal_matrix;
    out.world_normal = normalize(nm * oct_decode(in.normal_oct));
    // bounds_min.w = roughness, plus 2.0 for a subsurface material (the mask of the SSS blur).
    let sss = select(0.0, 1.0, mdl.bounds_min.w >= 1.5);
    out.surface = vec3<f32>(mdl.bounds_min.w - 2.0 * sss, mdl.bounds_extent.w, sss);
    return out;
}

fn output_surface(in: VertexOutput) -> FragmentOutput {
    // Positive view-space distance along the projection ray (clip.w ≈ |view_z|
    // for RH perspective). Prefer this over radial length() so SSAO samples
    // share a plane-aligned depth metric.
    let clip = camera.view_proj * vec4<f32>(in.world_pos, 1.0);
    let view_z = max(abs(clip.w), 1e-5);
    let linear_depth = clamp(view_z / FAR, 0.0, 1.0);
    var out: FragmentOutput;
    out.normal_depth = vec4<f32>(normalize(in.world_normal), linear_depth);
    out.surface = vec4<f32>(in.surface, 0.0);
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> FragmentOutput {
    return output_surface(in);
}

@fragment
fn fs_masked(in: VertexOutput, @builtin(front_facing) front: bool) -> FragmentOutput {
    var alpha = mask_material.base_color.a * in.instance_alpha;
    if ((mask_material.flags & 1u) != 0u) {
        alpha *= textureSample(mask_layers, mask_sampler, in.uv, 0).a;
    }
    if (alpha < mask_material.sss_params.w) {
        discard;
    }
    var out = output_surface(in);
    if (!front) {
        out.normal_depth = vec4<f32>(-out.normal_depth.xyz, out.normal_depth.w);
    }
    return out;
}
