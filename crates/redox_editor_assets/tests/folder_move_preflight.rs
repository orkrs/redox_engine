use redox_editor_assets::AssetService;

#[test]
fn existing_single_asset_move_cannot_move_a_registered_gltf_folder() {
    let root = std::env::temp_dir().join(format!("redox-folder-baseline-{}",std::process::id()));
    std::fs::create_dir_all(root.join("pack")).unwrap();
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../redox_asset/tests/data");
    std::fs::copy(fixture.join("mixed_static_lift.gltf"),root.join("pack/a.gltf")).unwrap();
    std::fs::copy(fixture.join("mixed_static_lift.gltf"),root.join("pack/b.gltf")).unwrap();
    std::fs::copy(fixture.join("Lift.bin"),root.join("pack/Lift.bin")).unwrap();
    let mut service = AssetService::open(&root).unwrap();
    assert!(service.registry().guid_of("pack/a.gltf").is_some());
    assert!(service.registry().guid_of("pack/b.gltf").is_some());
    let error = service.move_asset("pack","renamed").unwrap_err().to_string();
    eprintln!("single asset API rejects directory: {error}");
    assert!(error.contains("pack"));
    assert!(root.join("pack/a.gltf").is_file() && !root.join("renamed").exists());
    drop(service);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn shared_dependencies_plan_preserves_both_guids_and_is_read_only() {
    use redox_editor_assets::folder_move::preview_gltf_folder_move;
    let root = std::env::temp_dir().join(format!("redox-folder-preview-{}",std::process::id()));
    std::fs::create_dir_all(root.join("pack")).unwrap();
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../redox_asset/tests/data");
    let mut model: serde_json::Value = serde_json::from_slice(&std::fs::read(
        fixture.join("mixed_static_lift.gltf")).unwrap()).unwrap();
    model["images"] = serde_json::json!([{"uri":"Shared%20Color.png"}]);
    let bytes = serde_json::to_vec(&model).unwrap();
    for file in ["a.gltf","b.gltf"] {
        std::fs::write(root.join("pack").join(file),&bytes).unwrap();
    }
    std::fs::copy(fixture.join("Lift.bin"),root.join("pack/Lift.bin")).unwrap();
    image::RgbaImage::from_pixel(1,1,image::Rgba([1,2,3,255])).save(root.join("pack/Shared Color.png")).unwrap();
    let service = AssetService::open(&root).unwrap();
    let registry = service.registry();
    let entries = || {
        let mut files: Vec<_> = std::fs::read_dir(root.join("pack")).unwrap().map(|file| {
            let path = file.unwrap().path();
            (path.file_name().unwrap().to_owned(),std::fs::read(path).unwrap())
        }).collect();
        files.sort();
        files
    };
    let before = entries();
    let plan = preview_gltf_folder_move(registry,"pack","renamed").unwrap();
    for file in ["a.gltf","b.gltf"] {
        let old = format!("pack/{file}");
        let entry = plan.assets.iter().find(|entry| entry.from==old).unwrap();
        assert_eq!(entry.to,format!("renamed/{file}"));
        assert_eq!(Some(entry.guid),registry.guid_of(&old));
    }
    assert_eq!(plan.files_in_subtree,before.len());
    assert!(!root.join("renamed").exists());
    std::fs::create_dir(root.join("renamed")).unwrap();
    std::fs::write(root.join("renamed/keep"),b"unchanged").unwrap();
    assert!(preview_gltf_folder_move(registry,"pack","renamed").unwrap_err().contains("already exists"));
    assert_eq!(std::fs::read(root.join("renamed/keep")).unwrap(),b"unchanged");
    assert_eq!(entries(),before);
    assert!(preview_gltf_folder_move(registry,"pack","pack/nested").is_err());
    std::fs::copy(root.join("pack/Lift.bin"),root.join("Lift.bin")).unwrap();
    model["buffers"][0]["uri"] = serde_json::json!("../Lift.bin");
    std::fs::write(root.join("pack/b.gltf"),serde_json::to_vec(&model).unwrap()).unwrap();
    assert!(preview_gltf_folder_move(registry,"pack","new").unwrap_err().contains("cross the folder boundary"));
    std::fs::write(root.join("pack/b.gltf"),&bytes).unwrap();
    drop(service);
    model["buffers"][0]["uri"] = serde_json::json!("../pack/Lift.bin");
    model["images"][0]["uri"] = serde_json::json!("../pack/Shared%20Color.png");
    std::fs::create_dir(root.join("outside")).unwrap();
    std::fs::write(root.join("outside/peer.gltf"),serde_json::to_vec(&model).unwrap()).unwrap();
    let service = AssetService::open(&root).unwrap();
    let blocked = preview_gltf_folder_move(service.registry(),"pack","new").unwrap_err();
    eprintln!("incoming folder-move diagnosis: {blocked}");
    assert!(blocked.contains("outside/peer.gltf → pack/Lift.bin"),"{blocked}");
    assert!(blocked.contains("outside/peer.gltf → pack/Shared Color.png"),"{blocked}");
    assert!(blocked.contains("outside this folder"),"{blocked}");
    assert!(blocked.contains("outside/peer.gltf") && blocked.contains("cross the folder boundary"));
    assert_eq!(entries(),before);
    assert!(!root.join("new").exists());
    drop(service);
    std::fs::remove_dir_all(&root).unwrap();
}
