//! Asset service wiring of the editor: opens the assets root, ticks the service once per frame,
//! applies the browser's requests and the diagnostics panel's actions, and keeps the browser fresh.

use std::path::Path;
use std::time::{Duration, Instant};

use super::EditorApp;
use redox_editor_assets::{AssetChange, AssetService, DeleteOutcome, LiveStreamStatus};
use redox_editor_ui::EditorUiCtx;
use redox_editor_ui::asset_browser::AssetRequest;
use redox_editor_ui::asset_report::{AssetReportPanel, ReportAction, has_problems};

/// Assets root opened at startup, relative to the working directory.
pub(super) const ASSETS_ROOT: &str = "assets";

/// The browser is refreshed at least this often, so that import status changes show up.
pub(super) const BROWSER_REFRESH: Duration = Duration::from_millis(250);

/// Opens the assets root. A failure is logged and the editor runs without the asset service.
pub(super) fn open_assets(ui_ctx: &EditorUiCtx) -> (Option<AssetService>, AssetReportPanel) {
    open_asset_root(ui_ctx, Path::new(ASSETS_ROOT))
}

fn open_asset_root(ui_ctx: &EditorUiCtx, root: &Path) -> (Option<AssetService>, AssetReportPanel) {
    match AssetService::open(root) {
        Ok(service) => {
            let report = service.report();
            ui_ctx.log(format!(
                "[INFO] Assets: {} registered, {} sidecars created, {} GUIDs regenerated, {} damaged, {} missing references",
                service.registry().len(),
                report.created.len(),
                report.regenerated.len(),
                report.damaged.len(),
                report.missing_refs.len()
            ));
            let panel = AssetReportPanel {
                open: has_problems(report),
            };
            (Some(service), panel)
        }
        Err(err) => {
            ui_ctx.log(format!(
                "[ERROR] Assets root {} cannot be opened: {err}", root.display()
            ));
            (None, AssetReportPanel::default())
        }
    }
}

fn log_change(ui_ctx: &EditorUiCtx, change: &AssetChange) {
    let line = match change {
        AssetChange::Added { path, .. } => format!("[INFO] Asset added: {path}"),
        AssetChange::Missing { path, .. } => {
            format!("[WARN] Asset missing: {path}; references to it are now missing")
        }
        AssetChange::Moved { from, to, .. } => format!("[INFO] Asset moved: {from} -> {to}"),
        AssetChange::Outdated { path, .. } => format!("[INFO] Asset changed, importing: {path}"),
        AssetChange::Imported { path } => format!("[INFO] Imported {path}"),
        AssetChange::ImportFailed { path, message } => {
            format!("[ERROR] Import of {path} failed: {message}")
        }
        AssetChange::Ktx2Encoded { source, output } => {
            format!("[INFO] Encoded KTX2 {source} -> {output}")
        }
        AssetChange::Ktx2EncodeFailed { source, output, message } => {
            format!("[ERROR] KTX2 encode {source} -> {output} failed: {message}")
        }
    };
    ui_ctx.log(line);
}

#[derive(Clone, Copy)]
pub(crate) enum HistoryAction {
    Undo,
    Redo,
    Goto(usize),
}

pub(crate) fn browser_move_asset(
    core: &redox_editor_core::EditorContext,
    service: &mut AssetService,
    from: &str,
    to: &str,
) -> Result<redox_editor_assets::MoveReport, String> {
    let tracks_history = std::path::Path::new(from).extension().and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("gltf") || e.eq_ignore_ascii_case("glb"));
    let root = tracks_history.then(|| service.registry().root().canonicalize())
        .transpose().map_err(|error| error.to_string())?;
    let report = service.move_asset(from, to).map_err(|error| error.to_string())?;
    if let Some(root) = root {
        core.undo.lock().record_asset_move(redox_editor_core::undo::AssetMoveStep {
            root, guid: report.guid.to_string(), from: from.to_owned(), to: to.to_owned(),
        });
    }
    refresh_guid_hints(&mut core.world.lock(), service);
    Ok(report)
}

fn folder_members(
    from: &str, plan: &redox_editor_assets::folder_move::GltfFolderMovePreview,
) -> Result<Vec<(String, String)>, String> {
    let prefix = format!("{from}/");
    plan.assets.iter().map(|entry| {
        let path = entry.from.strip_prefix(&prefix).ok_or("asset is outside the moved folder")?;
        Ok((path.to_owned(),entry.guid.to_string()))
    }).collect()
}

fn validate_live_folder_refs(
    world: &redox_ecs::World,service: &AssetService,from: &str,
) -> Result<(),String> {
    let source = service.registry().root().canonicalize().map_err(|error| error.to_string())?.join(from);
    for entity in world.all_entities() {
        if let Some(refs) = world.get_component::<redox_scene::AssetRefs>(entity) {
            for reference in &refs.0 {
                let Some(path) = reference.path.as_deref() else { continue };
                if (Path::new(path).starts_with(from) || Path::new(path).starts_with(&source))
                    && !reference.guid.as_deref().is_some_and(|guid| service.path_of_text(guid).is_some())
                {
                    return Err(format!("Open scene has a path-only reference to {path}; assign a stable asset GUID first"));
                }
            }
        }
        if let Some(proxy) = world.get_component::<redox_editor_ui::asset_browser::EditorMeshProxy>(entity)
            && (proxy.path.starts_with(from) || proxy.path.starts_with(&source))
        {
            return Err("Open scene has an unregistered mesh in this folder".into());
        }
    }
    Ok(())
}

fn checked_folder_move(
    core: &redox_editor_core::EditorContext, service: &AssetService, from: &str, to: &str,
) -> Result<redox_editor_ui::asset_browser::CheckedFolderMove,String> {
    let root = service.registry().root().canonicalize().map_err(|error| error.to_string())?;
    // Until other resource dependency graphs are indexed, reject uninspected
    // asset types instead of potentially breaking inbound path-only links.
    for (path,_) in service.registry().iter() {
        let known = redox_editor_assets::is_scene_path(path) || Path::new(path).extension()
            .and_then(|ext| ext.to_str()).is_some_and(|ext|
                ["gltf","bin","png","jpg","jpeg"].into_iter().any(|allowed| ext.eq_ignore_ascii_case(allowed)));
        if !known {
            return Err(format!("Folder move cannot check dependencies of {path} yet"));
        }
    }
    let plan = service.preview_gltf_folder_commit(from,to).map_err(|error| error.to_string())?;
    validate_live_folder_refs(&core.world.lock(),service,from)?;
    Ok(redox_editor_ui::asset_browser::CheckedFolderMove {
        root,from:from.to_owned(),to:to.to_owned(),plan,
    })
}

fn confirm_checked_folder_move(
    core: &redox_editor_core::EditorContext,service: &mut AssetService,
    checked: &redox_editor_ui::asset_browser::CheckedFolderMove,
) -> Result<(),String> {
    let current = checked_folder_move(core,service,&checked.from,&checked.to)?;
    if &current != checked { return Err("Project or folder changed; check the destination again".into()); }
    let members = folder_members(&checked.from,&checked.plan)?;
    service.commit_gltf_folder_move(&checked.from,&checked.to,&checked.plan)
        .map_err(|error| error.to_string())?;
    core.undo.lock().record_asset_folder_move(redox_editor_core::undo::AssetFolderMoveStep {
        root:checked.root.clone(),from:checked.from.clone(),to:checked.to.clone(),members,files_in_subtree:checked.plan.files_in_subtree,
    });
    refresh_guid_hints(&mut core.world.lock(),service);
    Ok(())
}

fn handle_folder_move_request(
    core: &redox_editor_core::EditorContext,service: &mut AssetService,
    panel: &mut redox_editor_ui::asset_browser::AssetBrowserPanel,request: AssetRequest,
) -> bool {
    match request {
        AssetRequest::CheckFolderMove { from,to } => {
            panel.folder_move_result(&from,&to,checked_folder_move(core,service,&from,&to));
            false
        }
        AssetRequest::ConfirmFolderMove(checked) => match confirm_checked_folder_move(core,service,&checked) {
            Ok(()) => { panel.folder_move_succeeded(); true }
            Err(error) => {
                panel.folder_move_result(&checked.from,&checked.to,Err(error));
                false
            }
        },
        _ => false,
    }
}

#[cfg(test)]
fn browser_commit_asset_folder(
    core: &redox_editor_core::EditorContext,service: &mut AssetService,from: &str,to: &str,
) -> Result<(),String> {
    let checked = checked_folder_move(core,service,from,to)?;
    confirm_checked_folder_move(core,service,&checked)
}

fn refresh_guid_hints(world: &mut redox_ecs::World, service: &AssetService) {
    redox_editor_scene::refresh_ref_paths(world, |guid| service.path_of_text(guid));
}

pub(crate) fn apply_editor_history(
    core: &redox_editor_core::EditorContext,
    mut assets: Option<&mut AssetService>,
    action: HistoryAction,
) -> bool {
    use redox_editor_core::undo::{UndoCommand, UndoError};
    let mut world = core.world.lock();
    let registry = core.registry.lock();
    let mut undo = core.undo.lock();
    let mut apply = |cmd: &UndoCommand, world: &mut redox_ecs::World, registry: &redox_reflect::TypeRegistry| {
        if let UndoCommand::MoveAssetFolder(step) = cmd {
            use redox_editor_assets::folder_move::preview_gltf_folder_move;
            let service = assets.as_deref_mut().ok_or_else(|| UndoError::Apply("no active project asset service".into()))?;
            let root = service.registry().root().canonicalize().map_err(|error| UndoError::Apply(error.to_string()))?;
            if root != step.root {
                return Err(UndoError::Apply("folder move belongs to a different project".into()));
            }
            let plan = preview_gltf_folder_move(service.registry(),&step.from,&step.to).map_err(UndoError::Apply)?;
            if plan.files_in_subtree != step.files_in_subtree
                || folder_members(&step.from,&plan).map_err(UndoError::Apply)? != step.members
            {
                return Err(UndoError::Apply("moved folder files or GUIDs no longer match history".into()));
            }
            validate_live_folder_refs(world,service,&step.from).map_err(UndoError::Apply)?;
            service.commit_gltf_folder_move(&step.from,&step.to,&plan)
                .map_err(|error| UndoError::Apply(error.to_string()))?;
            refresh_guid_hints(world,service);
            return Ok(());
        }
        let UndoCommand::MoveAsset(step) = cmd else {
            return cmd.apply(world, registry);
        };
        let service = assets.as_deref_mut().ok_or_else(|| UndoError::Apply("no active project asset service".into()))?;
        let root = service.registry().root().canonicalize()
            .map_err(|error| UndoError::Apply(error.to_string()))?;
        if root != step.root {
            return Err(UndoError::Apply("asset move belongs to a different project".into()));
        }
        let guid = service.registry().guid_of(&step.from)
            .filter(|guid| guid.to_string() == step.guid)
            .ok_or_else(|| UndoError::Apply(format!("{} no longer resolves to the moved asset", step.from)))?;
        let on_disk = service.registry().read_meta(&step.from)
            .map_err(|error| UndoError::Apply(error.to_string()))?.guid;
        if on_disk != guid {
            return Err(UndoError::Apply(format!("{} was replaced outside the editor", step.from)));
        }
        service.move_asset(&step.from, &step.to)
            .map_err(|error| UndoError::Apply(error.to_string()))?;
        refresh_guid_hints(world, service);
        Ok(())
    };
    let applied = match action {
        HistoryAction::Undo => undo.undo_by(&mut world, &registry, &mut apply),
        HistoryAction::Redo => undo.redo_by(&mut world, &registry, &mut apply),
        HistoryAction::Goto(position) => undo.goto_by(position, &mut world, &registry, &mut apply),
    };
    if let Some(error) = undo.last_error.take() {
        core.log.error(format!("[ERROR] {error}"));
    }
    applied
}

impl EditorApp {
    pub(super) fn ensure_project_assets(&mut self) {
        let desired = self.files.project().map(|project| {
            project.root().join(&project.manifest().assets_root)
        }).unwrap_or_else(|| std::path::PathBuf::from(ASSETS_ROOT));
        if desired == self.requested_assets_root {
            return;
        }
        self.requested_assets_root = desired;
        let (service, report) = open_asset_root(&self.ui_ctx, &self.requested_assets_root);
        self.assets = service;
        *self.ui_ctx.assets.lock() = redox_editor_ui::asset_browser::AssetBrowserPanel::default();
        self.stream_assets = redox_asset::AssetManager::new(self.requested_assets_root.clone());
        self.tex_streamer = redox_render::resource::texture_stream::TextureStreamer::new(redox_render::resource::texture_stream::StreamConfig::default());
        self.asset_report = report;
        self.last_asset_refresh = Instant::now() - BROWSER_REFRESH;
        self.streamed_tex = None;
        self.refresh_open_scene_asset_paths();
    }

    fn refresh_open_scene_asset_paths(&self) {
        if let Some(service) = self.assets.as_ref() {
            redox_editor_scene::refresh_ref_paths(&mut self.core.world.lock(), |guid| {
                service.path_of_text(guid)
            });
        }
    }

    /// Once per frame: applies file-system and import changes, the browser's requests, and
    /// refreshes the browser when something changed or the refresh interval has passed.
    pub(super) fn sync_assets(&mut self) {
        let changes = match self.assets.as_mut() {
            Some(service) => service.tick(),
            None => return,
        };
        let changed = !changes.is_empty();
        for change in &changes {
            log_change(&self.ui_ctx, change);
        }

        let requests = self.ui_ctx.assets.lock().take_requests();
        let had_requests = !requests.is_empty();
        for request in requests {
            self.handle_asset_request(request);
        }
        if changed || had_requests {
            self.refresh_open_scene_asset_paths();
        }
        self.sync_material_opens();

        let open_path = self
            .ui_ctx
            .assets
            .lock()
            .model
            .selected()
            .map(|entry| entry.path.clone());
        let refresh_due = self.last_asset_refresh.elapsed() >= BROWSER_REFRESH;
        if let Some(service) = self.assets.as_mut() {
            service.set_open_asset(open_path.as_deref());
            if changed || refresh_due {
                self.ui_ctx
                    .assets
                    .lock()
                    .refresh_with_thumbs(service.registry(), service.thumbnails());
                self.last_asset_refresh = Instant::now();
            }
        }
        self.sync_texture_streamer(open_path.as_deref());
    }

    /// Streams the selected GPU texture for the browser's live status line (F9-02) and
    /// publishes residency into the browser model. Display only: the viewport keeps its
    /// whole-loaded texture path, and previously selected textures stay tracked (their
    /// states are header-sized; no eviction is wired yet).
    fn sync_texture_streamer(&mut self, selected: Option<&str>) {
        if let Some(path) = selected {
            let is_gpu = Path::new(path)
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "ktx2" | "basis"));
            let current = self
                .streamed_tex
                .as_ref()
                .is_some_and(|(current, _)| current == path);
            if is_gpu
                && !current
                && let Ok(handle) = self.tex_streamer.add(
                    &mut self.stream_assets,
                    path,
                    redox_asset::Priority::HIGH,
                )
            {
                self.streamed_tex = Some((path.to_owned(), handle));
            }
        }
        let Some((path, handle)) = self.streamed_tex.clone() else {
            return;
        };
        if let Some(host) = &mut self.render_host
            && let Some(renderer) = &mut host.renderer
        {
            self.tex_streamer.update(renderer, &mut self.stream_assets);
        }
        let state = self.tex_streamer.texture_status(handle);
        let info = self.stream_assets.stream_info(handle);
        let resident_bytes = match (&info, state.and_then(|s| s.resident_mip)) {
            (Some(info), Some(base)) => info.bytes_from(base),
            _ => 0,
        };
        let live = LiveStreamStatus {
            ready: state.is_some_and(|s| s.ready),
            resident_mip: state.and_then(|s| s.resident_mip),
            total_mips: info.as_ref().map_or(0, |info| info.mips),
            pending_mips: self.stream_assets.pending_mips_of(handle),
            resident_bytes,
            failed: state.is_some_and(|s| s.failed)
                || self.stream_assets.stream_status(handle) == redox_asset::AssetStatus::Failed,
        };
        self.ui_ctx
            .assets
            .lock()
            .model
            .set_stream_status(&path, Some(live));
    }

    fn handle_asset_request(&mut self, request: AssetRequest) {
        let Some(service) = self.assets.as_mut() else {
            return;
        };
        match request {
            AssetRequest::Rescan => match service.rescan() {
                Ok(report) => {
                    self.ui_ctx.log(format!(
                        "[INFO] Rescan: {} damaged, {} missing references",
                        report.damaged.len(),
                        report.missing_refs.len()
                    ));
                    self.asset_report.open = has_problems(&report);
                }
                Err(err) => self.ui_ctx.log(format!("[ERROR] Rescan failed: {err}")),
            },
            AssetRequest::Move { path, to } => match browser_move_asset(&self.core, service, &path, &to) {
                Ok(report) => {
                    self.ui_ctx.log(format!("[INFO] Moved {path} -> {to}"));
                    if !report.scenes.is_empty() {
                        self.ui_ctx
                            .assets
                            .lock()
                            .ask_hint_update(report.guid, report.scenes);
                    }
                }
                Err(err) => self
                    .ui_ctx
                    .log(format!("[ERROR] Move of {path} failed: {err}")),
            },
            req @ (AssetRequest::CheckFolderMove { .. } | AssetRequest::ConfirmFolderMove(_)) => {
                let applied = handle_folder_move_request(&self.core,service,&mut self.ui_ctx.assets.lock(),req);
                if applied {
                    self.last_asset_refresh = Instant::now() - BROWSER_REFRESH;
                    self.ui_ctx.log("[INFO] Moved glTF folder".to_string());
                }
            }
            AssetRequest::Delete { path, force } => match service.delete_asset(&path, force) {
                Ok(DeleteOutcome::Blocked { dependents }) => {
                    self.ui_ctx.assets.lock().ask_force_delete(path, dependents);
                }
                Ok(DeleteOutcome::Deleted { dangling, .. }) => {
                    self.ui_ctx.log(format!(
                        "[WARN] Deleted {path}; {} references now point to a missing asset",
                        dangling.len()
                    ));
                }
                Err(err) => self
                    .ui_ctx
                    .log(format!("[ERROR] Delete of {path} failed: {err}")),
            },
            AssetRequest::Reimport { path } => {
                if service.import(&path) {
                    self.ui_ctx.log(format!("[INFO] Queued import of {path}"));
                } else {
                    self.ui_ctx.log(format!(
                        "[WARN] {path} is already queued or has no importer"
                    ));
                }
            }
            AssetRequest::CancelImport { path } => {
                if service.cancel_import(&path) {
                    self.ui_ctx
                        .log(format!("[INFO] Cancelled import of {path}"));
                }
            }
            AssetRequest::Reveal { path } => {
                let abs = service.registry().root().join(&path);
                let spawned = std::process::Command::new("explorer")
                    .arg(format!("/select,{}", abs.display()))
                    .spawn(); // undo: n/a
                if let Err(err) = spawned {
                    self.ui_ctx
                        .log(format!("[ERROR] Cannot open Explorer: {err}"));
                }
            }
            AssetRequest::EncodeKtx2 { path } => match service.encode_ktx2(&path) {
                Ok(out) => self.ui_ctx.log(format!("[INFO] Queued KTX2 encode {path} -> {out}")),
                Err(err) => self
                    .ui_ctx
                    .log(format!("[ERROR] KTX2 encode of {path} failed: {err}")),
            },
            AssetRequest::FocusImportLog { path } => {
                self.ui_ctx.import_log.lock().focus(path);
            }
            AssetRequest::UpdateHints { guid } => match service.update_path_hints(guid) {
                Ok(count) => {
                    let mut world = self.core.world.lock();
                    let open = redox_editor_scene::refresh_ref_paths(&mut world, |text| {
                        service.path_of_text(text)
                    });
                    self.ui_ctx.log(format!(
                        "[INFO] Updated {count} path hint(s) in files, {open} in the open scene"
                    ));
                }
                Err(err) => self
                    .ui_ctx
                    .log(format!("[ERROR] Path hints not updated: {err}")),
            },
        }
    }

    /// Applies one action chosen in the diagnostics panel.
    pub(super) fn apply_report_action(&mut self, action: ReportAction) {
        let Some(service) = self.assets.as_mut() else {
            return;
        };
        match action {
            ReportAction::SelectPath(path) => {
                let guid = service.guid_of(&path);
                self.ui_ctx.assets.lock().model.select(guid);
            }
            ReportAction::OpenScene(path) => {
                let guid = service.guid_of(&path);
                self.ui_ctx.assets.lock().model.select(guid);
                self.ui_ctx.log(format!(
                    "[INFO] Scene {path} selected; opening scenes arrives with the scene document (EDT-A2)"
                ));
            }
            ReportAction::RepairSidecar(path) => match service.repair_sidecar(&path) {
                Ok(changes) => {
                    self.ui_ctx
                        .log(format!("[INFO] Sidecar of {path} recreated"));
                    for change in &changes {
                        log_change(&self.ui_ctx, change);
                    }
                }
                Err(err) => self
                    .ui_ctx
                    .log(format!("[ERROR] Sidecar of {path} not repaired: {err}")),
            },
            ReportAction::Fix { target, fix } => match service.fix_missing_ref(&target, &fix) {
                Ok(count) => self.ui_ctx.log(format!(
                    "[INFO] Fixed {count} reference(s) in {}",
                    target.scene
                )),
                Err(err) => self
                    .ui_ctx
                    .log(format!("[ERROR] Reference not fixed: {err}")),
            },
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod native_asset_move_history {
    use super::*;
    use std::sync::Arc;
    use winit::platform::x11::EventLoopBuilderExtX11;

    #[test]
    #[ignore = "requires an isolated X11 display; run explicitly in Xvfb"]
    fn native_browser_handler_and_history_roundtrip() {
        let path = std::env::temp_dir().join(format!("redox_move_native_{}", std::process::id()));
        std::fs::create_dir_all(path.join("source")).unwrap();
        let data = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../redox_asset/tests/data");
        std::fs::copy(data.join("two_bone_translation_loose.gltf"), path.join("source/Lift.gltf")).unwrap();
        std::fs::copy(data.join("Lift.bin"), path.join("source/Lift.bin")).unwrap();
        let mut builder = winit::event_loop::EventLoop::builder();
        builder.with_any_thread(true);
        let event_loop = builder.build().unwrap();
        #[allow(deprecated)]
        let window = event_loop.create_window(winit::window::Window::default_attributes()).unwrap();
        let cli = crate::cli::parse_cli(&["editor".to_string()]).unwrap();
        let mut app = EditorApp::new(Arc::new(window), &cli);
        app.assets = Some(AssetService::open(&path).unwrap());
        let guid = app.assets.as_ref().unwrap().registry().guid_of("source/Lift.gltf").unwrap();
        let before = app.core.undo.lock().entries().len();
        app.handle_asset_request(AssetRequest::Move {
            path: "source/Lift.gltf".to_string(), to: "other/Lift.gltf".to_string(),
        });
        assert!(path.join("other/Lift.gltf").is_file());
        assert_eq!(app.core.undo.lock().entries().len(), before + 1);
        assert!(app.core.undo.lock().entries().last().unwrap().label.starts_with("Move asset"));
        assert!(apply_editor_history(&app.core, app.assets.as_mut(), HistoryAction::Undo));
        assert!(path.join("source/Lift.gltf").is_file());
        assert!(apply_editor_history(&app.core, app.assets.as_mut(), HistoryAction::Redo));
        assert_eq!(app.assets.as_ref().unwrap().registry().guid_of("other/Lift.gltf"), Some(guid));
        assert!(path.join("source/Lift.bin").is_file());
        eprintln!("Actual EditorApp browser handler adds one Move asset step; editor Undo/Redo preserves the GUID");
        drop(app);
        let _ = std::fs::remove_dir_all(path);
    }
}

#[cfg(test)]
mod gltf_namesake_move_tests {
    use super::*;
    use redox_editor_core::{EditorContext, GuidResolver, markers::SceneAnimationPreview};
    use redox_editor_scene::SceneDocument;
    use redox_scene::AssetRefs;

    #[test]
    fn move_keeps_each_open_actor_on_its_own_valid_namesake_dependencies() {
        let root = std::env::temp_dir().join(format!("redox-move-namesakes-{}",std::process::id()));
        for dir in ["source","target"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../redox_asset/tests/data");
        let binary = std::fs::read(fixtures.join("Lift.bin")).unwrap();
        let mut peer_binary = binary.clone();
        peer_binary[536..540].copy_from_slice(&0.5_f32.to_le_bytes());
        let mut data: serde_json::Value = serde_json::from_slice(&std::fs::read(
            fixtures.join("mixed_static_lift.gltf")).unwrap()).unwrap();
        data["images"] = serde_json::json!([{"uri":"Layer%20Color.png"}]);
        data["textures"] = serde_json::json!([{"source":0}]);
        data["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"] = serde_json::json!({"index":0});
        let model = serde_json::to_vec(&data).unwrap();
        for (dir,file,buffer,pixel) in [
            ("source","actor.gltf",&binary,[255,255,255,255]),
            ("target","peer.gltf",&peer_binary,[120,20,20,255]),
        ] {
            std::fs::write(root.join(dir).join(file),&model).unwrap();
            std::fs::write(root.join(dir).join("Lift.bin"),buffer).unwrap();
            image::RgbaImage::from_pixel(1,1,image::Rgba(pixel)).save(root.join(dir).join("Layer Color.png")).unwrap();
        }
        let mut service = AssetService::open(&root).unwrap();
        let mut registry = redox_reflect::TypeRegistry::new();
        redox_editor_scene::register_scene_components(&mut registry);
        let core = EditorContext::new(registry);
        let source = "source/actor.gltf";
        let peer = "target/peer.gltf";
        let target = "target/actor.gltf";
        let place = |world: &mut redox_ecs::World, path: &str| {
            let req = redox_editor_ui::AssetSpawnRequest::new(root.join(path));
            let actor = crate::app::place_asset_preview(world,&req,path,crate::app::imported_preview(&req.path),Some(service.registry()));
            world.get_component_mut::<SceneAnimationPreview>(actor).unwrap().time = 0.75;
            GuidResolver::ensure(world,actor)
        };
        let a = place(&mut core.world.lock(),source);
        let b = place(&mut core.world.lock(),peer);
        let a_guid = service.registry().guid_of(source).unwrap().to_string();
        let b_guid = service.registry().guid_of(peer).unwrap().to_string();
        let untouched = ["source/Lift.bin","source/Layer Color.png","target/peer.gltf","target/peer.gltf.meta","target/Lift.bin","target/Layer Color.png"]
            .map(|path| (path,std::fs::read(root.join(path)).unwrap()));
        let validate = |world: &redox_ecs::World, a_path: &str| {
            for (scene_guid,asset,path,pixel,weight) in [
                (a,a_guid.as_str(),a_path,[255,255,255,255],0.75),
                (b,b_guid.as_str(),peer,[120,20,20,255],0.375),
            ] {
                let entity = GuidResolver::resolve(world,scene_guid).unwrap();
                let reference = world.get_component::<AssetRefs>(entity).unwrap().get("MeshHandle").unwrap();
                assert_eq!((reference.guid.as_deref(),reference.path.as_deref()),(Some(asset),Some(path)));
                assert_eq!(world.get_component::<SceneAnimationPreview>(entity).unwrap().time,0.75);
                let (doc,buffers,images) = redox_asset::read_loose_gltf(&root.join(path)).unwrap();
                let rig = redox_anim::gltf_import::from_imported_gltf_editor_preview(&doc,&buffers,&images).unwrap().remove(0);
                assert_eq!(rig.images[0].rgba,pixel);
                let pose = rig.clips[0].sample(&rig.skeleton,0.75,false);
                assert!(pose.bones.iter().any(|bone| (bone.translation.y-weight).abs()<1e-6));
            }
            for (path,bytes) in &untouched {
                assert_eq!(std::fs::read(root.join(path)).unwrap(),*bytes);
            }
        };
        validate(&core.world.lock(),source);
        assert!(browser_move_asset(&core,&mut service,source,peer).is_err(),"occupied registered target");
        assert!(core.undo.lock().entries().is_empty());
        validate(&core.world.lock(),source);
        browser_move_asset(&core,&mut service,source,target).unwrap();
        validate(&core.world.lock(),target);
        assert!(apply_editor_history(&core,Some(&mut service),HistoryAction::Undo));
        validate(&core.world.lock(),source);
        assert!(apply_editor_history(&core,Some(&mut service),HistoryAction::Redo));
        validate(&core.world.lock(),target);
        let save = root.join("both.scene.ron");
        SceneDocument::new("Both").save_as(&save,&core.registry.lock(),&mut core.world.lock()).unwrap();
        let mut reopened = redox_ecs::World::new();
        redox_editor_ui::file_menu::open_project_level(&save,&core.registry.lock(),&mut reopened,&root).unwrap();
        validate(&reopened,target);
        if let Some(dir) = std::env::var_os("REDOX_MOVE_FIXTURE") {
            let dir = std::path::PathBuf::from(dir);
            for name in ["source","target"] {
                std::fs::create_dir_all(dir.join(name)).unwrap();
            }
            for (path,_) in &untouched {
                if !path.ends_with(".meta") {
                    std::fs::copy(root.join(path),dir.join(path)).unwrap();
                }
            }
            std::fs::write(dir.join(source),&model).unwrap();
            std::fs::copy(root.join(target),dir.join(target)).unwrap();
        }
        eprintln!("Two placed actors, valid different BIN/PNG namesakes, occupied registered target rejected, move/undo/redo and reopen preserve GUID/path/pose.");
        std::fs::remove_dir_all(&root).unwrap();
    }
}

#[cfg(all(test,target_os = "linux"))]
mod folder_history_tests {
    use super::*;
    use redox_editor_core::{EditorContext, GuidResolver, markers::SceneAnimationPreview};
    use redox_editor_scene::SceneDocument;
    use redox_scene::AssetRefs;

    #[test]
    fn folder_commit_undo_redo_preserve_active_scene_and_conflicted_history() {
        let root = std::env::temp_dir().join(format!("redox-folder-history-{}",std::process::id()));
        std::fs::create_dir_all(root.join("pack")).unwrap();
        let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../redox_asset/tests/data");
        let mut binary = std::fs::read(fixtures.join("Lift.bin")).unwrap();
        let mut model: serde_json::Value = serde_json::from_slice(
            &std::fs::read(fixtures.join("mixed_static_lift.gltf")).unwrap()).unwrap();
        model["images"] = serde_json::json!([{"uri":"Shared.png"}]);
        model["samplers"] = serde_json::json!([{"magFilter":9728,"minFilter":9728}]);
        model["textures"] = serde_json::json!([{"sampler":0,"source":0}]);
        model["materials"][0]["pbrMetallicRoughness"]["baseColorFactor"] = serde_json::json!([1,1,1,1]);
        model["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"] = serde_json::json!({"index":0});
        for u in [0.25_f32,0.75] {
            let start = binary.len();
            for _ in 0..12 {
                binary.extend(u.to_le_bytes());
                binary.extend(0.5_f32.to_le_bytes());
            }
            let views = model["bufferViews"].as_array_mut().unwrap();
            let view = views.len();
            views.push(serde_json::json!({"buffer":0,"byteOffset":start,"byteLength":96}));
            model["accessors"].as_array_mut().unwrap()
                .push(serde_json::json!({"bufferView":view,"componentType":5126,"count":12,"type":"VEC2"}));
        }
        model["buffers"][0]["byteLength"] = binary.len().into();
        for (path,uv) in [("pack/a.gltf",6),("pack/b.gltf",7)] {
            model["meshes"][0]["primitives"][0]["attributes"]["TEXCOORD_0"] = uv.into();
            std::fs::write(root.join(path),serde_json::to_vec(&model).unwrap()).unwrap();
        }
        std::fs::write(root.join("pack/Lift.bin"),&binary).unwrap();
        let texture = image::RgbaImage::from_raw(2,1,vec![255,0,0,255,0,0,255,255]).unwrap();
        texture.save(root.join("pack/Shared.png")).unwrap();
        let png = std::fs::read(root.join("pack/Shared.png")).unwrap();
        let mut service = AssetService::open_with(&root,redox_editor_assets::ImportSettings { workers:1,auto_import:false }).unwrap();
        let mut registry = redox_reflect::TypeRegistry::new();
        redox_editor_scene::register_scene_components(&mut registry);
        let core = EditorContext::new(registry);
        let actors: Vec<_> = [("a.gltf",0.125),("b.gltf",0.75)].into_iter().map(|(name,time)| {
            let path = format!("pack/{name}");
            let req = redox_editor_ui::AssetSpawnRequest::new(root.join(&path));
            let mut world = core.world.lock();
            let entity = crate::app::place_asset_preview(&mut world,&req,name,crate::app::imported_preview(&req.path),Some(service.registry()));
            world.get_component_mut::<SceneAnimationPreview>(entity).unwrap().time = time;
            let transform = world.get_component_mut::<redox_math::Transform>(entity).unwrap();
            transform.translation.x = if name == "a.gltf" { -1.2 } else { 1.2 };
            transform.scale = if name == "a.gltf" { redox_math::Vec3::ONE } else { redox_math::Vec3::splat(0.8) };
            (GuidResolver::ensure(&mut world,entity),service.guid_of(&path).unwrap(),name,time)
        }).collect();

        let saved = root.join("both.scene.ron");
        SceneDocument::new("Both").save_as(&saved,&core.registry.lock(),&mut core.world.lock()).unwrap();
        let saved_bytes = std::fs::read(&saved).unwrap();
        service.rescan().unwrap();
        let verify = |world: &redox_ecs::World,service: &AssetService,folder: &str| {
            assert_eq!(std::fs::read(&saved).unwrap(),saved_bytes);
            assert_eq!(std::fs::read(root.join(folder).join("Lift.bin")).unwrap(),binary);
            assert_eq!(std::fs::read(root.join(folder).join("Shared.png")).unwrap(),png);
            for (scene_guid,asset,name,time) in &actors {
                let entity = GuidResolver::resolve(world,*scene_guid).unwrap();
                let reference = world.get_component::<AssetRefs>(entity).unwrap().get("MeshHandle").unwrap();
                let path = format!("{folder}/{name}");
                assert_eq!((reference.guid.as_deref(),reference.path.as_deref()),(Some(asset.to_string().as_str()),Some(path.as_str())));
                assert_eq!(service.guid_of(&path),Some(*asset));
                assert_eq!(world.get_component::<SceneAnimationPreview>(entity).unwrap().time,*time);
            }
            assert!(service.missing_refs().is_empty());
        };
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
            (crate::render_host::RenderHost::new(device,queue,&adapter,96,96),adapter)
        });
        let camera = redox_editor_viewport::EditorCamera {
            eye:redox_math::Vec3::new(0.0,0.0,5.5), viewport_size:(96,96),
            ..Default::default()
        };
        let mut frame = |world: &redox_ecs::World,service: &AssetService,label: &str| {
            let (host,_) = host.as_mut()?;
            let mut draws = crate::render_entities::collect_editor_viewport_draws(world);
            crate::render_entities::resolve_project_draws(&mut draws,service.registry());
            assert_eq!(draws.len(),2);
            let mode = redox_editor_viewport::ViewportShading::Unlit;
            host.render(&camera,&draws,None,mode,Some(&root),None,Some(world));
            host.record_stats(0.0,0.0,&redox_editor_viewport::ViewportShadingPlan::resolve(mode));
            assert_eq!(host.last_stats.missing_mesh_count,0,"unexpected viewport diagnostics in {label}");
            let path=root.join("folder-frame.png");
            host.screenshot_to_png(&path).unwrap();
            let image=image::open(&path).unwrap().to_rgba8();
            if let Some(dir) = std::env::var_os("REDOX_FOLDER_MOVE_FRAMES") {
                let dir=std::path::PathBuf::from(dir);
                std::fs::create_dir_all(&dir).unwrap();
                image.save(dir.join(format!("{label}.png"))).unwrap();
            }
            Some(image)
        };
        let before = frame(&core.world.lock(),&service,"Before");
        if let Some(image) = &before {
            let mut masks = [0;3];
            for pixel in image.pixels() {
                if pixel[0]>170 && pixel[1]<15 && pixel[2]<15 {masks[0]+=1;}
                if pixel[2]>170 && pixel[0]<15 && pixel[1]<15 {masks[1]+=1;}
                if pixel[1]>170 && pixel[0]<15 && pixel[2]<15 {masks[2]+=1;}
            }
            eprintln!("Folder Move Classic: textured pixels A-red/B-blue/props={masks:?}");
            assert!(masks.iter().all(|count| *count>8));
            assert_ne!(masks[0],masks[1]);
        }
        let mut panel = redox_editor_ui::asset_browser::AssetBrowserPanel::default();
        let make_check = || AssetRequest::CheckFolderMove { from:"pack".into(), to:"moved".into() };
        assert!(!handle_folder_move_request(&core,&mut service,&mut panel,make_check()));
        let prepared = checked_folder_move(&core,&service,"pack","moved").unwrap();
        std::fs::create_dir(root.join("moved")).unwrap();
        std::fs::write(root.join("moved/file"),b"occupied after preview").unwrap();
        assert!(!handle_folder_move_request(&core,&mut service,&mut panel,AssetRequest::ConfirmFolderMove(prepared)));
        assert_eq!(std::fs::read(root.join("moved/file")).unwrap(),b"occupied after preview");
        assert!(browser_commit_asset_folder(&core,&mut service,"pack","moved").is_err());
        assert_eq!(core.undo.lock().entries().len(),0);
        std::fs::remove_dir_all(root.join("moved")).unwrap();
        let path_only = core.world.lock().spawn();
        let mut legacy = AssetRefs::default();
        legacy.set("MeshHandle",None,Some("pack/a.gltf".into()));
        core.world.lock().add_component(path_only,legacy);
        assert!(checked_folder_move(&core,&service,"pack","moved").unwrap_err().contains("Open scene"));
        core.world.lock().despawn(path_only);
        let prepared = checked_folder_move(&core,&service,"pack","moved").unwrap();
        assert!(handle_folder_move_request(&core,&mut service,&mut panel,AssetRequest::ConfirmFolderMove(prepared)));
        assert_eq!(core.undo.lock().entries().len(),1);
        verify(&core.world.lock(),&service,"moved");
        assert_eq!(frame(&core.world.lock(),&service,"Moved"),before);
        std::fs::create_dir(root.join("pack")).unwrap();
        std::fs::write(root.join("pack/keep"),b"unrelated").unwrap();
        assert!(!apply_editor_history(&core,Some(&mut service),HistoryAction::Undo));
        assert_eq!(std::fs::read(root.join("pack/keep")).unwrap(),b"unrelated");
        assert_eq!(core.undo.lock().entries().len(),1);
        assert!(core.undo.lock().redo_entries().is_empty());
        verify(&core.world.lock(),&service,"moved");
        std::fs::remove_dir_all(root.join("pack")).unwrap();
        assert!(apply_editor_history(&core,Some(&mut service),HistoryAction::Undo));
        assert!(core.undo.lock().entries().is_empty());
        assert_eq!(core.undo.lock().redo_entries().len(),1);
        verify(&core.world.lock(),&service,"pack");
        assert_eq!(frame(&core.world.lock(),&service,"Undo"),before);
        std::fs::create_dir(root.join("moved")).unwrap();
        std::fs::write(root.join("moved/keep"),b"unrelated redo").unwrap();
        assert!(!apply_editor_history(&core,Some(&mut service),HistoryAction::Redo));
        assert!(core.undo.lock().entries().is_empty());
        assert_eq!(core.undo.lock().redo_entries().len(),1);
        assert_eq!(std::fs::read(root.join("moved/keep")).unwrap(),b"unrelated redo");
        verify(&core.world.lock(),&service,"pack");
        std::fs::remove_dir_all(root.join("moved")).unwrap();
        // Changes to the membership invalidate this historical move.
        std::fs::write(root.join("pack/other.bin"),b"new file").unwrap();
        assert!(!apply_editor_history(&core,Some(&mut service),HistoryAction::Redo));
        assert_eq!(core.undo.lock().redo_entries().len(),1);
        std::fs::remove_file(root.join("pack/other.bin")).unwrap();
        assert!(apply_editor_history(&core,Some(&mut service),HistoryAction::Redo));
        assert_eq!(core.undo.lock().entries().len(),1);
        assert!(core.undo.lock().redo_entries().is_empty());
        verify(&core.world.lock(),&service,"moved");
        assert_eq!(frame(&core.world.lock(),&service,"Redo"),before);

        let mut reopened = redox_ecs::World::new();
        redox_editor_ui::file_menu::open_project_level(&saved,&core.registry.lock(),&mut reopened,&root).unwrap();
        verify(&reopened,&service,"moved");
        assert_eq!(frame(&reopened,&service,"Reopen"),before);
        eprintln!("Folder history validated in live and reopened worlds; GUIDs, saved poses, source/shared files and both history conflict directions preserved.");
        drop(service);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
