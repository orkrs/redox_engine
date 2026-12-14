//! F4-08: side-storage relations — indexes, dedup, despawn cleanup, cascades.

use redox_ecs::{RelationDesc, World};

#[derive(Clone, Copy, Debug, PartialEq)]
struct Marker(u32);

struct ChildOf;
struct Owns;
struct Link;

fn entity(world: &mut World, seed: u32) -> redox_ecs::Entity {
    world.spawn_bundle((Marker(seed),))
}

#[test]
fn add_and_query_both_directions_with_dedup() {
    let mut world = World::new();
    let a = entity(&mut world, 1);
    let b = entity(&mut world, 2);
    let c = entity(&mut world, 3);

    assert!(world.add_relation::<Link>(a, b));
    assert!(world.add_relation::<Link>(a, c));
    assert!(
        !world.add_relation::<Link>(a, b),
        "duplicate edge deduplicated"
    );

    assert_eq!(world.relations_of::<Link>(a), &[b, c]);
    assert_eq!(world.sources_of::<Link>(b), &[a]);
    assert!(world.has_relation::<Link>(a, c));
    assert!(!world.has_relation::<Link>(b, a), "edges are directed");
    assert_eq!(world.relation_count::<Link>(), 2);
    assert!(world.relations_of::<Unregistered>(a).is_empty());
    assert_eq!(world.relation_count::<Unregistered>(), 0);
}

struct Unregistered;

#[test]
fn remove_updates_both_indexes() {
    let mut world = World::new();
    let a = entity(&mut world, 1);
    let b = entity(&mut world, 2);

    assert!(world.add_relation::<Link>(a, b));
    assert!(world.remove_relation::<Link>(a, b));
    assert!(
        !world.remove_relation::<Link>(a, b),
        "second remove is a no-op"
    );
    assert!(world.relations_of::<Link>(a).is_empty());
    assert!(world.sources_of::<Link>(b).is_empty());
    assert_eq!(world.relation_count::<Link>(), 0);
    assert!(!world.remove_relation::<Unregistered>(a, b));
}

#[test]
fn register_relation_keeps_first_desc() {
    let mut world = World::new();
    let desc = RelationDesc {
        cascade_target_deletes_sources: true,
        cascade_source_deletes_targets: false,
    };
    assert!(world.register_relation::<Link>(desc));
    assert!(!world.register_relation::<Link>(RelationDesc::default()));
    assert_eq!(world.relation_desc::<Link>(), Some(desc));
    assert_eq!(world.relation_desc::<Unregistered>(), None);
}

#[test]
fn despawn_cleans_edges_without_cascade_by_default() {
    let mut world = World::new();
    let parent = entity(&mut world, 1);
    let child = entity(&mut world, 2);
    world.add_relation::<ChildOf>(child, parent);

    world.despawn(parent);
    assert_eq!(world.get_component::<Marker>(child).map(|m| m.0), Some(2));
    assert!(world.relations_of::<ChildOf>(child).is_empty());
    assert_eq!(world.relation_count::<ChildOf>(), 0);
}

#[test]
fn cascade_target_deletes_sources_is_transitive() {
    let mut world = World::new();
    world.register_relation::<ChildOf>(RelationDesc {
        cascade_target_deletes_sources: true,
        ..Default::default()
    });
    let root = entity(&mut world, 1);
    let child = entity(&mut world, 2);
    let grandchild = entity(&mut world, 3);
    world.add_relation::<ChildOf>(child, root);
    world.add_relation::<ChildOf>(grandchild, child);

    world.despawn(root);
    assert!(world.get_component::<Marker>(root).is_none());
    assert!(
        world.get_component::<Marker>(child).is_none(),
        "child cascaded"
    );
    assert!(
        world.get_component::<Marker>(grandchild).is_none(),
        "grandchild cascaded transitively"
    );
    assert_eq!(world.relation_count::<ChildOf>(), 0);
}

#[test]
fn cascade_source_deletes_targets() {
    let mut world = World::new();
    world.register_relation::<Owns>(RelationDesc {
        cascade_source_deletes_targets: true,
        ..Default::default()
    });
    let owner = entity(&mut world, 1);
    let owned = entity(&mut world, 2);
    let bystander = entity(&mut world, 3);
    world.add_relation::<Owns>(owner, owned);
    world.add_relation::<Owns>(bystander, owned);

    world.despawn(owner);
    assert!(
        world.get_component::<Marker>(owned).is_none(),
        "owned cascaded"
    );
    assert_eq!(
        world.get_component::<Marker>(bystander).map(|m| m.0),
        Some(3),
        "bystander survives"
    );
    assert_eq!(world.relation_count::<Owns>(), 0);
}

#[test]
fn cascade_cycle_terminates() {
    let mut world = World::new();
    world.register_relation::<Link>(RelationDesc {
        cascade_source_deletes_targets: true,
        cascade_target_deletes_sources: true,
        ..Default::default()
    });
    let a = entity(&mut world, 1);
    let b = entity(&mut world, 2);
    world.add_relation::<Link>(a, b);
    world.add_relation::<Link>(b, a);

    world.despawn(a);
    assert!(world.get_component::<Marker>(a).is_none());
    assert!(world.get_component::<Marker>(b).is_none());
    assert_eq!(world.relation_count::<Link>(), 0);
}

#[test]
fn clear_relations_removes_outgoing_only() {
    let mut world = World::new();
    let a = entity(&mut world, 1);
    let b = entity(&mut world, 2);
    let c = entity(&mut world, 3);
    world.add_relation::<Link>(a, b);
    world.add_relation::<Link>(a, c);
    world.add_relation::<Link>(c, a);

    assert_eq!(world.clear_relations::<Link>(a), 2);
    assert!(world.relations_of::<Link>(a).is_empty());
    assert_eq!(
        world.relations_of::<Link>(c),
        &[a],
        "incoming edge untouched"
    );
    assert_eq!(world.relation_count::<Link>(), 1);
    assert_eq!(world.clear_relations::<Link>(a), 0);
}

#[test]
fn removing_last_component_cleans_edges_without_cascade() {
    let mut world = World::new();
    world.register_relation::<ChildOf>(RelationDesc {
        cascade_target_deletes_sources: true,
        ..Default::default()
    });
    let parent = entity(&mut world, 1);
    let child = entity(&mut world, 2);
    world.add_relation::<ChildOf>(child, parent);

    // Parent's only component is removed -> despawn_inner path: edges die,
    // but (documented) no cascade on this path.
    assert!(world.remove_component::<Marker>(parent));
    assert_eq!(world.relation_count::<ChildOf>(), 0);
    assert_eq!(
        world.get_component::<Marker>(child).map(|m| m.0),
        Some(2),
        "no cascade on last-component removal"
    );
}

#[test]
fn commands_record_relation_ops() {
    let mut world = World::new();
    let a = entity(&mut world, 1);
    let b = entity(&mut world, 2);
    world.with_commands(|_world, cmds| {
        cmds.add_relation::<Link>(a, b);
    });
    assert!(world.has_relation::<Link>(a, b));
    world.with_commands(|_world, cmds| {
        cmds.remove_relation::<Link>(a, b);
    });
    assert!(!world.has_relation::<Link>(a, b));
}
