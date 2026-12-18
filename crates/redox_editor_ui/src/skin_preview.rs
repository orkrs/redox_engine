//! Inspector transport for auditioning imported rig clips without modifying glTF.
use redox_editor_core::{
    UndoCommand, UndoStack, guid::GuidResolver, markers::SceneAnimationPreview,
    preview_transport::SkinPreviewTransport,
};
use redox_ecs::{Entity, World};
use redox_reflect::Reflect;

/// Clip labels and durations discovered from a placed glTF rig.
#[derive(Clone, Debug)]
pub struct SkinPreviewClips(pub Vec<(String, f32)>);

impl SkinPreviewClips {
    fn duration(&self, clip: &str) -> f32 {
        self.0.iter().find(|(name, _)| name == clip)
            .map_or(0.0, |(_, duration)| *duration)
    }
}

/// Advances active auditions, independently for each entity. Used before the
/// viewport builds its frame; it does not author a pose or add an undo entry.
pub fn advance_previews(world: &mut World, delta: f32) {
    let states: Vec<_> = world.query::<(Entity, &SceneAnimationPreview, &SkinPreviewClips, &SkinPreviewTransport)>()
        .iter(world)
        .filter(|(_, _, _, transport)| transport.playing)
        .map(|(entity, saved, clips, _)| (entity, saved.clone(), clips.duration(&saved.clip)))
        .collect();
    for (entity, saved, duration) in states {
        if let Some(transport) = world.get_component_mut::<SkinPreviewTransport>(entity) {
            transport.advance(&saved, duration, delta);
        }
    }
}

#[derive(Clone, Copy, Default)]
struct SkinScrubSession {
    audition_only: bool,
}

/// Responses to the real Inspector controls, useful for input integration tests.
pub struct PreviewWidgets {
    pub transport: egui::Response,
    pub looping: egui::Response,
    pub timeline: egui::Response,
    pub clips: egui::Response,
    pub clip_rows: Vec<(String, egui::Rect)>,
    /// Changes whether scrubbing writes scene history.
    pub audition_only: egui::Response,
    /// Explicitly makes the auditioned time the startup pose.
    pub commit_pose: Option<egui::Response>,
    /// Restores the saved time without an edit.
    pub reset_pose: Option<egui::Response>,
}

fn author_pose(
    world: &mut World,
    entity: Entity,
    undo: &mut UndoStack,
    before: SceneAnimationPreview,
    after: SceneAnimationPreview,
    label: &str,
) {
    if before == after {
        return;
    }
    let guid = GuidResolver::ensure(world, entity);
    let command = UndoCommand::SetComponent {
        guid, type_name: SceneAnimationPreview::type_name().into(),
        before: Some(before.to_value()), after: Some(after.to_value()),
    };
    world.add_component(entity, after);
    undo.begin(label);
    undo.push(command);
    undo.commit();
}

/// Draws the real Inspector controls. Play/Pause/Loop only change the session.
/// Choosing a clip authors a scene edit; dragging auditions the pose and
/// authors one edit on release rather than writing one edit per frame.
pub fn show(
    ui: &mut egui::Ui, world: &mut World, entity: Entity, undo: &mut UndoStack,
) -> Option<PreviewWidgets> {
    ui.push_id(("skin-preview", entity.id(), entity.generation()), |ui| {
        show_entity(ui, world, entity, undo)
    }).inner
}

fn show_entity(
    ui: &mut egui::Ui, world: &mut World, entity: Entity, undo: &mut UndoStack,
) -> Option<PreviewWidgets> {
    let catalog = world.get_component::<SkinPreviewClips>(entity)?.clone();
    let editable = world.get_component::<redox_editor_core::markers::Locked>(entity).is_none();
    let mut saved = world.get_component::<SceneAnimationPreview>(entity)?.clone();
    let mut transport = world.get_component::<SkinPreviewTransport>(entity)
        .cloned().unwrap_or_else(|| SkinPreviewTransport::new(&saved));
    transport.synchronize(&saved);

    ui.separator();
    ui.strong("Imported animation preview");
    let mut selected = None;
    let mut clip_rows = Vec::new();
    let clips = ui.add_enabled_ui(editable, |ui| {
        egui::ComboBox::from_id_salt(("imported_clip", entity.id()))
        .selected_text(&saved.clip)
        .show_ui(ui, |ui| {
            for (name, _) in &catalog.0 {
                let row = ui.selectable_label(saved.clip == *name, name);
                clip_rows.push((name.clone(), row.rect));
                if row.clicked() && saved.clip != *name {
                    selected = Some(name.clone());
                }
            }
        }).response
    }).inner;
    if editable && let Some(clip) = selected {
        let next = SceneAnimationPreview { clip, time: 0.0 };
        author_pose(world, entity, undo, saved, next.clone(), "Choose preview clip");
        saved = next;
        transport.synchronize(&saved);
    }
    if let Some((_, duration)) = catalog.0.iter().find(|(name, _)| name == &saved.clip) {
        transport.reconcile_duration(*duration);
    } else {
        ui.weak("Saved clip is no longer in the source. Showing the bind pose; choose a current clip to update this scene.");
    }
    let duration = catalog.duration(&saved.clip);
    let mut session=world.get_component::<SkinScrubSession>(entity).copied().unwrap_or_default();
    let mut audition = !editable || session.audition_only;
    let audition_only = ui.add_enabled(editable, egui::Checkbox::new(&mut audition, "Scrub without saving"));
    if audition_only.changed() {
        session.audition_only = audition;
    }
    if audition_only.changed() && !audition {
        transport.playing=false;
        transport.time=saved.time.clamp(0.,duration.max(0.));
    }
    let (play, looping) = ui.horizontal(|ui| {
        let play = ui.add_enabled(
            duration > 0.0, egui::Button::new(if transport.playing { "Pause" } else { "Play" }),
        );
        if play.clicked() {
            transport.toggle(duration);
        }
        let looping = ui.checkbox(&mut transport.looping, "Loop");
        (play, looping)
    }).inner;
    let mut edit = transport.time.clamp(0.0, duration.max(0.0));
    let timeline = ui.add_enabled(
        duration > 0.0, egui::Slider::new(&mut edit, 0.0..=duration.max(0.0))
            .text("Preview time (s)")
            .fixed_decimals(3)
            .show_value(false),
    );
    if timeline.drag_started() || timeline.dragged() || timeline.changed() {
        transport.playing = false;
        transport.time = edit;
    }
    let released=timeline.drag_stopped() || (timeline.changed() && !timeline.is_pointer_button_down_on());
    let (commit_pose,reset_pose)=if audition {
        let (commit,reset)=ui.horizontal(|ui|{
            let commit=ui.add_enabled(editable && duration.is_finite() && duration>0. && transport.time!=saved.time && !transport.playing,
                egui::Button::new("Save preview pose"));
            let reset=ui.button("Return to saved pose");
            (commit,reset)
        }).inner;
        if reset.clicked() {
            transport.playing=false;
            transport.time=saved.time.clamp(0.,duration.max(0.));
        }
        (Some(commit),Some(reset))
    } else {(None,None)};
    if editable && ((!audition && released) || commit_pose.as_ref().is_some_and(egui::Response::clicked)) {
        let next = SceneAnimationPreview { clip: saved.clip.clone(), time: transport.time };
        author_pose(world, entity, undo, saved, next.clone(), "Set preview pose");
        transport.synchronize(&next);
    }
    if transport.playing {
        ui.ctx().request_repaint();
    }
    ui.small(format!("{:.3} / {:.3} s", transport.time, duration));
    ui.weak(if !editable {"Locked actor: scrubbing is temporary; the saved clip and pose cannot be changed here."}
        else if audition {"Scrubbing is temporary until Save preview pose."}
        else {"Play and Loop are temporary. Scrubbing pauses and saves the pose on release."});
    world.add_component(entity, transport);
    world.add_component(entity, session);
    Some(PreviewWidgets { transport: play, looping, timeline, clips, clip_rows, audition_only, commit_pose, reset_pose })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn egui_scrubbing_updates_only_the_selected_preview() {
        let mut world = World::new();
        let selected = world.spawn();
        let unselected = world.spawn();
        for entity in [selected, unselected] {
            world.add_component(entity, SkinPreviewClips(vec![("Lift".to_string(), 1.0)]));
            world.add_component(entity, SceneAnimationPreview {
                clip: "Lift".to_string(), time: 0.0,
            });
        }
        let ctx = egui::Context::default();
        let mut undo = UndoStack::default();
        let mut rect = egui::Rect::ZERO;
        let mut frame = ctx.run_ui(Default::default(), |ui| {
            rect = show(ui, &mut world, selected, &mut undo).unwrap().timeline.rect;
        });
        frame.textures_delta.clear();
        let pos = egui::pos2(rect.left() + 70.0, rect.center().y);
        let mut press = egui::RawInput::default();
        press.events = vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE,
            },
        ];
        let mut frame = ctx.run_ui(press, |ui| {
            let _ = show(ui, &mut world, selected, &mut undo);
        });
        frame.textures_delta.clear();
        assert_eq!(world.get_component::<SceneAnimationPreview>(selected).unwrap().time, 0.0);
        let mut release = egui::RawInput::default();
        release.events.push(egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE,
        });
        let mut frame = ctx.run_ui(release, |ui| {
            let _ = show(ui, &mut world, selected, &mut undo);
        });
        frame.textures_delta.clear();
        let time = world.get_component::<SceneAnimationPreview>(selected).unwrap().time;
        assert!(time > 0.25 && time <= 1.0, "scrubbed time {time}");
        assert_eq!(world.get_component::<SceneAnimationPreview>(unselected).unwrap().time, 0.0);
        assert_eq!(undo.entries().len(), 1);
    }
}

#[test]
fn imported_scrub_audition_does_not_author_until_explicit_save() {
    use egui::{Context,Event,Modifiers,PointerButton,Pos2,RawInput,Rect};
    let mut world=World::new();
    let actor=world.spawn();
    let peer=world.spawn();
    for entity in [actor,peer] {
        world.add_component(entity,SkinPreviewClips(vec![("Lift".into(),1.)]));
        world.add_component(entity,SceneAnimationPreview{clip:"Lift".into(),time:0.});
    }
    let ctx=Context::default();
    let mut undo=UndoStack::default();
    let mut registry=redox_reflect::TypeRegistry::new();
    registry.register::<SceneAnimationPreview>();
    let frame=|world:&mut World,undo:&mut UndoStack,events| {
        let mut controls=[Rect::ZERO;4];
        let mut output=ctx.run_ui(RawInput{events,focused:true,screen_rect:Some(
            Rect::from_min_size(Pos2::ZERO,egui::vec2(900.,620.))),..Default::default()},|ui|{
            let shown=show(ui,world,actor,undo).unwrap();
            controls=[shown.audition_only.rect,shown.timeline.rect,
                shown.commit_pose.map_or(Rect::ZERO,|r|r.rect),
                shown.reset_pose.map_or(Rect::ZERO,|r|r.rect)];
        });
        output.textures_delta.clear();
        controls
    };
    let click=|world:&mut World,undo:&mut UndoStack,pos|{
        for pressed in [true,false] {frame(world,undo,vec![Event::PointerMoved(pos),Event::PointerButton{
            pos,pressed,button:PointerButton::Primary,modifiers:Modifiers::NONE,
        }]);}
    };
    let state=|w:&World|{
        let saved=w.get_component::<SceneAnimationPreview>(actor).unwrap();
        (saved.time,w.get_component::<SkinPreviewTransport>(actor).unwrap().sampled_time(saved))
    };
    frame(&mut world,&mut undo,vec![]);
    let controls=frame(&mut world,&mut undo,vec![]);
    click(&mut world,&mut undo,controls[0].center());
    let controls=frame(&mut world,&mut undo,vec![]);
    let time=egui::pos2(controls[1].left()+70.,controls[1].center().y);
    click(&mut world,&mut undo,time);
    let (saved,sampled)=state(&world);
    assert_eq!(saved,0.);
    assert!(sampled>0.25 && sampled<=1.);
    assert!(!undo.is_dirty() && undo.is_empty());
    assert_eq!(world.get_component::<SceneAnimationPreview>(peer).unwrap().time,0.);
    let controls=frame(&mut world,&mut undo,vec![]);
    click(&mut world,&mut undo,controls[3].center());
    assert_eq!(state(&world),(0.,0.));
    assert!(undo.is_empty());
    click(&mut world,&mut undo,time);
    let controls=frame(&mut world,&mut undo,vec![]);
    click(&mut world,&mut undo,controls[2].center());
    assert_eq!(state(&world),(sampled,sampled));
    assert_eq!(undo.len(),1);
    assert!(undo.undo(&mut world,&registry));
    assert_eq!(state(&world),(0.,0.));
    assert_eq!(world.get_component::<SceneAnimationPreview>(peer).unwrap().time,0.);
    eprintln!("IMPORT_AUDITION saved 0; temporary preview {sampled:.3}; reset 0; explicit commit one undo");
}

#[test]
fn locked_skin_preview_remains_scrubbable_without_authoring() {
    use egui::{Context,Event,Modifiers,PointerButton,Pos2,RawInput,Rect};
    use redox_editor_core::markers::Locked;
    let mut world = World::new();
    let actor = world.spawn();
    world.add_component(actor, Locked);
    world.add_component(actor, SkinPreviewClips(vec![("Lift".into(), 1.), ("Other".into(), 1.)]));
    world.add_component(actor, SceneAnimationPreview { clip: "Lift".into(), time: 0. });
    let ctx = Context::default();
    let mut undo = UndoStack::default();
    let frame = |world: &mut World, undo: &mut UndoStack, events| {
        let mut controls = None;
        let mut output = ctx.run_ui(RawInput { events, focused: true, screen_rect: Some(
            Rect::from_min_size(Pos2::ZERO, egui::vec2(900.,620.))), ..Default::default()
        }, |ui| { controls = show(ui,world,actor,undo); });
        output.textures_delta.clear();
        controls.unwrap()
    };
    let click = |world: &mut World, undo: &mut UndoStack, pos| {
        for pressed in [true, false] {
            frame(world, undo, vec![Event::PointerMoved(pos), Event::PointerButton {
                pos, pressed, button: PointerButton::Primary, modifiers: Modifiers::NONE,
            }]);
        }
    };
    let _ = frame(&mut world, &mut undo, vec![]);
    let rect = frame(&mut world, &mut undo, vec![]).timeline.rect;
    click(&mut world, &mut undo, egui::pos2(rect.left() + 70., rect.center().y));
    let state = |world: &World| {
        let authored = world.get_component::<SceneAnimationPreview>(actor).unwrap();
        let cursor = world.get_component::<SkinPreviewTransport>(actor).unwrap();
        (authored.time, cursor.sampled_time(authored))
    };
    assert_eq!(state(&world).0, 0., "locked preview scrub must not write an authored time");
    assert!(state(&world).1 > 0.25);
    assert!(!undo.is_dirty() && undo.is_empty());
    let controls = frame(&mut world, &mut undo, vec![]);
    assert!(!controls.clips.enabled());
    assert!(!controls.audition_only.enabled());
    assert!(!controls.commit_pose.unwrap().enabled());
    click(&mut world, &mut undo, controls.reset_pose.unwrap().rect.center());
    assert_eq!(state(&world), (0.,0.));

    world.remove_component::<Locked>(actor);
    let controls = frame(&mut world, &mut undo, vec![]);
    assert!(controls.clips.enabled());
    assert!(controls.commit_pose.is_none(), "prior legacy scrub preference is restored");
    let rect = controls.timeline.rect;
    click(&mut world, &mut undo, egui::pos2(rect.left() + 70., rect.center().y));
    assert!(state(&world).0 > 0.25);
    assert_eq!(undo.len(), 1);
}
