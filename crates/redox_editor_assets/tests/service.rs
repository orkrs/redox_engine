//! Asset service on a temporary assets root (EDT-A6 steps 3 and 6).

use redox_asset::AssetGuid;
use redox_editor_assets::{
    AssetChange, AssetMoveOp, AssetService, DeleteOutcome, RefFix, RefResolution,
};
use redox_reflect::ReflectValue;
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const ENTITY: &str = "0123456789abcdef0123456789abcdef";
const MISSING_GUID: &str = "ffffffffffffffffffffffffffffffff";

/// A temporary assets root removed when the test ends.
struct TempRoot(PathBuf);

impl TempRoot {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("redox_editor_assets_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp root");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write(root: &Path, rel: &str, bytes: &[u8]) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create folder");
    }
    fs::write(path, bytes).expect("write file");
}

#[derive(Serialize)]
struct TestScene {
    format_version: u32,
    name: String,
    entities: Vec<TestEntity>,
}

#[derive(Serialize)]
struct TestEntity {
    guid: Option<String>,
    components: Vec<ReflectValue>,
    unknown_components: Vec<ReflectValue>,
}

/// A scene with one entity that holds one `MeshHandle` reference.
fn scene_with_ref(guid: Option<&str>, path: Option<&str>) -> String {
    let mesh = ReflectValue::asset_ref(
        "MeshHandle",
        guid.map(str::to_owned),
        path.map(str::to_owned),
    );
    let scene = TestScene {
        format_version: 1,
        name: "main".into(),
        entities: vec![TestEntity {
            guid: Some(ENTITY.into()),
            components: vec![mesh],
            unknown_components: Vec::new(),
        }],
    };
    ron::ser::to_string_pretty(&scene, ron::ser::PrettyConfig::new()).expect("serialize scene")
}

const SCENE: &str = "scenes/main.scene.ron";

#[test]
fn closed_scene_keeps_resolving_after_a_move() {
    let root = TempRoot::new("move_keeps_link");
    write(root.path(), "a.png", b"x");
    let mut service = AssetService::open(root.path()).expect("open");
    let guid = service.guid_of("a.png").expect("guid");
    write(
        root.path(),
        SCENE,
        scene_with_ref(Some(&guid.to_string()), Some("a.png")).as_bytes(),
    );
    service.rescan().expect("rescan indexes the scene");

    let report = service.move_asset("a.png", "moved/b.png").expect("move");
    assert_eq!(report.scenes, vec![SCENE.to_string()]);
    let rewritten = service.update_path_hints(guid).expect("hints");
    assert_eq!(rewritten, 1);

    let reopened = AssetService::open(root.path()).expect("reopen");
    assert_eq!(reopened.resolve(guid), Some("moved/b.png"));
    let text = fs::read_to_string(root.path().join(SCENE)).expect("read scene");
    assert!(text.contains("moved/b.png"));
    assert!(reopened.missing_refs().is_empty());
}

#[test]
fn path_only_reference_restores_the_guid() {
    let root = TempRoot::new("legacy_ref");
    write(root.path(), "a.png", b"x");
    write(
        root.path(),
        SCENE,
        scene_with_ref(None, Some("a.png")).as_bytes(),
    );
    let service = AssetService::open(root.path()).expect("open");
    let guid = service.guid_of("a.png").expect("guid");

    match service.resolve_ref(None, Some("a.png")) {
        RefResolution::Restored {
            guid: restored,
            path,
        } => {
            assert_eq!(restored, guid);
            assert_eq!(path, "a.png");
        }
        other => panic!("expected Restored, got {other:?}"),
    }
    assert!(service.missing_refs().is_empty());
}

#[test]
fn delete_without_force_lists_dependents_and_keeps_the_file() {
    let root = TempRoot::new("delete_blocked");
    write(root.path(), "a.png", b"x");
    let mut service = AssetService::open(root.path()).expect("open");
    let guid = service.guid_of("a.png").expect("guid");
    write(
        root.path(),
        SCENE,
        scene_with_ref(Some(&guid.to_string()), Some("a.png")).as_bytes(),
    );
    service.rescan().expect("rescan");

    let outcome = service
        .delete_asset("a.png", false)
        .expect("delete request");

    match outcome {
        DeleteOutcome::Blocked { dependents } => {
            assert_eq!(dependents.len(), 1);
            assert_eq!(dependents[0].scene, SCENE);
            assert_eq!(dependents[0].entity.as_deref(), Some(ENTITY));
        }
        other => panic!("expected Blocked, got {other:?}"),
    }
    assert!(root.path().join("a.png").exists());
}

#[test]
fn delete_with_force_leaves_references_missing_not_removed() {
    let root = TempRoot::new("delete_forced");
    write(root.path(), "a.png", b"x");
    let mut service = AssetService::open(root.path()).expect("open");
    let guid = service.guid_of("a.png").expect("guid");
    write(
        root.path(),
        SCENE,
        scene_with_ref(Some(&guid.to_string()), Some("a.png")).as_bytes(),
    );
    service.rescan().expect("rescan");

    let outcome = service.delete_asset("a.png", true).expect("forced delete");
    assert!(matches!(outcome, DeleteOutcome::Deleted { .. }));
    assert!(!root.path().join("a.png").exists());

    let missing = service.missing_refs();
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].guid.as_deref(), Some(guid.to_string().as_str()));
    let text = fs::read_to_string(root.path().join(SCENE)).expect("read scene");
    assert!(
        text.contains(&guid.to_string()),
        "reference must stay in the scene"
    );
}

#[test]
fn external_rename_is_seen_by_tick() {
    let root = TempRoot::new("external_rename");
    write(root.path(), "a.png", b"x");
    let mut service = AssetService::open(root.path()).expect("open");
    let guid = service.guid_of("a.png").expect("guid");

    fs::create_dir_all(root.path().join("moved")).expect("folder");
    fs::rename(root.path().join("a.png"), root.path().join("moved/b.png")).expect("rename");
    fs::rename(
        root.path().join("a.png.meta"),
        root.path().join("moved/b.png.meta"),
    )
    .expect("rename sidecar");

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut seen: Vec<AssetChange> = Vec::new();
    while Instant::now() < deadline && !seen.iter().any(|c| matches!(c, AssetChange::Moved { .. }))
    {
        seen.extend(service.tick());
        std::thread::sleep(Duration::from_millis(50));
    }

    assert!(seen.contains(&AssetChange::Moved {
        from: "a.png".into(),
        to: "moved/b.png".into(),
        guid,
    }));
    assert_eq!(service.resolve(guid), Some("moved/b.png"));
}

#[test]
fn undo_of_a_move_restores_the_path_and_the_guid() {
    let root = TempRoot::new("undo_move");
    write(root.path(), "a.png", b"x");
    let mut service = AssetService::open(root.path()).expect("open");
    let guid = service.guid_of("a.png").expect("guid");
    let op = AssetMoveOp {
        from: "a.png".into(),
        to: "b.png".into(),
    };

    op.apply(&mut service).expect("apply");
    assert_eq!(service.guid_of("b.png"), Some(guid));

    op.revert(&mut service).expect("revert");
    assert_eq!(service.guid_of("a.png"), Some(guid));
    assert!(root.path().join("a.png").exists());
    assert!(!root.path().join("b.png").exists());
}

#[test]
fn damaged_sidecar_is_reported_and_can_be_repaired() {
    let root = TempRoot::new("damaged");
    write(root.path(), "c.png", b"x");
    write(root.path(), "c.png.meta", b"not ron {{");
    let mut service = AssetService::open(root.path()).expect("open must not fail");

    assert!(service.report().damaged.contains(&PathBuf::from("c.png")));
    assert_eq!(service.guid_of("c.png"), None);

    service.repair_sidecar("c.png").expect("repair");
    assert!(service.guid_of("c.png").is_some());
}

#[test]
fn copy_with_sidecar_gets_a_new_guid_and_references_stay_on_the_original() {
    let root = TempRoot::new("copy_on_open");
    write(root.path(), "a.png", b"x");
    let original = {
        let service = AssetService::open(root.path()).expect("first open");
        service.guid_of("a.png").expect("guid")
    };
    write(
        root.path(),
        SCENE,
        scene_with_ref(Some(&original.to_string()), Some("a.png")).as_bytes(),
    );
    fs::copy(root.path().join("a.png"), root.path().join("copy.png")).expect("copy asset");
    fs::copy(
        root.path().join("a.png.meta"),
        root.path().join("copy.png.meta"),
    )
    .expect("copy sidecar");

    let service = AssetService::open(root.path()).expect("reopen");

    assert!(
        service
            .report()
            .regenerated
            .contains(&PathBuf::from("copy.png"))
    );
    let copy_guid = service.guid_of("copy.png").expect("copy guid");
    assert_ne!(copy_guid, original);
    assert_eq!(service.resolve(original), Some("a.png"));
}

#[test]
fn reference_to_an_absent_asset_is_reported_on_open() {
    let root = TempRoot::new("missing_on_open");
    write(
        root.path(),
        SCENE,
        scene_with_ref(Some(MISSING_GUID), Some("gone.png")).as_bytes(),
    );

    let service = AssetService::open(root.path()).expect("open must not fail");

    let report = service.report();
    assert_eq!(report.missing_refs.len(), 1);
    assert_eq!(report.missing_refs[0].scene, SCENE);
    assert_eq!(report.missing_refs[0].path.as_deref(), Some("gone.png"));
    assert!(report.unreadable_scenes.is_empty());
}

#[test]
fn fix_reassigns_a_missing_reference_to_an_existing_asset() {
    let root = TempRoot::new("fix_reassign");
    write(root.path(), "real.png", b"x");
    write(
        root.path(),
        SCENE,
        scene_with_ref(Some(MISSING_GUID), Some("gone.png")).as_bytes(),
    );
    let mut service = AssetService::open(root.path()).expect("open");
    let target = service.missing_refs().remove(0);
    let real: AssetGuid = service.guid_of("real.png").expect("guid");

    let changed = service
        .fix_missing_ref(&target, &RefFix::Reassign(real))
        .expect("fix");

    assert_eq!(changed, 1);
    assert!(service.missing_refs().is_empty());
}

fn wait_for_ktx2(service: &mut AssetService, output: &str) -> redox_editor_assets::AssetChange {
    use redox_editor_assets::AssetChange;
    for _ in 0..500 {
        if let Some(done) = service.tick().into_iter().find(|event|
            matches!(event, AssetChange::Ktx2Encoded { output: path, .. }
                | AssetChange::Ktx2EncodeFailed { output: path, .. } if path == output)
        ) {
            return done;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("KTX2 job did not finish: {output}");
}

#[test]
fn encode_ktx2_writes_a_loadable_sibling_and_rejects_non_images() {
    use redox_asset::{AssetLoader, Ktx2Loader};

    let root = TempRoot::new("encode_ktx2");
    let png = root.path().join("tex/rock.png");
    fs::create_dir_all(png.parent().expect("parent")).expect("mkdir");
    image::RgbaImage::from_fn(16, 16, |x, y| {
        image::Rgba([x as u8 * 16, y as u8 * 16, 7, 255])
    })
    .save(&png)
    .expect("write png");
    write(root.path(), "notes.txt", b"hello");
    let mut service = AssetService::open(root.path()).expect("open");

    let out = service.encode_ktx2("tex/rock.png").expect("encode");
    assert_eq!(out, "tex/rock.ktx2");
    assert!(matches!(wait_for_ktx2(&mut service, &out), redox_editor_assets::AssetChange::Ktx2Encoded { .. }));
    let bytes = fs::read(root.path().join("tex/rock.ktx2")).expect("read ktx2");
    let tex = Ktx2Loader::default().load(&bytes).expect("loadable ktx2");
    assert_eq!(tex.width, 16);
    assert!(!tex.levels.is_empty(), "mip chain present");

    assert!(service.encode_ktx2("notes.txt").is_err(), "not an image");
    assert!(
        !root.path().join("notes.ktx2").exists(),
        "nothing written on error"
    );
    assert!(service.encode_ktx2("missing.png").is_err(), "unknown asset");
}

#[test]
fn failed_ktx2_encode_keeps_existing_sibling() {
    use redox_editor_assets::{AssetChange, ImportLogStatus, ImportSettings};
    use redox_asset::{AssetLoader, Ktx2Loader};

    let root = TempRoot::new("encode_ktx2_failure");
    let png = root.path().join("tex/rock.png");
    fs::create_dir_all(png.parent().unwrap()).unwrap();
    image::RgbaImage::from_pixel(16, 16, image::Rgba([240, 16, 16, 255])).save(&png).unwrap();
    let mut service = AssetService::open_with(root.path(), ImportSettings { workers: 1, auto_import: false }).unwrap();
    let source_meta = fs::read(root.path().join("tex/rock.png.meta")).unwrap();
    let ktx2 = root.path().join("tex/rock.ktx2");

    let out = service.encode_ktx2("tex/rock.png").expect("first encode");
    assert!(matches!(wait_for_ktx2(&mut service, &out), AssetChange::Ktx2Encoded { .. }));
    let red = fs::read(&ktx2).unwrap();
    let texture = Ktx2Loader::default().load(&red).unwrap();
    assert_eq!((texture.width, texture.height), (16, 16));
    assert!(texture.levels[0][0] > 200 && texture.levels[0][1] < 60);

    // Re-encode to an already-existing sibling; file existence and the
    // output reader's Started/Finished events are not completion signals.
    image::RgbaImage::from_pixel(32, 16, image::Rgba([16, 240, 16, 255])).save(&png).unwrap();
    service.rescan().unwrap();
    assert!(service.import("tex/rock.ktx2"), "explicit ordinary import of existing output");
    assert_eq!(service.encode_ktx2("tex/rock.png").unwrap(), out);
    assert!(matches!(wait_for_ktx2(&mut service, &out), AssetChange::Ktx2Encoded { .. }));
    let good = fs::read(&ktx2).unwrap();
    let texture = Ktx2Loader::default().load(&good).unwrap();
    assert_eq!((texture.width, texture.height), (32, 16));
    assert!(texture.levels[0][0] < 60 && texture.levels[0][1] > 200);
    assert_ne!(red, good, "the encoded sibling was replaced with the new image");

    fs::write(&png, b"not a png").unwrap();
    assert_eq!(service.encode_ktx2("tex/rock.png").expect("third encode"), out);
    assert!(matches!(wait_for_ktx2(&mut service, &out), AssetChange::Ktx2EncodeFailed { .. }));
    assert_eq!(fs::read(&ktx2).unwrap(), good, "failed encode keeps the last good bytes");
    assert_eq!(fs::read(root.path().join("tex/rock.png.meta")).unwrap(), source_meta,
        "encoding success/failure never marks the PNG import complete");
    let rows = service.import_log().all();
    assert!(rows.iter().any(|row| row.path == out && row.encode_source.is_none()
        && matches!(row.status, ImportLogStatus::Finished)));
    assert!(rows.iter().any(|row| row.path == out && row.encode_source.as_deref() == Some("tex/rock.png")
        && matches!(row.status, ImportLogStatus::Failed(_))));
    assert!(!rows.iter().any(|row| row.path == "tex/rock.png"));
    eprintln!("Re-encode 16x16 red -> 32x16 green; corrupt input preserved {} prior output bytes", good.len());
}

#[cfg(feature = "catalog-sqlite")]
#[test]
fn catalog_db_fills_from_the_registry_scan() {
    let root = TempRoot::new("catalog_db");
    let assets = root.path().join("assets");
    fs::create_dir_all(&assets).unwrap();
    write(&assets, "tex/rock.png", b"png-bytes");
    write(&assets, "meshes/rock.glb", b"glb-bytes");
    write(&assets, "notes.txt", b"hello");

    let mut service = AssetService::open(&assets).expect("open");
    assert!(service.catalog_db().is_none());
    service.enable_catalog_db().expect("enable catalog");

    let db_path = root.path().join(".redox/editor.db");
    assert!(db_path.exists(), "catalog created next to the assets root");
    let db = service.catalog_db().expect("catalog open");
    assert_eq!(db.count().unwrap(), 3);
    let tex = db.query_visible("rock", Some("Texture"), None).unwrap();
    assert_eq!(tex.len(), 1);
    assert_eq!(tex[0].path, "tex/rock.png");
}

#[test]
fn moving_loose_rig_between_folders_keeps_original_bin_dependency() {
    let dir = std::env::temp_dir().join(format!("redox_gltf_move_baseline_{}", std::process::id()));
    std::fs::create_dir_all(dir.join("source")).unwrap();
    let data = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../redox_asset/tests/data");
    std::fs::copy(data.join("two_bone_translation_loose.gltf"), dir.join("source/Lift.gltf")).unwrap();
    std::fs::copy(data.join("Lift.bin"), dir.join("source/Lift.bin")).unwrap();
    let mut service = redox_editor_assets::AssetService::open(&dir).unwrap();
    let guid = service.registry().guid_of("source/Lift.gltf").unwrap();
    std::fs::create_dir_all(dir.join("destination/deeper")).unwrap();
    let decoy = dir.join("destination/deeper/Lift.bin");
    std::fs::write(&decoy, b"unrelated asset").unwrap();
    let before = std::fs::read(dir.join("source/Lift.bin")).unwrap();
    let initial = redox_asset::load_scene_from_path(&dir.join("source/Lift.gltf")).unwrap();
    let json_before = std::fs::read(dir.join("source/Lift.gltf")).unwrap();
    std::fs::write(dir.join("source/Lift.bin"), &before[..before.len() - 1]).unwrap();
    let rejected = service.move_asset("source/Lift.gltf", "destination/deeper/Lift.gltf").unwrap_err();
    assert!(rejected.to_string().contains("expected 544 bytes but received 543"));
    assert_eq!(service.registry().guid_of("source/Lift.gltf"), Some(guid));
    assert_eq!(std::fs::read(dir.join("source/Lift.gltf")).unwrap(), json_before);
    assert!(!dir.join("destination/deeper/Lift.gltf").exists());
    std::fs::write(dir.join("source/Lift.bin"), &before).unwrap();

    let result = service.move_asset("source/Lift.gltf", "destination/deeper/Lift.gltf").unwrap();
    assert_eq!(result.guid, guid);
    let relocated = redox_asset::load_scene_from_path(&dir.join("destination/deeper/Lift.gltf"));
    eprintln!("Relocated same GUID: {guid}, decoded success={}", relocated.is_ok());
    if let Err(error) = &relocated {
        eprintln!("Relocated glTF had no usable dependency: {error}");
    }
    let final_scene = relocated.unwrap();
    assert_eq!(final_scene.meshes[0].positions, initial.meshes[0].positions);
    assert!(dir.join("source/Lift.bin").is_file(), "do not move a dependency used by another asset");
    assert_eq!(std::fs::read(dir.join("source/Lift.bin")).unwrap(), before);
    assert_eq!(std::fs::read(decoy).unwrap(), b"unrelated asset");
    assert!(std::fs::read_to_string(dir.join("destination/deeper/Lift.gltf"))
        .unwrap().contains("../../source/Lift.bin"));
    drop(service);
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(target_os = "linux")]
#[test]
fn folder_commit_service_preserves_scene_graph_and_reopen() {
    use redox_editor_assets::{folder_move::preview_gltf_folder_move,ImportSettings};
    let root = TempRoot::new("folder_commit");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../redox_asset/tests/data");
    let mut json: serde_json::Value = serde_json::from_slice(
        &fs::read(fixtures.join("mixed_static_lift.gltf")).unwrap()).unwrap();
    json["images"] = serde_json::json!([{"uri":"Shared.png"}]);
    let model = serde_json::to_vec(&json).unwrap();
    write(root.path(),"pack/a.gltf",&model);
    write(root.path(),"pack/b.gltf",&model);
    let bin = fs::read(fixtures.join("Lift.bin")).unwrap();
    write(root.path(),"pack/Lift.bin",&bin);
    let png = root.path().join("pack/Shared.png");
    image::RgbaImage::from_pixel(1,1,image::Rgba([1,2,3,255])).save(&png).unwrap();
    let service_settings = ImportSettings { workers:1,auto_import:false };
    let mut service = AssetService::open_with(root.path(),service_settings.clone()).unwrap();
    let a = service.guid_of("pack/a.gltf").unwrap();
    let b = service.guid_of("pack/b.gltf").unwrap();
    let saved = ron::ser::to_string(&TestScene {
        format_version:1,
        name:"two models".into(),
        entities: [(a,"pack/a.gltf"),(b,"pack/b.gltf")].into_iter().map(|(guid,path)| TestEntity {
            guid:None,
            components:vec![ReflectValue::asset_ref("MeshHandle",Some(guid.to_string()),Some(path.into()))],
            unknown_components:Vec::new(),
        }).collect(),
    }).unwrap();
    write(root.path(),SCENE,saved.as_bytes());
    service.rescan().unwrap();
    let graph = service.registry().scene_references();
    assert_eq!(graph.len(),2);
    let plan = preview_gltf_folder_move(service.registry(),"pack","renamed").unwrap();
    let path_only = scene_with_ref(None,Some("pack/a.gltf"));
    write(root.path(),SCENE,path_only.as_bytes());
    assert!(service.commit_gltf_folder_move("pack","renamed",&plan).unwrap_err().to_string().contains("path-only"));
    assert_eq!(fs::read_to_string(root.path().join(SCENE)).unwrap(),path_only);
    assert!(!root.path().join("renamed").exists());
    write(root.path(),SCENE,saved.as_bytes());
    write(root.path(),"pack/extra.txt",b"concurrent edit");
    assert!(service.commit_gltf_folder_move("pack","renamed",&plan).is_err());
    assert_eq!(fs::read(root.path().join("pack/extra.txt")).unwrap(),b"concurrent edit");
    fs::remove_file(root.path().join("pack/extra.txt")).unwrap();
    assert_eq!(service.commit_gltf_folder_move("pack","renamed",&plan).unwrap(),plan);
    assert!(!root.path().join("pack").exists());
    assert_eq!(service.registry().scene_references(),graph);
    assert_eq!(fs::read_to_string(root.path().join(SCENE)).unwrap(),saved);
    assert_eq!(fs::read(root.path().join("renamed/Lift.bin")).unwrap(),bin);
    for (guid,path) in [(a,"renamed/a.gltf"),(b,"renamed/b.gltf")] {
        assert_eq!(service.resolve(guid),Some(path));
        let (_,_,images) = redox_asset::read_loose_gltf(&root.path().join(path)).unwrap();
        assert_eq!(images[0].pixels,[1,2,3,255]);
    }
    drop(service);
    let reopened = AssetService::open_with(root.path(),service_settings).unwrap();
    assert_eq!(reopened.registry().scene_references(),graph);
    assert_eq!(reopened.resolve(a),Some("renamed/a.gltf"));
    assert_eq!(reopened.resolve(b),Some("renamed/b.gltf"));
    assert!(reopened.missing_refs().is_empty());
}
