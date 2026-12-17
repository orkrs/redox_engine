use super::*;
use crate::EditorUiCtx;
use redox_editor_debugger::PieRunMode;
use std::{fs, sync::Arc};

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn fixture() -> (Temp, EditorUiCtx, FileMenu, PathBuf) {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let scratch = Temp(std::env::temp_dir().join(format!("redox-restored-{n}")));
    fs::create_dir_all(&scratch.0).unwrap();
    let mut registry = redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);
    let ctx = EditorContext::new(registry);
    let ui = EditorUiCtx::new(
        ctx.clone(),
        Arc::new(Default::default()),
        Arc::new(Default::default()),
    );
    let mut files =
        FileMenu::with_recent_path(Default::default(), &ctx, scratch.0.join("recent.ron"));
    let project = scratch.0.join("first");
    files
        .new_project(&project, ProjectTemplate::ThreeDStarter, &ctx)
        .unwrap();
    (scratch, ui, files, project)
}

#[test]
fn play_discards_runtime_changes_and_reopens_identical_scene() {
    let (_scratch, ui, mut files, project) = fixture();
    let path = project.join("scenes/main.scene.ron");
    files.save_level(&ui.core, &ui.pie.lock());
    let bytes = fs::read(&path).unwrap();
    let entity = ui.core.world.lock().all_entities().next().unwrap();
    ui.core.world.lock().insert_resource(23_u64);
    ui.core.selection.lock().primary = Some(entity);
    ui.core.undo.lock().mark_dirty();
    ui.start_editor_play(Some(&project), PieRunMode::Play)
        .unwrap();
    ui.core.world.lock().insert_resource(99_u64);
    let mut world = ui.core.world.lock();
    let spawned = world.spawn();
    world.add_component(spawned, redox_scene::Name("sandbox only".into()));
    drop(world);
    files.queue.push(FileRequest::SaveAs);
    files.queue.push(FileRequest::NewLevel);
    files.handle_requests(&ui.core, &ui.pie.lock());
    assert!(files.dialog.is_none());
    ui.stop_editor_play();
    assert_eq!(ui.core.world.lock().get_resource::<u64>(), Some(&23));
    assert_eq!(ui.core.selection.lock().primary, Some(entity));
    assert!(ui.core.undo.lock().is_dirty());
    assert!(files.save_level(&ui.core, &ui.pie.lock()));
    assert_eq!(fs::read(&path).unwrap(), bytes);
    files.load_level(&path, &ui.core).unwrap();
    assert_eq!(ui.core.world.lock().all_entities().count(), 4);
}

#[test]
fn invalid_play_settings_can_be_repaired_without_reopening_project() {
    let (_scratch, ui, _files, project) = fixture();
    let before: Vec<_> = ui.core.world.lock().all_entities().collect();
    let settings = project.join(".redox/pie_settings.ron");
    fs::write(&settings, "bad ron").unwrap();
    assert!(
        ui.start_editor_play(Some(&project), PieRunMode::Play)
            .is_err()
    );
    fs::write(
        &settings,
        "(start_scene:Some(\"scenes/missing.scene.ron\"))",
    )
    .unwrap();
    assert!(
        ui.start_editor_play(Some(&project), PieRunMode::Play)
            .is_err()
    );
    assert_eq!(
        ui.core.world.lock().all_entities().collect::<Vec<_>>(),
        before
    );
    fs::write(
        &settings,
        "(start_scene:Some(\"scenes/main.scene.ron\"),args:[\"--fixture\"])",
    )
    .unwrap();
    ui.start_editor_play(Some(&project), PieRunMode::Play)
        .unwrap();
    assert!(
        ui.core
            .world
            .lock()
            .get_resource::<redox_editor_debugger::PieArgs>()
            .unwrap()
            .has_flag("--fixture")
    );
    ui.stop_editor_play();
    assert_eq!(
        ui.core.world.lock().all_entities().collect::<Vec<_>>(),
        before
    );
}

#[test]
fn failed_project_switch_preserves_both_projects_until_retry() {
    let (scratch, ui, mut files, first) = fixture();
    let second = scratch.0.join("second");
    let mut candidate = ProjectContext::create(&second, "Second", ProjectTemplate::Empty).unwrap();
    candidate.manifest_mut().engine_version = "0.1.0".into();
    candidate.save_manifest().unwrap();
    let scene = candidate.start_scene_path().unwrap();
    let saved = fs::read(&scene).unwrap();
    let manifest = fs::read(second.join("project.ron")).unwrap();
    let before: Vec<_> = ui.core.world.lock().all_entities().collect();
    fs::write(&scene, "bad ron").unwrap();
    assert!(files.open_project(&second, &ui.core).is_err());
    assert_eq!(files.project().unwrap().root(), first);
    assert_eq!(
        ui.core.world.lock().all_entities().collect::<Vec<_>>(),
        before
    );
    assert_eq!(fs::read(second.join("project.ron")).unwrap(), manifest);
    assert!(!second.join("project.ron.bak-v1").exists());
    fs::write(scene, saved).unwrap();
    files.open_project(&second, &ui.core).unwrap();
    assert_eq!(files.project().unwrap().root(), second);
    assert_eq!(
        fs::read(second.join("project.ron.bak-v1")).unwrap(),
        manifest
    );
}
