use redox_ecs::hierarchy::{Children,Parent,set_parent};
use redox_editor_core::{EditorContext,GuidResolver};
use redox_editor_scene::SceneDocument;
use redox_render::systems::{MaterialParamOverride,MaterialParamOverrides};
use redox_scene::AssetRefs;

fn glb() -> Vec<u8> {
    let mut json = br#" {
        "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
        "nodes":[{"mesh":0}],"meshes":[{"primitives":[{"attributes":{"POSITION":0},"material":0}]}],
        "materials":[{"pbrMetallicRoughness":{"baseColorFactor":[1,1,1,1]}}],
        "buffers":[{"byteLength":36}],"bufferViews":[{"buffer":0,"byteLength":36}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[-1,0,0],"max":[1,1,0]}]
    }"#.to_vec();
    json.resize(json.len().next_multiple_of(4),b' ');
    let mut glb = b"glTF".to_vec();
    for word in [2,(28+json.len()+36) as u32,json.len() as u32,0x4e4f534a] {
        glb.extend(word.to_le_bytes());
    }
    glb.extend(json);
    glb.extend(36_u32.to_le_bytes());
    glb.extend(0x004e4942_u32.to_le_bytes());
    for x in [-1.0_f32,0.0,0.0,1.0,0.0,0.0,0.0,1.0,0.0] { glb.extend(x.to_le_bytes()); }
    glb
}

#[test]
fn duplicate_branch_copies_glb_overrides_independently_and_reopens() {
    let root = std::env::temp_dir().join(format!("redox-duplicate-branch-{}",std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let glb = glb();
    std::fs::write(root.join("shared.glb"),&glb).unwrap();
    let material_fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/materials/example_tint.matgraph");
    let template = std::fs::read_to_string(material_fixture).unwrap();
    let materials = [("a.matgraph",template.replace("example_tint","a")),
        ("b.matgraph",template.replace("example_tint","b").replace("0.8, 0.4, 0.2","0.1, 0.2, 0.9"))];
    for (name,bytes) in &materials { std::fs::write(root.join(name),bytes).unwrap(); }
    let (assets,_) = redox_asset::AssetRegistry::scan(&root).unwrap();
    let asset = assets.guid_of("shared.glb").unwrap().to_string();
    assert_eq!(redox_asset::load_scene_from_path(&root.join("shared.glb")).unwrap().meshes.len(),1);
    let mut registry = redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);
    let ctx = EditorContext::new(registry);
    let tint = |v| MaterialParamOverrides::new(vec![MaterialParamOverride {
        name:"Tint".into(),value:v,
    }]);
    let a_tint = [1.0,0.0,0.0,1.0];
    let b_tint = [0.0,0.0,1.0,1.0];
    let (branch,original) = {
        let mut world = ctx.world.lock();
        let branch = world.spawn();
        world.add_component(branch,redox_math::Transform::default());
        GuidResolver::ensure(&mut world,branch);
        let mut children = Vec::new();
        for (i,value) in [a_tint,b_tint].into_iter().enumerate() {
            let child = world.spawn();
            world.add_component(child,redox_math::Transform::default());
            world.add_component(child,redox_render::MeshHandle::default());
            world.add_component(child,redox_render::systems::MaterialHandle::default());
            world.add_component(child,tint(value));
            let mut refs = AssetRefs::default();
            refs.set("MeshHandle",Some(asset.clone()),Some("shared.glb".into()));
            let material = materials[i].0;
            refs.set("MaterialHandle",Some(assets.guid_of(material).unwrap().to_string()),Some(material.into()));
            world.add_component(child,refs);
            set_parent(&mut world,child,branch);
            children.push(GuidResolver::ensure(&mut world,child));
        }
        (branch,children)
    };
    ctx.selection.lock().set_primary(Some(branch));
    assert!(ctx.commands.lock().run(&ctx,"duplicate"));
    let copy = ctx.selection.lock().primary.unwrap();
    let (copy_guid,copied) = {
        let world = ctx.world.lock();
        let children = world.get_component::<Children>(copy).map(|kids| kids.list.to_vec()).unwrap_or_default();
        eprintln!("Duplicate command made {} descendants (expected 2)",children.len());
        assert_eq!(children.len(),2,"Duplicate must copy the selected branch, not only its transform");
        let ids: Vec<_> = children.iter().map(|entity| GuidResolver::guid_of(&world,*entity).unwrap()).collect();
        assert_ne!(ids,original);
        (GuidResolver::guid_of(&world,copy).unwrap(),ids)
    };
    let verify = |world: &redox_ecs::World, ids: &[redox_scene::EntityGuid], expected: [[f32;4];2]| {
        for (i,guid) in ids.iter().enumerate() {
            let entity = GuidResolver::resolve(world,*guid).unwrap();
            let refs = world.get_component::<AssetRefs>(entity).unwrap().get("MeshHandle").unwrap();
            assert_eq!(refs.guid.as_deref(),Some(asset.as_str()));
            assert_eq!(refs.path.as_deref(),Some("shared.glb"));
            let material = world.get_component::<AssetRefs>(entity).unwrap().get("MaterialHandle").unwrap();
            assert_eq!(material.path.as_deref(),Some(materials[i].0));
            assert_eq!(material.guid.as_deref(),Some(assets.guid_of(materials[i].0).unwrap().to_string().as_str()));
            assert_eq!(world.get_component::<MaterialParamOverrides>(entity).unwrap().get("Tint"),Some(&expected[i]));
        }
    };
    assert_eq!(ctx.undo.lock().entries().len(),1);
    assert!(ctx.undo.lock().undo(&mut ctx.world.lock(),&ctx.registry.lock()));
    for guid in &copied { assert!(GuidResolver::resolve(&ctx.world.lock(),*guid).is_none()); }
    assert!(ctx.undo.lock().redo(&mut ctx.world.lock(),&ctx.registry.lock()));
    let file = root.join("branches.scene.ron");
    let changed = [0.1,0.8,0.2,1.0];
    {
        let mut world = ctx.world.lock();
        verify(&world,&original,[a_tint,b_tint]);
        verify(&world,&copied,[a_tint,b_tint]);
        let child = GuidResolver::resolve(&world,copied[0]).unwrap();
        world.get_component_mut::<MaterialParamOverrides>(child).unwrap().values[0].value=changed;
        verify(&world,&original,[a_tint,b_tint]);
        verify(&world,&copied,[changed,b_tint]);
        SceneDocument::new("Branches").save_as(&file,&ctx.registry.lock(),&mut world).unwrap();
    }
    let mut reopened = redox_ecs::World::new();
    SceneDocument::open_with_assets(&file,&ctx.registry.lock(),&mut reopened,Some(&root)).unwrap();
    verify(&reopened,&original,[a_tint,b_tint]);
    verify(&reopened,&copied,[changed,b_tint]);
    let reopened_root = GuidResolver::resolve(&reopened,copy_guid).unwrap();
    for guid in copied {
        let child = GuidResolver::resolve(&reopened,guid).unwrap();
        assert_eq!(reopened.get_component::<Parent>(child).unwrap().0,reopened_root);
    }
    assert_eq!(std::fs::read(root.join("shared.glb")).unwrap(),glb);
    for (name,bytes) in &materials { assert_eq!(std::fs::read_to_string(root.join(name)).unwrap(),*bytes); }
    if let Some(path) = std::env::var_os("REDOX_DUPLICATE_GLB") {
        std::fs::write(path,&glb).unwrap();
    }
    std::fs::remove_dir_all(root).unwrap();
}
