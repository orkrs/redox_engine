//! Shared editor UI state passed into dock panels.

use parking_lot::Mutex;
use redox_editor_core::EditorContext;
use redox_editor_core::builtin_commands::record_spawn;
use redox_editor_debugger::{
    ConsoleFilter, CpuTimeline, FrameProfiler, GpuPassEntry, PieSession, RuntimeInspectorHighlight,
    RuntimeSearchQuery, TimeTravelBuffer,
};
use redox_editor_scene::{WorldGitTracker, WorldSession};
use redox_editor_viewport::{
    EditorCamera, GizmoState, ViewportDebugFlags, ViewportLayout, ViewportShading,
};
use std::sync::Arc;

use crate::asset_browser::{AssetBrowserPanel, AssetSpawnRequest};
use crate::audit_panel::AuditPanel;
use crate::brush_panel::BrushPanel;
use crate::command_palette::CommandPalette;
use crate::import_dialog_panel::ImportDialogPanel;
use crate::import_log_panel::ImportLogPanel;
use crate::material_canvas::{focus_from_report, graph_from_view};
use crate::material_editor::{MaterialEditorSession, MaterialOpenRequest};
use crate::node_canvas::NodeCanvas;
use crate::outliner::{OutlinerAction, OutlinerPanel};
use crate::packager::PackagerPanel;
use crate::reference_panel::ReferenceViewerPanel;
use crate::validation_model::ValidationPanelModel;
use redox_ecs::Entity;
use redox_gameplay::{AttributeSet, StateTreeComponent};
use std::path::PathBuf;

/// Console command input state (F5-10): the text being edited, submitted-line
/// history with Up/Down navigation, and the pending submission the host
/// drains once per frame.
#[derive(Default)]
pub struct ConsoleInputState {
    /// Current input line text.
    pub text: String,
    /// Submitted lines, oldest first (capped at 100).
    pub history: Vec<String>,
    /// History cursor while navigating (`None` = editing a fresh line).
    pub nav: Option<usize>,
    /// Line submitted by Enter, waiting for the host to execute it.
    pub submitted: Option<String>,
}

impl ConsoleInputState {
    /// Takes the current text as a submission (if non-blank), records it in
    /// history and clears the line.
    pub fn submit(&mut self) {
        let line = self.text.trim().to_owned();
        if line.is_empty() {
            return;
        }
        self.history.push(line.clone());
        if self.history.len() > 100 {
            self.history.remove(0);
        }
        self.submitted = Some(line);
        self.text.clear();
        self.nav = None;
    }

    /// Steps one entry older in history (ArrowUp).
    pub fn history_up(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let idx = self.nav.unwrap_or(self.history.len()).saturating_sub(1);
        self.nav = Some(idx);
        self.text = self.history[idx].clone();
    }

    /// Steps one entry newer in history (ArrowDown); past the newest returns
    /// to a fresh empty line.
    pub fn history_down(&mut self) {
        let Some(idx) = self.nav else { return };
        if idx + 1 >= self.history.len() {
            self.nav = None;
            self.text.clear();
        } else {
            self.nav = Some(idx + 1);
            self.text = self.history[idx + 1].clone();
        }
    }
}

/// Everything the dock / menus need without cloning the whole editor.
pub struct EditorUiCtx {
    /// Headless editor state: world, registry, selection, undo, log, status and commands.
    pub core: EditorContext,
    /// Gizmo state.
    pub gizmo: Arc<Mutex<GizmoState>>,
    /// Editor camera.
    pub camera: Arc<Mutex<EditorCamera>>,
    /// Play-in-editor session.
    pub pie: Arc<Mutex<PieSession>>,
    authoring: Mutex<Option<Authoring>>,
    /// Recent world snapshots for scrubbing back.
    pub time_travel: Arc<Mutex<TimeTravelBuffer>>,
    /// The open streaming world, if any.
    pub world_session: Arc<Mutex<Option<WorldSession>>>,
    /// Version-control status of the actors.
    pub git: Arc<Mutex<WorldGitTracker>>,
    /// Outliner panel state.
    pub outliner: Mutex<OutlinerPanel>,
    /// Asset browser panel state.
    pub assets: Mutex<AssetBrowserPanel>,
    /// Import log tab shell.
    pub import_log: Mutex<ImportLogPanel>,
    /// Import file dialog.
    pub import_dialog: Mutex<ImportDialogPanel>,
    /// Reference viewer tab.
    pub reference_viewer: Mutex<ReferenceViewerPanel>,
    /// Asset audit tab.
    pub audit: Mutex<AuditPanel>,
    /// Command palette state.
    pub palette: Mutex<CommandPalette>,
    /// Brush panel state.
    pub brush: Mutex<BrushPanel>,
    /// Node graph panel state.
    pub graph: Mutex<NodeCanvas>,
    /// Open material graph document, if any (Graph tab / Material mode).
    pub material: Mutex<Option<MaterialEditorSession>>,
    pub material_preview_tex: Mutex<Option<egui::TextureId>>,
    /// Packager panel state.
    pub packager: Mutex<PackagerPanel>,
    /// Entity driven by the node graph demo, if any.
    pub demo_agent: Mutex<Option<Entity>>,
    /// Actions requested by panels, executed by the host.
    pub pending_actions: Mutex<Vec<OutlinerAction>>,
    /// Jump selected in Undo History; the app executes it with the asset service.
    pub pending_history_jump: Mutex<Option<usize>>,
    /// Asset browser Spawn clicks land here; integrator drains and places proxies.
    pub pending_asset_spawns: Mutex<Vec<AssetSpawnRequest>>,
    /// Whether placed objects snap to surfaces.
    pub surface_snap: Mutex<bool>,
    /// Whether gizmo axes follow the object's rotation.
    pub local_space: Mutex<bool>,
    /// Whether the previous committed transforms are drawn as ghosts.
    pub show_git_ghosts: Mutex<bool>,
    /// Shading mode of the viewport.
    pub shading: Mutex<ViewportShading>,
    /// Layout of the viewport (single or quad).
    pub layout: Mutex<ViewportLayout>,
    /// F6 overdraw / F7 AABBs — integrator reads these for debug draws.
    pub debug_flags: Mutex<ViewportDebugFlags>,
    /// Frame time history.
    pub profiler: Mutex<FrameProfiler>,
    /// Latest CPU span timeline from the dispatcher.
    pub cpu_timeline: Mutex<CpuTimeline>,
    /// Latest GPU pass list (durations optional).
    pub gpu_passes: Mutex<Vec<GpuPassEntry>>,
    /// Position of the time-travel scrubber.
    pub tt_scrub_idx: Mutex<usize>,
    /// Frames per second shown in the UI.
    pub fps: Mutex<f32>,
    /// Frame time in milliseconds shown in the UI.
    pub frame_ms: Mutex<f32>,
    /// Integrator may overwrite with real GPU memory stats; shown in Viewport toolbar.
    pub vram_label: Mutex<String>,
    /// Scene validation issues for the Issues tab.
    pub validation: Mutex<ValidationPanelModel>,
    /// Console tab filter state.
    pub console_filter: Mutex<ConsoleFilter>,
    /// Console command input line, history and pending submission (F5-10).
    pub console_input: Mutex<ConsoleInputState>,
    /// Runtime inspector search box.
    pub runtime_search: Mutex<RuntimeSearchQuery>,
    /// Viewport highlight driven by runtime inspector.
    pub runtime_highlight: Mutex<RuntimeInspectorHighlight>,
    /// Commit message buffer for scene git (Console / git overlay).
    pub scene_commit_message: Mutex<String>,
}

impl EditorUiCtx {
    /// Creates the shared context from the editor's core state.
    pub fn new(
        core: EditorContext,
        gizmo: Arc<Mutex<GizmoState>>,
        camera: Arc<Mutex<EditorCamera>>,
    ) -> Self {
        core.log.info("RedOx Studio ready");
        let mut palette = CommandPalette::default();
        palette.add_registry_commands(core.commands.lock().entries());
        Self {
            core,
            gizmo,
            camera,
            pie: Arc::new(Mutex::new(PieSession::new())),
            authoring: Mutex::new(None),
            time_travel: Arc::new(Mutex::new(TimeTravelBuffer::default())),
            world_session: Arc::new(Mutex::new(None)),
            git: Arc::new(Mutex::new(WorldGitTracker::new("worlds/arena"))),
            outliner: Mutex::new(OutlinerPanel::default()),
            assets: Mutex::new(AssetBrowserPanel::default()),
            import_log: Mutex::new(ImportLogPanel::new()),
            import_dialog: Mutex::new(ImportDialogPanel::new()),
            reference_viewer: Mutex::new(ReferenceViewerPanel::new()),
            audit: Mutex::new(AuditPanel::new()),
            palette: Mutex::new(palette),
            brush: Mutex::new(BrushPanel::default()),
            graph: Mutex::new(NodeCanvas::default()),
            material: Mutex::new(None),
            material_preview_tex: Mutex::new(None),
            packager: Mutex::new(PackagerPanel::new("worlds/arena")),
            demo_agent: Mutex::new(None),
            pending_actions: Mutex::new(Vec::new()),
            pending_history_jump: Mutex::new(None),
            pending_asset_spawns: Mutex::new(Vec::new()),
            surface_snap: Mutex::new(true),
            local_space: Mutex::new(false),
            show_git_ghosts: Mutex::new(true),
            shading: Mutex::new(ViewportShading::Lit),
            layout: Mutex::new(ViewportLayout::Single),
            debug_flags: Mutex::new(ViewportDebugFlags::default()),
            profiler: Mutex::new(FrameProfiler::default()),
            cpu_timeline: Mutex::new(CpuTimeline::default()),
            gpu_passes: Mutex::new(Vec::new()),
            tt_scrub_idx: Mutex::new(0),
            fps: Mutex::new(0.0),
            frame_ms: Mutex::new(0.0),
            vram_label: Mutex::new("VRAM: n/a".into()),
            validation: Mutex::new(ValidationPanelModel::default()),
            console_filter: Mutex::new(ConsoleFilter::default()),
            console_input: Mutex::new(ConsoleInputState::default()),
            runtime_search: Mutex::new(RuntimeSearchQuery::default()),
            runtime_highlight: Mutex::new(RuntimeInspectorHighlight::default()),
            scene_commit_message: Mutex::new("Update scene".into()),
        }
    }

    /// Appends a line to the console.
    pub fn log(&self, line: impl Into<String>) {
        self.core.log.push(line);
    }

    /// Registers the open scene and project root for scene-level git (status, diff, commit, pull).
    pub fn track_scene_git(
        &self,
        scene_file: impl AsRef<std::path::Path>,
        project_root: impl AsRef<std::path::Path>,
    ) {
        let mut git = self.git.lock();
        git.set_tracked_scene(scene_file, project_root);
        if let Err(err) = git.refresh_scene_git() {
            self.log(format!("[WARN] Scene git: {err}"));
        }
    }

    /// Queue an asset spawn request (no world mutation).
    pub fn request_asset_spawn(&self, path: impl Into<PathBuf>) {
        self.pending_asset_spawns
            .lock()
            .push(AssetSpawnRequest::new(path.into()));
    }

    /// Queue a fully-specified spawn request (path + optional label + kind).
    pub fn enqueue_asset_spawn(&self, req: AssetSpawnRequest) {
        self.pending_asset_spawns.lock().push(req);
    }

    /// Drain queued asset spawn requests for the integrator.
    pub fn drain_asset_spawns(&self) -> Vec<AssetSpawnRequest> {
        std::mem::take(&mut *self.pending_asset_spawns.lock())
    }

    /// Opens a `.matgraph` into the material editor and switches the graph canvas to Material mode.
    pub fn open_material(&self, request: MaterialOpenRequest) -> Result<(), String> {
        let session =
            MaterialEditorSession::open(&request.path, request.guid).map_err(|e| e.to_string())?;
        let graph = graph_from_view(&session.view);
        let active = focus_from_report(&session.compile, session.focused_node);
        {
            let mut canvas = self.graph.lock();
            canvas.load_material(graph, active);
        }
        *self.material.lock() = Some(session);
        self.log(format!("[INFO] Opened material {}", request.path.display()));
        Ok(())
    }

    /// Pushes the material view back into the node canvas (after edits).
    pub fn refresh_material_canvas(&self) {
        let material = self.material.lock();
        let Some(session) = material.as_ref() else {
            return;
        };
        let graph = graph_from_view(&session.view);
        let active = focus_from_report(&session.compile, session.focused_node);
        drop(material);
        self.graph.lock().load_material(graph, active);
    }

    /// Spawn a patrol/chase AI agent for the StateTree debugger.
    /// The spawn is one undo step named "Spawn StateTree Agent".
    pub fn spawn_demo_agent(&self) {
        self.core.undo.lock().begin("Spawn StateTree Agent");
        let e = {
            let mut world = self.core.world.lock();
            let e = world.spawn(); // undo: tx
            world.add_component(
                // undo: tx
                e,
                redox_math::Transform::from_translation(redox_math::Vec3::new(56.0, 1.0, 50.0)),
            );
            world.add_component(e, StateTreeComponent::patrol_chase()); // undo: tx
            world.add_component(e, AttributeSet::default_character()); // undo: tx
            e
        };
        record_spawn(&self.core, e);
        self.core.undo.lock().commit();
        *self.demo_agent.lock() = Some(e);
        self.graph.lock().load_patrol_chase();
        self.log(format!("[INFO] Demo StateTree agent #{}", e.id()));
    }

    /// Graph StateTree/GAS source: primary selection if it has `StateTreeComponent`, else `demo_agent`.
    pub fn resolve_graph_agent_entity(&self) -> Option<Entity> {
        let primary = self.core.selection.lock().primary;
        {
            let world = self.core.world.lock();
            if let Some(e) = primary
                && world.get_component::<StateTreeComponent>(e).is_some()
            {
                return Some(e);
            }
        }
        *self.demo_agent.lock()
    }
}

struct Authoring {
    world: redox_ecs::World,
    undo: redox_editor_core::undo::UndoStack,
    selection: redox_editor_core::selection::Selection,
    agent: Option<Entity>,
    session: Option<WorldSession>,
}

impl EditorUiCtx {
    /// Starts a disposable runtime world without changing the authoring world on failure.
    pub fn start_editor_play(
        &self,
        root: Option<&std::path::Path>,
        mode: redox_editor_debugger::PieRunMode,
    ) -> Result<(), String> {
        use redox_editor_debugger::{PieRunMode, PieSceneLoad, PieSettings, prepare_pie_world};
        let mut pie = self.pie.lock();
        if pie.running {
            pie.resume();
            return Ok(());
        }
        let settings = if mode == PieRunMode::Play {
            root.map(PieSettings::try_load_project_overrides).transpose()?.unwrap_or_default()
        } else {
            PieSettings::default()
        };
        let mut source = self.core.world.lock();
        let registry = self.core.registry.lock();
        let mut sandbox = redox_ecs::World::new();
        let mut ids = std::collections::HashMap::new();
        if settings.start_scene.is_none() {
            for entity in source.all_entities() {
                let clone = sandbox.spawn();
                for value in registry.snapshot_entity(&source, entity) {
                    registry.insert_component(&mut sandbox, clone, &value)
                        .map_err(|err| err.to_string())?;
                }
                if let Some(guid) = source.get_component::<redox_scene::EntityGuid>(entity) {
                    sandbox.add_component(clone, *guid);
                }
                if let Some(agent) = source.get_component::<StateTreeComponent>(entity) {
                    sandbox.add_component(clone, agent.clone());
                }
                if let Some(marker) = source.get_component::<redox_editor_core::editor_only::EditorOnly>(entity) {
                    sandbox.add_component(clone, *marker);
                }
                ids.insert(entity, clone);
            }
            for (&original, &clone) in &ids {
                if let Some(redox_ecs::Parent(parent)) = source.get_component::<redox_ecs::Parent>(original)
                    && let Some(&target) = ids.get(parent)
                {
                    redox_ecs::set_parent(&mut sandbox, clone, target);
                }
            }
        }
        if let (_, PieSceneLoad::Failed(error)) = prepare_pie_world(&settings, root, &registry, &mut sandbox) {
            return Err(error);
        }
        let mut agent = self.demo_agent.lock();
        let previous_agent = *agent;
        *agent = previous_agent.and_then(|id| ids.get(&id).copied());
        *self.authoring.lock() = Some(Authoring {
            world: std::mem::replace(&mut *source, sandbox),
            undo: std::mem::take(&mut *self.core.undo.lock()),
            selection: std::mem::take(&mut *self.core.selection.lock()),
            agent: previous_agent,
            session: self.world_session.lock().take(),
        });
        pie.start_with_mode(&source, &registry, mode);
        Ok(())
    }

    /// Discards the runtime world and restores the original authoring state by ownership.
    pub fn stop_editor_play(&self) {
        let mut pie = self.pie.lock();
        if let Some(saved) = self.authoring.lock().take() {
            *self.core.world.lock() = saved.world;
            *self.core.undo.lock() = saved.undo;
            *self.core.selection.lock() = saved.selection;
            *self.demo_agent.lock() = saved.agent;
            *self.world_session.lock() = saved.session;
            *pie = Default::default();
            self.time_travel.lock().frames.clear();
        }
    }
}
