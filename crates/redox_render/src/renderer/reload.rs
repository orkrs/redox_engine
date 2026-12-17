//! Rebuilding pipelines after a shader edit, without restarting.
//!
//! Pass objects only depend on the device and a few formats, and wgpu treats bind group layouts
//! with equal entries as compatible, so existing bind groups keep working with a rebuilt
//! pipeline. With the `shader-hot-reload` feature the new pipelines compile the edited files
//! from disk; without it they are rebuilt from the embedded sources (no visible change).

use super::*;

/// Poll interval of [`ShaderHotReload`].
const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(500);

/// Watches the shader sources and reloads the passes of shaders that were edited and still compile.
///
/// Call [`Self::update`] once per frame. Builds with the `shader-hot-reload` feature compile the
/// edited files; without it the rebuilt passes use the embedded sources (nothing visibly changes).
pub struct ShaderHotReload {
    watcher: crate::shader::watch::ShaderWatcher,
    last_poll: std::time::Instant,
}

impl ShaderHotReload {
    /// Watches the crate's `shaders/` directory.
    pub fn new() -> Self {
        Self {
            watcher: crate::shader::watch::ShaderWatcher::new(),
            last_poll: std::time::Instant::now(),
        }
    }

    /// At most twice a second: validates edited shaders and reloads the passes of those that
    /// compile. Returns the rebuilt passes (empty most frames).
    pub fn update(&mut self, renderer: &mut Renderer) -> Vec<ReloadablePass> {
        if self.last_poll.elapsed() < POLL_INTERVAL {
            return Vec::new();
        }
        self.last_poll = std::time::Instant::now();
        let reports = self.watcher.poll(&renderer.device);
        let good: Vec<&str> = reports
            .iter()
            .filter(|r| r.error.is_none())
            .map(|r| r.name.as_str())
            .collect();
        renderer.reload_shaders(&good)
    }
}

impl Default for ShaderHotReload {
    fn default() -> Self {
        Self::new()
    }
}

/// Passes that [`Renderer::reload_shaders`] can rebuild.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReloadablePass {
    /// Forward PBR and the transparent pass built on it.
    Pbr,
    /// Directional shadow depth.
    Shadow,
    /// Normals prepass.
    Normal,
    /// GTAO trace, blur and upsample.
    Ssao,
    /// Screen-space VSM shadow trace and temporal filter.
    VsmShadow,
    /// ScatterLight point-light path.
    ScatterLight,
    /// Bloom.
    Bloom,
    /// MSAA resolve.
    MsaaResolve,
    /// TAA resolve.
    Taa,
    /// Velocity.
    Velocity,
    /// Debug lines.
    DebugLines,
    /// Tone mapping, the LDR variant and the sharpening present pipeline.
    Tonemap,
    /// Virtual geometry visibility, resolve and shadow raster passes.
    VirtualGeometry,
    /// Hi-Z pyramid build (copy + downsample).
    HiZ,
    /// VSM page depth raster.
    VsmDepth,
    /// Masked (alpha-tested) shadow + VSM depth rasters.
    MaskedShadow,
    /// SMAA edge/blend/neighborhood passes.
    Smaa,
    /// GPU skinning compute pipeline.
    Skinning,
    /// GPU cluster-light cull dispatch.
    ClusterCull,
    /// VG GPU-cull dispatch.
    VgCull,
    /// Frame-debug quadrant overlay (lazily created; reload drops it).
    FrameDebug,
    /// Post-chain effects (SSR, SSS, DoF, motion blur, fog, GI reflect apply).
    PostFx,
    /// GI probe trace/card-light/relocate/atlas update pipelines.
    Gi,
    /// GI cache reflection trace pipeline (output texture preserved).
    GiReflect,
    /// Skybox cubemap pass (keeps the procedural sky, rebuilds its pass too).
    Skybox,
    /// Procedural atmosphere composite pass (LUTs re-baked when their shaders change).
    SkyAtmosphere,
    /// GPU particle simulation + billboard draw pipelines.
    Particles,
    /// VG DAG traversal pipelines.
    DagTraversal,
    /// IBL convolution processor + regenerated maps from the owned cubemap.
    Ibl,
}

impl ReloadablePass {
    /// The pass built from the shader with file stem `stem`, if it can be rebuilt.
    pub fn for_shader(stem: &str) -> Option<Self> {
        Some(match stem {
            "pbr" | "forward" | "material_surface" => Self::Pbr,
            "shadow" => Self::Shadow,
            "normal" => Self::Normal,
            "gtao" | "gtao_blur" | "gtao_upsample" => Self::Ssao,
            "vsm_shadow_trace" | "vsm_shadow_temporal" => Self::VsmShadow,
            "scatter_light" => Self::ScatterLight,
            "bloom" | "bloom_composite" => Self::Bloom,
            "msaa_resolve" => Self::MsaaResolve,
            "taa" => Self::Taa,
            "velocity" | "object_velocity" => Self::Velocity,
            "debug_lines" => Self::DebugLines,
            "tone_mapping" => Self::Tonemap,
            "vg_vis" | "vg_resolve" | "vg_shadow" | "vertex_compressed" => Self::VirtualGeometry,
            "hiz_copy" | "hiz_downsample" => Self::HiZ,
            "vsm_depth" => Self::VsmDepth,
            "vsm_depth_masked" | "shadow_masked" => Self::MaskedShadow,
            "smaa_edge" | "smaa_blend" | "smaa_neighborhood" => Self::Smaa,
            "skin_compute" => Self::Skinning,
            "cluster_cull_lights" => Self::ClusterCull,
            "vg_cull" => Self::VgCull,
            "frame_debug" => Self::FrameDebug,
            "ssr" | "sss_blur" | "dof" | "motion_blur" | "motion_blur_tiles" | "fog"
            | "fog_composite" | "fog_inject" | "fog_integrate" | "gi_reflect_apply" => Self::PostFx,
            "gi_trace" | "gi_card_light" | "gi_relocate" | "gi_update" | "gi_common" => Self::Gi,
            "gi_reflect" => Self::GiReflect,
            "skybox" => Self::Skybox,
            "sky" | "sky_view" | "sky_cube" | "sky_transmittance" | "sky_multiscatter"
            | "sky_common" | "sky_lookup" => Self::SkyAtmosphere,
            "particle_sim" | "particle_billboard" => Self::Particles,
            "vg_dag_traverse" => Self::DagTraversal,
            "equirect_to_cube"
            | "irradiance_convolution"
            | "prefilter_convolution"
            | "brdf_lut" => Self::Ibl,
            _ => return None,
        })
    }
}

impl Renderer {
    /// Rebuilds the passes behind the shaders in `stems` (file stems such as `"pbr"`, as reported
    /// by [`ShaderWatcher`](crate::shader::watch::ShaderWatcher)). Returns the passes that were
    /// rebuilt; unknown stems and shaders of passes that cannot be rebuilt are skipped.
    ///
    /// A broken shader makes wgpu report a validation error as usual, so check the file with
    /// `ShaderWatcher::poll` first and only reload shaders that compile.
    pub fn reload_shaders(&mut self, stems: &[&str]) -> Vec<ReloadablePass> {
        let mut passes: Vec<ReloadablePass> = stems
            .iter()
            .filter_map(|s| ReloadablePass::for_shader(s))
            .collect();
        passes.sort_by_key(|p| *p as u8);
        passes.dedup();

        let sky_transmittance = stems
            .iter()
            .any(|s| matches!(*s, "sky_transmittance" | "sky_common"));
        let sky_multiscatter = sky_transmittance
            || stems
                .iter()
                .any(|s| matches!(*s, "sky_multiscatter" | "sky_common" | "sky_lookup"));

        let hdr = wgpu::TextureFormat::Rgba16Float;
        let msaa = self.msaa_sample_count;
        for pass in &passes {
            match pass {
                ReloadablePass::Pbr => {
                    self.pbr_pass = PbrPass::new(&self.device, hdr, msaa);
                    self.transparent_pass =
                        TransparentPass::new(&self.device, &self.pbr_pass, hdr, msaa);
                    self.matgraphs
                        .rebuild_pipelines(&self.device, &self.pbr_pass);
                }
                ReloadablePass::Shadow => self.shadow_pass = ShadowPass::new(&self.device),
                ReloadablePass::Normal => {
                    self.normal_pass = NormalPass::new(
                        &self.device,
                        wgpu::TextureFormat::Rgba16Float,
                        &self.pbr_pass.material_bgl,
                    );
                }
                ReloadablePass::Ssao => self.ssao_pass = SSAOPass::new(&self.device, &self.queue),
                ReloadablePass::VsmShadow => {
                    self.vsm_shadow_pass = VsmShadowPass::new(&self.device)
                }
                ReloadablePass::ScatterLight => {
                    self.scatter_light_pass = ScatterLightPass::new(&self.device, hdr);
                }
                ReloadablePass::Bloom => self.bloom_pass = BloomPass::new(&self.device, hdr),
                ReloadablePass::MsaaResolve => {
                    self.msaa_resolve_pass = MsaaResolvePass::new(&self.device, hdr);
                    self.msaa_resolve_pass.set_sample_count(&self.queue, msaa);
                }
                ReloadablePass::Taa => self.taa_pass = TaaPass::new(&self.device, &self.queue, hdr),
                ReloadablePass::Velocity => self.velocity_pass = VelocityPass::new(&self.device),
                ReloadablePass::Tonemap => {
                    let surface = self.config.format;
                    self.tone_mapping_pipeline =
                        create_tone_mapping_pipeline(&self.device, surface);
                    self.tone_mapping_ldr_pipeline =
                        create_tone_mapping_pipeline(&self.device, wgpu::TextureFormat::Rgba8Unorm);
                    self.rcas_present_pipeline =
                        create_rcas_present_pipeline(&self.device, surface);
                }
                ReloadablePass::VirtualGeometry => {
                    let depth = crate::pass::forward::DEPTH_FORMAT;
                    self.vg_vis_pass =
                        VgVisPass::new(&self.device, &self.pbr_pass.frame_bgl, depth);
                    self.vg_resolve_pass = VgResolvePass::new(
                        &self.device,
                        hdr,
                        &self.pbr_pass.frame_bgl,
                        &self.pbr_pass.scene_bgl,
                        msaa,
                    );
                    self.matgraphs.clear_vg_pipelines();
                    self.vg_shadow_pass = VgShadowPass::new(&self.device, SHADOW_FORMAT);
                }
                ReloadablePass::DebugLines => {
                    self.debug_lines_pass =
                        DebugLinesPass::new(&self.device, &self.shared_layouts.camera_bgl, msaa);
                }
                ReloadablePass::HiZ => {
                    self.hiz = crate::virtual_geometry::hiz::HiZPyramid::new(
                        &self.device,
                        self.hiz.width,
                        self.hiz.height,
                    );
                }
                ReloadablePass::VsmDepth => {
                    self.vsm_depth_pass =
                        crate::shadow::depth_pass::VsmDepthPass::new(&self.device);
                }
                ReloadablePass::MaskedShadow => {
                    self.masked_shadow = crate::shadow::masked::MaskedShadow::new(
                        &self.device,
                        &self.shadow_pass.bind_group_layout,
                        &self.shadow_pass.model_bgl,
                        &self.vsm_depth_pass.bind_group_layout,
                        &self.pbr_pass.material_bgl,
                    );
                }
                ReloadablePass::Smaa => {
                    self.smaa_pass = SmaaPass::new(&self.device, &self.queue);
                    self.smaa_pass
                        .resize(&self.device, self.config.width, self.config.height);
                }
                ReloadablePass::Skinning => {
                    if let Some(pipeline) = self.skin_pipeline.get_mut() {
                        *pipeline = crate::skinning_gpu::SkinPipeline::new(&self.device);
                    }
                }
                ReloadablePass::ClusterCull => {
                    self.cluster_manager.rebuild_gpu_cull(&self.device);
                }
                ReloadablePass::VgCull => {
                    if let Some(vg) = self.vg_system.as_mut() {
                        vg.rebuild_gpu_cull(&self.device);
                    }
                }
                ReloadablePass::FrameDebug => {
                    self.frame_debug.reset_gpu();
                }
                ReloadablePass::PostFx => {
                    let hdr = self.hdr_view.clone();
                    let depth = self.depth_view.clone();
                    let normal = self.normal_view.clone();
                    let history = [
                        self.taa_history_view[0].clone(),
                        self.taa_history_view[1].clone(),
                    ];
                    let velocity = self.taa_velocity_view.clone();
                    let surface = self.material_surface_view.clone();
                    let reflect = self.gi_reflect.view().clone();
                    let bloom = self.bloom_mip_views[0].clone();
                    let vsm_pages = self.vsm_pages_array_view.clone();
                    self.post_fx.rebuild_effect_passes(
                        &self.device,
                        &PostFxInputs {
                            hdr_view: &hdr,
                            history_views: [&history[0], &history[1]],
                            velocity_view: &velocity,
                            depth_view: &depth,
                            normal_view: &normal,
                            surface_view: &surface,
                            diffuse_view: &self.diffuse_view,
                            reflect_view: &reflect,
                            bloom_view: &bloom,
                            tone_pipeline: &self.tone_mapping_pipeline,
                            tone_uniform: &self.tonemap_uniform_buffer,
                            sampler: &self.hdr_sampler,
                            vsm_info: &self.vsm_info_buffer,
                            vsm_pages: &vsm_pages,
                        },
                    );
                }
                ReloadablePass::Gi => {
                    self.gi_probes.rebuild_tracer(&self.device);
                    self.gi_probes.rebuild_card_light(&self.device);
                    self.gi_probes.rebuild_relocator(&self.device);
                    self.gi_probes.rebuild_atlas_pipelines(&self.device);
                }
                ReloadablePass::GiReflect => {
                    self.gi_reflect.rebuild_pipeline(&self.device);
                }
                ReloadablePass::Skybox => {
                    if let Some(skybox) = self.skybox_pass.as_mut() {
                        skybox.rebuild(
                            &self.device,
                            &self.camera_buffer,
                            &self.ibl_resource.environment_view,
                            &self.ibl_processor.sampler,
                            hdr,
                            msaa,
                        );
                    }
                }
                ReloadablePass::SkyAtmosphere => {
                    if let Some(sky) = self
                        .skybox_pass
                        .as_mut()
                        .and_then(|skybox| skybox.sky.as_mut())
                    {
                        sky.rebuild_pass(&self.device, &self.camera_buffer, hdr, msaa);
                        sky.rebuild_view_cube_pipelines(&self.device);
                        if sky_transmittance || sky_multiscatter {
                            sky.rebake_luts(
                                &self.device,
                                &self.queue,
                                sky_transmittance,
                                sky_multiscatter,
                            );
                        }
                    }
                }
                ReloadablePass::Particles => {
                    if let Some(ps) = self.particle_system.as_mut() {
                        ps.rebuild_pipelines(&self.device, hdr);
                    }
                }
                ReloadablePass::DagTraversal => {
                    if let Some(vg) = self.vg_system.as_mut() {
                        vg.rebuild_dag_pipelines(&self.device);
                    }
                }
                ReloadablePass::Ibl => {
                    self.ibl_processor = crate::resource::ibl::IBLProcessor::new(&self.device);
                    if let Some((cubemap, view)) = self.ibl_resource.cubemap() {
                        let regenerated = crate::resource::ibl::IBLResource::from_skybox(
                            &self.device,
                            &self.queue,
                            &self.ibl_processor,
                            crate::resource::ibl::Skybox { cubemap, view },
                        );
                        self.swap_ibl_resource(regenerated);
                    }
                }
            }
        }
        if !passes.is_empty() {
            log::info!("rebuilt passes after shader edit: {passes:?}");
        }
        passes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shader_stems_map_to_passes() {
        assert_eq!(ReloadablePass::for_shader("pbr"), Some(ReloadablePass::Pbr));
        assert_eq!(
            ReloadablePass::for_shader("gtao_blur"),
            Some(ReloadablePass::Ssao)
        );
        assert_eq!(
            ReloadablePass::for_shader("tone_mapping"),
            Some(ReloadablePass::Tonemap)
        );
        assert_eq!(
            ReloadablePass::for_shader("vg_resolve"),
            Some(ReloadablePass::VirtualGeometry)
        );
        assert_eq!(
            ReloadablePass::for_shader("vg_cull"),
            Some(ReloadablePass::VgCull)
        );
        assert_eq!(
            ReloadablePass::for_shader("hiz_copy"),
            Some(ReloadablePass::HiZ)
        );
        assert_eq!(
            ReloadablePass::for_shader("vsm_depth_masked"),
            Some(ReloadablePass::MaskedShadow)
        );
        assert_eq!(
            ReloadablePass::for_shader("smaa_edge"),
            Some(ReloadablePass::Smaa)
        );
        assert_eq!(
            ReloadablePass::for_shader("skin_compute"),
            Some(ReloadablePass::Skinning)
        );
        assert_eq!(
            ReloadablePass::for_shader("ssr"),
            Some(ReloadablePass::PostFx)
        );
        assert_eq!(
            ReloadablePass::for_shader("gi_trace"),
            Some(ReloadablePass::Gi)
        );
        assert_eq!(
            ReloadablePass::for_shader("gi_reflect"),
            Some(ReloadablePass::GiReflect)
        );
        assert_eq!(
            ReloadablePass::for_shader("skybox"),
            Some(ReloadablePass::Skybox)
        );
        assert_eq!(
            ReloadablePass::for_shader("sky"),
            Some(ReloadablePass::SkyAtmosphere)
        );
        for stem in [
            "sky_view",
            "sky_cube",
            "sky_transmittance",
            "sky_multiscatter",
            "sky_common",
            "sky_lookup",
        ] {
            assert_eq!(
                ReloadablePass::for_shader(stem),
                Some(ReloadablePass::SkyAtmosphere),
                "{stem} must rebuild the procedural sky (incl. LUT re-bake)"
            );
        }
        assert_eq!(
            ReloadablePass::for_shader("particle_sim"),
            Some(ReloadablePass::Particles)
        );
        assert_eq!(
            ReloadablePass::for_shader("vg_dag_traverse"),
            Some(ReloadablePass::DagTraversal)
        );
        assert_eq!(
            ReloadablePass::for_shader("brdf_lut"),
            Some(ReloadablePass::Ibl)
        );
    }
}
