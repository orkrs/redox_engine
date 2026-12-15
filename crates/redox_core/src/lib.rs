//! Core subsystem linking the window, engine time, and system dispatcher.
//!
//! # Main Example Implementation
//!
//! ```no_run
//! use redox_core::config::EngineConfig;
//! use redox_core::app::AppBuilder;
//! use redox_core::dispatcher::Stage;
//! use redox_render::systems::RenderObject;
//!
//! // Assuming your RenderContext has an internal buffer to push render objects in RenderPrep stage:
//! // fn main() {
//! //     let config = EngineConfig::default();
//! //     let app = AppBuilder::new(config)
//! //         .add_system(Stage::Update, |world, context| {
//! //             // Iterate over components, rotate Transforms, etc.
//! //         })
//! //         .add_system(Stage::RenderPrep, |world, context| {
//! //             // Fetch all Entities with Transform, MeshHandle, MaterialHandle
//! //             // Build RenderObject instances
//! //             // context.clear_render_objects();
//! //             // context.push_render_object(RenderObject { ... });
//! //         })
//! //         .add_system(Stage::Render, |world, context| {
//! //             // context.render_frame(&context.render_objects).unwrap();
//! //         });
//! //
//! //     app.run();
//! // }
//! ```
//!

#![warn(missing_docs)]

pub mod alloc_count;
pub mod app;
pub mod commands;
pub mod config;
pub mod dispatcher;
pub mod gi_streaming;
pub mod hlod_load;
pub mod hlod_system;
pub mod level_boot;
pub mod material_graph;
pub mod metrics;
pub mod nav_load;
pub mod net_plugin;
pub mod plugin;
pub mod prediction;
pub mod ragdoll_system;
pub mod reflection_probes;
pub mod replication;
pub mod script_world;
pub mod state;
pub mod time;
pub mod window;

pub use app::AppBuilder;
pub use commands::{SharedCommands, flush_commands};
pub use config::{EngineConfig, LightingMode};
pub use dispatcher::{
    Dispatcher, Stage, SystemHistoryEntry, SystemMeta, SystemTiming, access_compatible,
    parallel_layers,
};
pub use level_boot::{boot_navigation, boot_reflection_probes};
pub use material_graph::{GraphBinding, MaterialGraphBindings, MaterialGraphPlugin};
pub use metrics::{DEFAULT_WINDOW, MetricsSnapshot, SystemMetrics, WindowStats};
pub use nav_load::{insert_nav_from_path, load_nav_world};
pub use net_plugin::{NetMode, NetPlugin};
pub use plugin::{
    App, AudioPlugin, CorePlugin, NavPlugin, PhysicsPlugin, Plugin, RenderPlugin, ScriptWorldPlugin,
};
pub use prediction::{
    CharacterInputWire, INPUT_PACKET_MSG_ID, InputPacket, LocalPlayer, PREDICT_DT,
    PREDICTED_STATE_MSG_ID, PendingInput, PredictedStateMsg, PredictionClientState,
    PredictionServerState, prediction_client_system, prediction_server_system,
};
pub use reflection_probes::{
    ReflectionProbePlugin, SceneLightScene, mark_all_reflection_probes_dirty, probes_from_world,
    reflection_probe_apply_slice, reflection_probe_render_system,
};
pub use replication::{
    Remote, Replicate, ReplicationClientState, ReplicationServerState, ReplicationTypes,
    replication_interp_system, replication_receive_system, replication_send_system,
};
pub use state::{AppState, NextState, State, in_state};
pub use time::Time;
