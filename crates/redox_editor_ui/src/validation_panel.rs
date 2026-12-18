//! egui Issues tab (EDT-B7 step 3).

use redox_editor_core::Selection;
use redox_editor_core::guid::GuidResolver;
use redox_editor_scene::validate::{IssueUserAction, Severity};

use crate::validation_model::{SeverityFilter, ValidationPanelAction, ValidationPanelModel};

/// Draws the Issues tab; returns host actions (selection changes, open paths).
pub struct ValidationPanel;

impl ValidationPanel {
    /// Shows the panel and may queue Select / Open / Fixed outcomes.
    pub fn show(
        ui: &mut egui::Ui,
        model: &mut ValidationPanelModel,
        selection: &mut Selection,
        world: &mut redox_ecs::World,
        registry: &redox_reflect::TypeRegistry,
        undo: &mut redox_editor_core::UndoStack,
    ) -> (Vec<ValidationPanelAction>, bool) {
        let mut actions = Vec::new();
        let mut refresh = false;
        ui.horizontal(|ui| {
            ui.label("Severity:");
            egui::ComboBox::from_id_salt("validation_severity_filter")
                .selected_text(filter_label(model.filter))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut model.filter, SeverityFilter::All, "All");
                    ui.selectable_value(&mut model.filter, SeverityFilter::WarnPlus, "Warn+");
                    ui.selectable_value(&mut model.filter, SeverityFilter::Errors, "Errors");
                });
            if ui.button("Re-validate").clicked() {
                refresh = true;
            }
        });
        ui.separator();
        if model.report.issues.is_empty() {
            ui.label("No issues.");
            return (actions, refresh);
        }
        let rows: Vec<_> = model.filtered_issues().into_iter().cloned().collect();
        egui::ScrollArea::vertical().show(ui, |ui| {
            for issue in &rows {
                let color = match issue.severity {
                    Severity::Error => egui::Color32::from_rgb(220, 100, 90),
                    Severity::Warning => egui::Color32::from_rgb(220, 180, 80),
                    Severity::Info => egui::Color32::from_rgb(140, 170, 200),
                };
                ui.horizontal(|ui| {
                    ui.colored_label(color, format!("{:?}", issue.severity));
                    ui.label(&issue.message);
                });
                ui.horizontal(|ui| {
                    if issue.select.is_some() || issue.entity.is_some() {
                        if ui.small_button("Select").clicked() {
                            if let Ok(act) = model.apply_action(
                                issue,
                                IssueUserAction::Select,
                                world,
                                registry,
                                undo,
                            ) {
                                if let ValidationPanelAction::Select(guid) = act {
                                    if let Some(entity) = GuidResolver::resolve(world, guid) {
                                        selection.set_primary(Some(entity));
                                    }
                                    actions.push(act);
                                }
                            }
                        }
                    }
                    if issue.open.is_some() || issue.asset_path.is_some() {
                        if ui.small_button("Open").clicked() {
                            if let Ok(act) = model.apply_action(
                                issue,
                                IssueUserAction::Open,
                                world,
                                registry,
                                undo,
                            ) {
                                actions.push(act);
                            }
                        }
                    }
                    if issue.fix.is_some() && ui.small_button("Fix").clicked() {
                        if let Ok(act) =
                            model.apply_action(issue, IssueUserAction::Fix, world, registry, undo)
                        {
                            refresh = true;
                            actions.push(act);
                        }
                    }
                });
                ui.separator();
            }
        });
        (actions, refresh)
    }
}

fn filter_label(filter: SeverityFilter) -> &'static str {
    match filter {
        SeverityFilter::All => "All",
        SeverityFilter::WarnPlus => "Warn+",
        SeverityFilter::Errors => "Errors",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2, epaint::Shape};
    use redox_editor_scene::{Level, register_scene_components};
    use redox_render::Camera;

    fn button(shape: &Shape) -> Option<Pos2> {
        match shape {
            Shape::Text(label) if label.galley.job.text == "Fix" => {
                Some(label.pos + label.galley.rect.center().to_vec2())
            }
            Shape::Vec(shapes) => shapes.iter().find_map(button),
            _ => None,
        }
    }

    #[test]
    fn stale_fix_camera_row_does_not_create_two_cameras_or_two_undo_steps() {
        let mut world = redox_ecs::World::new();
        let mut registry = redox_reflect::TypeRegistry::new();
        register_scene_components(&mut registry);
        let mut selection = Selection::default();
        let mut history = redox_editor_core::UndoStack::default();
        let level = Level::new_scene("No camera", &registry, &world);
        let mut model = ValidationPanelModel::default();
        model.validate_open_level(&world, &registry, &level, None, None, None);

        let ctx = egui::Context::default();
        let mut frame = |events| {
            let mut refresh = false;
            let mut out = ctx.run_ui(RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(700., 540.))),
                events, ..Default::default()
            }, |ui| {
                (_, refresh) = ValidationPanel::show(ui, &mut model, &mut selection, &mut world, &registry, &mut history);
            });
            out.textures_delta.clear();
            (out, refresh)
        };
        let _ = frame(vec![]);
        let pos = frame(vec![]).0.shapes.iter().find_map(|s| button(&s.shape)).unwrap();
        let mut click = || {
            let mut refresh = false;
            for pressed in [true, false] {
                (_, refresh) = frame(vec![Event::PointerMoved(pos),
                    Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
            }
            refresh
        };
        let first = click();
        let second = click(); // Simulate the still-stale report until host revalidation.
        drop(click);
        drop(frame);
        assert_eq!(world.query::<&Camera>().iter(&world).count(), 1,
            "a stale validation Fix must not spawn a second camera");
        assert_eq!(history.len(), 1);
        assert!(first && second, "issue panel must ask the host to refresh its stale report");
        assert!(history.undo(&mut world, &registry));
        assert_eq!(world.query::<&Camera>().iter(&world).count(), 0);
        assert!(history.redo(&mut world, &registry));
        assert_eq!(world.query::<&Camera>().iter(&world).count(), 1);
    }

    #[test]
    fn stale_cycle_fix_does_not_detach_an_already_repaired_branch() {
        use redox_ecs::Parent;
        use redox_editor_scene::validate::ValidationRule;
        use redox_scene::EntityGuid;

        let mut world = redox_ecs::World::new();
        let mut registry = redox_reflect::TypeRegistry::new();
        register_scene_components(&mut registry);
        let mut selection = Selection::default();
        let mut history = redox_editor_core::UndoStack::default();
        let a = world.spawn();
        let b = world.spawn();
        let root = world.spawn();
        for (actor, guid) in [(a, 11), (b, 12), (root, 13)] {
            world.add_component(actor, EntityGuid(guid));
        }
        // Model a malformed imported hierarchy without asking the regular
        // reparent route to create a deliberately invalid cycle.
        world.add_component(a, Parent(b));
        world.add_component(b, Parent(a));
        let level = Level::new_scene("Cycle", &registry, &world);
        let mut model = ValidationPanelModel::default();
        model.validate_open_level(&world, &registry, &level, None, None, None);
        model.report.issues.retain(|issue| issue.rule == ValidationRule::HierarchyCycle);
        assert_eq!(model.report.issues.len(), 1);
        let anchor = GuidResolver::resolve(&world, model.report.issues[0].entity.unwrap()).unwrap();
        world.remove_component::<Parent>(a);
        world.remove_component::<Parent>(b);
        redox_ecs::set_parent(&mut world, anchor, root);
        assert_eq!(world.get_component::<Parent>(anchor).unwrap().0, root);

        let ctx = egui::Context::default();
        let mut frame = |events| {
            let mut refresh = false;
            let mut out = ctx.run_ui(RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(700., 540.))),
                events, ..Default::default()
            }, |ui| {
                (_, refresh) = ValidationPanel::show(ui, &mut model, &mut selection, &mut world, &registry, &mut history);
            });
            out.textures_delta.clear();
            (out, refresh)
        };
        let _ = frame(vec![]);
        let pos = frame(vec![]).0.shapes.iter().find_map(|s| button(&s.shape)).unwrap();
        let mut refresh = false;
        for pressed in [true, false] {
            (_, refresh) = frame(vec![Event::PointerMoved(pos),
                Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
        }
        drop(frame);
        assert_eq!(world.get_component::<Parent>(anchor).map(|p| p.0), Some(root),
            "an obsolete cycle Fix must leave the repaired parent in place");
        assert_eq!(history.len(), 0);
        assert!(refresh);
        model.validate_open_level(&world, &registry, &level, None, None, None);
        assert!(!model.report.issues.iter().any(|issue| issue.rule == ValidationRule::HierarchyCycle));
    }
}
