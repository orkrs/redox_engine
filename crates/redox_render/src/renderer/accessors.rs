//! Simple accessors and render-quality setters.

use super::*;

impl Renderer {
    /// Number of draw calls the opaque forward pass recorded in the last frame (objects with the
    /// same mesh and material share one instanced call).
    pub fn forward_draw_calls(&self) -> u32 {
        self.forward_draw_calls
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Current capacity (in objects) of the per-frame model buffers (spec F1-08).
    pub fn model_buffer_capacity(&self) -> usize {
        self.model_capacity
    }

    /// Objects dropped by the hard cap in the last frame (0 when the frame fit).
    pub fn last_frame_dropped_objects(&self) -> usize {
        self.dropped_objects_last_frame
    }

    /// Visible-instance count from the last completed forward-cull readback (F2-04).
    pub fn forward_visible_count(&self) -> Option<u32> {
        self.forward_cull.visible_count()
    }

    /// Frame-graph declarations that the last frame's passes did not match (debug builds only).
    /// Empty means every recorded texture use is declared and every declared texture was used.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn frame_usage_mismatches(&self) -> &[crate::render_graph::AccessMismatch] {
        &self.frame_usage_mismatches
    }

    /// CPU time of the last `render_frame_into` call (wall clock, not GPU time).
    pub fn last_frame_cpu_timings(&self) -> FrameCpuTimings {
        self.last_cpu_timings
    }

    /// Enable or disable multi-threaded command recording (prepass).
    pub fn set_mt_command_recording(&mut self, enabled: bool) {
        self.mt_command_recording = enabled;
    }

    /// The wgpu device.
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// The wgpu queue.
    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// Color format of the surface.
    pub fn surface_format(&self) -> wgpu::TextureFormat {
        self.config.format
    }

    /// The window surface.
    pub fn surface(&self) -> &wgpu::Surface<'_> {
        self.surface
            .as_ref()
            .expect("offscreen Renderer has no window surface")
    }

    /// Current surface configuration.
    pub fn config(&self) -> &wgpu::SurfaceConfiguration {
        &self.config
    }

    /// Sets the internal render scale used by TAAU.
    ///
    /// - < 1.0: TAAU upscaling (faster, blurrier, more aliasing risk)
    /// - = 1.0: regular TAA (no upscale)
    /// - > 1.0: temporal supersampling (sharper, fewer stair-steps, slower)
    ///
    /// This recreates internal-resolution textures (depth/HDR/normal/SSAO/velocity)
    /// and forces a TAA history reset on the next frame.
    pub fn set_render_scale(&mut self, scale: f32) {
        self.render_scale = scale.clamp(0.5, 2.0);
        // Recreate size-dependent resources using the current output resolution.
        let w = self.config.width;
        let h = self.config.height;
        self.resize(w, h);
        // Push the new texture LOD bias to the PBR shader (PST-07).
        self.update_shader_debug_buffer(ShaderDebugVizMode::None);
        // If TAA is enabled, ensure history is clean after scale change.
        self.taa_frame_count = 0;
        self.taa_history_read_idx = 0;
        self.reset_vsm_shadow_temporal();
    }

    /// Selects the forward lighting path (clustered vs ScatterLight).
    pub fn set_lighting_mode(&mut self, mode: LightingMode) {
        self.lighting_mode = mode;
    }

    /// Returns `true` when ScatterLight stochastic sampling is active.
    pub fn uses_scatter_light(&self) -> bool {
        self.lighting_mode == LightingMode::ScatterLight
    }

    /// Returns `true` when TAA upscales from sub-native resolution (TSR path).
    pub fn uses_tsr(&self) -> bool {
        self.taa_enabled && self.render_scale < 0.999
    }
}
