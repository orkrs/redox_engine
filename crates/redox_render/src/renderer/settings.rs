//! Runtime settings: environment, VSM, SSAO, exposure, skybox, global bind group.

use super::*;

impl Renderer {
    /// Sets the environmental skybox and generates IBL maps.
    pub fn set_environment(&mut self, equirect: &Texture) {
        let resource =
            IBLResource::from_equirect(&self.device, &self.queue, &self.ibl_processor, equirect);
        self.set_ibl_resource(resource);
    }

    /// Uses a ready-made environment, for example one loaded from baked KTX2 files with
    /// [`IBLResource::from_ktx2`]. Skips the GPU convolution that
    /// [`Self::set_environment`] runs.
    pub fn set_ibl_resource(&mut self, resource: IBLResource) {
        drop(self.swap_ibl_resource(resource));
    }

    /// Installs `resource` as the IBL environment and returns the one it replaced.
    pub(crate) fn swap_ibl_resource(&mut self, resource: IBLResource) -> IBLResource {
        let previous = std::mem::replace(&mut self.ibl_resource, resource);
        self.update_shader_debug_buffer(ShaderDebugVizMode::None);
        self.update_global_bind_group();
        // The skybox samples the environment view directly: rebind it so a
        // live skybox picks up the new cubemap.
        if let Some(sb) = &mut self.skybox_pass {
            sb.refresh_bind_group(
                &self.device,
                &self.camera_buffer,
                &self.ibl_resource.environment_view,
                &self.ibl_processor.sampler,
            );
        }
        previous
    }

    /// The Basis Universal target this device handles best: BC7 when the device supports
    /// block-compressed textures, uncompressed RGBA8 otherwise.
    pub fn basis_target(&self) -> redox_asset::BasisTarget {
        if self
            .device
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
        {
            redox_asset::BasisTarget::Bc7
        } else {
            redox_asset::BasisTarget::Rgba8
        }
    }

    /// A KTX2 / Basis loader configured for this device. Register it so textures load in a format
    /// the GPU can use directly:
    /// `assets.register_loader::<Ktx2Texture, _>(renderer.ktx2_loader())`.
    pub fn ktx2_loader(&self) -> redox_asset::Ktx2Loader {
        redox_asset::Ktx2Loader::with_options(redox_asset::LoadOptions {
            basis_target: self.basis_target(),
            srgb: true,
        })
    }

    /// Enables or disables local reflection probes (RFL-01). Off by default; while off, or with
    /// no probes, the frame is identical to one rendered without probes.
    pub fn set_reflection_probes_enabled(&mut self, enabled: bool) {
        self.reflection_probes.set_enabled(enabled);
        self.reflection_probes.upload(&self.queue);
    }

    /// Replaces the active reflection probes with the highest-priority ones (at most four).
    /// Captures are not refreshed: call [`Self::capture_reflection_probe`] for each slot.
    /// Returns the number of accepted probes.
    pub fn set_reflection_probes(
        &mut self,
        probes: &[crate::reflection::ReflectionProbe],
    ) -> usize {
        let accepted = self.reflection_probes.set_probes(probes);
        self.reflection_probes.upload(&self.queue);
        accepted
    }

    /// Sets the linear exposure multiplier used by the ACES tone mapper.
    ///
    /// `1.0` is neutral; larger values brighten the frame. Takes effect on
    /// the next rendered frame (the uniform is written per frame).
    pub fn set_vsm_enabled(&mut self, enabled: bool) {
        if enabled && !self.vsm_enabled {
            // Drop stale page cache so the next frame rebuilds with current matrices.
            self.vsm_clipmap
                .invalidate(&[crate::shadow::cache::InvalidationEvent::Full]);
            self.vsm_warm = false;
            self.reset_vsm_shadow_temporal();
        }
        self.vsm_enabled = enabled;
    }
    /// VSM health counters: lifetime stats plus `(free, capacity)` of the physical page pool.
    /// A growing `pages_overflow` means the pool is too small for the visible area.
    pub fn vsm_diagnostics(&self) -> (crate::shadow::vsm_clipmap::VsmStats, usize, usize) {
        let (free, capacity) = self.vsm_clipmap.pool_usage();
        (self.vsm_clipmap.stats(), free, capacity)
    }

    /// Scales the environment (image-based) lighting; lower values give more contrast between
    /// sun-lit and shaded surfaces under a bright sky.
    pub fn set_ibl_intensity(&mut self, intensity: f32) {
        self.ibl_intensity = intensity.max(0.0);
    }

    /// Marks directional (VSM) shadow pages under `bounds` stale so they re-render next frame.
    ///
    /// The VSM caches pages until an object moves more than 0.5 m; call this every frame for
    /// geometry that deforms in place (skinning) so its sun shadow follows the animation.
    pub fn invalidate_shadow_region(&mut self, bounds: &[Aabb]) {
        if self.vsm_enabled {
            self.vsm_clipmap.invalidate_aabbs(bounds);
        }
    }

    /// Clears VSM screen-space shadow temporal history (first frame = no blend).
    pub(super) fn reset_vsm_shadow_temporal(&mut self) {
        self.vsm_shadow_frame_count = 0;
    }

    /// Enables screen-space VSM trace (1 ray + temporal) vs inline multi-ray PBR.
    pub fn set_vsm_screen_shadows(&mut self, enabled: bool) {
        if enabled != self.vsm_screen_shadows {
            self.vsm_screen_shadows = enabled;
            self.reset_vsm_shadow_temporal();
            // Keep LightUniform flag in sync next frame (written in render_frame)
            self.light_uniform.vsm_screen_shadows = u32::from(enabled);
        }
    }

    /// Sets SMRT quality for VSM soft shadows (rays × samples per pixel).
    pub fn set_smrt_quality(&mut self, quality: crate::shadow::smrt::SmrtQuality) {
        self.smrt_config = quality.config();
    }

    /// Sets temporal blend alpha for VSM screen shadows (weight of current frame).
    /// Lower = smoother but more ghosting; typical 0.05..0.20. Default 0.08 (92% history).
    pub fn set_vsm_temporal_alpha(&mut self, alpha: f32) {
        self.vsm_shadow_temporal_alpha = alpha.clamp(0.05, 0.20);
    }

    /// Turns ambient occlusion on or off.
    pub fn set_ssao_enabled(&mut self, enabled: bool) {
        self.ssao_enabled = enabled;
    }

    /// Enables motion blur (`None` turns it off). It runs only with TAA on, because the velocity
    /// buffer exists only in the TAA branch; the sharp-AA and standard paths do not blur.
    pub fn set_motion_blur(&mut self, settings: Option<MotionBlurSettings>) {
        self.post_fx_settings.motion_blur = settings;
    }

    /// Current motion blur settings, or `None` when it is off.
    pub fn motion_blur(&self) -> Option<MotionBlurSettings> {
        self.post_fx_settings.motion_blur
    }

    /// Enables depth of field (`None` turns it off). Like motion blur it runs only with TAA on.
    pub fn set_depth_of_field(&mut self, settings: Option<DofSettings>) {
        self.post_fx_settings.dof = settings;
    }

    /// Current depth-of-field settings, or `None` when it is off.
    pub fn depth_of_field(&self) -> Option<DofSettings> {
        self.post_fx_settings.dof
    }

    /// Sets the screen-space subsurface blur (`None` turns it off). It is switched on by itself
    /// when the first subsurface material is added; an explicit call overrides that. Like the other
    /// post effects it works only with TAA on.
    pub fn set_sss(&mut self, settings: Option<crate::post::sss::SssSettings>) {
        self.sss_seen = true;
        self.post_fx_settings.sss = settings;
    }

    /// Rough reflections from the GI cache (`None` turns them off). They need GI on (a static
    /// scene given to `set_gi_static_geometry` or `set_gi_static_bricks`) and, like the other post
    /// effects, TAA on.
    pub fn set_gi_reflections(
        &mut self,
        settings: Option<crate::post::gi_reflect::GiReflectSettings>,
    ) {
        self.post_fx_settings.gi_reflect = settings;
    }

    /// Cache reflection settings, or `None` when off.
    pub fn gi_reflections(&self) -> Option<crate::post::gi_reflect::GiReflectSettings> {
        self.post_fx_settings.gi_reflect
    }

    /// Screen-space subsurface scattering settings, `None` when off.
    pub fn sss(&self) -> Option<crate::post::sss::SssSettings> {
        self.post_fx_settings.sss
    }

    /// Enables screen-space reflections (`None` turns them off). The pass runs in the post chain,
    /// so like motion blur and DoF it works only with TAA on. It reflects only what is on
    /// screen, and uses the scalar roughness and metallic of each material (no maps).
    pub fn set_ssr(&mut self, settings: Option<SsrSettings>) {
        self.post_fx_settings.ssr = settings;
    }

    /// Writes motion vectors in the forward pass (MRT) instead of the post-chain
    /// fullscreen + object velocity passes (spec F2-05). The forward MRT layout
    /// is always built; this switch only changes who fills the velocity texture
    /// after the scene renders (sky/background keeps fullscreen velocity either way).
    pub fn set_velocity_in_forward(&mut self, enabled: bool) {
        self.velocity_in_forward = enabled;
    }

    /// Whether motion vectors are written by the forward pass (see [`Self::set_velocity_in_forward`]).
    pub fn velocity_in_forward(&self) -> bool {
        self.velocity_in_forward
    }

    /// Enables the GPU frustum-cull dispatch + visible-count readback (spec F2-04
    /// step 1). Draw submission still uses the CPU path in this step.
    pub fn set_forward_gpu_cull(&mut self, enabled: bool) {
        self.forward_gpu_cull = enabled;
    }

    /// Current screen-space reflection settings, or `None` when they are off.
    pub fn ssr(&self) -> Option<SsrSettings> {
        self.post_fx_settings.ssr
    }

    /// Enables height fog (`None` turns it off). The pass runs last in the post chain on HDR
    /// (with or without TAA). Analytic sun in-scatter has no shadows; use [`Self::set_fog_froxel`]
    /// for VSM-shadowed shafts.
    pub fn set_fog(&mut self, settings: Option<FogSettings>) {
        let was_on = self.post_fx_settings.fog.is_some();
        self.post_fx_settings.fog = settings;
        // The transient pool is keyed by frame features (fog on/off): rebuild so the
        // fog transient appears/disappears with the setting instead of only at init/resize.
        if was_on != self.post_fx_settings.fog.is_some() {
            self.rebuild_transient_pool();
        }
    }

    /// Current fog settings, or `None` when fog is off.
    pub fn fog(&self) -> Option<FogSettings> {
        self.post_fx_settings.fog
    }

    /// Switches fog to the froxel volume (PST-06 step 3). Sun in-scatter is then shadowed by the
    /// VSM clipmap, so light shafts stop at occluders. The grid is approximate (slab sampling), and
    /// shadows are off wherever VSM is off. Needs `set_fog(Some(..))`.
    pub fn set_fog_froxel(&mut self, on: bool) {
        self.post_fx_settings.fog_froxel = on;
    }

    /// Whether fog runs through the froxel volume.
    pub fn fog_froxel(&self) -> bool {
        self.post_fx_settings.fog_froxel
    }

    /// Sets the exposure used by tone mapping.
    pub fn set_exposure(&mut self, exposure: f32) {
        self.exposure = exposure.max(0.0);
    }

    /// Enables or disables the skybox background pass.
    ///
    /// When enabled, the pass samples `ibl_resource.environment_view` in the
    /// forward pass before opaque geometry. While only the dummy IBL resource
    /// exists (no [`Self::set_environment`] call yet) the pass is kept but
    /// skipped at draw time — the placeholder cubemap is all black.
    pub fn set_skybox(&mut self, enabled: bool) {
        if enabled {
            if self.skybox_pass.is_none() {
                let sb = SkyboxPass::new(
                    &self.device,
                    &self.camera_buffer,
                    &self.ibl_resource.environment_view,
                    &self.ibl_processor.sampler,
                    wgpu::TextureFormat::Rgba16Float,
                    self.msaa_sample_count,
                );
                self.skybox_pass = Some(sb);
            }
        } else {
            self.skybox_pass = None;
        }
    }

    /// Selects the sky model. `Hdri` (default) keeps the cubemap skybox unchanged. `Procedural`
    /// enables the atmosphere (sky pass, sun disc, IBL from the sky); it creates the skybox
    /// pass if it is missing.
    pub fn set_sky_mode(&mut self, mode: crate::sky::SkyMode) {
        match mode {
            crate::sky::SkyMode::Hdri => {
                if let Some(sb) = self.skybox_pass.as_mut() {
                    sb.sky = None;
                }
                if let Some(previous) = self.pre_sky_ibl.take() {
                    self.set_ibl_resource(previous);
                }
            }
            crate::sky::SkyMode::Procedural => {
                if self.skybox_pass.is_none() {
                    self.set_skybox(true);
                }
                if let Some(sb) = self.skybox_pass.as_mut()
                    && sb.sky.is_none()
                {
                    sb.sky = Some(crate::sky::SkyAtmosphere::new(
                        &self.device,
                        &self.queue,
                        crate::sky::AtmosphereParams::default(),
                        &self.camera_buffer,
                        wgpu::TextureFormat::Rgba16Float,
                        self.msaa_sample_count,
                    ));
                }
            }
        }
    }

    /// Current sky model.
    pub fn sky_mode(&self) -> crate::sky::SkyMode {
        if self.skybox_pass.as_ref().is_some_and(|sb| sb.sky.is_some()) {
            crate::sky::SkyMode::Procedural
        } else {
            crate::sky::SkyMode::Hdri
        }
    }

    /// Sets the angular radius of the sun disc in radians (default 0.0087, the
    /// `DirectionalLight` default). Takes effect on the next frame. No-op in `Hdri` mode.
    pub fn set_sky_sun_angle(&mut self, angle: f32) {
        if let Some(sky) = self.skybox_pass.as_mut().and_then(|sb| sb.sky.as_mut()) {
            sky.sun_angle = angle;
        }
    }

    /// Recreates the PBR frame and scene bind groups with current resources.
    pub fn update_global_bind_group(&mut self) {
        self.frame_bind_group = self.pbr_pass.create_frame_bind_group(
            &self.device,
            &self.camera_buffer,
            &self.shader_debug_buffer,
            &self.ibl_resource.irradiance_view,
            &self.ibl_resource.prefiltered_view,
            &self.ibl_resource.brdf_lut_view,
            &self.ibl_processor.sampler,
            &self.blue_noise_view,
            &self.blue_noise_sampler,
            self.reflection_probes.view(),
            self.reflection_probes.buffer(),
        );
        self.scene_bind_group = self.pbr_pass.create_scene_bind_group(
            &self.device,
            &self.light_buffer,
            &self.shadow_view,
            &self.shadow_sampler,
            &self.ssao_blurred_view,
            &self.ssao_pbr_sampler,
            &self.cluster_manager.point_lights_buffer,
            &self.cluster_manager.metadata_buffer,
            &self.cluster_manager.light_indices_buffer,
            &self.cluster_manager.info_buffer,
            &self.local_shadow_atlas_view,
            &self.vsm_pages_array_view,
            &self.vsm_sampler,
            &self.vsm_info_buffer,
            self.gi_probes.grid_buffer(),
            self.gi_probes.irradiance_view(),
            self.gi_probes.visibility_view(),
            self.gi_probes.probe_offset(),
            &self.sdf_gpu.scene_buffer,
            &self.sdf_gpu.view,
            &self.sdf_gpu.sampler,
            &self.vsm_shadow_history_view,
            &self.vsm_shadow_pbr_sampler,
            &self.scene_copy_view,
            &self.gi.global_sdf.distance_view,
            &self.gi.global_sdf.info,
        );
    }
}
