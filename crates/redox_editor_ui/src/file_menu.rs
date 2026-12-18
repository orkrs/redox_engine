//! The File menu of the editor: items, the unsaved-changes prompt, path dialogs and the load
//! report. Requests come in through the queue from menu items, palette commands and hotkeys.
//! The dialog rules themselves live in `redox_editor_core::file_state`.

use std::path::{Path, PathBuf};

use redox_asset::AssetRegistry;
use redox_ecs::World;
use redox_editor_assets::ReferenceIndex;
use redox_editor_core::EditorContext;
use redox_editor_core::UndoStack;
use redox_editor_core::autosave::AutosaveSource;
use redox_editor_core::file_commands::{FileRequest, FileRequestQueue};
use redox_editor_core::file_state::{self, PromptAnswer, PromptOutcome, SaveTarget};
use redox_editor_core::project::{ProjectContext, ProjectOpenOptions, RECENT_FILE, RecentProjects};
use redox_editor_core::project_template::ProjectTemplate;
use redox_editor_debugger::PieSession;
use redox_editor_debugger::pie_save::{PieSaveBlock, save_level_if_allowed};
use redox_editor_plugins::BUILTIN_PLUGIN_NAMES;
use redox_editor_scene::validate::{
    ValidateLevelOptions, ValidationReport, ValidationSettings, blocks_pie, validate_level,
};
use redox_editor_scene::{Level, LoadReport};

/// Opens a saved level using the active project assets without writing sidecars.
pub fn open_project_level(
    path: &Path,
    registry: &redox_reflect::TypeRegistry,
    world: &mut World,
    assets_root: &Path,
) -> Result<(Level, LoadReport), redox_editor_scene::LevelError> {
    let assets = AssetRegistry::scan_read_only(assets_root).ok().map(|(assets, _)| assets);
    match assets.as_ref() {
        Some(assets) => Level::open_with_resolver(
            path, registry, world, Some(assets_root),
            Some(&|guid, hint| redox_editor_scene::asset_resolve::resolve_project_asset(assets, guid, hint)),
        ),
        None => Level::open_with_assets(path, registry, world, Some(assets_root)),
    }
}

/// Window title when no level is open.
const EDITOR_TITLE: &str = "RedOx Studio — Editor";

#[derive(Clone, Debug, PartialEq, Eq)]
enum PendingAction {
    NewLevel,
    OpenLevel,
    ReloadLevel(PathBuf),
    OpenIndexedLevel { root: PathBuf, relative: PathBuf },
    CloseLevel,
    OpenProject,
    NewProject,
    Quit,
}

fn indexed_level_path(root: &Path, relative: &Path) -> Result<PathBuf, String> {
    use std::path::Component;
    if !relative.components().all(|part| matches!(part, Component::Normal(_)))
        || !relative.to_str().is_some_and(|s| s.ends_with(".scene.ron"))
    {
        return Err("invalid indexed scene path".to_owned());
    }
    let root = root.canonicalize().map_err(|err| err.to_string())?;
    let path = root.join(relative).canonicalize().map_err(|err| err.to_string())?;
    if !path.starts_with(&root) || !path.is_file() {
        return Err("indexed scene is outside the assets root or is not a file".to_owned());
    }
    Ok(path)
}

/// What a path dialog is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PathPurpose {
    OpenLevel,
    SaveAs,
    OpenProject,
    NewProject,
}

impl PathPurpose {
    fn title(self) -> &'static str {
        match self {
            PathPurpose::OpenLevel => "Open Level",
            PathPurpose::SaveAs => "Save Level As",
            PathPurpose::OpenProject => "Open Project",
            PathPurpose::NewProject => "New Project",
        }
    }
}

/// A dialog that takes a path typed by the user.
struct PathDialog {
    purpose: PathPurpose,
    text: String,
    template: ProjectTemplate,
    error: Option<String>,
    after_save: Option<PendingAction>,
}

/// What the user did in a path dialog during one frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DialogAction {
    Stay,
    Confirm,
    Cancel,
}

/// Level, project and dialog state behind the File menu.
pub struct FileMenu {
    queue: FileRequestQueue,
    level: Option<Level>,
    project: Option<ProjectContext>,
    recent: RecentProjects,
    recent_path: PathBuf,
    prompt: Option<PendingAction>,
    dialog: Option<PathDialog>,
    report: Vec<String>,
    last_load_report: LoadReport,
    quit_requested: bool,
    shown_title: String,
    /// When true, Save is disabled (PIE running).
    pie_blocks_save: bool,
    reload_requested: bool,
    /// Parent window for native file dialogs (F5-02); set by the host app.
    parent_window: Option<std::sync::Arc<winit::window::Window>>,
}

impl FileMenu {
    /// Creates the menu state and reads the recent-projects list. A broken list is logged and
    /// replaced by an empty one.
    pub fn new(queue: FileRequestQueue, ctx: &EditorContext) -> Self {
        Self::with_recent_path(queue, ctx, PathBuf::from(RECENT_FILE))
    }

    fn with_recent_path(queue: FileRequestQueue, ctx: &EditorContext, recent_path: PathBuf) -> Self {
        let recent = RecentProjects::load(&recent_path).unwrap_or_else(|err| {
            ctx.log.warn(format!("recent projects ignored: {err}"));
            RecentProjects::default()
        });
        Self {
            queue,
            level: None,
            project: None,
            recent,
            recent_path,
            prompt: None,
            dialog: None,
            report: Vec::new(),
            last_load_report: LoadReport::default(),
            quit_requested: false,
            shown_title: String::new(),
            pie_blocks_save: false,
            reload_requested: false,
            parent_window: None,
        }
    }

    /// Sets the parent window for native file dialogs (F5-02). Without a
    /// parent the dialog still opens, just unattached (Wayland may refuse
    /// or hide it) — the text input fallback always remains available.
    pub fn set_parent_window(&mut self, window: std::sync::Arc<winit::window::Window>) {
        self.parent_window = Some(window);
    }

    /// Opens the OS file/folder dialog for `purpose` and returns the picked
    /// path. `None` means cancelled OR no portal/display available — rfd's
    /// synchronous API does not distinguish them; callers keep the text
    /// input as the working fallback either way (documented in EDT-A-03).
    fn pick_native_path(&self, purpose: PathPurpose, current_text: &str) -> Option<PathBuf> {
        let mut dialog = rfd::FileDialog::new().set_title(purpose.title());
        if let Some(window) = &self.parent_window {
            dialog = dialog.set_parent(&**window);
        }
        match purpose {
            PathPurpose::OpenLevel => dialog.add_filter("Scene", &["scene.ron"]).pick_file(),
            PathPurpose::SaveAs => {
                let name = Path::new(current_text)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| "untitled.scene.ron".to_string());
                dialog.set_file_name(&name).save_file()
            }
            PathPurpose::OpenProject | PathPurpose::NewProject => dialog.pick_folder(),
        }
    }

    /// The open level, if any.
    pub fn level(&self) -> Option<&Level> {
        self.level.as_ref()
    }

    /// Warnings from the last level open.
    pub fn last_load_report(&self) -> &LoadReport {
        &self.last_load_report
    }

    /// Re-runs scene validation on the open level.
    pub fn validate_current(
        &self,
        ctx: &EditorContext,
        assets_root: Option<&Path>,
        asset_registry: Option<&AssetRegistry>,
        reference_index: Option<&ReferenceIndex>,
        settings: ValidationSettings,
    ) -> Option<ValidationReport> {
        let level = self.level.as_ref()?;
        let world = ctx.world.lock();
        let registry = ctx.registry.lock();
        let scene_path = level.path().and_then(|p| p.to_str());
        Some(validate_level(
            &world,
            &registry,
            ValidateLevelOptions {
                assets_root,
                asset_registry,
                reference_index,
                scene_path,
                settings,
                load_report: Some(&self.last_load_report),
            },
        ))
    }

    /// Whether PIE should be blocked for `report` under `settings`.
    pub fn pie_blocked(report: &ValidationReport, settings: &ValidationSettings) -> bool {
        blocks_pie(report, settings)
    }

    /// Updates whether PIE blocks Save (call once per frame from the host).
    pub fn set_pie_blocks_save(&mut self, pie: &PieSession) {
        self.pie_blocks_save = pie.blocks_persistent_save();
    }

    /// Queues `request` for the next [`Self::handle_requests`].
    pub fn push_request(&self, request: FileRequest) {
        self.queue.push(request);
    }

    /// The open scene level as an autosave source. `None` when no scene level is open (a world
    /// level writes its actors as they change and needs no autosave).
    pub fn autosave_source<'a>(&'a self, ctx: &'a EditorContext) -> Option<LevelAutosave<'a>> {
        let level = self.level.as_ref().filter(|level| !level.is_world())?;
        Some(LevelAutosave { ctx, level })
    }

    /// The project that is open, if any.
    pub fn project(&self) -> Option<&ProjectContext> {
        self.project.as_ref()
    }

    /// Mutable project context for plugin settings UI.
    pub fn project_mut(&mut self) -> Option<&mut ProjectContext> {
        self.project.as_mut()
    }

    /// Draws the File menu items. Each item queues a request; the recent-project list opens a
    /// path dialog filled with the chosen folder.
    pub fn show_items(&mut self, ui: &mut egui::Ui) {
        let mut availability = file_state::availability(self.level.is_some());
        if self.pie_blocks_save {
            availability.save = false;
            availability.save_as = false;
        }
        if ui.button("New Level").clicked() {
            self.queue.push(FileRequest::NewLevel);
        }
        if ui.button("Open Level...").clicked() {
            self.queue.push(FileRequest::OpenLevel);
        }
        let can_reload = !self.pie_blocks_save
            && self.level.as_ref().is_some_and(|level| !level.is_world() && level.path().is_some());
        if ui.add_enabled(can_reload, egui::Button::new("Reload Scene")).clicked() {
            self.reload_requested = true;
        }
        if ui
            .add_enabled(availability.save, egui::Button::new("Save   Ctrl+S"))
            .clicked()
        {
            self.queue.push(FileRequest::Save);
        }
        if ui
            .add_enabled(availability.save_as, egui::Button::new("Save As..."))
            .clicked()
        {
            self.queue.push(FileRequest::SaveAs);
        }
        if ui
            .add_enabled(availability.close, egui::Button::new("Close Level"))
            .clicked()
        {
            self.queue.push(FileRequest::CloseLevel);
        }
        ui.separator();
        if ui.button("New Project...").clicked() {
            self.queue.push(FileRequest::NewProject);
        }
        if ui.button("Open Project...").clicked() {
            self.queue.push(FileRequest::OpenProject);
        }
        let mut picked: Option<String> = None;
        ui.menu_button("Recent Projects", |ui| {
            if self.recent.entries().is_empty() {
                ui.label("No recent projects");
            }
            for entry in self.recent.entries() {
                if ui.button(entry.as_str()).clicked() {
                    picked = Some(entry.clone());
                }
            }
        });
        if let Some(entry) = picked {
            self.open_path_dialog_with(PathPurpose::OpenProject, entry);
        }
    }

    /// Runs the requests queued since the last call.
    pub fn handle_requests(&mut self, ctx: &EditorContext, pie: &PieSession) {
        let requests = self.queue.take_all();
        let reload_requested = std::mem::take(&mut self.reload_requested);
        if pie.blocks_persistent_save() {
            if reload_requested || !requests.is_empty() { ctx.log.warn("stop Play before changing or saving the editor document"); }
            return;
        }
        if reload_requested {
            if self.dialog.is_some() || self.prompt.is_some() {
                ctx.log.warn("finish the current file prompt or dialog before reloading");
            } else if let Some(path) = self.level.as_ref().filter(|level| !level.is_world())
                .and_then(Level::path).map(Path::to_owned)
            {
                self.gated(PendingAction::ReloadLevel(path), ctx);
            }
            return;
        }
        for request in requests {
            if self.dialog.as_ref().is_some_and(|dialog| dialog.after_save.is_some()) {
                ctx.log.warn("answer the open Save As dialog first");
                break;
            }
            match request {
                FileRequest::NewLevel => self.gated(PendingAction::NewLevel, ctx),
                FileRequest::OpenLevel => self.gated(PendingAction::OpenLevel, ctx),
                FileRequest::CloseLevel => self.gated(PendingAction::CloseLevel, ctx),
                FileRequest::NewProject => self.gated(PendingAction::NewProject, ctx),
                FileRequest::OpenProject => self.gated(PendingAction::OpenProject, ctx),
                FileRequest::Save => {
                    self.save_level(ctx, pie);
                }
                FileRequest::SaveAs => self.save_as_request(ctx),
            }
        }
    }

    /// Called when the window asks to close. Returns `true` when the window may close now;
    /// otherwise the unsaved-changes prompt is opened and a later confirmed Quit closes it.
    pub fn request_quit(&mut self, ctx: &EditorContext) -> bool {
        if self.prompt.is_some() || self.dialog.as_ref().is_some_and(|dialog| dialog.after_save.is_some()) {
            return false;
        }
        if file_state::needs_save_prompt(self.is_dirty(ctx)) {
            self.prompt = Some(PendingAction::Quit);
            false
        } else {
            true
        }
    }

    /// Whether a confirmed Quit is waiting. Clears the flag.
    pub fn take_quit_request(&mut self) -> bool {
        std::mem::take(&mut self.quit_requested)
    }

    /// The window title when it changed since the last call.
    pub fn take_title_change(&mut self, ctx: &EditorContext) -> Option<String> {
        let base = self
            .level
            .as_ref()
            .map(|level| level.title())
            .unwrap_or_else(|| EDITOR_TITLE.to_string());
        let title = file_state::window_title(&base, self.is_dirty(ctx));
        if title == self.shown_title {
            return None;
        }
        self.shown_title = title.clone();
        Some(title)
    }

    /// Draws the open dialogs: the unsaved-changes prompt, the path dialog and the load report.
    pub fn show_windows(
        &mut self,
        egui_ctx: &egui::Context,
        ctx: &EditorContext,
        pie: &PieSession,
    ) {
        if pie.blocks_persistent_save() { return; }
        self.show_prompt(egui_ctx, ctx, pie);
        self.show_path_dialog(egui_ctx, ctx);
        self.show_report(egui_ctx);
    }

    /// Opens a saved scene reported by the active asset index through the
    /// same unsaved-changes and Play guards as the File menu.
    pub fn request_indexed_scene(
        &mut self, root: &Path, relative: &Path, ctx: &EditorContext, pie: &PieSession,
    ) {
        if pie.blocks_persistent_save() || self.dialog.is_some() || self.prompt.is_some() {
            ctx.log.warn("stop Play or finish the open file dialog before opening an indexed scene");
            return;
        }
        let target = match indexed_level_path(root, relative) {
            Ok(path) => path,
            Err(error) => {
                ctx.log.warn(format!("Cannot open indexed scene {}: {error}", relative.display()));
                return;
            }
        };
        if self.level.as_ref().and_then(Level::path).and_then(|path| path.canonicalize().ok())
            .is_some_and(|open| open == target)
        {
            ctx.log.info(format!("Scene {} is already open", relative.display()));
            return;
        }
        self.gated(PendingAction::OpenIndexedLevel {
            root: root.to_owned(), relative: relative.to_owned(),
        }, ctx);
    }

    fn gated(&mut self, action: PendingAction, ctx: &EditorContext) {
        if self.prompt.is_some() {
            ctx.log.warn("answer the open prompt first");
            return;
        }
        if file_state::needs_save_prompt(self.is_dirty(ctx)) {
            self.prompt = Some(action);
        } else {
            self.perform(action, ctx);
        }
    }

    fn perform(&mut self, action: PendingAction, ctx: &EditorContext) {
        match action {
            PendingAction::NewLevel => self.new_level(ctx),
            PendingAction::OpenLevel => self.open_path_dialog(PathPurpose::OpenLevel),
            PendingAction::ReloadLevel(path) => {
                if self.level.as_ref().and_then(Level::path) == Some(path.as_path()) {
                    match self.load_level(&path, ctx) {
                        Ok(report) => self.report = report,
                        Err(error) => {
                            ctx.log.error(format!("Cannot reload scene {}: {error}", path.display()));
                            self.report = vec![format!("Reload failed: {error}")];
                        }
                    }
                }
            }
            PendingAction::OpenIndexedLevel { root, relative } => {
                match indexed_level_path(&root, &relative).and_then(|path| self.load_level(&path, ctx)) {
                    Ok(report) => self.report = report,
                    Err(error) => ctx.log.warn(format!("Cannot open indexed scene {}: {error}", relative.display())),
                }
            }
            PendingAction::CloseLevel => self.close_level(ctx),
            PendingAction::OpenProject => self.open_path_dialog(PathPurpose::OpenProject),
            PendingAction::NewProject => self.open_path_dialog(PathPurpose::NewProject),
            PendingAction::Quit => self.quit_requested = true,
        }
    }

    fn answer_prompt(&mut self, answer: PromptAnswer, ctx: &EditorContext, pie: &PieSession) {
        let Some(action) = self.prompt.take() else {
            return;
        };
        match file_state::resolve_prompt(answer) {
            PromptOutcome::Abort => {}
            PromptOutcome::Continue => self.perform(action, ctx),
            PromptOutcome::SaveThenContinue => {
                let needs_path = self.level.as_ref().is_some_and(|level| level.path().is_none());
                if self.save_level(ctx, pie) {
                    self.perform(action, ctx);
                } else if needs_path && let Some(dialog) = &mut self.dialog
                    && dialog.purpose == PathPurpose::SaveAs
                {
                    dialog.after_save = Some(action);
                }
            }
        }
    }

    fn is_dirty(&self, ctx: &EditorContext) -> bool {
        let Some(level) = self.level.as_ref() else {
            return false;
        };
        let world = ctx.world.lock();
        let registry = ctx.registry.lock();
        level.is_dirty(&registry, &world)
    }

    fn save_as_request(&mut self, ctx: &EditorContext) {
        if self.level.is_none() {
            ctx.log.warn("no level is open");
            return;
        }
        self.open_path_dialog(PathPurpose::SaveAs);
    }

    /// Saves the level to its path. Returns `true` when the level was written. A level without
    /// a path opens the Save As dialog instead and returns `false`.
    fn save_level(&mut self, ctx: &EditorContext, pie: &PieSession) -> bool {
        if pie.blocks_persistent_save() {
            ctx.log.warn("save disabled while PIE is running");
            return false;
        }
        let Some(has_path) = self.level.as_ref().map(|level| level.path().is_some()) else {
            ctx.log.warn("no level is open");
            return false;
        };
        if file_state::save_target(has_path) == SaveTarget::AskPath {
            self.open_path_dialog(PathPurpose::SaveAs);
            return false;
        }
        let settings = ValidationSettings::default();
        if settings.warn_before_save {
            if let Some(report) = self.validate_current(ctx, None, None, None, settings)
                && report.has_problems()
            {
                ctx.log.warn(format!(
                    "validation: {} issue(s) before save",
                    report.issues.len()
                ));
            }
        }
        let Some(level) = self.level.as_mut() else {
            return false;
        };
        let mut world = ctx.world.lock();
        let registry = ctx.registry.lock();
        match save_level_if_allowed(pie, level, &registry, &mut world) {
            Ok(PieSaveBlock::Allowed) => {
                ctx.log.info(format!("saved {}", level.title()));
                true
            }
            Ok(PieSaveBlock::BlockedByPie) => {
                ctx.log.warn("save blocked during PIE");
                false
            }
            Err(err) => {
                ctx.log.error(format!("save failed: {err}"));
                false
            }
        }
    }

    fn new_level(&mut self, ctx: &EditorContext) {
        let level = {
            let mut world = ctx.world.lock();
            let registry = ctx.registry.lock();
            *world = World::new();
            Level::new_scene("untitled", &registry, &world)
        };
        self.install_level(level, ctx);
        ctx.log.info("new level: untitled");
    }

    fn close_level(&mut self, ctx: &EditorContext) {
        if self.level.take().is_none() {
            ctx.log.warn("no level is open");
            return;
        }
        *ctx.world.lock() = World::new();
        ctx.selection.lock().clear();
        *ctx.undo.lock() = UndoStack::default();
        ctx.log.info("level closed");
    }

    fn install_level(&mut self, level: Level, ctx: &EditorContext) {
        self.level = Some(level);
        ctx.selection.lock().clear();
        *ctx.undo.lock() = UndoStack::default();
    }

    /// Opens a level into a fresh world; the current level stays if the open fails. Returns the
    /// load report lines.
    fn load_level(&mut self, path: &Path, ctx: &EditorContext) -> Result<Vec<String>, String> {
        let mut fresh = World::new();
        let (level, report) = {
            let registry = ctx.registry.lock();
            let opened = if let Some(project) = &self.project {
                let assets = project.root().join(&project.manifest().assets_root);
                open_project_level(path, &registry, &mut fresh, &assets)
            } else {
                Level::open(path, &registry, &mut fresh)
            };
            opened.map_err(|err| err.to_string())?
        };
        *ctx.world.lock() = fresh;
        self.last_load_report = report;
        self.install_level(level, ctx);
        *ctx.status.lock() = "validation_refresh".into();
        ctx.log.info(format!("opened {}", path.display()));
        Ok(report_lines(&self.last_load_report))
    }

    fn save_level_as(&mut self, path: &Path, ctx: &EditorContext) -> Result<(), String> {
        let Some(level) = self.level.as_mut() else {
            return Err("no level is open".to_string());
        };
        let mut world = ctx.world.lock();
        let registry = ctx.registry.lock();
        level
            .save_as(path, &registry, &mut world)
            .map_err(|err| err.to_string())?;
        ctx.log.info(format!("saved as {}", path.display()));
        Ok(())
    }

    fn open_project(&mut self, root: &Path, ctx: &EditorContext) -> Result<(), String> {
        let options = ProjectOpenOptions {
            loadable_plugins: BUILTIN_PLUGIN_NAMES
                .iter()
                .map(|name| (*name).to_string())
                .collect(),
        };
        let project = ProjectContext::open_read_only_with_options(root, options)
            .map_err(|err| err.to_string())?;
        self.adopt_project(project, ctx)
    }

    fn new_project(
        &mut self,
        root: &Path,
        template: ProjectTemplate,
        ctx: &EditorContext,
    ) -> Result<(), String> {
        let name = root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "project".to_string());
        let project =
            ProjectContext::create(root, &name, template).map_err(|err| err.to_string())?;
        self.adopt_project(project, ctx)
    }

    /// Makes `project` the current project, remembers it in the recent list and opens its
    /// start scene. Warnings of the project and of the scene form the report.
    fn adopt_project(&mut self, mut project: ProjectContext, ctx: &EditorContext) -> Result<(), String> {
        let mut world = World::new();
        let loaded = if let Some(path) = project.start_scene_path() {
            let assets = project.root().join(&project.manifest().assets_root);
            Some(open_project_level(&path, &ctx.registry.lock(), &mut world, &assets)
                .map_err(|err| format!("{}: {err}", path.display()))?)
        } else {
            None
        };
        project.mark_opened().map_err(|err| err.to_string())?;

        let mut report: Vec<_> = project.warnings().iter().map(|warning| format!("{warning:?}")).collect();
        *ctx.world.lock() = world;
        if let Some((level, load_report)) = loaded {
            report.extend(report_lines(&load_report));
            self.last_load_report = load_report;
            self.install_level(level, ctx);
        } else {
            self.level = None;
            self.last_load_report = LoadReport::default();
            ctx.selection.lock().clear();
            *ctx.undo.lock() = UndoStack::default();
        }
        self.recent.push(project.root());
        self.save_recent(ctx);
        self.project = Some(project);
        self.report = report;
        *ctx.status.lock() = "validation_refresh".to_owned();
        Ok(())
    }

    fn save_recent(&self, ctx: &EditorContext) {
        if let Err(err) = self.recent.save(&self.recent_path) {
            ctx.log.warn(format!("recent projects not saved: {err}"));
        }
    }

    fn open_path_dialog(&mut self, purpose: PathPurpose) {
        let text = match purpose {
            PathPurpose::SaveAs => self
                .level
                .as_ref()
                .and_then(|level| level.path())
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| "untitled.scene.ron".to_string()),
            _ => String::new(),
        };
        self.open_path_dialog_with(purpose, text);
    }

    fn open_path_dialog_with(&mut self, purpose: PathPurpose, text: String) {
        self.dialog = Some(PathDialog {
            purpose,
            text,
            template: ProjectTemplate::ThreeDStarter,
            error: None,
            after_save: None,
        });
    }

    fn confirm_dialog(&mut self, dialog: &PathDialog, ctx: &EditorContext) -> Result<(), String> {
        let text = dialog.text.trim();
        if text.is_empty() {
            return Err("type a path first".to_string());
        }
        let path = PathBuf::from(text);
        match dialog.purpose {
            PathPurpose::OpenLevel => {
                self.report = self.load_level(&path, ctx)?;
                Ok(())
            }
            PathPurpose::SaveAs => {
                self.save_level_as(&path, ctx)?;
                if let Some(action) = dialog.after_save.clone() {
                    self.perform(action, ctx);
                }
                Ok(())
            }
            PathPurpose::OpenProject => self.open_project(&path, ctx),
            PathPurpose::NewProject => self.new_project(&path, dialog.template, ctx),
        }
    }

    fn show_prompt(&mut self, egui_ctx: &egui::Context, ctx: &EditorContext, pie: &PieSession) {
        let Some(action) = self.prompt.as_ref() else {
            return;
        };
        let mut answer: Option<PromptAnswer> = None;
        egui::Window::new("Unsaved changes")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(egui_ctx, |ui| {
                ui.label(format!(
                    "Save changes to the level before {}?",
                    action_label(action)
                ));
                match action {
                    PendingAction::OpenIndexedLevel { relative, .. } => { ui.label(relative.display().to_string()); }
                    PendingAction::ReloadLevel(path) => { ui.label(path.display().to_string()); }
                    _ => {}
                }
                ui.horizontal(|ui| {
                    if ui.button("Save").clicked() {
                        answer = Some(PromptAnswer::Save);
                    }
                    if ui.button("Don't save").clicked() {
                        answer = Some(PromptAnswer::DontSave);
                    }
                    if ui.button("Cancel").clicked() {
                        answer = Some(PromptAnswer::Cancel);
                    }
                });
            });
        if let Some(answer) = answer {
            self.answer_prompt(answer, ctx, pie);
        }
    }

    fn show_path_dialog(&mut self, egui_ctx: &egui::Context, ctx: &EditorContext) {
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let mut open = true;
        let mut action = DialogAction::Stay;
        let mut browse_clicked = false;
        egui::Window::new(dialog.purpose.title())
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(egui_ctx, |ui| {
                ui.label(
                    "Type a path, or pick one with the native dialog: a folder for projects and worlds, a *.scene.ron file for scenes.",
                );
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut dialog.text).desired_width(300.0));
                    if ui.button("Browse…").clicked() {
                        browse_clicked = true;
                    }
                });
                if dialog.purpose == PathPurpose::NewProject {
                    ui.horizontal(|ui| {
                        for template in ProjectTemplate::ALL {
                            let _ =
                                ui.radio_value(&mut dialog.template, template, template.label());
                        }
                    });
                }
                if let Some(error) = &dialog.error {
                    ui.colored_label(egui::Color32::LIGHT_RED, error.as_str());
                }
                ui.horizontal(|ui| {
                    if ui.button("Confirm").clicked() {
                        action = DialogAction::Confirm;
                    }
                    if ui.button("Cancel").clicked() {
                        action = DialogAction::Cancel;
                    }
                });
            });
        if !open {
            action = DialogAction::Cancel;
        }
        // Native dialog runs after the egui window is built (blocking portal
        // call, only from the explicit Browse button). Cancelled or no portal
        // available both yield None: the typed path remains the fallback.
        if browse_clicked {
            match self.pick_native_path(dialog.purpose, &dialog.text) {
                Some(path) => {
                    ctx.log
                        .info(format!("native dialog picked {}", path.display()));
                    dialog.text = path.display().to_string();
                }
                None => ctx
                    .log
                    .info("native file dialog unavailable or cancelled; type the path instead"),
            }
        }
        match action {
            DialogAction::Stay => self.dialog = Some(dialog),
            DialogAction::Cancel => {}
            DialogAction::Confirm => {
                if let Err(message) = self.confirm_dialog(&dialog, ctx) {
                    ctx.log.error(format!("dialog: {message}"));
                    dialog.error = Some(message);
                    self.dialog = Some(dialog);
                }
            }
        }
    }

    fn show_report(&mut self, egui_ctx: &egui::Context) {
        if self.report.is_empty() {
            return;
        }
        let mut close = false;
        egui::Window::new("Load report")
            .collapsible(false)
            .show(egui_ctx, |ui| {
                for line in &self.report {
                    ui.label(line.as_str());
                }
                if ui.button("Close").clicked() {
                    close = true;
                }
            });
        if close {
            self.report.clear();
        }
    }
}

/// One line per warning of a load report.
fn report_lines(report: &LoadReport) -> Vec<String> {
    report
        .warnings
        .iter()
        .map(|warning| format!("{warning:?}"))
        .collect()
}

/// The question in the prompt: what the user was about to do.
fn action_label(action: &PendingAction) -> &'static str {
    match action {
        PendingAction::NewLevel => "creating a new level",
        PendingAction::OpenLevel | PendingAction::OpenIndexedLevel { .. } => "opening another level",
        PendingAction::ReloadLevel(_) => "reloading this scene from disk",
        PendingAction::CloseLevel => "closing the level",
        PendingAction::OpenProject => "opening another project",
        PendingAction::NewProject => "creating a new project",
        PendingAction::Quit => "closing the editor",
    }
}

/// Autosave source of the open scene level: its path, dirty state and scene bytes.
pub struct LevelAutosave<'a> {
    ctx: &'a EditorContext,
    level: &'a Level,
}

impl AutosaveSource for LevelAutosave<'_> {
    fn is_dirty(&self) -> bool {
        let world = self.ctx.world.lock();
        let registry = self.ctx.registry.lock();
        self.level.is_dirty(&registry, &world)
    }

    fn level_name(&self) -> String {
        self.level.title()
    }

    fn level_path(&self) -> Option<std::path::PathBuf> {
        self.level.path().map(std::path::Path::to_path_buf)
    }

    fn snapshot_bytes(&self) -> Result<Vec<u8>, String> {
        let registry = self.ctx.registry.lock();
        let mut world = self.ctx.world.lock();
        self.level
            .snapshot_bytes(&registry, &mut world)
            .map_err(|err| err.to_string())
    }
}

#[cfg(test)]
#[path = "file_menu/restored_workflow_tests.rs"]
mod restored_workflow_tests;
