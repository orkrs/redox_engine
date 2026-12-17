//! Authored local Y rotation offsets, independent of translation and scale.
use crate::translation_track::{decode_keys, encode_keys};
use redox_math::Quat;
use redox_reflect::{Reflect, ReflectError, ReflectValue};

/// A scene-owned relative angle about the object's local Y axis.
/// Degrees are linearly interpolated without shortest-path wrapping; a track
/// can deliberately author a full turn. It never replaces the base quaternion.
#[derive(Clone, Debug, PartialEq)]
pub struct LocalYawTrack {
    duration: f32,
    keys: Vec<(f32, f32)>,
}

impl Default for LocalYawTrack {
    fn default() -> Self {
        Self {
            duration: 1.0,
            keys: Vec::new(),
        }
    }
}

/// Optional local-Y preview cursor, not registered for scene serialization.
#[derive(Clone, Copy, Debug, Default)]
pub struct LocalYawPreview {
    /// Manual position in seconds; following never overwrites it.
    pub time: f32,
    /// Opt in to sampling the active authored Translation cursor on this actor.
    pub follow_translation: bool,
}

impl LocalYawPreview {
    /// Resolve absolute seconds, holding the local end or falling back to manual.
    pub fn sampled_time(&self, duration: f32, translation_time: Option<f32>) -> f32 {
        crate::preview_transport::authored_property_time(
            self.time,
            self.follow_translation,
            duration,
            translation_time,
        )
    }
}

impl LocalYawTrack {
    /// Authored length in seconds.
    pub fn duration(&self) -> f32 {
        self.duration
    }

    /// Keys ordered by seconds, with signed angles in degrees.
    pub fn keys(&self) -> &[(f32, f32)] {
        &self.keys
    }

    /// Changes length without dropping keys.
    pub fn set_duration(&mut self, time: f32) -> bool {
        if !(0.001..=3600.0).contains(&time) || self.keys.last().is_some_and(|k| k.0 > time) {
            return false;
        }
        self.duration = time;
        true
    }

    /// Insert a key or move/edit a still-matching (time, value) key atomically.
    pub fn set_key(&mut self, old: Option<(f32, f32)>, time: f32, degrees: f32) -> bool {
        if !(0.0..=self.duration).contains(&time) || !Self::valid_angle(degrees) {
            return false;
        }
        let existing = match old {
            None => None,
            Some(key) => match self.key_index(key) {
                Some(index) => Some(index),
                None => return false,
            },
        };
        let insertion = self.keys.partition_point(|key| key.0 < time);
        if self.keys.get(insertion).is_some_and(|key| key.0 == time) && existing != Some(insertion)
        {
            return false;
        }
        let at = if let Some(old) = existing {
            self.keys.remove(old);
            insertion - usize::from(old < insertion)
        } else {
            insertion
        };
        self.keys
            .insert(at, (if time == 0.0 { 0.0 } else { time }, degrees));
        true
    }

    /// Remove exactly one existing key.
    pub fn remove_key(&mut self, key: (f32, f32)) -> bool {
        let Some(index) = self.key_index(key) else {
            return false;
        };
        self.keys.remove(index);
        true
    }

    fn key_index(&self, key: (f32, f32)) -> Option<usize> {
        let index = self.keys.partition_point(|entry| entry.0 < key.0);
        (self.keys.get(index) == Some(&key)).then_some(index)
    }

    fn valid_angle(degrees: f32) -> bool {
        // Keep authored values in a finite domain with useful f32 precision.
        (-36000.0..=36000.0).contains(&degrees)
    }

    /// Linearly sample the authored angle, holding endpoints and taking no
    /// override for an empty track or invalid time.
    pub fn sample_degrees(&self, time: f32) -> Option<f32> {
        if !time.is_finite() {
            return None;
        }
        let first = *self.keys.first()?;
        let i = self.keys.partition_point(|key| key.0 <= time);
        if i == 0 {
            return Some(first.1);
        }
        let (t0, a) = self.keys[i - 1];
        let Some(&(t1, b)) = self.keys.get(i) else {
            return Some(a);
        };
        let w = (f64::from(time) - f64::from(t0)) / (f64::from(t1) - f64::from(t0));
        Some((f64::from(a) * (1.0 - w) + f64::from(b) * w) as f32)
    }

    /// Compose an offset on the right so it acts about the object's local Y,
    /// not its parent's Y. An empty track leaves the base exactly unchanged.
    pub fn compose(&self, base: Quat, time: f32) -> Quat {
        match self.sample_degrees(time) {
            Some(degrees) if degrees != 0.0 => base * Quat::from_rotation_y(degrees.to_radians()),
            _ => base,
        }
    }
}

impl Reflect for LocalYawTrack {
    fn type_name() -> &'static str {
        "LocalYawTrack"
    }

    fn to_value(&self) -> ReflectValue {
        ReflectValue::Struct {
            type_name: Self::type_name().into(),
            fields: vec![
                ("duration".into(), ReflectValue::f32(self.duration)),
                ("keys".into(), encode_keys(&self.keys)),
            ],
        }
    }

    fn apply(&mut self, value: &ReflectValue) -> Result<(), ReflectError> {
        let error = || ReflectError::msg("Invalid local Y offset track");
        let duration = value
            .field("duration")
            .and_then(ReflectValue::as_f32)
            .ok_or_else(error)?;
        let keys = decode_keys(value.field("keys").ok_or_else(error)?)?;
        let mut next = Self {
            duration: 1.0,
            keys,
        };
        if !next.set_duration(duration) || next.keys.iter().any(|key| !Self::valid_angle(key.1)) {
            return Err(error());
        }
        *self = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use redox_math::Vec3;
    #[test]
    fn linked_local_yaw_uses_same_absolute_time_and_manual_fallback_as_scale() {
        let mut yaw = LocalYawPreview {
            time: 0.25,
            ..Default::default()
        };
        assert_eq!(yaw.sampled_time(0.75, Some(0.375)), 0.25);
        yaw.follow_translation = true;
        assert_eq!(yaw.sampled_time(0.75, Some(0.375)), 0.375);
        assert_eq!(yaw.sampled_time(0.75, Some(0.875)), 0.75);
        assert_eq!(yaw.sampled_time(0.75, None), 0.25);
        yaw.follow_translation = false;
        assert_eq!(yaw.sampled_time(0.75, Some(0.875)), 0.25);
    }

    #[test]
    fn local_y_offsets_keep_turns_and_compose_after_the_base_axis_selection() {
        let base = Quat::from_rotation_x(std::f32::consts::FRAC_PI_6);
        let mut track = LocalYawTrack::default();
        assert_eq!(track.compose(base, 0.5), base);
        assert!(track.set_key(None, 0.0, 0.0));
        assert!(track.set_key(None, 1.0, 360.0));
        assert_eq!(track.sample_degrees(0.25), Some(90.0));
        assert_eq!(track.sample_degrees(0.5), Some(180.0));
        let local = track.compose(base, 0.25) * Vec3::Z;
        assert!(local.abs_diff_eq(Vec3::X, 0.00001));
        let parent_space = (Quat::from_rotation_y(std::f32::consts::FRAC_PI_2) * base) * Vec3::Z;
        assert!(!local.abs_diff_eq(parent_space, 0.01));
        let original = track.clone();
        assert!(!track.set_key(Some((0.0, 0.0)), 1.0, -180.0));
        assert!(!track.set_key(None, 0.5, f32::NAN));
        assert!(!track.set_duration(0.75));
        assert_eq!(track, original);
        let mut copy = LocalYawTrack::default();
        copy.apply(&track.to_value()).unwrap();
        assert_eq!(copy, original);
        assert!(copy.remove_key((1.0, 360.0)));
        assert_eq!(copy.compose(base, 1.0), base);
    }
}
