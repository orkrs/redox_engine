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

#[test]
fn untitled_save_then_close_waits_for_successful_save_as() {
    let (scratch, ui, mut files, _project) = fixture();
    files.new_level(&ui.core);
    let guid=redox_scene::EntityGuid(811);
    {
        let mut world=ui.core.world.lock();
        let actor=world.spawn();
        world.add_component(actor,guid);
        world.add_component(actor,redox_scene::Name("Preserve me".into()));
    }
    files.queue.push(FileRequest::CloseLevel);
    files.handle_requests(&ui.core,&ui.pie.lock());
    assert_eq!(files.prompt,Some(PendingAction::CloseLevel));
    files.answer_prompt(PromptAnswer::Save,&ui.core,&ui.pie.lock());
    files.queue.push(FileRequest::NewLevel);
    files.handle_requests(&ui.core,&ui.pie.lock());
    assert_eq!(files.prompt,None,"do not replace the active save continuation");
    assert!(!files.request_quit(&ui.core));
    let mut dialog=files.dialog.take().expect("Save As is required");
    assert_eq!(dialog.purpose,PathPurpose::SaveAs);
    dialog.text=scratch.0.display().to_string(); // Writing a scene over a directory fails.
    assert!(files.confirm_dialog(&dialog,&ui.core).is_err());
    assert!(files.level.is_some());
    assert_eq!(ui.core.world.lock().all_entities().count(),1);
    let destination=scratch.0.join("preserved.scene.ron");
    dialog.text=destination.display().to_string();
    files.confirm_dialog(&dialog,&ui.core).unwrap();
    assert!(files.level.is_none(),"original Close request continues only after Save As");
    assert_eq!(ui.core.world.lock().all_entities().count(),0);
    files.load_level(&destination,&ui.core).unwrap();
    let world=ui.core.world.lock();
    let actor=redox_editor_core::GuidResolver::resolve(&world,guid).unwrap();
    assert_eq!(world.get_component::<redox_scene::Name>(actor).unwrap().0,"Preserve me");
}

#[test]
fn cancelling_save_as_does_not_leak_the_deferred_close() {
    let (scratch,ui,mut files,_project)=fixture();
    files.new_level(&ui.core);
    {
        let mut world=ui.core.world.lock();
        let actor=world.spawn();
        world.add_component(actor,redox_scene::Name("Keep draft".into()));
    }
    files.gated(PendingAction::CloseLevel,&ui.core);
    files.answer_prompt(PromptAnswer::Save,&ui.core,&ui.pie.lock());
    // The dialog owns the deferred operation; cancellation drops the dialog.
    drop(files.dialog.take().expect("pending Save As"));
    files.open_path_dialog_with(PathPurpose::SaveAs,scratch.0.join("draft.scene.ron").display().to_string());
    let ordinary=files.dialog.take().unwrap();
    files.confirm_dialog(&ordinary,&ui.core).unwrap();
    assert!(files.level.is_some());
    assert_eq!(ui.core.world.lock().all_entities().count(),1);
}

#[test]
fn report_open_scene_uses_exact_path_and_preserves_a_dirty_draft() {
    let (scratch, ui, mut files, _project) = fixture();
    let root = scratch.0.join("indexed-rooms");
    for folder in ["first", "second"] {
        let path = root.join(folder).join("Same.scene.ron");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut world = World::new();
        let actor = world.spawn();
        world.add_component(actor, redox_scene::Name(folder.into()));
        redox_editor_scene::SceneDocument::new(folder)
            .save_as(&path, &ui.core.registry.lock(), &mut world).unwrap();
    }
    files.new_level(&ui.core);
    {
        let mut world = ui.core.world.lock();
        let e = world.spawn();
        world.add_component(e, redox_scene::Name("draft".into()));
    }
    let relative = Path::new("second/Same.scene.ron");
    let request = |files: &mut FileMenu, path| files.request_indexed_scene(
        &root, path, &ui.core, &ui.pie.lock()
    );
    request(&mut files, Path::new("../Same.scene.ron"));
    assert!(files.prompt.is_none());
    request(&mut files, relative);
    assert!(matches!(files.prompt, Some(PendingAction::OpenIndexedLevel { .. })));
    files.answer_prompt(PromptAnswer::Cancel, &ui.core, &ui.pie.lock());
    assert_eq!(files.level().unwrap().title(), "untitled");
    assert!(files.is_dirty(&ui.core));

    request(&mut files, relative);
    files.answer_prompt(PromptAnswer::DontSave, &ui.core, &ui.pie.lock());
    assert_eq!(files.level().unwrap().path(), Some(root.join(relative).as_path()));
    {
        let mut world = ui.core.world.lock();
        let e = world.spawn();
        world.add_component(e, redox_scene::Name("another draft".into()));
    }
    request(&mut files, relative);
    assert!(files.prompt.is_none(), "requesting already open scene must not reload the draft");
    assert!(files.is_dirty(&ui.core));

    let corrupt = root.join("first/Same.scene.ron");
    request(&mut files, Path::new("first/Same.scene.ron"));
    fs::write(&corrupt, b"invalid scene").unwrap();
    files.answer_prompt(PromptAnswer::DontSave, &ui.core, &ui.pie.lock());
    assert_eq!(files.level().unwrap().path(), Some(root.join(relative).as_path()));
    assert!(files.is_dirty(&ui.core), "failed load cannot replace the draft");
}

#[test]
fn file_menu_reload_scene_distinguishes_draft_from_disk_revision() {
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2, epaint::Shape};
    fn find_reload(shape: &Shape) -> Option<Pos2> {
        match shape {
            Shape::Text(label) if label.galley.job.text == "Reload Scene" => {
                Some(label.pos + label.galley.rect.center().to_vec2())
            }
            Shape::Vec(shapes) => shapes.iter().find_map(find_reload),
            _ => None,
        }
    }

    let (scratch, ui, mut files, _project) = fixture();
    let path = scratch.0.join("reloaded.scene.ron");
    let write = |name| redox_editor_scene::SceneDocument::new(name)
        .save_as(&path, &ui.core.registry.lock(), &mut World::new()).unwrap();
    write("Disk v1");
    files.load_level(&path, &ui.core).unwrap();
    write("Disk v2");

    let egui = egui::Context::default();
    let render = |files: &mut FileMenu, events| {
        let mut frame = egui.run_ui(RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(700., 540.))),
            events, ..Default::default()
        }, |ui| files.show_items(ui));
        frame.textures_delta.clear();
        frame
    };
    let reload = |files: &mut FileMenu| {
        let _ = render(files, vec![]);
        let frame = render(files, vec![]);
        let pos = frame.shapes.iter().find_map(|s| find_reload(&s.shape))
            .expect("Reload Scene must be available from the File menu");
        for pressed in [true, false] {
            let _ = render(files, vec![
                Event::PointerMoved(pos),
                Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE },
            ]);
        }
        files.handle_requests(&ui.core, &ui.pie.lock());
    };
    reload(&mut files);
    assert_eq!(files.level().unwrap().title(), "Disk v2");
    assert!(!files.is_dirty(&ui.core));

    let new_actor = ui.core.world.lock().spawn();
    ui.core.world.lock().add_component(new_actor, redox_scene::Name("Draft edit".into()));
    write("Disk v3");
    reload(&mut files);
    assert!(files.prompt.is_some());
    files.answer_prompt(PromptAnswer::Cancel, &ui.core, &ui.pie.lock());
    assert_eq!(files.level().unwrap().title(), "Disk v2");
    assert!(files.is_dirty(&ui.core));

    reload(&mut files);
    fs::write(&path, "broken RON").unwrap();
    files.answer_prompt(PromptAnswer::DontSave, &ui.core, &ui.pie.lock());
    assert_eq!(files.level().unwrap().title(), "Disk v2");
    assert_eq!(ui.core.world.lock().get_component::<redox_scene::Name>(new_actor).unwrap().0, "Draft edit");
    assert!(files.is_dirty(&ui.core));

    write("Disk v3");
    let externally_written = fs::read(&path).unwrap();
    reload(&mut files);
    files.answer_prompt(PromptAnswer::DontSave, &ui.core, &ui.pie.lock());
    assert_eq!(files.level().unwrap().title(), "Disk v3");
    assert!(!files.is_dirty(&ui.core));
    assert_eq!(ui.core.world.lock().all_entities().count(), 0);
    assert_eq!(fs::read(path).unwrap(), externally_written);
}
