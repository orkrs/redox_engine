//! Session-local animation audition state. This is intentionally not reflected
//! or serialized: the scene stores the clip and explicitly authored scrub pose.
use crate::markers::SceneAnimationPreview;

/// Per-instance preview transport controls and live playhead.
#[derive(Clone, Debug)]
pub struct SkinPreviewTransport {
    anchor: SceneAnimationPreview,
    pub time: f32,
    pub playing: bool,
    pub looping: bool,
}

impl SkinPreviewTransport {
    pub fn new(saved: &SceneAnimationPreview) -> Self {
        Self {
            anchor: saved.clone(),
            time: saved.time,
            playing: false,
            looping: false,
        }
    }

    /// An authored change or Undo/Redo invalidates the old live playhead.
    pub fn synchronize(&mut self, saved: &SceneAnimationPreview) {
        if self.anchor != *saved {
            self.anchor = saved.clone();
            self.time = saved.time;
            self.playing = false;
        }
    }

    /// Rendering never observes a preview based on a superseded authored state.
    pub fn sampled_time(&self, saved: &SceneAnimationPreview) -> f32 {
        if self.anchor == *saved {
            self.time
        } else {
            saved.time
        }
    }

    /// Reconcile session state with a valid clip's current duration. Do not
    /// overwrite the saved scene anchor or wrap a stale cursor into a new loop.
    pub fn reconcile_duration(&mut self, duration: f32) {
        if duration.is_finite() && duration >= 0.0 && self.time > duration {
            self.time = duration;
            self.playing = false;
        }
    }

    pub fn toggle(&mut self, duration: f32) {
        toggle_clock(&mut self.time, &mut self.playing, duration);
    }

    pub fn advance(&mut self, saved: &SceneAnimationPreview, duration: f32, delta: f32) {
        self.synchronize(saved);
        advance_clock(
            &mut self.time,
            &mut self.playing,
            self.looping,
            duration,
            delta,
        );
    }
}

// Authored properties have independent manual cursors. Opt-in links borrow
// absolute seconds, never normalize by either track length or save the source.
pub(crate) fn authored_property_time(
    manual_time: f32,
    follow_translation: bool,
    duration: f32,
    translation_time: Option<f32>,
) -> f32 {
    let source = if follow_translation {
        translation_time.filter(|time| time.is_finite())
    } else {
        None
    };
    source.unwrap_or(manual_time).clamp(0.0, duration)
}

pub(crate) fn toggle_clock(time: &mut f32, playing: &mut bool, duration: f32) {
    if *playing {
        *playing = false;
    } else if duration.is_finite() && duration > 0.0 {
        if *time >= duration {
            *time = 0.0;
        }
        *playing = true;
    }
}

pub(crate) fn advance_clock(
    time: &mut f32,
    playing: &mut bool,
    looping: bool,
    duration: f32,
    delta: f32,
) {
    if !*playing {
        return;
    }
    if !duration.is_finite() || duration <= 0.0 {
        *playing = false;
        return;
    }
    if !delta.is_finite() || delta <= 0.0 {
        return;
    }
    let next = f64::from(*time) + f64::from(delta);
    let end = f64::from(duration);
    if looping {
        *time = next.rem_euclid(end) as f32;
    } else if next >= end {
        *time = duration;
        *playing = false;
    } else {
        *time = next as f32;
    }
}
