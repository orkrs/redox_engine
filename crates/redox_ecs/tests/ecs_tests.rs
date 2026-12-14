#[cfg(test)]
mod ecs_core_tests {
    use redox_ecs::*;

    #[derive(Debug, PartialEq, Clone)]
    struct Position(f32, f32, f32);

    #[derive(Debug, PartialEq, Clone)]
    struct Velocity(f32, f32, f32);

    #[derive(Debug, PartialEq, Clone)]
    struct Health(f32);

    #[derive(Debug, PartialEq, Clone)]
    struct Name(String);

    /// Marker component used to test With/Without filters.
    #[derive(Debug, Clone)]
    struct Player;

    #[test]
    fn test_entity_allocation() {
        let mut world = World::new();
        let e1 = world.spawn();
        let e2 = world.spawn();
        assert_ne!(e1.id(), e2.id());
        assert_eq!(e1.generation(), 0);
        assert_eq!(e2.generation(), 0);
    }

    // -----------------------------------------------------------------------
    // Single-component queries (backward-compat)
    // -----------------------------------------------------------------------

    #[test]
    fn test_add_component_and_query() {
        let mut world = World::new();
        let entity = world.spawn();
        world.add_component(entity, Position(1.0, 2.0, 3.0));
        world.add_component(entity, Health(100.0));

        let query = Query::<&Position>::new();
        let positions: Vec<&Position> = query.iter(&world).collect();
        assert_eq!(positions.len(), 1);
        assert_eq!(*positions[0], Position(1.0, 2.0, 3.0));

        let health_query = Query::<&Health>::new();
        let healths: Vec<&Health> = health_query.iter(&world).collect();
        assert_eq!(healths.len(), 1);
        assert_eq!(*healths[0], Health(100.0));
    }

    #[test]
    fn test_remove_component() {
        let mut world = World::new();
        let entity = world.spawn();
        world.add_component(entity, Position(1.0, 2.0, 3.0));
        world.add_component(entity, Health(100.0));

        let removed = world.remove_component::<Health>(entity);
        assert!(removed);

        let health_query = Query::<&Health>::new();
        let healths: Vec<&Health> = health_query.iter(&world).collect();
        assert_eq!(healths.len(), 0);

        let pos_query = Query::<&Position>::new();
        let positions: Vec<&Position> = pos_query.iter(&world).collect();
        assert_eq!(positions.len(), 1);
    }

    #[test]
    fn test_despawn() {
        let mut world = World::new();
        let entity = world.spawn();
        world.add_component(entity, Position(1.0, 2.0, 3.0));

        world.despawn(entity);

        let pos_query = Query::<&Position>::new();
        let positions: Vec<&Position> = pos_query.iter(&world).collect();
        assert_eq!(positions.len(), 0);
    }

    // -----------------------------------------------------------------------
    // Tuple queries – two components
    // -----------------------------------------------------------------------

    #[test]
    fn test_tuple_query_two_components() {
        let mut world = World::new();

        let e1 = world.spawn();
        world.add_component(e1, Position(1.0, 0.0, 0.0));
        world.add_component(e1, Velocity(10.0, 0.0, 0.0));

        let e2 = world.spawn();
        world.add_component(e2, Position(2.0, 0.0, 0.0));
        // e2 has no Velocity → should NOT appear in the tuple query

        let q = Query::<(&Position, &Velocity)>::new();
        let results: Vec<_> = q.iter(&world).collect();

        assert_eq!(results.len(), 1, "only e1 has both Position and Velocity");
        let (pos, vel) = results[0];
        assert_eq!(*pos, Position(1.0, 0.0, 0.0));
        assert_eq!(*vel, Velocity(10.0, 0.0, 0.0));
    }

    #[test]
    fn test_tuple_query_three_components() {
        let mut world = World::new();

        let e1 = world.spawn();
        world.add_component(e1, Position(1.0, 2.0, 3.0));
        world.add_component(e1, Velocity(4.0, 5.0, 6.0));
        world.add_component(e1, Health(100.0));

        let e2 = world.spawn();
        world.add_component(e2, Position(0.0, 0.0, 0.0));
        world.add_component(e2, Velocity(1.0, 0.0, 0.0));
        // e2 has no Health

        let q = Query::<(&Position, &Velocity, &Health)>::new();
        let results: Vec<_> = q.iter(&world).collect();

        assert_eq!(results.len(), 1, "only e1 has all three components");
        let (pos, vel, hp) = results[0];
        assert_eq!(*pos, Position(1.0, 2.0, 3.0));
        assert_eq!(*vel, Velocity(4.0, 5.0, 6.0));
        assert_eq!(*hp, Health(100.0));
    }

    // -----------------------------------------------------------------------
    // world.query() and world.query_filtered() convenience methods
    // -----------------------------------------------------------------------

    #[test]
    fn test_world_query_convenience() {
        let mut world = World::new();
        let e = world.spawn();
        world.add_component(e, Position(7.0, 8.0, 9.0));
        world.add_component(e, Velocity(1.0, 2.0, 3.0));

        let results: Vec<_> = world
            .query::<(&Position, &Velocity)>()
            .iter(&world)
            .collect();
        assert_eq!(results.len(), 1);
    }

    #[test]
    fn test_world_query_filtered_with() {
        let mut world = World::new();

        // Player entity: has Position + Player
        let player = world.spawn();
        world.add_component(player, Position(1.0, 0.0, 0.0));
        world.add_component(player, Player);

        // Non-player entity: has Position but no Player
        let npc = world.spawn();
        world.add_component(npc, Position(2.0, 0.0, 0.0));

        // Only the player entity should be returned
        let results: Vec<_> = world
            .query_filtered::<&Position, With<Player>>()
            .iter(&world)
            .collect();

        assert_eq!(results.len(), 1);
        assert_eq!(*results[0], Position(1.0, 0.0, 0.0));
    }

    #[test]
    fn test_world_query_filtered_without() {
        let mut world = World::new();

        // Living entity: has Position, no Health component removed
        let alive = world.spawn();
        world.add_component(alive, Position(1.0, 0.0, 0.0));
        world.add_component(alive, Health(50.0));

        // Dead entity: Position only (no Health)
        let dead = world.spawn();
        world.add_component(dead, Position(2.0, 0.0, 0.0));

        // Without<Health> → only the dead entity (no Health component)
        let results: Vec<_> = world
            .query_filtered::<&Position, Without<Health>>()
            .iter(&world)
            .collect();

        assert_eq!(results.len(), 1);
        assert_eq!(*results[0], Position(2.0, 0.0, 0.0));
    }

    #[test]
    fn test_filtered_tuple_query() {
        let mut world = World::new();

        // Entity with all three components
        let full = world.spawn();
        world.add_component(full, Position(1.0, 0.0, 0.0));
        world.add_component(full, Velocity(1.0, 0.0, 0.0));
        world.add_component(full, Player);

        // Entity with Position + Velocity but no Player marker
        let partial = world.spawn();
        world.add_component(partial, Position(2.0, 0.0, 0.0));
        world.add_component(partial, Velocity(2.0, 0.0, 0.0));

        let results: Vec<_> = world
            .query_filtered::<(&Position, &Velocity), With<Player>>()
            .iter(&world)
            .collect();

        assert_eq!(results.len(), 1, "only the full entity passes the filter");
        assert_eq!(*results[0].0, Position(1.0, 0.0, 0.0));
    }

    // -----------------------------------------------------------------------
    // Mutable tuple query
    // -----------------------------------------------------------------------

    #[test]
    fn test_mutable_single_component_query() {
        let mut world = World::new();
        let e = world.spawn();
        world.add_component(e, Health(100.0));

        // Mutably iterate and modify
        {
            let q = Query::<&mut Health>::new();
            for hp in q.iter_mut(&mut world) {
                hp.0 -= 10.0;
            }
        }

        assert_eq!(world.get_component::<Health>(e).unwrap().0, 90.0);
    }

    #[test]
    fn test_mutable_tuple_query() {
        let mut world = World::new();
        let e = world.spawn();
        world.add_component(e, Position(0.0, 0.0, 0.0));
        world.add_component(e, Velocity(1.0, 2.0, 3.0));

        // Apply velocity to position
        {
            let q = Query::<(&mut Position, &Velocity)>::new();
            for (pos, vel) in q.iter_mut(&mut world) {
                pos.0 += vel.0;
                pos.1 += vel.1;
                pos.2 += vel.2;
            }
        }

        let pos = world.get_component::<Position>(e).unwrap();
        assert_eq!(*pos, Position(1.0, 2.0, 3.0));
    }

    // -----------------------------------------------------------------------
    // Multiple entities in same archetype
    // -----------------------------------------------------------------------

    #[test]
    fn test_tuple_query_multiple_entities_same_archetype() {
        let mut world = World::new();

        for i in 0..5u32 {
            let e = world.spawn();
            world.add_component(e, Position(i as f32, 0.0, 0.0));
            world.add_component(e, Velocity(-(i as f32), 0.0, 0.0));
        }

        let q = Query::<(&Position, &Velocity)>::new();
        let results: Vec<_> = q.iter(&world).collect();
        assert_eq!(results.len(), 5);

        // Verify each pair: pos.x + vel.x == 0
        for (pos, vel) in &results {
            assert_eq!(pos.0 + vel.0, 0.0);
        }
    }

    // -----------------------------------------------------------------------
    // Tuple filter combination
    // -----------------------------------------------------------------------

    #[test]
    fn test_tuple_filter_with_and_without() {
        let mut world = World::new();

        // Entity: Position + Player (no Health)
        let player = world.spawn();
        world.add_component(player, Position(1.0, 0.0, 0.0));
        world.add_component(player, Player);

        // Entity: Position + Player + Health
        let healthy_player = world.spawn();
        world.add_component(healthy_player, Position(2.0, 0.0, 0.0));
        world.add_component(healthy_player, Player);
        world.add_component(healthy_player, Health(100.0));

        // Entity: Position only
        let other = world.spawn();
        world.add_component(other, Position(3.0, 0.0, 0.0));

        // Filter: With<Player> AND Without<Health>  → only `player`
        let results: Vec<_> = world
            .query_filtered::<&Position, (With<Player>, Without<Health>)>()
            .iter(&world)
            .collect();

        assert_eq!(results.len(), 1);
        assert_eq!(*results[0], Position(1.0, 0.0, 0.0));
    }

    // -----------------------------------------------------------------------
    // Hierarchy tests (unchanged)
    // -----------------------------------------------------------------------

    #[test]
    fn test_hierarchy() {
        let mut world = World::new();
        let parent = world.spawn();
        let child = world.spawn();

        world.add_component(parent, Name("Parent".to_string()));
        world.add_component(child, Name("Child".to_string()));
        world.add_component(child, Parent(parent));

        let query = Query::<&Parent>::new();
        let parents: Vec<&Parent> = query.iter(&world).collect();
        assert_eq!(parents.len(), 1);
        assert_eq!(parents[0].0, parent);
    }

    // -----------------------------------------------------------------------
    // Events (unchanged)
    // -----------------------------------------------------------------------

    #[test]
    fn test_events() {
        struct TestEvent(i32);
        let mut events = Events::<TestEvent>::new();
        let mut reader = EventReader::new();

        events.send(TestEvent(42));
        events.update();

        let collected: Vec<i32> = reader.iter(&events).map(|e| e.0).collect();
        assert_eq!(collected, vec![42]);

        // Reader consumed the event; a second pass sees nothing.
        assert!(reader.iter(&events).next().is_none());
    }
}

// ---------------------------------------------------------------------------
// Parallel query tests (separate module to keep Rayon import scoped)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod parallel_query_tests {
    use rayon::iter::ParallelIterator;
    use redox_ecs::ParallelQuery;
    use redox_ecs::*;

    #[derive(Debug, Clone, PartialEq)]
    struct Mass(f32);

    #[derive(Debug, Clone, PartialEq)]
    struct Force(f32);

    #[test]
    fn test_par_iter_single_component() {
        let mut world = World::new();
        for i in 0..10u32 {
            let e = world.spawn();
            world.add_component(e, Mass(i as f32));
        }

        let q = Query::<&Mass>::new();
        let sum: f32 = q.par_iter(&world).map(|m| m.0).sum();
        // 0 + 1 + … + 9 = 45
        assert_eq!(sum, 45.0);
    }

    #[test]
    fn test_par_iter_tuple() {
        let mut world = World::new();
        for i in 0..4u32 {
            let e = world.spawn();
            world.add_component(e, Mass(i as f32));
            world.add_component(e, Force(2.0));
        }

        let q = Query::<(&Mass, &Force)>::new();
        let sum: f32 = q.par_iter(&world).map(|(m, f)| m.0 * f.0).sum();
        // (0*2 + 1*2 + 2*2 + 3*2) = 12
        assert_eq!(sum, 12.0);
    }
}
// ---------------------------------------------------------------------------
// Soundness: drop glue, change detection, bundles, Entity fetch
// ---------------------------------------------------------------------------

#[cfg(test)]
mod soundness_tests {
    use redox_ecs::*;
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::sync::atomic::{AtomicUsize, Ordering};

    static ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);
    static DEALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);

    struct CountingAllocator;

    unsafe impl GlobalAlloc for CountingAllocator {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            if layout.size() > 0 {
                ALLOC_COUNT.fetch_add(1, Ordering::SeqCst);
            }
            unsafe { System.alloc(layout) }
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            if layout.size() > 0 {
                DEALLOC_COUNT.fetch_add(1, Ordering::SeqCst);
            }
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    #[cfg_attr(not(miri), global_allocator)]
    static GLOBAL: CountingAllocator = CountingAllocator;

    #[derive(Debug, Clone)]
    struct Name(String);

    #[derive(Debug, Clone, PartialEq)]
    struct Pos(f32);

    #[test]
    #[cfg_attr(miri, ignore = "counting allocator is disabled under Miri")]
    fn despawn_drops_heap_components() {
        let mut world = World::new();
        let e = world.spawn();
        world.add_component(e, Name("leak-me".to_string()));

        let before = DEALLOC_COUNT.load(Ordering::SeqCst);
        world.despawn(e);
        let after = DEALLOC_COUNT.load(Ordering::SeqCst);

        assert!(after > before, "despawn must run drop glue for String");
    }

    #[test]
    #[cfg_attr(miri, ignore = "counting allocator is disabled under Miri")]
    fn component_removal_and_migration_drop_old_values() {
        let mut world = World::new();
        let e = world.spawn();
        world.add_component(e, Name("a".to_string()));
        // Overwrite path drops the previous String.
        world.add_component(e, Name("b".to_string()));
        let before = DEALLOC_COUNT.load(Ordering::SeqCst);
        // Migration path (remove) drops the removed value.
        world.remove_component::<Name>(e);
        let after = DEALLOC_COUNT.load(Ordering::SeqCst);
        assert!(after > before, "remove_component must run drop glue");

        let e2 = world.spawn();
        world.add_component(e2, Pos(1.0));
        world.add_component(e2, Name("c".to_string()));
        let before = DEALLOC_COUNT.load(Ordering::SeqCst);
        drop(world);
        let after = DEALLOC_COUNT.load(Ordering::SeqCst);
        assert!(after > before, "World teardown must run drop glue");
    }

    #[test]
    fn changed_added_semantics() {
        let mut world = World::new();
        let a = world.spawn();
        let b = world.spawn();
        // Components inserted BEFORE begin_frame belong to the previous frame.
        world.add_component(a, Pos(0.0));
        world.add_component(b, Pos(0.0));
        world.begin_frame();
        // Components inserted AFTER begin_frame are "added this frame".
        let c = world.spawn();
        world.add_component(c, Pos(9.0));
        // Entity c was inserted this frame → visible to BOTH Added and Changed
        // (adding a component counts as a change, mirroring Bevy semantics).
        let mut changed: Vec<f32> = world
            .query_filtered::<&Pos, Changed<Pos>>()
            .iter(&world)
            .map(|p| p.0)
            .collect();
        changed.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert_eq!(changed, vec![9.0]);

        // Write via get_component_mut → visible to Changed.
        *world.get_component_mut::<Pos>(a).unwrap() = Pos(1.0);
        let mut changed: Vec<f32> = world
            .query_filtered::<&Pos, Changed<Pos>>()
            .iter(&world)
            .map(|p| p.0)
            .collect();
        changed.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert_eq!(changed, vec![1.0, 9.0]);

        // Added matches only rows inserted this frame (entity c).
        let mut added: Vec<f32> = world
            .query_filtered::<&Pos, Added<Pos>>()
            .iter(&world)
            .map(|p| p.0)
            .collect();
        added.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert_eq!(added, vec![9.0]);
    }

    #[test]
    fn mutable_iteration_stamps_changed() {
        let mut world = World::new();
        let a = world.spawn();
        world.add_component(a, Pos(5.0));
        world.begin_frame();

        {
            for p in world.query::<&mut Pos>().iter_mut(&mut world) {
                p.0 += 1.0;
            }
        }

        let changed: Vec<f32> = world
            .query_filtered::<&Pos, Changed<Pos>>()
            .iter(&world)
            .map(|p| p.0)
            .collect();
        assert_eq!(changed, vec![6.0]);
    }

    #[test]
    fn bundle_spawn_single_archetype_step() {
        let mut world = World::new();

        #[derive(Debug, Clone, PartialEq)]
        struct Vel(f32);

        let e = world.spawn_bundle((Pos(7.0), Name("bundled".to_string()), Vel(1.0)));
        assert_eq!(world.get_component::<Pos>(e).unwrap().0, 7.0);
        assert_eq!(
            world.get_component::<Name>(e).unwrap().0,
            "bundled".to_string()
        );
        assert_eq!(world.archetype_count(), 1);
    }

    #[test]
    fn entity_fetch_in_query() {
        let mut world = World::new();
        let a = world.spawn();
        world.add_component(a, Pos(3.0));

        let results: Vec<(Entity, &Pos)> = world.query::<(Entity, &Pos)>().iter(&world).collect();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].0, a);
        assert_eq!(results[0].1.0, 3.0);
    }
}

// ---------------------------------------------------------------------------
// Compile-fail: two live mutable iterators over the same world are rejected
// ---------------------------------------------------------------------------

#[cfg(test)]
mod compile_fail_tests {
    #[test]
    fn aliasing_iter_mut_is_rejected() {
        let t = trybuild::TestCases::new();
        t.compile_fail("tests/compile_fail/*.rs");
    }
}

// ---------------------------------------------------------------------------
// Phase 4: archetype-transition cache (F4-04) and column dirty state (F4-05)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod phase4_transition_and_dirty_tests {
    use redox_ecs::*;

    #[derive(Debug, Clone, PartialEq)]
    struct Pos(f32);

    #[derive(Debug, Clone, PartialEq)]
    struct Vel(f32);

    fn changed_entities(world: &World) -> Vec<Entity> {
        let mut entities: Vec<Entity> = world
            .query_filtered::<(Entity, &Pos), Changed<Pos>>()
            .iter(world)
            .map(|(e, _)| e)
            .collect();
        entities.sort_by_key(|e| e.id());
        entities
    }

    fn added_entities(world: &World) -> Vec<Entity> {
        let mut entities: Vec<Entity> = world
            .query_filtered::<(Entity, &Pos), Added<Pos>>()
            .iter(world)
            .map(|(e, _)| e)
            .collect();
        entities.sort_by_key(|e| e.id());
        entities
    }

    #[test]
    fn add_transition_hits_on_second_migration() {
        let mut world = World::new();
        // `spawn_bundle` goes through `find_or_create_archetype` directly,
        // so it must not touch the transition cache.
        let e1 = world.spawn_bundle((Pos(1.0),));
        let e2 = world.spawn_bundle((Pos(2.0),));
        assert_eq!(world.transition_cache_stats(), (0, 0));

        world.add_component(e1, Vel(10.0));
        let (hits, misses) = world.transition_cache_stats();
        assert_eq!((hits, misses), (0, 1), "first migration is a miss");

        world.add_component(e2, Vel(20.0));
        let (hits, misses) = world.transition_cache_stats();
        assert!(hits >= 1, "second migration of the same pair must hit");
        assert!(misses >= 1);

        // Values survive both the miss and the hit migration.
        assert_eq!(world.get_component::<Pos>(e1), Some(&Pos(1.0)));
        assert_eq!(world.get_component::<Vel>(e1), Some(&Vel(10.0)));
        assert_eq!(world.get_component::<Pos>(e2), Some(&Pos(2.0)));
        assert_eq!(world.get_component::<Vel>(e2), Some(&Vel(20.0)));
    }

    #[test]
    fn remove_transition_hits_on_second_migration() {
        let mut world = World::new();
        let e1 = world.spawn_bundle((Pos(1.0), Vel(10.0)));
        let e2 = world.spawn_bundle((Pos(2.0), Vel(20.0)));

        assert!(world.remove_component::<Vel>(e1));
        let (hits, misses) = world.transition_cache_stats();
        assert_eq!((hits, misses), (0, 1), "first removal migration is a miss");

        assert!(world.remove_component::<Vel>(e2));
        let (hits, misses) = world.transition_cache_stats();
        assert!(hits >= 1, "second removal of the same pair must hit");
        assert!(misses >= 1);

        // Removing again is a no-op and does not go through the cache.
        assert!(!world.remove_component::<Vel>(e1));
        assert_eq!(world.transition_cache_stats(), (hits, misses));

        assert_eq!(world.get_component::<Pos>(e1), Some(&Pos(1.0)));
        assert_eq!(world.get_component::<Pos>(e2), Some(&Pos(2.0)));
        assert_eq!(world.get_component::<Vel>(e1), None);
        assert_eq!(world.get_component::<Vel>(e2), None);
    }

    #[test]
    fn despawn_then_remigrate_preserves_values() {
        let mut world = World::new();
        let a = world.spawn_bundle((Pos(1.0),));
        let b = world.spawn_bundle((Pos(2.0),));
        let c = world.spawn_bundle((Pos(3.0),));
        // Despawning `a` swap-moves `c` into row 0 of the Pos archetype.
        world.despawn(a);

        // First migration (miss) for `b`, then the cached path (hit) for
        // the entity that was swap-moved by the despawn.
        world.add_component(b, Vel(20.0));
        world.add_component(c, Vel(30.0));
        let (hits, misses) = world.transition_cache_stats();
        assert!(hits >= 1 && misses >= 1);
        assert_eq!(world.get_component::<Pos>(b), Some(&Pos(2.0)));
        assert_eq!(world.get_component::<Vel>(b), Some(&Vel(20.0)));
        assert_eq!(world.get_component::<Pos>(c), Some(&Pos(3.0)));
        assert_eq!(world.get_component::<Vel>(c), Some(&Vel(30.0)));

        // Same behavioural check on the removal side: despawn swap-moves
        // one entity, then removing a component must keep its other values.
        // (Cache-hit removals are covered by
        // `remove_transition_hits_on_second_migration` above.)
        let d = world.spawn_bundle((Pos(4.0), Vel(40.0)));
        let e = world.spawn_bundle((Pos(5.0), Vel(50.0)));
        world.despawn(d);
        assert!(world.remove_component::<Vel>(e));
        assert_eq!(world.get_component::<Pos>(e), Some(&Pos(5.0)));
        assert_eq!(world.get_component::<Vel>(e), None);
        // Removing the only remaining component still despawns (unchanged).
        assert!(world.remove_component::<Pos>(e));
        assert_eq!(world.get_component::<Pos>(e), None);
        assert_eq!(world.get_component::<Pos>(b), Some(&Pos(2.0)));
    }

    #[test]
    fn mark_changed_and_dirty_fast_reject() {
        let mut world = World::new();
        let a = world.spawn_bundle((Pos(1.0),));
        let b = world.spawn_bundle((Pos(2.0),));
        let tick_before = world.component_tick::<Pos>(a).expect("a has Pos");

        world.begin_frame();
        // No writes since `begin_frame`: the column-level fast reject must
        // skip the archetype and the query yields nothing.
        assert!(changed_entities(&world).is_empty());

        // Absent components / component-less entities are not stamped.
        assert!(!world.mark_changed::<Vel>(a));
        let bare = world.spawn();
        assert!(!world.mark_changed::<Pos>(bare));

        // `mark_changed` stamps only `a`, in the same frame.
        assert!(world.mark_changed::<Pos>(a));
        assert!(world.component_tick::<Pos>(a).unwrap() > tick_before);
        assert_eq!(changed_entities(&world), vec![a]);

        // Next frame with no writes: empty again (no false negatives stuck on).
        world.begin_frame();
        assert!(changed_entities(&world).is_empty());

        // Mutation through `get_component_mut` is visible to `Changed`, and
        // again exactly one entity of the shared archetype is yielded — the
        // fast reject must not hide it.
        world.get_component_mut::<Pos>(b).unwrap().0 = 22.0;
        assert_eq!(changed_entities(&world), vec![b]);
        assert_eq!(world.get_component::<Pos>(b), Some(&Pos(22.0)));
    }

    #[test]
    fn component_ticks_increase_and_added_tick_is_stable() {
        let mut world = World::new();
        let a = world.spawn_bundle((Pos(1.0),));

        let added = world.component_added_tick::<Pos>(a).expect("a has Pos");
        let changed0 = world.component_tick::<Pos>(a).expect("a has Pos");
        assert_eq!(changed0, added, "insertion stamps both ticks");
        assert_eq!(world.component_tick::<Vel>(a), None);
        assert_eq!(world.component_added_tick::<Vel>(a), None);
        let bare = world.spawn();
        assert_eq!(world.component_tick::<Pos>(bare), None);

        world.begin_frame();
        world.get_component_mut::<Pos>(a).unwrap().0 = 2.0;
        let changed1 = world.component_tick::<Pos>(a).unwrap();
        assert!(changed1 > changed0, "mutation must bump the change tick");
        assert_eq!(
            world.component_added_tick::<Pos>(a),
            Some(added),
            "mutation must not move the added tick"
        );

        // Overwrite via `add_component` (replace path) likewise.
        world.add_component(a, Pos(3.0));
        let changed2 = world.component_tick::<Pos>(a).unwrap();
        assert!(changed2 > changed1);
        assert_eq!(world.component_added_tick::<Pos>(a), Some(added));

        // Explicit stamp bumps the change tick once more.
        assert!(world.mark_changed::<Pos>(a));
        assert!(world.component_tick::<Pos>(a).unwrap() > changed2);
    }

    #[test]
    fn added_fast_reject_and_replace_is_not_an_addition() {
        let mut world = World::new();
        let a = world.spawn_bundle((Pos(1.0),));

        world.begin_frame();
        assert!(added_entities(&world).is_empty());

        // Overwrite is a change but not an addition.
        world.add_component(a, Pos(9.0));
        assert_eq!(changed_entities(&world), vec![a]);
        assert!(
            added_entities(&world).is_empty(),
            "replace must not update the added stamp / column added summary"
        );

        // A genuine insertion this frame is visible to `Added`, while the
        // overwritten row still only shows up in `Changed`.
        let c = world.spawn_bundle((Pos(7.0),));
        assert_eq!(added_entities(&world), vec![c]);
        let mut both = changed_entities(&world);
        both.sort_by_key(|e| e.id());
        let mut expected = vec![a, c];
        expected.sort_by_key(|e| e.id());
        assert_eq!(both, expected);
    }
}
