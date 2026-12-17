//! Scene-local, nondestructive authoring of translation channels.
use redox_reflect::{Reflect, ReflectError, ReflectValue};

/// Independently keyed axes in the scene-local translation clip.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TranslationAxis {
    /// Horizontal axis.
    #[default]
    X,
    /// Vertical axis.
    Y,
    /// Depth axis.
    Z,
}

impl TranslationAxis {
    /// Stable lane order shared with the Inspector.
    pub const ALL: [Self; 3] = [Self::X, Self::Y, Self::Z];

    /// Zero-based index of this lane.
    pub fn index(self) -> usize {
        match self {
            Self::X => 0,
            Self::Y => 1,
            Self::Z => 2,
        }
    }

    /// Label used in the editor.
    pub fn label(self) -> &'static str {
        match self {
            Self::X => "X",
            Self::Y => "Y",
            Self::Z => "Z",
        }
    }
}

/// A stored translation key, identified by its axis and authored (time, value).
pub type TranslationKey = (TranslationAxis, (f32, f32));

/// Editor session clipboard. Offsets are relative to the earliest copied key.
#[derive(Clone, Debug)]
pub struct TranslationKeyClipboard(Vec<(TranslationAxis, f64, f32)>);

/// Why a clipboard insertion could not be applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TranslationPasteError {
    /// At least one key would be outside the authored clip.
    OutsideClip,
    /// At least one destination is already occupied on its own axis.
    Occupied,
}

fn same_timestamp(a: f32, b: f32) -> bool {
    a == b || a.to_bits().abs_diff(b.to_bits()) <= 1
}

impl TranslationKeyClipboard {
    /// Capture selected values and axes without referring back to their source entity.
    pub fn from_selection(selection: &[TranslationKey]) -> Option<Self> {
        if selection.iter().any(|&(_, (time, value))| {
            !time.is_finite() || !(0.0..=3600.0).contains(&time) || !value.is_finite()
        }) {
            return None;
        }
        let first = selection
            .iter()
            .map(|&(_, (time, _))| time)
            .min_by(f32::total_cmp)?;
        let mut keys: Vec<_> = selection
            .iter()
            .map(|&(axis, (time, value))| (axis, f64::from(time) - f64::from(first), value))
            .collect();
        keys.sort_by(|a, b| a.0.index().cmp(&b.0.index()).then(a.1.total_cmp(&b.1)));
        Some(Self(keys))
    }

    /// The number of copied keys.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the clipboard has no keys.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Insert all keys with their original axes and intervals, or change nothing.
    /// No implicit grid rounding, overwrite, clip extension or retargeting happens here.
    pub fn paste_at(
        &self,
        clip: &mut TranslationXTrack,
        cursor: f32,
    ) -> Result<Vec<TranslationKey>, TranslationPasteError> {
        if !cursor.is_finite() || !(0.0..=clip.duration()).contains(&cursor) {
            return Err(TranslationPasteError::OutsideClip);
        }
        let mut next = clip.clone();
        let mut pasted = Vec::with_capacity(self.len());
        for &(axis, offset, value) in &self.0 {
            let time = (f64::from(cursor) + offset) as f32;
            if !time.is_finite() || time > clip.duration() {
                return Err(TranslationPasteError::OutsideClip);
            }
            if next
                .keys_for(axis)
                .iter()
                .any(|existing| same_timestamp(existing.0, time))
                || !next.set_axis_key(axis, None, time, value)
            {
                return Err(TranslationPasteError::Occupied);
            }
            pasted.push((axis, (time, value)));
        }
        *clip = next;
        Ok(pasted)
    }
}

/// How one authored translation axis samples between its keys.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TranslationInterpolation {
    /// Blend linearly to the next key (legacy behavior).
    #[default]
    Linear,
    /// Hold the previous value until the next key, inclusive at its exact time.
    Step,
}

const INTERPOLATION_FIELDS: [&str; 3] = ["x_interpolation", "y_interpolation", "z_interpolation"];

/// Authored translation clip attached to its target entity (stable GUID).
/// The historical component name and X fields remain stable on disk.
#[derive(Clone, Debug, PartialEq)]
pub struct TranslationXTrack {
    duration: f32,
    keys: Vec<(f32, f32)>,
    y_keys: Vec<(f32, f32)>,
    z_keys: Vec<(f32, f32)>,
    interpolation: [TranslationInterpolation; 3],
}

impl Default for TranslationXTrack {
    fn default() -> Self {
        Self {
            duration: 1.0,
            keys: Vec::new(),
            y_keys: Vec::new(),
            z_keys: Vec::new(),
            interpolation: [TranslationInterpolation::Linear; 3],
        }
    }
}

/// Positive playback speed for the scene-local editor preview.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TranslationPreviewSpeed {
    /// Half a second of animation per second elapsed.
    Half,
    /// Real-time playback.
    #[default]
    Normal,
    /// Two seconds of animation per second elapsed.
    Double,
}

impl TranslationPreviewSpeed {
    fn factor(self) -> f64 {
        match self {
            Self::Half => 0.5,
            Self::Normal => 1.0,
            Self::Double => 2.0,
        }
    }
}

/// Session-local audition; never registered for scene serialization.
#[derive(Clone, Copy, Debug)]
pub struct TranslationXPreview {
    duration: f32,
    bounds: (f32, f32),
    /// Position of the preview playhead.
    pub time: f32,
    /// Whether the editor is advancing this playhead.
    pub playing: bool,
    /// Whether playback wraps at the current audition boundaries.
    pub looping: bool,
    /// Play backward, sampling the same authored pose at any given time.
    pub reverse: bool,
    /// Session-local multiplier; changing it affects only subsequent ticks.
    pub speed: TranslationPreviewSpeed,
}

impl TranslationXPreview {
    /// Start paused at the beginning of a track.
    pub fn new(duration: f32) -> Self {
        Self {
            duration,
            bounds: (0.0, duration),
            time: 0.0,
            playing: false,
            looping: false,
            reverse: false,
            speed: TranslationPreviewSpeed::Normal,
        }
    }

    /// Pause, clamp, and reset the audition bounds if the authored length changes.
    pub fn synchronize(&mut self, duration: f32) {
        if self.duration != duration {
            self.duration = duration;
            self.bounds = (0.0, duration);
            self.time = self.time.min(duration);
            self.playing = false;
        }
    }

    /// Effective time even if a scene edit occurred since the last update.
    pub fn sampled_time(&self, duration: f32) -> f32 {
        self.time.min(duration)
    }

    /// Scrubbing pauses playback without editing the scene.
    pub fn scrub(&mut self, time: f32) {
        self.time = time.clamp(0.0, self.duration);
        self.playing = false;
    }

    /// Absolute audition bounds. Scrubbing can still inspect the entire clip.
    pub fn playback_range(&self) -> (f32, f32) {
        self.bounds
    }

    /// Set the audition start without touching the authored clip.
    pub fn set_in(&mut self, time: f32) -> bool {
        self.set_range(time, self.bounds.1)
    }

    /// Set the audition end without touching the authored clip.
    pub fn set_out(&mut self, time: f32) -> bool {
        self.set_range(self.bounds.0, time)
    }

    /// Restore the full audition extent without moving the playhead.
    pub fn reset_range(&mut self) {
        self.set_range(0.0, self.duration);
    }

    /// Atomically replace both audition bounds, preserving the playhead.
    /// Invalid bounds leave all transport state unchanged.
    pub fn set_range(&mut self, start: f32, end: f32) -> bool {
        if !self.duration.is_finite()
            || !start.is_finite()
            || !end.is_finite()
            || start < 0.0
            || start >= end
            || end > self.duration
        {
            return false;
        }
        if self.bounds != (start, end) {
            self.bounds = (start, end);
            self.playing = false;
        }
        true
    }

    /// Play or pause. Outside the audition section or at its terminal boundary,
    /// start from the near boundary for the chosen direction.
    pub fn toggle(&mut self) {
        if self.playing {
            self.playing = false;
            return;
        }
        if !self.duration.is_finite() || self.duration <= 0.0 {
            return;
        }
        let (start, end) = self.bounds;
        if self.reverse {
            if self.time <= start || self.time > end {
                self.time = end;
            }
        } else if self.time < start || self.time >= end {
            self.time = start;
        }
        self.playing = true;
    }

    /// Advance the transient playhead on a frame tick.
    pub fn advance(&mut self, duration: f32, delta: f32) {
        self.synchronize(duration);
        if !self.playing {
            return;
        }
        if !duration.is_finite() || duration <= 0.0 {
            self.playing = false;
            return;
        }
        if !delta.is_finite() || delta <= 0.0 {
            return;
        }
        let (start, end) = self.bounds;
        let (start64, end64) = (f64::from(start), f64::from(end));
        let length = end64 - start64;
        let direction = if self.reverse { -1.0 } else { 1.0 };
        let travel = self.speed.factor() * f64::from(delta);
        let next = f64::from(self.time) + direction * travel;
        if self.looping {
            let offset = f64::from(self.time) - start64;
            self.time =
                (start64 + (offset + direction * (travel % length)).rem_euclid(length)) as f32;
        } else if (self.reverse && next <= start64) || (!self.reverse && next >= end64) {
            self.time = if self.reverse { start } else { end };
            self.playing = false;
        } else {
            self.time = next as f32;
        }
    }
}

impl TranslationXTrack {
    /// Authored length in seconds, independent of the last key.
    pub fn duration(&self) -> f32 {
        self.duration
    }

    /// Set a finite positive length; never truncate or silently delete keys.
    pub fn set_duration(&mut self, duration: f32) -> bool {
        if !duration.is_finite()
            || !(0.001..=3600.0).contains(&duration)
            || TranslationAxis::ALL.into_iter().any(|axis| {
                self.keys_for(axis)
                    .last()
                    .is_some_and(|key| key.0 > duration)
            })
        {
            return false;
        }
        self.duration = duration;
        true
    }

    /// Immediately preceding and following distinct key times across all axes.
    /// Exact-time matches are skipped, regardless of how many axes use that
    /// timestamp. No neighbor means no navigation/wrap in that direction.
    pub fn key_neighbors(&self, time: f32) -> (Option<f32>, Option<f32>) {
        if !time.is_finite() {
            return (None, None);
        }
        let mut previous: Option<f32> = None;
        let mut next: Option<f32> = None;
        for axis in TranslationAxis::ALL {
            let keys = self.keys_for(axis);
            let before = keys.partition_point(|key| key.0 < time);
            if let Some(t) = before.checked_sub(1).map(|i| keys[i].0) {
                previous = Some(previous.map_or(t, |old| old.max(t)));
            }
            let after = keys.partition_point(|key| key.0 <= time);
            if let Some(&(t, _)) = keys.get(after) {
                next = Some(next.map_or(t, |old| old.min(t)));
            }
        }
        (previous, next)
    }

    /// Legacy accessor for the X channel.
    pub fn keys(&self) -> &[(f32, f32)] {
        self.keys_for(TranslationAxis::X)
    }

    /// The sorted (seconds, translation) keys for one axis.
    pub fn keys_for(&self, axis: TranslationAxis) -> &[(f32, f32)] {
        match axis {
            TranslationAxis::X => &self.keys,
            TranslationAxis::Y => &self.y_keys,
            TranslationAxis::Z => &self.z_keys,
        }
    }

    fn keys_mut(&mut self, axis: TranslationAxis) -> &mut Vec<(f32, f32)> {
        match axis {
            TranslationAxis::X => &mut self.keys,
            TranslationAxis::Y => &mut self.y_keys,
            TranslationAxis::Z => &mut self.z_keys,
        }
    }

    /// Legacy X-channel insertion/edit.
    pub fn set_key(&mut self, replace: Option<usize>, time: f32, x: f32) -> bool {
        self.set_axis_key(TranslationAxis::X, replace, time, x)
    }

    /// Insert or edit without overwriting another key on the same axis.
    pub fn set_axis_key(
        &mut self,
        axis: TranslationAxis,
        replace: Option<usize>,
        time: f32,
        value: f32,
    ) -> bool {
        if !time.is_finite() || !(0.0..=self.duration).contains(&time) || !value.is_finite() {
            return false;
        }
        let keys = self.keys_mut(axis);
        if replace.is_some_and(|i| i >= keys.len())
            || keys
                .iter()
                .enumerate()
                .any(|(i, key)| Some(i) != replace && key.0 == time)
        {
            return false;
        }
        if let Some(i) = replace {
            keys.remove(i);
        }
        let i = keys.partition_point(|key| key.0 < time);
        keys.insert(i, (time, value));
        true
    }

    /// Retime one selection as a transaction. The common offset is in seconds;
    /// each index refers to the original lane, before its keys are reordered.
    /// No change survives a collision, duplicate index or out-of-clip result.
    pub fn move_selection(&mut self, selection: &[(TranslationAxis, usize)], offset: f64) -> bool {
        if selection.is_empty() || !offset.is_finite() {
            return false;
        }
        let mut next = self.clone();
        let touched: std::collections::HashSet<_> = selection.iter().copied().collect();
        if touched.len() != selection.len() {
            return false;
        }
        for &(axis, index) in selection {
            let Some(key) = next.keys_mut(axis).get_mut(index) else {
                return false;
            };
            let time = (f64::from(key.0) + offset) as f32;
            if !time.is_finite() || !(0.0..=self.duration).contains(&time) {
                return false;
            }
            // Decimal f32 timestamps can differ by one representable step
            // after applying the anchor offset (.2 + [.5 - .3] versus .4).
            // Do not create a visually duplicate key around a stationary one.
            if time != key.0
                && self.keys_for(axis).iter().enumerate().any(|(i, other)| {
                    !touched.contains(&(axis, i)) && (same_timestamp(other.0, time))
                })
            {
                return false;
            }
            key.0 = time;
        }
        for axis in TranslationAxis::ALL {
            if !selection.iter().any(|&(lane, _)| lane == axis) {
                continue;
            }
            let keys = next.keys_mut(axis);
            keys.sort_by(|a, b| a.0.total_cmp(&b.0));
            if keys.windows(2).any(|pair| pair[0].0 == pair[1].0) {
                return false;
            }
        }
        *self = next;
        true
    }

    /// Remove exactly the selected keys, or none if the selection is empty,
    /// contains a duplicate, or any member no longer exists.
    pub fn delete_keys(&mut self, selection: &[TranslationKey]) -> bool {
        if selection.is_empty() {
            return false;
        }
        let mut indices: [Vec<usize>; 3] = std::array::from_fn(|_| Vec::new());
        for &(axis, key) in selection {
            let Some(index) = self
                .keys_for(axis)
                .iter()
                .position(|candidate| *candidate == key)
            else {
                return false;
            };
            let lane = &mut indices[axis.index()];
            if lane.contains(&index) {
                return false;
            }
            lane.push(index);
        }
        // Validate the entire selection before touching any lane; descending
        // indices keep each removal relative to the original snapshot.
        for axis in TranslationAxis::ALL {
            let lane = &mut indices[axis.index()];
            lane.sort_unstable_by(|a, b| b.cmp(a));
            let keys = self.keys_mut(axis);
            for &index in lane.iter() {
                keys.remove(index);
            }
        }
        true
    }

    /// Take a value/time snapshot, but return the replacement clipboard only
    /// after every selected key has been removed.
    pub fn cut_keys(&mut self, selection: &[TranslationKey]) -> Option<TranslationKeyClipboard> {
        let captured = TranslationKeyClipboard::from_selection(selection)?;
        self.delete_keys(selection).then_some(captured)
    }

    /// Removes the indexed key on one axis, if present.
    pub fn remove_axis_key(&mut self, axis: TranslationAxis, index: usize) {
        let keys = self.keys_mut(axis);
        if index < keys.len() {
            keys.remove(index);
        }
    }

    /// Legacy sample of the X channel.
    pub fn sample(&self, time: f32) -> Option<f32> {
        self.sample_axis(TranslationAxis::X, time)
    }

    /// Returns the interpolation policy of this axis.
    pub fn interpolation(&self, axis: TranslationAxis) -> TranslationInterpolation {
        self.interpolation[axis.index()]
    }

    /// Changes only the selected axis's sampling policy, not its keys.
    pub fn set_interpolation(&mut self, axis: TranslationAxis, mode: TranslationInterpolation) {
        self.interpolation[axis.index()] = mode;
    }

    /// Samples one axis, holding its endpoints. No keys means no override.
    pub fn sample_axis(&self, axis: TranslationAxis, time: f32) -> Option<f32> {
        if !time.is_finite() {
            return None;
        }
        let keys = self.keys_for(axis);
        let first = *keys.first()?;
        let i = keys.partition_point(|key| key.0 <= time);
        match i {
            0 => Some(first.1),
            n if n == keys.len() || self.interpolation(axis) == TranslationInterpolation::Step => {
                Some(keys[n - 1].1)
            }
            n => {
                let (t0, a) = keys[n - 1];
                let (t1, b) = keys[n];
                let w = f64::from(time - t0) / f64::from(t1 - t0);
                Some((f64::from(a) * (1.0 - w) + f64::from(b) * w) as f32)
            }
        }
    }
}

pub(crate) fn encode_keys(keys: &[(f32, f32)]) -> ReflectValue {
    ReflectValue::List(
        keys.iter()
            .map(|&(time, value)| {
                ReflectValue::List(vec![ReflectValue::f32(time), ReflectValue::f32(value)])
            })
            .collect(),
    )
}

pub(crate) fn decode_keys(value: &ReflectValue) -> Result<Vec<(f32, f32)>, ReflectError> {
    let invalid = || ReflectError::msg("Invalid translation clip keys");
    let ReflectValue::List(rows) = value else {
        return Err(invalid());
    };
    let mut keys: Vec<(f32, f32)> = Vec::with_capacity(rows.len());
    for row in rows {
        let ReflectValue::List(pair) = row else {
            return Err(invalid());
        };
        let [time, value] = pair.as_slice() else {
            return Err(invalid());
        };
        let time = time.as_f32().ok_or_else(invalid)?;
        let value = value.as_f32().ok_or_else(invalid)?;
        if keys.last().is_some_and(|key| key.0 >= time)
            || !time.is_finite()
            || !(0.0..=3600.0).contains(&time)
            || !value.is_finite()
        {
            return Err(invalid());
        }
        keys.push((time, value));
    }
    Ok(keys)
}

impl Reflect for TranslationXTrack {
    fn type_name() -> &'static str {
        "TranslationXTrack"
    }
    fn to_value(&self) -> ReflectValue {
        let mut fields = vec![
            ("duration".into(), ReflectValue::f32(self.duration)),
            ("keys".into(), encode_keys(&self.keys)),
        ];
        if !self.y_keys.is_empty() {
            fields.push(("y_keys".into(), encode_keys(&self.y_keys)));
        }
        if !self.z_keys.is_empty() {
            fields.push(("z_keys".into(), encode_keys(&self.z_keys)));
        }
        for axis in TranslationAxis::ALL {
            if self.interpolation(axis) == TranslationInterpolation::Step {
                fields.push((
                    INTERPOLATION_FIELDS[axis.index()].into(),
                    ReflectValue::String("step".into()),
                ));
            }
        }
        ReflectValue::Struct {
            type_name: Self::type_name().into(),
            fields,
        }
    }

    fn apply(&mut self, value: &ReflectValue) -> Result<(), ReflectError> {
        let keys = value
            .field("keys")
            .ok_or_else(|| ReflectError::msg("Missing translation X keys"))?;
        let optional = |name| -> Result<Vec<(f32, f32)>, ReflectError> {
            Ok(value
                .field(name)
                .map(decode_keys)
                .transpose()?
                .unwrap_or_default())
        };
        let mut next = Self {
            duration: 1.0,
            keys: decode_keys(keys)?,
            y_keys: optional("y_keys")?,
            z_keys: optional("z_keys")?,
            interpolation: [TranslationInterpolation::Linear; 3],
        };
        for axis in TranslationAxis::ALL {
            if let Some(value) = value.field(INTERPOLATION_FIELDS[axis.index()]) {
                let mode = match value.as_string() {
                    Some("linear") => TranslationInterpolation::Linear,
                    Some("step") => TranslationInterpolation::Step,
                    _ => return Err(ReflectError::msg("Invalid translation axis interpolation")),
                };
                next.set_interpolation(axis, mode);
            }
        }
        // Scenes from before explicit duration had a minimum span of 1 s.
        let duration = match value.field("duration") {
            Some(value) => value
                .as_f32()
                .ok_or_else(|| ReflectError::msg("Invalid translation clip duration"))?,
            None => TranslationAxis::ALL
                .into_iter()
                .filter_map(|axis| next.keys_for(axis).last())
                .fold(1.0_f32, |duration, key| duration.max(key.0)),
        };
        if !next.set_duration(duration) {
            return Err(ReflectError::msg(
                "Translation clip duration is invalid or shorter than its last key",
            ));
        }
        *self = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_range_rejects_bad_limits_and_preserves_pose_when_reconfigured() {
        let mut clock = TranslationXPreview::new(1.0);
        assert!(clock.set_range(0.25, 0.75));
        assert!(!clock.set_range(0.875, 0.125));
        assert_eq!(clock.playback_range(), (0.25, 0.75));
        assert!(!clock.set_in(0.75));
        assert!(!clock.set_out(0.0));
        assert!(!clock.set_in(-0.25));
        assert!(!clock.set_out(1.25));
        assert!(!clock.set_out(f32::NAN));
        assert_eq!(clock.playback_range(), (0.25, 0.75));
        clock.scrub(0.0);
        clock.toggle();
        assert_eq!(clock.time, 0.25);
        clock.advance(1.0, 0.5);
        assert_eq!(clock.time, 0.75);
        assert!(!clock.playing);
        clock.reverse = true;
        clock.toggle();
        clock.advance(1.0, 0.5);
        assert_eq!(clock.time, 0.25);
        assert!(!clock.playing);
        clock.looping = true;
        clock.toggle();
        clock.advance(1.0, 1.125);
        assert_eq!(clock.time, 0.625);
        assert!(clock.playing);
        assert!(!clock.set_out(0.25));
        assert!(clock.playing, "invalid edits don't interrupt playback");
        clock.reset_range();
        assert_eq!(clock.time, 0.625);
        assert!(!clock.playing);
        assert_eq!(clock.playback_range(), (0.0, 1.0));
        assert!(clock.set_out(0.75));
        clock.synchronize(0.5);
        assert_eq!(clock.time, 0.5);
        assert_eq!(clock.playback_range(), (0.0, 0.5));
    }

    #[test]
    fn key_neighbors_skip_shared_exact_times_but_keep_adjacent_float_keys() {
        use TranslationAxis::{X, Y, Z};
        let mut clip = TranslationXTrack::default();
        assert_eq!(clip.key_neighbors(0.5), (None, None));
        let shared = 0.5_f32;
        let close = shared.next_up();
        for (axis, t) in [(X, 0.0), (X, shared), (Y, shared), (Z, close), (Y, 1.0)] {
            assert!(clip.set_axis_key(axis, None, t, 3.0));
        }
        assert_eq!(clip.key_neighbors(0.0), (None, Some(shared)));
        assert_eq!(clip.key_neighbors(0.25), (Some(0.0), Some(shared)));
        assert_eq!(clip.key_neighbors(shared), (Some(0.0), Some(close)));
        assert_eq!(clip.key_neighbors(close), (Some(shared), Some(1.0)));
        assert_eq!(clip.key_neighbors(1.0), (Some(close), None));
        assert_eq!(clip.key_neighbors(f32::NAN), (None, None));
    }

    #[test]
    fn preview_speed_only_scales_active_ticks_and_survives_scrub() {
        let mut clock = TranslationXPreview::new(1.0);
        use TranslationPreviewSpeed::{Double, Half, Normal};
        assert_eq!(clock.speed, Normal);
        clock.toggle();
        clock.speed = Half;
        clock.advance(1.0, 0.25);
        assert_eq!(clock.time, 0.125);
        clock.speed = Double;
        assert_eq!(clock.time, 0.125);
        clock.advance(1.0, 0.25);
        assert_eq!(clock.time, 0.625);
        clock.reverse = true;
        clock.advance(1.0, 0.25);
        assert_eq!(clock.time, 0.125);
        clock.looping = true;
        clock.advance(1.0, 0.25);
        assert_eq!(clock.time, 0.625);
        clock.scrub(0.5);
        assert_eq!(clock.speed, Double);
        clock.advance(1.0, 0.125);
        assert_eq!(clock.time, 0.5);
        clock.toggle();
        clock.advance(1.0, f32::MAX);
        assert_eq!(clock.time, 0.5);
        assert!(clock.playing);
    }

    #[test]
    fn reverse_preview_pauses_clamps_wraps_and_does_not_change_forward_clock() {
        let mut clock = TranslationXPreview::new(1.0);
        clock.reverse = true;
        clock.toggle();
        assert_eq!(clock.time, 1.0);
        clock.advance(1.0, 0.25);
        assert_eq!(clock.time, 0.75);
        clock.advance(1.0, -0.5);
        assert_eq!(clock.time, 0.75);
        clock.toggle();
        clock.advance(1.0, 0.25);
        assert_eq!(clock.time, 0.75);
        clock.toggle();
        clock.advance(1.0, 0.75);
        assert_eq!(clock.time, 0.0);
        assert!(!clock.playing);
        clock.looping = true;
        clock.toggle();
        clock.advance(1.0, 1.0);
        assert_eq!(clock.time, 0.0);
        assert!(clock.playing);
        clock.advance(1.0, 2.25);
        assert_eq!(clock.time, 0.75);
        clock.scrub(0.5);
        assert!(!clock.playing);
        assert!(clock.reverse);
        clock.reverse = false;
        clock.toggle();
        clock.advance(1.0, 0.25);
        assert_eq!(clock.time, 0.75);
        clock.advance(0.5, 0.25);
        assert_eq!(clock.time, 0.5);
        assert!(!clock.playing);
    }

    #[test]
    fn step_is_axis_local_and_switches_at_exact_key_without_upgrading_linear_data() {
        use TranslationAxis::{X, Y, Z};
        use TranslationInterpolation::{Linear, Step};
        let mut clip = TranslationXTrack::default();
        for axis in [X, Y] {
            for (time, val) in [(0.25, -2.0), (0.5, 2.0), (0.75, -2.0)] {
                assert!(clip.set_axis_key(axis, None, time, val));
            }
        }
        let legacy = clip.to_value();
        assert!(legacy.field("x_interpolation").is_none());
        let mut restored = TranslationXTrack::default();
        restored.apply(&legacy).unwrap();
        assert_eq!(restored.to_value(), legacy);
        assert_eq!(restored.interpolation(X), Linear);
        clip.set_interpolation(X, Step);
        let edge = 0.5_f32;
        for (t, wanted) in [
            (0.0, -2.0),
            (edge.next_down(), -2.0),
            (edge, 2.0),
            (edge.next_up(), 2.0),
            (1.0, -2.0),
        ] {
            assert_eq!(clip.sample_axis(X, t), Some(wanted));
        }
        assert_eq!(clip.sample_axis(Y, 0.375), Some(0.0));
        assert_eq!(clip.sample_axis(Z, 0.375), None);
        let good = clip.to_value();
        restored.apply(&good).unwrap();
        assert_eq!(restored, clip);
        let ReflectValue::Struct {
            type_name,
            mut fields,
        } = good
        else {
            unreachable!()
        };
        fields.push((
            "z_interpolation".into(),
            ReflectValue::String("spline".into()),
        ));
        assert!(
            restored
                .apply(&ReflectValue::Struct { type_name, fields })
                .is_err()
        );
        assert_eq!(restored, clip);
        restored.apply(&legacy).unwrap();
        assert_eq!(restored.interpolation(X), Linear);
    }

    #[test]
    fn cut_and_delete_validate_the_whole_selection_before_mutating() {
        use TranslationAxis::{X, Y, Z};
        let mut clip = TranslationXTrack::default();
        assert!(clip.set_duration(1.25));
        for (axis, time, value) in [
            (X, 0.0, 0.75),
            (Y, 0.25, 3.0),
            (Y, 0.5, 4.0),
            (Z, 0.75, 1.0),
        ] {
            assert!(clip.set_axis_key(axis, None, time, value));
        }
        let original = clip.clone();
        let stale = [(X, (0.0, 0.75)), (Y, (0.25, 99.0))];
        assert!(!clip.delete_keys(&stale));
        assert!(clip.cut_keys(&stale).is_none());
        assert!(!clip.delete_keys(&[]));
        assert!(clip.cut_keys(&[]).is_none());
        assert!(!clip.delete_keys(&[(X, (0.0, 0.75)), (X, (0.0, 0.75))]));
        assert_eq!(clip, original);
        let got = clip
            .cut_keys(&[(Y, (0.25, 3.0)), (X, (0.0, 0.75))])
            .unwrap();
        assert!(clip.keys_for(X).is_empty());
        assert_eq!(clip.keys_for(Y), &[(0.5, 4.0)]);
        assert_eq!(clip.keys_for(Z), original.keys_for(Z));
        assert_eq!(
            got.paste_at(&mut clip, 0.625).unwrap(),
            vec![(X, (0.625, 0.75)), (Y, (0.875, 3.0))]
        );
        assert!(clip.delete_keys(&[(Y, (0.875, 3.0)), (Y, (0.5, 4.0))]));
        assert!(
            clip.keys_for(Y).is_empty(),
            "indices remain valid when deleting several keys in one lane"
        );
        assert_eq!(clip.duration(), 1.25);
    }

    #[test]
    fn copied_keys_keep_values_and_intervals_and_paste_rolls_back() {
        use TranslationAxis::{X, Y, Z};
        let buffer = TranslationKeyClipboard::from_selection(&[
            (Y, (0.5, 1.25)),
            (Z, (0.0, 0.0)),
            (X, (0.25, 0.75)),
        ])
        .unwrap();
        assert_eq!(buffer.len(), 3);
        let mut target = TranslationXTrack::default();
        assert!(target.set_duration(1.25));
        assert!(target.set_axis_key(Z, None, 0.75, 1.0));
        let baseline = target.clone();
        assert_eq!(
            buffer.paste_at(&mut target, 0.75),
            Err(TranslationPasteError::Occupied)
        );
        assert_eq!(target, baseline);
        assert_eq!(
            buffer.paste_at(&mut target, 1.0),
            Err(TranslationPasteError::OutsideClip)
        );
        assert_eq!(target, baseline);
        assert_eq!(
            buffer.paste_at(&mut target, f32::NAN),
            Err(TranslationPasteError::OutsideClip)
        );
        assert_eq!(target, baseline);
        let inserted = buffer.paste_at(&mut target, 0.625).unwrap();
        assert_eq!(
            inserted,
            vec![(X, (0.875, 0.75)), (Y, (1.125, 1.25)), (Z, (0.625, 0.0))]
        );
        assert_eq!(target.keys_for(Z), &[(0.625, 0.0), (0.75, 1.0)]);
    }

    #[test]
    fn decimal_group_shift_cannot_bypass_stationary_key_collision() {
        use TranslationAxis::{X, Y};
        let mut clip = TranslationXTrack::default();
        for (axis, time) in [(X, 0.3), (Y, 0.2), (Y, 0.4)] {
            assert!(clip.set_axis_key(axis, None, time, 1.0));
        }
        let original = clip.clone();
        let offset = f64::from(0.5_f32) - f64::from(0.3_f32);
        assert!(!clip.move_selection(&[(X, 0), (Y, 0)], offset));
        assert_eq!(clip, original);
    }

    #[test]
    fn grouped_retime_is_atomic_for_collision_boundary_and_duplicate_index() {
        use TranslationAxis::{X, Y};
        let mut clip = TranslationXTrack::default();
        for (axis, time, value) in [(X, 0.0, 4.0), (X, 0.5, 6.0), (Y, 0.1, 7.0)] {
            assert!(clip.set_axis_key(axis, None, time, value));
        }
        let original = clip.clone();
        let selection = [(Y, 0), (X, 0)];
        assert!(!clip.move_selection(&selection, 0.5));
        assert_eq!(
            clip, original,
            "Y must roll back when the later X move collides"
        );
        assert!(!clip.move_selection(&selection, -0.2));
        assert_eq!(clip, original);
        assert!(!clip.move_selection(&[(X, 0), (X, 0)], 0.25));
        assert_eq!(clip, original);
        assert!(clip.move_selection(&selection, 0.25));
        assert_eq!(clip.keys_for(X), &[(0.25, 4.0), (0.5, 6.0)]);
        assert_eq!(clip.keys_for(Y), &[(0.35, 7.0)]);
        assert!(!clip.move_selection(&[(X, 9)], 0.1));
    }

    #[test]
    fn z_is_optional_in_old_snapshots_and_constrains_clip_length() {
        let mut track = TranslationXTrack::default();
        assert!(track.set_duration(1.25));
        assert!(track.set_axis_key(TranslationAxis::Y, None, 0.1, 0.25));
        let old_format = track.to_value();
        assert!(old_format.field("z_keys").is_none());
        assert!(track.set_axis_key(TranslationAxis::Z, None, 1.125, 0.75));
        assert!(!track.set_duration(1.0));
        let mut copy = TranslationXTrack::default();
        copy.apply(&track.to_value()).unwrap();
        assert_eq!(copy, track);
        copy.apply(&old_format).unwrap();
        assert_eq!(
            copy.keys_for(TranslationAxis::Y),
            track.keys_for(TranslationAxis::Y)
        );
        assert!(copy.keys_for(TranslationAxis::Z).is_empty());
        assert_eq!(copy.duration(), 1.25);
    }

    #[test]
    fn channels_have_independent_keys_but_share_duration_and_atomic_decode() {
        let mut track = TranslationXTrack::default();
        assert!(track.set_duration(1.25));
        assert!(track.set_axis_key(TranslationAxis::X, None, 0.0, 7.0));
        assert!(track.set_axis_key(TranslationAxis::Y, None, 0.0, 3.0));
        assert!(track.set_axis_key(TranslationAxis::Y, None, 1.125, 4.0));
        assert!(
            !track.set_duration(1.0),
            "Y can keep the clip from shortening"
        );
        assert!(!track.set_axis_key(TranslationAxis::Y, Some(1), 0.0, 9.0));
        assert_eq!(track.sample_axis(TranslationAxis::X, 0.5), Some(7.0));
        assert_eq!(track.sample_axis(TranslationAxis::Y, 1.125), Some(4.0));
        let ReflectValue::Struct {
            type_name,
            mut fields,
        } = track.to_value()
        else {
            unreachable!()
        };
        fields
            .iter_mut()
            .find(|(name, _)| name == "y_keys")
            .unwrap()
            .1 = ReflectValue::Null;
        let mut target = track.clone();
        assert!(
            target
                .apply(&ReflectValue::Struct { type_name, fields })
                .is_err()
        );
        assert_eq!(target, track);
    }

    #[test]
    fn legacy_tracks_keep_their_span_and_invalid_length_rolls_back() {
        let mut track = TranslationXTrack::default();
        assert!(track.set_duration(2.0));
        assert!(track.set_key(None, 1.5, 7.0));
        assert!(!track.set_duration(1.0));
        assert!(!track.set_key(None, 2.0001, 0.0));
        let ReflectValue::Struct {
            type_name,
            mut fields,
        } = track.to_value()
        else {
            unreachable!()
        };
        fields.retain(|(field, _)| field == "keys");
        let mut restored = TranslationXTrack::default();
        restored
            .apply(&ReflectValue::Struct {
                type_name: type_name.clone(),
                fields: fields.clone(),
            })
            .unwrap();
        assert_eq!(restored.duration(), 1.5);
        assert_eq!(restored.keys(), track.keys());
        fields.push(("duration".into(), ReflectValue::f32(1.0)));
        assert!(
            restored
                .apply(&ReflectValue::Struct { type_name, fields })
                .is_err()
        );
        assert_eq!(restored.duration(), 1.5);
        assert_eq!(restored.keys(), track.keys());

        let mut preview = TranslationXPreview::new(2.0);
        preview.scrub(1.9);
        preview.toggle();
        preview.advance(1.5, 0.125);
        assert_eq!(preview.time, 1.5, "duration change pauses and clamps");
        assert!(!preview.playing);
    }

    #[test]
    fn move_rejects_collision_and_roundtrip_is_transactional() {
        let mut track = TranslationXTrack::default();
        assert!(track.set_key(None, 0.0, -1.0));
        assert!(track.set_key(None, 1.0, 1.0));
        assert!(!track.set_key(Some(1), 0.0, 9.0));
        assert!(!track.set_key(Some(1), f32::NAN, 9.0));
        assert_eq!(track.sample(0.5), Some(0.0));
        assert!(track.set_key(Some(1), 0.5, 1.0));
        assert_eq!(track.sample(0.25), Some(0.0));
        let mut copy = TranslationXTrack::default();
        copy.apply(&track.to_value()).unwrap();
        assert!(copy.apply(&ReflectValue::Null).is_err());
        assert_eq!(copy, track);
    }
}
