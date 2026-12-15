//! Sequential iteration over archetype-based queries.
//!
//! [`Query`] is the main entry point. It is generic over:
//! - `Q: QueryData` – the components to fetch (e.g. `(&Transform, &mut Velocity)`)
//! - `F: QueryFilter` – an optional archetype filter (defaults to [`NullFilter`])
//!
//! # Examples
//!
//! ```rust,ignore
//! // Single component (backward-compatible)
//! let q = Query::<&Position>::new();
//! for pos in q.iter(&world) { /* pos: &Position */ }
//!
//! // Tuple of components
//! let q = Query::<(&Position, &Velocity)>::new();
//! for (pos, vel) in q.iter(&world) { /* pos: &Position, vel: &Velocity */ }
//!
//! // Mutable fetches require exclusive world access
//! let q = Query::<(&Position, &mut Velocity)>::new();
//! for (pos, vel) in q.iter_mut(&mut world) { /* pos: &Position, vel: &mut Velocity */ }
//!
//! // With a filter
//! let q = Query::<(&Position, &Velocity), With<Player>>::new();
//! for (pos, vel) in q.iter(&world) { /* only entities that also have Player */ }
//! ```

use super::{NullFilter, QueryData, QueryFilter, ReadOnlyQueryData, TickCtx};
use crate::archetype::Archetype;
use crate::sparse::SparseStores;
use crate::world::World;
use std::marker::PhantomData;

/// A sequential query over components stored in the [`World`].
///
/// `Q` describes what to fetch; `F` narrows which archetypes are visited.
pub struct Query<Q, F = NullFilter>
where
    Q: QueryData,
    F: QueryFilter,
{
    _marker: PhantomData<(Q, F)>,
}

impl<Q, F> Query<Q, F>
where
    Q: QueryData,
    F: QueryFilter,
{
    /// Creates a new query. Zero-cost; no allocation.
    #[inline]
    pub fn new() -> Self {
        Self {
            _marker: PhantomData,
        }
    }

    /// Returns an iterator that yields one `Q::Item<'_>` per matching entity.
    ///
    /// Only available for **read-only** fetches; the world is borrowed shared.
    ///
    /// The iterator visits every archetype that:
    /// 1. contains all components required by `Q`, **and**
    /// 2. passes the additional filter `F`.
    ///
    /// Within each archetype the iteration is dense and cache-friendly.
    pub fn iter<'w>(&self, world: &'w World) -> QueryIter<'w, Q, F>
    where
        Q: ReadOnlyQueryData,
    {
        QueryIter {
            archetypes: &world.archetypes,
            sparse: &world.sparse_stores,
            ctx: TickCtx {
                frame_tick: world.frame_tick,
            },
            arch_index: 0,
            row: 0,
            matched: false,
            arch_list: None,
            _marker: PhantomData,
        }
    }

    /// Creates a stateful counterpart of this query with a cached list of
    /// matching archetypes (ECS-05). Prefer it for hot per-frame iteration:
    /// later iterations skip the archetype scan entirely.
    pub fn state(&self) -> QueryState<Q, F> {
        QueryState::new()
    }

    /// Returns an iterator with mutable access to fetched components.
    ///
    /// Takes the world exclusively, so at most one mutable iterator can be live
    /// at a time — this is what makes `&mut T` items sound.
    ///
    /// Every row yielded stamps its change tick on all components that `Q`
    /// mutates (archetype columns and sparse stores alike), making them
    /// visible to [`Changed`](crate::query::filter::Changed) -- for sparse
    /// components the stamp is observable through
    /// [`World::component_tick`](crate::World::component_tick).
    pub fn iter_mut<'w>(&self, world: &'w mut World) -> QueryIterMut<'w, Q, F> {
        let ctx = TickCtx {
            frame_tick: world.frame_tick,
        };
        // Bump the global tick so rows yielded by this iterator register as
        // changed relative to the frame-start snapshot.
        let stamp_tick = world.next_tick();
        Self::assert_no_aliasing();
        // Capture both storage fields of the exclusive `&mut World` as raw
        // pointers (each `&mut` borrow ends at the conversion, so the two
        // captures are sequential rather than simultaneous field borrows).
        // The pointers are disjoint fields of the same consumed borrow:
        // nothing else can access either storage during `'w`.
        let archetypes_ptr: *mut [Archetype] = &mut world.archetypes[..];
        let sparse_ptr: *mut SparseStores = &mut world.sparse_stores;
        QueryIterMut {
            archetypes: archetypes_ptr,
            sparse: sparse_ptr,
            ctx,
            stamp_tick,
            arch_index: 0,
            row: 0,
            matched: false,
            _marker: PhantomData,
        }
    }
}

impl<Q, F> Query<Q, F>
where
    Q: QueryData,
    F: QueryFilter,
{
    /// Panics if `Q` accesses a component type twice with at least one mutable
    /// access (e.g. `(&mut T, &T)`, `(&mut T, &mut T)`), which would hand out
    /// aliasing references from safe code.
    pub(super) fn assert_no_aliasing() {
        // Stack-backed for the common few-component query (ECS-06); the
        // check itself is part of the soundness contract and stays.
        let mut seen: smallvec::SmallVec<[(std::any::TypeId, bool); 8]> = smallvec::SmallVec::new();
        Q::for_each_access(&mut |tid, mutable| seen.push((tid, mutable)));
        for (i, &(tid, mutable)) in seen.iter().enumerate() {
            assert!(
                !seen[..i]
                    .iter()
                    .any(|&(other, other_mut)| other == tid && (mutable || other_mut)),
                "query accesses the same component mutably more than once (aliasing)"
            );
        }
    }
}

impl<Q, F> Default for Query<Q, F>
where
    Q: QueryData,
    F: QueryFilter,
{
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// QueryIter – shared iteration (read-only fetches)
// ---------------------------------------------------------------------------

/// The iterator returned by [`Query::iter`].
pub struct QueryIter<'w, Q: ReadOnlyQueryData, F: QueryFilter> {
    archetypes: &'w [Archetype],
    sparse: &'w SparseStores,
    ctx: TickCtx,
    arch_index: usize,
    row: usize,
    /// Whether `arch_index` already passed the archetype match (checked once
    /// per archetype, not per row — ECS-04).
    matched: bool,
    /// Precomputed matching-archetype list from a [`QueryState`] (ECS-05);
    /// `arch_index` then indexes this list instead of the archetype slice.
    arch_list: Option<&'w [usize]>,
    _marker: PhantomData<(Q, F)>,
}

impl<'w, Q: ReadOnlyQueryData, F: QueryFilter> Iterator for QueryIter<'w, Q, F> {
    type Item = Q::Item<'w>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            // Copy the shared slice reference out of `self` so the returned
            // items can borrow for `'w` rather than the `&mut self` call.
            let archetypes: &'w [Archetype] = self.archetypes;
            let sparse: &'w SparseStores = self.sparse;
            let arch_idx = match self.arch_list {
                Some(list) => match list.get(self.arch_index) {
                    Some(&idx) => idx,
                    None => return None,
                },
                None => self.arch_index,
            };
            let arch = archetypes.get(arch_idx)?;

            if self.arch_list.is_none() && !self.matched {
                if !Q::matches(arch) || !F::matches(arch, self.ctx) {
                    self.arch_index += 1;
                    self.row = 0;
                    continue;
                }
                self.matched = true;
            }

            let row_count = arch.table.row_count();
            while self.row < row_count {
                let row = self.row;
                self.row += 1;

                // Row-level filters (Changed/Added).
                if !F::row_matches(arch, row, self.ctx) {
                    continue;
                }

                // Sparse fetches are a per-row property on top of the
                // archetype match: the row's entity must also hold the
                // sparse component(s).
                if !Q::sparse_row_matches(sparse, arch, row) {
                    continue;
                }

                // SAFETY:
                // - `arch` satisfies `Q::matches`, so all required columns exist.
                // - `row` is within bounds.
                // - `Q::sparse_row_matches` held for this row, so every sparse
                //   fetch in `Q` finds its value in the stores.
                // - `Q` is read-only and the world borrow is shared, so the
                //   yielded references cannot alias anything mutable.
                let item = unsafe { Q::fetch_with_sparse(sparse, arch, row) };
                return Some(item);
            }

            self.arch_index += 1;
            self.row = 0;
            if self.arch_list.is_none() {
                self.matched = false;
            }
        }
    }
}

/// The iterator returned by [`Query::iter_mut`].
///
/// Holds exclusive provenance over the world's archetypes and sparse stores
/// for `'w` (captured as raw pointers from the `&'w mut World` taken by
/// [`Query::iter_mut`]); yields items tied to the same lifetime. Rows yielded
/// are stamped as changed on every component type that `Q` mutates, in
/// archetype columns and sparse stores alike.
///
/// # Safety invariant
/// The pointers are derived from an exclusive borrow that is consumed by
/// [`Query::iter_mut`], so nothing else can access the archetypes or the
/// sparse stores during `'w` (the two pointers name disjoint fields of that
/// one `World`). The iterator's own `&mut self` methods never touch the
/// pointees.
pub struct QueryIterMut<'w, Q: QueryData, F: QueryFilter> {
    archetypes: *mut [Archetype],
    sparse: *mut SparseStores,
    ctx: TickCtx,
    stamp_tick: u32,
    arch_index: usize,
    row: usize,
    /// See [`QueryIter`]: archetype match checked once per archetype.
    matched: bool,
    _marker: PhantomData<(&'w mut [Archetype], &'w mut SparseStores, (Q, F))>,
}

impl<'w, Q: QueryData, F: QueryFilter> Iterator for QueryIterMut<'w, Q, F> {
    type Item = Q::Item<'w>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            // SAFETY: see the struct-level safety invariant; `archetypes` was derived
            // from the `&'w mut` slice consumed by `Query::iter_mut`, so it is valid and
            // exclusively owned by this iterator for `'w`. The reborrow only covers the
            // `Archetype` structs; previously yielded items point into the separately
            // heap-allocated column storage, which this reborrow does not retag.
            let archetypes: &'w mut [Archetype] = unsafe { &mut *self.archetypes };
            // SAFETY: see the struct-level safety invariant; `sparse` was derived
            // from the same `&'w mut World` consumed by `Query::iter_mut` (a
            // disjoint field from `archetypes`), so it is valid and exclusively
            // owned by this iterator for `'w`. The reborrow only covers the
            // store map / boxed sets; previously yielded items point into the
            // separately heap-allocated dense vectors, which this reborrow does
            // not retag (iteration never inserts into or removes from a set, so
            // those vectors never move while items are live).
            let sparse: &'w mut SparseStores = unsafe { &mut *self.sparse };
            let arch = archetypes.get_mut(self.arch_index)?;

            if !self.matched {
                if !Q::matches(arch) || !F::matches(arch, self.ctx) {
                    self.arch_index += 1;
                    self.row = 0;
                    continue;
                }
                self.matched = true;
            }

            let row_count = arch.table.row_count();
            while self.row < row_count {
                let row = self.row;
                self.row += 1;

                if !F::row_matches(arch, row, self.ctx) {
                    continue;
                }

                // Sparse fetches are a per-row property on top of the
                // archetype match: the row's entity must also hold the
                // sparse component(s).
                if !Q::sparse_row_matches(&*sparse, &*arch, row) {
                    continue;
                }

                // Stamp change ticks on mutated component types before handing
                // out references (the stamps do not alias the value bytes):
                // archetype columns above, sparse stores here.
                let stamp_tick = self.stamp_tick;
                Q::for_each_mutated(&mut |tid| {
                    if let Some(col) = arch.table.column_mut(tid) {
                        col.set_tick(row, stamp_tick);
                    }
                });
                Q::stamp_sparse_mutation(&mut *sparse, &*arch, row, stamp_tick);

                let arch_ptr: *mut Archetype = arch;
                let sparse_ptr: *mut SparseStores = sparse;
                // SAFETY: `arch_ptr` points to an archetype that satisfies
                // `Q::matches` with a valid in-bounds `row` (`row < row_count`),
                // and `Q::sparse_row_matches` held for this row, so every sparse
                // fetch in `Q` finds its value in the stores. The exclusive
                // world borrow covers both the archetypes and the sparse
                // stores (disjoint fields of the consumed `&mut World`), and
                // the aliasing check in `iter_mut` (`assert_no_aliasing`)
                // guarantees that the yielded `&mut` references are unique --
                // across dense columns and sparse stores alike, since both
                // report under the same `TypeId` -- and each (archetype, row)
                // is yielded at most once.
                let item =
                    unsafe { Q::fetch_mut_with_sparse(&mut *sparse_ptr, &mut *arch_ptr, row) };
                return Some(item);
            }

            self.arch_index += 1;
            self.row = 0;
            self.matched = false;
        }
    }
}

/// Cached archetype list for a query (ECS-05).
///
/// Built lazily from the archetypes present at first iteration and extended
/// as new archetypes appear (archetypes are append-only, so indices stay
/// valid). Archetype-level filter matches are stable across frames for the
/// built-in filters (`With`/`Without` are structural; `Changed`/`Added`
/// decide per row), so the cached list stays correct without invalidation.
pub struct QueryState<Q, F = NullFilter>
where
    Q: QueryData,
    F: QueryFilter,
{
    matched: Vec<usize>,
    scanned: usize,
    _marker: PhantomData<(Q, F)>,
}

impl<Q, F> Default for QueryState<Q, F>
where
    Q: QueryData,
    F: QueryFilter,
{
    fn default() -> Self {
        Self::new()
    }
}

impl<Q, F> QueryState<Q, F>
where
    Q: QueryData,
    F: QueryFilter,
{
    /// Creates an empty state; the archetype list builds on first iteration.
    pub fn new() -> Self {
        Self {
            matched: Vec::new(),
            scanned: 0,
            _marker: PhantomData,
        }
    }

    /// Iterates like [`Query::iter`] but visits only the cached matching
    /// archetypes, extending the cache for any archetypes created since the
    /// last iteration.
    pub fn iter<'w>(&'w mut self, world: &'w World) -> QueryIter<'w, Q, F>
    where
        Q: ReadOnlyQueryData,
    {
        let ctx = TickCtx {
            frame_tick: world.frame_tick,
        };
        while self.scanned < world.archetypes.len() {
            let arch = &world.archetypes[self.scanned];
            if Q::matches(arch) && F::matches(arch, ctx) {
                self.matched.push(self.scanned);
            }
            self.scanned += 1;
        }
        QueryIter {
            archetypes: &world.archetypes,
            sparse: &world.sparse_stores,
            ctx,
            arch_index: 0,
            row: 0,
            matched: true,
            arch_list: Some(&self.matched),
            _marker: PhantomData,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::Entity;
    use redox_math::{GlobalTransform, Transform};

    #[test]
    fn query_state_picks_up_new_archetypes() {
        let mut world = World::new();
        let mut state = Query::<(Entity, &Transform)>::new().state();
        assert_eq!(state.iter(&world).count(), 0);

        let e = world.spawn();
        world.add_component(e, Transform::IDENTITY);
        assert_eq!(state.iter(&world).count(), 1);

        let e2 = world.spawn();
        world.add_component(e2, Transform::IDENTITY);
        world.add_component(e2, GlobalTransform::IDENTITY);
        assert_eq!(state.iter(&world).count(), 2);
        assert_eq!(
            Query::<(Entity, &Transform)>::new().iter(&world).count(),
            2,
            "cached and scanning iteration agree"
        );
    }
}
