//! Shader loading: compile-time [`include_str!`] with optional runtime hot-reload.
//!
//! Every built-in shader lives as a real `.wgsl` file under
//! `crates/redox_render/shaders/` and is embedded into the binary at compile
//! time via the `*_WGSL` constants below — a default build never touches the
//! filesystem for shaders.
//!
//! With the `shader-hot-reload` feature enabled, [`load`] reads the `.wgsl`
//! file from disk at runtime instead, falling back to the embedded copy when
//! the file is missing or unreadable.
//!
//! With the feature on, [`create_shader_module`] also resolves the embedded `*_WGSL`
//! constants to their on-disk files, so restarting the app picks up WGSL edits without
//! `cargo build`. [`ShaderWatcher`] detects saves while the app runs and reports WGSL
//! errors immediately. Pipelines are not rebuilt live: restart to see the change.

pub mod slang;
pub mod watch;
pub use slang::{SlangCompileOptions, SlangCompiler, SlangOutput, SlangTarget};
pub use watch::{ShaderReloadReport, ShaderWatcher};

/// Source of `forward.wgsl`.
pub const FORWARD_WGSL: &str = include_str!("../../shaders/forward.wgsl");
/// Source of `material_surface.wgsl`: shared material types and `material_surface` (MAT-01).
pub const MATERIAL_SURFACE_WGSL: &str = include_str!("../../shaders/material_surface.wgsl");
/// Source of `pbr.wgsl` alone (without the material surface prelude).
#[cfg_attr(not(feature = "shader-hot-reload"), allow(dead_code))]
const PBR_BODY_WGSL: &str = include_str!("../../shaders/pbr.wgsl");
/// Source of `reflection_probe.wgsl`: probe table types and parallax lookup (RFL-01).
#[cfg_attr(not(feature = "shader-hot-reload"), allow(dead_code))]
const REFLECTION_PROBE_WGSL: &str = include_str!("../../shaders/reflection_probe.wgsl");
/// Full `pbr.wgsl` module: the material surface prelude, the probe helpers, then the pass shader.
pub const PBR_WGSL: &str = concat!(
    include_str!("../../shaders/material_surface.wgsl"),
    "\n",
    include_str!("../../shaders/reflection_probe.wgsl"),
    "\n",
    include_str!("../../shaders/pbr.wgsl"),
);
/// Source of `shadow.wgsl`.
pub const SHADOW_WGSL: &str = include_str!("../../shaders/shadow.wgsl");
/// Source of `normal.wgsl`.
pub const NORMAL_WGSL: &str = include_str!("../../shaders/normal.wgsl");
/// Source of `gtao.wgsl`.
pub const GTAO_WGSL: &str = include_str!("../../shaders/gtao.wgsl");
/// Source of `gtao_blur.wgsl`.
pub const GTAO_BLUR_WGSL: &str = include_str!("../../shaders/gtao_blur.wgsl");
/// Source of `gtao_upsample.wgsl`.
pub const GTAO_UPSAMPLE_WGSL: &str = include_str!("../../shaders/gtao_upsample.wgsl");
/// Source of `vsm_shadow_trace.wgsl`.
pub const VSM_SHADOW_TRACE_WGSL: &str = include_str!("../../shaders/vsm_shadow_trace.wgsl");
/// Source of `vsm_shadow_temporal.wgsl`.
pub const VSM_SHADOW_TEMPORAL_WGSL: &str = include_str!("../../shaders/vsm_shadow_temporal.wgsl");
/// Source of `velocity.wgsl`.
pub const VELOCITY_WGSL: &str = include_str!("../../shaders/velocity.wgsl");
/// Source of `object_velocity.wgsl`.
pub const OBJECT_VELOCITY_WGSL: &str = include_str!("../../shaders/object_velocity.wgsl");
/// Source of `taa.wgsl`.
pub const TAA_WGSL: &str = include_str!("../../shaders/taa.wgsl");
/// Source of `motion_blur_tiles.wgsl`: velocity tile maxima for motion blur spreading (PST-03).
pub const MOTION_BLUR_TILES_WGSL: &str = include_str!("../../shaders/motion_blur_tiles.wgsl");
/// Source of `msaa_resolve.wgsl`.
pub const MSAA_RESOLVE_WGSL: &str = include_str!("../../shaders/msaa_resolve.wgsl");
/// Source of `frame_debug.wgsl`: quadrant view of HDR, depth, normals and post.
pub const FRAME_DEBUG_WGSL: &str = include_str!("../../shaders/frame_debug.wgsl");
/// Source of `tone_mapping.wgsl`.
pub const TONE_MAPPING_WGSL: &str = include_str!("../../shaders/tone_mapping.wgsl");
/// Source of `equirect_to_cube.wgsl`.
pub const EQUIRECT_TO_CUBE_WGSL: &str = include_str!("../../shaders/equirect_to_cube.wgsl");
/// Source of `irradiance_convolution.wgsl`.
pub const IRRADIANCE_CONVOLUTION_WGSL: &str =
    include_str!("../../shaders/irradiance_convolution.wgsl");
/// Source of `prefilter_convolution.wgsl`.
pub const PREFILTER_CONVOLUTION_WGSL: &str =
    include_str!("../../shaders/prefilter_convolution.wgsl");
/// Source of `brdf_lut.wgsl`.
pub const BRDF_LUT_WGSL: &str = include_str!("../../shaders/brdf_lut.wgsl");
/// Source of `debug_lines.wgsl`.
pub const DEBUG_LINES_WGSL: &str = include_str!("../../shaders/debug_lines.wgsl");
/// Source of `vg.wgsl`.
pub const VG_WGSL: &str = include_str!("../../shaders/vg.wgsl");
/// Source of `vg_vis.wgsl`.
pub const VG_VIS_WGSL: &str = include_str!("../../shaders/vg_vis.wgsl");
/// Source of `vg_resolve.wgsl`.
pub const VG_RESOLVE_WGSL: &str = include_str!("../../shaders/vg_resolve.wgsl");
/// Source of `hdr_copy.wgsl` (linear HDR capture present, spec F3-08).
pub const HDR_COPY_WGSL: &str = include_str!("../../shaders/hdr_copy.wgsl");
/// Source of `vg_shadow.wgsl`.
pub const VG_SHADOW_WGSL: &str = include_str!("../../shaders/vg_shadow.wgsl");
/// Source of `vg_cull.wgsl`.
/// Shared culling helpers of the VG compute shaders (see `vg_common.wgsl`).
pub const VG_COMMON_WGSL: &str = include_str!("../../shaders/vg_common.wgsl");

/// Body of `vg_cull.wgsl`, without the shared helpers (hot-reload only).
#[cfg_attr(not(feature = "shader-hot-reload"), allow(dead_code))]
const VG_CULL_BODY_WGSL: &str = include_str!("../../shaders/vg_cull.wgsl");

/// Source of `vg_cull.wgsl` with the shared helpers in front.
pub const VG_CULL_WGSL: &str = concat!(
    include_str!("../../shaders/vg_common.wgsl"),
    include_str!("../../shaders/vg_cull.wgsl"),
);

/// DAG cluster traversal (VG-02); `vg_common.wgsl` is concatenated in front of it.
pub const VG_DAG_TRAVERSE_WGSL: &str = concat!(
    include_str!("../../shaders/vg_common.wgsl"),
    include_str!("../../shaders/vg_dag_traverse.wgsl"),
);
/// Source of `hiz_copy.wgsl`.
pub const HIZ_COPY_WGSL: &str = include_str!("../../shaders/hiz_copy.wgsl");
/// Source of `hlod_choose.wgsl` (GPU screen-size measurement of HLOD cells, F3-02).
pub const HLOD_CHOOSE_WGSL: &str = include_str!("../../shaders/hlod_choose.wgsl");
/// Source of `card_mips.wgsl` (radiance atlas mip chain, spec F3-06).
pub const CARD_MIPS_WGSL: &str = include_str!("../../shaders/card_mips.wgsl");
/// Source of `hiz_downsample.wgsl`.
pub const HIZ_DOWNSAMPLE_WGSL: &str = include_str!("../../shaders/hiz_downsample.wgsl");
/// Source of `vertex_compressed.wgsl`.
pub const VERTEX_COMPRESSED_WGSL: &str = include_str!("../../shaders/vertex_compressed.wgsl");
/// Source of `skybox.wgsl`.
pub const SKYBOX_WGSL: &str = include_str!("../../shaders/skybox.wgsl");
/// Shared atmosphere prelude (SKY-02).
pub const SKY_COMMON_WGSL: &str = include_str!("../../shaders/sky_common.wgsl");
/// Planetary parameter mappings prelude (SKY-02).
pub const SKY_LOOKUP_WGSL: &str = include_str!("../../shaders/sky_lookup.wgsl");
/// `sky_transmittance.wgsl` with the common prelude in front.
pub const SKY_TRANSMITTANCE_WGSL: &str = concat!(
    include_str!("../../shaders/sky_common.wgsl"),
    "\n",
    include_str!("../../shaders/sky_transmittance.wgsl")
);
/// `sky_multiscatter.wgsl` with common + lookup preludes in front.
pub const SKY_MULTISCATTER_WGSL: &str = concat!(
    include_str!("../../shaders/sky_common.wgsl"),
    "\n",
    include_str!("../../shaders/sky_lookup.wgsl"),
    "\n",
    include_str!("../../shaders/sky_multiscatter.wgsl")
);
/// `sky_view.wgsl` with common + lookup preludes in front.
pub const SKY_VIEW_WGSL: &str = concat!(
    include_str!("../../shaders/sky_common.wgsl"),
    "\n",
    include_str!("../../shaders/sky_lookup.wgsl"),
    "\n",
    include_str!("../../shaders/sky_view.wgsl")
);
/// `sky_cube.wgsl` with common + lookup preludes in front.
pub const SKY_CUBE_WGSL: &str = concat!(
    include_str!("../../shaders/sky_common.wgsl"),
    "\n",
    include_str!("../../shaders/sky_lookup.wgsl"),
    "\n",
    include_str!("../../shaders/sky_cube.wgsl")
);
/// `sky.wgsl` (atmosphere composite pass) with common + lookup preludes in front.
pub const SKY_WGSL: &str = concat!(
    include_str!("../../shaders/sky_common.wgsl"),
    "\n",
    include_str!("../../shaders/sky_lookup.wgsl"),
    "\n",
    include_str!("../../shaders/sky.wgsl")
);
#[cfg_attr(not(feature = "shader-hot-reload"), allow(dead_code))]
const SKY_TRANSMITTANCE_BODY_WGSL: &str = include_str!("../../shaders/sky_transmittance.wgsl");
#[cfg_attr(not(feature = "shader-hot-reload"), allow(dead_code))]
const SKY_MULTISCATTER_BODY_WGSL: &str = include_str!("../../shaders/sky_multiscatter.wgsl");
#[cfg_attr(not(feature = "shader-hot-reload"), allow(dead_code))]
const SKY_VIEW_BODY_WGSL: &str = include_str!("../../shaders/sky_view.wgsl");
#[cfg_attr(not(feature = "shader-hot-reload"), allow(dead_code))]
const SKY_CUBE_BODY_WGSL: &str = include_str!("../../shaders/sky_cube.wgsl");
#[cfg_attr(not(feature = "shader-hot-reload"), allow(dead_code))]
const SKY_BODY_WGSL: &str = include_str!("../../shaders/sky.wgsl");
/// Source of `vsm_depth.wgsl`.
pub const VSM_DEPTH_WGSL: &str = include_str!("../../shaders/vsm_depth.wgsl");
/// Source of `vsm_depth_masked.wgsl`.
pub const VSM_DEPTH_MASKED_WGSL: &str = include_str!("../../shaders/vsm_depth_masked.wgsl");
/// Source of `shadow_masked.wgsl`.
pub const SHADOW_MASKED_WGSL: &str = include_str!("../../shaders/shadow_masked.wgsl");
/// Source of `vsm_visibility.wgsl`.
pub const VSM_VISIBILITY_WGSL: &str = include_str!("../../shaders/vsm_visibility.wgsl");
/// Source of `vsm_request.wgsl`.
pub const VSM_REQUEST_WGSL: &str = include_str!("../../shaders/vsm_request.wgsl");
/// Source of `scatter_light.wgsl`.
pub const SCATTER_LIGHT_WGSL: &str = include_str!("../../shaders/scatter_light.wgsl");
/// Source of `bloom.wgsl`.
pub const BLOOM_WGSL: &str = include_str!("../../shaders/bloom.wgsl");
/// Source of `cluster_cull_lights.wgsl`.
pub const CLUSTER_CULL_LIGHTS_WGSL: &str = include_str!("../../shaders/cluster_cull_lights.wgsl");
/// Source of `forward_cull.wgsl` (GPU frustum cull of forward instances, F2-04).
pub const FORWARD_CULL_WGSL: &str = include_str!("../../shaders/forward_cull.wgsl");
/// Source of `particle_sim.wgsl`.
pub const PARTICLE_SIM_WGSL: &str = include_str!("../../shaders/particle_sim.wgsl");
/// Source of `particle_billboard.wgsl`.
pub const PARTICLE_BILLBOARD_WGSL: &str = include_str!("../../shaders/particle_billboard.wgsl");
/// Source of `skin_compute.wgsl`.
pub const SKIN_COMPUTE_WGSL: &str = include_str!("../../shaders/skin_compute.wgsl");
/// Source of `gi_card_light.wgsl` (surface card lighting, GI-02), with `gi_common.wgsl` in front.
pub const GI_CARD_LIGHT_WGSL: &str = concat!(
    include_str!("../../shaders/gi_common.wgsl"),
    include_str!("../../shaders/gi_card_light.wgsl"),
);
/// Source of `gi_trace.wgsl` (global SDF probe ray trace), with the shared `gi_common.wgsl` in front.
pub const GI_TRACE_WGSL: &str = concat!(
    include_str!("../../shaders/gi_common.wgsl"),
    include_str!("../../shaders/gi_trace.wgsl"),
);
/// Source of `gi_reflect.wgsl` (rough reflections from the GI cache, GI-04), with `gi_common.wgsl` in front.
pub const GI_REFLECT_WGSL: &str = concat!(
    include_str!("../../shaders/gi_common.wgsl"),
    include_str!("../../shaders/gi_reflect.wgsl"),
);
/// Shared GI helpers (previous-frame irradiance, card projection), in front of GI shaders.
#[cfg_attr(not(feature = "shader-hot-reload"), allow(dead_code))]
const GI_COMMON_WGSL: &str = include_str!("../../shaders/gi_common.wgsl");
#[cfg_attr(not(feature = "shader-hot-reload"), allow(dead_code))]
const GI_TRACE_BODY_WGSL: &str = include_str!("../../shaders/gi_trace.wgsl");
#[cfg_attr(not(feature = "shader-hot-reload"), allow(dead_code))]
const GI_CARD_LIGHT_BODY_WGSL: &str = include_str!("../../shaders/gi_card_light.wgsl");
#[cfg_attr(not(feature = "shader-hot-reload"), allow(dead_code))]
const GI_REFLECT_BODY_WGSL: &str = include_str!("../../shaders/gi_reflect.wgsl");
#[cfg_attr(not(feature = "shader-hot-reload"), allow(dead_code))]
const VG_DAG_TRAVERSE_BODY_WGSL: &str = include_str!("../../shaders/vg_dag_traverse.wgsl");
/// Source of `gi_relocate.wgsl` (probe relocation out of geometry).
pub const GI_RELOCATE_WGSL: &str = include_str!("../../shaders/gi_relocate.wgsl");
/// Source of `gi_update.wgsl` (probe atlas irradiance and visibility update).
pub const GI_UPDATE_WGSL: &str = include_str!("../../shaders/gi_update.wgsl");
/// Source of `smaa/edge.wgsl`.
pub const SMAA_EDGE_WGSL: &str = include_str!("../../shaders/smaa/edge.wgsl");
/// Source of `smaa/blend_weights.wgsl`.
pub const SMAA_BLEND_WGSL: &str = include_str!("../../shaders/smaa/blend_weights.wgsl");
/// Source of `smaa/neighborhood.wgsl`.
pub const SMAA_NEIGHBORHOOD_WGSL: &str = include_str!("../../shaders/smaa/neighborhood.wgsl");
/// Source of `bloom_composite.wgsl`.
pub const BLOOM_COMPOSITE_WGSL: &str = include_str!("../../shaders/bloom_composite.wgsl");
/// Source of `dof.wgsl`.
pub const DOF_WGSL: &str = include_str!("../../shaders/dof.wgsl");
/// Source of `motion_blur.wgsl`.
pub const MOTION_BLUR_WGSL: &str = include_str!("../../shaders/motion_blur.wgsl");
/// Source of `fog.wgsl`.
pub const FOG_WGSL: &str = include_str!("../../shaders/fog.wgsl");
/// Source of `fog_composite.wgsl`.
pub const FOG_COMPOSITE_WGSL: &str = include_str!("../../shaders/fog_composite.wgsl");
/// Source of `fog_inject.wgsl`.
pub const FOG_INJECT_WGSL: &str = include_str!("../../shaders/fog_inject.wgsl");
/// Source of `fog_integrate.wgsl`.
pub const FOG_INTEGRATE_WGSL: &str = include_str!("../../shaders/fog_integrate.wgsl");
/// Source of `foliage_cull.wgsl`.
pub const FOLIAGE_CULL_WGSL: &str = include_str!("../../shaders/foliage_cull.wgsl");
/// Source of `gi_reflect_apply.wgsl`.
pub const GI_REFLECT_APPLY_WGSL: &str = include_str!("../../shaders/gi_reflect_apply.wgsl");
/// Source of `ssr.wgsl`.
pub const SSR_WGSL: &str = include_str!("../../shaders/ssr.wgsl");
/// Source of `sss_blur.wgsl`.
pub const SSS_BLUR_WGSL: &str = include_str!("../../shaders/sss_blur.wgsl");

/// Every embedded shader: (file stem, path relative to `shaders/`, embedded source).
///
/// Single source of truth for [`fallback`], [`load`], [`embedded_stem`] and [`ShaderWatcher`].
const EMBEDDED: &[(&str, &str, &str)] = &[
    ("forward", "forward.wgsl", FORWARD_WGSL),
    ("pbr", "pbr.wgsl", PBR_WGSL),
    (
        "material_surface",
        "material_surface.wgsl",
        MATERIAL_SURFACE_WGSL,
    ),
    ("shadow", "shadow.wgsl", SHADOW_WGSL),
    ("shadow_masked", "shadow_masked.wgsl", SHADOW_MASKED_WGSL),
    ("normal", "normal.wgsl", NORMAL_WGSL),
    ("gtao", "gtao.wgsl", GTAO_WGSL),
    ("gtao_blur", "gtao_blur.wgsl", GTAO_BLUR_WGSL),
    ("gtao_upsample", "gtao_upsample.wgsl", GTAO_UPSAMPLE_WGSL),
    (
        "vsm_shadow_trace",
        "vsm_shadow_trace.wgsl",
        VSM_SHADOW_TRACE_WGSL,
    ),
    (
        "vsm_shadow_temporal",
        "vsm_shadow_temporal.wgsl",
        VSM_SHADOW_TEMPORAL_WGSL,
    ),
    ("velocity", "velocity.wgsl", VELOCITY_WGSL),
    (
        "object_velocity",
        "object_velocity.wgsl",
        OBJECT_VELOCITY_WGSL,
    ),
    ("taa", "taa.wgsl", TAA_WGSL),
    (
        "motion_blur_tiles",
        "motion_blur_tiles.wgsl",
        MOTION_BLUR_TILES_WGSL,
    ),
    ("msaa_resolve", "msaa_resolve.wgsl", MSAA_RESOLVE_WGSL),
    ("frame_debug", "frame_debug.wgsl", FRAME_DEBUG_WGSL),
    ("tone_mapping", "tone_mapping.wgsl", TONE_MAPPING_WGSL),
    (
        "equirect_to_cube",
        "equirect_to_cube.wgsl",
        EQUIRECT_TO_CUBE_WGSL,
    ),
    (
        "irradiance_convolution",
        "irradiance_convolution.wgsl",
        IRRADIANCE_CONVOLUTION_WGSL,
    ),
    (
        "prefilter_convolution",
        "prefilter_convolution.wgsl",
        PREFILTER_CONVOLUTION_WGSL,
    ),
    ("brdf_lut", "brdf_lut.wgsl", BRDF_LUT_WGSL),
    ("debug_lines", "debug_lines.wgsl", DEBUG_LINES_WGSL),
    ("vg", "vg.wgsl", VG_WGSL),
    ("vg_vis", "vg_vis.wgsl", VG_VIS_WGSL),
    ("vg_resolve", "vg_resolve.wgsl", VG_RESOLVE_WGSL),
    ("hdr_copy", "hdr_copy.wgsl", HDR_COPY_WGSL),
    ("vg_shadow", "vg_shadow.wgsl", VG_SHADOW_WGSL),
    ("vg_cull", "vg_cull.wgsl", VG_CULL_WGSL),
    ("hiz_copy", "hiz_copy.wgsl", HIZ_COPY_WGSL),
    ("hlod_choose", "hlod_choose.wgsl", HLOD_CHOOSE_WGSL),
    ("card_mips", "card_mips.wgsl", CARD_MIPS_WGSL),
    ("hiz_downsample", "hiz_downsample.wgsl", HIZ_DOWNSAMPLE_WGSL),
    (
        "vertex_compressed",
        "vertex_compressed.wgsl",
        VERTEX_COMPRESSED_WGSL,
    ),
    ("skybox", "skybox.wgsl", SKYBOX_WGSL),
    ("vsm_depth", "vsm_depth.wgsl", VSM_DEPTH_WGSL),
    (
        "vsm_depth_masked",
        "vsm_depth_masked.wgsl",
        VSM_DEPTH_MASKED_WGSL,
    ),
    ("vsm_visibility", "vsm_visibility.wgsl", VSM_VISIBILITY_WGSL),
    ("vsm_request", "vsm_request.wgsl", VSM_REQUEST_WGSL),
    ("scatter_light", "scatter_light.wgsl", SCATTER_LIGHT_WGSL),
    ("bloom", "bloom.wgsl", BLOOM_WGSL),
    (
        "cluster_cull_lights",
        "cluster_cull_lights.wgsl",
        CLUSTER_CULL_LIGHTS_WGSL,
    ),
    ("forward_cull", "forward_cull.wgsl", FORWARD_CULL_WGSL),
    ("particle_sim", "particle_sim.wgsl", PARTICLE_SIM_WGSL),
    (
        "particle_billboard",
        "particle_billboard.wgsl",
        PARTICLE_BILLBOARD_WGSL,
    ),
    ("skin_compute", "skin_compute.wgsl", SKIN_COMPUTE_WGSL),
    ("gi_trace", "gi_trace.wgsl", GI_TRACE_WGSL),
    ("gi_card_light", "gi_card_light.wgsl", GI_CARD_LIGHT_WGSL),
    ("gi_update", "gi_update.wgsl", GI_UPDATE_WGSL),
    ("gi_relocate", "gi_relocate.wgsl", GI_RELOCATE_WGSL),
    ("smaa_edge", "smaa/edge.wgsl", SMAA_EDGE_WGSL),
    ("smaa_blend", "smaa/blend_weights.wgsl", SMAA_BLEND_WGSL),
    (
        "smaa_neighborhood",
        "smaa/neighborhood.wgsl",
        SMAA_NEIGHBORHOOD_WGSL,
    ),
    ("gi_reflect", "gi_reflect.wgsl", GI_REFLECT_WGSL),
    (
        "vg_dag_traverse",
        "vg_dag_traverse.wgsl",
        VG_DAG_TRAVERSE_WGSL,
    ),
    ("gi_common", "gi_common.wgsl", GI_COMMON_WGSL),
    ("vg_common", "vg_common.wgsl", VG_COMMON_WGSL),
    (
        "reflection_probe",
        "reflection_probe.wgsl",
        REFLECTION_PROBE_WGSL,
    ),
    (
        "bloom_composite",
        "bloom_composite.wgsl",
        BLOOM_COMPOSITE_WGSL,
    ),
    ("dof", "dof.wgsl", DOF_WGSL),
    ("motion_blur", "motion_blur.wgsl", MOTION_BLUR_WGSL),
    ("fog", "fog.wgsl", FOG_WGSL),
    ("fog_composite", "fog_composite.wgsl", FOG_COMPOSITE_WGSL),
    ("fog_inject", "fog_inject.wgsl", FOG_INJECT_WGSL),
    ("fog_integrate", "fog_integrate.wgsl", FOG_INTEGRATE_WGSL),
    ("foliage_cull", "foliage_cull.wgsl", FOLIAGE_CULL_WGSL),
    (
        "gi_reflect_apply",
        "gi_reflect_apply.wgsl",
        GI_REFLECT_APPLY_WGSL,
    ),
    ("ssr", "ssr.wgsl", SSR_WGSL),
    ("sss_blur", "sss_blur.wgsl", SSS_BLUR_WGSL),
    ("sky_common", "sky_common.wgsl", SKY_COMMON_WGSL),
    ("sky_lookup", "sky_lookup.wgsl", SKY_LOOKUP_WGSL),
    (
        "sky_transmittance",
        "sky_transmittance.wgsl",
        SKY_TRANSMITTANCE_WGSL,
    ),
    (
        "sky_multiscatter",
        "sky_multiscatter.wgsl",
        SKY_MULTISCATTER_WGSL,
    ),
    ("sky_view", "sky_view.wgsl", SKY_VIEW_WGSL),
    ("sky_cube", "sky_cube.wgsl", SKY_CUBE_WGSL),
    ("sky", "sky.wgsl", SKY_WGSL),
];

/// Shaders that are compiled with the shared compressed-vertex decode prelude.
const WITH_VERTEX_DECODE: &[&str] = &[
    "pbr",
    "shadow",
    "shadow_masked",
    "normal",
    "object_velocity",
    "vg",
    "vg_vis",
    "vg_shadow",
    "vsm_depth",
    "vsm_depth_masked",
];

/// Compile-time copy of a shader, keyed by file stem (e.g. `"pbr"` -> [`PBR_WGSL`]).
/// Unknown names yield an empty source; wgpu rejects it with a clear label at module creation.
#[cfg_attr(not(feature = "shader-hot-reload"), allow(unused))]
pub fn fallback(name: &str) -> &'static str {
    EMBEDDED
        .iter()
        .find(|(stem, _, _)| *stem == name)
        .map_or("", |(_, _, src)| *src)
}

/// File stem of the embedded shader whose source is exactly `src`, so callers that only
/// hold the `*_WGSL` constant can find the file behind it. Compared by content: `const`
/// strings are not guaranteed to share one address across use sites.
pub fn embedded_stem(src: &str) -> Option<&'static str> {
    EMBEDDED
        .iter()
        .find(|(_, _, embedded)| embedded.len() == src.len() && *embedded == src)
        .map(|(stem, _, _)| *stem)
}

/// Whether `stem` is built together with the compressed-vertex decode prelude.
pub fn needs_vertex_decode(stem: &str) -> bool {
    WITH_VERTEX_DECODE.contains(&stem)
}

/// Directory holding the `.wgsl` sources, relative to the crate manifest.
pub(crate) fn shaders_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("shaders")
}

/// Disk parts `(relative path, embedded fallback)` of assembled shaders, in join
/// order with `"\n"`. Shared by [`load`] and the watcher's `read`.
fn assembly_parts(name: &str) -> Option<&'static [(&'static str, &'static str)]> {
    match name {
        "pbr" => Some(&[
            ("material_surface.wgsl", MATERIAL_SURFACE_WGSL),
            ("reflection_probe.wgsl", REFLECTION_PROBE_WGSL),
            ("pbr.wgsl", PBR_BODY_WGSL),
        ]),
        "gi_trace" => Some(&[
            ("gi_common.wgsl", GI_COMMON_WGSL),
            ("gi_trace.wgsl", GI_TRACE_BODY_WGSL),
        ]),
        "gi_card_light" => Some(&[
            ("gi_common.wgsl", GI_COMMON_WGSL),
            ("gi_card_light.wgsl", GI_CARD_LIGHT_BODY_WGSL),
        ]),
        "gi_reflect" => Some(&[
            ("gi_common.wgsl", GI_COMMON_WGSL),
            ("gi_reflect.wgsl", GI_REFLECT_BODY_WGSL),
        ]),
        "vg_cull" => Some(&[
            ("vg_common.wgsl", VG_COMMON_WGSL),
            ("vg_cull.wgsl", VG_CULL_BODY_WGSL),
        ]),
        "vg_dag_traverse" => Some(&[
            ("vg_common.wgsl", VG_COMMON_WGSL),
            ("vg_dag_traverse.wgsl", VG_DAG_TRAVERSE_BODY_WGSL),
        ]),
        "sky_transmittance" => Some(&[
            ("sky_common.wgsl", SKY_COMMON_WGSL),
            ("sky_transmittance.wgsl", SKY_TRANSMITTANCE_BODY_WGSL),
        ]),
        "sky_multiscatter" => Some(&[
            ("sky_common.wgsl", SKY_COMMON_WGSL),
            ("sky_lookup.wgsl", SKY_LOOKUP_WGSL),
            ("sky_multiscatter.wgsl", SKY_MULTISCATTER_BODY_WGSL),
        ]),
        "sky_view" => Some(&[
            ("sky_common.wgsl", SKY_COMMON_WGSL),
            ("sky_lookup.wgsl", SKY_LOOKUP_WGSL),
            ("sky_view.wgsl", SKY_VIEW_BODY_WGSL),
        ]),
        "sky_cube" => Some(&[
            ("sky_common.wgsl", SKY_COMMON_WGSL),
            ("sky_lookup.wgsl", SKY_LOOKUP_WGSL),
            ("sky_cube.wgsl", SKY_CUBE_BODY_WGSL),
        ]),
        "sky" => Some(&[
            ("sky_common.wgsl", SKY_COMMON_WGSL),
            ("sky_lookup.wgsl", SKY_LOOKUP_WGSL),
            ("sky.wgsl", SKY_BODY_WGSL),
        ]),
        _ => None,
    }
}

/// Load a shader by file stem (e.g. `"pbr"`).
///
/// With `shader-hot-reload`: read `shaders/<path>.wgsl` from disk so an edited shader is
/// picked up without recompiling; fall back to the embedded copy if the file is unreadable.
///
/// Without the feature: return the embedded copy (zero I/O).
#[cfg(feature = "shader-hot-reload")]
pub fn load(name: &str) -> String {
    if let Some(parts) = assembly_parts(name) {
        return parts
            .iter()
            .map(|(rel, embedded)| read_part(rel, embedded))
            .collect::<Vec<_>>()
            .join("\n");
    }
    if name == "pbr" {
        // `pbr` is built from two files; see [`PBR_WGSL`].
        return [
            read_part("material_surface.wgsl", MATERIAL_SURFACE_WGSL),
            read_part("reflection_probe.wgsl", REFLECTION_PROBE_WGSL),
            read_part("pbr.wgsl", PBR_BODY_WGSL),
        ]
        .join("\n");
    }
    if name == "gi_trace" || name == "gi_card_light" {
        // GI shaders are built from the shared GI helpers and their body; see [`GI_TRACE_WGSL`].
        let body = if name == "gi_trace" {
            read_part("gi_trace.wgsl", GI_TRACE_BODY_WGSL)
        } else {
            read_part("gi_card_light.wgsl", GI_CARD_LIGHT_BODY_WGSL)
        };
        return [read_part("gi_common.wgsl", GI_COMMON_WGSL), body].join(
            "
",
        );
    }
    if name == "vg_cull" {
        // `vg_cull` needs the shared helpers in front of its body (see `VG_CULL_WGSL`).
        return [
            read_part("vg_common.wgsl", VG_COMMON_WGSL),
            read_part("vg_cull.wgsl", VG_CULL_BODY_WGSL),
        ]
        .join("\n");
    }
    EMBEDDED
        .iter()
        .find(|(stem, _, _)| *stem == name)
        .and_then(|(_, rel, _)| std::fs::read_to_string(shaders_dir().join(rel)).ok())
        .unwrap_or_else(|| fallback(name).to_string())
}

/// On-disk text of `shaders/<rel>`, or `embedded` when the file cannot be read.
#[cfg(feature = "shader-hot-reload")]
fn read_part(rel: &str, embedded: &str) -> String {
    std::fs::read_to_string(shaders_dir().join(rel)).unwrap_or_else(|_| embedded.to_string())
}

/// Load a shader by file stem (see hot-reload variant).
#[cfg(not(feature = "shader-hot-reload"))]
pub fn load(name: &str) -> &'static str {
    fallback(name)
}

/// Current source of shader `name` as an owned string: the on-disk text under
/// `shader-hot-reload`, the embedded copy otherwise. For templates that splice a shader
/// file into generated text (material graphs), where `create_shader_module`'s resolve
/// cannot reach.
pub fn current_source(name: &str) -> String {
    load(name).to_string()
}

/// Source to compile for `src`: with `shader-hot-reload`, the on-disk version of an embedded
/// shader (so restarting the app picks up WGSL edits without `cargo build`); otherwise `src`.
#[cfg(feature = "shader-hot-reload")]
fn resolve_source(src: &str) -> std::borrow::Cow<'_, str> {
    match embedded_stem(src) {
        Some(stem) => std::borrow::Cow::Owned(load(stem)),
        None => std::borrow::Cow::Borrowed(src),
    }
}

#[cfg(not(feature = "shader-hot-reload"))]
fn resolve_source(src: &str) -> std::borrow::Cow<'_, str> {
    std::borrow::Cow::Borrowed(src)
}

/// Creates a `wgpu::ShaderModule` from WGSL source code.
pub fn create_shader_module(
    device: &wgpu::Device,
    label: &str,
    source: &str,
) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(resolve_source(source)),
    })
}

/// Prepends shared compressed-vertex decode helpers to a pass shader.
///
/// WGSL requires `enable ...;` directives before every other item, so they are hoisted
/// above the prelude.
pub fn shader_with_vertex_decode(source: &str) -> String {
    let (enables, body): (Vec<&str>, Vec<&str>) = source
        .lines()
        .partition(|l| l.trim_start().starts_with("enable "));
    format!(
        "{}\n{}\n{}",
        enables.join("\n"),
        resolve_source(VERTEX_COMPRESSED_WGSL),
        body.join("\n")
    )
}

/// Creates a shader module with compressed-vertex decode helpers included.
pub fn create_shader_with_vertex_decode(
    device: &wgpu::Device,
    label: &str,
    source: &str,
) -> wgpu::ShaderModule {
    create_shader_module(
        device,
        label,
        &shader_with_vertex_decode(&resolve_source(source)),
    )
}

#[cfg(test)]
mod tests {
    fn validate_wgsl(label: &str, source: &str) {
        let module = naga::front::wgsl::parse_str(source)
            .unwrap_or_else(|e| panic!("{label}: parse failed: {e}"));
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        );
        validator
            .validate(&module)
            .unwrap_or_else(|e| panic!("{label}: validation failed: {e:?}"));
    }

    #[test]
    fn embedded_table_matches_files_and_constants() {
        for (stem, rel, src) in super::EMBEDDED {
            assert!(!src.is_empty(), "{stem}: embedded source is empty");
            assert!(
                super::shaders_dir().join(rel).is_file(),
                "{stem}: {rel} missing on disk"
            );
            assert_eq!(
                super::embedded_stem(src),
                Some(*stem),
                "{stem}: content lookup"
            );
        }
        // Reverse direction (F2-10): every .wgsl on disk is embedded, so the watcher
        // sees all of them. Only `smaa/` holds shaders below the top level today.
        let mut disk = std::collections::BTreeSet::new();
        let mut stack = vec![(super::shaders_dir(), String::new())];
        while let Some((dir, prefix)) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                if path.is_dir() {
                    if prefix.is_empty() && name == "smaa" {
                        stack.push((path, format!("{name}/")));
                    }
                } else if name.ends_with(".wgsl") {
                    disk.insert(format!("{prefix}{name}"));
                }
            }
        }
        let embedded: std::collections::BTreeSet<&str> =
            super::EMBEDDED.iter().map(|(_, rel, _)| *rel).collect();
        let disk_refs: std::collections::BTreeSet<&str> = disk.iter().map(String::as_str).collect();
        assert_eq!(
            disk_refs, embedded,
            "every .wgsl file must be embedded (and vice versa)"
        );
    }

    #[test]
    fn embedded_stem_ignores_foreign_sources() {
        assert_eq!(super::embedded_stem("fn main() {}"), None);
        assert_eq!(super::embedded_stem(super::PBR_WGSL), Some("pbr"));
        assert_eq!(super::embedded_stem(super::SKY_WGSL), Some("sky"));
        assert_eq!(
            super::embedded_stem(super::GI_REFLECT_WGSL),
            Some("gi_reflect")
        );
        assert_eq!(
            super::embedded_stem(super::VG_DAG_TRAVERSE_WGSL),
            Some("vg_dag_traverse")
        );
    }

    #[test]
    fn vertex_decode_list_names_real_shaders() {
        for stem in super::WITH_VERTEX_DECODE {
            assert!(
                !super::fallback(stem).is_empty(),
                "{stem} is not an embedded shader"
            );
        }
    }

    #[test]
    fn all_embedded_shaders_validate() {
        let with_decode = [
            ("pbr", super::PBR_WGSL),
            ("shadow", super::SHADOW_WGSL),
            ("normal", super::NORMAL_WGSL),
            ("object_velocity", super::OBJECT_VELOCITY_WGSL),
            ("vg", super::VG_WGSL),
            ("vg_vis", super::VG_VIS_WGSL),
            ("vg_shadow", super::VG_SHADOW_WGSL),
            ("vsm_depth", super::VSM_DEPTH_WGSL),
            ("shadow_masked", super::SHADOW_MASKED_WGSL),
            ("vsm_depth_masked", super::VSM_DEPTH_MASKED_WGSL),
        ];
        for (name, src) in with_decode {
            validate_wgsl(name, &super::shader_with_vertex_decode(src));
        }

        let standalone = [
            ("gtao", super::GTAO_WGSL),
            ("gtao_blur", super::GTAO_BLUR_WGSL),
            ("gtao_upsample", super::GTAO_UPSAMPLE_WGSL),
            ("velocity", super::VELOCITY_WGSL),
            ("taa", super::TAA_WGSL),
            ("motion_blur_tiles", super::MOTION_BLUR_TILES_WGSL),
            ("msaa_resolve", super::MSAA_RESOLVE_WGSL),
            ("frame_debug", super::FRAME_DEBUG_WGSL),
            ("tone_mapping", super::TONE_MAPPING_WGSL),
            ("debug_lines", super::DEBUG_LINES_WGSL),
            ("vg_resolve", super::VG_RESOLVE_WGSL),
            ("vg_cull", super::VG_CULL_WGSL),
            ("vg_dag_traverse", super::VG_DAG_TRAVERSE_WGSL),
            ("hiz_copy", super::HIZ_COPY_WGSL),
            ("hlod_choose", super::HLOD_CHOOSE_WGSL),
            ("card_mips", super::CARD_MIPS_WGSL),
            ("hiz_downsample", super::HIZ_DOWNSAMPLE_WGSL),
            ("skybox", super::SKYBOX_WGSL),
            ("vsm_visibility", super::VSM_VISIBILITY_WGSL),
            ("vsm_request", super::VSM_REQUEST_WGSL),
            ("scatter_light", super::SCATTER_LIGHT_WGSL),
            ("bloom", super::BLOOM_WGSL),
            ("cluster_cull_lights", super::CLUSTER_CULL_LIGHTS_WGSL),
            ("particle_sim", super::PARTICLE_SIM_WGSL),
            ("particle_billboard", super::PARTICLE_BILLBOARD_WGSL),
            ("skin_compute", super::SKIN_COMPUTE_WGSL),
            ("gi_trace", super::GI_TRACE_WGSL),
            ("gi_reflect", super::GI_REFLECT_WGSL),
            ("gi_card_light", super::GI_CARD_LIGHT_WGSL),
            ("gi_update", super::GI_UPDATE_WGSL),
            ("gi_relocate", super::GI_RELOCATE_WGSL),
            ("smaa_edge", super::SMAA_EDGE_WGSL),
            ("smaa_blend", super::SMAA_BLEND_WGSL),
            ("smaa_neighborhood", super::SMAA_NEIGHBORHOOD_WGSL),
            ("bloom_composite", super::BLOOM_COMPOSITE_WGSL),
            ("dof", super::DOF_WGSL),
            ("motion_blur", super::MOTION_BLUR_WGSL),
            ("fog", super::FOG_WGSL),
            ("fog_composite", super::FOG_COMPOSITE_WGSL),
            ("fog_inject", super::FOG_INJECT_WGSL),
            ("fog_integrate", super::FOG_INTEGRATE_WGSL),
            ("foliage_cull", super::FOLIAGE_CULL_WGSL),
            ("gi_reflect_apply", super::GI_REFLECT_APPLY_WGSL),
            ("ssr", super::SSR_WGSL),
            ("sss_blur", super::SSS_BLUR_WGSL),
            ("sky_transmittance", super::SKY_TRANSMITTANCE_WGSL),
            ("sky_multiscatter", super::SKY_MULTISCATTER_WGSL),
            ("sky_view", super::SKY_VIEW_WGSL),
            ("sky_cube", super::SKY_CUBE_WGSL),
            ("sky", super::SKY_WGSL),
        ];
        for (name, src) in standalone {
            validate_wgsl(name, src);
        }
    }
}
