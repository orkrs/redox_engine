//! F4-10: prefab v1 snapshots — capture, clone isolation, hierarchy rebuild.

use redox_ecs::{Children, Parent, World, set_parent};
use std::any::TypeId;

#[derive(Clone, Debug, PartialEq)]
struct Name(String);
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pos(f32);
#[derive(Debug)]
struct NotCloneable(u32);

fn build_tree(world: &mut World) -> (redox_ecs::Entity, redox_ecs::Entity, redox_ecs::Entity) {
    let parent = world.spawn_bundle((Pos(1.0), Name("root".to_owned())));
    let child_a = world.spawn_bundle((Pos(2.0), Name("a".to_owned())));
    let child_b = world.spawn_bundle((Pos(3.0),));
    set_parent(world, child_a, parent);
    set_parent(world, child_b, parent);
    (parent, child_a, child_b)
}

fn register_all(world: &mut World) {
    assert!(world.register_cloneable::<Pos>());
    assert!(world.register_cloneable::<Name>());
    assert!(
        !world.register_cloneable::<Pos>(),
        "second registration is false"
    );
}

#[test]
fn spawn_reproduces_hierarchy_and_values() {
    let mut world = World::new();
    register_all(&mut world);
    let (parent, _a, _b) = build_tree(&mut world);

    let prefab = world.capture_prefab(parent).expect("capture succeeds");
    assert_eq!(prefab.entity_count(), 3);

    let inst = world.spawn_prefab(&prefab);
    assert_ne!(inst, parent);
    assert_eq!(world.get_component::<Pos>(inst).map(|p| p.0), Some(1.0));
    assert_eq!(
        world.get_component::<Name>(inst).map(|n| n.0.as_str()),
        Some("root")
    );

    let kids = world
        .get_component::<Children>(inst)
        .expect("instance has Children")
        .list
        .clone();
    assert_eq!(kids.len(), 2, "exactly the instance's own children");
    let positions: Vec<f32> = kids
        .iter()
        .map(|k| world.get_component::<Pos>(*k).expect("child Pos").0)
        .collect();
    assert_eq!(positions, vec![2.0, 3.0]);
    for kid in &kids {
        assert_eq!(world.get_component::<Parent>(*kid).map(|p| p.0), Some(inst));
    }
}

#[test]
fn instance_mutation_leaks_nowhere() {
    let mut world = World::new();
    register_all(&mut world);
    let (parent, _a, _b) = build_tree(&mut world);
    let prefab = world.capture_prefab(parent).expect("capture");

    let inst1 = world.spawn_prefab(&prefab);
    world
        .get_component_mut::<Name>(inst1)
        .expect("name")
        .0
        .push_str("-mutated");
    world.get_component_mut::<Pos>(inst1).expect("pos").0 = 99.0;

    // Source untouched.
    assert_eq!(
        world.get_component::<Name>(parent).map(|n| n.0.as_str()),
        Some("root")
    );
    assert_eq!(world.get_component::<Pos>(parent).map(|p| p.0), Some(1.0));

    // Sibling instance gets pristine values (fresh clone per spawn; a
    // shared-heap bug would corrupt or double-free here).
    let inst2 = world.spawn_prefab(&prefab);
    assert_eq!(
        world.get_component::<Name>(inst2).map(|n| n.0.as_str()),
        Some("root")
    );
    assert_eq!(world.get_component::<Pos>(inst2).map(|p| p.0), Some(1.0));
    assert_eq!(
        world.get_component::<Name>(inst1).map(|n| n.0.as_str()),
        Some("root-mutated")
    );
}

#[test]
fn capture_without_clone_glue_lists_missing_types() {
    let mut world = World::new();
    assert!(world.register_cloneable::<Pos>());
    let root = world.spawn_bundle((Pos(1.0), NotCloneable(7)));
    let child = world.spawn_bundle((NotCloneable(8),));
    set_parent(&mut world, child, root);

    let err = world.capture_prefab(root).expect_err("must fail");
    assert_eq!(err.missing, vec![TypeId::of::<NotCloneable>()]);
}

#[test]
fn capture_bare_entity_spawns_bare_entity() {
    let mut world = World::new();
    register_all(&mut world);
    let bare = world.spawn();
    let prefab = world.capture_prefab(bare).expect("bare capture");
    assert_eq!(prefab.entity_count(), 1);

    let inst = world.spawn_prefab(&prefab);
    assert_ne!(inst, bare);
    assert!(world.get_component::<Pos>(inst).is_none());
    assert!(world.get_component::<Parent>(inst).is_none());
}

#[test]
fn deeply_nested_prefab() {
    let mut world = World::new();
    register_all(&mut world);
    let root = world.spawn_bundle((Pos(0.0),));
    let mid = world.spawn_bundle((Pos(1.0),));
    let leaf = world.spawn_bundle((Pos(2.0), Name("leaf".to_owned())));
    set_parent(&mut world, mid, root);
    set_parent(&mut world, leaf, mid);

    let prefab = world.capture_prefab(root).expect("capture");
    assert_eq!(prefab.entity_count(), 3);

    let inst_root = world.spawn_prefab(&prefab);
    let inst_mid = world
        .get_component::<Children>(inst_root)
        .expect("kids")
        .list[0];
    let inst_leaf = world
        .get_component::<Children>(inst_mid)
        .expect("kids")
        .list[0];
    assert_eq!(
        world.get_component::<Pos>(inst_leaf).map(|p| p.0),
        Some(2.0)
    );
    assert_eq!(
        world.get_component::<Name>(inst_leaf).map(|n| n.0.as_str()),
        Some("leaf")
    );
    assert_eq!(
        world.get_component::<Parent>(inst_leaf).map(|p| p.0),
        Some(inst_mid)
    );
}

#[test]
fn prefab_spawn_fires_hooks_and_observers() {
    use redox_ecs::ObsKind;
    #[derive(Default)]
    struct Count(u32);
    let mut world = World::new();
    world.insert_resource(Count::default());
    register_all(&mut world);
    world.on_add::<Pos>(|world, _e| {
        world.get_resource_mut::<Count>().expect("count").0 += 1;
    });
    world.observe::<Pos>(ObsKind::Added, |world, _e, _k| {
        world.get_resource_mut::<Count>().expect("count").0 += 10;
    });

    let root = world.spawn_bundle((Pos(1.0), Name("x".to_owned())));
    let prefab = world.capture_prefab(root).expect("capture");
    // spawn_bundle already fired hook+observer for the source root; reset.
    world.get_resource_mut::<Count>().expect("count").0 = 0;

    let _inst = world.spawn_prefab(&prefab);
    assert_eq!(
        world.get_resource::<Count>().expect("count").0,
        11,
        "inline hook (+1) then deferred observer (+10)"
    );
}
