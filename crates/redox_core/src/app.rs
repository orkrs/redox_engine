//! Engine runner and Application builder.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use winit::event::{Event, WindowEvent};
use winit::window::Window;

use redox_ecs::World;
use redox_input::InputState;
use redox_render::context::RenderContext;

use crate::config::EngineConfig;
use crate::dispatcher::{Dispatcher, Stage};
use crate::plugin::Plugin;
use crate::time::Time;
use crate::window::{self, RunClosure};

type SetupHook = Box<dyn FnOnce(&mut World)>;
type UiSetupHook = Box<dyn FnOnce(&mut World, &mut RenderContext, Arc<Window>)>;

/// A builder linking the context and core systems to launch the engine.
pub struct AppBuilder {
    config: EngineConfig,
    dispatcher: Dispatcher<RenderContext>,
    /// Hooks executed once after `World` creation, before the main loop.
    setup_hooks: Vec<SetupHook>,
    /// Hooks executed after renderer creation (UI contexts need device/format).
    post_render_hooks: Vec<UiSetupHook>,
}

impl AppBuilder {
    /// Creates a new `AppBuilder` configured with the supplied settings.
    ///
    /// The dispatcher is created with per-system timing enabled
    /// (`set_system_timing_enabled(true)`), so frame timings and the
    /// per-system history are populated for applications built this way.
    /// A bare `Dispatcher::new()` keeps timing off by default.
    pub fn new(config: EngineConfig) -> Self {
        let mut this = Self {
            config,
            dispatcher: Dispatcher::new(),
            setup_hooks: Vec::new(),
            post_render_hooks: Vec::new(),
        };
        this.dispatcher.set_system_timing_enabled(true);
        // No-op without the `tracy` feature (ADR 0021).
        redox_profile::init();
        crate::plugin::CorePlugin.build(&mut this);
        this
    }

    /// Appends a new system to the application loop.
    pub fn add_system<F>(mut self, stage: Stage, system: F) -> Self
    where
        F: FnMut(&mut World, &mut RenderContext) + 'static,
    {
        self.add_system_mut(stage, system);
        self
    }

    /// Same as [`Self::add_system`] but for [`Plugin::build`](crate::plugin::Plugin).
    pub fn add_system_mut<F>(&mut self, stage: Stage, system: F)
    where
        F: FnMut(&mut World, &mut RenderContext) + 'static,
    {
        self.dispatcher.add_system(stage, system);
    }

    /// Applies a [`crate::plugin::Plugin`].
    pub fn add_plugin(mut self, plugin: impl crate::plugin::Plugin) -> Self {
        plugin.build(&mut self);
        self
    }

    /// One-shot world setup after the ECS world is created.
    pub fn on_setup<F>(&mut self, hook: F)
    where
        F: FnOnce(&mut World) + 'static,
    {
        self.setup_hooks.push(Box::new(hook));
    }

    /// Adds an application state machine starting in `initial`.
    ///
    /// Transitions requested through [`crate::NextState`] are applied at the start of every
    /// frame (before [`Stage::Input`] systems registered later). Call before
    /// [`Self::on_enter`] / [`Self::on_exit`] for the same state type.
    pub fn add_state<S: crate::state::AppState>(mut self, initial: S) -> Self {
        self.setup_hooks.push(Box::new(move |world| {
            crate::state::init_state(world, initial)
        }));
        self.dispatcher.add_system(Stage::Input, |world, _| {
            crate::state::apply_state_transition::<S>(world);
        });
        self
    }

    /// Runs `hook` each time `state` is entered (the initial state on the first frame).
    pub fn on_enter<S: crate::state::AppState>(
        mut self,
        state: S,
        hook: impl FnMut(&mut World) + Send + Sync + 'static,
    ) -> Self {
        self.setup_hooks.push(Box::new(move |world| {
            crate::state::on_enter(world, state, hook)
        }));
        self
    }

    /// Runs `hook` each time `state` is left.
    pub fn on_exit<S: crate::state::AppState>(
        mut self,
        state: S,
        hook: impl FnMut(&mut World) + Send + Sync + 'static,
    ) -> Self {
        self.setup_hooks.push(Box::new(move |world| {
            crate::state::on_exit(world, state, hook)
        }));
        self
    }

    /// Registers an event queue for per-frame aging.
    ///
    /// Call once per event type; [`redox_ecs::Events::update`] is then invoked
    /// automatically at the end of every frame.
    pub fn add_events<T>(mut self) -> Self
    where
        T: 'static + Send + Sync,
    {
        self.register_events::<T>();
        self
    }

    /// Registers a frame-end hook that advances the `Events<T>` queue (events expire after two frames).
    pub fn register_events<T>(&mut self)
    where
        T: 'static + Send + Sync,
    {
        self.dispatcher.add_frame_end_hook(|world| {
            if let Some(events) = world.get_resource_mut::<redox_ecs::Events<T>>() {
                events.update();
            }
        });
    }

    /// Enables physics: inserts a [`redox_physics::PhysicsContext`] resource and
    /// registers the ECS↔Rapier sync + fixed-step systems on `Stage::PhysicsSync`.
    pub fn with_physics(self, gravity: redox_math::Vec3) -> Self {
        self.add_plugin(crate::plugin::PhysicsPlugin { gravity })
    }

    /// Enables audio: inserts a [`redox_audio::AudioContext`] resource.
    ///
    /// The context degrades to no-ops when no audio device is available.
    pub fn with_audio(self) -> Self {
        self.add_plugin(crate::plugin::AudioPlugin)
    }

    /// Enables navigation: [`NavPlugin`] and a [`redox_nav::PathQueue`] on setup.
    pub fn with_navigation(self) -> Self {
        self.add_plugin(crate::plugin::NavPlugin)
    }

    /// Enables HLOD when [`crate::hlod_load::hlod_plugin_for`] finds proxies beside `world_bin`.
    pub fn with_hlod(self, world_bin: PathBuf) -> Self {
        if let Some(plugin) = crate::hlod_load::hlod_plugin_for(&world_bin) {
            self.add_plugin(plugin)
        } else {
            self
        }
    }

    /// Enables streamed GI SDF bricks when `dir` contains at least one `<x>_<y>.sdf`.
    pub fn with_gi_sdf(self, dir: impl Into<PathBuf>, cell_size: f32) -> Self {
        let dir = dir.into();
        let mut builder = self.add_plugin(crate::gi_streaming::GiSdfStreamingPlugin);
        builder.on_setup(move |world| {
            let Some(resource) = crate::gi_streaming::gi_sdf_resource_if_present(&dir, cell_size)
            else {
                return;
            };
            world.insert_resource(resource);
        });
        builder
    }

    /// Runs `hook` once after the renderer is created and before the first frame,
    /// with the world and the render context (for uploads such as meshes or materials).
    pub fn on_render_setup<F>(&mut self, hook: F)
    where
        F: FnOnce(&mut World, &mut RenderContext) + 'static,
    {
        self.post_render_hooks
            .push(Box::new(move |world, ctx, _window| hook(world, ctx)));
    }

    /// Enables the egui debug UI: creates a [`redox_ui::UiContext`] after the
    /// renderer is initialised (it needs the device and surface format).
    pub fn with_ui(mut self) -> Self {
        self.post_render_hooks.push(Box::new(|world, ctx, window| {
            let ui = redox_ui::UiContext::new(&window, ctx.device(), ctx.surface_format());
            world.insert_resource(ui);
        }));
        self
    }

    /// Convenience: registers a one-shot World setup hook, then runs the app.
    pub fn run_with_setup<F>(mut self, setup: F) -> !
    where
        F: FnOnce(&mut World) + 'static,
    {
        self.setup_hooks.push(Box::new(setup));
        self.run()
    }

    /// Initializes logging, GPU context, and begins the main event loop.
    ///
    /// The event loop will never return (hence `-> !`).
    pub fn run(mut self) -> ! {
        // 1. Init logger
        // try_init: a host (editor, tests) may have installed a logger already.
        let _ = env_logger::try_init();
        log::info!("RedOx Engine Starting up...");

        // 2. Create window & event loop
        let (event_loop, window_arc) = window::create_window(&self.config);

        // 3. Init RenderContext (async -> sync via pollster), honoring config
        let mut render_context = pollster::block_on(RenderContext::new(
            window_arc.clone(),
            self.config.wgpu_present_mode(),
        ));
        render_context.set_lighting_mode(self.config.lighting_mode.into());
        render_context.set_aa_sharp(self.config.aa_sharp);
        render_context.set_render_scale(self.config.render_scale);

        // 4. Create ECS World with core resources
        let mut world = World::new();
        world.insert_resource(InputState::new());
        world.insert_resource(Time::new(self.config.fixed_timestep));
        world.insert_resource(crate::commands::SharedCommands::new());

        for hook in self.setup_hooks.drain(..) {
            hook(&mut world);
        }
        for hook in self.post_render_hooks.drain(..) {
            hook(&mut world, &mut render_context, window_arc.clone());
        }

        // 5. Event loop execution
        let mut last_frame_time = Instant::now();
        let mut gamepad_backend = redox_input::GilrsBackend::new();
        let mut ime_allowed = false;
        #[cfg(feature = "shader-hot-reload")]
        let mut shader_hot_reload = redox_render::renderer::ShaderHotReload::new();

        event_loop
            .run_closure(move |event, elwt| {
                match event {
                    Event::NewEvents(_) => {}
                    Event::WindowEvent { event, .. } => {
                        if let Some(input) = world.get_resource_mut::<InputState>() {
                            input.process_window_event(&event);
                        }

                        match event {
                            WindowEvent::CloseRequested => {
                                log::info!("Close requested, shutting down.");
                                elwt.exit()
                            }
                            WindowEvent::Resized(size) => {
                                render_context.resize(size.width, size.height);
                            }
                            WindowEvent::RedrawRequested => {
                                let now = Instant::now();
                                let delta = now.duration_since(last_frame_time).as_secs_f32();
                                last_frame_time = now;

                                // Tick time in its resource slot (delta clamped inside).
                                if let Some(time) = world.get_resource_mut::<Time>() {
                                    time.tick(delta);
                                }

                                if let (Some(backend), Some(input)) = (
                                    gamepad_backend.as_mut(),
                                    world.get_resource_mut::<InputState>(),
                                ) {
                                    backend.poll(&mut input.gamepads);
                                }

                                #[cfg(feature = "shader-hot-reload")]
                                let _ = shader_hot_reload.update(&mut render_context);
                                self.dispatcher.run(&mut world, &mut render_context);

                                // Text fields turn the platform IME on and off.
                                let wants_text = world
                                    .get_resource::<InputState>()
                                    .is_some_and(|i| i.text.wants_text());
                                if wants_text != ime_allowed {
                                    ime_allowed = wants_text;
                                    window_arc.set_ime_allowed(wants_text);
                                }

                                // After systems consume `just_pressed`, so the next frame's
                                // keyboard events aren't wiped by NewEvents-before-Redraw order.
                                if let Some(input) = world.get_resource_mut::<InputState>() {
                                    input.begin_frame();
                                }
                            }
                            _ => {}
                        }
                    }
                    Event::AboutToWait => {
                        window_arc.request_redraw();
                    }
                    _ => {}
                }
            })
            .expect("winit event loop terminated with an error");

        std::process::exit(0)
    }
}

#[cfg(test)]
impl AppBuilder {
    /// Runs setup hooks without creating a window (unit tests).
    pub fn run_setup_for_test(&mut self, world: &mut redox_ecs::World) {
        for hook in self.setup_hooks.drain(..) {
            hook(world);
        }
    }
}
