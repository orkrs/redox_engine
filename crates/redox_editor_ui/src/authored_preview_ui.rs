//! Shared time controls for authored property previews that can follow Translation.
use redox_ecs::{Entity, World};
use redox_editor_core::translation_track::{TranslationXPreview, TranslationXTrack};

pub(crate) fn active_translation_time(world: &World, entity: Entity) -> Option<f32> {
    world
        .get_component::<TranslationXTrack>(entity)
        .zip(world.get_component::<TranslationXPreview>(entity))
        .map(|(track, preview)| preview.sampled_time(track.duration()))
}

pub(crate) struct TimeControls {
    pub follow: egui::Rect,
    pub scrub: Option<egui::Rect>,
    pub time: f32,
}

pub(crate) fn show_time(
    ui: &mut egui::Ui,
    property: &str,
    duration: f32,
    follow: &mut bool,
    manual: &mut f32,
    authored: Option<f32>,
    sampled: impl FnOnce(f32, bool, Option<f32>) -> f32,
) -> TimeControls {
    let follow_rect = ui.checkbox(follow, "Follow authored Translation time").rect;
    let mut time = sampled(*manual, *follow, authored);
    let mut scrub = None;
    if *follow {
        let source = if authored.is_some() {
            "Translation time, clamped"
        } else {
            "manual, no active Translation preview"
        };
        ui.label(format!("{property} preview: {time:.3} s ({source})"));
    } else {
        ui.horizontal(|ui| {
            ui.label("Scrub (s)");
            ui.add(egui::Slider::new(&mut time, 0.0..=duration).show_value(false));
            scrub = Some(
                ui.add(
                    egui::DragValue::new(&mut time)
                        .range(0.0..=duration)
                        .fixed_decimals(3),
                )
                .rect,
            );
        });
        *manual = time;
    }
    TimeControls {
        follow: follow_rect,
        scrub,
        time,
    }
}
