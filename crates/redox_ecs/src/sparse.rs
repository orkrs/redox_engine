//! Sparse (out-of-archetype) component storage.
//!
//! A *sparse* component type is registered once with
//! [`World::register_sparse`](crate::World::register_sparse) and then lives in
//! a per-type [`SparseSet`] instead of archetype columns. This is useful for
//! rare components carried by only a handful of entities: adding or removing
//! one costs a hash-map / dense-vec update instead of an archetype migration,
//! and the common archetypes never grow a mostly-empty column for it.
//!
//! ```rust,ignore
//! world.register_sparse::<Rare>();
//! world.add_component(entity, Rare(42));
//! if let Some(rare) = world.get_component::<Rare>(entity) { /* ... */ }
//! for (pos, rare) in world.query::<(&Position, Sparse<&Rare>)>().iter(&world) { /* ... */ }
//! ```
//!
//! Caveats:
//! - A sparse type must be registered **before** it is inserted into any
//!   archetype; registering a type that already lives in an archetype panics.
//!   Conversely, once registered, every insertion routes to the sparse store,
//!   so the type never appears in an archetype.
//! - Sparse fetches work on the sequential iterators only
//!   ([`Query::iter`](crate::query::iter::Query::iter) /
//!   [`Query::iter_mut`](crate::query::iter::Query::iter_mut), which pass the
//!   stores to `fetch_with_sparse` / `fetch_mut_with_sparse`). Parallel
//!   iteration goes through the archetype-only `fetch`, so
//!   [`Sparse`] fetches panic there with a clear message.
//! - `Changed<T>` / `Added<T>` / `With<T>` / `Without<T>` filters are
//!   archetype-based and do not see sparse storage. Use
//!   [`World::component_tick`](crate::World::component_tick) /
//!   `component_added_tick` for sparse change checks instead.
//! - Bundles cannot carry sparse types: `spawn_bundle` panics if a bundle type
//!   is registered sparse. Spawn the dense components, then
//!   [`World::add_component`](crate::World::add_component) the sparse one.
//! - Query iteration is driven by archetype rows, so an entity that has
//!   *only* sparse components (no dense component at all) has no archetype
//!   row and is not visited by queries (nor by `World::all_entities`). It is
//!   reachable through `get_component` / `iter_sparse`.

use crate::archetype::Archetype;
use crate::component::Component;
use crate::entity::Entity;
use crate::query::{QueryData, ReadOnlyQueryData};
use hashbrown::HashMap;
use std::any::{Any, TypeId};
use std::marker::PhantomData;

// ---------------------------------------------------------------------------
// Type-erased store interface
// ---------------------------------------------------------------------------

/// Type-erased view of a [`SparseSet<T>`], stored per sparse component type.
///
/// Implemented for `SparseSet<T>` where `T: Component`. The world keeps one
/// boxed store per registered type in [`SparseStores`], keyed by
/// `TypeId::of::<T>()`; downcasting through `as_any` / `as_any_mut` recovers
/// the concrete `SparseSet<T>` (the key guarantees the concrete type).
pub trait SparseStoreAny: Any + Send + Sync {
    /// Views this store as an `Any` for downcasting to `SparseSet<T>`.
    fn as_any(&self) -> &(dyn Any + Send + Sync);

    /// Views this store mutably as an `Any` for downcasting to `SparseSet<T>`.
    fn as_any_mut(&mut self) -> &mut (dyn Any + Send + Sync);

    /// Returns `true` if `entity` currently has a value in this store.
    fn contains(&self, entity: Entity) -> bool;

    /// Removes `entity`'s value (dropping it). Returns `true` if present.
    fn remove_entity(&mut self, entity: Entity) -> bool;

    /// Change stamp of `entity`'s value, if present.
    fn tick_of(&self, entity: Entity) -> Option<u32>;

    /// Insertion stamp of `entity`'s value, if present.
    fn added_tick_of(&self, entity: Entity) -> Option<u32>;

    /// Number of entities currently holding a value in this store.
    fn len(&self) -> usize;

    /// Returns `true` if no entity holds a value in this store.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// All sparse stores registered on a world, keyed by component `TypeId`.
pub type SparseStores = HashMap<TypeId, Box<dyn SparseStoreAny>>;

// ---------------------------------------------------------------------------
// SparseSet<T> – dense storage for one sparse component type
// ---------------------------------------------------------------------------

/// Dense storage for one sparse component type `T`.
///
/// Values live in a dense `Vec` of `(entity, value, tick, added_tick)` with a
/// `HashMap<Entity, usize>` index from entity to dense position, so lookup,
/// overwrite and removal are O(1) (removal swap-removes from the dense vec).
///
/// Tick semantics mirror archetype columns: `insert` stamps both ticks on a
/// first insert; overwriting preserves `added_tick` and moves only `tick`.
/// Dropping an overwritten or removed value runs its destructor exactly once.
pub struct SparseSet<T> {
    entries: Vec<(Entity, T, u32, u32)>,
    index: HashMap<Entity, usize>,
}

// Manual impl: the derived one would require `T: Default`, which components
// do not guarantee -- an empty set needs no values at all.
impl<T> Default for SparseSet<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            index: HashMap::new(),
        }
    }
}

impl<T> SparseSet<T> {
    /// Inserts `value` for `entity`, stamping `tick` as both the change and
    /// insertion tick on a first insert.
    ///
    /// If `entity` already has a value it is overwritten (the old value is
    /// dropped), `tick` becomes the new change tick, and the original
    /// insertion tick is preserved. Returns `true` iff this was a first
    /// insert (i.e. the entity did not have a value before).
    pub fn insert(&mut self, entity: Entity, value: T, tick: u32) -> bool {
        if let Some(&idx) = self.index.get(&entity) {
            let added_tick = self.entries[idx].3;
            self.entries[idx] = (entity, value, tick, added_tick);
            false
        } else {
            let idx = self.entries.len();
            self.entries.push((entity, value, tick, tick));
            self.index.insert(entity, idx);
            true
        }
    }

    /// Returns `entity`'s value, if present.
    pub fn get(&self, entity: Entity) -> Option<&T> {
        let &idx = self.index.get(&entity)?;
        self.entries.get(idx).map(|entry| &entry.1)
    }

    /// Returns `entity`'s value mutably, if present.
    pub fn get_mut(&mut self, entity: Entity) -> Option<&mut T> {
        let &idx = self.index.get(&entity)?;
        self.entries.get_mut(idx).map(|entry| &mut entry.1)
    }

    /// Returns `entity`'s value mutably and stamps it as written at `tick`.
    ///
    /// The insertion tick is left untouched. Returns `None` (and stamps
    /// nothing) when the entity has no value.
    pub fn get_mut_with_tick(&mut self, entity: Entity, tick: u32) -> Option<&mut T> {
        let &idx = self.index.get(&entity)?;
        let entry = self.entries.get_mut(idx)?;
        entry.2 = tick;
        Some(&mut entry.1)
    }

    /// Removes and returns `entity`'s value (dropping happens on the returned
    /// value), or `None` if the entity has no value.
    pub fn remove(&mut self, entity: Entity) -> Option<T> {
        let idx = self.index.remove(&entity)?;
        let removed = self.entries.swap_remove(idx);
        if idx < self.entries.len() {
            let moved_entity = self.entries[idx].0;
            self.index.insert(moved_entity, idx);
        }
        Some(removed.1)
    }

    /// Returns `true` if `entity` currently has a value in this set.
    pub fn contains(&self, entity: Entity) -> bool {
        self.index.contains_key(&entity)
    }

    /// Change stamp of `entity`'s value, if present.
    pub fn tick_of(&self, entity: Entity) -> Option<u32> {
        let &idx = self.index.get(&entity)?;
        self.entries.get(idx).map(|entry| entry.2)
    }

    /// Insertion stamp of `entity`'s value, if present.
    pub fn added_tick_of(&self, entity: Entity) -> Option<u32> {
        let &idx = self.index.get(&entity)?;
        self.entries.get(idx).map(|entry| entry.3)
    }

    /// Stamps `entity`'s value as written at `tick` (insertion tick
    /// untouched). Returns `true` iff the entity has a value.
    pub fn set_tick(&mut self, entity: Entity, tick: u32) -> bool {
        let Some(&idx) = self.index.get(&entity) else {
            return false;
        };
        match self.entries.get_mut(idx) {
            Some(entry) => {
                entry.2 = tick;
                true
            }
            None => false,
        }
    }

    /// Number of entities currently holding a value in this set.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` if no entity holds a value in this set.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Iterates over `(entity, &value)` pairs in dense storage order.
    pub fn iter(&self) -> impl Iterator<Item = (Entity, &T)> + '_ {
        self.entries
            .iter()
            .map(|(entity, value, _tick, _added_tick)| (*entity, value))
    }
}

// Note on the trait-object contract: `SparseSet<T>` is `Any` when
// `T: 'static` (guaranteed by `Component`), so `as_any`/`as_any_mut` can hand
// out `&dyn Any` views of exactly this set; the world only downcasts with the
// `TypeId::of::<T>()` key the set was registered under, recovering `SparseSet<T>`.
impl<T: Component> SparseStoreAny for SparseSet<T> {
    fn as_any(&self) -> &(dyn Any + Send + Sync) {
        self
    }

    fn as_any_mut(&mut self) -> &mut (dyn Any + Send + Sync) {
        self
    }

    fn contains(&self, entity: Entity) -> bool {
        SparseSet::contains(self, entity)
    }

    fn remove_entity(&mut self, entity: Entity) -> bool {
        self.remove(entity).is_some()
    }

    fn tick_of(&self, entity: Entity) -> Option<u32> {
        SparseSet::tick_of(self, entity)
    }

    fn added_tick_of(&self, entity: Entity) -> Option<u32> {
        SparseSet::added_tick_of(self, entity)
    }

    fn len(&self) -> usize {
        SparseSet::len(self)
    }
}

// ---------------------------------------------------------------------------
// Downcast helpers (keyed by TypeId::of::<T>(), so the concrete type matches)
// ---------------------------------------------------------------------------

/// Returns the registered sparse set for `T`, if `T` is registered sparse and
/// the stored set downcasts (it always does: sets are keyed by their exact
/// `TypeId::of::<T>()` at registration).
pub(crate) fn sparse_store_ref<'a, T: Component>(
    sparse: &'a SparseStores,
) -> Option<&'a SparseSet<T>> {
    sparse
        .get(&TypeId::of::<T>())?
        .as_any()
        .downcast_ref::<SparseSet<T>>()
}

/// Mutable counterpart of [`sparse_store_ref`].
pub(crate) fn sparse_store_mut<'a, T: Component>(
    sparse: &'a mut SparseStores,
) -> Option<&'a mut SparseSet<T>> {
    sparse
        .get_mut(&TypeId::of::<T>())?
        .as_any_mut()
        .downcast_mut::<SparseSet<T>>()
}

/// Row-level sparse presence check shared by the [`Sparse`] fetch impls.
///
/// `row` out of bounds simply yields `false` (checked indexing, never UB).
fn sparse_row_matches_for<T: Component>(
    sparse: &SparseStores,
    archetype: &Archetype,
    row: usize,
) -> bool {
    let Some(&entity) = archetype.entities().get(row) else {
        return false;
    };
    sparse
        .get(&TypeId::of::<T>())
        .is_some_and(|store| store.contains(entity))
}

/// Shared sparse fetch: the entity at `archetype`'s `row` must hold a `T` in
/// the sparse store (checked by the caller via `sparse_row_matches`).
fn sparse_get_for<'w, T: Component>(
    sparse: &'w SparseStores,
    archetype: &Archetype,
    row: usize,
) -> &'w T {
    let entity = archetype.entities()[row];
    sparse_store_ref::<T>(sparse)
        .and_then(|set| set.get(entity))
        .expect("Sparse fetch: entity has no sparse component; caller must check sparse_row_matches before fetching")
}

/// Mutable sparse fetch: like [`sparse_get_for`], but through the `&mut` store.
fn sparse_get_mut_for<'w, T: Component>(
    sparse: &'w mut SparseStores,
    archetype: &Archetype,
    row: usize,
) -> &'w mut T {
    let entity = archetype.entities()[row];
    sparse_store_mut::<T>(sparse)
        .and_then(|set| set.get_mut(entity))
        .expect("Sparse fetch: entity has no sparse component; caller must check sparse_row_matches before fetching")
}

// ---------------------------------------------------------------------------
// Sparse<T> fetch types
// ---------------------------------------------------------------------------

/// Fetch marker for a sparse-stored component, used inside query tuples:
///
/// - `Sparse<&T>` yields `&T` from the sparse store for `T`;
/// - `Sparse<&mut T>` yields `&mut T` from the sparse store for `T`
///   (via `Query::iter_mut` only, and stamps its change tick per row).
///
/// ```rust,ignore
/// for (entity, pos, rare) in world.query::<(Entity, &Position, Sparse<&Rare>)>().iter(&world) { /* ... */ }
/// ```
///
/// `matches` is `true` for every archetype (sparse presence is a per-row
/// property checked through `sparse_row_matches`), so a sparse fetch can be
/// combined with any dense components and across any archetypes.
///
/// Caveats are listed in the [module docs](crate::sparse): sequential
/// iteration only (parallel iteration panics), archetype filters
/// (`Changed`/`With`/…) do not see sparse storage, and entities with only
/// sparse components have no archetype row to be visited through.
pub struct Sparse<T>(PhantomData<T>);

// SAFETY: `matches` is unconditionally true because sparse presence is not an
// archetype property; the per-row contract is carried by `sparse_row_matches`
// (checked by the sequential iterators before fetching) and, on a mismatch,
// `fetch_with_sparse` panics via `expect` instead of causing UB. Fetches hand
// out shared references into the `SparseSet<T>` keyed by `TypeId::of::<T>()`,
// tied to the `&SparseStores` borrow; only shared access is reported
// (`for_each_access` mutable = false) and nothing is mutated.
unsafe impl<T: Component> QueryData for Sparse<&T> {
    type Item<'w> = &'w T;

    #[inline]
    fn matches(_archetype: &Archetype) -> bool {
        true
    }

    #[inline]
    fn for_each_mutated(_f: &mut dyn FnMut(TypeId)) {}

    #[inline]
    fn for_each_access(f: &mut dyn FnMut(TypeId, bool)) {
        f(TypeId::of::<T>(), false);
    }

    /// # Panics
    /// Always: sparse values do not live in archetype columns, so the
    /// archetype-only fetch path (parallel iteration) cannot serve them.
    #[inline]
    unsafe fn fetch(_archetype: &Archetype, _row: usize) -> Self::Item<'_> {
        panic!(
            "Sparse fetches require sequential Query iteration (Query::iter / Query::iter_mut); parallel iteration does not support sparse components"
        )
    }

    /// # Panics
    /// Always: see [`QueryData::fetch`].
    #[inline]
    unsafe fn fetch_mut(_archetype: &mut Archetype, _row: usize) -> Self::Item<'_> {
        panic!(
            "Sparse fetches require sequential Query iteration (Query::iter / Query::iter_mut); parallel iteration does not support sparse components"
        )
    }

    #[inline]
    fn sparse_row_matches(sparse: &SparseStores, archetype: &Archetype, row: usize) -> bool {
        sparse_row_matches_for::<T>(sparse, archetype, row)
    }

    /// # Safety
    /// `row` must be a valid row of `archetype` whose entity holds a `T` in
    /// the sparse store (i.e. `sparse_row_matches` was checked by the caller,
    /// as the sequential iterators do); no aliasing `&mut T` may be live.
    /// On a mismatch this panics rather than causing UB.
    #[inline]
    unsafe fn fetch_with_sparse<'w>(
        sparse: &'w SparseStores,
        archetype: &'w Archetype,
        row: usize,
    ) -> Self::Item<'w> {
        sparse_get_for::<T>(sparse, archetype, row)
    }

    /// # Safety
    /// Same as [`QueryData::fetch_with_sparse`]; the exclusive stores borrow
    /// is downgraded to the shared reference this fetch hands out.
    #[inline]
    unsafe fn fetch_mut_with_sparse<'w>(
        sparse: &'w mut SparseStores,
        archetype: &'w mut Archetype,
        row: usize,
    ) -> Self::Item<'w> {
        // Consume the `&mut` references to downgrade them to the shared
        // references this fetch hands out (both stay tied to `'w`).
        let sparse_shared: &'w SparseStores = sparse;
        let archetype_shared: &'w Archetype = archetype;
        sparse_get_for::<T>(sparse_shared, archetype_shared, row)
    }
}

// SAFETY: `Sparse<&T>` only ever yields shared references into the sparse
// store and reports no mutable access, so it is safe under the shared-borrow
// sequential iterator (and correctly rejected/missing in parallel iteration,
// where its `fetch` panics -- see the impl docs).
unsafe impl<T: Component> ReadOnlyQueryData for Sparse<&T> {}

// SAFETY: like `Sparse<&T>`, except `fetch_mut_with_sparse` hands out `&mut T`
// from the `SparseSet<T>` keyed by `TypeId::of::<T>()`. Exclusivity comes
// from the `&'w mut SparseStores` argument and, across a tuple, from
// `for_each_access` reporting this type as mutable -- so `(&mut T, Sparse<&mut T>)`
// and `(Sparse<&mut T>, Sparse<&mut T>)` are rejected by `iter_mut` exactly
// like duplicated dense accesses. `stamp_sparse_mutation` stamps the sparse
// row tick before the `&mut` is handed out.
unsafe impl<T: Component> QueryData for Sparse<&mut T> {
    type Item<'w> = &'w mut T;

    #[inline]
    fn matches(_archetype: &Archetype) -> bool {
        true
    }

    #[inline]
    fn for_each_mutated(f: &mut dyn FnMut(TypeId)) {
        f(TypeId::of::<T>());
    }

    #[inline]
    fn for_each_access(f: &mut dyn FnMut(TypeId, bool)) {
        f(TypeId::of::<T>(), true);
    }

    /// # Panics
    /// Always: sparse values do not live in archetype columns, so the
    /// archetype-only fetch paths (parallel iteration) cannot serve them.
    #[inline]
    unsafe fn fetch(_archetype: &Archetype, _row: usize) -> Self::Item<'_> {
        panic!(
            "Sparse fetches require sequential Query iteration (Query::iter / Query::iter_mut); parallel iteration does not support sparse components"
        )
    }

    /// # Panics
    /// Always: see [`QueryData::fetch`].
    #[inline]
    unsafe fn fetch_mut(_archetype: &mut Archetype, _row: usize) -> Self::Item<'_> {
        panic!(
            "Sparse fetches require sequential Query iteration (Query::iter / Query::iter_mut); parallel iteration does not support sparse components"
        )
    }

    #[inline]
    fn sparse_row_matches(sparse: &SparseStores, archetype: &Archetype, row: usize) -> bool {
        sparse_row_matches_for::<T>(sparse, archetype, row)
    }

    /// # Panics
    /// Always: a shared sparse fetch cannot hand out `&mut T`; use
    /// `Query::iter_mut`, which routes through `fetch_mut_with_sparse`.
    #[inline]
    unsafe fn fetch_with_sparse<'w>(
        _sparse: &'w SparseStores,
        _archetype: &'w Archetype,
        _row: usize,
    ) -> Self::Item<'w> {
        panic!(
            "Sparse<&mut T> fetches require mutable sequential Query iteration (Query::iter_mut)"
        )
    }

    /// # Safety
    /// `row` must be a valid row of `archetype` whose entity holds a `T` in
    /// the sparse store (i.e. `sparse_row_matches` was checked by the caller,
    /// as the sequential iterators do), and the `&'w mut SparseStores` must
    /// be exclusive (no other reference to that sparse value may be live).
    /// On a mismatch this panics rather than causing UB.
    #[inline]
    unsafe fn fetch_mut_with_sparse<'w>(
        sparse: &'w mut SparseStores,
        archetype: &'w mut Archetype,
        row: usize,
    ) -> Self::Item<'w> {
        sparse_get_mut_for::<T>(sparse, archetype, row)
    }

    #[inline]
    fn stamp_sparse_mutation(
        sparse: &mut SparseStores,
        archetype: &Archetype,
        row: usize,
        tick: u32,
    ) {
        let Some(&entity) = archetype.entities().get(row) else {
            return;
        };
        if let Some(set) = sparse_store_mut::<T>(sparse) {
            set.set_tick(entity, tick);
        }
    }
}
