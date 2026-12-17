use redox_ecs::{Entity,World};
use redox_ecs::hierarchy::{Parent,set_parent};
use redox_editor_core::{GuidResolver,UndoStack};
use redox_editor_scene::{SceneDocument,outliner_ops};
use redox_math::{Mat4,Quat,Transform,Vec3};

fn matrix(world: &World, e: Entity) -> Mat4 {
    let local = world.get_component::<Transform>(e).unwrap().matrix();
    world.get_component::<Parent>(e).map_or(local,|parent| matrix(world,parent.0)*local)
}

#[test]
fn keep_world_reparents_a_branch_without_silent_shear_or_history_pollution() {
    let mut world = World::new();
    let mut registry = redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);
    let mut undo = UndoStack::default();
    let spawn = |world: &mut World,position: Vec3,rotation: Quat,scale: Vec3| {
        let entity = world.spawn();
        world.add_component(entity,Transform { translation:position,rotation,scale });
        (entity,GuidResolver::ensure(world,entity))
    };
    let (parent,pg) = spawn(&mut world,Vec3::new(4.0,2.0,-1.0),Quat::from_rotation_z(0.61),Vec3::new(2.0,1.0,0.5));
    let (uniform,ug) = spawn(&mut world,Vec3::new(3.0,1.0,2.0),Quat::from_rotation_x(0.42),Vec3::splat(1.7));
    let (_singular,sg) = spawn(&mut world,Vec3::ZERO,Quat::IDENTITY,Vec3::new(1.0,0.0,1.0));
    let (branch,bg) = spawn(&mut world,Vec3::new(-1.0,0.5,2.0),Quat::from_rotation_y(0.37),Vec3::ONE);
    let (leaf,lg) = spawn(&mut world,Vec3::new(2.0,0.4,1.0),Quat::from_rotation_z(0.4),Vec3::ONE);
    set_parent(&mut world,leaf,branch);
    let original = [matrix(&world,branch),matrix(&world,leaf)];
    let failed = outliner_ops::reparent(&mut undo,&mut world,&registry,bg,Some(pg),true);
    eprintln!("keep-world nonuniform result={failed:?}; drift={:?}",
        matrix(&world,leaf).w_axis - original[1].w_axis);
    assert!(failed.is_err(),"unrepresentable local shear must not silently move a branch");
    assert!(outliner_ops::reparent(&mut undo,&mut world,&registry,bg,Some(sg),true).is_err());
    assert!(outliner_ops::reparent(&mut undo,&mut world,&registry,bg,Some(lg),true).is_err());
    assert!(undo.entries().is_empty());
    assert!(world.get_component::<Parent>(branch).is_none());
    assert_eq!([matrix(&world,branch),matrix(&world,leaf)],original);

    outliner_ops::reparent(&mut undo,&mut world,&registry,bg,Some(ug),true).unwrap();
    let check = |world: &World,b,l,parent| {
        assert_eq!(world.get_component::<Parent>(b).unwrap().0,parent);
        assert_eq!(world.get_component::<Parent>(l).unwrap().0,b);
        assert!(matrix(world,b).abs_diff_eq(original[0],1e-5));
        assert!(matrix(world,l).abs_diff_eq(original[1],1e-5));
    };
    check(&world,branch,leaf,uniform);
    assert_eq!(undo.entries().len(),1);
    assert!(undo.undo(&mut world,&registry));
    assert!(world.get_component::<Parent>(branch).is_none());
    assert_eq!([matrix(&world,branch),matrix(&world,leaf)],original);
    assert!(undo.redo(&mut world,&registry));
    check(&world,branch,leaf,uniform);
    let path = std::env::temp_dir().join(format!("redox-keep-world-{}.scene.ron",std::process::id()));
    SceneDocument::new("Branch").save_as(&path,&registry,&mut world).unwrap();
    let mut reopened = World::new();
    SceneDocument::open(&path,&registry,&mut reopened).unwrap();
    let b = GuidResolver::resolve(&reopened,bg).unwrap();
    let l = GuidResolver::resolve(&reopened,lg).unwrap();
    let p = GuidResolver::resolve(&reopened,ug).unwrap();
    check(&reopened,b,l,p);
    std::fs::remove_file(path).unwrap();
    assert!(world.get_component::<Parent>(parent).is_none());
}
