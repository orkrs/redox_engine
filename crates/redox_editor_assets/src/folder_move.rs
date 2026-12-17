//! Read-only proof of concept for a self-contained loose-glTF folder transfer.
//! This is not permission to move files: a commit must recheck the plan.

use std::{fs, path::Path};
use redox_asset::{AssetGuid, AssetRegistry, gltf_dependency_path, pak::is_valid_entry_name};

/// One registered file's proposed GUID-preserving path change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderMoveEntry {
    /// Existing project-relative path.
    pub from: String,
    /// Proposed project-relative path.
    pub to: String,
    /// Stable project asset identity.
    pub guid: AssetGuid,
}

/// Read-only preview for moving a loose-glTF subtree with all its dependencies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GltfFolderMovePreview {
    /// Registered path changes, ordered by source path.
    pub assets: Vec<FolderMoveEntry>,
    /// Total regular files physically present, including metadata.
    pub files_in_subtree: usize,
}

/// Inspect the proposed transfer without rewriting files, hints or metadata.
/// Only self-contained loose glTF is checked: crossing dependencies, GLB in
/// the subtree, unregistered scene/asset references and unrelated resource
/// formats require additional validation before any real move.
pub fn preview_gltf_folder_move(
    registry: &AssetRegistry, from: &str, to: &str,
) -> Result<GltfFolderMovePreview, String> {
    if [from,to].into_iter().any(|path| !is_valid_entry_name(path) || path.contains('\0'))
        || Path::new(to).starts_with(from) || Path::new(from).starts_with(to)
    {
        return Err("select distinct non-overlapping project-relative folders".into());
    }
    let root = registry.root().canonicalize().map_err(|error| error.to_string())?;
    let source = root.join(from);
    let target = root.join(to);
    if !source.is_dir() || source.canonicalize().ok().as_ref() != Some(&source) {
        return Err("source is not a regular project folder".into());
    }
    match fs::symlink_metadata(&target) {
        Ok(_) => return Err(format!("target folder already exists: {to}")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    let parent = target.parent().ok_or("target has no parent")?;
    if !parent.is_dir() || parent.canonicalize().ok().as_deref() != Some(parent) {
        return Err("target parent must be an existing regular project folder".into());
    }

    let mut total = 0;
    let mut models = Vec::new();
    let mut dirs = vec![source];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            let ty = entry.file_type().map_err(|error| error.to_string())?;
            let path = entry.path();
            let relative = path.strip_prefix(&root).map_err(|error| error.to_string())?;
            let logical = relative.to_str().ok_or("folder includes a non-UTF-8 path")?.replace(std::path::MAIN_SEPARATOR, "/");
            if ty.is_dir() {
                dirs.push(path);
            } else if ty.is_file() {
                total += 1;
                if logical.to_ascii_lowercase().ends_with(".glb") {
                    return Err(format!("{logical}: GLB is outside this preflight's scope"));
                }
                if logical.to_ascii_lowercase().ends_with(".gltf") {
                    if registry.guid_of(&logical).is_none() {
                        return Err(format!("{logical}: glTF has no registered GUID"));
                    }
                    models.push(logical);
                }
            } else {
                return Err(format!("{logical}: not a regular file or folder"));
            }
        }
    }

    if models.is_empty() {
        return Err("folder contains no registered loose glTF".into());
    }
    models.extend(registry.iter().filter(|(path,_)| {
        !Path::new(path).starts_with(from) && path.to_ascii_lowercase().ends_with(".gltf")
    }).map(|(path,_)| path.to_owned()));
    let mut crossing = std::collections::BTreeSet::new();
    for model in models {
        let moving = Path::new(&model).starts_with(from);
        let full = root.join(&model);
        let doc: serde_json::Value = serde_json::from_slice(&fs::read(&full).map_err(|e| format!("{model}: {e}"))?)
            .map_err(|e| format!("{model}: {e}"))?;
        for key in ["images","buffers"] {
            for item in doc.get(key).and_then(serde_json::Value::as_array).into_iter().flatten() {
                let Some(uri) = item.get("uri") else { continue };
                let uri = uri.as_str().ok_or_else(|| format!("{model}: URI is not a string"))?;
                if uri.starts_with("data:") { continue; }
                let dependency = gltf_dependency_path(&model,uri).map_err(|e| format!("{model}: {e}"))?;
                if moving != Path::new(&dependency).starts_with(from) {
                    crossing.insert((moving,model.clone(),dependency));
                    continue;
                }
                if moving {
                    let file = root.join(&dependency);
                    if !file.is_file() || file.canonicalize().ok().as_ref() != Some(&file) {
                        return Err(format!("{model}: missing or indirect dependency {dependency}"));
                    }
                }
            }
        }
    }
    if !crossing.is_empty() {
        let n = crossing.len();
        let mut message = format!(
            "{n} glTF dependencies cross the folder boundary for {from}. Nothing moved."
        );
        for (moving,owner,dependency) in crossing.into_iter().take(8) {
            let direction = if moving { "owner is inside; dependency is outside this folder" }
                else { "owner is outside this folder; dependency would move" };
            message.push_str(&format!("\n{owner} → {dependency} ({direction})"));
        }
        if n > 8 { message.push_str(&format!("\n…and {} more",n-8)); }
        message.push_str("\nChoose a self-contained folder or fix these links before moving it.");
        return Err(message);
    }
    let mut assets = Vec::new();
    for (path,guid) in registry.iter() {
        let Ok(relative) = Path::new(path).strip_prefix(from) else { continue };
        let mapped = Path::new(to).join(relative).to_str().ok_or("destination is not UTF-8")?
            .replace(std::path::MAIN_SEPARATOR,"/");
        if !root.join(path).is_file()
            || registry.read_meta(path).map_err(|error| error.to_string())?.guid != guid
            || registry.guid_of(&mapped).is_some()
        {
            return Err(format!("{path}: registry entry is stale or destination is registered"));
        }
        assets.push(FolderMoveEntry { from: path.into(),to: mapped,guid });
    }
    assets.sort_by(|a,b| a.from.cmp(&b.from));
    Ok(GltfFolderMovePreview { assets,files_in_subtree: total })
}

/// Rechecks the supported platform and restricted file types before a commit.
pub fn preview_linux_gltf_folder_commit(
    registry: &AssetRegistry, from: &str, to: &str,
) -> Result<GltfFolderMovePreview, String> {
    if !cfg!(target_os = "linux") {
        return Err("atomic no-replace folder commit is currently supported on Linux only".into());
    }
    if registry.iter().any(|(path,_)| path.to_ascii_lowercase().ends_with(".glb")) {
        return Err("GLB dependencies in the project have not been checked by this commit".into());
    }
    let plan = preview_gltf_folder_move(registry,from,to)?;
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        let destination = registry.root().join(to);
        let parent = destination.parent().ok_or("destination parent missing")?;
        let source_device = fs::metadata(registry.root().join(from)).map_err(|e| e.to_string())?.dev();
        let target_device = fs::metadata(parent).map_err(|e| e.to_string())?.dev();
        if source_device != target_device {
            return Err("The destination must be on the same filesystem; no copy fallback is used".into());
        }
    }

    let allowed = |path: &str| ["gltf","bin","png","jpg","jpeg"].into_iter().any(|ext|
        Path::new(path).extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case(ext)));
    if plan.assets.iter().any(|entry| !allowed(&entry.from)) || plan.files_in_subtree != plan.assets.len()*2 {
        return Err("commit only supports registered loose glTF, BIN and ordinary image files with sidecars".into());
    }
    for entry in &plan.assets {
        if entry.from.to_ascii_lowercase().ends_with(".gltf") {
            redox_asset::read_loose_gltf(&registry.root().join(&entry.from)).map_err(|error| error.to_string())?;
        }
    }
    Ok(plan)
}

/// Where to inject deterministic races or post-rename verification failures.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommitPhase {
    BeforeRename,
    BeforePublish,
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn commit_folder_move(
    _: &mut AssetRegistry, _: &str, _: &str, _: &GltfFolderMovePreview,
    _: impl FnMut(CommitPhase) -> Result<(), String>,
) -> Result<GltfFolderMovePreview, String> {
    Err("atomic no-replace folder commit is currently supported on Linux only".into())
}

#[cfg(target_os = "linux")]
pub(crate) fn commit_folder_move(
    registry: &mut AssetRegistry, from: &str, to: &str, expected: &GltfFolderMovePreview,
    mut observe: impl FnMut(CommitPhase) -> Result<(), String>,
) -> Result<GltfFolderMovePreview, String> {
    use rustix::fs::{open, renameat_with, Mode, OFlags, RenameFlags};

    let plan = preview_linux_gltf_folder_commit(registry,from,to)?;
    if &plan != expected {
        return Err("folder contents or registered identities changed since preview".into());
    }
    let staged = registry.stage_asset_path_remap(plan.assets.iter().map(|e| (e.from.as_str(),e.to.as_str(),e.guid)))?;
    let root = registry.root().canonicalize().map_err(|error| error.to_string())?;
    let src = root.join(from);
    let dst = root.join(to);
    let opts = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let src_parent = open(src.parent().ok_or("source parent missing")?,opts,Mode::empty()).map_err(|e| e.to_string())?;
    let dst_parent = open(dst.parent().ok_or("destination parent missing")?,opts,Mode::empty()).map_err(|e| e.to_string())?;
    let src_name = src.file_name().ok_or("source name missing")?;
    let dst_name = dst.file_name().ok_or("destination name missing")?;

    if preview_gltf_folder_move(registry,from,to)? != plan {
        return Err("folder changed during commit preflight".into());
    }
    observe(CommitPhase::BeforeRename)?;
    renameat_with(&src_parent,src_name,&dst_parent,dst_name,RenameFlags::NOREPLACE)
        .map_err(|error| format!("no-replace directory rename: {error}"))?;
    let validate = || -> Result<(),String> {
        for entry in &plan.assets {
            let path = root.join(&entry.to);
            if !path.is_file() || staged.read_meta(&entry.to).map_err(|e| e.to_string())?.guid != entry.guid {
                return Err(format!("moved entry failed identity verification: {}",entry.to));
            }
        }
        Ok(())
    };
    if let Err(error) = observe(CommitPhase::BeforePublish).and_then(|()| validate()) {
        return match renameat_with(&dst_parent,dst_name,&src_parent,src_name,RenameFlags::NOREPLACE) {
            Ok(()) => Err(format!("{error}; original folder restored")),
            Err(rollback) => Err(format!("{error}; rollback failed: {rollback}; on-disk folder needs reconciliation before editing")),
        };
    }
    *registry = staged;
    Ok(plan)
}

#[cfg(all(test,target_os = "linux"))]
mod tests {
    use super::*;
    use redox_asset::guid::DependentRef;

    #[test]
    fn folder_commit_does_not_replace_raced_target_and_rolls_back_before_publication() {
        let root = std::env::temp_dir().join(format!("redox-folder-transaction-{}",std::process::id()));
        fs::create_dir_all(root.join("pack")).unwrap();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../redox_asset/tests/data");
        for name in ["a.gltf","b.gltf"] {
            fs::copy(fixture.join("mixed_static_lift.gltf"),root.join("pack").join(name)).unwrap();
        }
        fs::copy(fixture.join("Lift.bin"),root.join("pack/Lift.bin")).unwrap();
        let (mut registry,_) = AssetRegistry::scan(&root).unwrap();
        let a = registry.guid_of("pack/a.gltf").unwrap();
        registry.set_scene_references("scene.ron",vec![DependentRef {
            guid:a,scene:"scene.ron".into(),entity:None,component:"MeshHandle".into()
        }]);
        let refs = registry.scene_references();
        let original: Vec<_> = registry.iter().map(|(path,guid)| (path.to_owned(),guid)).collect();
        let plan = preview_gltf_folder_move(&registry,"pack","renamed").unwrap();
        let race = commit_folder_move(&mut registry,"pack","renamed",&plan,|phase| {
            if phase == CommitPhase::BeforeRename {
                // In particular, even an empty directory may not be clobbered.
                fs::create_dir(root.join("renamed")).unwrap();
            }
            Ok(())
        }).unwrap_err();
        assert!(race.contains("no-replace"));
        assert!(root.join("renamed").is_dir() && root.join("pack/a.gltf").is_file());
        assert_eq!(registry.path_of(a),Some("pack/a.gltf"));
        fs::remove_dir(root.join("renamed")).unwrap();
        let interrupted = commit_folder_move(&mut registry,"pack","renamed",&plan,|phase| {
            if phase == CommitPhase::BeforePublish {
                assert!(root.join("renamed/a.gltf").is_file() && !root.join("pack").exists());
                return Err("injected post-rename failure".into());
            }
            Ok(())
        }).unwrap_err();
        assert!(interrupted.contains("original folder restored"));
        assert!(root.join("pack/a.gltf").is_file() && !root.join("renamed").exists());
        assert_eq!(registry.iter().map(|(path,guid)| (path.to_owned(),guid)).collect::<Vec<_>>(),original);
        commit_folder_move(&mut registry,"pack","renamed",&plan,|_| Ok(())).unwrap();
        for (old,guid) in original {
            let mapped = old.replacen("pack/","renamed/",1);
            assert_eq!(registry.guid_of(&old),None);
            assert_eq!(registry.guid_of(&mapped),Some(guid));
            assert_eq!(registry.path_of(guid),Some(mapped.as_str()));
            assert_eq!(registry.read_meta(&mapped).unwrap().guid,guid);
        }
        assert_eq!(registry.scene_references(),refs);
        fs::remove_dir_all(root).unwrap();
    }
}
