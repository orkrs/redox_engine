//! Animation graph: parameters, state machines with timed transitions, 1D blend trees with phase
//! sync, masked layers, root motion and state-enter events.
//!
//! A graph is plain data ([`AnimGraph`], serde-friendly, built in code or loaded from a file).
//! A [`GraphPlayer`] owns the runtime state (parameters, current states, transitions in
//! progress) and turns it into a [`LocalPose`] each frame. Pose evaluation reads clips from the
//! model, so one graph can drive any skeleton whose clips it names by index.
//!
//! * **States** play a [`Motion`]: one clip, or a blend tree that mixes clips by a float parameter.
//!   Clips of a blend tree share one normalised phase, so footsteps stay in sync.
//! * **Transitions** fire when all their [`Condition`]s hold (and an optional exit time has been
//!   reached) and cross-fade over a duration.
//! * **Layers** are extra state machines blended over the base one, optionally limited to some
//!   bones (and their children) by a mask: an upper-body attack over a running lower body.
//! * **Root motion**: the horizontal movement of the root bone is removed from the pose and
//!   returned as a per-frame delta for the gameplay code to apply to the character.

use std::collections::HashMap;

use redox_math::Vec3;
use serde::{Deserialize, Serialize};

use crate::{AnimationClip, BoneTransform, LocalPose, Skeleton};

/// Value of a named graph parameter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ParamValue {
    /// A number (speed, direction, ...).
    Float(f32),
    /// An on/off switch (grounded, aiming, ...).
    Bool(bool),
    /// A one-shot signal that is cleared when a transition consumes it.
    Trigger(bool),
}

/// Named parameters that conditions and blend trees read.
#[derive(Clone, Debug, Default)]
pub struct Params {
    values: HashMap<String, ParamValue>,
}

impl Params {
    /// Sets a float parameter.
    pub fn set_float(&mut self, name: &str, value: f32) {
        self.values.insert(name.into(), ParamValue::Float(value));
    }

    /// Sets a bool parameter.
    pub fn set_bool(&mut self, name: &str, value: bool) {
        self.values.insert(name.into(), ParamValue::Bool(value));
    }

    /// Raises a trigger; the first transition that waits for it clears it.
    pub fn trigger(&mut self, name: &str) {
        self.values.insert(name.into(), ParamValue::Trigger(true));
    }

    /// A float parameter (0 when missing or of another kind).
    pub fn float(&self, name: &str) -> f32 {
        match self.values.get(name) {
            Some(ParamValue::Float(v)) => *v,
            _ => 0.0,
        }
    }

    /// A bool parameter (false when missing or of another kind).
    pub fn bool(&self, name: &str) -> bool {
        matches!(self.values.get(name), Some(ParamValue::Bool(true)))
    }

    fn triggered(&self, name: &str) -> bool {
        matches!(self.values.get(name), Some(ParamValue::Trigger(true)))
    }

    fn clear_trigger(&mut self, name: &str) {
        if let Some(ParamValue::Trigger(on)) = self.values.get_mut(name) {
            *on = false;
        }
    }
}

/// What a state plays.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Motion {
    /// One clip, by index into the model's clips.
    Clip(usize),
    /// Clips mixed by a float parameter. `entries` are `(threshold, clip)` sorted by threshold.
    Blend1D {
        /// Parameter that selects the mix.
        param: String,
        /// `(threshold, clip index)` pairs, ascending.
        entries: Vec<(f32, usize)>,
    },
    /// Clips mixed bilinearly over two float parameters (F7-03): direction
    /// (x, typically -1..1) by speed (y, typically 0..1).
    BlendSpace2D {
        /// Parameter for the horizontal axis.
        x_param: String,
        /// Parameter for the vertical axis.
        y_param: String,
        /// Ascending x coordinates of the grid columns.
        xs: Vec<f32>,
        /// Ascending y coordinates of the grid rows.
        ys: Vec<f32>,
        /// Clip indices in row-major `[iy][ix]` order; length is
        /// `xs.len() * ys.len()` (validated, missing entries bind-pose).
        clips: Vec<usize>,
    },
}

/// How a layer combines with the accumulated pose below it (F7-04).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LayerBlend {
    /// Absolute pose lerp towards the layer pose (the historical behavior).
    #[default]
    Replace,
    /// Delta over the bind pose added on top: at weight 1 on a bind-pose
    /// base the result is exactly the layer pose, and removing the layer
    /// returns the base untouched (no drift accumulation).
    Additive,
}

/// Comparison used by a float condition.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Compare {
    /// Parameter is greater than the value.
    Greater,
    /// Parameter is less than the value.
    Less,
}

/// A requirement of a transition.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Condition {
    /// Float parameter compared with a value.
    Float {
        /// Parameter name.
        param: String,
        /// How to compare.
        compare: Compare,
        /// Value to compare with.
        value: f32,
    },
    /// Bool parameter equals a value.
    Bool {
        /// Parameter name.
        param: String,
        /// Required value.
        value: bool,
    },
    /// Trigger parameter is raised (it is cleared when the transition fires).
    Trigger {
        /// Parameter name.
        param: String,
    },
}

/// One state of a machine.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StateDef {
    /// Name (reported in enter events).
    pub name: String,
    /// What the state plays.
    pub motion: Motion,
    /// Playback speed multiplier.
    pub speed: f32,
    /// Whether the phase wraps; a one-shot stops on its last frame.
    pub looping: bool,
}

impl StateDef {
    /// A looping state at normal speed.
    pub fn new(name: &str, motion: Motion) -> Self {
        Self {
            name: name.into(),
            motion,
            speed: 1.0,
            looping: true,
        }
    }

    /// A state that plays once and holds its last frame.
    pub fn one_shot(name: &str, motion: Motion) -> Self {
        Self {
            looping: false,
            ..Self::new(name, motion)
        }
    }
}

/// A switch from one state to another.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TransitionDef {
    /// Source state, or `None` to leave from any state.
    pub from: Option<usize>,
    /// Target state.
    pub to: usize,
    /// All of these must hold.
    pub conditions: Vec<Condition>,
    /// Cross-fade length in seconds (0 = instant).
    pub duration: f32,
    /// Normalised phase (0..1) the source must have reached; `None` = any time.
    pub exit_time: Option<f32>,
}

/// One state machine blended into the result.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LayerDef {
    /// States.
    pub states: Vec<StateDef>,
    /// Transitions between them.
    pub transitions: Vec<TransitionDef>,
    /// State the layer starts in.
    pub entry: usize,
    /// Blend weight over the layers below (0..1).
    pub weight: f32,
    /// Bone names (with their children) the layer drives; `None` = the whole skeleton.
    pub mask: Option<Vec<String>>,
    /// How this layer combines with the accumulation below (F7-04).
    #[serde(default)]
    pub blend: LayerBlend,
}

/// A complete graph. Layer 0 is the base layer and the only one that produces root motion.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AnimGraph {
    /// Layers, base first.
    pub layers: Vec<LayerDef>,
    /// Index of the root bone whose horizontal movement becomes root motion (`None` = off).
    pub root_bone: Option<usize>,
}

/// Movement taken out of the animation this frame, to be applied to the character.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RootMotion {
    /// Horizontal displacement (x, z; y is always 0) in the root bone's parent space.
    pub translation: Vec3,
}

/// Result of one [`GraphPlayer::update`].
#[derive(Clone, Debug)]
pub struct GraphOutput {
    /// The pose to skin.
    pub pose: LocalPose,
    /// Movement removed from the root bone.
    pub root_motion: RootMotion,
    /// Names of states entered this frame (a transition counts when it starts).
    pub events: Vec<String>,
}

#[derive(Clone, Debug)]
struct Fade {
    to: usize,
    to_phase: f32,
    elapsed: f32,
    duration: f32,
}

#[derive(Clone, Debug)]
struct LayerState {
    current: usize,
    phase: f32,
    fade: Option<Fade>,
    bone_weights: Vec<f32>,
}

/// Runtime of an [`AnimGraph`].
#[derive(Clone, Debug)]
pub struct GraphPlayer {
    graph: AnimGraph,
    /// Parameters the game sets each frame.
    pub params: Params,
    layers: Vec<LayerState>,
    events: Vec<String>,
    /// Bind pose cached at construction, the additive layers' reference (F7-04).
    bind_pose: LocalPose,
}

fn motion_duration(motion: &Motion, params: &Params, clips: &[AnimationClip]) -> f32 {
    let clip_len = |i: usize| clips.get(i).map_or(0.0, |c| c.duration);
    match motion {
        Motion::Clip(i) => clip_len(*i),
        Motion::Blend1D { param, entries } => {
            let (a, b, t) = blend_pair(entries, params.float(param));
            clip_len(a) + (clip_len(b) - clip_len(a)) * t
        }
        Motion::BlendSpace2D {
            x_param,
            y_param,
            xs,
            ys,
            clips: grid,
        } => {
            let corners =
                blend_space_corners(xs, ys, grid, params.float(x_param), params.float(y_param));
            corners.iter().map(|(index, w)| clip_len(*index) * w).sum()
        }
    }
}

/// Segment `(index_lo, index_hi, t)` of `value` over ascending `axis`
/// coordinates (clamped at both ends), for blend-space sampling.
fn axis_segment(axis: &[f32], value: f32) -> (usize, usize, f32) {
    match axis.len() {
        0 | 1 => (0, 0, 0.0),
        _ => {
            let next = axis.partition_point(|x| *x <= value);
            if next == 0 {
                (0, 0, 0.0)
            } else if next >= axis.len() {
                let last = axis.len() - 1;
                (last, last, 0.0)
            } else {
                let t0 = axis[next - 1];
                let t1 = axis[next];
                (
                    next - 1,
                    next,
                    ((value - t0) / (t1 - t0).max(f32::EPSILON)).clamp(0.0, 1.0),
                )
            }
        }
    }
}

/// Bilinear corners of a blend space: `[(clip index, weight); 4]` in
/// `(x0,y0), (x1,y0), (x0,y1), (x1,y1)` order. Out-of-grid entries read as
/// `usize::MAX` (bind pose via `sample_clip`'s fallback).
fn blend_space_corners(
    xs: &[f32],
    ys: &[f32],
    grid: &[usize],
    x: f32,
    y: f32,
) -> [(usize, f32); 4] {
    let (x0, x1, u) = axis_segment(xs, x);
    let (y0, y1, v) = axis_segment(ys, y);
    let at = |ix: usize, iy: usize| grid.get(iy * xs.len() + ix).copied().unwrap_or(usize::MAX);
    [
        (at(x0, y0), (1.0 - u) * (1.0 - v)),
        (at(x1, y0), u * (1.0 - v)),
        (at(x0, y1), (1.0 - u) * v),
        (at(x1, y1), u * v),
    ]
}

/// The two clips around `value` and the weight of the second.
fn blend_pair(entries: &[(f32, usize)], value: f32) -> (usize, usize, f32) {
    match entries {
        [] => (usize::MAX, usize::MAX, 0.0),
        [only] => (only.1, only.1, 0.0),
        _ => {
            let next = entries.partition_point(|(threshold, _)| *threshold <= value);
            if next == 0 {
                (entries[0].1, entries[0].1, 0.0)
            } else if next >= entries.len() {
                let last = entries[entries.len() - 1].1;
                (last, last, 0.0)
            } else {
                let (t0, c0) = entries[next - 1];
                let (t1, c1) = entries[next];
                (
                    c0,
                    c1,
                    ((value - t0) / (t1 - t0).max(f32::EPSILON)).clamp(0.0, 1.0),
                )
            }
        }
    }
}

fn sample_clip(
    clips: &[AnimationClip],
    index: usize,
    skeleton: &Skeleton,
    phase: f32,
    looping: bool,
) -> LocalPose {
    match clips.get(index) {
        Some(clip) => clip.sample(skeleton, phase * clip.duration, looping),
        None => skeleton.bind_local_pose(),
    }
}

fn sample_motion(
    motion: &Motion,
    params: &Params,
    clips: &[AnimationClip],
    skeleton: &Skeleton,
    phase: f32,
    looping: bool,
) -> LocalPose {
    match motion {
        Motion::Clip(i) => sample_clip(clips, *i, skeleton, phase, looping),
        Motion::Blend1D { param, entries } => {
            let (a, b, t) = blend_pair(entries, params.float(param));
            let pose_a = sample_clip(clips, a, skeleton, phase, looping);
            if t <= 0.0 || a == b {
                pose_a
            } else {
                pose_a.blend(&sample_clip(clips, b, skeleton, phase, looping), t)
            }
        }
        Motion::BlendSpace2D {
            x_param,
            y_param,
            xs,
            ys,
            clips: grid,
        } => {
            let corners =
                blend_space_corners(xs, ys, grid, params.float(x_param), params.float(y_param));
            // Bilinear via nested blends (slerp chain): bottom row, top row, then across.
            let blend2 = |a: usize, b: usize, t: f32| {
                let pose_a = sample_clip(clips, a, skeleton, phase, looping);
                if t <= 0.0 || a == b {
                    pose_a
                } else {
                    pose_a.blend(&sample_clip(clips, b, skeleton, phase, looping), t)
                }
            };
            let (_c00, w00) = corners[0];
            let (_c10, w10) = corners[1];
            let (_c01, w01) = corners[2];
            let (_c11, _w11) = corners[3];
            let u = if w00 + w10 > f32::EPSILON {
                w10 / (w00 + w10)
            } else {
                0.0
            };
            let v = if w00 + w01 > f32::EPSILON {
                w01 / (w00 + w01)
            } else {
                0.0
            };
            let bottom = blend2(corners[0].0, corners[1].0, u);
            let top = blend2(corners[2].0, corners[3].0, u);
            if v <= 0.0 || (corners[2].0 == corners[0].0 && corners[3].0 == corners[1].0) {
                bottom
            } else {
                bottom.blend(&top, v)
            }
        }
    }
}

/// Horizontal root position of a motion at `phase`.
fn root_position(
    motion: &Motion,
    params: &Params,
    clips: &[AnimationClip],
    skeleton: &Skeleton,
    root: usize,
    phase: f32,
    looping: bool,
) -> Vec3 {
    let pose = sample_motion(motion, params, clips, skeleton, phase, looping);
    pose.bones.get(root).map_or(Vec3::ZERO, |b| {
        Vec3::new(b.translation.x, 0.0, b.translation.z)
    })
}

/// Root displacement of a motion between two phases (handles a loop wrap).
#[allow(clippy::too_many_arguments)]
fn root_delta(
    state: &StateDef,
    params: &Params,
    clips: &[AnimationClip],
    skeleton: &Skeleton,
    root: usize,
    from: f32,
    to: f32,
    wrapped: bool,
) -> Vec3 {
    let at = |phase, looping| {
        root_position(&state.motion, params, clips, skeleton, root, phase, looping)
    };
    if wrapped {
        // The end of the clip is sampled without looping: with it, phase 1.0 would be the start.
        (at(1.0, false) - at(from, state.looping))
            + (at(to, state.looping) - at(0.0, state.looping))
    } else {
        at(to, state.looping) - at(from, state.looping)
    }
}

impl GraphPlayer {
    /// Starts every layer in its entry state.
    pub fn new(graph: AnimGraph, skeleton: &Skeleton) -> Self {
        let layers = graph
            .layers
            .iter()
            .map(|layer| LayerState {
                current: layer.entry,
                phase: 0.0,
                fade: None,
                bone_weights: mask_weights(layer, skeleton),
            })
            .collect();
        let events = graph
            .layers
            .iter()
            .filter_map(|l| l.states.get(l.entry).map(|s| s.name.clone()))
            .collect();
        Self {
            graph,
            params: Params::default(),
            layers,
            events,
            bind_pose: skeleton.bind_local_pose(),
        }
    }

    /// Name of the state a layer is in (the target while a fade is running).
    pub fn state_name(&self, layer: usize) -> Option<&str> {
        let state = self.layers.get(layer)?;
        let index = state.fade.as_ref().map_or(state.current, |f| f.to);
        self.graph
            .layers
            .get(layer)?
            .states
            .get(index)
            .map(|s| s.name.as_str())
    }

    /// Whether a layer is cross-fading between two states.
    pub fn is_fading(&self, layer: usize) -> bool {
        self.layers.get(layer).is_some_and(|l| l.fade.is_some())
    }

    /// Sets a layer's blend weight (0..1).
    pub fn set_layer_weight(&mut self, layer: usize, weight: f32) {
        if let Some(def) = self.graph.layers.get_mut(layer) {
            def.weight = weight.clamp(0.0, 1.0);
        }
    }

    /// Advances every layer by `dt` and returns the blended pose.
    pub fn update(&mut self, dt: f32, skeleton: &Skeleton, clips: &[AnimationClip]) -> GraphOutput {
        let mut events = std::mem::take(&mut self.events);
        let mut result: Option<LocalPose> = None;
        let mut root_motion = RootMotion::default();

        for index in 0..self.layers.len() {
            let (pose, delta) = self.update_layer(index, dt, skeleton, clips, &mut events);
            if index == 0 {
                root_motion.translation = delta;
            }
            let def = &self.graph.layers[index];
            result = Some(match result {
                None => pose,
                Some(base) if def.blend == LayerBlend::Additive => blend_additive(
                    &base,
                    &pose,
                    def.weight,
                    &self.layers[index].bone_weights,
                    &self.bind_pose,
                ),
                Some(base) => {
                    blend_masked(&base, &pose, def.weight, &self.layers[index].bone_weights)
                }
            });
        }

        let mut pose = result.unwrap_or_else(|| skeleton.bind_local_pose());
        if let Some(root) = self.graph.root_bone
            && let (Some(bone), Some(bind)) = (pose.bones.get_mut(root), skeleton.bones.get(root))
        {
            let bind = BoneTransform::from_mat4(bind.bind_pose);
            bone.translation.x = bind.translation.x;
            bone.translation.z = bind.translation.z;
        }
        GraphOutput {
            pose,
            root_motion,
            events,
        }
    }

    fn update_layer(
        &mut self,
        index: usize,
        dt: f32,
        skeleton: &Skeleton,
        clips: &[AnimationClip],
        events: &mut Vec<String>,
    ) -> (LocalPose, Vec3) {
        self.try_start_transition(index, events);

        let def = &self.graph.layers[index];
        let root = if index == 0 {
            self.graph.root_bone
        } else {
            None
        };
        let state = &mut self.layers[index];
        let params = &self.params;

        let advance = |state_def: &StateDef, phase: f32| -> (f32, bool) {
            let duration = motion_duration(&state_def.motion, params, clips).max(f32::EPSILON);
            let next = phase + dt * state_def.speed / duration;
            if state_def.looping {
                (next.rem_euclid(1.0), next >= 1.0)
            } else {
                (next.min(1.0), false)
            }
        };

        let Some(current_def) = def.states.get(state.current) else {
            return (skeleton.bind_local_pose(), Vec3::ZERO);
        };
        let from_phase = state.phase;
        let (new_phase, wrapped) = advance(current_def, from_phase);
        state.phase = new_phase;
        // F7-04: clip events crossed this advance (Clip motions only in v1).
        if let Motion::Clip(clip_index) = &current_def.motion
            && let Some(clip) = clips.get(*clip_index)
        {
            let duration = clip.duration;
            crate::skeleton::crossed_clip_events(
                clip,
                from_phase * duration,
                new_phase * duration,
                wrapped,
                events,
            );
        }
        let mut delta = root.map_or(Vec3::ZERO, |r| {
            root_delta(
                current_def,
                params,
                clips,
                skeleton,
                r,
                from_phase,
                new_phase,
                wrapped,
            )
        });
        let current_pose = sample_motion(
            &current_def.motion,
            params,
            clips,
            skeleton,
            new_phase,
            current_def.looping,
        );

        let Some(fade) = state.fade.as_mut() else {
            return (current_pose, delta);
        };
        let Some(target_def) = def.states.get(fade.to) else {
            state.fade = None;
            return (current_pose, delta);
        };
        let target_from = fade.to_phase;
        let (target_phase, target_wrapped) = advance(target_def, target_from);
        fade.to_phase = target_phase;
        if let Motion::Clip(clip_index) = &target_def.motion
            && let Some(clip) = clips.get(*clip_index)
        {
            let duration = clip.duration;
            crate::skeleton::crossed_clip_events(
                clip,
                target_from * duration,
                target_phase * duration,
                target_wrapped,
                events,
            );
        }
        fade.elapsed += dt;
        let weight = if fade.duration <= f32::EPSILON {
            1.0
        } else {
            (fade.elapsed / fade.duration).clamp(0.0, 1.0)
        };
        let target_pose = sample_motion(
            &target_def.motion,
            params,
            clips,
            skeleton,
            target_phase,
            target_def.looping,
        );
        if let Some(r) = root {
            let target_delta = root_delta(
                target_def,
                params,
                clips,
                skeleton,
                r,
                target_from,
                target_phase,
                target_wrapped,
            );
            delta = delta.lerp(target_delta, weight);
        }
        let pose = current_pose.blend(&target_pose, weight);
        if weight >= 1.0 {
            state.current = fade.to;
            state.phase = fade.to_phase;
            state.fade = None;
        }
        (pose, delta)
    }

    fn try_start_transition(&mut self, index: usize, events: &mut Vec<String>) {
        if self.layers[index].fade.is_some() {
            return;
        }
        let def = &self.graph.layers[index];
        let current = self.layers[index].current;
        let phase = self.layers[index].phase;
        let looping = def.states.get(current).is_some_and(|s| s.looping);
        let chosen = def.transitions.iter().find(|t| {
            t.to != current
                && t.from.is_none_or(|from| from == current)
                && t.exit_time
                    .is_none_or(|exit| phase >= exit || (!looping && phase >= 1.0 - f32::EPSILON))
                && t.conditions.iter().all(|c| self.holds(c))
        });
        let Some(transition) = chosen else {
            return;
        };
        for condition in &transition.conditions {
            if let Condition::Trigger { param } = condition {
                self.params.clear_trigger(param);
            }
        }
        if let Some(target) = def.states.get(transition.to) {
            events.push(target.name.clone());
        }
        let (to, duration) = (transition.to, transition.duration.max(0.0));
        self.layers[index].fade = Some(Fade {
            to,
            to_phase: 0.0,
            elapsed: 0.0,
            duration,
        });
    }

    fn holds(&self, condition: &Condition) -> bool {
        match condition {
            Condition::Float {
                param,
                compare,
                value,
            } => {
                let v = self.params.float(param);
                match compare {
                    Compare::Greater => v > *value,
                    Compare::Less => v < *value,
                }
            }
            Condition::Bool { param, value } => self.params.bool(param) == *value,
            Condition::Trigger { param } => self.params.triggered(param),
        }
    }
}

/// Per-bone weights of a layer: 1 for the masked bones and their children, 0 elsewhere.
fn mask_weights(layer: &LayerDef, skeleton: &Skeleton) -> Vec<f32> {
    let Some(names) = &layer.mask else {
        return vec![1.0; skeleton.len()];
    };
    let mut weights = vec![0.0; skeleton.len()];
    for (i, bone) in skeleton.bones.iter().enumerate() {
        let mut cursor = Some(i);
        while let Some(c) = cursor {
            if names.iter().any(|n| *n == skeleton.bones[c].name) {
                weights[i] = 1.0;
                break;
            }
            cursor = skeleton.bones[c].parent;
        }
        let _ = bone;
    }
    weights
}

fn blend_masked(base: &LocalPose, top: &LocalPose, weight: f32, mask: &[f32]) -> LocalPose {
    let bones = base
        .bones
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let w = weight.clamp(0.0, 1.0) * mask.get(i).copied().unwrap_or(1.0);
            match top.bones.get(i) {
                Some(t) if w > 0.0 => b.lerp(*t, w),
                _ => *b,
            }
        })
        .collect();
    LocalPose { bones }
}

/// Additive composition (F7-04): the layer pose contributes its delta over
/// the bind pose on top of `base`. At weight 1 with `base == bind` the
/// result is exactly `top`; at weight 0 or outside the mask it is exactly
/// `base` (removing the layer cannot drift the base pose).
fn blend_additive(
    base: &LocalPose,
    top: &LocalPose,
    weight: f32,
    mask: &[f32],
    bind: &LocalPose,
) -> LocalPose {
    use redox_math::Quat;
    let bones = base
        .bones
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let w = weight.clamp(0.0, 1.0) * mask.get(i).copied().unwrap_or(1.0);
            let (t, bind_bone) = match (top.bones.get(i), bind.bones.get(i)) {
                (Some(t), Some(bind_bone)) if w > 0.0 => (t, bind_bone),
                _ => return *b,
            };
            let translation = b.translation + (t.translation - bind_bone.translation) * w;
            let delta_q = bind_bone.rotation.inverse() * t.rotation;
            let rotation = b.rotation * Quat::IDENTITY.slerp(delta_q, w);
            let scale_component = |base_s: f32, top_s: f32, bind_s: f32| {
                let ratio = if bind_s.abs() > 1e-9 {
                    top_s / bind_s
                } else {
                    1.0
                };
                base_s * (1.0 + (ratio - 1.0) * w)
            };
            crate::BoneTransform {
                translation,
                rotation,
                scale: Vec3::new(
                    scale_component(b.scale.x, t.scale.x, bind_bone.scale.x),
                    scale_component(b.scale.y, t.scale.y, bind_bone.scale.y),
                    scale_component(b.scale.z, t.scale.z, bind_bone.scale.z),
                ),
            }
        })
        .collect();
    LocalPose { bones }
}

#[cfg(test)]
mod tests;
