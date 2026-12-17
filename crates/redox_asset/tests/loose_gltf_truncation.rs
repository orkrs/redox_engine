#[test]
fn loose_external_buffer_cannot_gain_missing_payload_from_alignment_padding() {
    let root = std::env::temp_dir().join(format!("redox-gltf-short-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let file = root.join("fixture.gltf");
    let bin = root.join("mesh.bin");
    std::fs::write(&file, br#"{
        "asset":{"version":"2.0"},
        "buffers":[{"uri":"mesh.bin","byteLength":36}],
        "bufferViews":[{"buffer":0,"byteLength":36}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}]
    }"#).unwrap();
    let bytes: Vec<_> = [0.0_f32, 0., 0., 1., 0., 0., 0., 1., 0.]
        .into_iter().flat_map(f32::to_le_bytes).collect();
    std::fs::write(&bin, &bytes[..35]).unwrap();
    let err = redox_asset::load_scene_from_path(&file).unwrap_err().to_string();
    assert!(err.contains("expected 36 bytes but received 35 bytes"), "{err}");
    std::fs::write(&bin, bytes).unwrap();
    assert_eq!(redox_asset::load_scene_from_path(&file).unwrap().meshes[0].positions.len(), 3);
    std::fs::remove_dir_all(root).unwrap();
}
