use crate::archetype::Archetype;
use crate::component::{Component, ComponentInfo};
use crate::entity::{Entity, EntityAllocator};
use crate::query::{NullFilter, Query, QueryData, QueryFilter};
use crate::relations::RelationStore;
use crate::sparse::{SparseSet, SparseStores, sparse_store_mut, sparse_store_ref};
use hashbrown::HashMap;
use std::any::{Any, TypeId};
use std::sync::Arc;

/// Callback run when a component is added to or removed from an entity.
pub type ComponentHook = Arc<dyn Fn(&mut World, Entity) + Send + Sync>;

/// Container of all entities, their components (grouped into archetypes) and singleton resources.
pub struct World {
    entities: EntityAllocator,
    pub(crate) entity_locations: HashMap<Entity, (usize, usize)>,
    pub(crate) archetypes: Vec<Archetype>,
    type_to_archetype: HashMap<Vec<TypeId>, usize>,

    /// Archetype-transition cache for additions:
    /// `(source archetype, added component)` → target archetype index.
    ///
    /// Archetypes are never removed or mutated in their component set, so a
    /// cached transition stays valid for the lifetime of the world and never
    /// needs invalidation.
    add_transitions: HashMap<(usize, TypeId), usize>,
    /// Same cache as `add_transitions`, for removals:
    /// `(source archetype, removed component)` → target archetype index.
    remove_transitions: HashMap<(usize, TypeId), usize>,
    /// `(from, to)` → component types moved during the migration, in source
    /// archetype order. For an addition this is every source type; for a
    /// removal it is every source type except the removed one. A given
    /// `(from, to)` pair can only be reached one way (the target differs
    /// from the source by exactly one type), so add/remove plans never clash.
    copy_plans: HashMap<(usize, usize), Arc<[TypeId]>>,
    /// Cache hits/misses across both transition caches. Plain `u64`s mutated
    /// only under `&mut World` keep `World: Sync` (shared `&World` iteration
    /// never touches them).
    transition_cache_hits: u64,
    transition_cache_misses: u64,

    // Хранилище глобальных ресурсов
    resources: HashMap<TypeId, Box<dyn Any + Send + Sync>>,

    /// Per-type sparse stores (see [`crate::sparse`]), keyed by the sparse
    /// component's `TypeId`. A type present here never lives in an archetype:
    /// every insertion routes to its set instead.
    pub(crate) sparse_stores: SparseStores,

    /// Per-kind side-storage relation tables (see [`crate::relations`]),
    /// keyed by the relation marker's `TypeId`.
    pub(crate) relations: HashMap<TypeId, RelationStore>,

    /// Hooks run after a component of the given type was added (including via spawn).
    pub(crate) on_add_hooks: HashMap<TypeId, Vec<ComponentHook>>,
    /// Hooks run just before a component of the given type is removed (the value is
    /// still readable), including when the entity is despawned.
    on_remove_hooks: HashMap<TypeId, Vec<ComponentHook>>,

    /// Deferred lifecycle observers (see [`crate::observers`]), keyed by
    /// component `TypeId`. Handlers never run inline; events queue here and
    /// are delivered at drain points by `flush_observers`.
    pub(crate) observers: HashMap<TypeId, crate::observers::ObserverEntry>,
    pub(crate) observer_queue:
        std::collections::VecDeque<(TypeId, crate::observers::ObsKind, Entity)>,
    pub(crate) draining_observers: bool,

    /// Clone glue per component type for prefab capture (see
    /// [`crate::prefab`]). Entries are only ever added.
    pub(crate) cloneables: HashMap<TypeId, crate::prefab::CloneGlueFn>,

    /// Monotonic counter bumped on every component mutation.
    pub(crate) change_tick: u32,
    /// Snapshot of `change_tick` at the start of the current frame.
    ///
    /// Set by [`World::begin_frame`]; `Changed<T>` / `Added<T>` filters compare
    /// row stamps against this value ("changed this frame").
    pub(crate) frame_tick: u32,
}

impl World {
    /// Creates an empty world.
    pub fn new() -> Self {
        Self {
            entities: EntityAllocator::new(),
            entity_locations: HashMap::new(),
            archetypes: Vec::new(),
            type_to_archetype: HashMap::new(),
            add_transitions: HashMap::new(),
            remove_transitions: HashMap::new(),
            copy_plans: HashMap::new(),
            transition_cache_hits: 0,
            transition_cache_misses: 0,
            resources: HashMap::new(),
            sparse_stores: HashMap::new(),
            relations: HashMap::new(),
            on_add_hooks: HashMap::new(),
            on_remove_hooks: HashMap::new(),
            observers: HashMap::new(),
            observer_queue: std::collections::VecDeque::new(),
            draining_observers: false,
            cloneables: HashMap::new(),
            change_tick: 1,
            frame_tick: 0,
        }
    }

    /// Marks the start of a new frame for change detection.
    ///
    /// Call once per frame before systems run; afterwards every mutation bumps
    /// `change_tick`, so `Changed<T>` matches exactly what was written this frame.
    pub fn begin_frame(&mut self) {
        self.frame_tick = self.change_tick;
    }

    /// Current global change tick.
    pub fn change_tick(&self) -> u32 {
        self.change_tick
    }

    /// Whether `entity` is currently alive in this world (despawned and
    /// stale-generation handles return `false`).
    pub fn is_alive(&self, entity: Entity) -> bool {
        self.entities.is_alive(entity)
    }

    #[inline]
    pub(crate) fn next_tick(&mut self) -> u32 {
        self.change_tick = self.change_tick.wrapping_add(1).max(1);
        self.change_tick
    }

    /// Runs `f` with a [`Commands`](crate::Commands) recorder and applies everything it
    /// recorded once `f` returns. Handy for systems that iterate with shared access and
    /// need to spawn or despawn afterwards.
    ///
    /// ```
    /// # use redox_ecs::World;
    /// let mut world = World::new();
    /// let e = world.with_commands(|_world, cmds| cmds.spawn((1u32,)));
    /// assert_eq!(world.get_component::<u32>(e), Some(&1));
    /// ```
    pub fn with_commands<R>(&mut self, f: impl FnOnce(&World, &mut crate::Commands<'_>) -> R) -> R {
        let mut queue = crate::CommandQueue::new();
        let result = {
            let mut commands = crate::Commands::new(self, &mut queue);
            f(self, &mut commands)
        };
        queue.apply(self);
        result
    }

    /// Reserves a new entity id. It owns no components until some are added.
    pub fn spawn(&mut self) -> Entity {
        self.entities.allocate()
    }

    // --- ДОСТУП К КОМПОНЕНТАМ ---
    /// Returns the entity's component of type `T`, if it has one.
    pub fn get_component<T: Component>(&self, entity: Entity) -> Option<&T> {
        let type_id = TypeId::of::<T>();
        if let Some(&(arch_idx, row)) = self.entity_locations.get(&entity) {
            let arch = &self.archetypes[arch_idx];
            if arch.table.has_component(type_id) {
                // SAFETY: `has_component` confirmed a column keyed by `TypeId::of::<T>()`, which
                // stores exactly `T` values with `T`'s alignment. `row` comes from
                // `entity_locations`, which is kept in sync with the table, so it is `< len`.
                // The `&self` borrow prevents any `&mut` access for the returned lifetime.
                unsafe {
                    let col = arch.table.columns.get(&type_id).expect(
                        "archetype of a located entity has a column for each of its components",
                    );
                    return Some(&*(col.get(row) as *const T));
                }
            }
        }
        // Sparse fallback (also covers entities with no archetype location at
        // all): the store is keyed by `TypeId::of::<T>()` and downcasts back
        // to `SparseSet<T>`, so `get` yields exactly a `&T` -- safe APIs only,
        // no unsafe needed on this path.
        sparse_store_ref::<T>(&self.sparse_stores)?.get(entity)
    }

    /// Returns the entity's component of type `T` mutably and stamps it as changed.
    pub fn get_component_mut<T: Component>(&mut self, entity: Entity) -> Option<&mut T> {
        // Sparse path first: a registered sparse type never lives in an
        // archetype, and its entity may have no archetype location at all.
        // Presence is checked through the shared store first, so a miss does
        // not bump the global tick; on a hit the tick is stamped into the set
        // (insertion tick untouched) alongside the `&mut`.
        if self.sparse_stores.contains_key(&TypeId::of::<T>()) {
            let present =
                sparse_store_ref::<T>(&self.sparse_stores).is_some_and(|set| set.contains(entity));
            if !present {
                return None;
            }
            let tick = self.next_tick();
            return sparse_store_mut::<T>(&mut self.sparse_stores)
                .and_then(|set| set.get_mut_with_tick(entity, tick));
        }
        let (arch_idx, row) = *self.entity_locations.get(&entity)?;
        let type_id = TypeId::of::<T>();
        let tick = self.next_tick();
        let arch = &mut self.archetypes[arch_idx];
        if !arch.table.has_component(type_id) {
            return None;
        }
        // SAFETY: as in `get_component` (column type is `T`, `row` in bounds); the
        // `&mut self` borrow guarantees the returned `&mut T` is the only live
        // reference to that element.
        unsafe {
            let col =
                arch.table.columns.get_mut(&type_id).expect(
                    "archetype of a located entity has a column for each of its components",
                );
            col.set_tick(row, tick);
            Some(&mut *(col.get(row) as *mut T))
        }
    }

    /// Stamps the entity's component `T` as written now, without handing out
    /// a reference to it.
    ///
    /// Useful when a component was mutated through a raw pointer or an
    /// interior-mutable wrapper and `get_component_mut` cannot be used.
    /// Returns `true` iff the entity currently has a `T` (only then is the
    /// global tick bumped).
    pub fn mark_changed<T: Component>(&mut self, entity: Entity) -> bool {
        let type_id = TypeId::of::<T>();
        // Sparse path: stamp the store tick (only bump the global tick on a hit).
        // Presence is probed through shared borrows first, so the `next_tick`
        // call below does not overlap the mutable store borrow.
        if self.sparse_stores.contains_key(&type_id) {
            let present =
                sparse_store_ref::<T>(&self.sparse_stores).is_some_and(|set| set.contains(entity));
            if !present {
                return false;
            }
            let tick = self.next_tick();
            let stamped = sparse_store_mut::<T>(&mut self.sparse_stores)
                .is_some_and(|set| set.set_tick(entity, tick));
            if stamped {
                self.enqueue_observer(type_id, crate::observers::ObsKind::Set, entity);
                self.flush_observers();
            }
            return stamped;
        }
        let Some(&(arch_idx, row)) = self.entity_locations.get(&entity) else {
            return false;
        };
        if !self.archetypes[arch_idx].table.has_component(type_id) {
            return false;
        }
        let tick = self.next_tick();
        let stamped = match self.archetypes[arch_idx].table.column_mut(type_id) {
            Some(col) => {
                // `set_tick` stamps the row and the column-level dirty summary.
                col.set_tick(row, tick);
                true
            }
            // `has_component` above confirmed the column exists.
            None => false,
        };
        if stamped {
            self.enqueue_observer(type_id, crate::observers::ObsKind::Set, entity);
            self.flush_observers();
        }
        stamped
    }

    /// Change stamp of the entity's component `T`, if it has one.
    pub fn component_tick<T: Component>(&self, entity: Entity) -> Option<u32> {
        if let Some(set) = sparse_store_ref::<T>(&self.sparse_stores) {
            return set.tick_of(entity);
        }
        let (arch_idx, row) = *self.entity_locations.get(&entity)?;
        self.archetypes[arch_idx]
            .table
            .column(TypeId::of::<T>())?
            .tick(row)
    }

    /// Insertion stamp of the entity's component `T`, if it has one.
    ///
    /// Overwriting `T` (via `add_component` on an existing component or
    /// `get_component_mut`) does not move this stamp.
    pub fn component_added_tick<T: Component>(&self, entity: Entity) -> Option<u32> {
        if let Some(set) = sparse_store_ref::<T>(&self.sparse_stores) {
            return set.added_tick_of(entity);
        }
        let (arch_idx, row) = *self.entity_locations.get(&entity)?;
        self.archetypes[arch_idx]
            .table
            .column(TypeId::of::<T>())?
            .added_tick(row)
    }

    /// `(hits, misses)` of the archetype-transition cache
    /// ([`World::add_component`] / [`World::remove_component`] migrations).
    ///
    /// Fresh-entity insertions and `spawn_bundle` do not involve a transition
    /// and are not counted.
    pub fn transition_cache_stats(&self) -> (u64, u64) {
        (self.transition_cache_hits, self.transition_cache_misses)
    }

    // --- SPARSE КОМПОНЕНТЫ ---

    /// Registers `T` as a sparse component stored outside archetypes (see
    /// [`crate::sparse`]).
    ///
    /// Returns `true` on first registration, `false` if `T` was already
    /// registered sparse. Once registered, every insertion of `T` (via
    /// [`Self::add_component`], including through `Commands`) routes to the
    /// sparse store, and `T` never appears in an archetype.
    ///
    /// # Panics
    /// If `T` is already present in any archetype: register sparse
    /// components before the first archetype insert of `T`.
    pub fn register_sparse<T: Component>(&mut self) -> bool {
        let type_id = TypeId::of::<T>();
        if self.sparse_stores.contains_key(&type_id) {
            return false;
        }
        assert!(
            !self
                .archetypes
                .iter()
                .any(|arch| arch.table.has_component(type_id)),
            "register_sparse: cannot register {} as sparse: it is already present in an archetype; register sparse before the first archetype insert of this type",
            std::any::type_name::<T>()
        );
        self.sparse_stores
            .insert(type_id, Box::new(SparseSet::<T>::default()));
        true
    }

    /// Returns `true` if `T` is registered as a sparse component.
    pub fn is_sparse<T: Component>(&self) -> bool {
        self.sparse_stores.contains_key(&TypeId::of::<T>())
    }

    /// Number of entities currently holding a sparse `T`.
    ///
    /// Returns `0` if `T` is not registered sparse.
    pub fn sparse_len<T: Component>(&self) -> usize {
        sparse_store_ref::<T>(&self.sparse_stores).map_or(0, |set| set.len())
    }

    /// Iterates over `(entity, &T)` for every entity holding a sparse `T`.
    ///
    /// Yields nothing if `T` is not registered sparse. Unlike queries, this
    /// also reaches entities that hold *only* sparse components (no archetype
    /// row), in dense storage order.
    pub fn iter_sparse<T: Component>(&self) -> impl Iterator<Item = (Entity, &T)> + '_ {
        sparse_store_ref::<T>(&self.sparse_stores)
            .into_iter()
            .flat_map(|set| set.iter())
    }

    // --- РЕСУРСЫ ---
    /// Inserts a resource, replacing any previous value of the same type.
    pub fn insert_resource<R: 'static + Send + Sync>(&mut self, resource: R) {
        self.resources.insert(TypeId::of::<R>(), Box::new(resource));
    }

    /// Returns the resource of type `R`, if present.
    pub fn get_resource<R: 'static + Send + Sync>(&self) -> Option<&R> {
        self.resources
            .get(&TypeId::of::<R>())
            .and_then(|boxed| boxed.downcast_ref::<R>())
    }

    /// Returns the resource of type `R` mutably, if present.
    pub fn get_resource_mut<R: 'static + Send + Sync>(&mut self) -> Option<&mut R> {
        self.resources
            .get_mut(&TypeId::of::<R>())
            .and_then(|boxed| boxed.downcast_mut::<R>())
    }

    /// Изымает ресурс из мира, передавая владение наружу (полезно для систем)
    pub fn remove_resource<R: 'static + Send + Sync>(&mut self) -> Option<R> {
        self.resources
            .remove(&TypeId::of::<R>())
            .and_then(|boxed| boxed.downcast::<R>().ok())
            .map(|r| *r)
    }

    // --- ДОБАВЛЕНИЕ/УДАЛЕНИЕ ---

    /// Spawns an entity with all components of `bundle` in one archetype step.
    ///
    /// Avoids the per-`add_component` archetype migration chain.
    pub fn spawn_bundle<B: Bundle>(&mut self, bundle: B) -> Entity {
        let entity = self.entities.allocate();
        self.spawn_bundle_at(entity, bundle);
        entity
    }

    /// The world's entity-id allocator (lock-free; ids can be reserved through `&World`).
    pub fn entity_allocator(&self) -> &EntityAllocator {
        &self.entities
    }

    /// Spawns `bundle` onto an id previously reserved from [`Self::entity_allocator`].
    pub(crate) fn spawn_bundle_at<B: Bundle>(&mut self, entity: Entity, bundle: B) {
        self.spawn_bundle_at_inner(entity, bundle);
        if !self.on_add_hooks.is_empty() {
            for info in B::component_infos() {
                self.run_hooks(true, info.type_id, entity);
            }
        }
        if !self.observers.is_empty() {
            for info in B::component_infos() {
                self.enqueue_observer(info.type_id, crate::observers::ObsKind::Added, entity);
            }
        }
        self.flush_observers();
    }

    fn spawn_bundle_at_inner<B: Bundle>(&mut self, entity: Entity, bundle: B) {
        let infos = B::component_infos();
        // Bundles push straight into archetype columns, bypassing sparse
        // routing -- a sparse type in a bundle would silently land in an
        // archetype. Reject that loudly instead (documented limitation):
        // spawn the dense components, then `add_component` the sparse one.
        for info in &infos {
            assert!(
                !self.sparse_stores.contains_key(&info.type_id),
                "spawn_bundle: {:?} is registered as a sparse component; bundles cannot carry sparse components -- spawn the dense components and add the sparse one with add_component instead",
                info.type_id
            );
        }
        let tick = self.next_tick();

        // `push_into` pushes one value per bundle element; a duplicate component type
        // would push two values into one column and desynchronise it from the entity
        // list (breaking the table invariant that the unsafe code relies on).
        assert!(
            infos
                .iter()
                .enumerate()
                .all(|(i, a)| infos[..i].iter().all(|b| b.type_id != a.type_id)),
            "bundle contains duplicate component types"
        );
        let target = self.find_or_create_archetype(infos);

        // SAFETY: `target` was created from `B::component_infos()`, so its table has a
        // column for every bundle component; `push_entity` is immediately followed by
        // `push_into`, which pushes exactly one value per bundle column.
        unsafe {
            let arch = &mut self.archetypes[target];
            arch.table.push_entity(entity);
            bundle.push_into(arch, tick);
        }

        let row = self.archetypes[target].table.row_count() - 1;
        self.entity_locations.insert(entity, (target, row));
    }

    /// Adds a component to the entity, or overwrites the existing one (dropping the old value).
    ///
    /// Runs the [`Self::on_add`] hooks for `T` when the entity did not have one before,
    /// and queues deferred observer events (Added for a first insert, Set for an
    /// overwrite) delivered before this call returns.
    pub fn add_component<T: Component>(&mut self, entity: Entity, component: T) {
        use crate::observers::ObsKind;
        let type_id = TypeId::of::<T>();
        let watch = !self.on_add_hooks.is_empty()
            || self.has_observers(type_id, ObsKind::Added)
            || self.has_observers(type_id, ObsKind::Set);
        let is_new = watch && !self.has_component_type(entity, type_id);
        self.add_component_inner(entity, component);
        if is_new {
            if !self.on_add_hooks.is_empty() {
                self.run_hooks(true, type_id, entity);
            }
            self.enqueue_observer(type_id, ObsKind::Added, entity);
        } else if watch {
            self.enqueue_observer(type_id, ObsKind::Set, entity);
        }
        self.flush_observers();
    }

    fn add_component_inner<T: Component>(&mut self, entity: Entity, component: T) {
        let component_info = ComponentInfo::of::<T>();

        // Sparse routing: a registered sparse type lives in its store, never
        // in an archetype (no migration, no entity location created). The
        // tick is taken before borrowing the store so the two `&mut`s do not
        // overlap; `insert` preserves the added tick on overwrite. The
        // `add_component` wrapper's `on_add` hooks (keyed on
        // `has_component_type`, sparse-aware) run on a first insert exactly
        // as on the archetype path.
        if self.sparse_stores.contains_key(&component_info.type_id) {
            let tick = self.next_tick();
            if let Some(set) = sparse_store_mut::<T>(&mut self.sparse_stores) {
                set.insert(entity, component, tick);
                return;
            }
            // Unreachable in practice (the set is keyed by this exact
            // `TypeId` at registration); fall through to the archetype path
            // with `component` still owned if downcasting ever failed.
        }

        let location = self.entity_locations.get(&entity).copied();

        // Overwrite in place when the entity already has `T`. Checking the
        // table directly avoids cloning the source archetype's infos on the
        // (common) migration path below.
        if let Some((arch_idx, row)) = location
            && self.archetypes[arch_idx]
                .table
                .has_component(component_info.type_id)
        {
            let tick = self.next_tick();
            // The new value's bytes are copied into the column, so the caller-side
            // value is wrapped in `ManuallyDrop` up front: if the old value's
            // destructor panics, unwinding must not drop the new value a second time.
            let mut component = std::mem::ManuallyDrop::new(component);
            // SAFETY: the column for `T` exists (checked above via
            // `has_component`) and `row` is the entity's live row. `ptr` points
            // to the local `component`, a valid `T` that cannot overlap column
            // storage; its ownership moves into the column and it is never
            // dropped here.
            unsafe {
                let table = &mut self.archetypes[arch_idx].table;
                if let Some(col) = table.column_mut(component_info.type_id) {
                    let ptr = &*component as *const T as *const u8;
                    col.replace(row, ptr, tick);
                } else {
                    // No such column (cannot happen: `has_component` above
                    // confirmed it): the value was not moved, so drop it
                    // normally.
                    std::mem::ManuallyDrop::drop(&mut component);
                }
            }
            return;
        }

        // Resolve the target archetype and the copy plan (source types moved,
        // in source order). For a located entity this goes through the
        // transition cache: a hit skips the infos clone, the sort and the
        // `type_to_archetype` hash lookup entirely.
        let (target_arch_idx, copy_plan): (usize, Arc<[TypeId]>) =
            if let Some((old_arch_idx, _)) = location {
                if let Some(target) = self
                    .add_transitions
                    .get(&(old_arch_idx, component_info.type_id))
                    .copied()
                {
                    self.transition_cache_hits += 1;
                    let plan = self
                        .copy_plans
                        .get(&(old_arch_idx, target))
                        .expect("add transition cache and copy-plan cache are written together")
                        .clone();
                    debug_assert_eq!(
                        plan.len() + 1,
                        self.archetypes[target].component_infos.len(),
                        "cached add plan must move every source component"
                    );
                    (target, plan)
                } else {
                    self.transition_cache_misses += 1;
                    let mut new_infos = self.archetypes[old_arch_idx].component_infos.clone();
                    let plan: Vec<TypeId> = new_infos.iter().map(|i| i.type_id).collect();
                    new_infos.push(component_info);
                    let target = self.find_or_create_archetype(new_infos);
                    self.add_transitions
                        .insert((old_arch_idx, component_info.type_id), target);
                    self.copy_plans
                        .insert((old_arch_idx, target), Arc::from(plan.as_slice()));
                    (target, Arc::from(plan.as_slice()))
                }
            } else {
                // Fresh entity (reserved id, no location): direct creation, no
                // transition and no cache accounting.
                let target = self.find_or_create_archetype(vec![component_info]);
                (target, Arc::from([] as [TypeId; 0]))
            };
        let tick = self.next_tick();

        // SAFETY:
        // - `old_arch_idx != target_arch_idx` (the target has one more component type),
        //   and no archetype is pushed after `find_or_create_archetype`/the cache
        //   lookup, so the two `&mut` derived from `archetypes_ptr` are to distinct,
        //   valid elements.
        // - `old_row` is the entity's live row; the copy plan lists exactly the
        //   source archetype's types (in source order) and every source column
        //   exists in the new archetype (superset), so each
        //   `get_component_ptr(..).expect(..)` succeeds (on a cache hit the
        //   plan is the clone of the plan built from the source archetype when
        //   the transition was cached; archetype component sets are immutable,
        //   so it still lists exactly the source types) and each copied value's
        //   ownership moves to the new table. The old row is then removed with
        //   `drop = false`, so nothing is dropped twice.
        // - `component` is a valid `T` pushed into the target's `T` column and
        //   then forgotten, transferring ownership. Source and destination are
        //   separate allocations, so copies never overlap.
        // - `copy_plan` is an owned clone taken before this block, so iterating
        //   it does not borrow `self` while the archetypes are accessed through
        //   the raw pointer.
        unsafe {
            if let Some((old_arch_idx, old_row)) = location {
                let archetypes_ptr = self.archetypes.as_mut_ptr();
                let old_arch = &mut *archetypes_ptr.add(old_arch_idx);
                let new_arch = &mut *archetypes_ptr.add(target_arch_idx);

                new_arch.table.push_entity(entity);

                for &type_id in copy_plan.iter() {
                    let src_ptr = old_arch
                        .table
                        .get_component_ptr(type_id, old_row)
                        .expect("the old archetype holds every component being migrated");
                    // Migrated values keep their source stamps: only the newly
                    // added component counts as written/added this tick.
                    let (changed_tick, added_tick) = old_arch
                        .table
                        .column(type_id)
                        .map(|col| {
                            let changed = col.tick(old_row).unwrap_or(0);
                            (changed, col.added_tick(old_row).unwrap_or(changed))
                        })
                        .expect("the old archetype holds every component being migrated");
                    new_arch
                        .table
                        .push_component_raw_with_ticks(type_id, src_ptr, changed_tick, added_tick);
                }

                if let Some(moved_entity) = old_arch.table.swap_remove(old_row, false) {
                    self.entity_locations
                        .insert(moved_entity, (old_arch_idx, old_row));
                }
            } else {
                self.archetypes[target_arch_idx].table.push_entity(entity);
            }

            let new_arch = &mut self.archetypes[target_arch_idx];
            let ptr = &component as *const T as *const u8;
            new_arch
                .table
                .push_component_raw(component_info.type_id, ptr, tick);
            std::mem::forget(component);
        }

        let new_row = self.archetypes[target_arch_idx].table.row_count() - 1;
        self.entity_locations
            .insert(entity, (target_arch_idx, new_row));
    }

    /// Removes (and drops) the entity's component of type `T`. Returns `false` when it had none.
    ///
    /// Runs the [`Self::on_remove`] hooks for `T` first, while the value is still readable.
    pub fn remove_component<T: Component>(&mut self, entity: Entity) -> bool {
        let type_id = TypeId::of::<T>();
        if self.has_component_type(entity, type_id) && !self.on_remove_hooks.is_empty() {
            self.run_hooks(false, type_id, entity);
        }
        let removed = self.remove_component_inner::<T>(entity);
        if removed {
            self.enqueue_observer(type_id, crate::observers::ObsKind::Removed, entity);
        }
        self.flush_observers();
        removed
    }

    fn remove_component_inner<T: Component>(&mut self, entity: Entity) -> bool {
        // Логика удаления
        let component_info = ComponentInfo::of::<T>();

        // Sparse routing: drop the value from its store. The `remove_component`
        // wrapper has already run any `on_remove` hooks (via the sparse-aware
        // `has_component_type`) while the value is still readable, exactly as
        // on the archetype path. Unlike removing an entity's last dense
        // component, this never despawns the entity.
        if let Some(set) = sparse_store_mut::<T>(&mut self.sparse_stores) {
            return set.remove(entity).is_some();
        }

        let location = match self.entity_locations.get(&entity).copied() {
            Some(loc) => loc,
            None => return false,
        };
        let (arch_idx, row) = location;

        if !self.archetypes[arch_idx]
            .table
            .has_component(component_info.type_id)
        {
            return false;
        }

        // Removing the entity's last component despawns it (existing
        // semantics): keep that path uncached rather than migrating into an
        // empty archetype. `has_component` above plus a single-component
        // source archetype means that one component is `T`.
        if self.archetypes[arch_idx].component_infos.len() == 1 {
            self.despawn_inner(entity);
            return true;
        }

        // Resolve target + copy plan through the transition cache, as in
        // `add_component_inner`. On a miss the plan is the source types minus
        // `T`, in source order.
        let (target_arch_idx, copy_plan): (usize, Arc<[TypeId]>) = if let Some(target) = self
            .remove_transitions
            .get(&(arch_idx, component_info.type_id))
            .copied()
        {
            self.transition_cache_hits += 1;
            let plan = self
                .copy_plans
                .get(&(arch_idx, target))
                .expect("remove transition cache and copy-plan cache are written together")
                .clone();
            debug_assert_eq!(
                plan.len() + 1,
                self.archetypes[arch_idx].component_infos.len(),
                "cached remove plan must move every source component except the removed one"
            );
            (target, plan)
        } else {
            self.transition_cache_misses += 1;
            let old_infos = self.archetypes[arch_idx].component_infos.clone();
            let plan: Vec<TypeId> = old_infos
                .iter()
                .filter(|info| info.type_id != component_info.type_id)
                .map(|info| info.type_id)
                .collect();
            let new_infos: Vec<_> = old_infos
                .into_iter()
                .filter(|info| info.type_id != component_info.type_id)
                .collect();
            let target = self.find_or_create_archetype(new_infos);
            self.remove_transitions
                .insert((arch_idx, component_info.type_id), target);
            self.copy_plans
                .insert((arch_idx, target), Arc::from(plan.as_slice()));
            (target, Arc::from(plan.as_slice()))
        };
        let _tick = self.next_tick();

        // SAFETY: `arch_idx != target_arch_idx` (target lacks `T`) and both are valid
        // indices with no reallocation of `archetypes` in between (the cache lookup
        // above may clone the plan but never pushes an archetype), so the two `&mut`
        // are to distinct elements. `row` is the entity's live row; the copy plan
        // lists exactly the target archetype's types — a subset of the old one's, in
        // source order — so every moved component exists at `row` (the previous
        // code's defensive `if let Some(...)` on `get_component_ptr` is upgraded to
        // an `expect`, since the plan is built from the source archetype itself
        // (on a cache hit it is the clone of that same plan, cached together
        // with the transition; archetype component sets are immutable).
        // Moved values transfer ownership to the new table and the old row is
        // removed with `drop = false` (no double drop).
        // The removed `T` is read out first and dropped after the tables are
        // consistent again, so a panicking destructor cannot corrupt storage.
        // `copy_plan` is an owned clone taken before this block, so iterating it
        // does not borrow `self` while the archetypes are accessed through the
        // raw pointer.
        let removed = unsafe {
            let archetypes_ptr = self.archetypes.as_mut_ptr();
            let old_arch = &mut *archetypes_ptr.add(arch_idx);
            let new_arch = &mut *archetypes_ptr.add(target_arch_idx);

            new_arch.table.push_entity(entity);

            for &type_id in copy_plan.iter() {
                let src_ptr = old_arch
                    .table
                    .get_component_ptr(type_id, row)
                    .expect("the old archetype holds every component being migrated");
                // Migrated values keep their source stamps (see the add path).
                let (changed_tick, added_tick) = old_arch
                    .table
                    .column(type_id)
                    .map(|col| {
                        let changed = col.tick(row).unwrap_or(0);
                        (changed, col.added_tick(row).unwrap_or(changed))
                    })
                    .expect("the old archetype holds every component being migrated");
                new_arch
                    .table
                    .push_component_raw_with_ticks(type_id, src_ptr, changed_tick, added_tick);
            }

            let removed = old_arch
                .table
                .get_component_ptr(component_info.type_id, row)
                .map(|p| std::ptr::read(p as *const T));
            if let Some(moved_entity) = old_arch.table.swap_remove(row, false) {
                self.entity_locations.insert(moved_entity, (arch_idx, row));
            }
            removed
        };

        let new_row = self.archetypes[target_arch_idx].table.row_count() - 1;
        self.entity_locations
            .insert(entity, (target_arch_idx, new_row));
        drop(removed);
        true
    }

    /// Despawns the entity, dropping all its components. Stale handles are ignored.
    ///
    /// Runs the [`Self::on_remove`] hooks for every hooked component the entity has.
    ///
    /// Relations (see [`crate::relations`]): cascade victims reachable via
    /// enabled [`RelationDesc`](crate::relations::RelationDesc) directions are
    /// collected up front (transitively, cycle-safe) and despawned along with
    /// the root; every edge touching a despawned entity is removed. Removing
    /// an entity's *last* component also removes its edges (via
    /// `despawn_inner`) but does not cascade.
    pub fn despawn(&mut self, entity: Entity) {
        // Victims are the transitive closure over the intact graph; each is
        // then despawned without re-entering cascade resolution (a victim's
        // own cascade would revisit the still-alive root and recurse forever
        // on cyclic graphs).
        let victims = self.relation_cascade_victims(entity);
        self.despawn_one(entity);
        for victim in victims {
            self.despawn_one(victim);
        }
        self.flush_observers();
    }

    /// Despawns exactly one entity: `on_remove` hooks, then storage cleanup.
    fn despawn_one(&mut self, entity: Entity) {
        // Hierarchy contract: children are detached (not cascaded) so they
        // never keep a `Parent` pointing at a dead entity.
        crate::hierarchy::detach_children(self, entity);
        if !self.on_remove_hooks.is_empty() {
            let types: Vec<TypeId> = self.on_remove_hooks.keys().copied().collect();
            for type_id in types {
                if self.has_component_type(entity, type_id) {
                    self.run_hooks(false, type_id, entity);
                }
            }
        }
        if !self.observers.is_empty() {
            let types: Vec<TypeId> = self.observers.keys().copied().collect();
            for type_id in types {
                if self.has_component_type(entity, type_id) {
                    self.enqueue_observer(type_id, crate::observers::ObsKind::Removed, entity);
                }
            }
        }
        self.despawn_inner(entity);
    }

    fn despawn_inner(&mut self, entity: Entity) {
        // Relation edges touching the entity die with it, on every path.
        self.cleanup_entity_relations(entity);
        let had_location = self.entity_locations.contains_key(&entity);
        if let Some((arch_idx, row)) = self.entity_locations.remove(&entity) {
            // SAFETY: `(arch_idx, row)` was just removed from `entity_locations`, which
            // always names a live row of that archetype, so `row < row_count()`.
            // `drop = true` drops each component once; the row is then gone.
            unsafe {
                let arch = &mut self.archetypes[arch_idx];
                if let Some(moved_entity) = arch.table.swap_remove(row, true) {
                    self.entity_locations.insert(moved_entity, (arch_idx, row));
                }
            }
            self.entities.deallocate(entity);
        }
        // Sparse values are dropped after the archetype row, across every
        // registered store. An entity holding only sparse components has no
        // archetype row; removing its sparse values still counts as a despawn
        // for id-recycling purposes (a bare id with no values keeps the
        // historical no-op behaviour, and a stale handle matches no store
        // entry because stores are keyed by full `Entity`).
        let mut removed_sparse = false;
        for store in self.sparse_stores.values_mut() {
            if store.remove_entity(entity) {
                removed_sparse = true;
            }
        }
        if !had_location && removed_sparse {
            self.entities.deallocate(entity);
        }
    }

    /// Registers `hook` to run after a `T` is added to an entity (spawn included).
    ///
    /// Overwriting an existing `T` does not count as an addition.
    pub fn on_add<T: Component>(
        &mut self,
        hook: impl Fn(&mut World, Entity) + Send + Sync + 'static,
    ) {
        self.on_add_hooks
            .entry(TypeId::of::<T>())
            .or_default()
            .push(Arc::new(hook));
    }

    /// Registers `hook` to run just before a `T` is removed from an entity, either by
    /// [`Self::remove_component`] or because the entity is despawned. The component can
    /// still be read inside the hook.
    pub fn on_remove<T: Component>(
        &mut self,
        hook: impl Fn(&mut World, Entity) + Send + Sync + 'static,
    ) {
        self.on_remove_hooks
            .entry(TypeId::of::<T>())
            .or_default()
            .push(Arc::new(hook));
    }

    fn has_component_type(&self, entity: Entity, type_id: TypeId) -> bool {
        let in_archetype = self
            .entity_locations
            .get(&entity)
            .is_some_and(|&(arch, _)| self.archetypes[arch].table.has_component(type_id));
        in_archetype
            || self
                .sparse_stores
                .get(&type_id)
                .is_some_and(|store| store.contains(entity))
    }

    pub(crate) fn run_hooks(&mut self, added: bool, type_id: TypeId, entity: Entity) {
        let map = if added {
            &self.on_add_hooks
        } else {
            &self.on_remove_hooks
        };
        let Some(hooks) = map.get(&type_id).cloned() else {
            return;
        };
        for hook in hooks {
            hook(self, entity);
        }
    }

    pub(crate) fn find_or_create_archetype(&mut self, infos: Vec<ComponentInfo>) -> usize {
        let mut types: Vec<_> = infos.iter().map(|i| i.type_id).collect();
        types.sort();

        if let Some(&id) = self.type_to_archetype.get(&types) {
            id
        } else {
            let id = self.archetypes.len();
            self.archetypes.push(Archetype::new(id, infos));
            self.type_to_archetype.insert(types, id);
            id
        }
    }

    /// Iterates over every entity that currently has components.
    pub fn all_entities(&self) -> impl Iterator<Item = Entity> + '_ {
        self.archetypes
            .iter()
            .flat_map(|arch| arch.table.entities().iter().copied())
    }

    /// Iterates over all archetypes, yielding for each:
    /// - the archetype index
    /// - the sorted slice of [`TypeId`]s that define the archetype
    /// - the slice of [`Entity`]s stored in that archetype
    ///
    /// Useful for building debug / inspector UIs.
    pub fn archetype_iter(&self) -> impl Iterator<Item = (usize, &[TypeId], &[Entity])> + '_ {
        self.archetypes
            .iter()
            .enumerate()
            .map(|(i, arch)| (i, arch.component_types(), arch.entities()))
    }

    /// Number of active archetypes.
    pub fn archetype_count(&self) -> usize {
        self.archetypes.len()
    }

    // --- QUERIES ---

    /// Creates a query for the given [`QueryData`] type.
    ///
    /// # Example
    /// ```rust,ignore
    /// // Read-only fetches iterate with a shared world borrow
    /// for pos in world.query::<&Position>().iter(&world) { ... }
    ///
    /// // Mutable fetches require exclusive access
    /// for (pos, vel) in world.query::<(&Position, &mut Velocity)>().iter_mut(&mut world) { ... }
    /// ```
    #[inline]
    pub fn query<Q: QueryData>(&self) -> Query<Q, NullFilter> {
        Query::new()
    }

    /// Creates a filtered query for the given [`QueryData`] and [`QueryFilter`] types.
    ///
    /// # Example
    /// ```rust,ignore
    /// for (pos, vel) in world.query_filtered::<(&Position, &Velocity), With<Player>>().iter(&world) { ... }
    /// ```
    #[inline]
    pub fn query_filtered<Q: QueryData, F: QueryFilter>(&self) -> Query<Q, F> {
        Query::new()
    }
}

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Bundles – spawn an entity with many components in one archetype transition
// ---------------------------------------------------------------------------

/// A fixed-size collection of components that can be spawned together.
///
/// Implemented via macro for tuples up to 8 elements.
pub trait Bundle {
    /// Metadata for every component in the bundle (order-stable).
    fn component_infos() -> Vec<ComponentInfo>;

    /// Pushes every component into the archetype's current last row.
    ///
    /// # Safety
    /// The archetype's table must have had an entity pushed (with no components yet
    /// for that row) and must contain a column for every component of this bundle,
    /// with each bundle component type appearing at most once. Ownership of all
    /// components moves into the archetype.
    unsafe fn push_into(self, archetype: &mut Archetype, tick: u32);
}

impl Bundle for () {
    fn component_infos() -> Vec<ComponentInfo> {
        Vec::new()
    }

    /// # Safety
    /// No requirements: an empty bundle touches nothing.
    unsafe fn push_into(self, _archetype: &mut Archetype, _tick: u32) {}
}

macro_rules! impl_bundle {
    ($( $name:ident : $idx:tt ),+) => {
        #[allow(non_snake_case)]
        impl<$($name: Component),+> Bundle for ($($name,)+) {
            fn component_infos() -> Vec<ComponentInfo> {
                vec![ $( ComponentInfo::of::<$name>(), )+ ]
            }

            /// # Safety
            /// See [`Bundle::push_into`].
            unsafe fn push_into(self, archetype: &mut Archetype, tick: u32) {
                $(
                    let value = self.$idx;
                    let ptr = &value as *const $name as *const u8;
                    // SAFETY: archetype's table has a column for every bundle
                    // component (guaranteed by `component_infos`) and a freshly
                    // pushed entity row; `ptr` points to the local `value`, a valid
                    // component whose ownership moves into the column and which is
                    // forgotten immediately below.
                    unsafe {
                        archetype.table.push_component_raw(TypeId::of::<$name>(), ptr, tick);
                    }
                    std::mem::forget(value);
                )+
            }
        }
    };
}

impl_bundle!(A:0);
impl_bundle!(A:0, B:1);
impl_bundle!(A:0, B:1, C:2);
impl_bundle!(A:0, B:1, C:2, D:3);
impl_bundle!(A:0, B:1, C:2, D:3, E:4);
impl_bundle!(A:0, B:1, C:2, D:3, E:4, F:5);
impl_bundle!(A:0, B:1, C:2, D:3, E:4, F:5, G:6);
impl_bundle!(A:0, B:1, C:2, D:3, E:4, F:5, G:6, H:7);

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, PartialEq)]
    struct CompA(i32);

    #[derive(Debug, Clone, PartialEq)]
    struct CompB(f32);

    #[test]
    fn test_archetype_migration_preserves_components() {
        let mut world = World::new();
        let entity = world.spawn();

        world.add_component(entity, CompA(42));
        world.add_component(entity, CompB(2.5));

        assert_eq!(world.get_component::<CompA>(entity).unwrap().0, 42);
        assert_eq!(world.get_component::<CompB>(entity).unwrap().0, 2.5);
    }
}
