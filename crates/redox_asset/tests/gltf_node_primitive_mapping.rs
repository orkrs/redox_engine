use redox_asset::{AssetLoader, GltfLoader, GltfSceneData, load_scene_from_path};

const MODEL: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/data/gltf_mesh_index_mapping.gltf"
);

fn assert_flat_mapping(scene: &GltfSceneData) {
    assert_eq!(scene.meshes.len(), 3);
    assert_eq!(scene.nodes[0].mesh_index, None);
    let slot = scene.nodes[1].mesh_index.expect("node references Mesh1");
    assert_eq!(
        slot, 2,
        "Mesh0 contributes two entries to the primitive array"
    );
    assert_eq!(scene.meshes[slot].name, "selected-mesh1");
    assert_eq!(scene.meshes[slot].material, Some(2));
    assert_eq!(scene.meshes[slot].positions[0], [-0.75, -0.75, 0.0]);
}

#[test]
fn node_mesh_references_target_first_flattened_primitive_in_both_entrypoints() {
    assert_flat_mapping(
        &GltfLoader
            .load(include_bytes!("data/gltf_mesh_index_mapping.gltf"))
            .unwrap(),
    );
    assert_flat_mapping(&load_scene_from_path(std::path::Path::new(MODEL)).unwrap());
}

#[test]
fn selected_mesh_span_excludes_other_document_meshes() {
    let scene = GltfLoader
        .load(include_bytes!("data/gltf_selected_mesh_parts.gltf"))
        .unwrap();
    assert_eq!(scene.meshes.len(), 3);
    assert_eq!(scene.nodes[0].mesh_index, None);
    assert_eq!(scene.nodes[1].mesh_index, Some(1));
    assert_eq!(scene.nodes[1].primitive_count, 2);
    let materials: Vec<_> = scene
        .first_node_primitives()
        .iter()
        .map(|part| part.material)
        .collect();
    assert_eq!(materials, vec![Some(1), Some(2)]);
}

#[test]
fn active_scene_draws_have_composed_transforms_and_reuse_primitive_indices() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/gltf_node_instances.gltf");
    let bytes = include_bytes!("data/gltf_node_instances.gltf");
    for scene in [GltfLoader.load(bytes).unwrap(), load_scene_from_path(&path).unwrap()] {
        let draws = scene.static_draws.unwrap();
        assert_eq!(draws.iter().map(|draw| draw.0).collect::<Vec<_>>(), [1, 2, 1]);
        assert_eq!(draws[0].1[3], [-0.5, -0.75, 0.0, 1.0]);
        assert_eq!(draws[1].1[3], [-1.4, 0.75, 0.0, 1.0]);
        assert_eq!(draws[2].1[0][0], 0.375);
        assert!((draws[2].1[3][0] - 1.3).abs() < 1e-6);
        assert_eq!(draws[2].1[3][1], 0.75);
    }
}
