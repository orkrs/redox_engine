//! Inspector for the authored local Y rotation offset.
use redox_ecs::{Entity, World};
use redox_editor_core::{
    GuidResolver, UndoCommand, UndoStack,
    local_yaw_track::{LocalYawPreview, LocalYawTrack},
    markers::Locked,
};
use redox_math::Transform;
use redox_reflect::Reflect;

fn commit(
    world: &mut World,
    entity: Entity,
    undo: &mut UndoStack,
    before: Option<&LocalYawTrack>,
    after: LocalYawTrack,
    label: &str,
) {
    if before == Some(&after) {
        return;
    }
    let guid = GuidResolver::ensure(world, entity);
    let command = UndoCommand::SetComponent {
        guid,
        type_name: LocalYawTrack::type_name().into(),
        before: before.map(Reflect::to_value),
        after: Some(after.to_value()),
    };
    world.add_component(entity, after);
    undo.begin(label);
    undo.push(command);
    undo.commit();
}

/// Real local Y Inspector controls, exposed to input integration tests.
#[allow(missing_docs)]
#[derive(Default)]
pub struct YawTrackWidgets {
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
    pub degrees: Option<egui::Rect>,
    pub apply: Option<egui::Rect>,
    pub delete: Option<egui::Rect>,
}

#[derive(Clone, Copy, Default)]
struct Draft {
    selected: Option<(f32, f32)>,
    time: f32,
    degrees: f32,
    duration_for: f32,
    duration: f32,
    error: Option<&'static str>,
}

/// Draws independent local Y offset authoring and session-only scrub controls.
pub fn show(
    ui: &mut egui::Ui,
    world: &mut World,
    entity: Entity,
    undo: &mut UndoStack,
) -> YawTrackWidgets {
    let mut widgets = YawTrackWidgets::default();
    if world.get_component::<Transform>(entity).is_none() {
        return widgets;
    }
    let editable = world.get_component::<Locked>(entity).is_none();
    ui.push_id(("authored-local-y-offset", entity.id(), entity.generation()), |ui| {
        ui.separator();
        ui.strong("Authored animation · Local Y rotation offset");
        let draft_id = ui.id().with("yaw-draft");
        let Some(mut track) = world.get_component::<LocalYawTrack>(entity).cloned() else {
            let create = ui.add_enabled(editable, egui::Button::new("Create local Y offset track"));
            widgets.create = Some(create.rect);
            if create.clicked() {
                ui.ctx().data_mut(|data| data.remove::<Draft>(draft_id));
                commit(world, entity, undo, None, LocalYawTrack::default(), "Create local Y offset track");
            }
            return;
        };
        let mut draft = ui.ctx().data(|data| data.get_temp::<Draft>(draft_id)).unwrap_or_default();
        if draft.duration_for != track.duration() {
            draft.duration_for = track.duration();
            draft.duration = track.duration();
        }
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
                        commit(world, entity, undo, Some(&track), next.clone(), "Set local Y offset duration");
                        track = next;
                        draft.duration_for = track.duration();
                        draft.error = None;
                    } else {
                        draft.error = Some("Duration must be between 0.001 and 3600 s and include every key.");
                    }
                }
            });
        });
        let previous = world.get_component::<LocalYawPreview>(entity).copied();
        let mut enabled = previous.is_some();
        let toggle = ui.checkbox(&mut enabled, "Preview local Y offset in viewport");
        widgets.preview = Some(toggle.rect);
        let mut time = 0.0;
        if enabled {
            let mut state = previous.unwrap_or_default();
            let authored_time = crate::authored_preview_ui::active_translation_time(world, entity);
            let controls = crate::authored_preview_ui::show_time(
                ui, "Local Y", track.duration(), &mut state.follow_translation, &mut state.time,
                authored_time, |manual, follows, source| {
                    LocalYawPreview { time: manual, follow_translation: follows }
                        .sampled_time(track.duration(), source)
                },
            );
            widgets.follow_translation = Some(controls.follow);
            widgets.scrub = controls.scrub;
            time = controls.time;
            widgets.sampled_time = Some(time);
            if previous.is_none_or(|old| old.time != state.time
                || old.follow_translation != state.follow_translation) {
                world.add_component(entity, state);
            }
        } else if previous.is_some() {
            world.remove_component::<LocalYawPreview>(entity);
        }
        ui.add_enabled_ui(editable, |ui| {
            let add = ui.button("New local Y key at cursor");
            widgets.add = Some(add.rect);
            if add.clicked() {
                draft.selected = None;
                draft.time = time;
                draft.degrees = track.sample_degrees(time).unwrap_or(0.0);
                draft.error = None;
            }
            egui::ScrollArea::vertical().id_salt("yaw-keys").max_height(100.0).show(ui, |ui| {
                for &key @ (time, degrees) in track.keys() {
                    let row = ui.selectable_label(draft.selected == Some(key), format!("{time:.3} s · {degrees:.3}°"));
                    widgets.rows.push(row.rect);
                    if row.clicked() {
                        draft.selected = Some(key);
                        draft.time = time;
                        draft.degrees = degrees;
                        draft.error = None;
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("Key (s)");
                widgets.key_time = Some(ui.add(egui::DragValue::new(&mut draft.time)
                    .speed(0.01).fixed_decimals(3)).rect);
                ui.label("Offset (°)");
                widgets.degrees = Some(ui.add(egui::DragValue::new(&mut draft.degrees)
                    .speed(1.0).fixed_decimals(3)).rect);
            });
            ui.horizontal(|ui| {
                let edit = ui.button(if draft.selected.is_some() { "Apply local Y edit" } else { "Insert local Y key" });
                widgets.apply = Some(edit.rect);
                if edit.clicked() {
                    let mut next = track.clone();
                    if next.set_key(draft.selected, draft.time, draft.degrees) {
                        commit(world, entity, undo, Some(&track), next.clone(), "Set local Y offset key");
                        track = next;
                        draft.selected = Some((draft.time, draft.degrees));
                        draft.error = None;
                    } else {
                        draft.error = Some("Use a free time inside the track and an angle from −36,000° to +36,000°.");
                    }
                }
                if let Some(key) = draft.selected {
                    let delete = ui.button("Delete local Y key");
                    widgets.delete = Some(delete.rect);
                    if delete.clicked() {
                        let mut next = track.clone();
                        if next.remove_key(key) {
                            commit(world, entity, undo, Some(&track), next, "Delete local Y offset key");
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
        ui.ctx().data_mut(|data| data.insert_temp(draft_id, draft));
    });
    widgets
}
