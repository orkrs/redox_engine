//! F4-09: deferred observers — kinds, ordering vs inline hooks, reentrancy.

use redox_ecs::{ObsKind, World};

#[derive(Clone, Copy, Debug, PartialEq)]
struct A(i32);
#[derive(Clone, Copy, Debug, PartialEq)]
struct B(i32);
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rare(i32);

#[derive(Default)]
struct Log(Vec<String>);

fn world_with_log() -> World {
    let mut world = World::new();
    world.insert_resource(Log::default());
    world
}

fn log_of(world: &World) -> Vec<String> {
    world.get_resource::<Log>().expect("log resource").0.clone()
}

fn recorder(label: &'static str) -> impl Fn(&mut World, redox_ecs::Entity, ObsKind) + Send + Sync {
    move |world, entity, _kind| {
        world
            .get_resource_mut::<Log>()
            .expect("log resource")
            .0
            .push(format!("{label}:{}", entity.id()));
    }
}

#[test]
fn added_fires_on_add_and_bundle_spawn_set_on_overwrite() {
    let mut world = world_with_log();
    world.observe_added::<A>(recorder("added"));
    world.observe_set::<A>(recorder("set"));

    let e = world.spawn();
    world.add_component(e, A(1));
    world.add_component(e, A(2)); // overwrite -> Set, not Added
    let e2 = world.spawn_bundle((A(3), B(4)));

    let log = log_of(&world);
    assert_eq!(
        log,
        vec![
            format!("added:{}", e.id()),
            format!("set:{}", e.id()),
            format!("added:{}", e2.id()),
        ]
    );
    assert_eq!(world.pending_observer_events(), 0, "drained at op end");
}

#[test]
fn mark_changed_fires_set_but_get_component_mut_does_not() {
    let mut world = world_with_log();
    world.observe_set::<A>(recorder("set"));
    let e = world.spawn_bundle((A(1),));

    world.get_component_mut::<A>(e).expect("has A").0 = 5;
    assert!(log_of(&world).is_empty(), "get_component_mut emits no Set");

    assert!(world.mark_changed::<A>(e));
    assert_eq!(log_of(&world), vec![format!("set:{}", e.id())]);

    // Missing component: no stamp, no event.
    let bare = world.spawn();
    assert!(!world.mark_changed::<A>(bare));
    assert_eq!(log_of(&world).len(), 1);
}

#[test]
fn removed_fires_on_remove_and_despawn() {
    let mut world = world_with_log();
    world.observe_removed::<A>(recorder("removed"));

    let e = world.spawn_bundle((A(1), B(2)));
    assert!(world.remove_component::<A>(e));
    assert!(!world.remove_component::<A>(e), "already gone: no event");

    let e2 = world.spawn_bundle((A(3),));
    world.despawn(e2);

    assert_eq!(
        log_of(&world),
        vec![
            format!("removed:{}", e.id()),
            format!("removed:{}", e2.id())
        ]
    );
}

#[test]
fn inline_hooks_run_before_observer_delivery() {
    let mut world = world_with_log();
    world.on_add::<A>(|world, _e| {
        world
            .get_resource_mut::<Log>()
            .expect("log resource")
            .0
            .push("hook".to_owned());
    });
    world.observe_added::<A>(recorder("obs"));

    let e = world.spawn();
    world.add_component(e, A(1));
    let log = log_of(&world);
    assert_eq!(log[0], "hook", "inline hook first");
    assert_eq!(log[1], format!("obs:{}", e.id()));
}

#[test]
fn reentrant_observer_chain_delivers_in_same_drain() {
    let mut world = world_with_log();
    world.observe_added::<A>(|world, entity, _kind| {
        world
            .get_resource_mut::<Log>()
            .expect("log resource")
            .0
            .push("a".to_owned());
        // Mutating from inside a handler: allowed, event queues behind.
        world.add_component(entity, B(7));
    });
    world.observe_added::<B>(|world, _entity, _kind| {
        world
            .get_resource_mut::<Log>()
            .expect("log resource")
            .0
            .push("b".to_owned());
    });

    let e = world.spawn();
    world.add_component(e, A(1));

    assert_eq!(world.get_component::<B>(e).map(|b| b.0), Some(7));
    assert_eq!(log_of(&world), vec!["a".to_owned(), "b".to_owned()]);
}

#[test]
fn observer_may_despawn_the_entity() {
    let mut world = world_with_log();
    world.observe_added::<A>(|world, entity, _kind| {
        world.despawn(entity);
    });
    world.observe_removed::<A>(recorder("removed"));

    let e = world.spawn();
    world.add_component(e, A(1));

    assert!(
        world.get_component::<A>(e).is_none(),
        "despawned by observer"
    );
    assert_eq!(log_of(&world), vec![format!("removed:{}", e.id())]);
}

#[test]
fn reentrant_flush_is_a_safe_noop() {
    let mut world = world_with_log();
    // First handler tries to flush reentrantly; second must still fire.
    world.observe_added::<A>(|world, _e, _kind| {
        world.flush_observers();
        world
            .get_resource_mut::<Log>()
            .expect("log resource")
            .0
            .push("first".to_owned());
    });
    world.observe_added::<A>(recorder("second"));

    let e = world.spawn();
    world.add_component(e, A(1));
    assert_eq!(
        log_of(&world),
        vec!["first".to_owned(), format!("second:{}", e.id())]
    );
}

#[test]
fn bundle_spawn_events_are_fifo_in_component_order() {
    let mut world = world_with_log();
    world.observe_added::<A>(recorder("A"));
    world.observe_added::<B>(recorder("B"));

    let e = world.spawn_bundle((A(1), B(2)));
    assert_eq!(
        log_of(&world),
        vec![format!("A:{}", e.id()), format!("B:{}", e.id())]
    );
}

#[test]
fn sparse_components_observe_too() {
    let mut world = world_with_log();
    assert!(world.register_sparse::<Rare>());
    world.observe_added::<Rare>(recorder("added"));
    world.observe_removed::<Rare>(recorder("removed"));

    let e = world.spawn();
    world.add_component(e, Rare(1));
    world.despawn(e);

    assert_eq!(
        log_of(&world),
        vec![format!("added:{}", e.id()), format!("removed:{}", e.id())]
    );
}

#[test]
fn generic_observe_receives_kind() {
    let mut world = world_with_log();
    world.observe::<A>(ObsKind::Added, |world, _e, kind| {
        assert_eq!(kind, ObsKind::Added);
        world
            .get_resource_mut::<Log>()
            .expect("log resource")
            .0
            .push("kind-ok".to_owned());
    });
    let e = world.spawn();
    world.add_component(e, A(1));
    assert_eq!(log_of(&world), vec!["kind-ok".to_owned()]);
}
