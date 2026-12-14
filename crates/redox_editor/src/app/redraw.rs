//! Per-frame work: input-driven camera, deferred editor requests, viewport render,
//! egui pass and presentation.

use super::EditorApp;
use crate::commands::resolve_entity;
use crate::render_entities::collect_viewport_draws;
use crate::render_host::{RenderHost, SharedGpu};
use redox_editor_core::builtin_commands::record_spawn;
use redox_editor_core::settings::{EditorSettings, SETTINGS_FILE};
use redox_editor_debugger::CpuSpan;
use redox_editor_scene::WorldSession;
use redox_editor_ui::{AssetKind, EditorMeshProxy, OutlinerAction, egui_to_viewport_coords};
use redox_editor_viewport::{
    ViewportLayout, ViewportLinesPass, ViewportShading, build_editor_overlay_lines,
    build_gizmo_lines, ghost_cube_lines, ghost_move_line, pick_in_quad_pane, pick_unit_cubes,
    place_on_surface, scatter_poses,
};
use redox_math::{Mat4, Transform, Vec3};
use std::time::Instant;

impl EditorApp {
    pub(super) fn on_redraw(&mut self) {
        let frame_start = Instant::now();
        self.tick_camera_and_background();
        self.drain_asset_spawn_requests();
        self.tick_autosave();
        self.sync_assets();
        self.handle_timetravel_status();
        self.handle_viewport_requests();
        self.ensure_gpu();
        self.handle_world_status_requests();
        self.handle_outliner_actions();
        let after_requests = Instant::now();

        let draws = collect_viewport_draws(&self.core.world.lock());
        let entities: Vec<(u32, Transform)> =
            draws.iter().map(|d| (d.entity_id, d.transform)).collect();
        let selected_id = self.core.selection.lock().primary.map(|e| e.id());
        let shading = *self.ui_ctx.shading.lock();
        let layout = *self.ui_ctx.layout.lock();
        if let Some(host) = self.render_host.as_mut() {
            host.runtime = self.settings.viewport;
        }

        self.resize_viewport_target();
        self.sync_material_preview_gpu();
        self.render_viewport(&draws, &entities, selected_id, shading, layout);
        if let Some(host) = &self.render_host {
            if host.runtime.show_stats_overlay {
                *self.ui_ctx.vram_label.lock() = host.last_stats.lines().join(" | ");
            }
        }
        let after_render = Instant::now();
        let full_output = self.build_ui();
        let after_ui = Instant::now();
        self.pick_on_click(&entities);
        {
            let mut world_guard = self.core.world.lock();
            let registry_guard = self.core.registry.lock();
            let mut undo_guard = self.core.undo.lock();
            if let Some(hotkey) = redox_editor_ui::undo_hotkey(&self.egui_ctx) {
                undo_guard.apply_hotkey(hotkey, &mut world_guard, &registry_guard);
            }
        }
        let after_pick = Instant::now();
        self.present(full_output);
        let after_present = Instant::now();
        let span_ms = |from: Instant, to: Instant| to.duration_since(from).as_secs_f32() * 1000.0;
        self.ui_ctx.cpu_timeline.lock().spans = vec![
            CpuSpan {
                name: "editor.requests".to_owned(),
                ms: span_ms(frame_start, after_requests),
            },
            CpuSpan {
                name: "editor.viewport_render".to_owned(),
                ms: span_ms(after_requests, after_render),
            },
            CpuSpan {
                name: "editor.ui".to_owned(),
                ms: span_ms(after_render, after_ui),
            },
            CpuSpan {
                name: "editor.pick".to_owned(),
                ms: span_ms(after_ui, after_pick),
            },
            CpuSpan {
                name: "editor.present".to_owned(),
                ms: span_ms(after_pick, after_present),
            },
        ];
    }

    fn tick_camera_and_background(&mut self) {
        let dt = self.last_frame.elapsed().as_secs_f32().max(1e-4);
        self.last_frame = Instant::now();
        self.fps_accum += dt;
        self.fps_frames += 1;
        if self.fps_accum >= 0.25 {
            let fps = self.fps_frames as f32 / self.fps_accum;
            *self.ui_ctx.fps.lock() = fps;
            *self.ui_ctx.frame_ms.lock() = 1000.0 / fps.max(1.0);
            self.fps_accum = 0.0;
            self.fps_frames = 0;
        }
        self.ui_ctx.profiler.lock().push_ms(dt * 1000.0);

        // Fly cam when RMB held
        if self.rmb_down {
            let mut wish = Vec3::ZERO;
            if self.keys_wasd[0] {
                wish.z += 1.0;
            }
            if self.keys_wasd[2] {
                wish.z -= 1.0;
            }
            if self.keys_wasd[1] {
                wish.x -= 1.0;
            }
            if self.keys_wasd[3] {
                wish.x += 1.0;
            }
            if self.keys_wasd[5] {
                wish.y += 1.0;
            } // E up while flying
            if self.keys_wasd[4] {
                wish.y -= 1.0;
            } // Q down
            self.camera.lock().fly(wish, dt, self.shift_down);
        }

        // PIE: record + tick StateTree demo agent
        {
            let (record, tick_ai) = {
                let pie = self.ui_ctx.pie.lock();
                (pie.running, pie.is_running())
            };
            if record {
                let snap = self
                    .core
                    .registry
                    .lock()
                    .snapshot_world(&self.core.world.lock());
                self.ui_ctx.time_travel.lock().push(snap);
            }
            if tick_ai && let Some(e) = *self.ui_ctx.demo_agent.lock() {
                let mut w = self.core.world.lock();
                if let Some(agent) = w.get_component_mut::<redox_gameplay::StateTreeComponent>(e) {
                    let dist = self.ui_ctx.graph.lock().distance_preview;
                    agent.tick_with_distance(dist, dt);
                    self.ui_ctx.graph.lock().sync_from_agent(agent);
                }
            }
        }

        // Auto world streaming (~4 Hz) while a session is open
        self.stream_accum += dt;
        if self.stream_accum >= 0.25 {
            self.stream_accum = 0.0;
            if let Some(session) = self.ui_ctx.world_session.lock().as_mut() {
                let eye = self.camera.lock().eye;
                session.tick(&mut self.core.world.lock(), eye);
            }
        }
    }

    fn drain_asset_spawn_requests(&mut self) {
        // Drain AssetBrowser spawn requests → Transform + mesh proxy marker
        for req in self.ui_ctx.drain_asset_spawns() {
            let label = req.label.clone().unwrap_or_else(|| {
                req.path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("asset")
                    .to_string()
            });
            self.core.undo.lock().begin(format!("Place {label}"));
            let e = {
                let mut w = self.core.world.lock();
                let e = w.spawn(); // undo: tx
                w.add_component(e, Transform::default()); // undo: tx
                if req.kind == AssetKind::Mesh {
                    w.add_component(
                        // undo: tx
                        e,
                        EditorMeshProxy {
                            path: req.path.clone(),
                            label: Some(label.clone()),
                        },
                    );
                }
                e
            };
            record_spawn(&self.core, e);
            self.core.undo.lock().commit();
            self.core.selection.lock().set_primary(Some(e));
            self.ui_ctx.log(format!(
                "[INFO] Spawned {} proxy for {}",
                label,
                req.path.display()
            ));
        }
    }

    fn handle_viewport_requests(&mut self) {
        let status = self.ui_ctx.core.status.lock().clone();
        if status == "bake_meshlets" {
            self.handle_meshlet_bake();
            self.ui_ctx.core.status.lock().clear();
        } else if self.ui_ctx.packager.lock().status == "queue_bake_meshlets" {
            self.ui_ctx.packager.lock().status.clear();
            self.handle_meshlet_bake();
        } else if status == "viewport_screenshot" {
            let path =
                std::env::temp_dir().join(format!("redox_viewport_{}.png", std::process::id()));
            let msg = match self.render_host.as_ref() {
                Some(host) => match host.screenshot_to_png(&path) {
                    Ok(()) => format!("[INFO] Viewport saved to {}", path.display()),
                    Err(err) => format!("[ERR] Screenshot failed: {err}"),
                },
                None => "[ERR] Screenshot: renderer not ready".into(),
            };
            self.ui_ctx.log(msg);
            self.ui_ctx.core.status.lock().clear();
        } else if let Some(field) = status.strip_prefix("viewport_toggle:") {
            let mut v = self.settings.viewport;
            match field {
                "procedural_sky" => v.procedural_sky = !v.procedural_sky,
                "gi_enabled" => v.gi_enabled = !v.gi_enabled,
                "fog_enabled" => v.fog_enabled = !v.fog_enabled,
                "sdf_debug" => v.sdf_debug = !v.sdf_debug,
                _ => {}
            }
            self.settings.viewport = v;
            let _ = self.settings.save(std::path::Path::new(SETTINGS_FILE));
            self.ui_ctx
                .log(format!("[INFO] Viewport setting updated: {field}"));
            self.ui_ctx.core.status.lock().clear();
        }
    }

    fn handle_meshlet_bake(&mut self) {
        let assets_root = self
            .files
            .project()
            .map(|p| p.root().join(p.manifest().assets_root.as_str()));
        let sources =
            crate::meshlet_bake::collect_meshlet_bake_sources(&self.ui_ctx, assets_root.as_deref());
        let entity_id = self.ui_ctx.core.selection.lock().primary.map(|e| e.id());
        let transform = {
            let world = self.core.world.lock();
            entity_id
                .and_then(|id| {
                    world
                        .all_entities()
                        .find(|e| e.id() == id)
                        .and_then(|e| world.get_component::<Transform>(e).copied())
                })
                .map(|t| t.matrix())
                .unwrap_or(Mat4::IDENTITY)
        };
        let mut packager = self.ui_ctx.packager.lock();
        match packager.bake_meshlets_from_paths(&sources) {
            Err(e) => {
                let msg = format!("Meshlet bake failed: {e:#}");
                packager.status = msg.clone();
                self.ui_ctx.log(format!("[ERR] {msg}"));
            }
            Ok(mut outcome) => {
                if let Some(host) = self.render_host.as_mut() {
                    outcome.gpu_register_line =
                        host.register_meshlet_bake(&outcome, transform, entity_id);
                    let _ = packager.finalize_meshlet_gpu_register(&outcome);
                }
                let msg = format!(
                    "[INFO] Bake meshlets: {} from {} → {} ({})",
                    outcome.meshlet_count,
                    outcome.source.display(),
                    outcome.cache_path.display(),
                    outcome.gpu_register_line
                );
                self.ui_ctx.log(msg);
            }
        }
    }

    fn handle_timetravel_status(&mut self) {
        {
            let status = self.ui_ctx.core.status.lock().clone();
            if let Some(rest) = status.strip_prefix("tt_scrub:") {
                if let Ok(idx) = rest.parse::<usize>() {
                    let mut world_g = self.core.world.lock();
                    let registry_g = self.core.registry.lock();
                    self.ui_ctx
                        .time_travel
                        .lock()
                        .restore(&mut world_g, &registry_g, idx);
                }
                self.ui_ctx.core.status.lock().clear();
            } else if status == "bake_report" {
                match self.ui_ctx.packager.lock().write_bake_report() {
                    Ok(msg) => self.ui_ctx.log(format!("[INFO] {msg}")),
                    Err(e) => self.ui_ctx.log(format!("[ERR] {e}")),
                }
                self.ui_ctx.core.status.lock().clear();
            }
        }
    }

    fn ensure_gpu(&mut self) {
        if self.shared_gpu.is_none() {
            let window_clone = self.window.clone();
            let boot = pollster::block_on(SharedGpu::request(window_clone));
            let mut host =
                RenderHost::new(boot.device, boot.queue, &boot.shared.adapter, 1280, 720);
            let mut renderer = egui_wgpu::Renderer::new(
                host.device(),
                boot.shared.config.format,
                egui_wgpu::RendererOptions::default(),
            );
            let lp = ViewportLinesPass::new(host.device());
            let tex_id = renderer.register_native_texture(
                host.device(),
                host.color_view(),
                wgpu::FilterMode::Linear,
            );
            self.egui_renderer = Some(renderer);
            self.lines_pass = Some(lp);
            self.viewport_tex_id = Some(tex_id);
            host.runtime = self.settings.viewport;
            self.render_host = Some(host);
            self.shared_gpu = Some(boot.shared);
            self.ui_ctx.log(
                                "[INFO] SharedGpu + RenderHost 1280x720 (full Renderer PBR+VSM+bloom+Sharp AA; VG idle until VirtualMesh entities exist)",
                            );
        }
    }

    fn handle_world_status_requests(&mut self) {
        {
            let status = self.ui_ctx.core.status.lock().clone();
            if status == "git_refresh" {
                {
                    let mut git = self.ui_ctx.git.lock();
                    git.refresh(&self.core.world.lock());
                    if let Err(err) = git.refresh_scene_git() {
                        self.ui_ctx.log(format!("[WARN] Scene git refresh: {err}"));
                    }
                }
                self.ui_ctx.log("[INFO] Git/OFPA status refreshed");
                self.ui_ctx.core.status.lock().clear();
            } else if status == "git_scene_commit" {
                let message = self.ui_ctx.scene_commit_message.lock().clone();
                match self.ui_ctx.git.lock().commit_tracked_scene(&message) {
                    Ok(()) => {
                        self.ui_ctx.log("[INFO] Scene commit created");
                        let _ = self.ui_ctx.git.lock().refresh_scene_git();
                    }
                    Err(err) => self
                        .ui_ctx
                        .log(format!("[WARN] Scene commit failed: {err}")),
                }
                self.ui_ctx.core.status.lock().clear();
            } else if status == "git_scene_pull" {
                match self.ui_ctx.git.lock().pull_ff_only_tracked() {
                    Ok(()) => {
                        self.ui_ctx.log("[INFO] Scene pull (ff-only) completed");
                        let _ = self.ui_ctx.git.lock().refresh_scene_git();
                    }
                    Err(err) => self.ui_ctx.log(format!("[WARN] Scene pull failed: {err}")),
                }
                self.ui_ctx.core.status.lock().clear();
            } else if let Some(path) = status.strip_prefix("open_world:") {
                // Agent E: World menu / suggest_world_roots → open_world:<path>
                match WorldSession::open_path(path) {
                    Ok(session) => {
                        self.ui_ctx.git.lock().set_world_root(&session.root);
                        self.ui_ctx.git.lock().refresh(&self.core.world.lock());
                        self.ui_ctx
                            .log(format!("[INFO] Opened world {}", session.root.display()));
                        *self.ui_ctx.world_session.lock() = Some(session);
                    }
                    Err(e) => {
                        self.ui_ctx.log(format!("[WARN] Open world failed: {e}"));
                    }
                }
                self.ui_ctx.core.status.lock().clear();
            } else if status == "validation_refresh" {
                self.refresh_validation();
                self.ui_ctx.core.status.lock().clear();
            } else if let Some(rest) = status.strip_prefix("snap:") {
                if let Ok(id) = rest.parse::<u32>()
                    && let Some(e) = resolve_entity(&self.core.world.lock(), id)
                {
                    let pos = self
                        .core
                        .world
                        .lock()
                        .get_component::<Transform>(e)
                        .map(|t| t.translation)
                        .unwrap_or(Vec3::ZERO);
                    let (new_pos, new_rot) =
                        place_on_surface(pos, 0.5, Some(&mut self.physics.lock()), &[e]);
                    if let Some(t) = self.core.world.lock().get_component_mut::<Transform>(e) {
                        t.translation = new_pos;
                        t.rotation = new_rot;
                    }
                    self.ui_ctx.log(format!(
                        "[INFO] Surface snap entity #{id} → y={:.2}",
                        new_pos.y
                    ));
                    self.ui_ctx
                        .git
                        .lock()
                        .refresh_from_world(&self.core.world.lock());
                }
                self.ui_ctx.core.status.lock().clear();
            } else if status == "hello.greet" {
                self.run_editor_command("hello.greet");
                self.ui_ctx.core.status.lock().clear();
            }
        }
    }

    fn handle_outliner_actions(&mut self) {
        {
            let actions: Vec<_> = std::mem::take(&mut *self.ui_ctx.pending_actions.lock());
            for action in actions {
                match action {
                    OutlinerAction::LoadCell(cell) => {
                        if let Some(session) = self.ui_ctx.world_session.lock().as_mut() {
                            match session.force_load(&mut self.core.world.lock(), cell) {
                                Ok(()) => self
                                    .ui_ctx
                                    .log(format!("[INFO] Loaded cell ({},{})", cell.x, cell.y)),
                                Err(e) => self.ui_ctx.log(format!("[WARN] Load cell failed: {e}")),
                            }
                        }
                    }
                    OutlinerAction::UnloadCell(cell) => {
                        if let Some(session) = self.ui_ctx.world_session.lock().as_mut() {
                            session.force_unload(&mut self.core.world.lock(), cell);
                            self.ui_ctx
                                .log(format!("[INFO] Unloaded cell ({},{})", cell.x, cell.y));
                        }
                    }
                    OutlinerAction::FocusActor { id, .. } => {
                        for e in self.core.world.lock().all_entities() {
                            if self
                                .core
                                .world
                                .lock()
                                .get_component::<redox_scene::StreamedActor>(e)
                                .is_some_and(|a| a.id == id)
                            {
                                if let Some(t) = self
                                    .core
                                    .world
                                    .lock()
                                    .get_component::<Transform>(e)
                                    .copied()
                                {
                                    self.camera.lock().focus_on(
                                        redox_math::Aabb::from_center_size(
                                            t.translation,
                                            Vec3::splat(2.0),
                                        ),
                                    );
                                }
                                break;
                            }
                        }
                    }
                    OutlinerAction::FocusScene(guid) => {
                        let world = self.core.world.lock();
                        let entity = world.all_entities().find(|e| {
                            world
                                .get_component::<redox_scene::EntityGuid>(*e)
                                .is_some_and(|g| *g == guid)
                        });
                        drop(world);
                        if let Some(entity) = entity {
                            if let Some(t) = self
                                .core
                                .world
                                .lock()
                                .get_component::<Transform>(entity)
                                .copied()
                            {
                                self.camera
                                    .lock()
                                    .focus_on(redox_math::Aabb::from_center_size(
                                        t.translation,
                                        Vec3::splat(2.0),
                                    ));
                            }
                        }
                    }
                    OutlinerAction::RevertActor { cell, id } => {
                        let reverted = self.ui_ctx.git.lock().revert_actor(cell.x, cell.y, &id);
                        if let Some(session) = self.ui_ctx.world_session.lock().as_mut() {
                            session.force_unload(&mut self.core.world.lock(), cell);
                            let _ = session.force_load(&mut self.core.world.lock(), cell);
                        }
                        self.ui_ctx.log(format!(
                            "[INFO] Revert {id} cell ({},{}) git={}",
                            cell.x, cell.y, reverted
                        ));
                        self.ui_ctx
                            .git
                            .lock()
                            .refresh_from_world(&self.core.world.lock());
                    }
                }
            }
        }
    }

    /// Resize the RTT to last frame's dock viewport rect; re-register the egui texture.
    fn sync_material_preview_gpu(&mut self) {
        let session_snapshot = self.ui_ctx.material.lock().clone();
        // F5-03: the preview shows the selected entity's overrides over the
        // open graph's defaults, resolved by name in the sync call.
        let preview_overrides: Vec<redox_render::MaterialParamOverride> = {
            let selection = self.core.selection.lock();
            match selection.primary {
                Some(entity) => {
                    let world = self.core.world.lock();
                    world
                        .get_component::<redox_render::MaterialParamOverrides>(entity)
                        .map(|o| o.values.clone())
                        .unwrap_or_default()
                }
                None => Vec::new(),
            }
        };
        if let Some(host) = self.render_host.as_mut() {
            host.sync_material_preview(
                session_snapshot.as_ref(),
                &mut self.material_graph_registry,
                &preview_overrides,
            );
            if let (Some(view), Some(gpu_renderer), Some(engine)) = (
                host.material_preview_view(),
                self.egui_renderer.as_mut(),
                host.renderer.as_ref(),
            ) {
                if self.material_preview_tex_id.is_none() {
                    self.material_preview_tex_id = Some(gpu_renderer.register_native_texture(
                        &engine.device,
                        view,
                        wgpu::FilterMode::Linear,
                    ));
                }
                if let Some(id) = self.material_preview_tex_id {
                    *self.ui_ctx.material_preview_tex.lock() = Some(id);
                }
            }
            if let Some(session) = session_snapshot.as_ref() {
                crate::material_preview_host::register_open_material(
                    &mut self.material_graph_registry,
                    session,
                );
                if let Some(renderer) = host.renderer.as_mut() {
                    renderer.register_material_graphs_by_id(self.material_graph_registry.as_map());
                }
            }
        }
    }

    fn resize_viewport_target(&mut self) {
        let renderer = self
            .egui_renderer
            .as_mut()
            .expect("ensure_gpu() created the egui renderer earlier in this frame");
        if let (Some(host), Some(rect)) = (self.render_host.as_mut(), *self.viewport_rect.lock()) {
            let ppp = self.window.scale_factor() as f32;
            let w = (rect.width() * ppp).round().max(1.0) as u32;
            let h = (rect.height() * ppp).round().max(1.0) as u32;
            if host.size() != (w, h) {
                host.resize(w, h);
                self.camera.lock().set_viewport_size(w, h);
                if let Some(old) = self.viewport_tex_id.take() {
                    renderer.free_texture(&old);
                }
                self.viewport_tex_id = Some(renderer.register_native_texture(
                    host.device(),
                    host.color_view(),
                    wgpu::FilterMode::Linear,
                ));
            }
        }
    }

    fn render_viewport(
        &mut self,
        draws: &[redox_editor_viewport::ViewportDrawItem],
        entities: &[(u32, Transform)],
        selected_id: Option<u32>,
        shading: ViewportShading,
        layout: ViewportLayout,
    ) {
        if let Some(host) = self.render_host.as_mut() {
            let cam = self.camera.lock().clone();
            let (project_root, assets_root) = self
                .files
                .project()
                .map(|p| {
                    let assets = p.root().join(p.manifest().assets_root.as_str());
                    (Some(p.root().to_path_buf()), Some(assets))
                })
                .unwrap_or((None, Some(std::path::PathBuf::from("assets"))));
            let world = self.core.world.lock();
            let plan = redox_editor_viewport::ViewportShadingPlan::resolve(shading);
            let fps = *self.ui_ctx.fps.lock();
            let cpu_ms = *self.ui_ctx.frame_ms.lock();
            match layout {
                ViewportLayout::Quad => {
                    host.render_quad(
                        &cam,
                        draws,
                        selected_id,
                        shading,
                        assets_root.as_deref(),
                        project_root.as_deref(),
                        Some(&*world),
                    );
                }
                ViewportLayout::Single => {
                    host.render(
                        &cam,
                        draws,
                        selected_id,
                        shading,
                        assets_root.as_deref(),
                        project_root.as_deref(),
                        Some(&*world),
                    );
                }
            }
            host.record_stats(fps, cpu_ms, &plan);
            if let Some(lp) = self.lines_pass.as_ref()
                && layout == ViewportLayout::Single
            {
                let mut encoder =
                    host.device()
                        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                            label: Some("lines_encoder"),
                        });
                let gizmo_pose = selected_id.and_then(|id| {
                    entities
                        .iter()
                        .find(|(eid, _)| *eid == id)
                        .map(|(_, t)| (t.translation, t.rotation))
                });
                let cell_size = self
                    .ui_ctx
                    .world_session
                    .lock()
                    .as_ref()
                    .map(|s| s.manifest.cell_size)
                    .unwrap_or(16.0);
                let mut overlay = build_editor_overlay_lines(cell_size);
                if let Some((origin, rotation)) = gizmo_pose {
                    let g = self.gizmo.lock();
                    overlay.extend(build_gizmo_lines(
                        origin, rotation, g.space, g.mode, g.hovered, g.handle,
                    ));
                }
                overlay.extend(host.wireframe_overlay.clone());
                if *self.ui_ctx.show_git_ghosts.lock() {
                    let ghosts = self.ui_ctx.git.lock().ghosts.clone();
                    let w = self.core.world.lock();
                    for (id, old) in &ghosts {
                        overlay.extend(ghost_cube_lines(old.translation, [1.0, 0.85, 0.2, 0.7]));
                        for e in w.all_entities() {
                            if w.get_component::<redox_scene::StreamedActor>(e)
                                .is_some_and(|a| a.id == *id)
                            {
                                if let Some(t) = w.get_component::<Transform>(e) {
                                    overlay.push(ghost_move_line(old.translation, t.translation));
                                }
                                break;
                            }
                        }
                    }
                }
                lp.render(&mut encoder, &host.viewport, host.queue(), &cam, &overlay);
                host.queue().submit(Some(encoder.finish()));
            }
        }
    }

    fn pick_on_click(&mut self, entities: &[(u32, Transform)]) {
        let is_click = self.egui_ctx.input(|i| i.pointer.primary_clicked());
        let hover_pos = self.egui_ctx.input(|i| i.pointer.hover_pos());
        let alt = self.egui_ctx.input(|i| i.modifiers.alt);
        if is_click
            && !alt
            && self.gizmo.lock().handle.is_none()
            && let (Some(pos), Some(rect), Some(host)) = (
                hover_pos,
                *self.viewport_rect.lock(),
                self.render_host.as_ref(),
            )
        {
            let vp = &host.viewport;
            let ppp = self.window.scale_factor() as f32;
            if let Some((x, y)) = egui_to_viewport_coords(pos, rect, ppp, vp.size) {
                let brush_on = self.ui_ctx.brush.lock().active;
                let uv = redox_math::Vec2::new(
                    (x as f32 + 0.5) / vp.size.0 as f32,
                    (y as f32 + 0.5) / vp.size.1 as f32,
                );
                let cam = self.camera.lock().clone();
                let layout = *self.ui_ctx.layout.lock();
                let (origin, dir) = if layout == ViewportLayout::Quad {
                    let q = pick_in_quad_pane(uv, &cam, vp.size);
                    (q.origin, q.dir)
                } else {
                    redox_editor_viewport::gizmo::screen_ray(
                        uv,
                        cam.view_matrix(),
                        cam.proj_matrix(),
                        vp.size,
                    )
                };
                if brush_on {
                    // Hit y=0 plane
                    if dir.y.abs() > 1e-4 {
                        let t = -origin.y / dir.y;
                        if t > 0.0 {
                            let hit = origin + dir * t;
                            let (settings, kind) = {
                                let b = self.ui_ctx.brush.lock();
                                (b.settings.clone(), b.kind.clone())
                            };
                            let poses = scatter_poses(
                                hit,
                                settings.radius,
                                settings.density,
                                (hit.x * 1000.0) as u64 ^ (hit.z * 1000.0) as u64,
                            );
                            self.core.undo.lock().begin("Brush Stroke");
                            if let Some(session) = self.ui_ctx.world_session.lock().as_mut() {
                                let n = session.paint_actors(
                                    &mut self.core.world.lock(),
                                    &poses,
                                    &kind,
                                );
                                self.ui_ctx.log(format!(
                                    "[INFO] Brush painted {n} × {kind} at ({:.1},{:.1})",
                                    hit.x, hit.z
                                ));
                                self.ui_ctx
                                    .git
                                    .lock()
                                    .refresh_from_world(&self.core.world.lock());
                            } else {
                                let mut spawned = Vec::with_capacity(poses.len());
                                {
                                    let mut w = self.core.world.lock();
                                    for (p, yaw) in poses {
                                        let e = w.spawn(); // undo: tx
                                        w.add_component(
                                            // undo: tx
                                            e,
                                            Transform {
                                                translation: p + Vec3::Y * 0.5,
                                                rotation: redox_math::Quat::from_rotation_y(yaw),
                                                scale: Vec3::ONE,
                                            },
                                        );
                                        spawned.push(e);
                                    }
                                }
                                for e in spawned {
                                    record_spawn(&self.core, e);
                                }
                            }
                            self.core.undo.lock().commit();
                        }
                    }
                } else if let Some(id) = pick_unit_cubes(entities, origin, dir) {
                    if let Some(entity) = resolve_entity(&self.core.world.lock(), id) {
                        self.core.selection.lock().set_primary(Some(entity));
                        self.ui_ctx.log(format!(
                            "[INFO] Picked entity #{} at ({x},{y})",
                            entity.id()
                        ));
                    }
                } else {
                    self.core.selection.lock().clear();
                }
            }
        }
    }

    fn present(&mut self, mut full_output: egui::FullOutput) {
        let gpu = self
            .shared_gpu
            .as_ref()
            .expect("ensure_gpu() created the GPU earlier in this frame");
        let surf = &gpu.surface;
        let cfg = &gpu.config;
        let renderer = self
            .egui_renderer
            .as_mut()
            .expect("ensure_gpu() created the egui renderer earlier in this frame");
        self.egui_winit
            .handle_platform_output(&self.window, full_output.platform_output);

        let host = self
            .render_host
            .as_ref()
            .expect("ensure_gpu() created the render host earlier in this frame");
        let dev = host.device();
        let que = host.queue();

        let screen_desc = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [cfg.width, cfg.height],
            pixels_per_point: self.window.scale_factor() as f32,
        };
        for (id, image_deltas) in &full_output.textures_delta.set {
            for image_delta in image_deltas {
                renderer.update_texture(dev, que, *id, image_delta);
            }
        }

        let tris = self
            .egui_ctx
            .tessellate(full_output.shapes, full_output.pixels_per_point);
        let mut encoder = dev.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("editor_encoder"),
        });
        renderer.update_buffers(dev, que, &mut encoder, &tris, &screen_desc);
        let frame = match redox_render::acquire_surface_texture(surf) {
            Ok(f) => f,
            Err(redox_render::SurfaceError::Lost) => {
                surf.configure(dev, cfg);
                return;
            }
            Err(e) => {
                log::warn!("surface error: {e:?}");
                return;
            }
        };
        let view = frame.texture.create_view(&Default::default());
        {
            let rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("editor_egui_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    depth_slice: None,
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.08,
                            g: 0.08,
                            b: 0.10,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let mut rpass = rpass.forget_lifetime();
            renderer.render(&mut rpass, &tris, &screen_desc);
        }
        for id in &full_output.textures_delta.free {
            renderer.free_texture(id);
        }
        // egui 0.36 panics when a texture delta is dropped unhandled; this one is done.
        full_output.textures_delta.clear();
        que.submit(Some(encoder.finish()));
        que.present(frame);
        self.window.request_redraw();
    }

    /// Re-runs scene validation for the Issues tab.
    pub(super) fn refresh_validation(&mut self) {
        let Some(level) = self.files.level() else {
            return;
        };
        let assets_root = self
            .files
            .project()
            .map(|p| p.root().join(p.manifest().assets_root.as_str()));
        let (asset_registry, reference_index) = self
            .assets
            .as_ref()
            .map(|s| (Some(s.registry()), Some(s.reference_index())))
            .unwrap_or((None, None));
        let world = self.core.world.lock();
        let registry = self.core.registry.lock();
        let mut model = self.ui_ctx.validation.lock();
        model.load_report = self.files.last_load_report().clone();
        model.validate_open_level(
            &world,
            &registry,
            level,
            assets_root.as_deref(),
            asset_registry,
            reference_index,
        );
    }
}
