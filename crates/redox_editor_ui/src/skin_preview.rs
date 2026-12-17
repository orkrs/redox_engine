//! Inspector transport for auditioning imported rig clips without modifying glTF.
use redox_editor_core::{
    UndoCommand, UndoStack, guid::GuidResolver, markers::SceneAnimationPreview,
    preview_transport::SkinPreviewTransport,
};
use redox_ecs::{Entity, World};
use redox_reflect::Reflect;

/// Clip labels and durations discovered from a placed glTF rig.
#[derive(Clone, Debug)]
pub struct SkinPreviewClips(pub Vec<(String, f32)>);

impl SkinPreviewClips {
    fn duration(&self, clip: &str) -> f32 {
        self.0.iter().find(|(name, _)| name == clip)
            .map_or(0.0, |(_, duration)| *duration)
    }
}

/// Advances active auditions, independently for each entity. Used before the
/// viewport builds its frame; it does not author a pose or add an undo entry.
pub fn advance_previews(world: &mut World, delta: f32) {
    let states: Vec<_> = world.query::<(Entity, &SceneAnimationPreview, &SkinPreviewClips, &SkinPreviewTransport)>()
        .iter(world)
        .filter(|(_, _, _, transport)| transport.playing)
        .map(|(entity, saved, clips, _)| (entity, saved.clone(), clips.duration(&saved.clip)))
        .collect();
    for (entity, saved, duration) in states {
        if let Some(transport) = world.get_component_mut::<SkinPreviewTransport>(entity) {
            transport.advance(&saved, duration, delta);
        }
    }
}

/// Responses to the real Inspector controls, useful for input integration tests.
pub struct PreviewWidgets {
    pub transport: egui::Response,
    pub looping: egui::Response,
    pub timeline: egui::Response,
    pub clips: egui::Response,
    pub clip_rows: Vec<(String, egui::Rect)>,
}

fn author_pose(
    world: &mut World,
    entity: Entity,
    undo: &mut UndoStack,
    before: SceneAnimationPreview,
    after: SceneAnimationPreview,
    label: &str,
) {
    if before == after {
        return;
    }
    let guid = GuidResolver::ensure(world, entity);
    let command = UndoCommand::SetComponent {
        guid, type_name: SceneAnimationPreview::type_name().into(),
        before: Some(before.to_value()), after: Some(after.to_value()),
    };
    world.add_component(entity, after);
    undo.begin(label);
    undo.push(command);
    undo.commit();
}

/// Draws the real Inspector controls. Play/Pause/Loop only change the session.
/// Choosing a clip authors a scene edit; dragging auditions the pose and
/// authors one edit on release rather than writing one edit per frame.
pub fn show(
    ui: &mut egui::Ui, world: &mut World, entity: Entity, undo: &mut UndoStack,
) -> Option<PreviewWidgets> {
    ui.push_id(("skin-preview", entity.id(), entity.generation()), |ui| {
        show_entity(ui, world, entity, undo)
    }).inner
}

fn show_entity(
    ui: &mut egui::Ui, world: &mut World, entity: Entity, undo: &mut UndoStack,
) -> Option<PreviewWidgets> {
    let catalog = world.get_component::<SkinPreviewClips>(entity)?.clone();
    let mut saved = world.get_component::<SceneAnimationPreview>(entity)?.clone();
    let mut transport = world.get_component::<SkinPreviewTransport>(entity)
        .cloned().unwrap_or_else(|| SkinPreviewTransport::new(&saved));
    transport.synchronize(&saved);

    ui.separator();
    ui.strong("Imported animation preview");
    let mut selected = None;
    let mut clip_rows = Vec::new();
    let clips = egui::ComboBox::from_id_salt(("imported_clip", entity.id()))
        .selected_text(&saved.clip)
        .show_ui(ui, |ui| {
            for (name, _) in &catalog.0 {
                let row = ui.selectable_label(saved.clip == *name, name);
                clip_rows.push((name.clone(), row.rect));
                if row.clicked() && saved.clip != *name {
                    selected = Some(name.clone());
                }
            }
        }).response;
    if let Some(clip) = selected {
        let next = SceneAnimationPreview { clip, time: 0.0 };
        author_pose(world, entity, undo, saved, next.clone(), "Choose preview clip");
        saved = next;
        transport.synchronize(&saved);
    }
    if let Some((_, duration)) = catalog.0.iter().find(|(name, _)| name == &saved.clip) {
        transport.reconcile_duration(*duration);
    } else {
        ui.weak("Saved clip is no longer in the source. Showing the bind pose; choose a current clip to update this scene.");
    }
    let duration = catalog.duration(&saved.clip);
    let (play, looping) = ui.horizontal(|ui| {
        let play = ui.add_enabled(
            duration > 0.0, egui::Button::new(if transport.playing { "Pause" } else { "Play" }),
        );
        if play.clicked() {
            transport.toggle(duration);
        }
        let looping = ui.checkbox(&mut transport.looping, "Loop");
        (play, looping)
    }).inner;
    let mut edit = transport.time.clamp(0.0, duration.max(0.0));
    let timeline = ui.add_enabled(
        duration > 0.0, egui::Slider::new(&mut edit, 0.0..=duration.max(0.0))
            .text("Preview time (s)")
            .fixed_decimals(3)
            .show_value(false),
    );
    if timeline.drag_started() || timeline.dragged() || timeline.changed() {
        transport.playing = false;
        transport.time = edit;
    }
    if timeline.drag_stopped() || (timeline.changed() && !timeline.is_pointer_button_down_on()) {
        let next = SceneAnimationPreview { clip: saved.clip.clone(), time: edit };
        author_pose(world, entity, undo, saved, next.clone(), "Set preview pose");
        transport.synchronize(&next);
    }
    if transport.playing {
        ui.ctx().request_repaint();
    }
    ui.small(format!("{:.3} / {:.3} s", transport.time, duration));
    ui.weak("Play and Loop are temporary. Scrubbing pauses and saves the pose on release.");
    world.add_component(entity, transport);
    Some(PreviewWidgets { transport: play, looping, timeline, clips, clip_rows })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn egui_scrubbing_updates_only_the_selected_preview() {
        let mut world = World::new();
        let selected = world.spawn();
        let unselected = world.spawn();
        for entity in [selected, unselected] {
            world.add_component(entity, SkinPreviewClips(vec![("Lift".to_string(), 1.0)]));
            world.add_component(entity, SceneAnimationPreview {
                clip: "Lift".to_string(), time: 0.0,
            });
        }
        let ctx = egui::Context::default();
        let mut undo = UndoStack::default();
        let mut rect = egui::Rect::ZERO;
        let mut frame = ctx.run_ui(Default::default(), |ui| {
            rect = show(ui, &mut world, selected, &mut undo).unwrap().timeline.rect;
        });
        frame.textures_delta.clear();
        let pos = egui::pos2(rect.left() + 70.0, rect.center().y);
        let mut press = egui::RawInput::default();
        press.events = vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE,
            },
        ];
        let mut frame = ctx.run_ui(press, |ui| {
            let _ = show(ui, &mut world, selected, &mut undo);
        });
        frame.textures_delta.clear();
        assert_eq!(world.get_component::<SceneAnimationPreview>(selected).unwrap().time, 0.0);
        let mut release = egui::RawInput::default();
        release.events.push(egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE,
        });
        let mut frame = ctx.run_ui(release, |ui| {
            let _ = show(ui, &mut world, selected, &mut undo);
        });
        frame.textures_delta.clear();
        let time = world.get_component::<SceneAnimationPreview>(selected).unwrap().time;
        assert!(time > 0.25 && time <= 1.0, "scrubbed time {time}");
        assert_eq!(world.get_component::<SceneAnimationPreview>(unselected).unwrap().time, 0.0);
        assert_eq!(undo.entries().len(), 1);
    }
}
