// ── Virtual Geometry: VISIBILITY BUFFER RESOLVE PASS ─────────────────────
//
// Fullscreen pass that shades the visibility buffer written by vg_vis.wgsl
// with the SAME Cook-Torrance + IBL + clustered-lights + shadow pipeline as
// pbr.wgsl (all of it copied verbatim — WGSL has no includes).
//
// Per pixel:
//   1. RT0 id != SENTINEL? else `discard` (background / occluded pixels keep
//      whatever the earlier passes wrote).
//   2. Reconstruct world position from the hardware depth buffer with
//      camera.inv_proj / camera.inv_view.
//   3. Normal from RT1 (world space), UV from RT2.
//   4. material = materials[meshlets[instances[inst].meshlet_offset]
//         .material_index]   (one material per VG asset — see build_vg_asset)
//      stored in a flat `array<Material>` built by
//      `VgResolvePass::build_material_storage` on the Rust side; layout is
//      byte-identical to the per-object `MaterialUniform` (48 bytes).
//
// MATERIAL TEXTURE LIMITATION: WGSL cannot index bind groups, so per-material
// texture binding is impossible without bindless. The resolve therefore shades
// with MATERIAL-LEVEL parameters only: albedo = base_color, normal = flat,
// metallic/roughness = scalar factors. Texture flags in `Material.flags` are
// intentionally ignored here.
//
// Bindings:
//   group(0) = PBR frame bind group (camera / IBL / shader debug)
//   group(1) = PBR scene bind group (lights / shadows / clusters / VSM)
//   group(2) = this pass' own attachments + VG storage buffers.

struct Camera {
    // Must mirror rust CameraUniform exactly (464 bytes).
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    view: mat4x4<f32>,
    proj: mat4x4<f32>,
    inv_view: mat4x4<f32>,
    inv_proj: mat4x4<f32>,
    prev_view_proj: mat4x4<f32>,
};

struct LightUniform {
    dir_color:      vec4<f32>,
    dir_direction:  vec4<f32>,
    ambient:        vec4<f32>,
    shadow_view_proj: mat4x4<f32>,
    point_lights_pos:   array<vec4<f32>, 128>,
    point_lights_color: array<vec4<f32>, 128>,
    num_point_lights:   u32,
    soft_shadows:       u32,
    point_light_path:   u32,
    vsm_screen_shadows: u32,
};

/// Storage-buffer variant of the forward Material uniform (176 bytes,
/// identical field layout to `material::MaterialUniform`).
struct Material {
    base_color: vec4<f32>,
    emissive:   vec4<f32>,
    metallic:   f32,
    roughness:  f32,
    flags:      u32,
    sheen:      f32,
    layer0_color: vec4<f32>,
    layer0_params: vec4<f32>,
    layer1_color: vec4<f32>,
    layer1_params: vec4<f32>,
    // MAT-04/05 rows (appended; VG resolve does not shade coat/aniso/SSS yet).
    coat_params: vec4<f32>,
    coat_tint: vec4<f32>,
    sss_color: vec4<f32>,
    sss_params: vec4<f32>,
};

/// Mirror of `virtual_geometry::meshlet::VGInstanceData` (112 bytes).
struct VGInstance {
    transform: mat4x4<f32>,
    meshlet_offset: u32,
    meshlet_count: u32,
    flags: u32,
    _pad: u32,
    bounds_min: vec4<f32>,
    bounds_extent: vec4<f32>,
};

/// Mirror of `virtual_geometry::meshlet::MeshletDescriptor` (64 bytes).
struct MeshletDescriptor {
    vertex_offset: u32,
    vertex_count: u32,
    index_offset: u32,
    index_count: u32,

    sphere_center: vec3<f32>,
    sphere_radius: f32,

    cone_axis: vec3<f32>,
    cone_cutoff: f32,

    lod_error: f32,
    lod_level: u32,
    material_index: u32,
    _pad: u32,
};

// Clustered Forward Rendering structures
struct PointLight {
    position: vec4<f32>,
    color: vec4<f32>,
    // Shadow view-projection matrices for point-light cube faces.
    // Face order: PosX, NegX, PosY, NegY, PosZ, NegZ (matches CPU).
    shadow_matrices: array<mat4x4<f32>, 6>,
    intensity: f32,
    radius: f32,
    // First atlas tile of this light's 6-tile run (NO_TILE = 0xFFFFFFFFu when
    // the light casts no shadow or the atlas saturated).
    shadow_tile_base: u32,
    _pad: f32,
};

struct ClusterMetadata {
    offset: u32,
    count: u32,
};

struct ClusterInfo {
    clusters_x: u32,
    clusters_y: u32,
    depth_slices: u32,
    screen_width: u32,
    screen_height: u32,
    near: f32,
    far: f32,
    depth_scale: f32,
    total_clusters: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
};

struct ShaderDebugUniform {
    debug_viz_mode: u32,
    frame_index: u32,
    ibl_enabled: u32,
    gtao_enabled: u32,
    lightmap_enabled: u32,
    lod_bias: f32,
};

// ── group(0): frame / global (mirrors pbr.wgsl group 0) ─────────────────

@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var<uniform> shader_debug: ShaderDebugUniform;
@group(0) @binding(2) var t_irradiance: texture_cube<f32>;
@group(0) @binding(3) var t_prefiltered: texture_cube<f32>;
@group(0) @binding(4) var t_brdf_lut: texture_2d<f32>;
@group(0) @binding(5) var s_ibl: sampler;
@group(0) @binding(6) var t_blue_noise: texture_2d<f32>;
@group(0) @binding(7) var s_blue_noise: sampler;

// ── group(1): pass / scene (mirrors pbr.wgsl group 1) ───────────────────

@group(1) @binding(0) var<uniform> light_u: LightUniform;
@group(1) @binding(1) var t_shadow: texture_depth_2d;
@group(1) @binding(2) var s_shadow: sampler_comparison;
@group(1) @binding(3) var t_ssao: texture_2d<f32>;
@group(1) @binding(4) var s_ssao: sampler;
@group(1) @binding(5) var<storage, read> point_lights: array<PointLight>;
@group(1) @binding(6) var<storage, read> cluster_metadata: array<ClusterMetadata>;
@group(1) @binding(7) var<storage, read> cluster_light_indices: array<u32>;
@group(1) @binding(8) var<uniform> cluster_info: ClusterInfo;
@group(1) @binding(11) var t_local_shadow_atlas: texture_depth_2d;
@group(1) @binding(13) var t_vsm_pages: texture_2d_array<f32>;
@group(1) @binding(14) var s_vsm: sampler;
@group(1) @binding(15) var<storage, read> vsm_info: VsmGpuInfo;

// GI probe cascades (GI-01 step 5a): mirror of pbr.wgsl and src/gi/grid_gpu.rs.
struct GiCascadeGpu {
    origin: vec4<f32>,   // xyz origin, w probe spacing
    dims: vec4<u32>,     // xyz probe counts, w atlas index of the first probe
    scroll: vec4<i32>,   // xyz lowest world cell of the window
}
struct GiGridGpu {
    cascades: array<GiCascadeGpu, 2>,
    probes_per_row: u32,
    enabled: u32,
    cascade_count: u32,
    _pad0: u32,
}
struct SdfBrickPageGpu {
    world_min: vec4<f32>,
    world_max: vec4<f32>,
    atlas_origin_res: vec4<f32>,
}
struct SdfSceneGpu {
    atlas_dims: vec4<u32>,
    world_bounds_min: vec4<f32>,
    world_bounds_max_texel: vec4<f32>,
    pages: array<SdfBrickPageGpu, 8>,
}
@group(1) @binding(16) var<uniform> gi_grid: GiGridGpu;
@group(1) @binding(17) var t_gi_irradiance: texture_2d<f32>;
@group(1) @binding(23) var t_gi_visibility: texture_2d<f32>;
// Global-SDF segment occlusion for GI probe weighting (spec F3-05): true when the
// open segment probe->biased point passes through geometry (negative distance at an
// interior sample). Mirrors segment_occluded in gi_common.wgsl (bounce path).
struct GiSdfInfo {
    origin_voxel: vec4<f32>,
    dims: vec4<u32>,
}
@group(1) @binding(26) var t_gi_sdf_distance: texture_3d<f32>;
@group(1) @binding(27) var<uniform> gi_sdf: GiSdfInfo;

fn gi_sdf_distance(p: vec3<f32>) -> f32 {
    let extent = vec3<f32>(gi_sdf.dims.xyz) * gi_sdf.origin_voxel.w;
    let uvw = (p - gi_sdf.origin_voxel.xyz) / extent;
    return textureSampleLevel(t_gi_sdf_distance, s_sdf_bricks, uvw, 0.0).r;
}

fn gi_segment_occluded(a: vec3<f32>, b: vec3<f32>) -> bool {
    for (var k = 1; k <= 3; k = k + 1) {
        let p = mix(a, b, f32(k) * 0.25);
        if (gi_sdf_distance(p) < 0.0) {
            return true;
        }
    }
    return false;
}

// Relocated probe offsets (gi_relocate.wgsl), one vec4 per atlas index.
@group(1) @binding(24) var<storage, read> gi_probe_offset: array<vec4<f32>>;
@group(1) @binding(18) var<uniform> sdf_scene: SdfSceneGpu;
@group(1) @binding(19) var t_sdf_bricks: texture_3d<f32>;
@group(1) @binding(20) var s_sdf_bricks: sampler;
@group(1) @binding(21) var t_vsm_shadow: texture_2d<f32>;
@group(1) @binding(22) var s_vsm_shadow: sampler;

// ── group(2): vis-buffer attachments + VG storage ───────────────────────

@group(2) @binding(0) var t_vis_id:   texture_2d<u32>;        // RT0 r32uint
@group(2) @binding(1) var t_vis_nd:   texture_2d<f32>;        // RT1 rgba16float
@group(2) @binding(2) var t_vis_uv:   texture_2d<f32>;        // RT2 rg16float
@group(2) @binding(3) var t_depth:    texture_depth_2d;       // main depth
@group(2) @binding(4) var<storage, read> vg_instances: array<VGInstance>;
@group(2) @binding(5) var<storage, read> meshlets: array<MeshletDescriptor>;
@group(2) @binding(6) var<storage, read> vg_materials: array<Material>;

/// RT0 clear value written by the vis pass for "no VG geometry".
const SENTINEL: u32 = 0xFFFFFFFFu;

const PI: f32 = 3.14159265359;

fn sanitize_hdr(c: vec3<f32>) -> vec3<f32> {
    if (any(c != c) || any(abs(c) > vec3<f32>(65504.0))) {
        return vec3<f32>(0.0);
    }
    return clamp(c, vec3<f32>(0.0), vec3<f32>(64.0));
}

// ── BRDF helpers (verbatim from pbr.wgsl) ─────────────────────────────────

fn distribution_ggx(n: vec3<f32>, h: vec3<f32>, roughness: f32) -> f32 {
    let a = roughness * roughness;
    let a2 = a * a;
    let n_dot_h = max(dot(n, h), 0.0);
    let n_dot_h2 = n_dot_h * n_dot_h;
    let nom = a2;
    let denom = (n_dot_h2 * (a2 - 1.0) + 1.0);
    return nom / (PI * denom * denom);
}

fn geometry_schlick_ggx(n_dot_v: f32, roughness: f32) -> f32 {
    let r = (roughness + 1.0);
    let k = (r * r) / 8.0;
    return n_dot_v / (n_dot_v * (1.0 - k) + k);
}

fn geometry_smith(n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, roughness: f32) -> f32 {
    let n_dot_v = max(dot(n, v), 0.0);
    let n_dot_l = max(dot(n, l), 0.0);
    let ggx2 = geometry_schlick_ggx(n_dot_v, roughness);
    let ggx1 = geometry_schlick_ggx(n_dot_l, roughness);
    return ggx1 * ggx2;
}

fn fresnel_schlick(cos_theta: f32, f0: vec3<f32>) -> vec3<f32> {
    return f0 + (1.0 - f0) * pow(clamp(1.0 - cos_theta, 0.0, 1.0), 5.0);
}

fn fresnel_schlick_roughness(cos_theta: f32, f0: vec3<f32>, roughness: f32) -> vec3<f32> {
    return f0 + (max(vec3<f32>(1.0 - roughness), f0) - f0) * pow(clamp(1.0 - cos_theta, 0.0, 1.0), 5.0);
}

fn apply_geometric_specular_aa(normal: vec3<f32>, roughness: f32) -> f32 {
    let dndx = dpdx(normal);
    let dndy = dpdy(normal);
    let variance = 0.5 * (dot(dndx, dndx) + dot(dndy, dndy));
    let kernel_roughness = clamp(variance, 0.0, 0.25);
    return sqrt(roughness * roughness + kernel_roughness);
}

// ── Substrate multi-lobe evaluation (mirrors pbr.wgsl) ────────────────────
// Roughness is passed in already specular-AA'd: dpdx/dpdy must run in uniform
// control flow, so the caller computes it once before any light loop.

/// Cook-Torrance BRDF x n.l for one lobe.
fn eval_brdf_lobe(
    n: vec3<f32>,
    v: vec3<f32>,
    l: vec3<f32>,
    albedo: vec3<f32>,
    metallic: f32,
    r: f32,
) -> vec3<f32> {
    let n_dot_l = max(dot(n, l), 0.0);
    let n_dot_v = max(dot(n, v), 0.0);
    if (n_dot_l <= 0.0 || n_dot_v <= 0.0) {
        return vec3<f32>(0.0);
    }
    let vl = v + l;
    let vl_sq = dot(vl, vl);
    if (vl_sq < 1.0e-8) {
        return vec3<f32>(0.0);
    }
    let h = vl * inverseSqrt(vl_sq);
    let f0 = mix(vec3<f32>(0.04), albedo, metallic);
    let ndf = distribution_ggx(n, h, r);
    let g = geometry_smith(n, v, l, r);
    let f = fresnel_schlick(max(dot(h, v), 0.0), f0);
    let specular = (ndf * g * f) / max(4.0 * n_dot_v * n_dot_l, 0.0001);
    let kd = (vec3<f32>(1.0) - f) * (1.0 - metallic);
    return (kd * albedo / PI + specular) * n_dot_l;
}

/// Soft fabric sheen (Charlie-like), weight from the material's sheen field.
fn eval_sheen_lobe(n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, sheen_w: f32) -> vec3<f32> {
    if (sheen_w <= 1.0e-4) {
        return vec3<f32>(0.0);
    }
    let vl = v + l;
    let vl_sq = dot(vl, vl);
    if (vl_sq < 1.0e-8) {
        return vec3<f32>(0.0);
    }
    let h = vl * inverseSqrt(vl_sq);
    let n_dot_h = max(dot(n, h), 0.0);
    let n_dot_l = max(dot(n, l), 0.0);
    let sin2 = max(1.0 - n_dot_h * n_dot_h, 0.0);
    let d = pow(sin2, 2.5);
    return vec3<f32>(sheen_w) * d * n_dot_l;
}

/// Weighted Substrate evaluation: base + up to two layers + sheen.
/// lobe_r = (base, layer0, layer1) specular-AA'd roughness.
fn eval_substrate_lit(
    mat: Material,
    n: vec3<f32>,
    v: vec3<f32>,
    l: vec3<f32>,
    albedo: vec3<f32>,
    metallic: f32,
    lobe_r: vec3<f32>,
) -> vec3<f32> {
    let w0 = mat.layer0_params.y;
    let w1 = mat.layer1_params.y;
    let w_base = max(1.0 - w0 - w1, 0.0);
    var out = w_base * eval_brdf_lobe(n, v, l, albedo, metallic, lobe_r.x);
    if (w0 > 1.0e-4) {
        out = out + w0 * eval_brdf_lobe(n, v, l, mat.layer0_color.xyz, mat.layer0_color.w, lobe_r.y);
    }
    if (w1 > 1.0e-4) {
        out = out + w1 * eval_brdf_lobe(n, v, l, mat.layer1_color.xyz, mat.layer1_color.w, lobe_r.z);
    }
    out = out + eval_sheen_lobe(n, v, l, mat.sheen);
    return out;
}

// Clustered Forward Rendering helper functions
fn linearize_depth(ndc_depth: f32, near: f32, far: f32) -> f32 {
    let z_ndc = ndc_depth * 2.0 - 1.0; // Convert from [0, 1] to [-1, 1]
    return (2.0 * near * far) / ((far + near) - z_ndc * (far - near));
}

fn get_depth_slice(linear_depth: f32, cluster_info: ClusterInfo) -> u32 {
    let z_norm = log(linear_depth / cluster_info.near) / cluster_info.depth_scale;
    return min(u32(max(z_norm, 0.0)), cluster_info.depth_slices - 1u);
}

fn cube_face_index(dir: vec3<f32>) -> u32 {
    let ad = abs(dir);
    if (ad.x >= ad.y && ad.x >= ad.z) {
        return select(1u, 0u, dir.x >= 0.0); // NegX : PosX
    }
    if (ad.y >= ad.x && ad.y >= ad.z) {
        return select(3u, 2u, dir.y >= 0.0); // NegY : PosY
    }
    return select(5u, 4u, dir.z >= 0.0);     // NegZ : PosZ
}

fn select_face_matrix(mats: array<mat4x4<f32>, 6>, face: u32) -> mat4x4<f32> {
    switch (face) {
        case 0u: { return mats[0]; }
        case 1u: { return mats[1]; }
        case 2u: { return mats[2]; }
        case 3u: { return mats[3]; }
        case 4u: { return mats[4]; }
        default: { return mats[5]; }
    }
}

fn get_point_light_shadow(light: PointLight, world_pos: vec3<f32>, normal: vec3<f32>) -> f32 {
    if (light.shadow_tile_base == 0xFFFFFFFFu) {
        return 1.0;
    }

    let dir = world_pos - light.position.xyz;
    let face = cube_face_index(dir);
    let shadow_matrix = select_face_matrix(light.shadow_matrices, face);

    let bias_world_pos = world_pos + normal * 0.02;
    let clip = shadow_matrix * vec4<f32>(bias_world_pos, 1.0);
    if (clip.w <= 1.0e-4) {
        return 1.0;
    }
    let ndc = clip.xyz / clip.w;
    let local_uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);

    if (local_uv.x < 0.0 || local_uv.x > 1.0 || local_uv.y < 0.0 || local_uv.y > 1.0 || ndc.z < 0.0 || ndc.z > 1.0) {
        return 1.0;
    }

    let tpa = 16.0;
    let tile_index = light.shadow_tile_base + face;
    let col = f32(tile_index % 16u);
    let row = floor(f32(tile_index) / tpa);
    let inv_tpa = 1.0 / tpa;

    // 5×5 PCF — monolithic look, no grain.
    let texel_atlas = inv_tpa / 512.0; // TILE_PX = 512
    let tile_origin = vec2<f32>(col, row) * inv_tpa;
    var visibility = 0.0;
    for (var y = -2; y <= 2; y = y + 1) {
        for (var x = -2; x <= 2; x = x + 1) {
            var sample_uv = tile_origin + local_uv * inv_tpa
                + vec2<f32>(f32(x), f32(y)) * texel_atlas;
            sample_uv = clamp(
                sample_uv,
                tile_origin + texel_atlas,
                tile_origin + inv_tpa - texel_atlas,
            );
            visibility += textureSampleCompareLevel(
                t_local_shadow_atlas, s_shadow,
                sample_uv,
                ndc.z - 0.002,
            );
        }
    }
    return visibility / 25.0;
}

fn shadow_sample_dither(clip_xy: vec2<f32>) -> f32 {
    let dims = vec2<f32>(textureDimensions(t_blue_noise));
    let noise = textureSample(t_blue_noise, s_blue_noise, clip_xy / dims).r;
    return fract(noise + f32(shader_debug.frame_index % 16u) * 0.61803398875);
}

const SDF_CONE_APERTURE: f32 = 0.25;
const SDF_MAX_CONE_STEPS: u32 = 32u;
const SDF_ATLAS_EXTENT: f32 = 128.0;

fn sdf_load_atlas(coord: vec3<i32>) -> f32 {
    let c = clamp(coord, vec3<i32>(0), vec3<i32>(i32(SDF_ATLAS_EXTENT) - 1));
    // R32Float is non-filterable — use textureLoad (NonFiltering sampler on binding 28).
    return textureLoad(t_sdf_bricks, c, 0).r;
}

fn sdf_sample_page(page: SdfBrickPageGpu, p: vec3<f32>) -> f32 {
    let span = page.world_max.xyz - page.world_min.xyz;
    let local = (p - page.world_min.xyz) / max(span, vec3<f32>(1.0e-6));
    if (any(local < vec3<f32>(0.0)) || any(local > vec3<f32>(1.0))) {
        return 1.0e9;
    }
    let res = page.atlas_origin_res.w;
    let origin = page.atlas_origin_res.xyz;
    let grid = origin + local * res - vec3<f32>(0.5);
    let base = floor(grid);
    let f = grid - base;
    let b = vec3<i32>(base);
    var accum = 0.0;
    for (var z = 0; z < 2; z = z + 1) {
        for (var y = 0; y < 2; y = y + 1) {
            for (var x = 0; x < 2; x = x + 1) {
                let w = select(f.x, 1.0 - f.x, x == 0)
                    * select(f.y, 1.0 - f.y, y == 0)
                    * select(f.z, 1.0 - f.z, z == 0);
                accum = accum + sdf_load_atlas(b + vec3<i32>(x, y, z)) * w;
            }
        }
    }
    return accum;
}

fn sdf_aabb(p: vec3<f32>, bmin: vec3<f32>, bmax: vec3<f32>) -> f32 {
    let c = (bmin + bmax) * 0.5;
    let h = (bmax - bmin) * 0.5;
    let q = abs(p - c) - h;
    return length(max(q, vec3<f32>(0.0))) + min(max(q.x, max(q.y, q.z)), 0.0);
}

fn sdf_sample_world(p: vec3<f32>) -> f32 {
    let count = sdf_scene.atlas_dims.x;
    if (count == 0u) {
        return 1.0e9;
    }
    if (count == 1u) {
        // Single-brick atlases (the Courier level): outside the brick is open sky.
        // Returning the AABB distance here made every sun ray "hit" the page
        // boundary (sd -> 0) and self-occlude.
        let page = sdf_scene.pages[0];
        if (sdf_aabb(p, page.world_min.xyz, page.world_max.xyz) > 0.0) {
            return 1.0e9;
        }
        return sdf_sample_page(page, p);
    }
    var best = 1.0e9;
    for (var i = 0u; i < count; i = i + 1u) {
        let page = sdf_scene.pages[i];
        let d_box = sdf_aabb(p, page.world_min.xyz, page.world_max.xyz);
        if (d_box <= 0.0) {
            best = min(best, sdf_sample_page(page, p));
        } else {
            // Conservative step toward this brick so traces cannot skip pages.
            best = min(best, d_box);
        }
    }
    return best;
}

fn sdf_trace_shadow(world_pos: vec3<f32>, light_dir: vec3<f32>, normal: vec3<f32>) -> vec2<f32> {
    if (sdf_scene.atlas_dims.x == 0u) {
        return vec2<f32>(1.0, 1.0e9);
    }
    let texel = sdf_scene.world_bounds_max_texel.w;
    // Keep bias modest — stacked 2×texel normal + light push caused peter-panning.
    let bias = 0.75 * texel;
    let origin = world_pos + normal * bias;
    let dir = normalize(light_dir);
    let max_dist = length(sdf_scene.world_bounds_max_texel.xyz - sdf_scene.world_bounds_min.xyz);
    let half_tan = tan(0.5 * SDF_CONE_APERTURE);
    let t_min = max(0.5 * texel, 1.0e-4);
    var visibility = 1.0;
    var contact_dist = max_dist;
    var min_sd = 1.0e9;
    var t = t_min;
    for (var step = 0u; step < SDF_MAX_CONE_STEPS; step = step + 1u) {
        if (t >= max_dist) {
            break;
        }
        let p = origin + dir * t;
        let sd = sdf_sample_world(p);
        min_sd = min(min_sd, sd);
        let r = half_tan * t;
        let occ = select(
            clamp((r - sd) / max(r, 1.0e-6), 0.0, 1.0),
            1.0,
            sd <= 0.0,
        );
        let dt = select(
            clamp(abs(sd), t_min, max(r, t_min)),
            t_min,
            sd > 0.0,
        );
        let cov = min(dt / max(r, t_min), 1.0);
        let prev_vis = visibility;
        visibility = visibility * (1.0 - occ * cov);
        if (visibility < prev_vis && contact_dist > t) {
            contact_dist = t;
        }
        if (visibility < 1.0e-3) {
            break;
        }
        t = t + dt;
    }
    if (contact_dist >= max_dist) {
        contact_dist = max(min_sd, 0.0);
    }
    return vec2<f32>(clamp(visibility, 0.0, 1.0), contact_dist);
}

/// Directional shadow factor, mirroring pbr.wgsl's ray-march branch: the screen-space
/// VSM result is NOT used here because the screen trace runs before this pass on the
/// classic-only prepass depth (no VG pixels in it), so its texels under VG surfaces
/// hold the sky/background value. The clipmap ray march reads real geometry.
fn get_dir_shadow(world_pos: vec3<f32>, normal: vec3<f32>, _fb_pos: vec2<f32>) -> f32 {
    if (light_u.soft_shadows != 2u) {
        return 1.0;
    }
    let l_dir = normalize(light_u.dir_direction.xyz);
    let lk = vsm_lookup(world_pos);
    if (lk.valid > 0.5) {
        return vsm_shadow(world_pos, normal, l_dir);
    }
    return 1.0;
}

// ── VSM_SMRT BLOCK (mirrored verbatim from pbr.wgsl — keep in sync) ──────

const VSM_PAGE_VALID: u32 = 0x80000000u;
const VSM_PAGE_PHYS_MASK: u32 = 0x3FFFFFFFu;

/// GPU mirror of one clipmap level (`shadow::vsm_clipmap::VsmLevelGpu`).
struct VsmLevelGpu {
    view_proj: mat4x4<f32>,
    world_half_extent: f32,
    page_table_offset: u32,
    pages_per_side: u32,
    texel_world: f32,
}

/// GPU mirror of `shadow::vsm_clipmap::VsmGpuInfo`.
struct VsmGpuInfo {
    level_count: u32,
    page_px: u32,
    phys_page_count: u32,
    phys_pages_per_side: u32,
    ray_count: u32,
    samples_per_ray: u32,
    source_angle: f32,
    source_radius: f32,
    max_trace_dist: f32,
    _pad0: vec3<f32>,
    levels: array<VsmLevelGpu, 8>,
    page_tables: array<u32, 2048>,
}

fn vsm_ign(p: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715))));
}

struct VsmLookup {
    valid: f32,
    layer: i32,
    pixel: vec2<i32>,
    pixel_f: vec2<f32>,
    receiver_z: f32,
    z_world_per_ndc: f32,
    texel_world: f32,
}

fn vsm_lookup(pos: vec3<f32>) -> VsmLookup {
    var out: VsmLookup;
    out.valid = 0.0;
    out.layer = 0;
    out.pixel = vec2<i32>(0);
    out.pixel_f = vec2<f32>(0.0);
    out.receiver_z = 0.0;
    out.z_world_per_ndc = 1.0;
    out.texel_world = 1.0;

    let count = min(vsm_info.level_count, 8u);
    for (var lv = 0u; lv < count; lv++) {
        let cm = vsm_info.levels[lv];
        let clip = cm.view_proj * vec4<f32>(pos, 1.0);
        if (clip.w <= 1.0e-4) {
            continue;
        }
        let ndc = clip.xyz / clip.w;
        let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
        if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
            continue;
        }
        if (ndc.z < 0.0 || ndc.z > 1.0) {
            continue;
        }

        let pps = f32(cm.pages_per_side);
        let page = min(vec2<u32>(uv * pps), vec2<u32>(cm.pages_per_side - 1u));
        let entry =
            vsm_info.page_tables[cm.page_table_offset + page.y * cm.pages_per_side + page.x];
        if ((entry & VSM_PAGE_VALID) == 0u) {
            continue;
        }

        let phys = entry & VSM_PAGE_PHYS_MASK;
        let page_uv = fract(uv * pps);
        let ppx = f32(vsm_info.page_px);
        let lo = 1.0;
        let hi = ppx - 1.0;
        let pf = lo + clamp(page_uv, vec2<f32>(0.0), vec2<f32>(1.0)) * (hi - lo);

        out.valid = 1.0;
        out.layer = i32(phys);
        out.pixel_f = pf;
        out.pixel = vec2<i32>(i32(pf.x), i32(pf.y));
        out.receiver_z = ndc.z;
        out.z_world_per_ndc = cm.world_half_extent * 4.0;
        out.texel_world = (cm.world_half_extent * 2.0)
            / (pps * f32(vsm_info.page_px));
        return out;
    }
    return out;
}

fn vsm_tap_lit(lk: VsmLookup, pix: vec2<i32>, bias_ndc: f32, min_diff: f32) -> f32 {
    let lo = 1;
    let hi = i32(vsm_info.page_px) - 2;
    // Taps beyond the page interior replicate the edge texel. Returning "lit" here drew
    // bright seams along every page border (wider than the PCF kernel at coarse levels).
    let tap = clamp(pix, vec2<i32>(lo), vec2<i32>(hi));
    let stored = textureLoad(t_vsm_pages, tap, lk.layer, 0).r;
    if (stored > 0.999) {
        return 1.0;
    }
    let occluded = stored < lk.receiver_z - bias_ndc
        && (lk.receiver_z - stored) > min_diff;
    return select(1.0, 0.0, occluded);
}

fn vsm_pcf_bilinear(lk: VsmLookup, bias_ndc: f32, min_diff: f32) -> f32 {
    let f = lk.pixel_f;
    let i0 = vec2<i32>(i32(floor(f.x)), i32(floor(f.y)));
    let a = fract(f);
    let s00 = vsm_tap_lit(lk, i0, bias_ndc, min_diff);
    let s10 = vsm_tap_lit(lk, i0 + vec2<i32>(1, 0), bias_ndc, min_diff);
    let s01 = vsm_tap_lit(lk, i0 + vec2<i32>(0, 1), bias_ndc, min_diff);
    let s11 = vsm_tap_lit(lk, i0 + vec2<i32>(1, 1), bias_ndc, min_diff);
    return mix(mix(s00, s10, a.x), mix(s01, s11, a.x), a.y);
}

fn vsm_pcf_lit(lk: VsmLookup, bias_ndc: f32, spread: f32) -> f32 {
    let min_diff = (1.25 * lk.texel_world) / lk.z_world_per_ndc;
    if (spread <= 1.5) {
        return vsm_pcf_bilinear(lk, bias_ndc, min_diff);
    }
    if (spread <= 2.5) {
        var acc = vsm_pcf_bilinear(lk, bias_ndc, min_diff);
        acc += vsm_tap_lit(lk, vec2<i32>(i32(lk.pixel_f.x), i32(lk.pixel_f.y)) + vec2<i32>(-1, 0), bias_ndc, min_diff);
        acc += vsm_tap_lit(lk, vec2<i32>(i32(lk.pixel_f.x), i32(lk.pixel_f.y)) + vec2<i32>(1, 0), bias_ndc, min_diff);
        acc += vsm_tap_lit(lk, vec2<i32>(i32(lk.pixel_f.x), i32(lk.pixel_f.y)) + vec2<i32>(0, -1), bias_ndc, min_diff);
        acc += vsm_tap_lit(lk, vec2<i32>(i32(lk.pixel_f.x), i32(lk.pixel_f.y)) + vec2<i32>(0, 1), bias_ndc, min_diff);
        return acc / 5.0;
    }
    let sp = max(spread, 1.0);
    var acc = 0.0;
    var wsum = 0.0;
    for (var dy = -1; dy <= 1; dy++) {
        for (var dx = -1; dx <= 1; dx++) {
            let w = f32(2 - abs(dx)) * f32(2 - abs(dy));
            let pf = lk.pixel_f + vec2<f32>(f32(dx), f32(dy)) * sp;
            let i0 = vec2<i32>(i32(floor(pf.x)), i32(floor(pf.y)));
            let a = fract(pf);
            let s00 = vsm_tap_lit(lk, i0, bias_ndc, min_diff);
            let s10 = vsm_tap_lit(lk, i0 + vec2<i32>(1, 0), bias_ndc, min_diff);
            let s01 = vsm_tap_lit(lk, i0 + vec2<i32>(0, 1), bias_ndc, min_diff);
            let s11 = vsm_tap_lit(lk, i0 + vec2<i32>(1, 1), bias_ndc, min_diff);
            acc += mix(mix(s00, s10, a.x), mix(s01, s11, a.x), a.y) * w;
            wsum += w;
        }
    }
    return acc / max(wsum, 1.0);
}

fn vsm_shadow(world_pos: vec3<f32>, normal: vec3<f32>, light_dir: vec3<f32>) -> f32 {
    let count = min(vsm_info.level_count, 8u);
    if (count == 0u) {
        return 1.0;
    }

    let f = normalize(light_dir);
    let up = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(f.y) < 0.99);
    let tangent = normalize(cross(up, f));
    let bitangent = cross(f, tangent);

    let ray_count = clamp(vsm_info.ray_count, 1u, 16u);
    let samples_per_ray = clamp(vsm_info.samples_per_ray, 1u, 16u);
    let tan_source = tan(max(vsm_info.source_angle, 1e-5));

    let jitter = vsm_ign(world_pos.xy + world_pos.zz * 7.31);

    let lk0 = vsm_lookup(world_pos);
    var origin = world_pos;
    if (lk0.valid > 0.5) {
        // Stronger receiver offset on surfaces facing the light (flat-top acne).
        let n_dot_l = max(dot(normalize(normal), f), 0.0);
        let push = lk0.texel_world * mix(0.6, 1.5, n_dot_l);
        origin = world_pos + normalize(normal) * push;
    }

    var sum = 0.0;

    for (var r = 0u; r < ray_count; r++) {
        let u1 = (f32(r) + 0.5 + jitter * 0.5) / f32(ray_count);
        let theta = fract(u1 * 2.39996323 + jitter) * 6.28318530718;
        let radius = tan_source * sqrt(u1);
        let dir = normalize(
            f + (tangent * cos(theta) + bitangent * sin(theta)) * radius,
        );

        var transmittance = 1.0;
        for (var s = 1u; s <= samples_per_ray; s++) {
            if (transmittance < 0.01) {
                break;
            }
            let u = f32(s) / f32(samples_per_ray);
            // Quartic keeps sample 1 at ~1 texel so the umbra attaches to the
            // caster base. Quadratic+min-frac 0.03 started ~20 cm out.
            let dist = max(vsm_info.max_trace_dist * u * u * u * u, lk0.texel_world * 1.5);
            let sp = origin + dir * dist;

            let lk = vsm_lookup(sp);
            if (lk.valid < 0.5) {
                break;
            }

            let slope = sqrt(max(1.0 - abs(dot(normal, f)), 0.0));
            let contact = clamp(1.0 - dist / max(lk.texel_world * 16.0, 1e-4), 0.0, 1.0);
            // Extra bias for near-perpendicular receivers (flat faces → zebra acne).
            let face_on = max(dot(normalize(normal), f), 0.0);
            let bias_ndc = lk.texel_world * (0.45 + 0.60 * slope + 1.0 * face_on)
                * mix(1.0, 0.45, contact) / lk.z_world_per_ndc;
            // Minimum radius of 2 texels so texel stair-steps blend.
            let spread = clamp(dist * tan_source / max(lk.texel_world, 1e-4), 2.0, 8.0);

            let lit = vsm_pcf_lit(lk, bias_ndc, spread);
            let occ = 1.0 - lit;
            if (occ > 0.01) {
                let stored = textureLoad(t_vsm_pages, lk.pixel, lk.layer, 0).r;
                let depth_diff = max((lk.receiver_z - stored) * lk.z_world_per_ndc, 0.0);
                let penumbra = max(vsm_info.source_angle * dist, lk.texel_world);
                let soft = clamp(1.0 - depth_diff / penumbra, 0.0, 1.0);
                transmittance *= mix(1.0, soft, occ);
            }
        }
        sum += transmittance;
    }
    return clamp(sum / f32(ray_count), 0.0, 1.0);
}

// ── End VSM block ─────────────────────────────────────────────────────────

// ── Fullscreen triangle ───────────────────────────────────────────────────

struct FsInput {
    @builtin(position) fb_pos: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> FsInput {
    // Triangle covering the viewport: (-1,-1) (3,-1) (-1,3).
    var p = vec2<f32>(
        f32((vi << 1u) & 2u),
        f32(vi & 2u),
    ) * 2.0 - 1.0;
    var out: FsInput;
    out.fb_pos = vec4<f32>(p, 0.0, 1.0);
    return out;
}

// ── Resolve fragment ──────────────────────────────────────────────────────

// ── GI probe sampling (GI-01 step 5a): same algorithm as pbr.wgsl ────────
// Mirror of gi::oct::oct_encode.
fn oct_encode(n: vec3<f32>) -> vec2<f32> {
    var v = n / max(abs(n.x) + abs(n.y) + abs(n.z), 1.0e-6);
    if (v.y < 0.0) {
        let ox = v.x;
        v.x = (1.0 - abs(v.z)) * select(-1.0, 1.0, ox >= 0.0);
        v.z = (1.0 - abs(ox)) * select(-1.0, 1.0, v.z >= 0.0);
    }
    return clamp(v.xz * 0.5 + 0.5, vec2<f32>(0.0), vec2<f32>(1.0));
}

const GI_INNER_IRR: f32 = 8.0;
const GI_STRIDE_IRR: u32 = 10u;
const GI_INNER_VIS: f32 = 16.0;
const GI_STRIDE_VIS: u32 = 18u;

fn gi_cascade(c: u32) -> GiCascadeGpu {
    if (c == 0u) {
        return gi_grid.cascades[0];
    }
    return gi_grid.cascades[1];
}

fn gi_visibility_bound(moments: vec2<f32>, d: f32) -> f32 {
    if (d <= moments.x) {
        return 1.0;
    }
    let variance = max(moments.y - moments.x * moments.x, 1.0e-4);
    let diff = d - moments.x;
    return variance / (variance + diff * diff);
}

fn gi_tile_fetch(tex: texture_2d<f32>, probe: u32, dir: vec3<f32>, stride: u32, inner: f32) -> vec4<f32> {
    let ppr = gi_grid.probes_per_row;
    let tile = vec2<f32>(f32(probe % ppr), f32(probe / ppr)) * f32(stride);
    let p = tile + 1.0 + oct_encode(dir) * inner - 0.5;
    let i0 = floor(p);
    let f = p - i0;
    let c = vec2<i32>(i0);
    let a = textureLoad(tex, c, 0);
    let b = textureLoad(tex, c + vec2<i32>(1, 0), 0);
    let d = textureLoad(tex, c + vec2<i32>(0, 1), 0);
    let e = textureLoad(tex, c + vec2<i32>(1, 1), 0);
    return mix(mix(a, b, f.x), mix(d, e, f.x), f.y);
}

fn gi_sample_cascade(c: u32, world_pos: vec3<f32>, n: vec3<f32>, v: vec3<f32>) -> vec4<f32> {
    let casc = gi_cascade(c);
    let spacing = casc.origin.w;
    let normal_bias = 0.2 * spacing;
    let biased = world_pos + n * normal_bias + v * (0.8 * normal_bias);
    let g = (biased - casc.origin.xyz) / spacing;
    let base = floor(g);
    let frac = g - base;
    let base_cell = vec3<i32>(base);
    let scroll = casc.scroll.xyz;
    let dims = vec3<i32>(casc.dims.xyz);
    let dims_u = casc.dims.xyz;
    var accum = vec3<f32>(0.0);
    var wsum = 0.0;
    for (var dz = 0; dz < 2; dz = dz + 1) {
        for (var dy = 0; dy < 2; dy = dy + 1) {
            for (var dx = 0; dx < 2; dx = dx + 1) {
                let cell = base_cell + vec3<i32>(dx, dy, dz);
                let rel = cell - scroll;
                if (any(rel < vec3<i32>(0)) || any(rel >= dims)) {
                    continue;
                }
                let slot = ((cell % dims) + dims) % dims;
                let su = vec3<u32>(slot);
                let index = casc.dims.w + su.x + su.y * dims_u.x + su.z * dims_u.x * dims_u.y;
                let probe_pos = casc.origin.xyz + vec3<f32>(cell) * spacing + gi_probe_offset[index].xyz;
                let wx = select(frac.x, 1.0 - frac.x, dx == 0);
                let wy = select(frac.y, 1.0 - frac.y, dy == 0);
                let wz = select(frac.z, 1.0 - frac.z, dz == 0);
                let trilinear = wx * wy * wz;
                let to_probe = probe_pos - world_pos;
                let dir_to_probe = to_probe / max(length(to_probe), 1.0e-5);
                let facing = (dot(dir_to_probe, n) + 1.0) * 0.5;
                // Sharpened backface (spec F3-05): a probe across a thin wall sits
                // sideways from the surface (facing ~0.5); the old facing²+0.2 floor
                // let it contribute ~45% weight. Cubed with a 0.05 floor it is ~17%.
                let backface = facing * facing * facing + 0.05;
                let to_point = biased - probe_pos;
                let dist = length(to_point);
                let vis_dir = to_point / max(dist, 1.0e-5);
                let moments = gi_tile_fetch(t_gi_visibility, index, vis_dir, GI_STRIDE_VIS, GI_INNER_VIS).rg;
                let visibility = gi_visibility_bound(moments, dist);
                let seg_vis = select(1.0, 0.02, gi_segment_occluded(probe_pos, biased));
                let w = trilinear * backface * max(visibility, 1.0e-3) * seg_vis;
                let stored = gi_tile_fetch(t_gi_irradiance, index, n, GI_STRIDE_IRR, GI_INNER_IRR).rgb;
                accum = accum + pow(max(stored, vec3<f32>(0.0)), vec3<f32>(5.0)) * w;
                wsum = wsum + w;
            }
        }
    }
    return vec4<f32>(accum, wsum);
}

fn max_component(v: vec3<f32>) -> f32 {
    return max(v.x, max(v.y, v.z));
}

fn gi_irradiance(world_pos: vec3<f32>, n: vec3<f32>, v: vec3<f32>) -> vec3<f32> {
    if (gi_grid.enabled == 0u) {
        return vec3<f32>(0.0);
    }
    let fine = gi_cascade(0u);
    let coarse = gi_cascade(1u);
    let fine_size = vec3<f32>(fine.dims.xyz) * fine.origin.w;
    let fine_min = fine.origin.xyz + vec3<f32>(fine.scroll.xyz) * fine.origin.w;
    let fine_edge = max_component(abs(world_pos - (fine_min + fine_size * 0.5)) / (fine_size * 0.5));
    let coarse_size = vec3<f32>(coarse.dims.xyz) * coarse.origin.w;
    let coarse_min = coarse.origin.xyz + vec3<f32>(coarse.scroll.xyz) * coarse.origin.w;
    let coarse_edge = max_component(abs(world_pos - (coarse_min + coarse_size * 0.5)) / (coarse_size * 0.5));

    let fine_inside = fine_edge < 1.0;
    let coarse_inside = gi_grid.cascade_count > 1u && coarse_edge < 1.0;
    var f_sum = vec4<f32>(0.0);
    if (fine_inside) {
        f_sum = gi_sample_cascade(0u, world_pos, n, v);
    }
    var c_sum = vec4<f32>(0.0);
    if (coarse_inside) {
        c_sum = gi_sample_cascade(1u, world_pos, n, v);
    }
    let f_ok = fine_inside && f_sum.w > 1.0e-5;
    let c_ok = coarse_inside && c_sum.w > 1.0e-5;
    var fade = 1.0;
    if (f_ok) {
        fade = clamp((fine_edge - 0.85) / 0.15, 0.0, 1.0);
    }
    let w_f = select(0.0, 1.0 - fade, f_ok);
    let w_c = select(0.0, fade, c_ok);
    let total = w_f + w_c;
    if (total < 1.0e-5) {
        return vec3<f32>(0.0);
    }
    let fa = select(vec3<f32>(0.0), f_sum.rgb / max(f_sum.w, 1.0e-5), f_ok);
    let ca = select(vec3<f32>(0.0), c_sum.rgb / max(c_sum.w, 1.0e-5), c_ok);
    return (fa * w_f + ca * w_c) / total;
}

@fragment
fn fs_main(in: FsInput) -> @location(0) vec4<f32> {
    let dims = vec2<i32>(textureDimensions(t_vis_id));
    let px = vec2<i32>(in.fb_pos.xy);

    // UV in sampling space (v=0 at bottom), matching how the forward pass
    // samples SSAO/IBL textures.
    let uv01 = vec2<f32>(in.fb_pos.xy) / vec2<f32>(textureDimensions(t_depth));
    let sample_uv = vec2<f32>(uv01.x, 1.0 - uv01.y);

    let id = textureLoad(t_vis_id, px, 0).r;
    let depth_raw = textureLoad(t_depth, px, 0);

    if (id == SENTINEL || depth_raw >= 1.0) {
        discard; // background or never-rasterized pixel: keep prior color
    }

    let inst_idx = id >> 16u;
    if (inst_idx >= arrayLength(&vg_instances)) {
        discard; // defensive: stale ID buffer vs shrunk instance list
    }
    let inst = vg_instances[inst_idx];

    // One material per asset ⇒ every meshlet of the instance shares it.
    if (inst.meshlet_offset >= arrayLength(&meshlets)) {
        discard;
    }
    let m_idx = meshlets[inst.meshlet_offset].material_index;

    // Fallback material for out-of-range indices instead of nuking pixels.
    var mat: Material;
    mat.base_color = vec4<f32>(0.8, 0.8, 0.8, 1.0);
    mat.emissive = vec4<f32>(0.0);
    mat.metallic = 0.0;
    mat.roughness = 1.0;
    mat.flags = 0u;
    if (m_idx < arrayLength(&vg_materials)) {
        mat = vg_materials[m_idx];
    }

    // Material-level shading only (see header note): no texture branches.
    let albedo = mat.base_color.rgb;
    var n = normalize(textureLoad(t_vis_nd, px, 0).xyz);

    var metallic = mat.metallic;
    var roughness = clamp(mat.roughness, 0.05, 1.0);
    let spec_roughness = apply_geometric_specular_aa(n, roughness);
    let lobe_r = vec3<f32>(
        spec_roughness,
        apply_geometric_specular_aa(n, clamp(mat.layer0_params.x, 0.05, 1.0)),
        apply_geometric_specular_aa(n, clamp(mat.layer1_params.x, 0.05, 1.0)),
    );

    // ── World-position reconstruction ────────────────────────────────────
    let ndc = vec3<f32>(uv01.x * 2.0 - 1.0, (1.0 - uv01.y) * 2.0 - 1.0, depth_raw);
    let view_pos = camera.inv_proj * vec4<f32>(ndc, 1.0);
    if (abs(view_pos.w) < 1.0e-8) {
        return vec4<f32>(0.0, 0.0, 0.0, mat.base_color.a);
    }
    let world_pos = (camera.inv_view * vec4<f32>(view_pos.xyz / view_pos.w, 1.0)).xyz;

    let v = normalize(camera.camera_pos.xyz - world_pos);
    let n_dot_v = max(dot(n, v), 0.0001);
    let f0 = mix(vec3<f32>(0.04), albedo, metallic);

    // --- DEBUG VISUALIZATION OVERLAY (parity with forward pass) ---
    if (shader_debug.debug_viz_mode == 1u) {
        let cluster_x = u32(in.fb_pos.x / 16.0);
        let cluster_y = u32(in.fb_pos.y / 16.0);
        let view_pos_dbg = camera.view * vec4<f32>(world_pos, 1.0);
        let view_z_dbg = max(-view_pos_dbg.z, cluster_info.near);
        let cluster_z = get_depth_slice(view_z_dbg, cluster_info);
        let cluster_idx_flat = cluster_x + cluster_y * cluster_info.clusters_x + cluster_z * cluster_info.clusters_x * cluster_info.clusters_y;
        let color_val = f32(cluster_idx_flat % 128u) / 127.0;
        return vec4<f32>(color_val, color_val * 0.5, 0.0, 1.0);
    } else if (shader_debug.debug_viz_mode == 2u) {
        let view_z = -(camera.view * vec4<f32>(world_pos, 1.0)).z;
        let s = get_dir_shadow(world_pos, n, in.fb_pos.xy);
        return vec4<f32>(s, s, s, 1.0);
    }

    var shadow = 1.0;
    var lo = vec3<f32>(0.0);

    // --- Directional Light ---
    {
        let l = normalize(light_u.dir_direction.xyz);
        let n_dot_l = max(dot(n, l), 0.0);
        let view_z = -(camera.view * vec4<f32>(world_pos, 1.0)).z;
        let dir_shadow = get_dir_shadow(world_pos, n, in.fb_pos.xy);
        let sdf_result = sdf_trace_shadow(world_pos, l, n);
        // pbr parity blend: SDF cone for near contact, clipmap ray march elsewhere
        // (carries dynamic casters fox/coins; the screen-space VSM texture is not
        // used because VG pixels are absent from its classic-only prepass).
        let blend = smoothstep(0.0, 0.3, sdf_result.y);
        shadow = mix(sdf_result.x, dir_shadow, blend);
        if (n_dot_l > 0.0) {
            let radiance = light_u.dir_color.rgb * light_u.dir_color.w;
            lo += eval_substrate_lit(mat, n, v, l, albedo, metallic, lobe_r) * radiance * shadow;
        }
    }

    // --- Point Lights (Clustered Forward Rendering) ---
    let cluster_x = u32(in.fb_pos.x / 16.0);
    let cluster_y = u32(in.fb_pos.y / 16.0);

    let view_pos_cluster = camera.view * vec4<f32>(world_pos, 1.0);
    let view_z_cluster = max(-view_pos_cluster.z, cluster_info.near);
    let cluster_z = get_depth_slice(view_z_cluster, cluster_info);

    if (cluster_x < cluster_info.clusters_x && cluster_y < cluster_info.clusters_y && cluster_z < cluster_info.depth_slices) {
        let cluster_idx = cluster_x + cluster_y * cluster_info.clusters_x + cluster_z * cluster_info.clusters_x * cluster_info.clusters_y;

        let cluster_meta = cluster_metadata[cluster_idx];
        let light_count = arrayLength(&point_lights);
        let index_count = arrayLength(&cluster_light_indices);
        let n_cluster = min(cluster_meta.count, 256u);

        for (var i = 0u; i < n_cluster; i = i + 1u) {
            let idx_pos = cluster_meta.offset + i;
            if (idx_pos >= index_count) { break; }
            let light_idx = cluster_light_indices[idx_pos];
            if (light_idx >= light_count) { continue; }
            let light = point_lights[light_idx];

            let p_pos = light.position.xyz;
            let p_color = light.color.rgb;
            let p_intensity = light.intensity;
            let p_radius = light.radius;

            let l = normalize(p_pos - world_pos);
            let dist = length(p_pos - world_pos);

            let attenuation = 1.0 / (dist * dist + 1.0) * (1.0 - smoothstep(0.0, p_radius, dist));
            let radiance = p_color * p_intensity;

            let p_shadow = get_point_light_shadow(light, world_pos, n);
            let n_dot_l = max(dot(n, l), 0.0);
            if (n_dot_l > 0.0) {
                lo += eval_substrate_lit(mat, n, v, l, albedo, metallic, lobe_r) * radiance * attenuation * p_shadow;
            }
        }
    }

    // --- Ambient IBL ---
    let kS_ibl = fresnel_schlick_roughness(n_dot_v, f0, spec_roughness);
    let kD_ibl = (vec3<f32>(1.0) - kS_ibl) * (1.0 - metallic);

    var irradiance = vec3<f32>(0.0);
    var prefiltered_color = vec3<f32>(0.0);
    var env_brdf = vec2<f32>(0.0, 0.0);
    let r = reflect(-v, n);
    if (shader_debug.ibl_enabled != 0u) {
        irradiance = textureSample(t_irradiance, s_ibl, n).rgb;
        prefiltered_color = textureSampleLevel(t_prefiltered, s_ibl, r, spec_roughness * 4.0).rgb;
        env_brdf = textureSample(t_brdf_lut, s_ibl, vec2<f32>(n_dot_v, spec_roughness)).rg;
    }
    let diffuse_ibl = irradiance * albedo;
    let specular_ibl = prefiltered_color * (kS_ibl * env_brdf.x + env_brdf.y);

    // GTAO runs on the classic-only prepass: VG texels have no GBuffer surface
    // there, so its AO around classic occluders (the fox) is garbage — a dark
    // fox-shaped halo on VG cubes. VG surfaces get contact grounding from the
    // SDF term instead; AO stays off for them.
    let ao = 1.0;

    let ambient_factor = light_u.ambient.w;

    // Substrate layer IBL (weighted diffuse-ish contribution), mirrors pbr.wgsl.
    var substrate_ibl = vec3<f32>(0.0);
    let w0 = mat.layer0_params.y;
    let w1 = mat.layer1_params.y;
    if (w0 > 1.0e-4 && shader_debug.ibl_enabled != 0u) {
        let a0 = mat.layer0_color.xyz;
        let m0 = mat.layer0_color.w;
        let r0 = clamp(mat.layer0_params.x, 0.05, 1.0);
        let f0_0 = mix(vec3<f32>(0.04), a0, m0);
        let ks0 = fresnel_schlick_roughness(n_dot_v, f0_0, r0);
        let kd0 = (vec3<f32>(1.0) - ks0) * (1.0 - m0);
        let pre0 = textureSampleLevel(t_prefiltered, s_ibl, r, r0 * 4.0).rgb;
        let brdf0 = textureSample(t_brdf_lut, s_ibl, vec2<f32>(n_dot_v, r0)).rg;
        substrate_ibl = substrate_ibl + w0 * (kd0 * irradiance * a0 + pre0 * (ks0 * brdf0.x + brdf0.y));
    }
    if (w1 > 1.0e-4 && shader_debug.ibl_enabled != 0u) {
        let a1 = mat.layer1_color.xyz;
        let m1 = mat.layer1_color.w;
        let r1 = clamp(mat.layer1_params.x, 0.05, 1.0);
        let f0_1 = mix(vec3<f32>(0.04), a1, m1);
        let ks1 = fresnel_schlick_roughness(n_dot_v, f0_1, r1);
        let kd1 = (vec3<f32>(1.0) - ks1) * (1.0 - m1);
        let pre1 = textureSampleLevel(t_prefiltered, s_ibl, r, r1 * 4.0).rgb;
        let brdf1 = textureSample(t_brdf_lut, s_ibl, vec2<f32>(n_dot_v, r1)).rg;
        substrate_ibl = substrate_ibl + w1 * (kd1 * irradiance * a1 + pre1 * (ks1 * brdf1.x + brdf1.y));
    }
    let w_base = max(1.0 - w0 - w1, 0.0);

    let gi_diffuse = gi_irradiance(world_pos, n, v) * albedo / PI;
    let ambient = (w_base * (kD_ibl * diffuse_ibl + specular_ibl) + substrate_ibl + gi_diffuse) * ambient_factor * ao + light_u.ambient.xyz * albedo * ao;
    let color = ambient + lo + mat.emissive.rgb;
    return vec4<f32>(sanitize_hdr(color), mat.base_color.a);
}
