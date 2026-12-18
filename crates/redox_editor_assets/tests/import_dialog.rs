//! EDT-B4 step 2: import dialog model.

use redox_editor_assets::{ImportDialogModel, ImportDialogPhase, ImportPresetId};
use std::path::PathBuf;

#[test]
fn confirm_queues_jobs_and_cancel_before_start() {
    let root = std::env::temp_dir().join(format!("import_dialog_{}", std::process::id()));
    let _ = std::fs::create_dir_all(root.join("textures"));
    let file = root.join("textures/a.png");
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    png.extend_from_slice(&[0, 0, 0, 13]);
    png.extend_from_slice(b"IHDR");
    png.extend_from_slice(&4u32.to_be_bytes());
    png.extend_from_slice(&4u32.to_be_bytes());
    png.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    std::fs::write(&file, png).expect("write");

    let mut dialog = ImportDialogModel::begin_paths(vec![file.clone()], &root);
    assert!(matches!(dialog.phase, ImportDialogPhase::Preview(_)));
    dialog.set_preset(0, ImportPresetId::TextureNormal);
    let jobs = dialog.confirm();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].path, "textures/a.png");
    assert!(matches!(dialog.phase, ImportDialogPhase::Committed(_)));

    let mut cancel_dialog =
        ImportDialogModel::begin_paths(vec![PathBuf::from("/nope/missing.png")], &root);
    assert!(!cancel_dialog.cancel());
    cancel_dialog = ImportDialogModel::begin_paths(vec![file], &root);
    assert!(cancel_dialog.cancel());
    assert!(matches!(cancel_dialog.phase, ImportDialogPhase::Cancelled));
}

#[test]
fn import_confirmation_deduplicates_project_paths_and_ignores_outside_files() {
    use std::fs;
    let project = std::env::temp_dir().join(format!("redox-import-alias-{}",std::process::id()));
    let root = project.join("assets");
    fs::create_dir_all(root.join("textures")).unwrap();
    let local=root.join("textures/a.png");
    let other=root.join("textures/b.png");
    let outside=project.join("outside.png");
    for path in [&local,&other,&outside] {
        let mut header=vec![0x89,b'P',b'N',b'G',13,10,26,10];
        header.extend_from_slice(&[0,0,0,13,b'I',b'H',b'D',b'R',0,0,0,4,0,0,0,4,8,6,0,0,0]);
        fs::write(path,header).unwrap();
    }
    let mut paths=vec![local.clone(),root.join("textures/../textures/a.png"),other,root.join("../outside.png")];
    #[cfg(unix)] {
        let external_alias=root.join("foreign.png");
        let internal_alias=root.join("alias.png");
        std::os::unix::fs::symlink(&outside,&external_alias).unwrap();
        std::os::unix::fs::symlink(&local,&internal_alias).unwrap();
        paths.extend([external_alias,internal_alias]);
    }
    let mut dialog=ImportDialogModel::begin_paths(paths,&root);
    let jobs=dialog.confirm();
    assert_eq!(jobs.iter().map(|job|job.path.as_str()).collect::<Vec<_>>(),["textures/a.png","textures/b.png"]);
    assert!(matches!(dialog.phase,ImportDialogPhase::Committed(_)));
    fs::remove_dir_all(project).unwrap();
}
