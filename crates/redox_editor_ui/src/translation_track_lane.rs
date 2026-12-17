use egui::{Color32, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, pos2, vec2};

type Key = (f32, f32);

#[derive(Clone, Copy, Default)]
pub(super) struct TimelineZoom {
    level: u8,
    start: f32,
}

impl TimelineZoom {
    pub fn level(self) -> u8 {
        self.level
    }

    pub fn change(&mut self, duration: f32, delta: i32, anchor: f32) {
        self.level = (i32::from(self.level) + delta).clamp(0, 3) as u8;
        self.pan(duration, anchor - self.span(duration) * 0.5);
    }

    pub fn span(self, duration: f32) -> f32 {
        duration / f32::from(1u8 << self.level)
    }

    pub fn pan(&mut self, duration: f32, start: f32) {
        self.start = start.clamp(0.0, duration - self.span(duration));
    }

    /// Keep a jumped-to key visible without changing zoom or an already-visible window.
    pub fn reveal(&mut self, duration: f32, time: f32) {
        if !self.range(duration, None).contains(time) {
            self.pan(duration, time - self.span(duration) * 0.5);
        }
    }

    pub fn range(self, duration: f32, grid: Option<f64>) -> TimeView {
        let span = self.span(duration);
        let start = self.start.min(duration - span);
        TimeView {
            start,
            end: start + span,
            grid,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct TimeView {
    pub start: f32,
    pub end: f32,
    pub grid: Option<f64>,
}

impl TimeView {
    pub(super) fn contains(self, time: f32) -> bool {
        (self.start..=self.end).contains(&time)
    }

    fn px(self, lane: Rect, time: f32) -> f32 {
        egui::lerp(
            lane.x_range(),
            ((time - self.start) / (self.end - self.start)).clamp(0.0, 1.0),
        )
    }

    fn time(self, lane: Rect, x: f32) -> f32 {
        egui::lerp(
            self.start..=self.end,
            ((x - lane.left()) / lane.width()).clamp(0.0, 1.0),
        )
    }

    fn quantize(self, time: f32) -> f32 {
        let step = self.grid.unwrap_or(0.001);
        let mut first = (f64::from(self.start) / step).floor();
        let mut last = (f64::from(self.end) / step).ceil();
        // Compare canonically rounded f32 timestamps to the f32 clip bounds.
        // Multiplying by an f32 .001 shifts even exact legacy keys such as .75.
        if ((first * step) as f32) < self.start {
            first += 1.0;
        }
        if ((last * step) as f32) > self.end {
            last -= 1.0;
        }
        if first <= last {
            ((f64::from(time) / step).round().clamp(first, last) * step) as f32
        } else {
            // A narrow visible window may not contain any configured grid
            // line. Do not silently jump to a hidden/out-of-clip timestamp.
            time.clamp(self.start, self.end)
        }
    }

    fn ticks(self, lane: Rect) -> Vec<f32> {
        let Some(step) = self.grid else {
            return (0..=4)
                .map(|i| egui::lerp(self.start..=self.end, i as f32 * 0.25))
                .collect();
        };
        // At long durations draw only supported visual density; dragging
        // still snaps to every grid line, not just the visible major ticks.
        let stride =
            (f64::from(self.end - self.start) / step / f64::from((lane.width() / 32.0).max(1.0)))
                .ceil()
                .max(1.0);
        let major = step * stride;
        let first = (f64::from(self.start) / major).floor() as u32;
        let last = (f64::from(self.end) / major).ceil() as u32;
        (first..=last)
            .map(|tick| (f64::from(tick) * major) as f32)
            .filter(|&time| self.contains(time))
            .take(512)
            .collect()
    }
}

#[derive(Clone, Copy)]
struct Drag {
    key: Key,
    pointer_offset: f32,
}

#[derive(Default)]
pub(super) struct Lane {
    pub scale: Option<(f32, f32)>,
    pub markers: Vec<Rect>,
    pub selected: Option<usize>,
    pub movement: Option<(usize, f32)>,
    pub collision: bool,
    pub cancelled: bool,
    pub visible_centers: Vec<(usize, Pos2)>,
    pub additive: bool,
    pub drag_started: bool,
    pub live: Option<(usize, f32)>,
    pub area: Option<Rect>,
}

pub(super) fn group_ghost(ui: &Ui, view: TimeView, lane: &Lane, time: f32, blocked: bool) {
    if !view.contains(time) {
        return;
    }
    if let Some(area) = lane.area {
        let color = if blocked {
            ui.visuals().error_fg_color
        } else {
            ui.visuals().selection.bg_fill
        };
        diamond(ui, pos2(view.px(area, time), area.center().y), 6.0, color);
    }
}

fn diamond(ui: &Ui, center: Pos2, radius: f32, fill: Color32) {
    ui.painter().add(Shape::convex_polygon(
        vec![
            center - vec2(radius, 0.0),
            center - vec2(0.0, radius),
            center + vec2(radius, 0.0),
            center + vec2(0.0, radius),
        ],
        fill,
        Stroke::new(1.0, ui.visuals().widgets.noninteractive.fg_stroke.color),
    ));
}

fn scale(rect: Rect) -> Rect {
    let width = rect.width();
    Rect::from_min_max(
        pos2(rect.left() + 26.0_f32.min(width * 0.25), rect.top()),
        pos2(rect.right() - 7.0_f32.min(width * 0.10), rect.bottom()),
    )
}

pub(super) fn ruler(
    ui: &mut Ui,
    view: TimeView,
    scrub_enabled: bool,
    playback_range: Option<(f32, f32)>,
) -> (Rect, Option<f32>) {
    let (outer, _) =
        ui.allocate_exact_size(vec2(ui.available_width().max(1.0), 22.0), Sense::hover());
    let lane = scale(outer);
    let response = ui.interact(
        lane,
        ui.id().with("timeline-ruler"),
        if scrub_enabled {
            Sense::click_and_drag()
        } else {
            Sense::hover()
        },
    );
    if let Some((start, end)) = playback_range {
        let start = start.max(view.start);
        let end = end.min(view.end);
        if start < end {
            let band = Rect::from_min_max(
                pos2(view.px(lane, start), outer.bottom() - 6.0),
                pos2(view.px(lane, end), outer.bottom()),
            );
            ui.painter()
                .rect_filled(band, 1.0, ui.visuals().selection.bg_fill);
        }
    }
    let muted = ui.visuals().weak_text_color();
    for time in view.ticks(lane) {
        let x = view.px(lane, time);
        ui.painter().line_segment(
            [pos2(x, outer.bottom() - 5.0), pos2(x, outer.bottom())],
            Stroke::new(1.0, muted),
        );
    }
    for (time, align) in [
        (view.start, egui::Align2::LEFT_TOP),
        (view.end, egui::Align2::RIGHT_TOP),
    ] {
        ui.painter().text(
            pos2(view.px(lane, time), outer.top()),
            align,
            format!("{time:.3} s"),
            egui::FontId::proportional(11.0),
            muted,
        );
    }
    let seek = if scrub_enabled
        && (response.clicked_by(egui::PointerButton::Primary)
            || response.dragged_by(egui::PointerButton::Primary)
            || response.drag_stopped_by(egui::PointerButton::Primary))
    {
        local_pointer_x(&response).map(|x| view.quantize(view.time(lane, x)))
    } else {
        None
    };
    (lane, seek)
}

fn local_pointer_x(response: &Response) -> Option<f32> {
    let transform = response.ctx.layer_transform_from_global(response.layer_id);
    response
        .ctx
        .input(|input| input.pointer.latest_pos())
        .map(|pos| transform.map_or(pos, |tr| tr * pos).x)
}

#[derive(Clone, Copy)]
struct Marquee {
    origin: Pos2,
    additive: bool,
}

#[derive(Default)]
pub(super) struct BoxSelection {
    pub selected: Option<(Rect, bool)>,
    pub clear: bool,
    pub cancelled: bool,
}

/// Called after drawing the keys, but the background response is registered
/// first so diamonds keep their own click/drag and never begin a marquee.
pub(super) fn box_selection(ui: &Ui, background: &Response, bounds: Rect) -> BoxSelection {
    let area = bounds.intersect(ui.clip_rect());
    let id = background.id.with("marquee-session");
    let mut session = ui.ctx().data(|data| data.get_temp::<Marquee>(id));
    let mut action = BoxSelection::default();
    let escape = ui.input(|input| input.key_pressed(egui::Key::Escape));
    let usable = area.is_positive() && background.enabled();
    if escape || !usable {
        action.cancelled = session.take().is_some();
    }
    let pointer = || {
        let transform = background
            .ctx
            .layer_transform_from_global(background.layer_id);
        background
            .ctx
            .input(|input| input.pointer.latest_pos())
            .map(|pos| transform.map_or(pos, |tr| tr * pos))
    };
    if usable
        && !escape
        && background.drag_started_by(egui::PointerButton::Primary)
        && let (Some(pos), Some(delta)) = (pointer(), background.total_drag_delta())
    {
        session = Some(Marquee {
            origin: (pos - delta).clamp(area.min, area.max),
            additive: ui.input(|input| input.modifiers.shift),
        });
    }
    if let Some(active) = session {
        if let Some(pos) = pointer() {
            let rect = Rect::from_two_pos(active.origin, pos.clamp(area.min, area.max));
            if background.drag_stopped_by(egui::PointerButton::Primary) {
                action.selected = Some((rect, active.additive));
                session = None;
            } else if background.dragged_by(egui::PointerButton::Primary) {
                let color = ui.visuals().selection.stroke.color;
                ui.painter()
                    .rect_filled(rect, 0.0, color.gamma_multiply(0.20));
                ui.painter().rect_stroke(
                    rect,
                    0.0,
                    Stroke::new(1.0, color),
                    egui::StrokeKind::Inside,
                );
                ui.ctx().request_repaint();
            } else {
                session = None;
            }
        } else {
            session = None;
        }
    }
    if usable
        && !escape
        && background.clicked_by(egui::PointerButton::Primary)
        && !ui.input(|input| input.modifiers.shift)
    {
        action.clear = true;
    }
    ui.ctx().data_mut(|data| match session {
        Some(session) => {
            data.insert_temp(id, session);
        }
        None => data.remove::<Marquee>(id),
    });
    action
}

pub(super) fn show(
    ui: &mut Ui,
    outer: Rect,
    keys: &[Key],
    neighbors: &[f32],
    view: TimeView,
    cursor: Option<f32>,
    selected: Option<usize>,
    group: &[usize],
    group_size: usize,
    stale_group: bool,
    channel: &str,
) -> Lane {
    let lane = scale(outer);
    let px = |time| view.px(lane, time);
    let y = outer.center().y;
    let painter = ui.painter();
    painter.rect_filled(outer, 4.0, ui.visuals().faint_bg_color);
    let muted = ui.visuals().weak_text_color();
    painter.text(
        pos2(outer.left() + 4.0, y),
        egui::Align2::LEFT_CENTER,
        channel,
        egui::FontId::proportional(12.0),
        ui.visuals().text_color(),
    );
    painter.line_segment(
        [pos2(lane.left(), y), pos2(lane.right(), y)],
        Stroke::new(1.0, muted),
    );
    for time in view.ticks(lane) {
        let x = px(time);
        painter.line_segment(
            [pos2(x, y - 3.0), pos2(x, y + 3.0)],
            Stroke::new(1.0, muted),
        );
    }
    if let Some(time) = cursor.filter(|&time| view.contains(time)) {
        let x = px(time);
        painter.line_segment(
            [pos2(x, y - 10.0), pos2(x, y + 11.0)],
            Stroke::new(1.0, ui.visuals().selection.stroke.color),
        );
    }

    let state_id = ui.id().with("x-key-drag");
    let mut drag = ui.ctx().data(|data| data.get_temp::<Drag>(state_id));
    let escape = stale_group || ui.input(|input| input.key_pressed(egui::Key::Escape));
    let cancelled = if escape || !ui.is_enabled() {
        drag.take().is_some()
    } else {
        false
    };

    let mut result = Lane {
        scale: Some((lane.left(), lane.right())),
        area: Some(lane),
        cancelled,
        ..Default::default()
    };
    let mut consumed_drag = false;
    for (i, &key) in keys.iter().enumerate() {
        if !view.contains(key.0) {
            continue;
        }
        let center = pos2(px(key.0), y);
        let hit = Rect::from_center_size(center, vec2(13.0, 18.0)).intersect(outer);
        result.markers.push(hit);
        if ui.clip_rect().contains(center) {
            result.visible_centers.push((i, center));
        }
        let response = ui.interact(
            hit,
            state_id.with((key.0.to_bits(), key.1.to_bits())),
            Sense::click_and_drag(),
        );
        if response.clicked_by(egui::PointerButton::Primary) {
            result.selected = Some(i);
            result.additive = ui.input(|input| input.modifiers.shift);
        }
        if !escape
            && response.drag_started_by(egui::PointerButton::Primary)
            && let (Some(x), Some(delta)) =
                (local_pointer_x(&response), response.total_drag_delta())
        {
            drag = Some(Drag {
                key,
                pointer_offset: x - delta.x - center.x,
            });
            result.selected = Some(i);
            result.drag_started = true;
        }
        let grouped = group_size > 1 && group.contains(&i);
        let dragging_this = drag.is_some_and(|drag| drag.key == key);
        let color =
            if selected == Some(i) || group.contains(&i) || dragging_this || response.hovered() {
                ui.visuals().selection.bg_fill
            } else {
                ui.visuals().widgets.inactive.fg_stroke.color
            };
        diamond(
            ui,
            center,
            5.0,
            if dragging_this {
                color.gamma_multiply(0.45)
            } else {
                color
            },
        );
        if let Some(session) = drag.filter(|_| dragging_this)
            && (response.dragged_by(egui::PointerButton::Primary)
                || response.drag_stopped_by(egui::PointerButton::Primary))
            && let Some(x) = local_pointer_x(&response)
        {
            consumed_drag = true;
            let position = (x - session.pointer_offset).clamp(lane.left(), lane.right());
            let grid = view.quantize(view.time(lane, position));
            // Nearby keys in other lanes are exact alignment anchors (not
            // merges); an occupied time in this lane still wins as a rejection.
            let target = neighbors
                .iter()
                .copied()
                .filter(|other| view.contains(*other))
                .filter_map(|other| {
                    let distance = (px(other) - position).abs();
                    (distance <= 5.0).then_some((other, distance))
                })
                .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.total_cmp(&b.0)))
                .map_or(grid, |(time, _)| time);
            // Reject a drop on another visible marker, even when its exact
            // numeric timestamp is between grid points. No destructive merge.
            let occupied = keys.iter().enumerate().any(|(j, other)| {
                i != j
                    && (!grouped || !group.contains(&j))
                    && (other.0 == target
                        || (view.contains(other.0) && (px(other.0) - position).abs() <= 5.0))
            });
            if response.drag_stopped_by(egui::PointerButton::Primary) {
                if occupied {
                    result.collision = true;
                } else if (position - center.x).abs() >= 0.5 {
                    result.movement = Some((i, target));
                }
                drag = None;
            } else if grouped && !occupied {
                result.live = Some((i, target));
                ui.ctx().request_repaint();
            } else {
                diamond(
                    ui,
                    pos2(px(target), y),
                    6.0,
                    if occupied {
                        ui.visuals().error_fg_color
                    } else {
                        color
                    },
                );
                ui.ctx().request_repaint();
            }
        }
        response.on_hover_text(format!(
            "{:.3} s · {channel} {:.3}\nDrag to move this key",
            key.0, key.1
        ));
    }
    // A vanished key, cancelled gesture or released pointer must not leave
    // pending edits for a future frame or reopened scene.
    ui.ctx().data_mut(|data| {
        if let Some(drag) = drag.filter(|_| consumed_drag) {
            data.insert_temp(state_id, drag);
        } else {
            data.remove::<Drag>(state_id);
        }
    });
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quantization_is_zoom_independent_and_never_escapes_the_visible_clip() {
        let mut zoom = TimelineZoom::default();
        let lane = Rect::from_min_size(pos2(0.0, 0.0), vec2(320.0, 24.0));
        let full = zoom.range(1.25, Some(0.25));
        zoom.change(1.25, 1, 0.5);
        let half = zoom.range(1.25, Some(0.25));
        assert_ne!(full.px(lane, 0.68), half.px(lane, 0.68));
        for view in [full, half] {
            let time = view.time(lane, view.px(lane, 0.68));
            assert_eq!(view.quantize(time), 0.75);
        }
        let no_grid_line = TimeView {
            start: 0.53,
            end: 0.61,
            grid: Some(0.25),
        };
        assert_eq!(no_grid_line.quantize(0.58), 0.58);
        assert_eq!(
            TimeView {
                start: 0.0,
                end: 1.0,
                grid: None
            }
            .quantize(0.75001),
            0.75
        );
        assert_eq!(
            TimeView {
                start: 0.0,
                end: 0.9,
                grid: Some(0.1)
            }
            .quantize(0.89),
            0.9
        );
        zoom.pan(1.25, 5.0);
        assert_eq!(zoom.range(1.25, None).end, 1.25);
        assert!(
            TimeView {
                start: 0.0,
                end: 3600.0,
                grid: Some(0.10)
            }
            .ticks(lane)
            .len()
                < 30
        );
    }
}
