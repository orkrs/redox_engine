//! Per-frame work: input-driven camera, deferred editor requests, viewport render,
//! egui pass and presentation.

use super::{EditorApp, assets::{apply_editor_history, HistoryAction}};
use crate::commands::resolve_entity;
use crate::render_entities::collect_editor_viewport_draws;
use crate::render_host::{RenderHost, SharedGpu};
use redox_editor_core::builtin_commands::record_spawn;
use redox_editor_core::settings::{EditorSettings, SETTINGS_FILE};
use redox_editor_debugger::CpuSpan;
use redox_editor_scene::WorldSession;
use redox_editor_ui::{AssetKind, EditorMeshProxy, OutlinerAction, egui_to_viewport_coords};
use redox_editor_viewport::{
    ViewportLayout, ViewportLinesPass, ViewportShading, build_editor_overlay_lines,
    build_gizmo_lines, ghost_cube_lines, ghost_move_line, pick_in_quad_pane, pick_affine_unit_cubes, cycle_affine_unit_cubes,
    place_on_surface, scatter_poses,
};
use redox_math::{Mat4, Transform, Vec3};
use std::time::Instant;

// The Asset Browser remains the ordinary placement entry point. Exposing a
// clip here requires only editor-local state; the source asset stays unchanged.
pub(crate) fn imported_preview(path: &std::path::Path) -> Option<redox_editor_ui::SkinPreviewClips> {
    let bytes = std::fs::read(path).ok()?;
    if !redox_anim::gltf_import::has_skinned_mesh(&bytes) {
        return None;
    }
    import_preview_catalog(path).ok().flatten()
}

fn import_preview_catalog(path: &std::path::Path) -> Result<Option<redox_editor_ui::SkinPreviewClips>, String> {
    let Some(model) = crate::render_host::load_rig(path)? else { return Ok(None) };
    let clips: Vec<_> = model.clips.iter()
        .filter(|clip| clip.duration.is_finite() && clip.duration >= 0.0)
        .map(|clip| (clip.name.clone(), clip.duration))
        .collect();
    Ok((!clips.is_empty()).then_some(redox_editor_ui::SkinPreviewClips(clips)))
}

type SceneAnimationPreview = redox_editor_core::markers::SceneAnimationPreview;

fn registered_ref(
    requested: &std::path::Path,
    assets: &redox_asset::AssetRegistry,
) -> Option<(String, String)> {
    let root = assets.root().canonicalize().ok()?;
    let file = requested.canonicalize().ok()?;
    let relative = file.strip_prefix(root).ok()?.components()
        .map(|part| part.as_os_str().to_str())
        .collect::<Option<Vec<_>>>()?.join("/");
    let guid = assets.guid_of(&relative)?;
    Some((guid.to_string(), relative))
}

pub(crate) fn place_asset_preview(
    world: &mut redox_ecs::World,
    req: &redox_editor_ui::AssetSpawnRequest,
    label: &str,
    preview: Option<redox_editor_ui::SkinPreviewClips>,
    assets: Option<&redox_asset::AssetRegistry>,
) -> redox_ecs::Entity {
    let entity = world.spawn();
    world.add_component(entity, Transform::default());
    if req.kind == AssetKind::Mesh {
        if let Some((guid, path)) = assets.and_then(|assets| registered_ref(&req.path, assets)) {
            let mut refs = redox_scene::AssetRefs::default();
            refs.set("MeshHandle", Some(guid), Some(path));
            world.add_component(entity, redox_render::MeshHandle::default());
            world.add_component(entity, refs);
            world.add_component(entity, redox_scene::Name(label.to_owned()));
        } else {
            // An unregistered external preview is not a portable scene asset.
            world.add_component(entity, EditorMeshProxy {
                path: req.path.clone(),
                label: Some(label.to_owned()),
            });
        }
    }
    if let Some(preview) = preview {
        world.add_component(entity, SceneAnimationPreview {
            clip: preview.0[0].0.clone(),
            time: 0.0,
        });
        world.add_component(entity, preview);
    }
    entity
}

#[derive(Clone, Debug)]
struct CatalogWatch {
    path: std::path::PathBuf,
    next: Instant,
    files: Vec<(std::path::PathBuf, Option<(u64, std::time::SystemTime)>)>,
}

/// Restores the selected entity's transient clip catalog from its durable
/// reference and saved choice; it never replaces the saved clip or playhead.
pub(crate) fn sync_preview_catalog(
    world: &mut redox_ecs::World,
    entity: redox_ecs::Entity,
    assets: &redox_asset::AssetRegistry,
) {
    if world.get_component::<SceneAnimationPreview>(entity).is_none() {
        return;
    }
    let Some(relative) = world.get_component::<redox_scene::AssetRefs>(entity)
        .and_then(|refs| refs.get("MeshHandle"))
        .and_then(|asset| {
            let guid = asset.guid.as_deref()?.parse().ok()?;
            assets.path_of(guid)
        })
    else {
        world.remove_component::<CatalogWatch>(entity);
        world.remove_component::<redox_editor_ui::SkinPreviewClips>(entity);
        return;
    };
    let path = assets.root().join(relative);
    let stamp = |file: &std::path::Path| {
        let metadata = std::fs::metadata(file).ok()?;
        Some((metadata.len(), metadata.modified().ok()?))
    };
    let now = Instant::now();
    if let Some(watch) = world.get_component_mut::<CatalogWatch>(entity)
        && watch.path == path
    {
        if watch.next > now {
            return;
        }
        watch.next = now + std::time::Duration::from_millis(250);
        if !watch.files.iter().any(|(file, before)| stamp(file) != *before) {
            return;
        }
    }
    let mut files = redox_asset::loose_gltf_dependencies(&path);
    files.push(path.clone());
    let watch = CatalogWatch {
        path: path.clone(),
        next: now + std::time::Duration::from_millis(250),
        files: files.into_iter().map(|file| {
            let before = stamp(&file);
            (file, before)
        }).collect(),
    };
    world.add_component(entity, watch);
    match import_preview_catalog(&path) {
        Ok(Some(catalog)) => {
            if let Some(saved) = world.get_component::<SceneAnimationPreview>(entity)
                .cloned()
                && let Some(transport) = world.get_component_mut::<redox_editor_core::preview_transport::SkinPreviewTransport>(entity)
            {
                transport.synchronize(&saved);
                if let Some((_, duration)) = catalog.0.iter().find(|(name, _)| name == &saved.clip) {
                    transport.reconcile_duration(*duration);
                } else {
                    transport.playing = false;
                }
            }
            world.add_component(entity, catalog);
        }
        Ok(None) => {
            world.remove_component::<redox_editor_ui::SkinPreviewClips>(entity);
            world.remove_component::<redox_editor_core::preview_transport::SkinPreviewTransport>(entity);
        }
        // Keep the last working catalog during malformed/interrupted edits.
        Err(_) => {}
    };
}

impl EditorApp {
    pub(super) fn on_redraw(&mut self) {
        let frame_start = Instant::now();
        let preview_delta = self.last_frame.elapsed().as_secs_f32();
        self.tick_camera_and_background();
        self.ensure_project_assets();
        self.drain_asset_spawn_requests();
        self.tick_autosave();
        self.sync_assets();
        self.handle_timetravel_status();
        self.handle_viewport_requests();
        self.ensure_gpu();
        self.update_linked_viewport();
        self.handle_world_status_requests();
        self.handle_outliner_actions();
        let selected = self.core.selection.lock().primary;
        {
            let mut world = self.core.world.lock();
            if let Some(assets) = self.assets.as_ref() {
                refresh_preview_catalogs(&mut world, selected, assets.registry());
            }
            redox_editor_ui::skin_preview::advance_previews(&mut world, preview_delta);
            redox_editor_ui::translation_track::advance_previews(&mut world, preview_delta);
        }
        let after_requests = Instant::now();

        let mut draws = collect_main_viewport_draws(&self.core.world.lock());
        if let Some(assets) = &self.assets {
            crate::render_entities::resolve_project_draws(&mut draws, assets.registry());
        }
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
        self.pick_on_click(&draws);
        let history_target = self.ui_ctx.pending_history_jump.lock().take();
        if let Some(position) = history_target {
            apply_editor_history(&self.core, self.assets.as_mut(), HistoryAction::Goto(position));
        }
        if let Some(hotkey) = redox_editor_ui::undo_hotkey(&self.egui_ctx) {
            let action = match hotkey {
                redox_editor_core::undo::UndoHotkey::Undo => HistoryAction::Undo,
                redox_editor_core::undo::UndoHotkey::Redo => HistoryAction::Redo,
            };
            apply_editor_history(&self.core, self.assets.as_mut(), action);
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
            let preview = if req.kind == AssetKind::Mesh {
                imported_preview(&req.path)
            } else {
                None
            };
            self.core.undo.lock().begin(format!("Place {label}"));
            let e = place_asset_preview(
                &mut self.core.world.lock(), &req, &label, preview,
                self.assets.as_ref().map(|service| service.registry()),
            );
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

    fn update_linked_viewport(&mut self) {
        if !self.linked_scenes.open {
            if let Some(texture)=self.linked_scenes.preview_texture.take()
                && let Some(renderer)=self.egui_renderer.as_mut() {
                renderer.free_texture(&texture);
            }
            self.linked_render_host=None;
            self.linked_scenes.preview_requested=false;
            self.linked_scenes.follow_edits=false;
            return;
        }
        if !std::mem::take(&mut self.linked_scenes.preview_requested) { return; }
        let (Some(main),Some(shared),Some(renderer))=(
            self.render_host.as_ref(),self.shared_gpu.as_ref(),self.egui_renderer.as_mut()
        ) else { return; };
        let host=self.linked_render_host.get_or_insert_with(|| {
            RenderHost::new(main.device().clone(),main.queue().clone(),&shared.adapter,320,240)
        });
        let mut camera=self.camera.lock().clone();
        camera.set_viewport_size(320,240);
        let assets=self.assets.as_ref().map(|assets| assets.registry());
        if self.linked_scenes.render_snapshot(host,&camera,assets,assets.map(|a|a.root()))
            && self.linked_scenes.preview_texture.is_none() {
            self.linked_scenes.preview_texture=Some(renderer.register_native_texture(
                host.device(),host.color_view(),wgpu::FilterMode::Linear));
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
                            crate::commands::focus_scene_actor(&self.ui_ctx, entity, 2.0);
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
            host.preview_lighting = self.files.project()
                .map(|project| project.manifest().viewport_lighting.clone())
                .unwrap_or_default();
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
                    let actor = resolve_entity(&world, id)?;
                    super::viewport_editable_transform(&world, actor)?;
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

    fn pick_on_click(&mut self, draws: &[redox_editor_viewport::ViewportDrawItem]) {
        let is_click = self.egui_ctx.input(|i| i.pointer.primary_clicked());
        let hover_pos = self.egui_ctx.input(|i| i.pointer.hover_pos());
        let modifiers = self.egui_ctx.input(|i| i.modifiers);
        let alt = modifiers.alt;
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
                let selected = self.core.selection.lock().primary.map(|entity| entity.id());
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
                } else if let Some(id) = {
                    let world = self.core.world.lock();
                    viewport_click_hit(viewport_unlocked_pick_models(&world, draws), origin, dir, modifiers, selected)
                } {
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


#[cfg(test)]
mod imported_preview_tests {
    use super::*;

    #[test]
    fn asset_placement_exposes_loose_rig_lift_clip() {
        let data = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../redox_asset/tests/data");
        let preview = imported_preview(&data.join("two_bone_translation_loose.gltf")).unwrap();
        assert_eq!(preview.0, vec![("Lift".to_string(), 1.0)]);
    }

    #[test]
    fn asset_placement_exposes_real_imported_clip_labels_and_duration() {
        let data = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../redox_asset/tests/data");
        let preview = imported_preview(&data.join("two_bone_translation.gltf")).unwrap();
        assert_eq!(preview.0, vec![("Lift".to_string(), 1.0)]);
        assert!(imported_preview(&data.join("gltf_node_instances.gltf")).is_none());
    }
}

fn refresh_preview_catalogs(
    world: &mut redox_ecs::World,
    selected: Option<redox_ecs::Entity>,
    assets: &redox_asset::AssetRegistry,
) {
    if let Some(entity) = selected {
        sync_preview_catalog(world,entity,assets);
    }
    // Imported transport already ticks when out of Inspector focus. Refresh
    // that same set before ticking, without waking every idle scene asset.
    use redox_editor_core::preview_transport::SkinPreviewTransport;
    let playing: Vec<_> = world.query::<(redox_ecs::Entity, &SkinPreviewTransport)>()
        .iter(world)
        .filter_map(|(entity, transport)| (transport.playing && Some(entity) != selected).then_some(entity))
        .collect();
    for entity in playing {
        sync_preview_catalog(world,entity,assets);
    }
}

#[cfg(test)]
mod playing_catalog_tests {
    use super::*;
    use redox_editor_core::{GuidResolver, preview_transport::SkinPreviewTransport};
    use redox_editor_scene::SceneDocument;
    use redox_editor_ui::{AssetSpawnRequest, SkinPreviewClips};

    #[test]
    fn hot_reload_of_unselected_actor_does_not_depend_on_inspector() {
        let root = std::env::temp_dir().join(format!("redox-preview-background-{}",std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let data = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../redox_asset/tests/data");
        let bytes = std::fs::read(data.join("mixed_static_lift.gltf")).unwrap();
        let binary = std::fs::read(data.join("Lift.bin")).unwrap();
        std::fs::write(root.join("Lift.bin"),&binary).unwrap();
        let a_path = root.join("a.gltf");
        let b_path = root.join("b.gltf");
        std::fs::write(&a_path,&bytes).unwrap();
        let b_source = String::from_utf8(bytes.clone()).unwrap().replace("Lift.bin","B.bin");
        let b_binary = root.join("B.bin");
        std::fs::write(&b_path,&b_source).unwrap();
        std::fs::write(&b_binary,&binary).unwrap();
        let (assets,_) = redox_asset::AssetRegistry::scan(&root).unwrap();
        let mut world = redox_ecs::World::new();
        let place = |world: &mut redox_ecs::World, path: &std::path::Path| {
            let req = AssetSpawnRequest::new(path.to_path_buf());
            place_asset_preview(world,&req,"Actor",imported_preview(path),Some(&assets))
        };
        let a = place(&mut world,&a_path);
        let b = place(&mut world,&b_path);
        world.get_component_mut::<Transform>(a).unwrap().translation.x = -1.2;
        world.get_component_mut::<Transform>(b).unwrap().translation.x = 1.2;
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::VULKAN;
        let instance = wgpu::Instance::new(desc);
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).ok();
        assert!(adapter.is_some() || std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        let mut host = adapter.map(|adapter| {
            let (device,queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                required_features: crate::render_host::engine_required_features(&adapter),
                required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
                ..Default::default()
            })).unwrap();
            crate::render_host::RenderHost::new(device,queue,&adapter,96,96)
        });
        let camera = redox_editor_viewport::EditorCamera {
            eye: redox_math::Vec3::new(0.0,0.0,5.5), viewport_size: (96,96),
            ..Default::default()
        };
        let mut render = |world: &redox_ecs::World, name: &str| {
            let host = host.as_mut()?;
            let mut draws = crate::render_entities::collect_editor_viewport_draws(world);
            crate::render_entities::resolve_project_draws(&mut draws,&assets);
            assert_eq!(draws.len(),2);
            host.render(&camera,&draws,None,redox_editor_viewport::ViewportShading::Unlit,Some(&root),None,Some(world));
            let png = root.join("frame.png");
            host.screenshot_to_png(&png).unwrap();
            let image = image::open(png).unwrap().to_rgba8();
            if let Some(dir) = std::env::var_os("REDOX_MIXED_SKIN_FRAMES") {
                let dir = std::path::PathBuf::from(dir);
                std::fs::create_dir_all(&dir).unwrap();
                image.save(dir.join(format!("{name}.png"))).unwrap();
            }
            let mut masks = [Vec::new(),Vec::new(),Vec::new()];
            for (x,y,p) in image.enumerate_pixels() {
                if p[0]>170 && p[1]<15 && p[2]<15 { masks[usize::from(x>=48)].push((x,y)); }
                if p[1]>170 && p[0]<15 && p[2]<15 { masks[2].push((x,y)); }
            }
            host.record_stats(0.0,0.0,&redox_editor_viewport::ViewportShadingPlan::resolve(redox_editor_viewport::ViewportShading::Unlit));
            Some((masks,host.last_stats.missing_mesh_count))
        };
        let ag = GuidResolver::ensure(&mut world,a);
        let bg = GuidResolver::ensure(&mut world,b);
        for (actor,time) in [(a,0.125),(b,0.5)] {
            let pose = world.get_component_mut::<SceneAnimationPreview>(actor).unwrap();
            pose.time = time;
            let mut transport = SkinPreviewTransport::new(pose);
            transport.toggle(1.0);
            world.add_component(actor,transport);
        }
        let mut registry = redox_reflect::TypeRegistry::new();
        redox_editor_scene::register_scene_components(&mut registry);
        let cold_saved = root.join("cold.scene.ron");
        SceneDocument::new("Cold").save_as(&cold_saved,&registry,&mut world).unwrap();
        let authored_scene = std::fs::read(&cold_saved).unwrap();
        std::fs::remove_file(&b_binary).unwrap();
        let mut cold = redox_ecs::World::new();
        redox_editor_ui::file_menu::open_project_level(&cold_saved,&registry,&mut cold,&root).unwrap();
        let cold_a = GuidResolver::resolve(&cold,ag).unwrap();
        let cold_b = GuidResolver::resolve(&cold,bg).unwrap();
        refresh_preview_catalogs(&mut cold,Some(cold_a),&assets);
        refresh_preview_catalogs(&mut cold,Some(cold_b),&assets);
        assert!(cold.get_component::<SkinPreviewClips>(cold_b).is_none());
        let lost = render(&cold,"ColdMissingBin");
        std::fs::write(&b_binary,&binary).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        refresh_preview_catalogs(&mut cold,Some(cold_b),&assets);
        let recovered = render(&cold,"ColdBinRecovered");
        assert_eq!(cold.get_component::<SkinPreviewClips>(cold_b).unwrap().0,vec![("Lift".into(),1.0)]);
        assert_eq!(cold.get_component::<SceneAnimationPreview>(cold_b).unwrap().time,0.5);
        assert_eq!(cold.get_component::<SceneAnimationPreview>(cold_a).unwrap().time,0.125);
        assert!(cold.get_component::<SkinPreviewTransport>(cold_b).is_none());
        let reference = cold.get_component::<redox_scene::AssetRefs>(cold_b).unwrap().get("MeshHandle").unwrap();
        let expected_guid = assets.guid_of("b.gltf").unwrap().to_string();
        assert_eq!((reference.guid.as_deref(),reference.path.as_deref()),(Some(expected_guid.as_str()),Some("b.gltf")));
        assert_eq!(std::fs::read(&cold_saved).unwrap(),authored_scene);
        if let (Some((lost,1)),Some((recovered,0))) = (&lost,&recovered) {
            assert_eq!(lost[0],recovered[0],"independent A did not change");
            assert!(lost[0].len()>12 && lost[1].is_empty() && recovered[1].len()>12);
            assert!(lost[2].len()>12 && recovered[2].len()>lost[2].len());
            eprintln!("cold BIN diagnostic 1 -> 0; A red {} -> {}; B red {} -> {}; prop {} -> {}",
                lost[0].len(),recovered[0].len(),lost[1].len(),recovered[1].len(),lost[2].len(),recovered[2].len());
        } else {
            assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none(),"cold BIN should report then clear one viewport diagnostic");
        }
        let tick = |world: &mut redox_ecs::World, selected| {
            refresh_preview_catalogs(world,selected,&assets);
            redox_editor_ui::skin_preview::advance_previews(world,0.125);
        };
        tick(&mut world,Some(b));
        tick(&mut world,Some(a));
        assert_eq!(world.get_component::<SkinPreviewTransport>(a).unwrap().time,0.375);
        assert_eq!(world.get_component::<SkinPreviewTransport>(b).unwrap().time,0.75);
        let before = render(&world,"TwoPlaying");
        std::fs::write(&b_binary,&binary[..binary.len()-1]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        refresh_preview_catalogs(&mut world,Some(a),&assets);
        redox_editor_ui::skin_preview::advance_previews(&mut world,0.0625);
        let broken = render(&world,"OneBinMalformed");
        assert_eq!(world.get_component::<SkinPreviewClips>(b).unwrap().0,vec![("Lift".into(),1.0)]);
        assert!(world.get_component::<SkinPreviewTransport>(b).unwrap().playing);
        assert_eq!(world.get_component::<SkinPreviewTransport>(b).unwrap().time,0.8125);
        assert_eq!(world.get_component::<SkinPreviewTransport>(a).unwrap().time,0.4375);
        let mut repaired_bin = binary.clone();
        repaired_bin[536..540].copy_from_slice(&0.5_f32.to_le_bytes());
        std::fs::write(&b_binary,&repaired_bin).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        refresh_preview_catalogs(&mut world,Some(a),&assets);
        redox_editor_ui::skin_preview::advance_previews(&mut world,0.0625);
        let repaired = render(&world,"IndependentBinRepaired");
        assert!(world.get_component::<SkinPreviewTransport>(b).unwrap().playing);
        assert_eq!(world.get_component::<SkinPreviewTransport>(b).unwrap().time,0.875);
        assert_eq!(world.get_component::<SkinPreviewTransport>(a).unwrap().time,0.5);
        if let (Some((before,0)),Some((broken,1)),Some((repaired,0))) = (&before,&broken,&repaired) {
            assert_ne!(before[0],broken[0]);
            assert_ne!(before[1],broken[1],"last good clip still advances while source is invalid");
            assert_ne!(broken[0],repaired[0]);
            assert_ne!(broken[1],repaired[1],"repaired BIN changes only B's clip model");
            assert_eq!(before[2],broken[2]);
            assert_eq!(before[2],repaired[2]);
        } else {
            assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none(),"expected diagnostics counts 0 → 1 → 0");
        }
        let replacement = b_source.replace(r#""name":"Lift""#,r#""name":"UpdatedLift""#);
        std::fs::write(&b_path,&replacement).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        tick(&mut world,Some(a));
        let b_clip = world.get_component::<SkinPreviewTransport>(b).unwrap();
        eprintln!("after unselected reload playing={} time={} catalog={:?}",b_clip.playing,b_clip.time,world.get_component::<SkinPreviewClips>(b).unwrap().0);
        assert_eq!(world.get_component::<SkinPreviewClips>(b).unwrap().0,vec![("UpdatedLift".into(),1.0)]);
        assert!(!b_clip.playing);
        assert_eq!(b_clip.time,0.875);
        assert_eq!(world.get_component::<SkinPreviewTransport>(a).unwrap().time,0.625);
        assert_eq!(world.get_component::<SkinPreviewClips>(a).unwrap().0,vec![("Lift".into(),1.0)]);
        let after = render(&world,"UnselectedReimported");
        if let (Some((before,_)),Some((after,_))) = (&before,&after) {
            assert!(before.iter().all(|points| points.len()>12));
            assert_ne!(before[0],after[0]);
            assert_ne!(before[1],after[1]);
            assert_eq!(before[2],after[2]);
        }
        let mut registry = redox_reflect::TypeRegistry::new();
        redox_editor_scene::register_scene_components(&mut registry);
        let saved = root.join("actors.scene.ron");
        SceneDocument::new("Actors").save_as(&saved,&registry,&mut world).unwrap();
        let mut live = redox_ecs::World::new();
        redox_editor_ui::file_menu::open_project_level(&saved,&registry,&mut live,&root).unwrap();
        for (guid,time,catalog) in [(ag,0.125,"Lift"),(bg,0.5,"UpdatedLift")] {
            let actor = GuidResolver::resolve(&live,guid).unwrap();
            refresh_preview_catalogs(&mut live,Some(actor),&assets);
            let authored = live.get_component::<SceneAnimationPreview>(actor).unwrap();
            assert_eq!(authored.clip,"Lift");
            assert_eq!(authored.time,time);
            assert!(live.get_component::<SkinPreviewTransport>(actor).is_none());
            assert_eq!(live.get_component::<SkinPreviewClips>(actor).unwrap().0,vec![(catalog.into(),1.0)]);
        }
        if let (Some((after,_)),Some((reopened,_))) = (&after,render(&live,"TwoReopened")) {
            assert_eq!(after[1],reopened[1],"reopened B inherits the edited source's missing-clip bind pose");
            assert_ne!(after[0],reopened[0],"reopened A uses the saved, not the live, time");
            assert_eq!(after[2],reopened[2]);
        }
        assert_eq!(std::fs::read(&a_path).unwrap(),bytes);
        assert_eq!(std::fs::read(&b_path).unwrap(),replacement.as_bytes());
        assert_eq!(std::fs::read(root.join("Lift.bin")).unwrap(),binary);
        assert_eq!(std::fs::read(&b_binary).unwrap(),repaired_bin);
        std::fs::remove_dir_all(&root).unwrap();
    }
}

/// Outliner visibility is an actor-local editor flag (including for Isolate).
/// Compose the hierarchy first so hiding a parent mesh does not remove its
/// transform from a still-visible child. Render and picking share this list.
fn collect_main_viewport_draws(world: &redox_ecs::World) -> Vec<redox_editor_viewport::ViewportDrawItem> {
    use redox_editor_core::Visibility;
    let hidden: std::collections::HashSet<_> = world
        .query::<(redox_ecs::Entity, &Visibility)>()
        .iter(world)
        .filter_map(|(entity, visibility)| (!visibility.0).then_some(entity.id()))
        .collect();
    let mut draws = collect_editor_viewport_draws(world);
    if !hidden.is_empty() {
        draws.retain(|draw| !hidden.contains(&draw.entity_id));
    }
    draws
}

fn viewport_pick_models(draws: &[redox_editor_viewport::ViewportDrawItem]) -> impl Iterator<Item = (u32, Mat4)> + '_ {
    draws.iter().map(|draw| (draw.entity_id, draw.editor_world.unwrap_or_else(|| draw.transform.matrix())))
}

fn viewport_unlocked_pick_models<'a>(
    world: &'a redox_ecs::World,
    draws: &'a [redox_editor_viewport::ViewportDrawItem],
) -> impl Iterator<Item = (u32, Mat4)> + 'a {
    let locked: std::collections::HashSet<_> = world
        .query::<(redox_ecs::Entity, &redox_editor_core::markers::Locked)>()
        .iter(world)
        .map(|(actor, _)| actor.id())
        .collect();
    viewport_pick_models(draws).filter(move |(id, _)| !locked.contains(id))
}

fn viewport_click_hit(
    entities: impl IntoIterator<Item = (u32, Mat4)>, origin: Vec3, direction: Vec3,
    modifiers: egui::Modifiers, selected: Option<u32>,
) -> Option<u32> {
    if modifiers.ctrl && !modifiers.shift && !modifiers.alt {
        cycle_affine_unit_cubes(entities, origin, direction, selected)
    } else {
        pick_affine_unit_cubes(entities, origin, direction)
    }
}

#[cfg(test)]
#[test]
fn alt_free_control_click_cycles_saved_overlapping_cube_actors() {
    use redox_editor_core::{EditorContext,GuidResolver};
    use redox_editor_scene::SceneDocument;
    use redox_scene::EntityGuid;
    let file=std::env::temp_dir().join(format!("redox-depth-cycle-{}.scene.ron",EntityGuid::new_random()));
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {fn drop(&mut self){let _=std::fs::remove_file(&self.0);}}
    let _cleanup=Cleanup(file.clone());
    let mut registry=redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);
    let core=EditorContext::new(registry);
    {
        let mut w=core.world.lock();
        for (id,x,z) in [(202,0.,0.),(201,0.,2.),(203,3.,1.)] {
            let e=w.spawn();
            w.add_component(e,EntityGuid(id));
            w.add_component(e,Transform {translation:Vec3::new(x,0.,z),..Default::default()});
        }
        SceneDocument::new("Overlapping boxes").save_as(&file,&core.registry.lock(),&mut w).unwrap();
        let mut reopened=redox_ecs::World::new();
        SceneDocument::open(&file,&core.registry.lock(),&mut reopened).unwrap();
        *w=reopened;
    }
    let saved=std::fs::read(&file).unwrap();
    let w=core.world.lock();
    let actor=|guid|GuidResolver::resolve(&w,EntityGuid(guid)).unwrap();
    let near=actor(201).id();
    let far=actor(202).id();
    let decoy=actor(203).id();
    let mut entities:Vec<_> = [202,203,201].map(|guid|{
        let e=actor(guid);
        (e.id(),*w.get_component::<Transform>(e).unwrap())
    }).into();
    let control=egui::Modifiers{ctrl:true,..Default::default()};
    let normal=egui::Modifiers::NONE;
    let hit=|objects:&[(u32,Transform)],mods,prev|viewport_click_hit(
        objects.iter().map(|(id,t)|(*id,t.matrix())),Vec3::new(0.,0.,5.),Vec3::NEG_Z,mods,prev);
    assert_eq!(hit(&entities,normal,Some(far)),Some(near));
    assert_eq!(hit(&entities,control,Some(decoy)),Some(near));
    assert_eq!(hit(&entities,control,Some(u32::MAX)),Some(near));
    assert_eq!(hit(&entities,control,Some(near)),Some(far));
    assert_eq!(hit(&entities,control,Some(far)),Some(near));
    assert_eq!(viewport_click_hit(entities.iter().map(|(id,t)|(*id,t.matrix())),Vec3::new(8.,0.,5.),Vec3::NEG_Z,control,Some(near)),None);
    entities[0].1.translation.z=2.;
    entities.reverse();
    assert_eq!(hit(&entities,control,None),Some(near.min(far)));
    drop(w);
    assert_eq!(core.undo.lock().len(),0);
    assert_eq!(std::fs::read(&file).unwrap(),saved);
    eprintln!("DEPTH_CYCLE saved actors GUID 201 → 202 → 201; normal nearest, decoy/stale restart, empty miss, stable ties");
}

#[test]
fn nested_world_proxy_can_be_picked_at_the_rendered_position() {
    use redox_math::Quat;
    let mut world=redox_ecs::World::new();
    let parent=world.spawn();
    let child=world.spawn();
    world.add_component(parent,Transform{
        translation:Vec3::new(8.,3.,1.),rotation:Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
        scale:Vec3::new(2.,1.,3.),
    });
    world.add_component(child,Transform{
        translation:Vec3::new(2.,1.,-1.), rotation:Quat::from_rotation_z(0.3), ..Default::default()
    });
    redox_ecs::hierarchy::set_parent(&mut world,child,parent);
    let draws=collect_editor_viewport_draws(&world);
    let normal=egui::Modifiers::NONE;
    let ctrl=egui::Modifiers{ctrl:true,..Default::default()};
    let rendered=Vec3::new(5.,4.,8.);
    let local=Vec3::new(2.,1.,8.);
    let old=||draws.iter().map(|draw|(draw.entity_id,draw.transform.matrix()));
    assert_eq!(viewport_click_hit(old(),rendered,Vec3::NEG_Z,normal,None),None);
    assert_eq!(viewport_click_hit(old(),local,Vec3::NEG_Z,normal,None),Some(child.id()));
    assert_eq!(viewport_click_hit(viewport_pick_models(&draws),rendered,Vec3::NEG_Z,normal,None),Some(child.id()));
    assert_eq!(viewport_click_hit(viewport_pick_models(&draws),rendered,Vec3::NEG_Z,ctrl,None),Some(child.id()));
    assert_eq!(viewport_click_hit(viewport_pick_models(&draws),local,Vec3::NEG_Z,normal,None),None);
}

#[test]
fn outliner_hidden_actor_leaves_viewport_draws_and_pick_after_reopen() {
    use redox_editor_core::{GuidResolver, UndoStack};
    use redox_editor_scene::{SceneDocument, outliner_ops::apply_visibility};
    use redox_scene::EntityGuid;

    let root = std::env::temp_dir().join(format!("redox-visibility-{}", EntityGuid::new_random()));
    std::fs::create_dir(&root).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }
    let _cleanup = Cleanup(root.clone());
    let file = root.join("Overlap.scene.ron");
    let mut registry = redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);
    let mut world = redox_ecs::World::new();
    let mut undo = UndoStack::default();
    let near = EntityGuid(401);
    let far = EntityGuid(402);
    for (guid, z) in [(near, 2.), (far, 0.)] {
        let actor = world.spawn();
        world.add_component(actor, guid);
        world.add_component(actor, Transform::from_translation(Vec3::new(0., 0., z)));
    }
    let verify = |world: &redox_ecs::World, hidden: bool| {
        let near_id = GuidResolver::resolve(world, near).unwrap().id();
        let far_id = GuidResolver::resolve(world, far).unwrap().id();
        let draws = collect_main_viewport_draws(world);
        assert!(draws.iter().any(|d| d.entity_id == far_id));
        assert_eq!(draws.iter().any(|d| d.entity_id == near_id), !hidden,
            "Outliner Hide must remove the actor from the actual editor draw list");
        assert_eq!(viewport_click_hit(viewport_pick_models(&draws), Vec3::new(0.,0.,5.),
            Vec3::NEG_Z, egui::Modifiers::NONE, None), Some(if hidden {far_id} else {near_id}));
        assert_eq!(crate::render_entities::collect_viewport_draws(world).len(), 2,
            "runtime/CLI draw behavior was not changed");
    };
    verify(&world, false);
    apply_visibility(&mut world, &registry, &mut undo, near, false, "Hide").unwrap();
    assert_eq!(undo.len(), 1);
    verify(&world, true);
    assert!(undo.undo(&mut world, &registry));
    verify(&world, false);
    assert!(undo.redo(&mut world, &registry));
    verify(&world, true);
    SceneDocument::new("Overlap").save_as(&file, &registry, &mut world).unwrap();
    let saved = std::fs::read(&file).unwrap();
    let mut reopened = redox_ecs::World::new();
    SceneDocument::open(&file, &registry, &mut reopened).unwrap();
    verify(&reopened, true);
    assert_eq!(std::fs::read(&file).unwrap(), saved);
}


#[test]
fn outliner_lock_keeps_mesh_visible_but_excludes_pick_and_gizmo() {
    use redox_editor_core::{GuidResolver, UndoStack};
    use redox_editor_scene::{SceneDocument, outliner_ops::apply_lock};
    use redox_scene::EntityGuid;
    let mut registry = redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);
    let mut world = redox_ecs::World::new();
    let mut undo = UndoStack::default();
    let near = EntityGuid(501);
    let far = EntityGuid(502);
    for (guid, z) in [(near, 2.), (far, 0.)] {
        let actor = world.spawn();
        world.add_component(actor, guid);
        world.add_component(actor, Transform::from_translation(Vec3::new(0., 0., z)));
    }
    let verify = |world: &redox_ecs::World, locked| {
        let a = GuidResolver::resolve(world, near).unwrap();
        let b = GuidResolver::resolve(world, far).unwrap();
        let draws = collect_main_viewport_draws(world);
        assert_eq!(draws.len(), 2, "locked actors still render");
        assert_eq!(super::viewport_editable_transform(world, a).is_none(), locked);
        assert!(super::viewport_editable_transform(world, b).is_some());
        for mods in [egui::Modifiers::NONE, egui::Modifiers{ctrl:true,..Default::default()}] {
            assert_eq!(viewport_click_hit(viewport_unlocked_pick_models(world, &draws),
                Vec3::new(0.,0.,5.), Vec3::NEG_Z, mods, None),
                Some(if locked {b.id()} else {a.id()}));
        }
        assert_eq!(world.get_component::<Transform>(a).unwrap().translation.z, 2.);
    };
    verify(&world, false);
    apply_lock(&mut world, &registry, &mut undo, near, true).unwrap();
    verify(&world, true);
    assert_eq!(undo.len(), 1);
    assert!(undo.undo(&mut world, &registry));
    verify(&world, false);
    assert!(undo.redo(&mut world, &registry));
    verify(&world, true);
    let file = std::env::temp_dir().join(format!("redox-lock-{}.scene.ron", EntityGuid::new_random()));
    SceneDocument::new("Locked overlap").save_as(&file, &registry, &mut world).unwrap();
    let mut reopened = redox_ecs::World::new();
    let result = SceneDocument::open(&file, &registry, &mut reopened);
    std::fs::remove_file(file).unwrap();
    result.unwrap();
    verify(&reopened, true);
}
