//! Inspector for editing and auditioning the independent Scale X property.
use redox_ecs::{Entity, World};
use redox_editor_core::{
    GuidResolver, UndoCommand, UndoStack,
    markers::Locked,
    scale_track::{ScaleXPreview, ScaleXTrack},
};
use redox_math::Transform;
use redox_reflect::Reflect;

fn commit(
    world: &mut World,
    entity: Entity,
    undo: &mut UndoStack,
    before: Option<&ScaleXTrack>,
    after: ScaleXTrack,
    label: &str,
) {
    if before == Some(&after) {
        return;
    }
    let guid = GuidResolver::ensure(world, entity);
    let command = UndoCommand::SetComponent {
        guid,
        type_name: ScaleXTrack::type_name().into(),
        before: before.map(Reflect::to_value),
        after: Some(after.to_value()),
    };
    world.add_component(entity, after);
    undo.begin(label);
    undo.push(command);
    undo.commit();
}

/// Editable geometry of the real Scale X Inspector, exposed for input integration tests.
#[allow(missing_docs)]
#[derive(Default)]
pub struct ScaleTrackWidgets {
    pub create: Option<egui::Rect>,
    pub preview: Option<egui::Rect>,
    pub scrub: Option<egui::Rect>,
    pub follow_translation: Option<egui::Rect>,
    pub sampled_time: Option<f32>,
    pub duration: Option<egui::Rect>,
    pub set_duration: Option<egui::Rect>,
    pub add: Option<egui::Rect>,
    pub rows: Vec<egui::Rect>,
    pub key_time: Option<egui::Rect>,
    pub value: Option<egui::Rect>,
    pub apply: Option<egui::Rect>,
    pub delete: Option<egui::Rect>,
}

#[derive(Clone, Copy)]
struct Draft {
    selected: Option<(f32, f32)>,
    time: f32,
    value: f32,
    duration_for: f32,
    duration: f32,
    error: Option<&'static str>,
}

/// Draws the normal single-entity Inspector controls for Scale X.
pub fn show(
    ui: &mut egui::Ui,
    world: &mut World,
    entity: Entity,
    undo: &mut UndoStack,
) -> ScaleTrackWidgets {
    let mut widgets = ScaleTrackWidgets::default();
    let Some(base) = world.get_component::<Transform>(entity).map(|t| t.scale.x) else {
        return widgets;
    };
    let editable = world.get_component::<Locked>(entity).is_none();
    ui.push_id(("authored-scale-x", entity.id(), entity.generation()), |ui| {
        ui.separator();
        ui.strong("Authored animation · Scale X");
        let Some(mut track) = world.get_component::<ScaleXTrack>(entity).cloned() else {
            let create = ui.add_enabled(editable, egui::Button::new("Create Scale X track"));
            widgets.create = Some(create.rect);
            if create.clicked() {
                ui.ctx().data_mut(|data| data.remove::<Draft>(ui.id().with("draft")));
                commit(world, entity, undo, None, ScaleXTrack::default(), "Create Scale X track");
            }
            return;
        };

        let preview = world.get_component::<ScaleXPreview>(entity).copied();
        let mut enabled = preview.is_some();
        let toggle = ui.checkbox(&mut enabled, "Preview Scale X in viewport");
        widgets.preview = Some(toggle.rect);
        let mut cursor = 0.0;
        if enabled {
            let mut state = preview.unwrap_or_default();
            let previous = state;
            let authored_time = crate::authored_preview_ui::active_translation_time(world, entity);
            let controls = crate::authored_preview_ui::show_time(
                ui, "Scale", track.duration(), &mut state.follow_translation, &mut state.time,
                authored_time, |manual, follows, source| {
                    ScaleXPreview { time: manual, follow_translation: follows }
                        .sampled_time(track.duration(), source)
                },
            );
            widgets.follow_translation = Some(controls.follow);
            widgets.scrub = controls.scrub;
            cursor = controls.time;
            widgets.sampled_time = Some(cursor);
            if preview.is_none() || previous.time != state.time
                || previous.follow_translation != state.follow_translation {
                world.add_component(entity, state);
            }
        } else if preview.is_some() {
            world.remove_component::<ScaleXPreview>(entity);
        }
        let id = ui.id().with("draft");
        let mut draft = ui.ctx().data(|data| data.get_temp::<Draft>(id)).unwrap_or(Draft {
            selected: None,
            time: 0.0,
            value: base.clamp(0.001, 10000.0),
            duration_for: track.duration(),
            duration: track.duration(),
            error: None,
        });
        if draft.duration_for != track.duration() {
            draft.duration_for = track.duration();
            draft.duration = track.duration();
        }
        // Never reinterpret a draft's prior index after undo or a different selection.
        if draft.selected.is_some_and(|key| !track.keys().contains(&key)) {
            draft.selected = None;
        }
        ui.add_enabled_ui(editable, |ui| {
            ui.horizontal(|ui| {
                ui.label("Duration (s)");
                widgets.duration = Some(ui.add(egui::DragValue::new(&mut draft.duration)
                    .speed(0.01).fixed_decimals(3)).rect);
                let set = ui.button("Set duration");
                widgets.set_duration = Some(set.rect);
                if set.clicked() {
                    let mut next = track.clone();
                    if next.set_duration(draft.duration) {
                        commit(world, entity, undo, Some(&track), next.clone(), "Set Scale X duration");
                        track = next;
                        draft.duration_for = track.duration();
                        draft.error = None;
                    } else {
                        draft.error = Some("Keep duration between 0.001 and 3600 s and after the last key.");
                    }
                }
            });
            let add = ui.button("New Scale X key at cursor");
            widgets.add = Some(add.rect);
            if add.clicked() {
                draft.selected = None;
                draft.time = cursor.min(track.duration());
                draft.value = track.sample(draft.time).unwrap_or(base.clamp(0.001, 10000.0));
                draft.error = None;
            }
            egui::ScrollArea::vertical().id_salt("scale-x-keys").max_height(100.0).show(ui, |ui| {
                for &key @ (time, value) in track.keys() {
                    let row = ui.selectable_label(draft.selected == Some(key), format!("{time:.3} s · {value:.3}×"));
                    widgets.rows.push(row.rect);
                    if row.clicked() {
                        draft.selected = Some(key);
                        draft.time = time;
                        draft.value = value;
                        draft.error = None;
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("Key (s)");
                widgets.key_time = Some(ui.add(egui::DragValue::new(&mut draft.time)
                    .speed(0.01).fixed_decimals(3)).rect);
                ui.label("Scale X");
                widgets.value = Some(ui.add(egui::DragValue::new(&mut draft.value)
                    .speed(0.05).fixed_decimals(3)).rect);
            });
            ui.horizontal(|ui| {
                let edit = ui.button(if draft.selected.is_some() { "Apply Scale X edit" } else { "Insert Scale X key" });
                widgets.apply = Some(edit.rect);
                if edit.clicked() {
                    let mut next = track.clone();
                    if next.set_key(draft.selected, draft.time, draft.value) {
                        commit(world, entity, undo, Some(&track), next.clone(), "Set Scale X key");
                        track = next;
                        draft.selected = Some((draft.time, draft.value));
                        draft.error = None;
                    } else {
                        draft.error = Some("Scale X must be positive (0.001–10,000), with a free time inside the track.");
                    }
                }
                if let Some(key) = draft.selected {
                    let delete = ui.button("Delete Scale X key");
                    widgets.delete = Some(delete.rect);
                    if delete.clicked() {
                        let mut next = track.clone();
                        if next.remove_key(key) {
                            commit(world, entity, undo, Some(&track), next, "Delete Scale X key");
                            draft.selected = None;
                            draft.error = None;
                        }
                    }
                }
            });
        });
        if let Some(error) = draft.error {
            ui.label(error);
        }
        ui.ctx().data_mut(|data| data.insert_temp(id, draft));
    });
    widgets
}
