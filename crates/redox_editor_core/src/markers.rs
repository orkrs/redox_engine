//! Editor markers for scene entities (folders, lock) and visibility for hide/show.

use redox_reflect::{Reflect, ReflectError, ReflectValue};
use serde::{Deserialize, Serialize};

/// Marks an entity as an outliner folder (no runtime logic).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EditorFolder;

/// Marks an entity as locked in the editor (no accidental edits).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Locked;

impl Reflect for EditorFolder {
    fn type_name() -> &'static str {
        "EditorFolder"
    }

    fn to_value(&self) -> ReflectValue {
        ReflectValue::Struct {
            type_name: Self::type_name().into(),
            fields: vec![],
        }
    }

    fn apply(&mut self, _value: &ReflectValue) -> Result<(), ReflectError> {
        Ok(())
    }
}

impl Reflect for Locked {
    fn type_name() -> &'static str {
        "Locked"
    }

    fn to_value(&self) -> ReflectValue {
        ReflectValue::Struct {
            type_name: Self::type_name().into(),
            fields: vec![],
        }
    }

    fn apply(&mut self, _value: &ReflectValue) -> Result<(), ReflectError> {
        Ok(())
    }
}

/// Saved editor preview pose for a scene asset. The imported rig, clip catalog
/// and GPU binding are derived after opening the scene and are never serialized.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SceneAnimationPreview {
    pub clip: String,
    pub time: f32,
}

impl Reflect for SceneAnimationPreview {
    fn type_name() -> &'static str {
        "SceneAnimationPreview"
    }

    fn to_value(&self) -> ReflectValue {
        ReflectValue::Struct {
            type_name: Self::type_name().into(),
            fields: vec![
                ("clip".into(), ReflectValue::String(self.clip.clone())),
                ("time".into(), ReflectValue::F64(f64::from(self.time))),
            ],
        }
    }

    fn apply(&mut self, value: &ReflectValue) -> Result<(), ReflectError> {
        if let Some(clip) = value.field("clip").and_then(ReflectValue::as_string) {
            self.clip = clip.to_owned();
        }
        if let Some(time) = value.field("time").and_then(ReflectValue::as_f32)
            && time.is_finite()
        {
            self.time = time.max(0.0);
        }
        Ok(())
    }
}
