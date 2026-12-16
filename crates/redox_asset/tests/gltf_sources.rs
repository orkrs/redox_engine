//! Exercise the real asset worker with portable glTF source names.

use std::{
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use redox_asset::{
    AssetManager, AssetSource, AssetStatus, DirSource, GltfSceneData, PakSource, PakWriter,
};
use redox_ecs::World;

const MODEL: &str = "models/triangle.gltf";
const BUFFER: &str = "models/mesh.bin";
const TEXTURE: &str = "textures/base color.png";
const POSITIONS: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
const PIXEL: [u8; 4] = [231, 42, 17, 255];

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("redox_gltf_source_{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).expect("scratch folder");
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn fixture(bin_uri: &str, image_uri: &str) -> Vec<u8> {
    format!(
        r#"{{
        "asset": {{"version":"2.0"}},
        "meshes": [{{"primitives":[{{"attributes":{{"POSITION":0}},"material":0}}]}}],
        "materials": [{{"pbrMetallicRoughness":{{"baseColorTexture":{{"index":0}}}}}}],
        "textures": [{{"source":0}}],
        "images": [{{"uri":"{image_uri}"}}],
        "accessors": [{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3",
                       "min":[0,0,0],"max":[1,1,0]}}],
        "bufferViews": [{{"buffer":0,"byteLength":36}}],
        "buffers": [{{"uri":"{bin_uri}","byteLength":36}}]
    }}"#
    )
    .into_bytes()
}

fn payloads() -> (Vec<u8>, Vec<u8>) {
    let binary = POSITIONS
        .into_iter()
        .flatten()
        .flat_map(f32::to_le_bytes)
        .collect();
    let mut image = Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(1, 1, image::Rgba(PIXEL))
        .write_to(&mut image, image::ImageFormat::Png)
        .expect("encode the fixture PNG");
    (binary, image.into_inner())
}

fn loose_file(root: &Path, path: &str, bytes: &[u8]) {
    let target = root.join(path);
    fs::create_dir_all(target.parent().expect("target parent")).expect("loose parent");
    fs::write(target, bytes).expect("loose file");
}

fn pak_at(path: &Path, files: &[(&str, &[u8])]) -> Arc<PakSource> {
    let mut writer = PakWriter::new();
    for &(key, data) in files {
        writer.add(key, data.to_vec()).expect("archive entries");
    }
    writer.write_to(path).expect("write PAK");
    Arc::new(PakSource::open(path).expect("open PAK"))
}

fn load(root: &Path, source: Arc<dyn AssetSource>) -> (AssetStatus, Option<GltfSceneData>) {
    load_model(root, source, MODEL)
}

fn load_model(
    root: &Path,
    source: Arc<dyn AssetSource>,
    logical_path: &str,
) -> (AssetStatus, Option<GltfSceneData>) {
    let mut manager = AssetManager::new(root);
    manager.set_source(source);
    let handle = manager
        .load_async::<GltfSceneData>(logical_path)
        .expect("enqueue glTF");
    let mut world = World::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        manager.update(&mut world);
        let status = manager.status(handle);
        if matches!(status, AssetStatus::Ready | AssetStatus::Failed) {
            return (status, manager.get(handle).cloned());
        }
        assert!(
            Instant::now() < deadline,
            "timed out loading glTF from source"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn assert_payload(scene: GltfSceneData) {
    assert_eq!(scene.meshes[0].positions, POSITIONS);
    assert_eq!(scene.meshes[0].indices, [0, 1, 2]);
    assert_eq!(scene.textures[0].rgba_bytes, PIXEL);
    assert_eq!(
        scene.materials[0]
            .base_color
            .as_ref()
            .expect("material texture")
            .image_index,
        0
    );
    assert!(scene.materials[0].base_color_texture_path.is_none());
}

#[test]
fn same_triangle_and_texture_load_from_dirsource_and_standalone_pak() {
    let dir = Scratch::new();
    let root = dir.0.join("loose");
    let model = fixture("./mesh.bin", "../textures/base%20color.png");
    let (binary, image) = payloads();
    let files = [
        (MODEL, model.as_slice()),
        (BUFFER, binary.as_slice()),
        (TEXTURE, image.as_slice()),
    ];
    for &(name, data) in &files {
        loose_file(&root, name, data);
    }
    let (_, scene) = load(&root, Arc::new(DirSource::new(&root)));
    assert_payload(scene.expect("DirSource glTF"));

    let pak = pak_at(&dir.0.join("assets.pak"), &files);
    fs::remove_dir_all(&root).expect("no loose tree available at runtime");
    let (_, scene) = load(&root, pak);
    assert_payload(scene.expect("PAK-only glTF"));
}

#[test]
fn missing_packed_buffer_cannot_fall_back_to_an_existing_loose_model() {
    let dir = Scratch::new();
    let model = fixture("./mesh.bin", "../textures/base%20color.png");
    let (binary, image) = payloads();
    loose_file(&dir.0, MODEL, &model);
    loose_file(&dir.0, BUFFER, &binary);
    loose_file(&dir.0, TEXTURE, &image);
    let pak = pak_at(
        &dir.0.join("missing-buffer.pak"),
        &[(MODEL, &model), (TEXTURE, &image)],
    );
    assert_eq!(load(&dir.0, pak).0, AssetStatus::Failed);
}

#[test]
fn standalone_pak_keeps_inline_gltf_data_uris() {
    let dir = Scratch::new();
    let (binary, image) = payloads();
    let model = fixture(
        &format!(
            "data:application/octet-stream;base64,{}",
            base64::encode(binary)
        ),
        &format!("data:image/png;base64,{}", base64::encode(image)),
    );
    let pak = pak_at(&dir.0.join("inline.pak"), &[(MODEL, &model)]);
    let (_, scene) = load(&dir.0, pak);
    assert_payload(scene.expect("inline glTF"));
}

#[test]
fn standalone_pak_keeps_glb_bin_and_image_view() {
    let dir = Scratch::new();
    let (mut binary, image) = payloads();
    let image_offset = binary.len();
    binary.extend_from_slice(&image);
    let json = format!(
        r#"{{
        "asset": {{"version":"2.0"}},
        "meshes": [{{"primitives":[{{"attributes":{{"POSITION":0}},"material":0}}]}}],
        "materials": [{{"pbrMetallicRoughness":{{"baseColorTexture":{{"index":0}}}}}}],
        "textures": [{{"source":0}}],
        "images": [{{"bufferView":1,"mimeType":"image/png"}}],
        "accessors": [{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3",
                       "min":[0,0,0],"max":[1,1,0]}}],
        "bufferViews": [
            {{"buffer":0,"byteLength":36}},
            {{"buffer":0,"byteOffset":{image_offset},"byteLength":{image_len}}}
        ],
        "buffers": [{{"byteLength":{bin_len}}}]
    }}"#,
        image_len = image.len(),
        bin_len = binary.len()
    );
    let mut json = json.into_bytes();
    json.resize(json.len().next_multiple_of(4), b' ');
    binary.resize(binary.len().next_multiple_of(4), 0);
    let mut glb = b"glTF".to_vec();
    glb.extend_from_slice(&2_u32.to_le_bytes());
    glb.extend_from_slice(&((28 + json.len() + binary.len()) as u32).to_le_bytes());
    glb.extend_from_slice(&(json.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"JSON");
    glb.extend(json);
    glb.extend_from_slice(&(binary.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"BIN\0");
    glb.extend(binary);
    let logical = "models/embedded.glb";
    let pak = pak_at(&dir.0.join("embedded.pak"), &[(logical, &glb)]);
    let (_, scene) = load_model(&dir.0, pak, logical);
    assert_payload(scene.expect("embedded GLB"));
}

#[test]
fn reload_uses_the_configured_source_instead_of_the_manager_base_path() {
    let dir = Scratch::new();
    let source_root = dir.0.join("source");
    let base_path = dir.0.join("not-the-source");
    let model = fixture("./mesh.bin", "../textures/base%20color.png");
    let (binary, image) = payloads();
    loose_file(&source_root, MODEL, &model);
    loose_file(&source_root, BUFFER, &binary);
    loose_file(&source_root, TEXTURE, &image);

    let mut manager = AssetManager::new(&base_path);
    manager.set_source(Arc::new(DirSource::new(&source_root)));
    let handle = manager
        .load_async::<GltfSceneData>(MODEL)
        .expect("enqueue initial source load");
    let mut world = World::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while manager.status(handle) != AssetStatus::Ready {
        assert_ne!(manager.status(handle), AssetStatus::Failed);
        assert!(
            Instant::now() < deadline,
            "timed out loading initial source"
        );
        manager.update(&mut world);
        std::thread::sleep(Duration::from_millis(2));
    }

    let updated = [15, 73, 208, 190];
    let mut image = Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(1, 1, image::Rgba(updated))
        .write_to(&mut image, image::ImageFormat::Png)
        .expect("encode updated PNG");
    loose_file(&source_root, TEXTURE, &image.into_inner());
    manager.reload_async(
        base_path.join(MODEL),
        std::any::TypeId::of::<GltfSceneData>(),
        handle.id(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        manager.update(&mut world);
        assert_ne!(manager.status(handle), AssetStatus::Failed);
        if manager
            .get(handle)
            .is_some_and(|scene| scene.textures[0].rgba_bytes == updated)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out reloading the modified source"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}
