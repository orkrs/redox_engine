//! Typed console commands for the editor host (F5-10).
//!
//! Specs live here because dispatch needs host state (`EditorUiCtx` for
//! shading, selection for `goto`); parsing/validation is in
//! `redox_editor_core::console_cmd`. Specs only validate and translate to
//! existing command ids — execution stays in `run_editor_command` and the
//! command registry, so behavior matches menus/shortcuts exactly.

use super::EditorApp;
use redox_editor_core::console_cmd::{
    ArgSpec, ArgType, ConsoleCommandSpec, format_help, parse_args, split_command,
};

static HELP_SPEC: ConsoleCommandSpec = ConsoleCommandSpec {
    id: "help",
    description: "list all console commands",
    args: &[],
};
static SHADING_SPEC: ConsoleCommandSpec = ConsoleCommandSpec {
    id: "shading",
    description: "set the viewport shading mode",
    args: &[ArgSpec::required(
        "mode",
        ArgType::Enum(&["lit", "unlit", "normals", "wireframe", "roughness", "depth"]),
    )],
};
static PIE_SPEC: ConsoleCommandSpec = ConsoleCommandSpec {
    id: "pie",
    description: "play-in-editor control",
    args: &[ArgSpec::required(
        "action",
        ArgType::Enum(&["play", "stop", "step", "simulate", "standalone"]),
    )],
};
static GOTO_SPEC: ConsoleCommandSpec = ConsoleCommandSpec {
    id: "goto",
    description: "select the entity with the given id",
    args: &[ArgSpec::required("entity_id", ArgType::Int)],
};
static CLEAR_SPEC: ConsoleCommandSpec = ConsoleCommandSpec {
    id: "clear",
    description: "reset the console filters",
    args: &[],
};

/// All typed console specs, in help order.
fn console_specs() -> Vec<ConsoleCommandSpec> {
    vec![
        HELP_SPEC.clone(),
        SHADING_SPEC.clone(),
        PIE_SPEC.clone(),
        GOTO_SPEC.clone(),
        CLEAR_SPEC.clone(),
    ]
}

impl EditorApp {
    /// Executes one console line submitted by the console panel, if any.
    /// Called once per frame from the UI build.
    pub(super) fn handle_console_submitted(&mut self) {
        let Some(line) = self.ui_ctx.console_input.lock().submitted.take() else {
            return;
        };
        match split_command(&line) {
            Err(err) => self.core.log.error(format!("console: {err}")),
            Ok(None) => {}
            Ok(Some((name, tokens))) => self.execute_console_command(&name, tokens),
        }
    }

    fn execute_console_command(&mut self, name: &str, tokens: Vec<String>) {
        let specs = console_specs();
        let Some(spec) = specs.iter().find(|s| s.id == name) else {
            // Argument-less passthrough: anything the host command dispatcher
            // or the registry knows (create_entity, pie_play, shading_lit...)
            // runs unchanged; with arguments an unknown name is an error.
            if tokens.is_empty() {
                self.run_editor_command(name);
            } else {
                self.core
                    .log
                    .error(format!("console: unknown command '{name}' (type 'help')"));
            }
            return;
        };
        let spec = spec.clone();
        let values = match parse_args(&spec, &tokens) {
            Ok(values) => values,
            Err(err) => {
                self.core.log.error(format!("console: {err}"));
                self.core.log.info(format!("usage: {}", spec.usage()));
                return;
            }
        };
        match spec.id {
            "help" => {
                let registry = self.core.commands.lock();
                let owned: Vec<(String, String)> = registry
                    .entries()
                    .into_iter()
                    .map(|(id, label)| (id.to_string(), label.to_string()))
                    .collect();
                drop(registry);
                let refs: Vec<(&str, &str)> = owned
                    .iter()
                    .map(|(id, label)| (id.as_str(), label.as_str()))
                    .collect();
                for line in format_help(&specs, &refs).lines() {
                    self.core.log.info(line.to_owned());
                }
            }
            "shading" => {
                let id = match values[0].as_str() {
                    "lit" => "shading_lit",
                    "unlit" => "shading_unlit",
                    "normals" => "shading_normals",
                    "wireframe" => "shading_wire",
                    "roughness" => "shading_roughness",
                    _ => "shading_depth",
                };
                self.run_editor_command(id);
            }
            "pie" => {
                let id = match values[0].as_str() {
                    "play" => "pie_play",
                    "stop" => "pie_stop",
                    "step" => "pie_step",
                    "simulate" => "pie_simulate",
                    _ => "pie_standalone",
                };
                self.run_editor_command(id);
            }
            "goto" => {
                let target = values[0].as_int();
                let found = {
                    let world = self.core.world.lock();
                    world.all_entities().find(|e| i64::from(e.id()) == target)
                };
                match found {
                    Some(entity) => {
                        self.core.selection.lock().set_primary(Some(entity));
                        self.core
                            .log
                            .info(format!("goto entity {} selected", entity.id()));
                    }
                    None => self
                        .core
                        .log
                        .warn(format!("goto: no entity with id {target}")),
                }
            }
            "clear" => {
                *self.ui_ctx.console_filter.lock() = Default::default();
                self.core.log.info("console filters cleared");
            }
            _ => unreachable!("spec ids are matched exhaustively above"),
        }
    }
}
