//! Frame orchestration: `render_frame_into` and its entry points.

use super::*;

mod geometry;
mod gi;
mod post;
mod shadows;
#[cfg(debug_assertions)]
mod usage;
mod vg;

/// CPU time spent in the last `render_frame_into`, in milliseconds (wall clock, not GPU time).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameCpuTimings {
    /// Visibility, batching and sorting of the object list.
    pub prepare_ms: f32,
    /// `begin_frame_state`: model/uniform upload, TAA jitter, light/VSM prep
    /// and the visibility recompute inside it.
    pub begin_ms: f32,
    /// Recording every pass into command buffers.
    pub record_ms: f32,
    /// `queue.submit` and everything after it inside the call.
    pub submit_ms: f32,
}

impl FrameCpuTimings {
    /// Sum of the phases.
    pub fn total_ms(&self) -> f32 {
        self.prepare_ms + self.begin_ms + self.record_ms + self.submit_ms
    }
}

fn ms_between(from: std::time::Instant, to: std::time::Instant) -> f32 {
    to.duration_since(from).as_secs_f32() * 1000.0
}

/// State shared by the passes of one frame.
struct FrameState<'a> {
    objects: &'a [RenderObject],
    surface_view: &'a wgpu::TextureView,
    ts_encoder: wgpu::CommandEncoder,
    encoder: wgpu::CommandEncoder,
    mt_cmd_buffers: Vec<wgpu::CommandBuffer>,
    unjittered_vp: Mat4,
    jittered_vp: Mat4,
    cam_eye: Vec3,
    vsm_dirty: Vec<crate::shadow::vsm_clipmap::DirtyPage>,
    hdr_resolve_pass: HdrGeometryResolvePass,
    /// Texture uses of the frame, checked against the frame graph (debug builds only).
    #[cfg(debug_assertions)]
    usage: usage::FrameUsage,
}

impl FrameState<'_> {
    /// Reports that the running pass uses the texture `texture` of the frame graph.
    fn touch(&mut self, texture: &'static str) {
        #[cfg(debug_assertions)]
        self.usage.touch(texture);
        #[cfg(not(debug_assertions))]
        let _ = texture;
    }

    /// Reports the resources the lit passes read through the scene bind group (clustered
    /// lights, AO, GI, VSM pages and the VSM screen shadow).
    fn touch_scene_reads(&mut self) {
        for name in [
            "vg_clusters",
            "ao",
            "gi_irradiance",
            "vsm_pool",
            "vsm_shadow_filtered",
        ] {
            self.touch(name);
        }
    }

    /// Starts the pass `name` for the usage log.
    fn begin_pass(&mut self, name: &str) {
        #[cfg(debug_assertions)]
        self.usage.begin_pass(name);
        #[cfg(not(debug_assertions))]
        let _ = name;
    }
}

impl Renderer {
    /// Returns the next available swap-chain texture so callers can render
    /// 3D + UI into the same surface before calling `present()` once.
    pub fn surface_texture(&self) -> Result<wgpu::SurfaceTexture, crate::surface::SurfaceError> {
        crate::surface::acquire_surface_texture(
            self.surface
                .as_ref()
                .ok_or(crate::surface::SurfaceError::Lost)?,
        )
    }
    /// Renders all 3D passes into `surface_view`.
    ///
    /// Does **not** call `present()` — the caller must do that after adding
    /// any additional passes (e.g. UI) to the same surface texture.
    ///
    /// The passes run in the order of [`crate::frame_graph::frame_pass_order`], which is the
    /// compiled frame graph; each pass is followed by a GPU profiler mark carrying its name.
    pub fn render_frame_into(
        &mut self,
        objects: &[RenderObject],
        surface_view: &wgpu::TextureView,
    ) -> Result<(), crate::surface::SurfaceError> {
        self.render_frame_into_with_vg_replacements(objects, &[], surface_view)
    }

    /// Renders the provided opaque object IDs through the VG visibility path
    /// instead of the classic main passes. Original meshes still take part in
    /// directional VSM and point-light caster lists, as well as GI bookkeeping.
    /// Callers must register live VG instances for each replacement and
    /// supply the replacement IDs in sorted order.
    pub fn render_frame_into_with_vg_replacements(
        &mut self,
        objects: &[RenderObject],
        vg_replacements: &[u32],
        surface_view: &wgpu::TextureView,
    ) -> Result<(), crate::surface::SurfaceError> {
        let t0 = std::time::Instant::now();
        let objects = self.keep_frame_objects(objects);
        self.sync_material_instances();
        // Graph materials read one shared frame time in every stage and pass.
        let frame_seconds = self.taa_frame_count as f32 / 60.0;
        let prev_seconds = (self.taa_frame_count as f32 - 1.0).max(0.0) / 60.0;
        self.matgraphs
            .set_time(&self.queue, frame_seconds, prev_seconds);
        // Vertex offsets (WPO) move geometry past its bounds: culling uses the widened bounds.
        // Buffers come from the renderer's pools and go back after the frame
        // is finished (F12-06: no per-frame Vec allocation here).
        let mut widened = self.object_pool.take();
        let objects = if self.matgraphs.any_wpo() {
            widened.clear();
            widened.extend(
                objects
                    .iter()
                    .map(|o| widen_bounds(o, self.matgraphs.wpo_max(o.material_index))),
            );
            &widened[..]
        } else {
            objects
        };
        // Group objects with the same mesh and material so the draw loops can instance them.
        let mut visible = self.bool_pool.take();
        compute_main_visibility(&self.camera_uniform.view_proj, objects, &mut visible);
        let mut grouped = self.object_pool.take();
        let mut order = self.index_pool.take();
        let mut sort_aux = self.index_pool.take();
        let objects = if batching::draw_order_into(objects, &visible, &mut order, &mut sort_aux) {
            batching::permute_into(objects, &order, &mut grouped);
            if let Some(ids) = self.frame_object_ids.as_mut()
                && ids.len() == order.len()
            {
                *ids = batching::permute(ids, &order);
            }
            &grouped[..]
        } else {
            objects
        };
        // R4: apply the hard object budget to the frustum-visible objects, in
        // input order — never to the raw prefix, which could drop visible
        // objects behind thousands of off-screen ones.
        let mut selected = self.object_pool.take();
        let objects = if objects.len() > self.model_capacity {
            compute_main_visibility(&self.camera_uniform.view_proj, objects, &mut visible);
            selected.clear();
            let mut kept: Vec<usize> = Vec::new();
            for (i, object) in objects.iter().enumerate() {
                if selected.len() >= self.model_capacity {
                    break;
                }
                if visible.get(i).copied().unwrap_or(false) {
                    selected.push(object.clone());
                    kept.push(i);
                }
            }
            self.dropped_objects_last_frame = objects.len() - selected.len();
            log::warn!(
                "frame has {} objects, only {} visible fit the {}-object budget ({} dropped)",
                objects.len(),
                selected.len(),
                self.model_capacity,
                self.dropped_objects_last_frame
            );
            if let Some(ids) = self.frame_object_ids.as_mut() {
                if ids.len() == objects.len() {
                    *ids = kept.iter().filter_map(|&i| ids.get(i).cloned()).collect();
                } else {
                    ids.clear();
                }
            }
            &selected[..]
        } else {
            objects
        };
        let t1 = std::time::Instant::now();
        let mut frame = self.begin_frame_state(objects, vg_replacements, surface_view);
        let t_begin = std::time::Instant::now();
        for &name in crate::frame_graph::frame_pass_order() {
            frame.begin_pass(name);
            // Debug group so RenderDoc captures name each pass's draws (F12-02);
            // a label only — it never triggers a capture.
            frame.encoder.push_debug_group(name);
            self.run_frame_pass(name, &mut frame);
            frame.encoder.pop_debug_group();
            self.gpu_profiler.mark(&mut frame.encoder, name);
        }
        #[cfg(debug_assertions)]
        {
            self.frame_usage_mismatches = frame.usage.mismatches();
        }
        let t2 = self.finish_frame(frame);
        // Return grouping buffers to their pools (frame consumed, borrows ended).
        self.object_pool.put(widened);
        self.object_pool.put(grouped);
        self.object_pool.put(selected);
        self.index_pool.put(order);
        self.index_pool.put(sort_aux);
        self.bool_pool.put(visible);
        let t3 = std::time::Instant::now();
        self.last_cpu_timings = FrameCpuTimings {
            prepare_ms: ms_between(t0, t1),
            begin_ms: ms_between(t1, t_begin),
            record_ms: ms_between(t_begin, t2),
            submit_ms: ms_between(t2, t3),
        };
        Ok(())
    }

    /// Grows the model buffers to fit `objects` (up to the hard cap). The
    /// object budget itself is applied after frustum culling in
    /// `render_frame_into` (R4): invisible objects must not crowd out visible
    /// ones just because they come first in the input. Resets the dropped
    /// counter for this frame.
    fn keep_frame_objects<'a>(&mut self, objects: &'a [RenderObject]) -> &'a [RenderObject] {
        self.ensure_model_capacity(objects.len());
        self.dropped_objects_last_frame = 0;
        objects
    }

    /// Describes the frame graph at the current surface size: passes in execution order with
    /// their resources, slots, culled passes and access changes. Does not touch the GPU.
    pub fn frame_graph_report(&self) -> String {
        self.frame_graph_report_with_pool()
    }

    /// Runs the named pass of the frame graph.
    fn run_frame_pass(&mut self, name: &str, f: &mut FrameState<'_>) {
        match name {
            "shadow_passes" => self.pass_shadows(f),
            "gi_update" => self.pass_gi_update(f),
            "cluster_vg_cull" => self.pass_cluster_vg_cull(f),
            "normal_prepass_hiz" => self.pass_normal_prepass_hiz(f),
            "gtao" => {
                // Output: the blurred AO (`ssao_blurred_view`).
                f.touch("normals");
                f.touch("ao");
                self.record_gtao_passes(&mut f.encoder);
            }
            "vsm_screen_shadow" => {
                // Filtered VSM shadow output; the trace reads the VSM pages and the normals.
                f.touch("vsm_pool");
                f.touch("vsm_shadow_filtered");
                f.touch("normals");
                self.record_vsm_screen_shadow(&mut f.encoder);
            }
            "forward" => self.pass_forward(f),
            "vg_visibility_resolve" => self.pass_vg_visibility_resolve(f),
            "transparent" => self.pass_transparent(f),
            "msaa_resolve_particles" => self.pass_msaa_resolve_particles(f),
            "scatter_light" => {
                f.touch("hdr_color");
                f.touch("depth");
                f.touch("vg_clusters");
                self.record_scatter_light_pass(&mut f.encoder);
            }
            // (fog executes inside the post chain of the taa pass; no separate graph pass.)
            "taa_tonemap_bloom_smaa" => {
                // The post chain reads the HDR target for bloom and tonemap and writes the
                // backbuffer and the TAA history; its intermediates are the velocity, LDR and
                // SMAA targets (views handed over here).
                f.touch("hdr_color");
                f.touch("depth");
                f.touch("prev_depth");
                f.touch("taa_velocity");
                f.touch("ldr");
                f.touch("smaa_out");
                f.touch("taa_history");
                f.touch("backbuffer");
                // SSR/SSS lanes in the post chain sample these (declared in frame_graph.rs).
                // Touches are declaration-level (intermediates exist for the whole pass in
                // every AA branch), matching the graph declarations above; branch-level
                // execution is covered by the effect tests, not by UsageLog (F2-02).
                f.touch("normals");
                f.touch("material_surface");
                f.touch("diffuse");
                f.touch("reactive");
                f.touch("gi_irradiance");
                f.touch("vsm_pool");
                f.touch("gi_reflect");
                self.record_post_chain(
                    &mut f.encoder,
                    f.surface_view,
                    f.jittered_vp,
                    f.unjittered_vp,
                );
            }
            "frame_tail" => self.pass_frame_tail(f),
            other => unreachable!("frame graph pass `{other}` has no implementation"),
        }
    }

    /// CPU-side preparation shared by all passes: buffers, TAA jitter, light uniform, visibility.
    fn begin_frame_state<'a>(
        &mut self,
        objects: &'a [RenderObject],
        vg_replacements: &[u32],
        surface_view: &'a wgpu::TextureView,
    ) -> FrameState<'a> {
        self.gpu_profiler.begin_frame(&self.device);
        if self.vsm_enabled && !self.probe_capture_active {
            self.vsm_page_request.begin_frame(&self.device);
        }
        let mut ts_encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("gpu_ts_begin"),
            });
        self.gpu_profiler.mark(&mut ts_encoder, "frame_start");

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame_encoder"),
            });
        // Frame boundary markers for RenderDoc captures (F12-02).
        encoder.insert_debug_marker("redox frame begin");

        // 0. Update Buffers
        self.update_model_buffer(objects);
        self.update_object_motion(objects);

        // VSM-only policy: keep GPU light flag in sync even if callers forgot
        // to set DirectionalLight::vsm.
        if self.vsm_enabled && self.light_uniform.soft_shadows != 2 {
            self.light_uniform.soft_shadows = 2;
            self.staging_ring.write_immediate(
                &self.queue,
                &self.light_buffer,
                0,
                bytemuck::bytes_of(&self.light_uniform),
                false,
            );
        }

        // ── TAA jitter injection ────────────────────────────────────────────
        // Jitter **projection** P (view-Z column), then VP' = P' * V.
        // Mutating combined VP.z_axis would scale the shift by world Z.
        let camera_view = Mat4::from_cols_array_2d(&self.camera_uniform.view);
        let camera_proj = Mat4::from_cols_array_2d(&self.camera_uniform.proj);
        let unjittered_vp = camera_proj * camera_view;

        let jittered_vp = if self.taa_enabled {
            let jitter = crate::post::tsr::jitter_ndc(
                self.taa_frame_count,
                self.render_scale,
                self.internal_width,
                self.internal_height,
            );
            let jittered_proj = apply_jitter_to_projection(camera_proj, jitter);
            let jittered_vp = jittered_proj * camera_view;

            let mut jittered_uniform = self.camera_uniform;
            jittered_uniform.proj = jittered_proj.to_cols_array_2d();
            jittered_uniform.inv_proj = jittered_proj.inverse().to_cols_array_2d();
            jittered_uniform.view_proj = jittered_vp.to_cols_array_2d();
            self.queue.write_buffer(
                &self.camera_buffer,
                0,
                bytemuck::bytes_of(&jittered_uniform),
            );
            jittered_vp
        } else {
            unjittered_vp
        };

        // Forward-pass motion vectors (spec F2-05): previous unjittered VP snapshot.
        let forward_velocity = crate::pass::pbr::ForwardVelocityUniform {
            prev_vp: self.taa_prev_vp_unjittered.to_cols_array_2d(),
            screen_size: [self.internal_width as f32, self.internal_height as f32],
            _pad: [0.0; 2],
        };
        self.queue.write_buffer(
            &self.forward_velocity_buffer,
            0,
            bytemuck::bytes_of(&forward_velocity),
        );

        // 0. Update Light Uniform with Shadow Matrix
        let mut light_u = self.pbr_pass_light_uniform();
        if self.uses_scatter_light() {
            light_u.point_light_path = 1;
        }
        // Keep screen-space VSM flag in sync (PBR branches on this).
        light_u.vsm_screen_shadows = u32::from(self.vsm_screen_shadows);
        let light_dir = redox_math::Vec3::new(
            light_u.dir_direction[0],
            light_u.dir_direction[1],
            light_u.dir_direction[2],
        )
        .normalize();
        // The classic single shadow map is gone; keep the legacy field neutral.
        light_u.shadow_view_proj = Mat4::IDENTITY.to_cols_array_2d();
        self.update_light_buffer(&light_u);

        let cam_eye = Vec3::new(
            self.camera_uniform.camera_pos[0],
            self.camera_uniform.camera_pos[1],
            self.camera_uniform.camera_pos[2],
        );

        // Collect VSM dirty pages for this frame's clipmap update.
        let vsm_dirty = self.collect_vsm_dirty_pages(objects, cam_eye, light_dir);
        compute_main_visibility(
            &self.camera_uniform.view_proj,
            objects,
            &mut self.main_vis_scratch,
        );

        if self.vg_use_vis_path && !self.forward_gpu_cull && !vg_replacements.is_empty() {
            debug_assert!(vg_replacements.windows(2).all(|pair| pair[0] <= pair[1]));
            for (object, visible) in objects.iter().zip(&mut self.main_vis_scratch) {
                if vg_replacements.binary_search(&object.id).is_ok() {
                    *visible = false;
                }
            }
        }
        let hdr_resolve_pass = self.hdr_geometry_resolve_pass(objects, &self.main_vis_scratch);
        FrameState {
            objects,
            surface_view,
            ts_encoder,
            encoder,
            mt_cmd_buffers: Vec::new(),
            unjittered_vp,
            jittered_vp,
            cam_eye,
            vsm_dirty,
            hdr_resolve_pass,
            #[cfg(debug_assertions)]
            usage: usage::FrameUsage::for_size(
                self.internal_width,
                self.internal_height,
                self.frame_features(),
            ),
        }
    }

    /// Point-light atlas and virtual shadow map pages; recorded into separate command buffers
    /// that are submitted before the frame encoder.
    fn pass_shadows(&mut self, f: &mut FrameState<'_>) {
        f.touch("vsm_pool");
        let objects = f.objects;
        let cam_eye = f.cam_eye;
        let mut atlas_jobs = std::mem::take(&mut self.atlas_jobs_scratch);
        self.prepare_point_atlas_jobs(objects, cam_eye, &mut atlas_jobs);

        let atlas_ctx = AtlasContext {
            device: &self.device,
            shadow_pass: &self.shadow_pass,
            shadow_model_bind_group: &self.shadow_model_bind_group,
            face_matrix_bgs: &self.face_matrix_bgs,
            atlas_view: &self.local_shadow_atlas_view,
            vg_shadow_pass: &self.vg_shadow_pass,
            vg_shadow_instances_bg: &self.vg_shadow_instances_bg,
            registry: &self.registry,
            graphs: Some(&self.matgraphs),
            masked: &self.masked_shadow,
            alpha_test: &self.material_alpha_test,
        };

        // ── VSM production (directional; only when the mode is enabled) ──
        // Static-scene-optimal slice: pages render once and stay cached until
        // invalidation (light moved). Dynamic-object page tracking via
        // visibility-bits readback is a documented follow-up.
        if self.vsm_enabled {
            let dirty = std::mem::take(&mut f.vsm_dirty);

            // Upload page tables AFTER allocation so PBR sees VALID bits
            // this frame (uploading first made moving-sun frames fall back
            // to a classic map, then static frames sampled empty cached pages).
            let info = self.vsm_clipmap.gpu_info(&self.smrt_config);
            self.queue
                .write_buffer(&self.vsm_info_buffer, 0, bytemuck::bytes_of(&info));

            // Per-page PageDrawInfo packed into the dynamic-offset uniform
            // (256-byte stride, one entry per dirty page).
            self.pageinfo_scratch.clear();
            self.pageinfo_scratch.reserve(dirty.len() * 256);
            self.page_vps_scratch.clear();
            self.page_vps_scratch.reserve(dirty.len());
            for &(level, px, py, _phys) in &dirty {
                let vp = self.vsm_clipmap.page_view_proj(level as usize, px, py);
                self.page_vps_scratch.push(vp);
                let mut page_info = [0u8; 80];
                page_info[..64].copy_from_slice(bytemuck::bytes_of(&vp.to_cols_array_2d()));
                self.pageinfo_scratch.extend_from_slice(&page_info);
                self.pageinfo_scratch.extend_from_slice(&[0u8; 176]);
            }
            if !self.pageinfo_scratch.is_empty() {
                self.queue
                    .write_buffer(&self.vsm_pageinfo_buffer, 0, &self.pageinfo_scratch);
            }

            let vsm_ctx = VsmContext {
                device: &self.device,
                vsm_depth_pass: &self.vsm_depth_pass,
                vsm_pageinfo_bg: &self.vsm_pageinfo_bg,
                vsm_pages_views: &self.vsm_pages_views,
                registry: &self.registry,
                masked: &self.masked_shadow,
                alpha_test: &self.material_alpha_test,
                graphs: Some(&self.matgraphs),
            };
            if self.mt_command_recording {
                let (atlas_cmd, vsm_cmd) = join(
                    || {
                        record_point_atlas_shadows(
                            &atlas_ctx,
                            &atlas_jobs,
                            objects,
                            self.vg_system.as_ref(),
                        )
                    },
                    || record_vsm_pages(&vsm_ctx, &dirty, &self.page_vps_scratch, objects),
                );
                f.mt_cmd_buffers.push(atlas_cmd);
                f.mt_cmd_buffers.push(vsm_cmd);
            } else {
                f.mt_cmd_buffers.push(record_point_atlas_shadows(
                    &atlas_ctx,
                    &atlas_jobs,
                    objects,
                    self.vg_system.as_ref(),
                ));
                f.mt_cmd_buffers.push(record_vsm_pages(
                    &vsm_ctx,
                    &dirty,
                    &self.page_vps_scratch,
                    objects,
                ));
            }
            self.vsm_clipmap.mark_pages_cached(&dirty);
        } else {
            f.mt_cmd_buffers.push(record_point_atlas_shadows(
                &atlas_ctx,
                &atlas_jobs,
                objects,
                self.vg_system.as_ref(),
            ));
        }
        self.atlas_jobs_scratch = atlas_jobs;
    }

    fn pass_frame_tail(&mut self, f: &mut FrameState<'_>) {
        f.touch("depth");
        f.touch("prev_depth");
        let encoder = &mut f.encoder;
        // Copy current depth → prev depth for next frame's TAA disocclusion test.
        if self.taa_enabled {
            encoder.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.depth_texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::DepthOnly,
                },
                wgpu::TexelCopyTextureInfo {
                    texture: &self.prev_depth_texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::DepthOnly,
                },
                wgpu::Extent3d {
                    width: self.internal_width,
                    height: self.internal_height,
                    depth_or_array_layers: 1,
                },
            );
        }

        if let Some(vg) = self.vg_system.as_mut()
            && vg.config.gpu_cull
        {
            vg.schedule_gpu_cull_readback(encoder);
        }

        // Feed next frame's motion reprojection (VSM temporal, future TAA-adjacent passes).
        self.camera_uniform.snapshot_prev_view_proj();
        if self.vsm_enabled {
            self.vsm_shadow_frame_count = self.vsm_shadow_frame_count.saturating_add(1);
        }
    }

    /// Resolves the profiler, submits everything and recycles the staging ring.
    /// Returns the instant just before `queue.submit`, for the CPU timing split.
    fn finish_frame(&mut self, f: FrameState<'_>) -> std::time::Instant {
        let FrameState {
            ts_encoder,
            mut encoder,
            mt_cmd_buffers,
            ..
        } = f;
        self.gpu_profiler.resolve(&mut encoder);
        encoder.insert_debug_marker("redox frame end");
        let submit_start = std::time::Instant::now();
        self.queue.submit(
            std::iter::once(ts_encoder.finish())
                .chain(mt_cmd_buffers)
                .chain(std::iter::once(encoder.finish())),
        );
        self.gpu_profiler.after_submit();
        if self.vsm_enabled && !self.probe_capture_active {
            // The first frames wait for the feedback so shadows are fine-grained from the start.
            self.vsm_page_request
                .after_submit(&self.device, self.vsm_request_frames < 4);
            self.vsm_request_frames = self.vsm_request_frames.saturating_add(1);
        }
        self.staging_ring.end_frame();
        submit_start
    }

    /// Convenience wrapper: acquires a surface texture, renders into it, then
    /// presents it. Use `render_frame_into` + manual `present()` when you need
    /// to add additional passes (e.g. egui) before presentation.
    /// Render one frame from an explicit [`FrameView`] (preferred API).
    pub fn render_frame_view(
        &mut self,
        fv: &FrameView<'_>,
        surface_view: &wgpu::TextureView,
    ) -> Result<(), crate::surface::SurfaceError> {
        self.camera_near = fv.camera.near;
        self.camera_far = fv.camera.far;
        self.frame_object_ids = fv.object_ids.map(<[u64]>::to_vec);
        let mut light_u = fv.lights.to_legacy_uniform();
        light_u.ambient[3] = self.ibl_intensity;
        self.update_light_buffer(&light_u);
        self.current_point_lights = fv.lights.points.clone();
        self.update_cluster_lights(&fv.lights.points, fv.camera);
        self.render_frame_into(fv.objects, surface_view)
    }

    /// Renders a frame of `objects` into the window surface.
    pub fn render_frame(
        &mut self,
        objects: &[RenderObject],
    ) -> Result<(), crate::surface::SurfaceError> {
        let output = crate::surface::acquire_surface_texture(
            self.surface
                .as_ref()
                .ok_or(crate::surface::SurfaceError::Lost)?,
        )?;
        let surface_view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        self.render_frame_into(objects, &surface_view)?;
        self.queue.present(output);
        Ok(())
    }
}

/// `object` with its bounds grown by `margin` metres on every side.
fn widen_bounds(object: &RenderObject, margin: f32) -> RenderObject {
    let grow = redox_math::Vec3::splat(margin);
    RenderObject {
        id: object.id,
        shadow_class: object.shadow_class,
        deforms: object.deforms,
        pose_version: object.pose_version,
        model_matrix: object.model_matrix,
        color: object.color,
        mesh_index: object.mesh_index,
        material_index: object.material_index,
        bounds: redox_math::Aabb {
            min: object.bounds.min - grow,
            max: object.bounds.max + grow,
        },
    }
}
