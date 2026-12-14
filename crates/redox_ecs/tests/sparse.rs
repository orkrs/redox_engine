//! Sparse components (F4-07): registration, routing, queries, ticks, hooks,
//! removal / despawn drop semantics and bundle rejection.

#![allow(clippy::unwrap_used)]

use redox_ecs::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Debug, Clone, Copy, PartialEq)]
struct Position(f32);

#[derive(Debug, Clone, Copy, PartialEq)]
struct Velocity(f32);

#[derive(Debug, Clone, Copy, PartialEq)]
struct Rare(u32);

/// Sparse component whose destructor bumps a shared counter, so tests can
/// observe exactly when (and how often) sparse values are dropped.
struct Guard {
    counter: Arc<AtomicUsize>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.counter.fetch_add(1, Ordering::SeqCst);
    }
}

fn sorted_by_id<T>(mut items: Vec<(Entity, T)>) -> Vec<(Entity, T)> {
    items.sort_by_key(|(entity, _)| entity.id());
    items
}

#[test]
fn register_add_get_roundtrip() {
    let mut world = World::new();
    assert!(!world.is_sparse::<Rare>());
    assert_eq!(world.sparse_len::<Rare>(), 0);
    assert_eq!(world.iter_sparse::<Rare>().count(), 0);

    assert!(world.register_sparse::<Rare>());
    assert!(
        !world.register_sparse::<Rare>(),
        "double register returns false"
    );
    assert!(world.is_sparse::<Rare>());
    assert!(!world.is_sparse::<Position>());

    // Deregistered/unrelated types stay archetype components.
    let e = world.spawn_bundle((Position(1.0),));
    world.add_component(e, Rare(42));
    assert_eq!(world.get_component::<Rare>(e), Some(&Rare(42)));
    assert_eq!(world.sparse_len::<Rare>(), 1);

    // A sparse-only entity (no dense component, no archetype row) is still
    // reachable through get_component / sparse_len / iter_sparse.
    let bare = world.spawn();
    world.add_component(bare, Rare(7));
    assert_eq!(world.get_component::<Rare>(bare), Some(&Rare(7)));
    assert_eq!(world.sparse_len::<Rare>(), 2);
    let stored: Vec<_> = sorted_by_id(world.iter_sparse::<Rare>().map(|(e, r)| (e, r.0)).collect());
    assert_eq!(stored, vec![(e, 42), (bare, 7)]);
}

#[test]
#[should_panic(expected = "register sparse")]
fn register_after_archetype_insert_panics() {
    let mut world = World::new();
    let e = world.spawn();
    // First insertion of Rare goes into an archetype...
    world.add_component(e, Rare(1));
    // ...so registering it as sparse afterwards must panic.
    world.register_sparse::<Rare>();
}

#[test]
fn mixed_query_yields_only_entities_with_both() {
    let mut world = World::new();
    assert!(world.register_sparse::<Rare>());

    let both = world.spawn_bundle((Position(1.0),));
    world.add_component(both, Rare(10));

    let pos_only = world.spawn_bundle((Position(2.0),));

    // Has Rare but no Position: must be excluded by the mixed query.
    let rare_no_pos = world.spawn_bundle((Velocity(3.0),));
    world.add_component(rare_no_pos, Rare(30));

    let both2 = world.spawn_bundle((Position(4.0), Velocity(4.0)));
    world.add_component(both2, Rare(40));

    let results: Vec<_> = sorted_by_id(
        world
            .query::<(Entity, &Position, Sparse<&Rare>)>()
            .iter(&world)
            .map(|(e, p, r)| (e, (p.0, r.0)))
            .collect(),
    );
    assert_eq!(results, vec![(both, (1.0, 10)), (both2, (4.0, 40))]);
    let _ = pos_only;

    // Shared tuple in the other order works too.
    let shared: Vec<_> = world
        .query::<(&Position, Sparse<&Rare>)>()
        .iter(&world)
        .map(|(p, r)| p.0 + r.0 as f32)
        .collect();
    assert_eq!(shared.len(), 2);
    assert!(shared.iter().any(|v| *v == 11.0));
    assert!(shared.iter().any(|v| *v == 44.0));
}

#[test]
fn sparse_only_query_over_varied_archetypes() {
    let mut world = World::new();
    assert!(world.register_sparse::<Rare>());

    let a = world.spawn_bundle((Position(1.0),));
    world.add_component(a, Rare(1));

    let b = world.spawn_bundle((Position(2.0), Velocity(2.0)));
    world.add_component(b, Rare(2));

    let c = world.spawn_bundle((Velocity(3.0),));
    world.add_component(c, Rare(3));

    let d = world.spawn_bundle((Position(4.0),));
    let _ = d; // Position only: excluded below.

    let results: Vec<_> = sorted_by_id(
        world
            .query::<(Entity, Sparse<&Rare>)>()
            .iter(&world)
            .map(|(e, r)| (e, r.0))
            .collect(),
    );
    assert_eq!(results, vec![(a, 1), (b, 2), (c, 3)]);
}

#[test]
fn sparse_mut_query_mutates_and_stamps() {
    let mut world = World::new();
    assert!(world.register_sparse::<Rare>());

    let e1 = world.spawn_bundle((Position(1.0),));
    world.add_component(e1, Rare(10));
    let e2 = world.spawn_bundle((Position(2.0),));
    world.add_component(e2, Rare(20));
    let e3 = world.spawn_bundle((Position(3.0),)); // no Rare: skipped

    let tick1_before = world.component_tick::<Rare>(e1).unwrap();
    let added1_before = world.component_added_tick::<Rare>(e1).unwrap();
    assert_eq!(
        tick1_before, added1_before,
        "first insert stamps both ticks"
    );

    for (pos, rare) in world
        .query::<(&Position, Sparse<&mut Rare>)>()
        .iter_mut(&mut world)
    {
        rare.0 += pos.0 as u32;
    }

    assert_eq!(world.get_component::<Rare>(e1), Some(&Rare(11)));
    assert_eq!(world.get_component::<Rare>(e2), Some(&Rare(22)));
    assert_eq!(world.get_component::<Rare>(e3), None);

    let tick1_after = world.component_tick::<Rare>(e1).unwrap();
    assert!(
        tick1_after > tick1_before,
        "sparse mutation must advance the tick"
    );
    assert_eq!(
        world.component_added_tick::<Rare>(e1),
        Some(added1_before),
        "mutation must not move the added tick"
    );
    assert!(world.component_tick::<Rare>(e2).unwrap() > tick1_before);
}

#[test]
fn sparse_mut_first_tuple_element_order_works() {
    let mut world = World::new();
    assert!(world.register_sparse::<Rare>());

    let e = world.spawn_bundle((Position(5.0),));
    world.add_component(e, Rare(1));

    for (rare, pos) in world
        .query::<(Sparse<&mut Rare>, &Position)>()
        .iter_mut(&mut world)
    {
        rare.0 += pos.0 as u32;
    }
    assert_eq!(world.get_component::<Rare>(e), Some(&Rare(6)));
}

#[test]
fn get_component_mut_sparse_stamps_tick() {
    let mut world = World::new();
    assert!(world.register_sparse::<Rare>());

    let e = world.spawn_bundle((Position(1.0),));
    world.add_component(e, Rare(1));
    let added = world.component_added_tick::<Rare>(e).unwrap();
    let tick_before = world.component_tick::<Rare>(e).unwrap();

    world.get_component_mut::<Rare>(e).unwrap().0 = 99;
    assert_eq!(world.get_component::<Rare>(e), Some(&Rare(99)));
    assert!(world.component_tick::<Rare>(e).unwrap() > tick_before);
    assert_eq!(world.component_added_tick::<Rare>(e), Some(added));

    // Absent sparse component: None, and no tick stamp appears.
    let other = world.spawn_bundle((Position(2.0),));
    assert!(world.get_component_mut::<Rare>(other).is_none());
    assert_eq!(world.component_tick::<Rare>(other), None);
}

#[test]
fn overwrite_preserves_added_tick_and_mark_changed_stamps() {
    let mut world = World::new();
    assert!(world.register_sparse::<Rare>());

    let e = world.spawn_bundle((Position(1.0),));
    world.add_component(e, Rare(1));
    let added = world.component_added_tick::<Rare>(e).unwrap();
    let tick0 = world.component_tick::<Rare>(e).unwrap();

    // Overwrite via add_component: change tick moves, added tick does not,
    // and the entity still holds exactly one sparse value.
    world.add_component(e, Rare(2));
    assert_eq!(world.get_component::<Rare>(e), Some(&Rare(2)));
    assert_eq!(world.sparse_len::<Rare>(), 1);
    assert!(world.component_tick::<Rare>(e).unwrap() > tick0);
    assert_eq!(world.component_added_tick::<Rare>(e), Some(added));

    // mark_changed stamps sparse ticks; absent components report false.
    let tick1 = world.component_tick::<Rare>(e).unwrap();
    assert!(world.mark_changed::<Rare>(e));
    assert!(world.component_tick::<Rare>(e).unwrap() > tick1);

    let other = world.spawn_bundle((Position(2.0),));
    assert!(!world.mark_changed::<Rare>(other));
    assert!(!world.mark_changed::<Velocity>(e));
}

#[test]
fn remove_sparse_component() {
    let mut world = World::new();
    assert!(world.register_sparse::<Rare>());

    let e = world.spawn_bundle((Position(1.0),));
    world.add_component(e, Rare(5));
    assert_eq!(world.sparse_len::<Rare>(), 1);

    assert!(world.remove_component::<Rare>(e));
    assert_eq!(world.get_component::<Rare>(e), None);
    assert_eq!(world.component_tick::<Rare>(e), None);
    assert_eq!(world.component_added_tick::<Rare>(e), None);
    assert_eq!(world.sparse_len::<Rare>(), 0);
    assert!(
        !world.remove_component::<Rare>(e),
        "second removal is a no-op"
    );

    // The dense component survives sparse removal (entity is not despawned),
    // and mixed queries no longer yield the entity.
    assert_eq!(world.get_component::<Position>(e), Some(&Position(1.0)));
    let found = world
        .query::<(Entity, &Position, Sparse<&Rare>)>()
        .iter(&world)
        .count();
    assert_eq!(found, 0);
}

#[test]
fn despawn_and_overwrite_drop_sparse_values() {
    let mut world = World::new();
    assert!(world.register_sparse::<Guard>());

    let counter = Arc::new(AtomicUsize::new(0));
    let e = world.spawn_bundle((Position(1.0),));
    world.add_component(
        e,
        Guard {
            counter: Arc::clone(&counter),
        },
    );
    assert_eq!(counter.load(Ordering::SeqCst), 0);

    // Overwrite drops the old sparse value exactly once.
    world.add_component(
        e,
        Guard {
            counter: Arc::clone(&counter),
        },
    );
    assert_eq!(
        counter.load(Ordering::SeqCst),
        1,
        "overwrite drops the old value"
    );
    assert_eq!(world.sparse_len::<Guard>(), 1);

    // Despawn drops the remaining sparse value exactly once.
    world.despawn(e);
    assert_eq!(
        counter.load(Ordering::SeqCst),
        2,
        "despawn drops the sparse value"
    );
    assert_eq!(world.sparse_len::<Guard>(), 0);
}

#[test]
fn despawn_sparse_only_entity_drops_value() {
    let mut world = World::new();
    assert!(world.register_sparse::<Guard>());

    let counter = Arc::new(AtomicUsize::new(0));
    let bare = world.spawn();
    world.add_component(
        bare,
        Guard {
            counter: Arc::clone(&counter),
        },
    );
    assert!(world.get_component::<Guard>(bare).is_some());

    world.despawn(bare);
    assert_eq!(counter.load(Ordering::SeqCst), 1);
    assert!(world.get_component::<Guard>(bare).is_none());
    assert_eq!(world.sparse_len::<Guard>(), 0);
}

#[test]
#[should_panic(expected = "sparse")]
fn bundle_containing_sparse_type_panics() {
    let mut world = World::new();
    assert!(world.register_sparse::<Rare>());
    world.spawn_bundle((Position(1.0), Rare(1)));
}

#[test]
fn sparse_hooks_fire_on_add_remove_and_despawn() {
    let mut world = World::new();
    assert!(world.register_sparse::<Rare>());

    let added = Arc::new(AtomicUsize::new(0));
    let removed_seen = Arc::new(AtomicUsize::new(0));

    let added_hook_count = Arc::clone(&added);
    world.on_add::<Rare>(move |_world, _entity| {
        added_hook_count.fetch_add(1, Ordering::SeqCst);
    });
    let removed_hook_count = Arc::clone(&removed_seen);
    world.on_remove::<Rare>(move |world, entity| {
        // The value must still be readable inside the remove hook.
        if world.get_component::<Rare>(entity).is_some() {
            removed_hook_count.fetch_add(1, Ordering::SeqCst);
        }
    });

    let e = world.spawn_bundle((Position(1.0),));
    world.add_component(e, Rare(1));
    assert_eq!(added.load(Ordering::SeqCst), 1);

    // Overwrite is not an addition.
    world.add_component(e, Rare(2));
    assert_eq!(added.load(Ordering::SeqCst), 1);

    assert!(world.remove_component::<Rare>(e));
    assert_eq!(removed_seen.load(Ordering::SeqCst), 1);

    world.add_component(e, Rare(3));
    assert_eq!(added.load(Ordering::SeqCst), 2);
    world.despawn(e);
    assert_eq!(
        removed_seen.load(Ordering::SeqCst),
        2,
        "despawn fires on_remove for sparse types"
    );
}

#[test]
fn iter_sparse_yields_all_registered_entities() {
    let mut world = World::new();
    assert!(world.register_sparse::<Rare>());

    let a = world.spawn_bundle((Position(1.0),));
    world.add_component(a, Rare(10));
    let b = world.spawn_bundle((Position(2.0), Velocity(2.0)));
    world.add_component(b, Rare(20));
    let c = world.spawn_bundle((Position(3.0),));
    let _ = c; // no Rare

    let stored: Vec<_> = sorted_by_id(world.iter_sparse::<Rare>().map(|(e, r)| (e, r.0)).collect());
    assert_eq!(stored, vec![(a, 10), (b, 20)]);

    // Unregistered types iterate empty / report zero, even if the type
    // exists as a dense archetype component.
    assert_eq!(world.iter_sparse::<Velocity>().count(), 0);
    assert_eq!(world.sparse_len::<Velocity>(), 0);
}
