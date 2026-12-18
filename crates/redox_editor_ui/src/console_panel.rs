//! Console dock tab with filters, export and GUID click-through.

use redox_editor_core::EditorContext;
use redox_editor_debugger::{ConsoleModel, LogLevel, search_runtime_entities};
use redox_scene::components::EntityGuid;

use crate::context::EditorUiCtx;

/// Console panel state (filter lives on [`EditorUiCtx`]).
pub struct ConsolePanel;

impl ConsolePanel {
    /// Draws the console with filter controls.
    pub fn show(ui: &mut egui::Ui, ctx: &EditorUiCtx, core: &EditorContext) {
        let mut filter = ctx.console_filter.lock();
        let mut search = ctx.runtime_search.lock();
        ui.horizontal(|ui| {
            ui.label("Min:");
            egui::ComboBox::from_id_salt("console_level")
                .selected_text(format!("{:?}", filter.min_level))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut filter.min_level, LogLevel::Info, "Info");
                    ui.selectable_value(&mut filter.min_level, LogLevel::Warn, "Warn");
                    ui.selectable_value(&mut filter.min_level, LogLevel::Error, "Error");
                });
            ui.label("Category:");
            ui.add(
                egui::TextEdit::singleline(filter.category.get_or_insert_with(String::new))
                    .desired_width(80.0),
            );
            ui.label("Text:");
            ui.text_edit_singleline(&mut filter.text);
            if ui.button("Clear filter").clicked() {
                *filter = Default::default();
            }
            if ui.button("Export…").clicked() {
                let model = ConsoleModel::from_lines(&core.log.lines());
                let path = std::path::Path::new("console_export.log");
                if let Err(err) = model.export_filtered(&filter, path) {
                    core.log.error(format!("console export failed: {err}"));
                } else {
                    core.log
                        .info(format!("console exported to {}", path.display()));
                }
            }
        });
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("Runtime search:");
            ui.text_edit_singleline(&mut search.text);
            if ui.button("Find").clicked() {
                let world = core.world.lock();
                let hits = search_runtime_entities(&world, &search);
                if let Some(hit) = hits.first() {
                    *ctx.runtime_highlight.lock() =
                        redox_editor_debugger::RuntimeInspectorHighlight {
                            entity: Some(hit.entity),
                        };
                    *ctx.debug_flags.lock() = {
                        let mut flags = *ctx.debug_flags.lock();
                        flags.highlight_runtime_entity = Some(hit.entity.id());
                        flags
                    };
                    core.selection.lock().set_primary(Some(hit.entity));
                }
            }
        });
        // F5-10: typed command line. Enter submits (host drains it once per
        // frame); Up/Down walk the submitted-line history.
        ui.horizontal(|ui| {
            ui.label(">");
            let mut input = ctx.console_input.lock();
            let response = ui.add(
                egui::TextEdit::singleline(&mut input.text)
                    // The console owns Enter; a normal single-line editor
                    // would drop focus before the command can be submitted.
                    .return_key(None)
                    .hint_text("command: help, shading <mode>, pie <action>, goto <id>")
                    .desired_width(380.0),
            );
            if response.has_focus() {
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
                    input.submit();
                } else if ui.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
                    input.history_up();
                } else if ui.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
                    input.history_down();
                }
            }
        });
        ui.separator();
        let model = ConsoleModel::from_lines(&core.log.lines());
        let entries: Vec<_> = model.filtered(&filter).cloned().collect();
        egui::ScrollArea::vertical()
            .stick_to_bottom(true)
            .show(ui, |ui| {
                for (index, entry) in entries.iter().enumerate() {
                    let label = if let Some(cat) = &entry.category {
                        format!("[{:?}][{cat}] {}", entry.level, entry.message)
                    } else {
                        format!("[{:?}] {}", entry.level, entry.message)
                    };
                    let response = ui.selectable_label(false, label);
                    if (response.clicked() || response.double_clicked())
                        && let Some(guid) = entry
                            .entity_guid
                            .as_deref()
                            .or_else(|| model.filtered_guid_at(&filter, index))
                    {
                        Self::select_by_guid(core, guid);
                    }
                }
            });
    }

    fn select_by_guid(core: &EditorContext, guid_hex: &str) {
        let world = core.world.lock();
        let parsed = u128::from_str_radix(guid_hex, 16).ok();
        let Some(bits) = parsed else {
            return;
        };
        for entity in world.all_entities() {
            if world
                .get_component::<EntityGuid>(entity)
                .is_some_and(|g| g.0 == bits)
            {
                core.selection.lock().set_primary(Some(entity));
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2, epaint::Shape};

    fn prompt_position(shape: &Shape) -> Option<Pos2> {
        match shape {
            Shape::Text(label) if label.galley.job.text.starts_with("command: help") => {
                Some(label.pos + label.galley.rect.center().to_vec2())
            }
            Shape::Vec(shapes) => shapes.iter().find_map(prompt_position),
            _ => None,
        }
    }

    #[test]
    fn console_enter_submits_once_and_keeps_keyboard_history_available() {
        let core = EditorContext::new(redox_reflect::TypeRegistry::new());
        let ui = EditorUiCtx::new(
            core.clone(), std::sync::Arc::new(Default::default()), std::sync::Arc::new(Default::default()),
        );
        let ctx = egui::Context::default();
        let frame = |events| {
            let mut out = ctx.run_ui(RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900., 540.))),
                events, ..Default::default()
            }, |panel| ConsolePanel::show(panel, &ui, &core));
            out.textures_delta.clear();
            out
        };
        let _ = frame(vec![]);
        let pos = frame(vec![]).shapes.iter().find_map(|s| prompt_position(&s.shape)).unwrap();
        for pressed in [true, false] {
            let _ = frame(vec![Event::PointerMoved(pos),
                Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
        }
        let _ = frame(vec![Event::Text("help".into())]);
        assert_eq!(ui.console_input.lock().text, "help");
        let key = |key| {
            for pressed in [true, false] {
                let _ = frame(vec![Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE }]);
            }
        };
        key(Key::Enter);
        assert_eq!(ui.console_input.lock().submitted.take().as_deref(), Some("help"),
            "Enter must submit the command even when TextEdit normally surrenders focus");
        assert!(ui.console_input.lock().text.is_empty());
        assert_eq!(ui.console_input.lock().history.len(), 1);
        let _ = frame(vec![]);
        assert!(ui.console_input.lock().submitted.is_none());

        key(Key::ArrowUp);
        assert_eq!(ui.console_input.lock().text, "help");
        key(Key::Enter);
        assert_eq!(ui.console_input.lock().submitted.take().as_deref(), Some("help"));
        assert_eq!(ui.console_input.lock().history.len(), 2);
    }
}
