//! The core ECS (Entity-Component System) module for RedOx Engine.
//!
//! This crate provides a high-performance archetype-based ECS implementation
//! with support for queries, events, hierarchies, and parallel iteration.
//!
//! # Tuple queries
//!
//! The query system supports fetching multiple components at once:
//!
//! ```rust,ignore
//! // Iterate over all entities that have both Position and Velocity
//! let q = Query::<(&Position, &Velocity)>::new();
//! for (pos, vel) in q.iter(&world) { ... }
//!
//! // Mutable fetches require exclusive world access
//! let q = Query::<(&Position, &mut Velocity), With<Player>>::new();
//! for (pos, vel) in q.iter_mut(&mut world) { ... }
//! ```

#![warn(missing_docs)]
#![warn(clippy::undocumented_unsafe_blocks)]

/// Archetype tables and typed column storage.
pub mod archetype;
pub mod commands;
/// Component trait and runtime component metadata.
pub mod component;
/// Entity handles and their allocator.
pub mod entity;
pub mod event;
/// Parent/child relations and transform propagation.
pub mod hierarchy;
/// Deferred lifecycle observers for component add/remove/set (F4-09).
pub mod observers;
/// Prefab v1 snapshots: capture and re-spawn entity subtrees (F4-10).
pub mod prefab;
pub mod query;
/// Side-storage relations between entities (F4-08).
pub mod relations;
/// Scratch buffers for hot paths: stack-first spans and ceiling-bounded pools (F12-06).
pub mod scratch;
/// Sparse (out-of-archetype) component storage.
pub mod sparse;
/// The `World`: entities, components and resources.
pub mod world;

pub use commands::{CommandQueue, Commands};
pub use component::{Component, Inactive};
pub use entity::{Entity, EntityAllocator};
pub use event::{EventReader, Events};
pub use hierarchy::{Children, Parent, set_parent, transform_hierarchy_system};
pub use observers::{ObsKind, ObserverHandler};
pub use prefab::{Prefab, PrefabCaptureError};
pub use query::filter::{Added, Changed};
pub use query::{NullFilter, With, Without};
pub use query::{ParallelQuery, Query, QueryData, QueryFilter, ReadOnlyQueryData};
pub use relations::{Relation, RelationDesc};
pub use scratch::{POOL_RETURN_CEILING_BYTES, ScratchSpan, VecPool};
pub use sparse::{Sparse, SparseSet, SparseStoreAny, SparseStores};
pub use world::{Bundle, World};

/// The current version of the `redox_ecs` crate.
pub const REDOX_ECS_VERSION: &str = env!("CARGO_PKG_VERSION");
