//! Physics subsystem for the RedOx Engine based on rapier3d.

#![warn(missing_docs)]

pub mod character;
/// ECS components of the physics integration.
pub mod components;
/// Contact enter/exit events between solid colliders and physics materials.
pub mod contacts;
/// The `PhysicsContext` resource owning the rapier world.
pub mod context;
/// Convex hulls built from points, for shape casts and overlaps.
pub mod convex;
/// ECS `Joint` components reconciled with the physics world.
pub mod joint_component;
/// Joints between rigid bodies.
pub mod joints;
/// Named collision layers and their collision matrix, loaded from RON.
pub mod layer_config;
/// Convenience re-exports of the physics modules.
pub mod physics;
/// Ragdoll templates built from a skeleton, and spawning them as joined rigid bodies.
pub mod ragdoll;
/// Raycast requests and results.
pub mod raycast;
/// Shape casts, overlap queries and collision layers.
pub mod shapes;
/// ECS to rapier synchronisation and the fixed-step tick.
pub mod sync;
pub mod trigger;

pub use character::{
    CharacterGround, CharacterInput, CharacterState, move_character_controllers, step_character,
};
pub use components::{
    CharacterController, CharacterSettings, Collider, Kinematic, RigidBody, Trigger, Velocity,
};
pub use contacts::{
    CombineRule, ContactEnter, ContactEvent, ContactExit, ContactStay, PhysicsMaterial,
};
pub use context::{PhysicsContext, PhysicsError};
pub use convex::ConvexHull;
pub use joint_component::{Joint, JointLink, sync_joints};
pub use joints::{JointAxes, JointBroken, JointDesc, JointId, JointKind, JointMotor};
pub use layer_config::{LayerConfig, LayerConfigError};
pub use ragdoll::{
    RagdollBody, RagdollBone, RagdollError, RagdollHandle, RagdollJoint, RagdollJointKind,
    RagdollShape, RagdollTemplate, bone_world_from_body,
};
pub use rapier3d::prelude::{ColliderHandle, RigidBodyHandle};
pub use raycast::{RaycastRequest, RaycastResult, raycast_system};
pub use shapes::{ClosestPoint, CollisionLayers, QueryShape, ShapeHit};
pub use sync::{step_physics, sync_from_physics, sync_to_physics, tick_physics};
pub use trigger::{TriggerEnter, TriggerExit};
