//! Editor commands (palette / menu / hotkeys) and small world helpers.

use redox_ecs::{Entity, World};
use redox_editor_core::CommandRegistry;
use redox_editor_debugger::{PieRunMode, plan_standalone};
use redox_editor_plugins::PluginHost;
use redox_editor_ui::{EditorDock, EditorUiCtx};
use redox_editor_viewport::ViewportShading;
use redox_math::{Transform, Vec3};

pub(crate) fn resolve_entity(world: &World, id: u32) -> Option<Entity> {
    world.all_entities().find(|e| e.id() == id)
}

pub(crate) fn collect_transforms(world: &World) -> Vec<(u32, Transform)> {
    let mut out = Vec::new();
    for e in world.all_entities() {
        if let Some(t) = world.get_component::<Transform>(e).copied() {
            // Hide physics ground slab (y < 0)
            if t.translation.y < -0.05 {
                continue;
            }
            out.push((e.id(), t));
        }
    }
    out
}

pub(crate) fn focus_scene_actor(ui_ctx: &EditorUiCtx, entity: Entity, size: f32) {
    let center = {
        use redox_ecs::hierarchy::Parent;
        let world = ui_ctx.core.world.lock();
        if !world.is_alive(entity) {
            return;
        }
        let Some(draw) = crate::render_entities::collect_editor_viewport_draws(&world)
            .into_iter().find(|draw| draw.entity_id == entity.id()) else {
            return;
        };
        // A missing composed result means the hierarchy is not renderable
        // as a proper branch (e.g. a stale parent or cycle).
        if world.get_component::<Parent>(entity).is_some() && draw.editor_world.is_none() {
            return;
        }
        draw.editor_world.map_or(draw.transform.translation, |matrix| matrix.transform_point3(Vec3::ZERO))
    };
    if center.is_finite() {
        ui_ctx.camera.lock().focus_on(redox_math::Aabb::from_center_size(center, Vec3::splat(size)));
    }
}

pub(crate) fn focus_selection(ui_ctx: &EditorUiCtx) {
    let selected = ui_ctx.core.selection.lock().primary;
    if let Some(entity) = selected {
        focus_scene_actor(ui_ctx, entity, 1.0);
    }
}

/// Runs the command `id`. Commands registered in `EditorContext` run first; the remaining
/// identifiers need viewport, debugger or dock state and are handled here.
pub(crate) fn run_command(
    ui_ctx: &EditorUiCtx,
    dock: &mut EditorDock,
    plugin_host: Option<&mut PluginHost>,
    commands: &mut CommandRegistry,
    isolate_plugin_panics: bool,
    project_root: Option<&std::path::Path>,
    id: &str,
) {
    if commands.contains(id) {
        if isolate_plugin_panics {
            if let Some(host) = plugin_host.filter(|host| host.owns_command(id)) {
                host.run_command(commands, &ui_ctx.core, id);
                return;
            }
        }
        commands.run(&ui_ctx.core, id);
        return;
    }
    match id {
        "focus" => focus_selection(ui_ctx),
        "reset_layout" => {
            dock.reset_layout();
            ui_ctx.log("[INFO] Layout reset");
        }
        "pie_play" => {
            let settings = ui_ctx.validation.lock().settings;
            let report = ui_ctx.validation.lock().report.clone();
            if redox_editor_ui::file_menu::FileMenu::pie_blocked(&report, &settings) {
                ui_ctx.log("[WARN] PIE blocked: fix validation errors first");
                return;
            }
            if let Err(err) = ui_ctx.start_editor_play(project_root, PieRunMode::Play) {
                ui_ctx.log(format!("[ERROR] Play did not start: {err}"));
            }
        }
        "pie_simulate" | "pie_step" => {
            if let Err(err) = ui_ctx.start_editor_play(project_root, PieRunMode::Simulate) {
                ui_ctx.log(format!("[ERROR] Simulation did not start: {err}"));
                return;
            }
            if id == "pie_step" {
                let mut pie = ui_ctx.pie.lock();
                let mut world = ui_ctx.core.world.lock();
                let registry = ui_ctx.core.registry.lock();
                pie.pause();
                pie.step(&mut world, &registry, &mut |world, _| {
                    if let Some(entity) = *ui_ctx.demo_agent.lock()
                        && let Some(agent) = world.get_component_mut::<redox_gameplay::StateTreeComponent>(entity)
                    {
                        let mut graph = ui_ctx.graph.lock();
                        agent.tick_with_distance(graph.distance_preview, 1.0 / 60.0);
                        graph.sync_from_agent(agent);
                    }
                });
            }
        }
        "pie_standalone" => {
            let project = ui_ctx
                .core
                .status
                .lock()
                .strip_prefix("project:")
                .map(str::to_owned)
                .unwrap_or_else(|| ".".into());
            let plan = plan_standalone(std::path::Path::new(&project), None);
            match plan {
                redox_editor_debugger::StandalonePlan::EditorPlayHost { project } => {
                    ui_ctx.log(format!(
                        "[INFO] Standalone: redox_editor --play {}",
                        project.display()
                    ));
                    *ui_ctx.core.status.lock() = format!("standalone:{}", project.display());
                }
                redox_editor_debugger::StandalonePlan::Unavailable(reason) => {
                    ui_ctx.log(format!("[WARN] Standalone unavailable: {reason}"));
                }
            }
        }
        "pie_stop" => ui_ctx.stop_editor_play(),
        "bake_meshlets" => {
            *ui_ctx.core.status.lock() = "bake_meshlets".into();
        }
        "bake_navmesh" => {
            ui_ctx.log("[INFO] Use Packager → Bake Navmesh (same path as redox_cook)")
        }
        "bake_report" => *ui_ctx.core.status.lock() = "bake_report".into(),
        "spawn_agent" => ui_ctx.spawn_demo_agent(),
        "shading_lit" => {
            *ui_ctx.shading.lock() = ViewportShading::Lit;
            ui_ctx.log("[INFO] Shading: Lit");
        }
        "shading_unlit" => {
            *ui_ctx.shading.lock() = ViewportShading::Unlit;
            ui_ctx.log("[INFO] Shading: Unlit");
        }
        "shading_normals" => {
            *ui_ctx.shading.lock() = ViewportShading::Normals;
            ui_ctx.log("[INFO] Shading: Normals");
        }
        "shading_wire" => {
            *ui_ctx.shading.lock() = ViewportShading::Wireframe;
            ui_ctx.log("[INFO] Shading: Wireframe");
        }
        "shading_roughness" => {
            *ui_ctx.shading.lock() = ViewportShading::Roughness;
            ui_ctx.log("[INFO] Shading: Roughness");
        }
        "shading_depth" => {
            *ui_ctx.shading.lock() = ViewportShading::Depth;
            ui_ctx.log("[INFO] Shading: Depth");
        }
        "viewport_screenshot" => {
            *ui_ctx.core.status.lock() = "viewport_screenshot".into();
            ui_ctx.log("[INFO] Viewport screenshot queued");
        }
        "viewport_toggle_sky" => {
            *ui_ctx.core.status.lock() = "viewport_toggle:procedural_sky".into();
        }
        "viewport_toggle_gi" => {
            *ui_ctx.core.status.lock() = "viewport_toggle:gi_enabled".into();
        }
        "viewport_toggle_fog" => {
            *ui_ctx.core.status.lock() = "viewport_toggle:fog_enabled".into();
        }
        "viewport_toggle_sdf_debug" => {
            *ui_ctx.core.status.lock() = "viewport_toggle:sdf_debug".into();
        }
        "align_surface" => {
            if let Some(e) = ui_ctx.core.selection.lock().primary {
                *ui_ctx.core.status.lock() = format!("snap:{}", e.id());
            }
        }
        "material_save" => {
            let mut material = ui_ctx.material.lock();
            if let Some(session) = material.as_mut() {
                match session.save() {
                    Ok(path) => ui_ctx.log(format!("[INFO] Saved material {path}")),
                    Err(err) => ui_ctx.log(format!("[ERROR] Material save failed: {err}")),
                }
            } else {
                ui_ctx.log("[WARN] No material document open");
            }
        }
        "graph_tab" => {
            ui_ctx.log("[INFO] Open the Graph dock tab to edit materials");
            *ui_ctx.core.status.lock() = "focus_graph_tab".into();
        }
        other => ui_ctx.log(format!("[WARN] Unknown command: {other}")),
    }
}

#[cfg(test)]
#[test]
fn focus_selected_nested_actor_uses_the_rendered_world_pivot() {
    use redox_editor_core::{EditorContext, GuidResolver};
    use redox_editor_scene::SceneDocument;
    use redox_math::Quat;
    use redox_scene::EntityGuid;
    let mut registry = redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);
    let core = EditorContext::new(registry);
    let editor = EditorUiCtx::new(core.clone(), Default::default(), Default::default());
    let path=std::env::temp_dir().join(format!("redox-focus-{}.scene.ron",EntityGuid::new_random()));
    {
        let mut world = core.world.lock();
        let parent=world.spawn();
        let child=world.spawn();
        world.add_component(parent,EntityGuid(601));
        world.add_component(child,EntityGuid(602));
        world.add_component(parent,Transform{
            translation:Vec3::new(8.,3.,1.),rotation:Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            scale:Vec3::new(2.,1.,3.),
        });
        world.add_component(child,Transform::from_translation(Vec3::new(2.,1.,-1.)));
        redox_ecs::hierarchy::set_parent(&mut world,child,parent);
        SceneDocument::new("Focus fixture").save_as(&path,&core.registry.lock(),&mut world).unwrap();
    }
    let bytes=std::fs::read(&path).unwrap();
    let mut world=World::new();
    SceneDocument::open(&path,&core.registry.lock(),&mut world).unwrap();
    let child=GuidResolver::resolve(&world,EntityGuid(602)).unwrap();
    *core.world.lock()=world;
    core.selection.lock().set_primary(Some(child));
    focus_selection(&editor);
    let expected=Vec3::new(5.,4.,-3.);
    assert!(editor.camera.lock().pivot.abs_diff_eq(expected,1e-5),"selected child must use its rendered world position");
    focus_scene_actor(&editor,child,2.);
    assert!(editor.camera.lock().pivot.abs_diff_eq(expected,1e-5));
    assert_eq!(core.undo.lock().len(),0);
    assert_eq!(std::fs::read(&path).unwrap(),bytes);
    std::fs::remove_file(path).unwrap();
    eprintln!("FOCUS_WORLD_PIVOT {:?}",expected);
}
