//! A scene-owned Scale X property track, independent of translation authoring.
use crate::translation_track::{decode_keys, encode_keys};
use redox_reflect::{Reflect, ReflectError, ReflectValue};

/// An absolute, positive local X scale override with independent keys and duration.
/// Other scale axes, translation, and rotation are not part of this property.
#[derive(Clone, Debug, PartialEq)]
pub struct ScaleXTrack {
    duration: f32,
    keys: Vec<(f32, f32)>,
}

impl Default for ScaleXTrack {
    fn default() -> Self {
        Self {
            duration: 1.0,
            keys: Vec::new(),
        }
    }
}

/// Session-local scrub position; intentionally not registered for scene serialization.
#[derive(Clone, Copy, Debug, Default)]
pub struct ScaleXPreview {
    /// Manual position in seconds; following never overwrites it.
    pub time: f32,
    /// Opt in to sampling the active authored Translation cursor on this actor.
    pub follow_translation: bool,
}

impl ScaleXPreview {
    /// Resolve absolute seconds, clamped to the Scale track's own duration.
    /// Without an active authored Translation preview, fall back to manual.
    pub fn sampled_time(&self, duration: f32, translation_time: Option<f32>) -> f32 {
        crate::preview_transport::authored_property_time(
            self.time,
            self.follow_translation,
            duration,
            translation_time,
        )
    }
}

impl ScaleXTrack {
    /// Length in seconds.
    pub fn duration(&self) -> f32 {
        self.duration
    }

    /// Keys in strictly ascending time order.
    pub fn keys(&self) -> &[(f32, f32)] {
        &self.keys
    }

    /// Changes length without throwing away authored scale keys.
    pub fn set_duration(&mut self, time: f32) -> bool {
        if !(0.001..=3600.0).contains(&time) || self.keys.last().is_some_and(|k| k.0 > time) {
            return false;
        }
        self.duration = time;
        true
    }

    /// Insert a key or move/edit the exact old key atomically.
    pub fn set_key(&mut self, old: Option<(f32, f32)>, time: f32, scale: f32) -> bool {
        if !(0.0..=self.duration).contains(&time) || !Self::valid_scale(scale) {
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
            .insert(at, (if time == 0.0 { 0.0 } else { time }, scale));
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

    fn valid_scale(scale: f32) -> bool {
        // Scope is a nonsingular positive axis; mirrored scale needs separate
        // winding/normal auditing and is not silently treated as positive.
        (0.001..=10000.0).contains(&scale)
    }

    /// Linearly sample the property, holding endpoints, leaving empty tracks inert.
    pub fn sample(&self, time: f32) -> Option<f32> {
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
}

impl Reflect for ScaleXTrack {
    fn type_name() -> &'static str {
        "ScaleXTrack"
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
        let err = || ReflectError::msg("Invalid Scale X track");
        let duration = value
            .field("duration")
            .and_then(ReflectValue::as_f32)
            .ok_or_else(err)?;
        let keys = decode_keys(value.field("keys").ok_or_else(err)?)?;
        let mut next = Self {
            duration: 1.0,
            keys,
        };
        if !next.set_duration(duration) || next.keys.iter().any(|key| !Self::valid_scale(key.1)) {
            return Err(err());
        }
        *self = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scale_preview_link_clamps_absolute_time_and_preserves_manual_position() {
        let mut preview = ScaleXPreview {
            time: 0.125,
            ..Default::default()
        };
        assert_eq!(preview.sampled_time(0.5, Some(0.375)), 0.125);
        preview.follow_translation = true;
        assert_eq!(preview.sampled_time(0.5, Some(0.375)), 0.375);
        assert_eq!(preview.sampled_time(0.5, Some(0.875)), 0.5);
        assert_eq!(preview.sampled_time(1.5, Some(0.375)), 0.375);
        assert_eq!(preview.sampled_time(0.5, None), 0.125);
        assert_eq!(preview.sampled_time(0.5, Some(f32::NAN)), 0.125);
        preview.follow_translation = false;
        assert_eq!(preview.sampled_time(0.5, Some(0.875)), 0.125);
    }

    #[test]
    fn scale_keys_are_atomic_positive_and_reflect_separately() {
        let mut scale = ScaleXTrack::default();
        assert_eq!(scale.sample(0.5), None);
        assert!(scale.set_key(None, 0.0, 0.5));
        assert!(scale.set_key(None, 1.0, 1.5));
        assert_eq!(scale.sample(0.5), Some(1.0));
        let before = scale.clone();
        assert!(!scale.set_key(Some((0.0, 0.5)), 1.0, 2.0));
        assert!(!scale.set_key(Some((0.0, 0.5)), 0.5, 0.0));
        assert!(!scale.set_key(None, 0.5, -1.0));
        assert!(!scale.set_duration(0.75));
        assert_eq!(scale, before);
        assert!(scale.set_key(Some((1.0, 1.5)), 0.75, 2.0));
        assert_eq!(scale.sample(0.375), Some(1.25));
        let mut decoded = ScaleXTrack::default();
        decoded.apply(&scale.to_value()).unwrap();
        assert_eq!(decoded, scale);
        let invalid = ReflectValue::Struct {
            type_name: ScaleXTrack::type_name().into(),
            fields: vec![
                ("duration".into(), ReflectValue::f32(1.0)),
                ("keys".into(), encode_keys(&[(0.0, -0.5)])),
            ],
        };
        assert!(decoded.apply(&invalid).is_err());
        assert_eq!(decoded, scale);
        assert!(scale.remove_key((0.75, 2.0)));
        assert_eq!(scale.sample(0.8), Some(0.5));
    }
}
