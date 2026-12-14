//! Clip playback state (an ECS component) and model container.

use crate::{AnimationClip, LocalPose, Skeleton, SkinnedGeometry};

/// A decoded image from a glTF file, normalized to RGBA8 (F7-01).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DecodedImage {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// RGBA8 pixels, row-major, exactly `width * height * 4` bytes.
    pub rgba: Vec<u8>,
}

/// Material parameters of a skinned mesh (F7-01), mirroring glTF
/// metallic-roughness. Texture slots index [`SkinnedModel::images`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SkinnedMaterial {
    /// Material name (glTF material name, empty when anonymous).
    pub name: String,
    /// Base colour factor (linear RGBA multiplier).
    pub base_color: [f32; 4],
    /// Metallic factor (0..1).
    pub metallic: f32,
    /// Roughness factor (0..1).
    pub roughness: f32,
    /// Index into `SkinnedModel::images` of the base-colour texture, if any.
    pub base_color_image: Option<usize>,
    /// Index of the normal map image, if any.
    pub normal_image: Option<usize>,
    /// Index of the metallic-roughness map image, if any.
    pub metallic_roughness_image: Option<usize>,
}

/// Everything needed to animate and draw one rigged model.
#[derive(Clone, Debug, Default)]
pub struct SkinnedModel {
    /// Bone hierarchy and bind pose.
    pub skeleton: Skeleton,
    /// Clips that can be played on the skeleton.
    pub clips: Vec<AnimationClip>,
    /// Bind-pose mesh deformed by the skeleton.
    pub geometry: SkinnedGeometry,
    /// Material(s) of the mesh: at most one in v1 (the first primitive's
    /// material; importing a mesh whose primitives disagree is an error).
    pub materials: Vec<SkinnedMaterial>,
    /// Decoded images referenced by `materials` texture slots.
    pub images: Vec<DecodedImage>,
}

/// Plays one clip of a [`SkinnedModel`].
#[derive(Clone, Debug)]
pub struct Animator {
    /// Index of the playing clip in `SkinnedModel::clips`.
    pub clip: usize,
    /// Playback position in seconds.
    pub time: f32,
    /// Playback speed multiplier (1 = real time).
    pub speed: f32,
    /// Whether time wraps at the end of the clip.
    pub looping: bool,
    /// Whether time advances.
    pub playing: bool,
}

impl Default for Animator {
    fn default() -> Self {
        Self {
            clip: 0,
            time: 0.0,
            speed: 1.0,
            looping: true,
            playing: true,
        }
    }
}

impl Animator {
    /// Advances time; a non-looping clip stops at its end.
    pub fn advance(&mut self, dt: f32, clips: &[AnimationClip]) {
        if !self.playing {
            return;
        }
        let Some(clip) = clips.get(self.clip) else {
            return;
        };
        self.time += dt * self.speed;
        if self.looping && clip.duration > f32::EPSILON {
            self.time = self.time.rem_euclid(clip.duration);
        } else if self.time >= clip.duration {
            self.time = clip.duration;
            self.playing = false;
        }
    }

    /// Local pose at the current time (bind pose when the clip index is invalid).
    pub fn evaluate(&self, skeleton: &Skeleton, clips: &[AnimationClip]) -> LocalPose {
        match clips.get(self.clip) {
            Some(clip) => clip.sample(skeleton, self.time, self.looping),
            None => skeleton.bind_local_pose(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clips() -> Vec<AnimationClip> {
        vec![AnimationClip {
            name: "c".into(),
            duration: 2.0,
            ..Default::default()
        }]
    }

    #[test]
    fn looping_wraps() {
        let mut a = Animator::default();
        a.advance(2.5, &clips());
        assert!((a.time - 0.5).abs() < 1.0e-5);
        assert!(a.playing);
    }

    #[test]
    fn one_shot_stops_at_end() {
        let mut a = Animator {
            looping: false,
            ..Default::default()
        };
        a.advance(5.0, &clips());
        assert_eq!(a.time, 2.0);
        assert!(!a.playing);
    }

    #[test]
    fn speed_scales_time() {
        let mut a = Animator {
            speed: 2.0,
            ..Default::default()
        };
        a.advance(0.25, &clips());
        assert!((a.time - 0.5).abs() < 1.0e-5);
    }

    #[test]
    fn invalid_clip_index_is_bind_pose() {
        let a = Animator {
            clip: 7,
            ..Default::default()
        };
        let skeleton = Skeleton::default();
        assert!(a.evaluate(&skeleton, &clips()).bones.is_empty());
    }
}
