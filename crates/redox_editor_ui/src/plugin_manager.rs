//! Project → Plugins: list, enable, safe mode banner.

use egui;
use redox_editor_core::project::ProjectContext;
use redox_editor_core::settings::PluginEditorSettings;
use redox_editor_core::{CommandRegistry, EditorContext};
use redox_editor_plugins::PluginHost;

/// Window for managing project plugins.
#[derive(Debug, Default)]
pub struct PluginManagerWindow {
    open: bool,
    draft_plugins: Vec<String>,
    draft_safe_mode: bool,
    save_error: Option<String>,
}

impl PluginManagerWindow {
    /// Opens the manager for the current project.
    pub fn open_for_project(&mut self, project: &ProjectContext, safe_mode: PluginEditorSettings) {
        self.draft_plugins = project.manifest().plugins.clone();
        self.draft_safe_mode = safe_mode.isolate_plugin_panics;
        self.save_error = None;
        self.open = true;
    }

    /// Whether the window is visible.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Draws the plugin manager and safe-mode banner. Returns updated project plugins and settings
    /// when the user saves.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        host: &mut PluginHost,
        project: Option<&mut ProjectContext>,
        editor: &EditorContext,
        commands: &mut CommandRegistry,
        safe_mode: &mut PluginEditorSettings,
    ) -> bool {
        if host.safe_mode_active {
            egui::Window::new("plugin_safe_mode_banner")
                .title_bar(false)
                .anchor(egui::Align2::CENTER_TOP, [0.0, 0.0])
                .frame(egui::Frame::NONE.fill(egui::Color32::from_rgb(120, 40, 40)))
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        let message = host
                            .safe_mode_message
                            .as_deref()
                            .unwrap_or("Safe mode: a plugin was disabled after a panic.");
                        ui.colored_label(egui::Color32::WHITE, message);
                        if ui.button("Dismiss").clicked() {
                            host.dismiss_safe_mode_banner();
                        }
                    });
                });
        }

        if !self.open {
            return false;
        }

        let mut close = false;
        let mut apply = false;
        egui::Window::new("Project Plugins")
            .collapsible(false)
            .resizable(true)
            .open(&mut self.open)
            .show(ctx, |ui| {
                ui.label(
                    "Built-in plugins only (in-process). Native plugin loading is not supported.",
                );
                ui.separator();
                ui.checkbox(
                    &mut self.draft_safe_mode,
                    "Safe mode (disable plugin on panic)",
                );
                ui.separator();
                let catalog = host.catalog_names();
                for name in catalog {
                    let enabled = self.draft_plugins.iter().any(|p| p == &name);
                    let mut check = enabled;
                    if ui.checkbox(&mut check, name.clone()).changed() {
                        if check {
                            if !self.draft_plugins.iter().any(|p| p == &name) {
                                self.draft_plugins.push(name);
                            }
                        } else {
                            self.draft_plugins.retain(|p| p != &name);
                        }
                    }
                }
                if let Some(error) = &self.save_error {
                    ui.colored_label(egui::Color32::LIGHT_RED, error);
                }
                ui.horizontal(|ui| {
                    if ui.add_enabled(project.is_some(), egui::Button::new("Save")).clicked() {
                        apply = true;
                    }
                    if ui.button("Close").clicked() {
                        close = true;
                    }
                });
            });
        if close {
            self.open = false;
        }
        let Some(project) = project.filter(|_| apply) else { return false };
        let previous = std::mem::replace(&mut project.manifest_mut().plugins, self.draft_plugins.clone());
        if let Err(error) = project.save_manifest() {
            project.manifest_mut().plugins = previous;
            let message = format!("Cannot save project plugins: {error}");
            editor.log.error(&message);
            self.save_error = Some(message);
            return false;
        }
        *safe_mode = PluginEditorSettings {
            isolate_plugin_panics: self.draft_safe_mode,
        };
        host.apply_project_plugins(&self.draft_plugins, commands, &editor.log);
        self.save_error = None;
        self.open = false;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2, epaint::Shape};
    use redox_editor_core::project_template::ProjectTemplate;
    use std::{fs, path::PathBuf};

    fn button(shape: &Shape) -> Option<Pos2> {
        match shape {
            Shape::Text(label) if label.galley.job.text == "Save" => {
                Some(label.pos + label.galley.rect.center().to_vec2())
            }
            Shape::Vec(shapes) => shapes.iter().find_map(button),
            _ => None,
        }
    }

    #[test]
    fn failed_plugin_save_keeps_live_state_and_retains_the_draft_for_retry() {
        let root = std::env::temp_dir().join(format!(
            "redox-plugin-save-{}", redox_scene::EntityGuid::new_random()
        ));
        struct Cleanup(PathBuf);
        impl Drop for Cleanup { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }
        let _cleanup = Cleanup(root.clone());
        let mut project = ProjectContext::create(&root, "Save test", ProjectTemplate::Empty).unwrap();
        project.manifest_mut().plugins.clear();
        project.save_manifest().unwrap();
        let manifest = root.join("project.ron");
        let bytes = fs::read(&manifest).unwrap();
        // Atomic rename cannot replace a directory; unlike permissions, this
        // is deterministic when the test happens to run as root.
        fs::remove_file(&manifest).unwrap();
        fs::create_dir(&manifest).unwrap();

        let ctx = egui::Context::default();
        let editor = EditorContext::new(redox_reflect::TypeRegistry::new());
        let mut host = PluginHost::new();
        let mut commands = CommandRegistry::new();
        let mut safe = PluginEditorSettings { isolate_plugin_panics: true };
        let mut panel = PluginManagerWindow::default();
        panel.open_for_project(&project, safe);
        panel.draft_plugins = vec!["hello".into()];
        panel.draft_safe_mode = false;

        let click_save = |panel: &mut PluginManagerWindow, project: &mut ProjectContext,
            host: &mut PluginHost, commands: &mut CommandRegistry, safe: &mut PluginEditorSettings| {
            let mut frame = |events| {
                let mut saved = false;
                let mut out = ctx.run_ui(RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.,540.))),
                    events, ..Default::default()
                }, |_| { saved = panel.show(&ctx, host, Some(project), &editor, commands, safe); });
                out.textures_delta.clear();
                (out, saved)
            };
            let _ = frame(vec![]);
            let pos = frame(vec![]).0.shapes.iter().find_map(|s| button(&s.shape)).unwrap();
            let mut saved = false;
            for pressed in [true, false] {
                (_, saved) = frame(vec![Event::PointerMoved(pos), Event::PointerButton {
                    pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE,
                }]);
            }
            saved
        };

        assert!(!click_save(&mut panel, &mut project, &mut host, &mut commands, &mut safe));
        assert!(project.manifest().plugins.is_empty(), "failed plugin save must not mutate the active manifest");
        assert!(!host.is_enabled("hello"));
        assert!(!commands.contains("hello.greet"));
        assert!(safe.isolate_plugin_panics);
        assert!(panel.is_open(), "draft must remain available for retry");
        assert!(manifest.is_dir());

        fs::remove_dir(&manifest).unwrap();
        fs::write(&manifest, bytes).unwrap();
        assert!(click_save(&mut panel, &mut project, &mut host, &mut commands, &mut safe));
        assert!(host.is_enabled("hello"));
        assert!(commands.contains("hello.greet"));
        assert!(!safe.isolate_plugin_panics);
        assert!(!panel.is_open());
        assert_eq!(ProjectContext::open_read_only(root).unwrap().manifest().plugins, vec!["hello"]);
    }
}
