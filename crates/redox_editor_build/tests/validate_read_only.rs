use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use redox_asset::AssetRegistry;
use redox_editor_build::validate_project;
use redox_editor_core::project::{MANIFEST_FILE, ProjectContext};
use redox_editor_core::project_template::ProjectTemplate;

struct TestProject(PathBuf);

impl Drop for TestProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn snapshot(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    fn visit(root: &Path, dir: &Path, snapshot: &mut BTreeMap<PathBuf, Option<Vec<u8>>>) {
        for entry in fs::read_dir(dir).expect("list directory") {
            let path = entry.expect("directory entry").path();
            let relative = path.strip_prefix(root).expect("relative path").to_owned();
            if path.is_dir() {
                snapshot.insert(relative, None);
                visit(root, &path, snapshot);
            } else {
                snapshot.insert(relative, Some(fs::read(path).expect("read file")));
            }
        }
    }

    let mut files = BTreeMap::new();
    visit(root, root, &mut files);
    files
}

#[test]
fn validators_do_not_migrate_or_repair_the_project_tree() {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let temp = TestProject(std::env::temp_dir().join(format!(
        "redox-validate-readonly-{}-{stamp}",
        std::process::id()
    )));
    let root = temp.0.as_path();
    let mut project =
        ProjectContext::create(root, "Validation", ProjectTemplate::Empty).expect("project");
    project.manifest_mut().engine_version = "0.1.0".into();
    project.save_manifest().expect("older project manifest");

    let assets = root.join(&project.manifest().assets_root);
    fs::write(assets.join("a.bin"), b"original").expect("registered asset");
    AssetRegistry::scan(&assets).expect("initial sidecar");
    fs::write(assets.join("b.bin"), b"copy").expect("duplicate asset");
    fs::copy(assets.join("a.bin.meta"), assets.join("b.bin.meta")).expect("duplicate GUID");
    fs::write(assets.join("missing.bin"), b"unregistered asset").expect("missing sidecar asset");
    fs::write(assets.join("broken.bin"), b"asset with damaged metadata").expect("damaged asset");
    fs::write(assets.join("broken.bin.meta"), b"not valid RON").expect("damaged sidecar");

    let before = snapshot(root);
    let read_only = ProjectContext::open_read_only(root).expect("read old manifest");
    assert_eq!(read_only.manifest().engine_version, "0.1.0");

    for _ in 0..2 {
        let report = validate_project(root).expect("canonical CLI validation");
        assert!(report.has_errors());
        for rule in ["MissingMeta", "DuplicateAssetGuid", "DamagedMeta"] {
            assert!(
                report.issues.iter().any(|issue| issue.rule == rule),
                "{rule}"
            );
        }
        assert_eq!(snapshot(root), before);
    }

    redox_editor_scene::validate_project(root).expect("independent scene validation");
    assert_eq!(snapshot(root), before);

    ProjectContext::open(root).expect("interactive migration remains available");
    assert_ne!(
        fs::read(root.join(MANIFEST_FILE)).expect("manifest"),
        before[Path::new(MANIFEST_FILE)]
            .as_deref()
            .expect("original")
    );
    let (_, repair) = AssetRegistry::scan(&assets).expect("interactive repair remains available");
    assert!(repair.created.contains(&PathBuf::from("missing.bin")));
    assert!(repair.regenerated.contains(&PathBuf::from("b.bin")));
}
