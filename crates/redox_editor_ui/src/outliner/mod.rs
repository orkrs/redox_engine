//! Outliner panel: scene hierarchy or OFPA world cells.

mod scene;
mod world;

use std::collections::HashSet;

use redox_ecs::World;
use redox_editor_core::undo::UndoStack;
use redox_editor_core::{EditorContext, Selection};
use redox_editor_scene::guid_index::GuidIndex;
use redox_editor_scene::{WorldGitTracker, WorldSession};
use redox_reflect::TypeRegistry;
use redox_scene::{EntityGuid, PartitionCell};

pub use scene::{OutlinerDragPayload,duplicate_outliner_button};

pub(crate) enum SceneCommand {
    Duplicate(EntityGuid),
    Delete(EntityGuid),
    Visibility(EntityGuid, bool),
    Lock(EntityGuid, bool),
    Reparent { child: EntityGuid, parent: Option<EntityGuid> },
    Isolate(Vec<EntityGuid>),
}

impl SceneCommand {
    pub(crate) fn run(self, core: &EditorContext) {
        let (guid, command) = match self {
            Self::Duplicate(guid) => (guid, "duplicate"),
            Self::Isolate(guids) => {
                let mut world = core.world.lock();
                let mut index = GuidIndex::new();
                index.rebuild(&world);
                let Some(selected) = guids.into_iter().map(|guid| index.get(guid))
                    .collect::<Option<HashSet<_>>>() else {
                    core.log.warn("Isolate cancelled: a selected actor no longer exists");
                    return;
                };
                if selected.is_empty() {
                    return;
                }
                let registry = core.registry.lock();
                let mut undo = core.undo.lock();
                if let Err(error) = redox_editor_scene::outliner_ops::isolate(
                    &mut undo, &mut world, &registry, &index, &selected,
                ) {
                    core.log.warn(format!("Isolate failed: {error}"));
                }
                return;
            }
            Self::Reparent { child, parent } => {
                let mut world = core.world.lock();
                let registry = core.registry.lock();
                let mut undo = core.undo.lock();
                if let Err(error) = redox_editor_scene::outliner_ops::reparent(
                    &mut undo, &mut world, &registry, child, parent, true,
                ) {
                    core.log.warn(format!("Reparent failed: {error}"));
                }
                return;
            }
            Self::Delete(guid) => (guid, "delete"),
            Self::Visibility(guid, visible) => {
                let mut world = core.world.lock();
                let registry = core.registry.lock();
                let mut undo = core.undo.lock();
                let label = if visible { "Show" } else { "Hide" };
                if let Err(error) = redox_editor_scene::outliner_ops::apply_visibility(
                    &mut world, &registry, &mut undo, guid, visible, label,
                ) {
                    core.log.warn(format!("{label} failed: {error}"));
                }
                return;
            }
            Self::Lock(guid, locked) => {
                let mut world = core.world.lock();
                let registry = core.registry.lock();
                let mut undo = core.undo.lock();
                if let Err(error) = redox_editor_scene::outliner_ops::apply_lock(
                    &mut world, &registry, &mut undo, guid, locked,
                ) {
                    core.log.warn(format!("Lock state change failed: {error}"));
                }
                return;
            }
        };
        let target = redox_editor_core::GuidResolver::resolve(&core.world.lock(), guid);
        if let Some(target) = target {
            core.selection.lock().set_primary(Some(target));
            let _ = core.commands.lock().run(core, command);
        }
    }
}

/// Panel listing scene entities or world cells.
#[derive(Default)]
pub struct OutlinerPanel {
    /// Text filter for names.
    pub filter: String,
    /// Filter by reflected component type name.
    pub component_filter: String,
    /// When set, only entities with validation errors are listed.
    pub errors_only: bool,
    /// Expanded folder guids in scene mode.
    pub expanded: HashSet<EntityGuid>,
    /// Shift-range anchor guid.
    pub range_anchor: Option<EntityGuid>,
    /// Guids flagged by validation (may be empty until B7).
    pub validation_errors: HashSet<EntityGuid>,
    /// Number of warnings already logged this session.
    pub(crate) warned_count: usize,
    pub(crate) scene_commands: Vec<SceneCommand>,
    /// Rows in the last flat list (metrics).
    pub flat_len: usize,
    /// Rows drawn last frame (virtual list).
    pub last_rows_drawn: usize,
}

/// Something the user asked the outliner to do.
pub enum OutlinerAction {
    /// Load a cell.
    LoadCell(PartitionCell),
    /// Unload a cell.
    UnloadCell(PartitionCell),
    /// Move the camera to an actor.
    FocusActor {
        /// Cell that contains the actor.
        cell: PartitionCell,
        /// Id of the actor.
        id: String,
    },
    /// Restore an actor file from version control.
    RevertActor {
        /// Cell that contains the actor.
        cell: PartitionCell,
        /// Id of the actor.
        id: String,
    },
    /// Focus the editor camera on a scene entity.
    FocusScene(EntityGuid),
}

impl OutlinerPanel {
    /// Draws the outliner and returns the actions requested this frame.
    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        world: &World,
        registry: &TypeRegistry,
        selection: &mut Selection,
        undo: &mut UndoStack,
        core: &EditorContext,
        scene_mode: bool,
        session: Option<&WorldSession>,
        git: Option<&WorldGitTracker>,
    ) -> Vec<OutlinerAction> {
        ui.horizontal(|ui| {
            ui.label("🔍");
            ui.text_edit_singleline(&mut self.filter);
            if scene_mode {
                ui.label("comp");
                ui.text_edit_singleline(&mut self.component_filter);
                ui.checkbox(&mut self.errors_only, "errors");
            }
        });
        ui.separator();

        if scene_mode {
            let mut index = GuidIndex::new();
            index.rebuild(world);
            scene::show_scene(ui, self, world, registry, selection, undo, core, &index)
        } else if let Some(session) = session {
            world::show_world(ui, &self.filter, world, selection, session, git)
        } else {
            ui.label("No level loaded.");
            Vec::new()
        }
    }
}
