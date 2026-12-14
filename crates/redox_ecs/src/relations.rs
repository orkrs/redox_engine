//! Side-storage relations between entities (F4-08, gate D4).
//!
//! A relation is a typed directed edge `source -> target` stored outside
//! archetypes: one [`RelationStore`] per marker type `R`, with a forward
//! index (source -> targets) and a reverse index (target -> sources).
//! Side storage keeps archetypes unfragmented — an entity with many
//! relations lives in exactly one archetype — at the price of an O(edges)
//! table lookup per query instead of a column scan. Pairs-in-archetype
//! (Flecs-style `(Relation, Target)` components) remain available later for
//! individually profiled hot relations; see ADR 0010.
//!
//! ```rust,ignore
//! struct ChildOf;
//! world.register_relation::<ChildOf>(RelationDesc {
//!     cascade_target_deletes_sources: true,
//!     ..Default::default()
//! });
//! world.add_relation::<ChildOf>(child, parent);
//! assert_eq!(world.relations_of::<ChildOf>(child), &[parent]);
//! assert_eq!(world.sources_of::<ChildOf>(parent), &[child]);
//! world.despawn(parent); // cascades: child is despawned too
//! ```
//!
//! Edges are *not* validated against entity liveness: an edge may reference
//! a reserved-but-componentless entity (e.g. fresh from [`World::spawn`]).
//! Edges are removed when either endpoint is despawned through
//! [`World::despawn`]/component removal; edges pointing at handles the
//! caller fabricated are the caller's responsibility.

use crate::entity::Entity;
use crate::world::World;
use hashbrown::{HashMap, HashSet};
use std::any::TypeId;

/// Marker trait for relation types. Any `'static + Send + Sync` type can tag
/// a relation kind (unit structs are idiomatic: `struct ChildOf;`).
pub trait Relation: 'static + Send + Sync {}

impl<T: 'static + Send + Sync> Relation for T {}

/// Cascade policy of a relation kind, applied by [`World::despawn`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RelationDesc {
    /// Despawning a source also despawns its targets (edges followed
    /// forward), transitively.
    pub cascade_source_deletes_targets: bool,
    /// Despawning a target also despawns its sources (edges followed
    /// backward), transitively. The classic parent->child cleanup:
    /// `ChildOf` with `cascade_target_deletes_sources` despawns children
    /// when the parent goes away.
    pub cascade_target_deletes_sources: bool,
}

/// Per-kind edge tables: forward and reverse indexes kept in sync.
pub(crate) struct RelationStore {
    pub desc: RelationDesc,
    /// source -> targets (insertion order, deduplicated).
    pub forward: HashMap<Entity, Vec<Entity>>,
    /// target -> sources (mirror of `forward`).
    pub reverse: HashMap<Entity, Vec<Entity>>,
    len: usize,
}

impl RelationStore {
    fn new(desc: RelationDesc) -> Self {
        Self {
            desc,
            forward: HashMap::new(),
            reverse: HashMap::new(),
            len: 0,
        }
    }

    fn add(&mut self, src: Entity, dst: Entity) -> bool {
        let targets = self.forward.entry(src).or_default();
        if targets.contains(&dst) {
            return false;
        }
        targets.push(dst);
        self.reverse.entry(dst).or_default().push(src);
        self.len += 1;
        true
    }

    fn remove(&mut self, src: Entity, dst: Entity) -> bool {
        let Some(targets) = self.forward.get_mut(&src) else {
            return false;
        };
        let Some(pos) = targets.iter().position(|&t| t == dst) else {
            return false;
        };
        targets.swap_remove(pos);
        if targets.is_empty() {
            self.forward.remove(&src);
        }
        if let Some(sources) = self.reverse.get_mut(&dst) {
            if let Some(pos) = sources.iter().position(|&s| s == src) {
                sources.swap_remove(pos);
            }
            if sources.is_empty() {
                self.reverse.remove(&dst);
            }
        }
        self.len -= 1;
        true
    }

    /// Removes every edge touching `entity` (as source or target).
    fn remove_entity_edges(&mut self, entity: Entity) {
        if let Some(targets) = self.forward.remove(&entity) {
            self.len -= targets.len();
            for dst in targets {
                if let Some(sources) = self.reverse.get_mut(&dst) {
                    if let Some(pos) = sources.iter().position(|&s| s == entity) {
                        sources.swap_remove(pos);
                    }
                    if sources.is_empty() {
                        self.reverse.remove(&dst);
                    }
                }
            }
        }
        if let Some(sources) = self.reverse.remove(&entity) {
            self.len -= sources.len();
            for src in sources {
                let became_empty = match self.forward.get_mut(&src) {
                    Some(targets) => {
                        if let Some(pos) = targets.iter().position(|&t| t == entity) {
                            targets.swap_remove(pos);
                        }
                        targets.is_empty()
                    }
                    None => false,
                };
                if became_empty {
                    self.forward.remove(&src);
                }
            }
        }
    }

    fn clear_source(&mut self, src: Entity) -> usize {
        let Some(targets) = self.forward.remove(&src) else {
            return 0;
        };
        let removed = targets.len();
        self.len -= removed;
        for dst in targets {
            if let Some(sources) = self.reverse.get_mut(&dst) {
                if let Some(pos) = sources.iter().position(|&s| s == src) {
                    sources.swap_remove(pos);
                }
                if sources.is_empty() {
                    self.reverse.remove(&dst);
                }
            }
        }
        removed
    }
}

/// Shared empty slice for unregistered lookups.
static EMPTY: &[Entity] = &[];

impl World {
    /// Registers relation kind `R` with a cascade policy. Returns `false`
    /// when `R` was already registered (the existing policy is kept).
    pub fn register_relation<R: Relation>(&mut self, desc: RelationDesc) -> bool {
        let type_id = TypeId::of::<R>();
        if self.relations.contains_key(&type_id) {
            return false;
        }
        self.relations.insert(type_id, RelationStore::new(desc));
        true
    }

    /// The cascade policy of `R`, or `None` when unregistered.
    pub fn relation_desc<R: Relation>(&self) -> Option<RelationDesc> {
        self.relations.get(&TypeId::of::<R>()).map(|s| s.desc)
    }

    /// Adds edge `src -> dst` of kind `R` (auto-registers `R` with a default
    /// no-cascade policy when absent). Returns `true` when the edge is new;
    /// duplicates are deduplicated.
    pub fn add_relation<R: Relation>(&mut self, src: Entity, dst: Entity) -> bool {
        let store = self
            .relations
            .entry(TypeId::of::<R>())
            .or_insert_with(|| RelationStore::new(RelationDesc::default()));
        store.add(src, dst)
    }

    /// Removes edge `src -> dst` of kind `R`. Returns `false` when absent
    /// (including when `R` was never registered).
    pub fn remove_relation<R: Relation>(&mut self, src: Entity, dst: Entity) -> bool {
        match self.relations.get_mut(&TypeId::of::<R>()) {
            Some(store) => store.remove(src, dst),
            None => false,
        }
    }

    /// Targets of `src` under `R`, in insertion order (empty when none).
    pub fn relations_of<R: Relation>(&self, src: Entity) -> &[Entity] {
        self.relations
            .get(&TypeId::of::<R>())
            .and_then(|s| s.forward.get(&src))
            .map(|v| v.as_slice())
            .unwrap_or(EMPTY)
    }

    /// Sources pointing at `dst` under `R` (reverse index).
    pub fn sources_of<R: Relation>(&self, dst: Entity) -> &[Entity] {
        self.relations
            .get(&TypeId::of::<R>())
            .and_then(|s| s.reverse.get(&dst))
            .map(|v| v.as_slice())
            .unwrap_or(EMPTY)
    }

    /// Whether edge `src -> dst` of kind `R` exists.
    pub fn has_relation<R: Relation>(&self, src: Entity, dst: Entity) -> bool {
        self.relations_of::<R>(src).contains(&dst)
    }

    /// Number of edges of kind `R` (0 when unregistered).
    pub fn relation_count<R: Relation>(&self) -> usize {
        self.relations.get(&TypeId::of::<R>()).map_or(0, |s| s.len)
    }

    /// Removes every outgoing edge of `src` under `R`; returns how many
    /// edges were removed.
    pub fn clear_relations<R: Relation>(&mut self, src: Entity) -> usize {
        match self.relations.get_mut(&TypeId::of::<R>()) {
            Some(store) => store.clear_source(src),
            None => 0,
        }
    }

    /// Collects cascade victims for despawning `root`: every entity reachable
    /// by following enabled cascade directions, in BFS/DFS order, excluding
    /// `root` itself. Cycle-safe (visited set).
    pub(crate) fn relation_cascade_victims(&self, root: Entity) -> Vec<Entity> {
        if self.relations.is_empty() {
            return Vec::new();
        }
        let mut victims = Vec::new();
        let mut seen: HashSet<Entity> = HashSet::new();
        seen.insert(root);
        let mut stack = vec![root];
        while let Some(entity) = stack.pop() {
            for store in self.relations.values() {
                if store.desc.cascade_source_deletes_targets {
                    if let Some(targets) = store.forward.get(&entity) {
                        for &target in targets {
                            if seen.insert(target) {
                                victims.push(target);
                                stack.push(target);
                            }
                        }
                    }
                }
                if store.desc.cascade_target_deletes_sources {
                    if let Some(sources) = store.reverse.get(&entity) {
                        for &source in sources {
                            if seen.insert(source) {
                                victims.push(source);
                                stack.push(source);
                            }
                        }
                    }
                }
            }
        }
        victims
    }

    /// Drops every edge touching `entity` in every store. Called from
    /// `despawn_inner` so all despawn paths (public despawn, last-component
    /// removal) clean up.
    pub(crate) fn cleanup_entity_relations(&mut self, entity: Entity) {
        for store in self.relations.values_mut() {
            store.remove_entity_edges(entity);
        }
    }
}
