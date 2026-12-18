/// A command that can be run from the palette.
pub struct Command {
    /// Identifier handed to the host when the command is picked.
    pub id: String,
    /// Text shown in the list.
    pub label: String,
}

/// Searchable list of editor commands.
pub struct CommandPalette {
    /// Whether the palette is shown.
    pub open: bool,
    /// Text typed into the search box.
    pub query: String,
    /// All available commands.
    pub commands: Vec<Command>,
    keyboard_row: usize,
}

impl Default for CommandPalette {
    fn default() -> Self {
        let commands = vec![
            Command {
                id: "bake_meshlets".into(),
                label: "> Bake Meshlets".into(),
            },
            Command {
                id: "bake_report".into(),
                label: "> Bake Report".into(),
            },
            Command {
                id: "spawn_agent".into(),
                label: "> Spawn Demo Agent".into(),
            },
            Command {
                id: "align_surface".into(),
                label: "> Align to Surface".into(),
            },
            Command {
                id: "focus".into(),
                label: "@ Focus Entity".into(),
            },
            Command {
                id: "create_entity".into(),
                label: "> Create Empty Entity".into(),
            },
            Command {
                id: "duplicate".into(),
                label: "> Duplicate Entity".into(),
            },
            Command {
                id: "delete".into(),
                label: "> Delete Entity".into(),
            },
            Command {
                id: "reset_layout".into(),
                label: "> Reset Layout".into(),
            },
            Command {
                id: "pie_play".into(),
                label: "> Play (PIE)".into(),
            },
            Command {
                id: "pie_stop".into(),
                label: "> Stop (PIE)".into(),
            },
            Command {
                id: "pie_step".into(),
                label: "> Step Frame (PIE)".into(),
            },
            Command {
                id: "pie_standalone".into(),
                label: "> Standalone Play".into(),
            },
            Command {
                id: "pie_simulate".into(),
                label: "> Simulate (PIE)".into(),
            },
            Command {
                id: "shading_lit".into(),
                label: "> Shading: Lit".into(),
            },
            Command {
                id: "shading_unlit".into(),
                label: "> Shading: Unlit".into(),
            },
            Command {
                id: "shading_normals".into(),
                label: "> Shading: Normals".into(),
            },
            Command {
                id: "shading_wire".into(),
                label: "> Shading: Wireframe".into(),
            },
            Command {
                id: "shading_roughness".into(),
                label: "> Shading: Roughness".into(),
            },
            Command {
                id: "shading_depth".into(),
                label: "> Shading: Depth".into(),
            },
            Command {
                id: "viewport_screenshot".into(),
                label: "> Viewport Screenshot".into(),
            },
            Command {
                id: "viewport_toggle_sky".into(),
                label: "> Toggle Procedural Sky".into(),
            },
            Command {
                id: "viewport_toggle_gi".into(),
                label: "> Toggle GI".into(),
            },
            Command {
                id: "viewport_toggle_fog".into(),
                label: "> Toggle Fog".into(),
            },
            Command {
                id: "viewport_toggle_sdf_debug".into(),
                label: "> Toggle SDF Debug".into(),
            },
            Command {
                id: "material_save".into(),
                label: "> Save Material".into(),
            },
            Command {
                id: "graph_tab".into(),
                label: "> Focus Graph Tab (Material)".into(),
            },
        ];
        Self {
            open: false,
            query: String::new(),
            commands,
            keyboard_row: 0,
        }
    }
}

impl CommandPalette {
    /// Adds `(id, label)` entries from the command registry. An id already in the palette keeps
    /// its existing entry and label.
    pub fn add_registry_commands<'a>(
        &mut self,
        entries: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) {
        for (id, label) in entries {
            if self.commands.iter().any(|cmd| cmd.id == id) {
                continue;
            }
            self.commands.push(Command {
                id: id.to_string(),
                label: label.to_string(),
            });
        }
    }

    /// Opens or closes the palette; opening clears the query.
    pub fn toggle(&mut self) {
        self.open = !self.open;
        if self.open {
            self.query.clear();
            self.keyboard_row = 0;
        }
    }

    /// Returns selected command id when user confirms.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<String> {
        if !self.open {
            return None;
        }
        let mut result = None;
        let mut close = false;
        egui::Window::new("Command Palette")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_TOP, [0.0, 80.0])
            .default_width(420.0)
            .show(ctx, |ui| {
                ui.label("Ctrl+P · ↑/↓ to select · Enter to run · Esc to close");
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.query)
                        .desired_width(f32::INFINITY)
                        .hint_text("> Bake Meshlets"),
                );
                resp.request_focus();
                if resp.changed() {
                    self.keyboard_row = 0;
                }

                let q = self.query.to_lowercase();
                let filtered: Vec<_> = self
                    .commands
                    .iter()
                    .filter(|c| {
                        q.is_empty() || c.label.to_lowercase().contains(&q) || c.id.contains(&q)
                    })
                    .collect();

                let (up, down, enter, escape) = ui.input(|input| (
                    input.key_pressed(egui::Key::ArrowUp),
                    input.key_pressed(egui::Key::ArrowDown),
                    input.key_pressed(egui::Key::Enter),
                    input.key_pressed(egui::Key::Escape),
                ));
                let last = filtered.len().saturating_sub(1);
                self.keyboard_row = self.keyboard_row.min(last);
                if up {
                    self.keyboard_row = self.keyboard_row.saturating_sub(1);
                } else if down {
                    self.keyboard_row = (self.keyboard_row + 1).min(last);
                }
                egui::ScrollArea::vertical()
                    .max_height(240.0)
                    .show(ui, |ui| {
                        for (row, cmd) in filtered.iter().enumerate() {
                            let selected = row == self.keyboard_row;
                            let response = ui.selectable_label(selected, &cmd.label);
                            if selected && (up || down) {
                                response.scroll_to_me(None);
                            }
                            if response.clicked() {
                                result = Some(cmd.id.clone());
                                close = true;
                            }
                        }
                    });

                if escape {
                    result = None;
                    close = true;
                } else if enter && result.is_none() && let Some(cmd) = filtered.get(self.keyboard_row) {
                    result = Some(cmd.id.clone());
                    close = true;
                }
            });
        if close {
            self.open = false;
        }
        result
    }
}

#[cfg(test)]
#[test]
fn keyboard_palette_confirms_highlighted_row_and_cancel_wins() {
    use egui::{Context, Event, Key, Modifiers, RawInput};
    let mut palette = CommandPalette::default();
    let ctx = Context::default();
    let frame = |palette: &mut CommandPalette, events| {
        let mut result = None;
        let mut output = ctx.run_ui(RawInput {events, focused:true, ..Default::default()}, |ui| {
            result = palette.show(ui.ctx());
        });
        output.textures_delta.clear();
        result
    };
    let key = |key| Event::Key {
        key, physical_key:Some(key), pressed:true, repeat:false, modifiers:Modifiers::NONE,
    };
    palette.toggle();
    assert_eq!(frame(&mut palette, vec![]),None);
    assert_eq!(frame(&mut palette,vec![Event::Text("bake".into())]),None);
    assert_eq!(frame(&mut palette,vec![key(Key::ArrowDown)]),None);
    assert_eq!(frame(&mut palette,vec![key(Key::Enter)]).as_deref(),Some("bake_report"));
    assert!(!palette.open);
    palette.toggle();
    assert_eq!(frame(&mut palette,vec![]),None);
    assert_eq!(frame(&mut palette,vec![key(Key::Enter),key(Key::Escape)]),None);
    assert!(!palette.open);
}
