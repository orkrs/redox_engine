//! Skeleton, clips and pose evaluation.
//!
//! Conventions:
//! * [`Bone::bind_pose`] is the bone's **local** bind transform (relative to its parent).
//! * [`Bone::inv_bind`] is the inverse of the bone's **model-space** bind matrix.
//! * [`Pose::bone_transforms`] hold **model-space** matrices.
//! * Clip tracks are keyed by bone name; keyframes must be sorted by time.

use redox_math::{Mat4, Quat, Vec3};

/// One joint of a skeleton.
#[derive(Clone, Debug)]
pub struct Bone {
    /// Name used to match animation tracks.
    pub name: String,
    /// Index of the parent bone, `None` for a root.
    pub parent: Option<usize>,
    /// Local bind transform (relative to the parent bone).
    pub bind_pose: Mat4,
    /// Inverse of the model-space bind matrix.
    pub inv_bind: Mat4,
}

/// Translation / rotation / scale of one bone, relative to its parent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoneTransform {
    /// Offset from the parent.
    pub translation: Vec3,
    /// Orientation relative to the parent.
    pub rotation: Quat,
    /// Scale relative to the parent.
    pub scale: Vec3,
}

impl BoneTransform {
    /// No translation, no rotation, unit scale.
    pub const IDENTITY: Self = Self {
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
    };

    /// Decomposes a matrix into translation, rotation and scale.
    pub fn from_mat4(m: Mat4) -> Self {
        let (scale, rotation, translation) = m.to_scale_rotation_translation();
        Self {
            translation,
            rotation,
            scale,
        }
    }

    /// Recomposes the matrix.
    pub fn to_mat4(self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }

    /// Linear blend (slerp for rotation); `t = 0` gives `self`, `t = 1` gives `other`.
    pub fn lerp(self, other: Self, t: f32) -> Self {
        Self {
            translation: self.translation.lerp(other.translation, t),
            rotation: self.rotation.slerp(other.rotation, t),
            scale: self.scale.lerp(other.scale, t),
        }
    }
}

/// Per-bone local transforms (what clips produce and blends operate on).
#[derive(Clone, Debug, PartialEq)]
pub struct LocalPose {
    /// One transform per bone, in skeleton order.
    pub bones: Vec<BoneTransform>,
}

impl LocalPose {
    /// Blends two poses bone by bone. Extra bones in the longer pose are kept from `self`.
    pub fn blend(&self, other: &LocalPose, t: f32) -> LocalPose {
        let t = t.clamp(0.0, 1.0);
        let bones = self
            .bones
            .iter()
            .enumerate()
            .map(|(i, a)| other.bones.get(i).map_or(*a, |b| a.lerp(*b, t)))
            .collect();
        LocalPose { bones }
    }
}

/// A bone hierarchy with bind poses.
#[derive(Clone, Debug, Default)]
pub struct Skeleton {
    /// Bones in an order where indices are stable (parents are referenced by index).
    pub bones: Vec<Bone>,
}

impl Skeleton {
    /// Builds a skeleton from `(name, parent, local bind transform)` triples.
    /// Bones may appear in any order; `inv_bind` is derived from the hierarchy.
    pub fn from_local_bind(bones: Vec<(String, Option<usize>, Mat4)>) -> Self {
        let mut skeleton = Skeleton {
            bones: bones
                .into_iter()
                .map(|(name, parent, bind_pose)| Bone {
                    name,
                    parent,
                    bind_pose,
                    inv_bind: Mat4::IDENTITY,
                })
                .collect(),
        };
        let globals = skeleton.global_matrices(&skeleton.bind_local_pose());
        for (bone, global) in skeleton.bones.iter_mut().zip(globals) {
            bone.inv_bind = global.inverse();
        }
        skeleton
    }

    /// Number of bones.
    pub fn len(&self) -> usize {
        self.bones.len()
    }

    /// Whether the skeleton has no bones.
    pub fn is_empty(&self) -> bool {
        self.bones.is_empty()
    }

    /// Index of the bone with this name.
    pub fn bone_index(&self, name: &str) -> Option<usize> {
        self.bones.iter().position(|b| b.name == name)
    }

    /// Local bind pose (what unanimated bones fall back to).
    pub fn bind_local_pose(&self) -> LocalPose {
        LocalPose {
            bones: self
                .bones
                .iter()
                .map(|b| BoneTransform::from_mat4(b.bind_pose))
                .collect(),
        }
    }

    /// Model-space matrices for `local`. Works for any bone order; a parent cycle or an
    /// out-of-range parent index is treated as "no parent" instead of recursing forever.
    pub fn global_matrices(&self, local: &LocalPose) -> Vec<Mat4> {
        let mut out: Vec<Option<Mat4>> = vec![None; self.bones.len()];
        for i in 0..self.bones.len() {
            self.resolve_global(i, local, &mut out, 0);
        }
        out.into_iter()
            .map(|m| m.unwrap_or(Mat4::IDENTITY))
            .collect()
    }

    fn resolve_global(
        &self,
        i: usize,
        local: &LocalPose,
        memo: &mut [Option<Mat4>],
        depth: usize,
    ) -> Mat4 {
        if let Some(m) = memo[i] {
            return m;
        }
        let own = local.bones.get(i).map_or(Mat4::IDENTITY, |t| t.to_mat4());
        let parent = self.bones[i]
            .parent
            .filter(|&p| p < self.bones.len() && p != i);
        let global = match parent {
            Some(p) if depth < self.bones.len() => {
                self.resolve_global(p, local, memo, depth + 1) * own
            }
            _ => own,
        };
        memo[i] = Some(global);
        global
    }
}

/// A bone transform at a point in time.
#[derive(Clone, Debug)]
pub struct Keyframe {
    /// Time in seconds from the start of the clip.
    pub time: f32,
    /// Translation at this time.
    pub translation: Vec3,
    /// Rotation at this time.
    pub rotation: Quat,
    /// Scale at this time.
    pub scale: Vec3,
}

impl Keyframe {
    fn transform(&self) -> BoneTransform {
        BoneTransform {
            translation: self.translation,
            rotation: self.rotation,
            scale: self.scale,
        }
    }
}

/// A named moment inside a clip (F7-04), e.g. a footstep at a key time.
/// Playback crossing `time` emits `name` to gameplay (graph `events` /
/// `Animator::drain_events`).
#[derive(Clone, Debug, PartialEq)]
pub struct ClipEvent {
    /// Time in seconds from the start of the clip.
    pub time: f32,
    /// Event name delivered to gameplay.
    pub name: String,
}

/// Keyframed animation of a skeleton.
#[derive(Clone, Debug, Default)]
pub struct AnimationClip {
    /// Display name of the clip.
    pub name: String,
    /// Length in seconds.
    pub duration: f32,
    /// Keyframes per bone name, sorted by time.
    pub tracks: std::collections::HashMap<String, Vec<Keyframe>>,
    /// Keyframes of the morph weights (one value per target) sorted by time; empty = the clip
    /// does not animate morphs.
    pub morph_weights: Vec<(f32, Vec<f32>)>,
    /// Named moments emitted while playing (F7-04), in authored order.
    pub events: Vec<ClipEvent>,
}

impl AnimationClip {
    /// Total number of keyframes over all tracks.
    pub fn keyframe_count(&self) -> usize {
        self.tracks.values().map(Vec::len).sum()
    }

    /// Morph weights at `time`: linear interpolation between neighbouring keyframes, clamped
    /// outside the clip and wrapped with `looping` (same time rules as [`Self::sample`]).
    /// `count` is the number of targets of the model; shorter keyframes are padded with 0.
    /// A clip without morph keyframes returns `count` zeros.
    pub fn sample_morph_weights(&self, time: f32, looping: bool, count: usize) -> Vec<f32> {
        let mut sampler = ClipSampler::new();
        let mut out = Vec::new();
        sampler.sample_morph_weights_into(self, time, looping, count, &mut out);
        out
    }

    /// Samples the clip at `time`. With `looping` the time wraps, otherwise it clamps to the clip.
    /// Bones without a track keep their bind transform.
    ///
    /// Allocates a fresh pose; hot loops should keep a [`ClipSampler`] and
    /// use [`ClipSampler::sample_into`] with a reused output instead.
    pub fn sample(&self, skeleton: &Skeleton, time: f32, looping: bool) -> LocalPose {
        let mut sampler = ClipSampler::new();
        let mut out = LocalPose { bones: Vec::new() };
        sampler.sample_into(self, skeleton, time, looping, &mut out);
        out
    }
}

/// Stateful clip sampler (F7-06): caches the current key segment per bone
/// (cursor = the `partition_point` result) plus an outdated bitmask, and
/// reuses caller output buffers — steady-state playback allocates nothing.
///
/// Results are bitwise identical to [`AnimationClip::sample`]: the cursor
/// always selects the same segment the binary search would, and segment
/// interpolation goes through the shared [`segment_transform`] formula.
/// Forward playback advances cursors amortized O(1) per track; seeks
/// (backward jumps, clip/skeleton change) invalidate via the bitmask and
/// fall back to one binary search per track.
///
/// The sampler assumes the clip is not mutated while in use (identity is
/// tracked by address); create a new sampler or switch clips by passing a
/// different clip (detected automatically).
#[derive(Clone, Debug, Default)]
pub struct ClipSampler {
    /// Per-bone segment cursor (`partition_point` result cache).
    cursors: Vec<usize>,
    /// Outdated bits over bones, `u64` words.
    outdated: Vec<u64>,
    /// Morph-weight segment cursor.
    morph_cursor: usize,
    morph_outdated: bool,
    /// Address of the clip the cursors belong to (0 = none yet).
    clip_id: usize,
}

impl ClipSampler {
    /// Creates an empty sampler (all cursors outdated).
    pub fn new() -> Self {
        Self::default()
    }

    fn reset(&mut self, clip_id: usize, bone_count: usize) {
        self.clip_id = clip_id;
        self.cursors.clear();
        self.cursors.resize(bone_count, 0);
        self.outdated = vec![u64::MAX; bone_count.div_ceil(64)];
        self.morph_cursor = 0;
        self.morph_outdated = true;
    }

    fn outdated_bit(&self, bone: usize) -> bool {
        self.outdated
            .get(bone / 64)
            .is_some_and(|word| word & (1u64 << (bone % 64)) != 0)
    }

    fn clear_outdated(&mut self, bone: usize) {
        if let Some(word) = self.outdated.get_mut(bone / 64) {
            *word &= !(1u64 << (bone % 64));
        }
    }

    /// Samples `clip` at `time` into `out` (reusing its buffer capacity).
    pub fn sample_into(
        &mut self,
        clip: &AnimationClip,
        skeleton: &Skeleton,
        time: f32,
        looping: bool,
        out: &mut LocalPose,
    ) {
        let t = wrap_time(clip.duration, time, looping);
        let clip_id = std::ptr::from_ref(clip) as usize;
        if clip_id != self.clip_id || self.cursors.len() != skeleton.len() {
            self.reset(clip_id, skeleton.len());
        }
        out.bones.clear();
        for (i, bone) in skeleton.bones.iter().enumerate() {
            match clip.tracks.get(&bone.name) {
                Some(keys) if !keys.is_empty() => {
                    out.bones.push(self.sample_track(i, keys, t));
                }
                _ => out.bones.push(BoneTransform::from_mat4(bone.bind_pose)),
            }
        }
    }

    fn sample_track(&mut self, bone: usize, keys: &[Keyframe], t: f32) -> BoneTransform {
        let mut cursor = self.cursors[bone];
        let valid = !self.outdated_bit(bone)
            && cursor <= keys.len()
            && (cursor == 0 || keys[cursor - 1].time <= t)
            && (cursor == keys.len() || keys[cursor].time > t);
        if valid {
            while cursor < keys.len() && keys[cursor].time <= t {
                cursor += 1;
            }
        } else {
            cursor = keys.partition_point(|k| k.time <= t);
            self.clear_outdated(bone);
        }
        self.cursors[bone] = cursor;
        segment_transform(keys, cursor, t)
    }

    /// Samples morph weights at `time` into `out` (reusing its capacity),
    /// with the same cursor caching as [`Self::sample_into`].
    pub fn sample_morph_weights_into(
        &mut self,
        clip: &AnimationClip,
        time: f32,
        looping: bool,
        count: usize,
        out: &mut Vec<f32>,
    ) {
        out.clear();
        out.resize(count, 0.0);
        let keys = &clip.morph_weights;
        if keys.is_empty() {
            return;
        }
        let clip_id = std::ptr::from_ref(clip) as usize;
        if clip_id != self.clip_id {
            self.clip_id = clip_id;
            self.morph_cursor = 0;
            self.morph_outdated = true;
            // Bone cursors from a previous clip are stale too.
            self.outdated.iter_mut().for_each(|w| *w = u64::MAX);
        }
        let t = wrap_time(clip.duration, time, looping);
        let mut cursor = self.morph_cursor;
        let valid = !self.morph_outdated
            && cursor <= keys.len()
            && (cursor == 0 || keys[cursor - 1].0 <= t)
            && (cursor == keys.len() || keys[cursor].0 > t);
        if valid {
            while cursor < keys.len() && keys[cursor].0 <= t {
                cursor += 1;
            }
        } else {
            cursor = keys.partition_point(|k| k.0 <= t);
            self.morph_outdated = false;
        }
        self.morph_cursor = cursor;
        if cursor == 0 {
            copy_padded(&keys[0].1, out);
            return;
        }
        if cursor >= keys.len() {
            copy_padded(&keys[keys.len() - 1].1, out);
            return;
        }
        let (a, b) = (&keys[cursor - 1], &keys[cursor]);
        let s = ((t - a.0) / (b.0 - a.0).max(f32::EPSILON)).clamp(0.0, 1.0);
        for i in 0..count {
            let wa = a.1.get(i).copied().unwrap_or(0.0);
            let wb = b.1.get(i).copied().unwrap_or(0.0);
            out[i] = wa + (wb - wa) * s;
        }
    }
}

/// The shared time rules of [`AnimationClip::sample`]: wrap when looping.
fn wrap_time(duration: f32, time: f32, looping: bool) -> f32 {
    if looping && duration > f32::EPSILON {
        time.rem_euclid(duration)
    } else {
        time.clamp(0.0, duration.max(0.0))
    }
}

/// Copies `values` into `out` (already sized), padding with 0.
fn copy_padded(values: &[f32], out: &mut [f32]) {
    for (dst, src) in out.iter_mut().zip(values.iter()) {
        *dst = *src;
    }
}

/// Pushes the names of `clip` events crossed by a playback move from time
/// `from` to time `to` (seconds) into `out` (F7-04). Crossing is
/// `(from, to]`; when `wrapped`, the move continues at clip start, adding
/// `(duration, …]` then `[0, to]` segments in playback order. Backward
/// moves (`to < from` without wrap) emit nothing (v1: forward only).
pub(crate) fn crossed_clip_events(
    clip: &AnimationClip,
    from: f32,
    to: f32,
    wrapped: bool,
    out: &mut Vec<String>,
) {
    if clip.events.is_empty() || clip.duration <= f32::EPSILON {
        return;
    }
    if wrapped {
        for event in &clip.events {
            if event.time > from && event.time <= clip.duration {
                out.push(event.name.clone());
            }
        }
        for event in &clip.events {
            if event.time <= to {
                out.push(event.name.clone());
            }
        }
    } else {
        for event in &clip.events {
            if event.time > from && event.time <= to {
                out.push(event.name.clone());
            }
        }
    }
}

/// Interpolates the segment ending at key index `next` (the
/// `partition_point` result for time `t`): the single formula both the
/// allocating `sample` and the cursor sampler use, so their results agree
/// bitwise.
fn segment_transform(keys: &[Keyframe], next: usize, t: f32) -> BoneTransform {
    if next == 0 {
        return keys[0].transform();
    }
    if next >= keys.len() {
        return keys[keys.len() - 1].transform();
    }
    let (a, b) = (&keys[next - 1], &keys[next]);
    let span = (b.time - a.time).max(f32::EPSILON);
    a.transform()
        .lerp(b.transform(), ((t - a.time) / span).clamp(0.0, 1.0))
}

/// Model-space bone matrices.
#[derive(Clone, Debug)]
pub struct Pose {
    /// Model-space matrix of every bone, in skeleton order.
    pub bone_transforms: Vec<Mat4>,
}

impl Pose {
    /// A pose where every bone matrix is the identity.
    pub fn identity(bone_count: usize) -> Self {
        Self {
            bone_transforms: vec![Mat4::IDENTITY; bone_count],
        }
    }

    /// Computes model-space matrices from local transforms by walking the hierarchy.
    pub fn from_local(skeleton: &Skeleton, local: &LocalPose) -> Self {
        Self {
            bone_transforms: skeleton.global_matrices(local),
        }
    }

    /// Skinning matrices (`model_space * inv_bind`) that move bind-pose vertices to this pose.
    /// Skin matrices into a caller-owned buffer (cleared first), so per-frame
    /// callers reuse one allocation (F12-06).
    pub fn skin_matrices_into(&self, skeleton: &Skeleton, out: &mut Vec<Mat4>) {
        out.clear();
        out.extend(
            self.bone_transforms
                .iter()
                .zip(&skeleton.bones)
                .map(|(global, bone)| *global * bone.inv_bind),
        );
    }

    /// Allocating wrapper around [`skin_matrices_into`](Self::skin_matrices_into).
    pub fn skin_matrices(&self, skeleton: &Skeleton) -> Vec<Mat4> {
        let mut out = Vec::new();
        self.skin_matrices_into(skeleton, &mut out);
        out
    }
}

/// Component linking an entity to a skeleton and a clip by name.
#[derive(Clone, Debug)]
pub struct SkinnedMesh {
    /// Index of the skeleton.
    pub skeleton: usize,
    /// Name of the clip being played.
    pub clip: String,
    /// Playback position in seconds.
    pub time: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two_bone() -> Skeleton {
        Skeleton::from_local_bind(vec![
            ("root".into(), None, Mat4::IDENTITY),
            ("tip".into(), Some(0), Mat4::from_translation(Vec3::Y)),
        ])
    }

    fn key(time: f32, rotation: Quat) -> Keyframe {
        Keyframe {
            time,
            translation: Vec3::Y,
            rotation,
            scale: Vec3::ONE,
        }
    }

    #[test]
    fn bind_pose_has_identity_skinning() {
        let skeleton = two_bone();
        let pose = Pose::from_local(&skeleton, &skeleton.bind_local_pose());
        for m in pose.skin_matrices(&skeleton) {
            assert!(m.abs_diff_eq(Mat4::IDENTITY, 1.0e-5));
        }
    }

    #[test]
    fn child_follows_parent_rotation() {
        let skeleton = two_bone();
        let mut local = skeleton.bind_local_pose();
        local.bones[0].rotation = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let globals = skeleton.global_matrices(&local);
        let tip = globals[1].transform_point3(Vec3::ZERO);
        assert!(
            (tip - Vec3::new(-1.0, 0.0, 0.0)).length() < 1.0e-5,
            "tip at {tip:?}"
        );
    }

    #[test]
    fn global_matrices_accept_children_listed_before_parents() {
        let skeleton = Skeleton::from_local_bind(vec![
            ("tip".into(), Some(1), Mat4::from_translation(Vec3::Y)),
            ("root".into(), None, Mat4::from_translation(Vec3::X)),
        ]);
        let globals = skeleton.global_matrices(&skeleton.bind_local_pose());
        assert!(
            (globals[0].transform_point3(Vec3::ZERO) - Vec3::new(1.0, 1.0, 0.0)).length() < 1.0e-5
        );
    }

    #[test]
    fn parent_cycle_terminates() {
        let skeleton = Skeleton::from_local_bind(vec![
            ("a".into(), Some(1), Mat4::IDENTITY),
            ("b".into(), Some(0), Mat4::IDENTITY),
        ]);
        assert_eq!(
            skeleton.global_matrices(&skeleton.bind_local_pose()).len(),
            2
        );
    }

    #[test]
    fn clip_interpolates_between_keys_and_loops() {
        let skeleton = two_bone();
        let mut clip = AnimationClip {
            name: "c".into(),
            duration: 2.0,
            ..Default::default()
        };
        // 1.2 rad total: stays on the short arc, so the midpoint is unambiguous.
        clip.tracks.insert(
            "root".into(),
            vec![
                key(0.0, Quat::IDENTITY),
                key(2.0, Quat::from_rotation_z(1.2)),
            ],
        );
        let mid = clip.sample(&skeleton, 1.0, false).bones[0].rotation;
        assert!(mid.abs_diff_eq(Quat::from_rotation_z(0.6), 1.0e-4));
        let wrapped = clip.sample(&skeleton, 3.0, true).bones[0].rotation;
        assert!(wrapped.abs_diff_eq(mid, 1.0e-4), "t=3 wraps to t=1");
        let clamped = clip.sample(&skeleton, 9.0, false).bones[0].rotation;
        assert!(clamped.abs_diff_eq(Quat::from_rotation_z(1.2), 1.0e-4));
    }

    #[test]
    fn untracked_bones_keep_bind_pose() {
        let skeleton = two_bone();
        let clip = AnimationClip {
            name: "empty".into(),
            duration: 1.0,
            ..Default::default()
        };
        assert_eq!(
            clip.sample(&skeleton, 0.5, true),
            skeleton.bind_local_pose()
        );
    }

    #[test]
    fn blend_halfway_mixes_rotations() {
        let skeleton = two_bone();
        let a = skeleton.bind_local_pose();
        let mut b = a.clone();
        b.bones[0].rotation = Quat::from_rotation_z(1.0);
        let mid = a.blend(&b, 0.5);
        assert!(
            mid.bones[0]
                .rotation
                .abs_diff_eq(Quat::from_rotation_z(0.5), 1.0e-5)
        );
    }

    fn bone_bits(b: &BoneTransform) -> (u32, u32, u32, u32, u32, u32, u32, u32, u32, u32) {
        (
            b.translation.x.to_bits(),
            b.translation.y.to_bits(),
            b.translation.z.to_bits(),
            b.rotation.x.to_bits(),
            b.rotation.y.to_bits(),
            b.rotation.z.to_bits(),
            b.rotation.w.to_bits(),
            b.scale.x.to_bits(),
            b.scale.y.to_bits(),
            b.scale.z.to_bits(),
        )
    }

    #[test]
    fn sampler_cursor_matches_sample_bitwise_including_seeks() {
        // 32-bone chain, dense keys; sweep forward, then seek backward and
        // random-access: the cached sampler must equal `sample` bit for bit.
        let bones: Vec<(String, Option<usize>, Mat4)> = (0..32u32)
            .map(|i| {
                (
                    format!("bone{i}"),
                    (i as usize).checked_sub(1),
                    Mat4::from_translation(Vec3::new(0.0, 0.1, 0.0)),
                )
            })
            .collect();
        let skeleton = Skeleton::from_local_bind(bones);
        let mut clip = AnimationClip {
            name: "sweep".into(),
            duration: 2.0,
            ..Default::default()
        };
        for i in 0..32 {
            let keys = (0..61)
                .map(|k| {
                    let t = k as f32 * 2.0 / 60.0;
                    Keyframe {
                        time: t,
                        translation: Vec3::new(
                            (t * (1.0 + i as f32 * 0.1)).sin(),
                            0.1,
                            (t * 2.0 + i as f32).cos() * 0.05,
                        ),
                        rotation: Quat::from_rotation_z(t * 0.7 + i as f32 * 0.03),
                        scale: Vec3::splat(1.0 + 0.01 * t * i as f32),
                    }
                })
                .collect();
            clip.tracks.insert(format!("bone{i}"), keys);
        }
        clip.morph_weights = (0..20)
            .map(|k| {
                let t = k as f32 * 0.1;
                (t, vec![t, t * 0.5, 1.0 - t * 0.25])
            })
            .collect();

        let mut sampler = ClipSampler::new();
        let mut out = LocalPose { bones: Vec::new() };
        let mut morph_out: Vec<f32> = Vec::new();
        // Forward sweep, then backward seek, then a pseudo-random order.
        let mut times: Vec<f32> = (0..=120).map(|i| i as f32 * 2.0 / 120.0).collect();
        times.extend((0..60).map(|i| 2.0 - i as f32 * 2.0 / 60.0));
        times.extend([0.0, 2.0, 0.333, 1.999, 0.5, 0.5, 2.5, -0.25]);
        for &t in &times {
            for looping in [true, false] {
                sampler.sample_into(&clip, &skeleton, t, looping, &mut out);
                let expected = clip.sample(&skeleton, t, looping);
                assert_eq!(out.bones.len(), expected.bones.len());
                for (got, want) in out.bones.iter().zip(&expected.bones) {
                    assert_eq!(bone_bits(got), bone_bits(want), "t={t} looping={looping}");
                }
                sampler.sample_morph_weights_into(&clip, t, looping, 4, &mut morph_out);
                let want_morph = clip.sample_morph_weights(t, looping, 4);
                assert_eq!(morph_out.len(), want_morph.len());
                for (g, w) in morph_out.iter().zip(&want_morph) {
                    assert_eq!(g.to_bits(), w.to_bits(), "morph t={t} looping={looping}");
                }
            }
        }
    }
}
