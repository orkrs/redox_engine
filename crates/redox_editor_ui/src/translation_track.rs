//! Translation-channel Inspector timeline with one transaction per explicit edit.
use redox_ecs::{Entity, World};
use redox_editor_core::{
    GuidResolver, UndoCommand, UndoStack,
    markers::Locked,
    translation_track::{
        TranslationAxis, TranslationInterpolation, TranslationKey, TranslationKeyClipboard,
        TranslationPasteError, TranslationPreviewSpeed, TranslationXPreview, TranslationXTrack,
    },
};
use redox_math::Transform;
use redox_reflect::Reflect;
use std::sync::Arc;

fn commit(
    world: &mut World,
    entity: Entity,
    undo: &mut UndoStack,
    before: Option<&TranslationXTrack>,
    after: TranslationXTrack,
    label: &str,
) {
    if before == Some(&after) {
        return;
    }
    let guid = GuidResolver::ensure(world, entity);
    let command = UndoCommand::SetComponent {
        guid,
        type_name: TranslationXTrack::type_name().into(),
        before: before.map(Reflect::to_value),
        after: Some(after.to_value()),
    };
    world.add_component(entity, after);
    undo.begin(label);
    undo.push(command);
    undo.commit();
}

/// Advances active authored X previews without creating authoring history.
pub fn advance_previews(world: &mut World, delta: f32) {
    let tracks: Vec<_> = world
        .query::<(Entity, &TranslationXTrack, &TranslationXPreview)>()
        .iter(world)
        .map(|(entity, track, _)| (entity, track.duration()))
        .collect();
    for (entity, duration) in tracks {
        if let Some(state) = world.get_component_mut::<TranslationXPreview>(entity) {
            state.advance(duration, delta);
        }
    }
}

/// Geometry of the real Inspector controls, also used by input integration tests.
#[allow(missing_docs)]
#[derive(Default)]
pub struct TrackWidgets {
    pub create: Option<egui::Rect>,
    pub copy_clip: Option<egui::Rect>,
    pub paste_clip: Option<egui::Rect>,
    pub can_paste_clip: bool,
    pub preview: Option<egui::Rect>,
    pub scrub: Option<egui::Rect>,
    pub play: Option<egui::Rect>,
    pub looping: Option<egui::Rect>,
    pub reverse: Option<egui::Rect>,
    pub speed_choices: [Option<egui::Rect>; 3],
    pub key_nav: [Option<egui::Rect>; 2],
    pub key_nav_targets: [Option<f32>; 2],
    pub preview_range_buttons: [Option<egui::Rect>; 3],
    pub preview_range_enabled: [bool; 3],
    pub preview_range: Option<(f32, f32)>,
    pub range_from_selection: Option<egui::Rect>,
    pub range_selection_span: Option<(f32, f32)>,
    pub duration: Option<egui::Rect>,
    pub apply_duration: Option<egui::Rect>,
    pub rows: Vec<egui::Rect>,
    pub axes: [Option<egui::Rect>; 3],
    pub interpolation_choices: [Option<egui::Rect>; 2],
    pub lane_markers: [Vec<egui::Rect>; 3],
    pub selected_key_count: usize,
    pub selected_atoms: Vec<(TranslationAxis, f32)>,
    pub clear_selection: Option<egui::Rect>,
    pub copy_keys: Option<egui::Rect>,
    pub cut_keys: Option<egui::Rect>,
    pub delete_selected: Option<egui::Rect>,
    pub can_remove_selected: bool,
    pub paste_keys: Option<egui::Rect>,
    pub clipboard_count: usize,
    pub paste_error: Option<TranslationPasteError>,
    pub lane_block: Option<egui::Rect>,
    pub lane_scale: Option<(f32, f32)>,
    pub timeline_range: Option<(f32, f32)>,
    pub timeline_ruler: Option<egui::Rect>,
    pub zoom_in: Option<egui::Rect>,
    pub zoom_out: Option<egui::Rect>,
    pub grid_choices: [Option<egui::Rect>; 4],
    pub pan: Option<egui::Rect>,
    pub markers: Vec<egui::Rect>,
    pub new_key: Option<egui::Rect>,
    pub time: Option<egui::Rect>,
    pub x: Option<egui::Rect>,
    pub apply: Option<egui::Rect>,
    pub delete: Option<egui::Rect>,
}

/// Draws the scene-owned translation clip and scrubs only the editor viewport.
pub fn show(
    ui: &mut egui::Ui,
    world: &mut World,
    entity: Entity,
    undo: &mut UndoStack,
) -> TrackWidgets {
    let mut widgets = TrackWidgets::default();
    let Some(base) = world
        .get_component::<Transform>(entity)
        .map(|t| t.translation)
    else {
        return widgets;
    };
    let editable = world.get_component::<Locked>(entity).is_none();
    ui.push_id(("translation-x", entity.id(), entity.generation()), |ui| {
        ui.separator();
        ui.strong("Authored animation · Translation");
        let track = world.get_component::<TranslationXTrack>(entity).cloned();
        // Keep this value snapshot separate from the key clipboard and transient transport.
        let clipboard_id = egui::Id::new("redox-editor-translation-clip-clipboard");
        let clipboard = ui
            .ctx()
            .data(|data| data.get_temp::<Arc<TranslationXTrack>>(clipboard_id));
        if track.is_some() || clipboard.is_some() {
            ui.horizontal(|ui| {
                if let Some(track) = &track {
                    let copy = ui.button("Copy clip");
                    widgets.copy_clip = Some(copy.rect);
                    if copy.clicked() {
                        ui.ctx().data_mut(|data| {
                            data.insert_temp(clipboard_id, Arc::new(track.clone()));
                        });
                    }
                }
                widgets.can_paste_clip = editable && track.is_none() && clipboard.is_some();
                let paste = ui
                    .add_enabled(widgets.can_paste_clip, egui::Button::new("Paste clip"))
                    .on_disabled_hover_text(if track.is_some() {
                        "This actor already has a translation clip. Paste does not replace it."
                    } else if !editable {
                        "This actor is locked."
                    } else {
                        "Copy a translation clip from an actor first."
                    });
                widgets.paste_clip = Some(paste.rect);
                if paste.clicked() {
                    if let Some(snapshot) = &clipboard {
                        commit(
                            world,
                            entity,
                            undo,
                            None,
                            snapshot.as_ref().clone(),
                            "Paste translation clip",
                        );
                    }
                }
            });
        }
        let Some(mut track) = track else {
            let create = ui.add_enabled(editable, egui::Button::new("Create translation clip"));
            widgets.create = Some(create.rect);
            if create.clicked() {
                commit(
                    world,
                    entity,
                    undo,
                    None,
                    TranslationXTrack::default(),
                    "Create translation clip",
                );
            }
            return;
        };
        let draft_id = ui
            .id()
            .with(("translation-key", GuidResolver::ensure(world, entity)));
        let duration_id = draft_id.with("duration");
        let (anchor, mut duration, mut duration_error) = ui
            .ctx()
            .data(|data| data.get_temp::<(f32, f32, bool)>(duration_id))
            .unwrap_or((track.duration(), track.duration(), false));
        if anchor != track.duration() {
            duration = track.duration();
            duration_error = false;
        }
        ui.add_enabled_ui(editable, |ui| {
            ui.horizontal(|ui| {
                ui.label("Duration (s)");
                widgets.duration = Some(
                    ui.add(
                        egui::DragValue::new(&mut duration)
                            .range(0.001..=3600.0)
                            .speed(0.01)
                            .fixed_decimals(3),
                    )
                    .rect,
                );
                let apply = ui.button("Set duration");
                widgets.apply_duration = Some(apply.rect);
                if apply.clicked() {
                    let mut next = track.clone();
                    duration_error = !next.set_duration(duration);
                    if !duration_error {
                        commit(
                            world,
                            entity,
                            undo,
                            Some(&track),
                            next.clone(),
                            "Set translation duration",
                        );
                        track = next;
                    }
                }
            });
            if duration_error {
                ui.label("Duration unchanged: move or delete keys beyond the requested end first.");
            }
        });
        ui.ctx().data_mut(|data| {
            data.insert_temp(duration_id, (track.duration(), duration, duration_error))
        });

        let mut state = world.get_component::<TranslationXPreview>(entity).copied();
        let mut preview = state.is_some();
        let toggle = ui.checkbox(&mut preview, "Preview translation in viewport");
        widgets.preview = Some(toggle.rect);
        if toggle.changed() {
            if preview {
                state = Some(TranslationXPreview::new(track.duration()));
            } else {
                state = None;
                world.remove_component::<TranslationXPreview>(entity);
            }
        }
        let mut time = 0.0;
        let mut jump = None;
        if let Some(mut clock) = state {
            clock.synchronize(track.duration());
            ui.horizontal(|ui| {
                let play = ui.button(if clock.playing { "Pause" } else { "Play" });
                widgets.play = Some(play.rect);
                if play.clicked() {
                    clock.toggle();
                }
                let looping = ui.checkbox(&mut clock.looping, "Loop");
                widgets.looping = Some(looping.rect);
                let reverse = ui.checkbox(&mut clock.reverse, "Reverse");
                widgets.reverse = Some(reverse.rect);
                let (previous, next) = track.key_neighbors(clock.time);
                for (i, (target, label, missing)) in [
                    (previous, "Previous key", "No earlier XYZ key"),
                    (next, "Next key", "No later XYZ key"),
                ]
                .into_iter()
                .enumerate()
                {
                    let button = ui
                        .add_enabled(target.is_some(), egui::Button::new(label))
                        .on_disabled_hover_text(missing);
                    widgets.key_nav[i] = Some(button.rect);
                    widgets.key_nav_targets[i] = target;
                    if button.clicked() {
                        if let Some(target) = target {
                            clock.scrub(target);
                            jump = Some(target);
                        }
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("Playback speed");
                for (i, (speed, label)) in [
                    (TranslationPreviewSpeed::Half, "0.5×"),
                    (TranslationPreviewSpeed::Normal, "1×"),
                    (TranslationPreviewSpeed::Double, "2×"),
                ]
                .into_iter()
                .enumerate()
                {
                    let control = ui.selectable_label(clock.speed == speed, label);
                    widgets.speed_choices[i] = Some(control.rect);
                    if control.clicked() {
                        clock.speed = speed;
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                let (start, end) = clock.playback_range();
                ui.label(format!("Preview range: {start:.3}–{end:.3} s"));
                let can_set = [
                    clock.time >= 0.0 && clock.time < end && clock.time != start,
                    clock.time > start && clock.time <= track.duration() && clock.time != end,
                    (start, end) != (0.0, track.duration()),
                ];
                widgets.preview_range_enabled = can_set;
                for (i, (label, unavailable)) in [
                    ("Set In", "Move the cursor before Out to change In"),
                    ("Set Out", "Move the cursor after In to change Out"),
                    ("Reset range", "Preview is using the full clip"),
                ]
                .into_iter()
                .enumerate()
                {
                    let button = ui
                        .add_enabled(can_set[i], egui::Button::new(label))
                        .on_disabled_hover_text(unavailable);
                    widgets.preview_range_buttons[i] = Some(button.rect);
                    if button.clicked() {
                        match i {
                            0 => {
                                clock.set_in(clock.time);
                            }
                            1 => {
                                clock.set_out(clock.time);
                            }
                            _ => clock.reset_range(),
                        }
                    }
                }
            });
            widgets.preview_range = Some(clock.playback_range());
            time = clock.time;
            let slider = ui.add(
                egui::Slider::new(&mut time, 0.0..=track.duration())
                    .text("Scrub (s)")
                    .fixed_decimals(3),
            );
            widgets.scrub = Some(slider.rect);
            if slider.changed() || slider.drag_started() {
                clock.scrub(time);
            }
            if clock.playing {
                ui.ctx().request_repaint();
            }
            world.add_component(entity, clock);
        }
        let axis_id = draft_id.with("active-axis");
        let mut axis = ui
            .ctx()
            .data(|data| data.get_temp::<TranslationAxis>(axis_id))
            .unwrap_or_default();
        ui.horizontal(|ui| {
            for (i, candidate) in TranslationAxis::ALL.into_iter().enumerate() {
                let switch = ui.selectable_label(axis == candidate, candidate.label());
                widgets.axes[i] = Some(switch.rect);
                if switch.clicked() {
                    axis = candidate;
                }
            }
            ui.separator();
            ui.label("Interpolation");
            ui.add_enabled_ui(editable, |ui| {
                for (i, (mode, label)) in [
                    (TranslationInterpolation::Linear, "Linear"),
                    (TranslationInterpolation::Step, "Step"),
                ]
                .into_iter()
                .enumerate()
                {
                    let control = ui.selectable_label(track.interpolation(axis) == mode, label);
                    widgets.interpolation_choices[i] = Some(control.rect);
                    if control.clicked() && track.interpolation(axis) != mode {
                        let mut next = track.clone();
                        next.set_interpolation(axis, mode);
                        commit(
                            world,
                            entity,
                            undo,
                            Some(&track),
                            next.clone(),
                            "Set translation interpolation",
                        );
                        track = next;
                    }
                }
            });
        });
        let view_id = draft_id.with("timeline-view");
        let (mut zoom, mut grid_choice) = ui
            .ctx()
            .data(|data| {
                data.get_temp::<(crate::translation_track_lane::TimelineZoom, usize)>(view_id)
            })
            .unwrap_or_default();
        let old = zoom.range(track.duration(), None);
        let anchor = if preview {
            time
        } else {
            (old.start + old.end) * 0.5
        };
        ui.horizontal_wrapped(|ui| {
            let out = ui.add_enabled(zoom.level() > 0, egui::Button::new("Zoom −"));
            widgets.zoom_out = Some(out.rect);
            if out.clicked() {
                zoom.change(track.duration(), -1, anchor);
            }
            ui.label(format!("{}×", 1u8 << zoom.level()));
            let into = ui.add_enabled(zoom.level() < 3, egui::Button::new("Zoom +"));
            widgets.zoom_in = Some(into.rect);
            if into.clicked() {
                zoom.change(track.duration(), 1, anchor);
            }
            ui.label("Snap:");
            for (i, label) in ["Off", "0.10 s", "0.25 s", "0.50 s"]
                .into_iter()
                .enumerate()
            {
                let button = ui.selectable_label(grid_choice == i, label);
                widgets.grid_choices[i] = Some(button.rect);
                if button.clicked() {
                    grid_choice = i;
                }
            }
        });
        if zoom.level() > 0 {
            let mut start = zoom.range(track.duration(), None).start;
            let response = ui.add(
                egui::Slider::new(
                    &mut start,
                    0.0..=track.duration() - zoom.span(track.duration()),
                )
                .text("Window start (s)")
                .custom_formatter(|value, _| format!("{value:.6}")),
            );
            widgets.pan = Some(response.rect);
            if response.changed() {
                zoom.pan(track.duration(), start);
            }
        }
        if let Some(target) = jump {
            zoom.reveal(track.duration(), target);
        }
        let grid = [None, Some(0.10), Some(0.25), Some(0.50)][grid_choice];
        let view = zoom.range(track.duration(), grid);
        ui.ctx()
            .data_mut(|data| data.insert_temp(view_id, (zoom, grid_choice)));
        let (ruler, seek) = crate::translation_track_lane::ruler(
            ui,
            view,
            preview,
            widgets
                .preview_range
                .filter(|&r| r != (0.0, track.duration())),
        );
        widgets.timeline_ruler = Some(ruler);
        widgets.timeline_range = Some((view.start, view.end));
        if let Some(seek) = seek
            && let Some(clock) = world.get_component_mut::<TranslationXPreview>(entity)
        {
            clock.scrub(seek);
            time = seek;
        }
        let group_id = draft_id.with("selected-translation-keys");
        type Selection = TranslationKey;
        let index_of = |track: &TranslationXTrack, (axis, key): Selection| {
            track
                .keys_for(axis)
                .iter()
                .position(|candidate| *candidate == key)
                .map(|i| (axis, i))
        };
        let mut group = ui
            .ctx()
            .data(|data| data.get_temp::<Vec<Selection>>(group_id))
            .unwrap_or_default();
        let available = |key: Selection| index_of(&track, key).is_some() && view.contains(key.1.0);
        let stale_group = group.iter().any(|&key| !available(key));
        group.retain(|&key| available(key));
        let indexed: Vec<_> = group
            .iter()
            .filter_map(|&key| index_of(&track, key))
            .collect();
        ui.label("Drag empty space to select; Shift adds keys");
        let (block, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width().max(1.0), 3.0 * 24.0 + 2.0 * 3.0),
            egui::Sense::hover(),
        );
        widgets.lane_block = Some(block);
        let background = ui.interact(
            block,
            group_id.with("lane-background"),
            if editable {
                egui::Sense::click_and_drag()
            } else {
                egui::Sense::hover()
            },
        );
        let mut lanes = TranslationAxis::ALL.map(|channel| {
            let channel_id = draft_id.with(channel);
            let selected = ui
                .ctx()
                .data(|data| data.get_temp::<(f32, f32, Option<(f32, f32)>, bool)>(channel_id))
                .and_then(|draft| draft.2)
                .and_then(|key| track.keys_for(channel).iter().position(|k| *k == key));
            let others: Vec<_> = TranslationAxis::ALL
                .into_iter()
                .filter(|other| *other != channel)
                .flat_map(|axis| {
                    track
                        .keys_for(axis)
                        .iter()
                        .copied()
                        .map(move |key| (axis, key))
                })
                .filter(|key| group.len() <= 1 || !group.contains(key))
                .map(|(_, key)| key.0)
                .collect();
            let lane_group: Vec<_> = indexed
                .iter()
                .filter(|(axis, _)| *axis == channel)
                .map(|(_, index)| *index)
                .collect();
            ui.add_enabled_ui(editable, |ui| {
                ui.push_id(channel, |ui| {
                    let area = egui::Rect::from_min_size(
                        egui::pos2(block.left(), block.top() + channel.index() as f32 * 27.0),
                        egui::vec2(block.width(), 24.0),
                    );
                    crate::translation_track_lane::show(
                        ui,
                        area,
                        track.keys_for(channel),
                        &others,
                        view,
                        preview.then_some(time),
                        selected,
                        &lane_group,
                        group.len(),
                        stale_group,
                        channel.label(),
                    )
                })
                .inner
            })
            .inner
        });
        let marquee = crate::translation_track_lane::box_selection(ui, &background, block);
        let escape_idle = ui.input(|input| input.key_pressed(egui::Key::Escape))
            && !marquee.cancelled
            && !lanes.iter().any(|lane| lane.cancelled);
        let mut clear_drafts = marquee.clear || escape_idle;
        if let Some((rect, additive)) = marquee.selected {
            if !additive {
                group.clear();
                clear_drafts = true;
            }
            for (i, lane) in lanes.iter().enumerate() {
                let channel = TranslationAxis::ALL[i];
                for &(index, center) in &lane.visible_centers {
                    if rect.contains(center) {
                        let entry = (channel, track.keys_for(channel)[index]);
                        if !group.contains(&entry) {
                            group.push(entry);
                        }
                    }
                }
            }
        }
        let clear = ui.add_enabled(!group.is_empty(), egui::Button::new("Clear selection"));
        widgets.clear_selection = Some(clear.rect);
        if clear.clicked() {
            clear_drafts = true;
        }
        if marquee.clear || escape_idle || clear.clicked() {
            group.clear();
        }
        if clear_drafts {
            for axis in TranslationAxis::ALL {
                ui.ctx().data_mut(|data| {
                    data.remove::<(f32, f32, Option<(f32, f32)>, bool)>(draft_id.with(axis))
                });
            }
        }
        for (i, active_lane) in lanes.iter().enumerate() {
            if let Some((index, target)) = active_lane.live {
                let owner = TranslationAxis::ALL[i];
                let original = track.keys_for(owner)[index].0;
                let delta = f64::from(target) - f64::from(original);
                let mut draft = track.clone();
                let blocked = !draft.move_selection(&indexed, delta);
                for &(axis, (time, _)) in &group {
                    let at = (f64::from(time) + delta) as f32;
                    crate::translation_track_lane::group_ghost(
                        ui,
                        view,
                        &lanes[axis.index()],
                        at,
                        blocked,
                    );
                }
            }
        }
        if let Some(index) = lanes
            .iter()
            .position(|lane| lane.selected.is_some() || lane.movement.is_some() || lane.collision)
        {
            axis = TranslationAxis::ALL[index];
        }
        ui.ctx().data_mut(|data| data.insert_temp(axis_id, axis));
        let draft_id = draft_id.with(axis);
        let base = match axis {
            TranslationAxis::X => base.x,
            TranslationAxis::Y => base.y,
            TranslationAxis::Z => base.z,
        };
        let channel = axis.label();
        let (mut draft_time, mut draft_x, mut selected, mut error) = ui
            .ctx()
            .data(|d| d.get_temp::<(f32, f32, Option<(f32, f32)>, bool)>(draft_id))
            .unwrap_or((0.0, base, None, false));
        // A row identity is its authored (time, value), not its prior index.
        let mut index =
            selected.and_then(|key| track.keys_for(axis).iter().position(|k| *k == key));
        if index.is_none() {
            selected = None;
        }
        let lane = &lanes[axis.index()];
        widgets.lane_scale = lane.scale;
        widgets.markers = lane.markers.clone();
        widgets.lane_markers = std::array::from_fn(|i| std::mem::take(&mut lanes[i].markers));
        let lane = &lanes[axis.index()];
        if let Some(i) = lane.selected {
            index = Some(i);
            let key = track.keys_for(axis)[i];
            let entry = (axis, key);
            if lane.additive {
                if let Some(i) = group.iter().position(|item| *item == entry) {
                    group.remove(i);
                } else {
                    group.push(entry);
                }
            } else if !lane.drag_started || !group.contains(&entry) {
                group = vec![entry];
            }
            selected = Some(key);
            (draft_time, draft_x) = key;
            error = false;
        }
        if lane.collision {
            error = true;
        }
        if let Some((i, target)) = lane.movement {
            let key = track.keys_for(axis)[i];
            let mut next = track.clone();
            let grouped = group.len() > 1 && group.contains(&(axis, key));
            let offset = f64::from(target) - f64::from(key.0);
            let valid = if grouped {
                let picked: Vec<_> = group
                    .iter()
                    .filter_map(|&key| index_of(&track, key))
                    .collect();
                next.move_selection(&picked, offset)
            } else {
                next.set_axis_key(axis, Some(i), target, key.1)
            };
            error = !valid;
            if valid {
                let label = if grouped {
                    "Move selected keys".into()
                } else {
                    format!("Move {channel} key")
                };
                commit(world, entity, undo, Some(&track), next.clone(), &label);
                track = next;
                if grouped {
                    for (_, moved) in &mut group {
                        moved.0 = (f64::from(moved.0) + offset) as f32;
                    }
                } else {
                    group = vec![(axis, (target, key.1))];
                }
                selected = Some((target, key.1));
                index = track
                    .keys_for(axis)
                    .iter()
                    .position(|item| *item == (target, key.1));
                (draft_time, draft_x) = (target, key.1);
            }
        }
        // A selected atom must still match its authored key and have a
        // visible marker center, not just a stored index or an old selection.
        let selection_span = if preview {
            let mut times = group.iter().filter_map(|&(axis, key)| {
                let keys = track.keys_for(axis);
                let index = keys.partition_point(|candidate| candidate.0 < key.0);
                if keys.get(index) != Some(&key) || !view.contains(key.0) {
                    return None;
                }
                lanes[axis.index()]
                    .visible_centers
                    .binary_search_by_key(&index, |&(i, _)| i)
                    .is_ok()
                    .then_some(key.0)
            });
            times.next().and_then(|first| {
                let (lo, hi) = times.fold((first, first), |(lo, hi), t| (lo.min(t), hi.max(t)));
                (lo < hi).then_some((lo, hi))
            })
        } else {
            None
        };
        widgets.range_selection_span = selection_span;
        let buffer_id = egui::Id::new("redox-editor-translation-key-clipboard");
        let paste_error_id = group_id.with("paste-error");
        let mut buffer = ui
            .ctx()
            .data(|data| data.get_temp::<TranslationKeyClipboard>(buffer_id));
        let mut paste_error = ui
            .ctx()
            .data(|data| data.get_temp::<TranslationPasteError>(paste_error_id));
        ui.horizontal_wrapped(|ui| {
            let copy = ui.add_enabled(!group.is_empty(), egui::Button::new("Copy keys"));
            widgets.copy_keys = Some(copy.rect);
            if copy.clicked()
                && let Some(copied) = TranslationKeyClipboard::from_selection(&group)
            {
                ui.ctx()
                    .data_mut(|data| data.insert_temp(buffer_id, copied.clone()));
                buffer = Some(copied);
                paste_error = None;
            }
            let can_remove = editable && !stale_group && !group.is_empty();
            widgets.can_remove_selected = can_remove;
            let cut = ui.add_enabled(can_remove, egui::Button::new("Cut keys"));
            let delete = ui.add_enabled(can_remove, egui::Button::new("Delete selected keys"));
            widgets.cut_keys = Some(cut.rect);
            widgets.delete_selected = Some(delete.rect);
            if cut.clicked() || delete.clicked() {
                let mut next = track.clone();
                let mut captured = None;
                let removed = if cut.clicked() {
                    captured = next.cut_keys(&group);
                    captured.is_some()
                } else {
                    next.delete_keys(&group)
                };
                if removed {
                    let label = if cut.clicked() {
                        "Cut translation keys"
                    } else {
                        "Delete translation keys"
                    };
                    commit(world, entity, undo, Some(&track), next.clone(), label);
                    track = next;
                    // Undo/Redo restores authored keys, not editor-session
                    // clipboard contents. Delete never touches that cache.
                    if let Some(keys) = captured {
                        ui.ctx()
                            .data_mut(|data| data.insert_temp(buffer_id, keys.clone()));
                        buffer = Some(keys);
                    }
                    group.clear();
                    selected = None;
                    index = None;
                    paste_error = None;
                    error = false;
                } else {
                    error = true;
                }
            }
            let paste = ui.add_enabled(
                editable && preview && buffer.is_some(),
                egui::Button::new("Paste at cursor"),
            );
            widgets.paste_keys = Some(paste.rect);
            if paste.clicked()
                && let Some(copied) = buffer.as_ref()
            {
                let mut next = track.clone();
                match copied.paste_at(&mut next, time) {
                    Ok(pasted) => {
                        commit(
                            world,
                            entity,
                            undo,
                            Some(&track),
                            next.clone(),
                            "Paste translation keys",
                        );
                        track = next;
                        group = pasted;
                        selected = group
                            .iter()
                            .find(|&&(channel, _)| channel == axis)
                            .map(|&(_, key)| key);
                        index = selected
                            .and_then(|key| track.keys_for(axis).iter().position(|k| *k == key));
                        if let Some(key) = selected {
                            (draft_time, draft_x) = key;
                        }
                        paste_error = None;
                    }
                    Err(reason) => paste_error = Some(reason),
                }
            }
            paste.on_disabled_hover_text(
                "Enable viewport preview to show the paste cursor; copy keys first.",
            );
            let range = ui
                .add_enabled(
                    selection_span.is_some(),
                    egui::Button::new("Set range from selection"),
                )
                .on_disabled_hover_text(
                    "Enable Preview and select visible XYZ keys at two distinct times.",
                );
            widgets.range_from_selection = Some(range.rect);
            if range.clicked()
                && let Some((start, end)) = selection_span
                && let Some(clock) = world.get_component_mut::<TranslationXPreview>(entity)
                && clock.set_range(start, end)
            {
                clock.scrub(clock.time);
                widgets.preview_range = Some(clock.playback_range());
            }
            widgets.clipboard_count = buffer.as_ref().map_or(0, TranslationKeyClipboard::len);
            if widgets.clipboard_count > 0 {
                ui.label(format!("{} copied", widgets.clipboard_count));
            }
        });
        widgets.paste_error = paste_error;
        if let Some(reason) = paste_error {
            ui.label(match reason {
                TranslationPasteError::OutsideClip => {
                    "Paste rejected: at least one key would fall outside the clip."
                }
                TranslationPasteError::Occupied => {
                    "Paste rejected: at least one destination already has a key."
                }
            });
        }
        ui.ctx().data_mut(|data| {
            if let Some(reason) = paste_error {
                data.insert_temp(paste_error_id, reason);
            } else {
                data.remove::<TranslationPasteError>(paste_error_id);
            }
        });
        widgets.selected_key_count = group.len();
        widgets.selected_atoms = group
            .iter()
            .map(|&(axis, (time, _))| (axis, time))
            .collect();
        if group.len() > 1 {
            ui.label(format!("{} keys selected", group.len()));
        }
        ui.ctx().data_mut(|data| data.insert_temp(group_id, group));
        ui.add_enabled_ui(editable, |ui| {
            ui.push_id(axis, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("x-key-list")
                    .max_height(136.0)
                    .show(ui, |ui| {
                        for (i, &(t, x)) in track.keys_for(axis).iter().enumerate() {
                            let row = ui.selectable_label(
                                index == Some(i),
                                format!("{t:.3} s   {channel} {x:.3}"),
                            );
                            widgets.rows.push(row.rect);
                            if row.clicked() {
                                selected = Some((t, x));
                                index = Some(i);
                                draft_time = t;
                                draft_x = x;
                                error = false;
                            }
                        }
                    });
                let new_key = ui.button("New key at cursor");
                widgets.new_key = Some(new_key.rect);
                if new_key.clicked() {
                    (draft_time, draft_x, selected, error) = (
                        time,
                        track.sample_axis(axis, time).unwrap_or(base),
                        None,
                        false,
                    );
                    index = None;
                }
                ui.horizontal(|ui| {
                    ui.label("Seconds");
                    widgets.time = Some(
                        ui.add(
                            egui::DragValue::new(&mut draft_time)
                                .speed(0.01)
                                .range(0.0..=3600.0),
                        )
                        .rect,
                    );
                    ui.label(channel);
                    widgets.x = Some(ui.add(egui::DragValue::new(&mut draft_x).speed(0.05)).rect);
                });
                ui.horizontal(|ui| {
                    let apply = ui.button(if index.is_some() {
                        "Apply key edit"
                    } else {
                        "Insert key"
                    });
                    widgets.apply = Some(apply.rect);
                    let delete = index.map(|_| ui.button("Delete key"));
                    widgets.delete = delete.as_ref().map(|response| response.rect);
                    if apply.clicked() {
                        let mut next = track.clone();
                        error = !next.set_axis_key(axis, index, draft_time, draft_x);
                        if !error {
                            commit(
                                world,
                                entity,
                                undo,
                                Some(&track),
                                next,
                                &format!(
                                    "{} {channel} key",
                                    if index.is_some() { "Edit" } else { "Insert" }
                                ),
                            );
                            selected = Some((draft_time, draft_x));
                        }
                    } else if let Some(i) = index
                        && delete.is_some_and(|response| response.clicked())
                    {
                        let mut next = track.clone();
                        next.remove_axis_key(axis, i);
                        commit(
                            world,
                            entity,
                            undo,
                            Some(&track),
                            next,
                            &format!("Delete {channel} key"),
                        );
                        selected = None;
                        error = false;
                    }
                });
                if error {
                    ui.label(
                        "Keys unchanged: choose vacant times inside the clip and a finite value.",
                    );
                }
            })
        });
        ui.ctx()
            .data_mut(|d| d.insert_temp(draft_id, (draft_time, draft_x, selected, error)));
    });
    widgets
}
