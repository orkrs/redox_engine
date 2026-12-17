//! Autosave and crash recovery of the editor application: the level source, the start-up
//! question, the answers of the recovery dialog and the close-time session end.

use super::EditorApp;
use redox_editor_core::EditorContext;
use redox_editor_core::EditorLog;
use redox_editor_core::autosave::{
    AutosavePolicy, AutosaveService, AutosaveSource, Clock, SystemClock, WriteMode,
};
use redox_editor_core::recovery::{
    RecoveryCheck, RecoveryChoice, RecoveryOffer, RecoveryQuery, apply_recovery, check_recovery,
};
use redox_editor_core::settings::{EditorSettings, SETTINGS_FILE};
use redox_editor_ui::{RecoveryAnswer, RecoveryPrompt};
use std::path::{Path, PathBuf};

/// Autosave source of the level open in the editor.
///
/// Stand-in for the time before a scene level is open: OFPA worlds write their actors as they
/// change, so this source is never dirty and writes nothing. An open scene level is autosaved
/// through `FileMenu::autosave_source` instead.
pub(crate) struct OpenLevel<'a> {
    core: &'a EditorContext,
    name: &'a str,
    scene_path: Option<PathBuf>,
}

impl AutosaveSource for OpenLevel<'_> {
    fn is_dirty(&self) -> bool {
        self.scene_path.is_some() && self.core.undo.lock().is_dirty()
    }

    fn level_name(&self) -> String {
        self.name.to_string()
    }

    fn level_path(&self) -> Option<PathBuf> {
        self.scene_path.clone()
    }

    fn snapshot_bytes(&self) -> Result<Vec<u8>, String> {
        let world = self.core.world.lock();
        let registry = self.core.registry.lock();
        registry
            .to_ron(&world)
            .map(String::into_bytes)
            .map_err(|err| err.to_string())
    }
}

/// Level name of an opened world folder (`worlds/arena` gives `arena`).
pub(crate) fn level_name_of(world_root: &str) -> String {
    Path::new(world_root)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("world")
        .to_string()
}

/// Creates the autosave service for an existing world folder. Without such a folder (the demo
/// scene) there is nowhere to keep `.redox/`, so no service is created.
pub(crate) fn create_service(
    world_root: &str,
    settings: &EditorSettings,
    log: &EditorLog,
) -> Option<AutosaveService> {
    let root = PathBuf::from(world_root);
    if !root.is_dir() {
        return None;
    }
    Some(AutosaveService::new(
        root,
        settings.autosave,
        Box::new(SystemClock),
        log.clone(),
        WriteMode::Background,
    ))
}

/// The question for the start of this session, if a crashed or concurrent session left one.
///
/// `registry` validates the newest autosave by really parsing it into a scratch world (F5-11)
/// instead of accepting anything that merely looks like RON.
pub(crate) fn startup_prompt(
    service: Option<&AutosaveService>,
    level: &str,
    log: &EditorLog,
    registry: &redox_reflect::TypeRegistry,
) -> Option<RecoveryPrompt> {
    let service = service?;
    let query = RecoveryQuery {
        project_root: service.project_root(),
        level,
        level_path: None,
        now: SystemClock.now_secs(),
        interval_secs: service.policy().interval_secs,
    };
    let is_valid = |bytes: &[u8]| {
        std::str::from_utf8(bytes).is_ok_and(|text| {
            registry
                .from_ron(&mut redox_ecs::World::new(), text)
                .is_ok()
        })
    };
    match check_recovery(&query, &is_valid, log) {
        RecoveryCheck::Clean => None,
        RecoveryCheck::Offer(offer) => Some(RecoveryPrompt::Offer(offer)),
        RecoveryCheck::LockedByOtherSession(lock) => Some(RecoveryPrompt::Locked(lock)),
    }
}

/// Replaces the editor world with the contents of a recovered autosave
/// snapshot (F5-11), returning the number of restored entities.
///
/// The snapshot is first validated against a scratch world; only a clean
/// parse clears the current world (seed demo content included). On success
/// the document is marked dirty (so the next save/autosave cycle persists
/// the recovered state) and the undo history is reset — pre-recovery steps
/// reference replaced entities; recovery is a fresh start, not an edit.
pub(crate) fn load_recovered_into(core: &EditorContext, bytes: &[u8]) -> Result<usize, String> {
    let text = std::str::from_utf8(bytes).map_err(|err| format!("autosave is not text: {err}"))?;
    // Lock order world -> registry, matching `OpenLevel::snapshot_bytes`.
    let mut world = core.world.lock();
    let registry = core.registry.lock();

    let mut scratch = redox_ecs::World::new();
    registry
        .from_ron(&mut scratch, text)
        .map_err(|err| format!("autosave does not parse as a level: {err}"))?;
    let restored = scratch.all_entities().count();

    let existing: Vec<redox_ecs::Entity> = world.all_entities().collect();
    for entity in existing {
        world.despawn(entity); // undo: init — wholesale recovery replace, history reset below
    }
    registry
        .from_ron(&mut world, text)
        .map_err(|err| format!("autosave failed to load after validation: {err}"))?;
    drop(registry);
    drop(world);
    // The pre-recovery undo history references replaced entities; start clean.
    *core.undo.lock() = redox_editor_core::UndoStack::default();
    core.undo.lock().mark_dirty();
    Ok(restored)
}

/// Takes the session lock for `level`. Failures are logged; the editor keeps running.
pub(crate) fn begin_session(
    autosave: &mut Option<AutosaveService>,
    core: &EditorContext,
    level: &str,
) {
    let Some(service) = autosave.as_mut() else {
        return;
    };
    let source = OpenLevel {
        core,
        name: level,
        scene_path: None,
    };
    if let Err(err) = service.begin_session(&source) {
        core.log
            .error(format!("session lock could not be written: {err}"));
    }
}

impl EditorApp {
    /// Runs one autosave cycle from the main loop, once the session lock is held.
    pub(super) fn tick_autosave(&mut self) {
        if self.ui_ctx.pie.lock().blocks_persistent_save() { return; }
        let Some(service) = self.autosave.as_mut() else {
            return;
        };
        if !service.is_session_active() {
            return;
        }
        let transactions = self.core.undo.lock().len() as u64;
        if let Some(source) = self.files.autosave_source(&self.core) {
            service.tick(&source, transactions);
            return;
        }
        let source = OpenLevel {
            core: &self.core,
            name: &self.level_name,
            scene_path: None,
        };
        service.tick(&source, transactions);
    }

    /// Ends the session at a normal close: the lock and autosaves go when the level is clean.
    pub(super) fn finish_autosave(&mut self) {
        let Some(service) = self.autosave.as_mut() else {
            return;
        };
        let dirty = match self.files.autosave_source(&self.core) {
            Some(source) => source.is_dirty(),
            None => false,
        };
        if let Err(err) = service.finish_session(dirty) {
            self.core
                .log
                .warn(format!("session lock could not be removed: {err}"));
        }
    }

    /// Carries out the answer of the recovery dialog.
    ///
    /// Recover: the autosave is loaded into the level world (F5-11) and the
    /// document is marked dirty, so saving persists the recovered state.
    /// Discard: the autosaves move to `discarded/`.
    /// Cancel: the editor runs without autosave for this start, so no existing autosave or lock
    /// is touched.
    pub(super) fn apply_recovery_answer(&mut self, answer: RecoveryAnswer) {
        match answer {
            RecoveryAnswer::Recover(offer) => self.resolve_offer(&offer, RecoveryChoice::Recover),
            RecoveryAnswer::Discard(offer) => self.resolve_offer(&offer, RecoveryChoice::Discard),
            RecoveryAnswer::OpenAnyway => {
                self.core
                    .log
                    .warn("project opened although another session may own it");
                begin_session(&mut self.autosave, &self.core, &self.level_name);
            }
            RecoveryAnswer::Cancel => {
                self.core
                    .log
                    .info("recovery declined: autosave is off for this session");
                self.autosave = None;
            }
        }
    }

    /// Applies a recover or discard choice to an offer, then takes the session lock.
    fn resolve_offer(&mut self, offer: &RecoveryOffer, choice: RecoveryChoice) {
        let Some(service) = self.autosave.as_ref() else {
            return;
        };
        let result = apply_recovery(
            service.project_root(),
            offer,
            choice,
            SystemClock.now_secs(),
        );
        match result {
            Ok(Some(bytes)) => match load_recovered_into(&self.core, &bytes) {
                Ok(count) => self.core.log.info(format!(
                    "recovered autosave of {} loaded ({count} entities, {} bytes); document marked dirty",
                    offer.level,
                    bytes.len()
                )),
                // The autosave file stays on disk: a later start can retry.
                Err(err) => self.core.log.error(format!(
                    "recovered autosave of {} could not be loaded and is kept for a later retry: {err}",
                    offer.level
                )),
            },
            Ok(None) => self
                .core
                .log
                .info(format!("autosaves of {} moved to discarded/", offer.level)),
            Err(err) => self.core.log.error(format!("recovery failed: {err}")),
        }
        begin_session(&mut self.autosave, &self.core, &self.level_name);
    }

    /// Stores new autosave preferences, writes them to `editor_settings.ron` and applies them.
    pub(super) fn apply_preferences(&mut self, policy: AutosavePolicy) {
        self.settings.autosave = policy;
        if let Err(err) = self.settings.save(Path::new(SETTINGS_FILE)) {
            self.core
                .log
                .error(format!("settings were not saved: {err}"));
        }
        if let Some(service) = self.autosave.as_mut() {
            service.set_policy(policy);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use redox_math::{Transform, Vec3};
    use redox_reflect::{TypeRegistry, register_engine_defaults};

    fn test_core() -> EditorContext {
        let mut registry = TypeRegistry::new();
        register_engine_defaults(&mut registry);
        EditorContext::new(registry)
    }

    fn seed_transform(core: &EditorContext, x: f32) -> redox_ecs::Entity {
        let mut world = core.world.lock();
        let e = world.spawn();
        world.add_component(e, Transform::from_translation(Vec3::new(x, 0.0, 0.0)));
        e
    }

    #[test]
    fn recovered_snapshot_replaces_the_world_and_marks_dirty() {
        let core = test_core();
        seed_transform(&core, 5.0);
        let bytes = {
            let registry = core.registry.lock();
            let world = core.world.lock();
            registry
                .to_ron(&world)
                .expect("snapshot serializes")
                .into_bytes()
        };

        // Trash the world: recovery must replace, not append.
        {
            let mut world = core.world.lock();
            for e in world.all_entities().collect::<Vec<_>>() {
                world.despawn(e);
            }
        }
        seed_transform(&core, -9.0);
        seed_transform(&core, 7.0);
        assert!(!core.is_dirty(), "fresh undo history starts clean");

        let restored = load_recovered_into(&core, &bytes).expect("recovery loads");
        assert_eq!(restored, 1);

        let world = core.world.lock();
        let entities: Vec<_> = world.all_entities().collect();
        assert_eq!(entities.len(), 1, "only the recovered entity remains");
        let t = world
            .get_component::<Transform>(entities[0])
            .expect("transform restored");
        assert_eq!(t.translation, Vec3::new(5.0, 0.0, 0.0));
        drop(world);
        assert!(
            core.is_dirty(),
            "recovered state is unsaved until next save"
        );
    }

    #[test]
    fn damaged_snapshot_is_rejected_without_touching_the_world() {
        let core = test_core();
        seed_transform(&core, 3.0);

        let err =
            load_recovered_into(&core, b"<<< not a level").expect_err("damaged bytes must fail");
        assert!(
            err.contains("does not parse") || err.contains("not text"),
            "unexpected error: {err}"
        );

        let world = core.world.lock();
        assert_eq!(
            world.all_entities().count(),
            1,
            "world untouched on failure"
        );
    }
}
