//! Inspector panel: draws an [`InspectorModel`] for the selection and turns edits into undo steps.

mod widgets;

use std::collections::HashSet;

use egui::{Color32, Id, Ui};
use redox_ecs::{Entity, World};
use redox_editor_core::component_catalog::{ComponentCatalog, DependencyPromptAnswer};
use redox_editor_core::component_commands::{
    ComponentAddResult, component_add, component_copy_values, component_remove,
    record_component_transaction,
};
use redox_editor_core::inspector_model::{InspectorModel, Row, RowValue};
use redox_editor_core::{EditorLog, UndoCommand, UndoStack};
use redox_gameplay::AttributeSet;
use redox_reflect::meta::FieldError;
use redox_reflect::{Reflect, ReflectValue, TypeRegistry};
use redox_render::systems::{MaterialHandle, MaterialParamOverride, MaterialParamOverrides};

/// Panel state kept between frames.
#[derive(Clone, Default)]
struct PanelState {
    filter: String,
    show_advanced: bool,
    add_filter: String,
    /// New material override name being typed (F5-03 section).
    override_name: String,
    /// Component type waiting for a dependency prompt answer.
    pending_add: Option<(&'static str, DependencyPromptAnswer)>,
}

/// What the user asked for on one row this frame.
enum RowAction {
    None,
    /// Set the field to this value.
    Set(ReflectValue),
    /// Point an asset reference at this path.
    AssignPath(String),
    /// Restore the field's default.
    Reset,
}

/// Panel that edits the components of the selected entities.
pub struct InspectorPanel;

impl InspectorPanel {
    /// Draws the selection (`entities`, primary first) and records edits on `undo`.
    ///
    /// Edits are applied after the frame is drawn and recorded as one undo step each: a single
    /// command when it touches one entity, a batch when it touches several.
    pub fn show(
        ui: &mut Ui,
        registry: &TypeRegistry,
        entities: &[Entity],
        world: &mut World,
        undo: &mut UndoStack,
        log: &EditorLog,
    ) {
        if entities.is_empty() {
            ui.label("No selection");
            return;
        }
        let state_id = Id::new("inspector_panel_state");
        let mut state: PanelState = ui.data(|d| d.get_temp(state_id)).unwrap_or_default();
        let commands = draw(ui, registry, entities, world, &mut state, log);
        ui.data_mut(|d| d.insert_temp(state_id, state));
        commit(registry, world, undo, commands);
    }
}

/// The selection in inspector order: the primary entity first, then the rest by id.
pub fn selection_entities(primary: Option<Entity>, set: &HashSet<Entity>) -> Vec<Entity> {
    let mut rest: Vec<Entity> = set
        .iter()
        .copied()
        .filter(|entity| Some(*entity) != primary)
        .collect();
    rest.sort();
    primary.into_iter().chain(rest).collect()
}

/// Draws the panel and returns the commands the user asked for this frame.
fn draw(
    ui: &mut Ui,
    registry: &TypeRegistry,
    entities: &[Entity],
    world: &mut World,
    state: &mut PanelState,
    log: &EditorLog,
) -> Vec<UndoCommand> {
    let world_ref: &World = world;
    let mut pending = Vec::new();
    header(ui, entities, world_ref);

    ui.horizontal(|ui| {
        ui.label("🔍");
        ui.text_edit_singleline(&mut state.filter);
        ui.checkbox(&mut state.show_advanced, "Advanced");
    });
    let model = InspectorModel::build(
        registry,
        world_ref,
        entities,
        &state.filter,
        state.show_advanced,
    );
    if !model.partial_components.is_empty() {
        ui.colored_label(
            Color32::GRAY,
            format!(
                "Only on some selected objects: {}",
                model.partial_components.join(", ")
            ),
        );
    }

    for section in &model.sections {
        let title = match section.category {
            Some(category) => format!("{category} · {}", section.component),
            None => section.component.clone(),
        };
        egui::CollapsingHeader::new(title)
            .id_salt(section.component.as_str())
            .default_open(true)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui.small_button("Reset component").clicked() {
                        let result = model.reset_component(registry, world_ref, &section.component);
                        push_result(&mut pending, log, result);
                    }
                    if ui.small_button("Remove").clicked() {
                        match component_remove(registry, world_ref, entities, &section.component) {
                            Ok(outcome) => {
                                for warning in &outcome.warnings {
                                    log.warn(warning);
                                }
                                pending.extend(outcome.commands);
                            }
                            Err(error) => log.warn(format!("Remove: {error}")),
                        }
                    }
                    if entities.len() > 1
                        && ui
                            .small_button("Copy from primary")
                            .on_hover_text("Copy this component's values from the primary entity")
                            .clicked()
                    {
                        let primary = entities[0];
                        let targets = &entities[1..];
                        match component_copy_values(
                            registry,
                            world_ref,
                            primary,
                            targets,
                            &section.component,
                        ) {
                            Ok(commands) => pending.extend(commands),
                            Err(error) => log.warn(format!("Copy: {error}")),
                        }
                    }
                });
                for row in &section.rows {
                    let first = first_value(&model, registry, world_ref, row);
                    let action = draw_row(ui, row, first);
                    let result = match action {
                        RowAction::None => continue,
                        RowAction::Set(value) => {
                            model.edit(registry, world_ref, &row.component, row.field, value)
                        }
                        RowAction::AssignPath(path) => model.assign_asset_path(
                            registry,
                            world_ref,
                            &row.component,
                            row.field,
                            &path,
                        ),
                        RowAction::Reset => {
                            model.reset_field(registry, world_ref, &row.component, row.field)
                        }
                    };
                    push_result(&mut pending, log, result);
                }
            });
    }

    material_overrides_section(
        ui,
        registry,
        world_ref,
        entities,
        &model,
        state,
        log,
        &mut pending,
    );

    ui.separator();
    let mut add_request: Option<&'static str> = None;
    ui.menu_button("➕ Add Component", |ui| {
        ui.text_edit_singleline(&mut state.add_filter);
        for addable in
            ComponentCatalog::addable(registry, world_ref, entities, &state.add_filter, false)
        {
            let label = match addable.category {
                Some(category) => format!("{} ({category})", addable.type_name),
                None => addable.type_name.to_string(),
            };
            let button = if let Some(tip) = addable.tooltip {
                ui.button(label).on_hover_text(tip)
            } else {
                ui.button(label)
            };
            if button.clicked() {
                add_request = Some(addable.type_name);
                ui.close();
            }
        }
    });
    if let Some((component, answer)) = state.pending_add.take() {
        match component_add(registry, world_ref, entities, component, Some(answer)) {
            Ok(ComponentAddResult::Ready {
                commands,
                notes,
                warnings,
            }) => {
                for line in &warnings {
                    log.warn(line);
                }
                for note in &notes {
                    log.info(note);
                }
                pending.extend(commands);
            }
            Ok(ComponentAddResult::NeedsPrompt(_)) | Ok(ComponentAddResult::Cancelled) => {}
            Err(error) => log.warn(format!("Add Component: {error}")),
        }
    } else if let Some(component) = add_request {
        match component_add(registry, world_ref, entities, component, None) {
            Ok(ComponentAddResult::Ready {
                commands,
                notes,
                warnings,
            }) => {
                for line in &warnings {
                    log.warn(line);
                }
                for note in &notes {
                    log.info(note);
                }
                pending.extend(commands);
            }
            Ok(ComponentAddResult::NeedsPrompt(warning)) => {
                log.warn(&warning.message);
                ui.horizontal(|ui| {
                    if ui.button("Continue").clicked() {
                        state.pending_add = Some((component, DependencyPromptAnswer::Continue));
                    }
                    if ui.button("Cancel").clicked() {
                        state.pending_add = Some((component, DependencyPromptAnswer::Cancel));
                    }
                });
            }
            Ok(ComponentAddResult::Cancelled) => {}
            Err(error) => log.warn(format!("Add Component: {error}")),
        }
    }
    pending
}

/// Entity line and the GAS summary of the primary entity.
fn header(ui: &mut Ui, entities: &[Entity], world: &World) {
    let primary = entities[0];
    if entities.len() == 1 {
        ui.label(format!("📦 Entity: #{}", primary.id()));
    } else {
        ui.label(format!(
            "📦 {} selected, primary #{}",
            entities.len(),
            primary.id()
        ));
    }
    if let Some(attrs) = world.get_component::<AttributeSet>(primary) {
        ui.label(format!(
            "GAS  HP {:.0}/{:.0}  STA {:.0}/{:.0}",
            attrs.health.current, attrs.health.max, attrs.stamina.current, attrs.stamina.max
        ));
    }
}

/// The value of a mixed row on the primary entity, for the "= first" button.
fn first_value(
    model: &InspectorModel,
    registry: &TypeRegistry,
    world: &World,
    row: &Row,
) -> Option<ReflectValue> {
    if !row.mixed {
        return None;
    }
    let primary = *model.entities.first()?;
    registry
        .read_component(world, primary, &row.component)?
        .field(row.field)
        .cloned()
}

/// One row: label, value widget, modified marker and reset button.
fn draw_row(ui: &mut Ui, row: &Row, first: Option<ReflectValue>) -> RowAction {
    let mut action = RowAction::None;
    ui.horizontal(|ui| {
        let title = if row.modified_from_default {
            format!("● {}", row.label)
        } else {
            row.label.clone()
        };
        match row.tooltip {
            Some(tooltip) => ui.label(title).on_hover_text(tooltip),
            None => ui.label(title),
        };
        match &row.value {
            RowValue::Single(value) if value.as_handle_path().is_some() => {
                let path = ui
                    .add_enabled_ui(!row.read_only, |ui| widgets::asset_widget(ui, row, value))
                    .inner;
                if let Some(path) = path {
                    action = RowAction::AssignPath(path);
                }
            }
            RowValue::Single(value) => {
                let edited = ui
                    .add_enabled_ui(!row.read_only, |ui| widgets::value_widget(ui, row, value))
                    .inner;
                if let Some(value) = edited {
                    action = RowAction::Set(value);
                }
            }
            RowValue::Mixed => {
                ui.label("—");
                if let Some(value) = first.filter(|_| !row.read_only)
                    && ui.small_button("= first").clicked()
                {
                    action = RowAction::Set(value);
                }
            }
        }
        if !row.read_only
            && ui
                .small_button("↺")
                .on_hover_text("Reset to default")
                .clicked()
        {
            action = RowAction::Reset;
        }
    });
    action
}

/// Adds the result of an edit to the frame's commands, or logs why it failed.
fn push_result(
    pending: &mut Vec<UndoCommand>,
    log: &EditorLog,
    result: Result<Vec<UndoCommand>, FieldError>,
) {
    match result {
        Ok(commands) => pending.extend(commands),
        Err(error) => log.warn(format!("Inspector: {error}")),
    }
}

/// Applies the commands and records them as one undo step.
/// Per-entity material parameter overrides (F5-03) for the primary entity.
///
/// Shown when the primary entity carries a `MaterialHandle` or existing
/// overrides. Edits go through `InspectorModel::edit` on the component's
/// `values` field, so they undo/commit exactly like ordinary inspector rows
/// (and apply to the whole selection, like row edits do).
#[allow(clippy::too_many_arguments)]
fn material_overrides_section(
    ui: &mut Ui,
    registry: &TypeRegistry,
    world_ref: &World,
    entities: &[Entity],
    model: &InspectorModel,
    state: &mut PanelState,
    log: &EditorLog,
    pending: &mut Vec<UndoCommand>,
) {
    let primary = entities[0];
    let current = world_ref
        .get_component::<MaterialParamOverrides>(primary)
        .cloned();
    let has_material = world_ref.get_component::<MaterialHandle>(primary).is_some();
    if current.is_none() && !has_material {
        return;
    }
    egui::CollapsingHeader::new("Material param overrides")
        .default_open(false)
        .show(ui, |ui| {
            let Some(mut edited) = current.clone() else {
                ui.label("No overrides yet — add MaterialParamOverrides via Add Component.");
                return;
            };
            let mut changed = false;
            let mut remove_idx: Option<usize> = None;
            for (i, ov) in edited.values.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(&ov.name);
                    for (axis, channel) in ['x', 'y', 'z', 'w'].iter().zip(ov.value.iter_mut()) {
                        let response = ui.add(
                            egui::DragValue::new(channel)
                                .speed(0.05)
                                .prefix(format!("{axis} ")),
                        );
                        if response.changed() {
                            changed = true;
                        }
                    }
                    if ui.small_button("✕").clicked() {
                        remove_idx = Some(i);
                    }
                });
            }
            if let Some(i) = remove_idx {
                edited.values.remove(i);
                changed = true;
            }
            ui.horizontal(|ui| {
                ui.label("Param name:");
                ui.text_edit_singleline(&mut state.override_name);
                if ui.button("Add override").clicked() {
                    let name = state.override_name.trim().to_owned();
                    if !name.is_empty() && edited.get(&name).is_none() {
                        edited.values.push(MaterialParamOverride {
                            name,
                            value: [0.0, 0.0, 0.0, 1.0],
                        });
                        state.override_name.clear();
                        changed = true;
                    }
                }
            });
            if changed {
                let value = edited
                    .to_value()
                    .field("values")
                    .cloned()
                    .unwrap_or(ReflectValue::Null);
                match model.edit(
                    registry,
                    world_ref,
                    "MaterialParamOverrides",
                    "values",
                    value,
                ) {
                    Ok(commands) => pending.extend(commands),
                    Err(error) => log.warn(format!("Material overrides: {error}")),
                }
            }
        });
}

fn commit(
    registry: &TypeRegistry,
    world: &mut World,
    undo: &mut UndoStack,
    commands: Vec<UndoCommand>,
) {
    let _ = record_component_transaction(undo, registry, world, "Inspector", commands);
}

/// Replace a missing saved mesh only on the inspected entity. Nothing is
/// written to disk; the ordinary scene save persists the new GUID/path.
fn rebind_missing_mesh(
    registry: &TypeRegistry, world: &mut World, undo: &mut UndoStack, entity: Entity,
    assets: &redox_asset::AssetRegistry, asset: redox_asset::AssetGuid,
) -> Result<(),String> {
    use redox_reflect::Reflect;
    use redox_scene::AssetRefs;
    let before = world.get_component::<AssetRefs>(entity).ok_or("No stored asset references")?.clone();
    let old = before.get("MeshHandle").ok_or("No stored mesh reference")?;
    if mesh_reference_exists(assets,old) {
        return Err("The inspected mesh reference is not missing".into());
    }
    let path = assets.path_of(asset).ok_or("Selected mesh is no longer registered")?;
    if !std::path::Path::new(path).extension().and_then(|ext| ext.to_str()).is_some_and(|ext|
        ext.eq_ignore_ascii_case("gltf") || ext.eq_ignore_ascii_case("glb"))
    {
        return Err("Select a registered glTF or GLB mesh in Assets".into());
    }
    let full = assets.root().join(path);
    let canonical_root = assets.root().canonicalize().map_err(|error| error.to_string())?;
    if !full.canonicalize().map_err(|error| error.to_string())?.starts_with(canonical_root)
        || assets.read_meta(path).map_err(|error| error.to_string())?.guid != asset
    {
        return Err("The selected mesh was replaced or is not inside this project's assets folder".into());
    }
    let model = redox_asset::load_scene_from_path(&full).map_err(|error| error.to_string())?;
    if model.static_draws.as_ref().map_or_else(
        || model.first_node_primitives().is_empty(), |occs| occs.is_empty())
    {
        return Err("The selected mesh has no renderable part in its active scene".into());
    }
    let mut after = before.clone();
    after.set("MeshHandle",Some(asset.to_string()),Some(path.to_owned()));
    let guid = redox_editor_core::guid::GuidResolver::ensure(world,entity);
    let cmd = UndoCommand::SetComponent {
        guid, type_name:AssetRefs::type_name().into(),
        before:Some(before.to_value()),after:Some(after.to_value()),
    };
    cmd.apply(world,registry).map_err(|error| error.to_string())?;
    undo.begin("Replace missing mesh");
    undo.push(cmd);
    undo.commit();
    Ok(())
}

fn mesh_reference_exists(assets: &redox_asset::AssetRegistry, reference: &redox_scene::AssetRef) -> bool {
    if let Some(guid) = reference.guid.as_deref() {
        // Do not accept an unrelated namesake at the stale path hint.
        return guid.parse().ok().and_then(|guid| assets.path_of(guid))
            .is_some_and(|path| assets.root().join(path).is_file()
                && assets.read_meta(path).is_ok_and(|meta| meta.guid.to_string()==guid));
    }
    reference.path.as_deref().is_some_and(|path| assets.root().join(path).is_file())
}

/// Show an explicit, single-selection repair for missing mesh assets.
pub fn show_missing_mesh(
    ui: &mut Ui, registry: &TypeRegistry, world: &mut World, undo: &mut UndoStack,
    entity: Entity, assets: &redox_asset::AssetRegistry, replacement: Option<redox_asset::AssetGuid>,
) -> Option<egui::Response> {
    let reference = world.get_component::<redox_scene::AssetRefs>(entity)?.get("MeshHandle")?;
    if mesh_reference_exists(assets,reference) {
        return None;
    }
    ui.separator();
    ui.strong("Missing mesh");
    if let Some(path) = &reference.path { ui.label(path); }
    ui.weak("Select a replacement glTF or GLB in Assets. Only this object's mesh changes.");
    let chosen = replacement.and_then(|guid| assets.path_of(guid).map(|path| (guid,path)));
    let enabled = chosen.is_some_and(|(_,path)| std::path::Path::new(path).extension().and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("gltf") || ext.eq_ignore_ascii_case("glb")));
    if let Some((_,path)) = chosen { ui.label(format!("Replacement: {path}")); }
    let response = ui.add_enabled(enabled,egui::Button::new("Replace missing mesh"));
    let error_id = ui.make_persistent_id(("missing-mesh-error",entity.id(),entity.generation(),replacement));
    if response.clicked() && let Some((guid,_)) = chosen {
        let result = rebind_missing_mesh(registry,world,undo,entity,assets,guid);
        ui.data_mut(|data| {
            if let Err(error) = result { data.insert_temp(error_id,error); }
            else { data.remove::<String>(error_id); }
        });
    }
    if let Some(error) = ui.data(|data| data.get_temp::<String>(error_id)) {
        ui.colored_label(Color32::LIGHT_RED,error);
    }
    Some(response)
}

#[cfg(test)]
mod missing_mesh_tests {
    use super::*;
    use redox_editor_core::guid::GuidResolver;
    use redox_editor_scene::SceneDocument;
    use redox_scene::AssetRefs;

    #[test]
    fn rebind_from_inspector_repairs_only_one_saved_mesh_reference() {
        let root = std::env::temp_dir().join(format!("redox-missing-mesh-{}",std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let data = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../redox_asset/tests/data/gltf_node_instances.gltf");
        let bytes = std::fs::read(data).unwrap();
        std::fs::write(root.join("old.gltf"),&bytes).unwrap();
        let replacement_bytes = String::from_utf8(bytes.clone()).unwrap()
            .replacen(r#""scene":0"#,r#""scene":1"#,1).into_bytes();
        assert_ne!(replacement_bytes,bytes);
        std::fs::write(root.join("replacement.gltf"),&replacement_bytes).unwrap();
        std::fs::write(root.join("broken.gltf"),b"{").unwrap();
        let (assets,_) = redox_asset::AssetRegistry::scan(&root).unwrap();
        let old = assets.guid_of("old.gltf").unwrap().to_string();
        let mut registry = TypeRegistry::new();
        redox_editor_scene::register_scene_components(&mut registry);
        let mut source = World::new();
        let refs = |guid: &str,path: &str| {
            let mut r = AssetRefs::default();
            r.set("MeshHandle",Some(guid.into()),Some(path.into()));
            r
        };
        let mut actors = Vec::new();
        for _ in 0..2 {
            let entity = source.spawn();
            source.add_component(entity,redox_render::MeshHandle::default());
            source.add_component(entity,refs(&old,"old.gltf"));
            actors.push(GuidResolver::ensure(&mut source,entity));
        }
        let scene = root.join("original.scene.ron");
        SceneDocument::new("Original").save_as(&scene,&registry,&mut source).unwrap();
        let saved = std::fs::read(&scene).unwrap();
        std::fs::remove_file(root.join("old.gltf.meta")).unwrap();
        let (assets,_) = redox_asset::AssetRegistry::scan(&root).unwrap();
        assert_ne!(assets.guid_of("old.gltf").unwrap().to_string(),old);
        let replacement = assets.guid_of("replacement.gltf").unwrap();
        let mut world = World::new();
        crate::file_menu::open_project_level(&scene,&registry,&mut world,&root).unwrap();
        let actor = GuidResolver::resolve(&world,actors[0]).unwrap();
        let peer = GuidResolver::resolve(&world,actors[1]).unwrap();
        let check = |world: &World,entity,guid: &str,path: &str| {
            assert_eq!(world.get_component::<AssetRefs>(entity),Some(&refs(guid,path)));
        };
        check(&world,actor,&old,"old.gltf");
        check(&world,peer,&old,"old.gltf");
        let mut undo = UndoStack::default();
        assert!(rebind_missing_mesh(&registry,&mut world,&mut undo,actor,&assets,assets.guid_of("broken.gltf").unwrap()).is_err());
        assert!(undo.entries().is_empty());
        check(&world,actor,&old,"old.gltf");

        let ctx = egui::Context::default();
        let render = |world: &mut World,undo: &mut UndoStack,events| {
            let mut rect = egui::Rect::ZERO;
            let mut out = ctx.run_ui(egui::RawInput {events,..Default::default()},|ui| {
                rect = show_missing_mesh(ui,&registry,world,undo,actor,&assets,Some(replacement))
                    .map_or(egui::Rect::ZERO,|response| response.rect);
            });
            out.textures_delta.clear();
            rect
        };
        let button = render(&mut world,&mut undo,vec![]);
        assert!(button.width()>0.0,"stale path namesake must not hide the missing mesh control");
        for pressed in [true,false] {
            let pos = button.center();
            render(&mut world,&mut undo,vec![egui::Event::PointerMoved(pos),egui::Event::PointerButton {
                pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE,
            }]);
        }
        assert_eq!(undo.entries().len(),1);
        assert!(render(&mut world,&mut undo,vec![]).width()==0.0);
        let chosen = replacement.to_string();
        check(&world,actor,&chosen,"replacement.gltf");
        check(&world,peer,&old,"old.gltf");
        assert_eq!(std::fs::read(&scene).unwrap(),saved);
        assert!(undo.undo(&mut world,&registry));
        check(&world,actor,&old,"old.gltf");
        assert!(undo.redo(&mut world,&registry));
        check(&world,actor,&chosen,"replacement.gltf");
        let repaired = root.join("repaired.scene.ron");
        SceneDocument::new("Repaired").save_as(&repaired,&registry,&mut world).unwrap();
        let mut reopened = World::new();
        crate::file_menu::open_project_level(&repaired,&registry,&mut reopened,&root).unwrap();
        check(&reopened,GuidResolver::resolve(&reopened,actors[0]).unwrap(),&chosen,"replacement.gltf");
        check(&reopened,GuidResolver::resolve(&reopened,actors[1]).unwrap(),&old,"old.gltf");
        assert_eq!(std::fs::read(&scene).unwrap(),saved);
        assert_eq!(std::fs::read(root.join("old.gltf")).unwrap(),bytes);
        assert_eq!(std::fs::read(root.join("replacement.gltf")).unwrap(),replacement_bytes);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
