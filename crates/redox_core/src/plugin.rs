//! Plugin pattern: `App::new().add_plugin(PhysicsPlugin::default()).run()`.

use redox_ecs::{Events, World, transform_hierarchy_system};
use redox_math::Vec3;

use crate::app::AppBuilder;
use crate::config::EngineConfig;
use crate::dispatcher::Stage;
use crate::time::Time;

/// Installs systems and resources onto an [`AppBuilder`].
pub trait Plugin {
    /// Registers this plugin's systems and resources on the builder.
    fn build(&self, app: &mut AppBuilder);
}

/// `App::new()` → [`AppBuilder`] with default [`EngineConfig`].
pub struct App;

impl App {
    /// Starts building an app with the default engine configuration.
    pub fn new() -> AppBuilder {
        AppBuilder::new(EngineConfig::default())
    }
}

/// Transform hierarchy (`Parent`/`Children` → `GlobalTransform`) on `PostUpdate`.
pub struct CorePlugin;

impl Plugin for CorePlugin {
    fn build(&self, app: &mut AppBuilder) {
        app.add_system_mut(Stage::PostUpdate, |world, _| {
            transform_hierarchy_system(world);
        });
    }
}

/// Rapier world, KCC, trigger events, raycast results.
pub struct PhysicsPlugin {
    /// Gravity vector applied to dynamic bodies.
    pub gravity: Vec3,
}

impl Default for PhysicsPlugin {
    fn default() -> Self {
        Self {
            gravity: Vec3::new(0.0, -9.81, 0.0),
        }
    }
}

impl Plugin for PhysicsPlugin {
    fn build(&self, app: &mut AppBuilder) {
        let gravity = self.gravity;
        app.on_setup(move |world| {
            world.insert_resource(redox_physics::PhysicsContext::new(gravity));
            world.insert_resource(Events::<redox_physics::RaycastRequest>::new());
            world.insert_resource(Events::<redox_physics::RaycastResult>::new());
            world.insert_resource(redox_ecs::event::EventReader::<
                redox_physics::RaycastRequest,
            >::new());
            world.insert_resource(Events::<redox_physics::TriggerEnter>::new());
            world.insert_resource(Events::<redox_physics::TriggerExit>::new());
        });
        app.register_events::<redox_physics::RaycastRequest>();
        app.register_events::<redox_physics::RaycastResult>();
        app.register_events::<redox_physics::TriggerEnter>();
        app.register_events::<redox_physics::TriggerExit>();
        // Pump `RaycastRequest` events into the physics queue before the tick
        // drains results (PHYS-4): the events are the primary input path, the
        // `PhysicsContext` queue is internal transport.
        app.add_system_mut(Stage::PhysicsSync, |world, _| {
            let mut reader =
                world.remove_resource::<redox_ecs::event::EventReader<redox_physics::RaycastRequest>>();
            let mut context = world.remove_resource::<redox_physics::PhysicsContext>();
            if let (Some(reader), Some(context)) = (&mut reader, &mut context) {
                redox_physics::raycast_system(reader, context, world);
            }
            if let Some(reader) = reader {
                world.insert_resource(reader);
            }
            if let Some(context) = context {
                world.insert_resource(context);
            }
        });
        app.add_system_mut(Stage::PhysicsSync, |world, _| {
            redox_physics::sync_to_physics(world);
            let dt = world
                .get_resource::<Time>()
                .map(|t| t.fixed_delta_time)
                .unwrap_or(1.0 / 60.0);
            redox_physics::tick_physics(world, dt);
            redox_physics::sync_from_physics(world);
        });
        app.add_system_mut(Stage::PhysicsSync, |world, _| {
            crate::ragdoll_system::ragdoll_pose_system(world);
        });
    }
}

/// Audio context, occlusion raycasts, emitter voices (order: occlusion, voices, listener), reverb.
pub struct AudioPlugin;

impl Plugin for AudioPlugin {
    fn build(&self, app: &mut AppBuilder) {
        app.on_setup(|world| {
            world.insert_resource(redox_audio::AudioContext::new());
        });
        app.add_system_mut(Stage::PostUpdate, |world, _| {
            redox_audio::occlusion_raycast_system(world);
            redox_audio::emitter_playback_system(world);
            sync_audio_listener(world);
            sync_audio_reverb(world);
        });
    }
}

/// Updates reverb zone weights from the listener pose and feeds the blended preset to kira.
fn sync_audio_reverb(world: &mut World) {
    redox_audio::reverb_listener_system(world);
    let preset = redox_audio::compute_active_reverb(world);
    if let Some(audio) = world.get_resource_mut::<redox_audio::AudioContext>() {
        audio.apply_reverb(preset.as_ref());
    }
}

fn sync_audio_listener(world: &mut World) {
    use redox_audio::AudioListener;
    use redox_math::Quat;

    let pose = world.all_entities().find_map(|e| {
        world.get_component::<AudioListener>(e).map(|l| {
            let forward = if l.forward.length_squared() > 1e-8 {
                l.forward.normalize()
            } else {
                redox_math::Vec3::NEG_Z
            };
            let orientation = Quat::from_rotation_arc(redox_math::Vec3::NEG_Z, forward);
            (l.position, orientation)
        })
    });
    let Some((position, orientation)) = pose else {
        return;
    };
    if let Some(audio) = world.get_resource_mut::<redox_audio::AudioContext>() {
        audio.set_listener_pose(position, orientation);
    }
}

/// Navigation on `Stage::Update`: path requests and path following, or local avoidance when the
/// [`redox_nav::NavWorld`] resource has agents.
///
/// The level loader inserts [`redox_nav::NavWorld`] from a baked `.nav` file; without it the
/// systems do nothing.
pub struct NavPlugin;

impl Plugin for NavPlugin {
    fn build(&self, app: &mut AppBuilder) {
        app.on_setup(|world| {
            world.insert_resource(redox_nav::PathQueue::new());
            world.insert_resource(Events::<redox_nav::PathReached>::new());
            world.insert_resource(Events::<redox_nav::PathFailed>::new());
        });
        app.register_events::<redox_nav::PathReached>();
        app.register_events::<redox_nav::PathFailed>();
        app.add_system_mut(Stage::Update, |world, _| {
            let dt = world
                .get_resource::<Time>()
                .map(|t| t.delta_time)
                .unwrap_or(1.0 / 60.0);
            let avoidance = world
                .get_resource::<redox_nav::NavWorld>()
                .is_some_and(|nav| nav.agent_count() > 0);
            if avoidance {
                redox_nav::nav_avoid_system(world, dt);
                redox_nav::nav_move_system(world, dt);
            } else {
                redox_nav::nav_path_system(world);
                redox_nav::nav_follow_system(world, dt);
            }
        });
    }
}

/// Script host world access: inserts an empty [`crate::script_world::ScriptPrefabs`] table so that
/// `sys.spawn.<prefab>` commands resolve (the game registers its prefabs in `on_setup` or later).
///
/// Scripts run when the game calls [`crate::script_world::run_script_update`] for each script
/// instance; the plugin adds no system of its own (which instances run, and when, is the game's choice).
pub struct ScriptWorldPlugin;

impl Plugin for ScriptWorldPlugin {
    fn build(&self, app: &mut AppBuilder) {
        app.on_setup(|world| {
            if world
                .get_resource::<crate::script_world::ScriptPrefabs>()
                .is_none()
            {
                world.insert_resource(crate::script_world::ScriptPrefabs::new());
            }
        });
    }
}

/// GPU renderer is created in [`AppBuilder::run`]; this plugin is the explicit hook.
pub struct RenderPlugin;

impl Plugin for RenderPlugin {
    fn build(&self, _app: &mut AppBuilder) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugins_install_without_window() {
        let mut app = App::new();
        CorePlugin.build(&mut app);
        PhysicsPlugin::default().build(&mut app);
        AudioPlugin.build(&mut app);
        RenderPlugin.build(&mut app);
        let _ = app;
    }

    #[test]
    fn with_navigation_registers_the_path_queue() {
        let mut app = App::new().with_navigation();
        let mut world = redox_ecs::World::new();
        app.run_setup_for_test(&mut world);
        assert!(world.get_resource::<redox_nav::PathQueue>().is_some());
    }
}
