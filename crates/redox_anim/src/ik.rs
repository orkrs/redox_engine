//! Analytic two-bone IK (leg / arm chains).

use redox_math::{Mat4, Quat, Vec3};

use crate::{LocalPose, Skeleton};

/// Smallest distance (relative to chain length) kept between root and target so the
/// law-of-cosines solution stays well-defined.
const MIN_REACH_EPSILON: f32 = 1.0e-4;

/// Solves a root–mid–effector chain so the effector reaches `target`.
///
/// All inputs are world-space joint positions. The mid joint bends toward `pole`.
/// Returns `(root_delta, mid_delta)` world-space rotations:
/// 1. rotate the whole chain about `root` by `root_delta`;
/// 2. then rotate the lower bone about the (already moved) mid joint by `mid_delta`.
///
/// Unreachable targets stretch the chain straight toward the target. Degenerate input
/// (zero-length bones) returns identity rotations.
pub fn solve_two_bone_ik(
    root: Vec3,
    mid: Vec3,
    effector: Vec3,
    target: Vec3,
    pole: Vec3,
) -> (Quat, Quat) {
    let upper = mid - root;
    let lower = effector - mid;
    let upper_len = upper.length();
    let lower_len = lower.length();
    if upper_len < f32::EPSILON || lower_len < f32::EPSILON {
        return (Quat::IDENTITY, Quat::IDENTITY);
    }

    let to_target = target - root;
    let target_dist = to_target.length();
    if target_dist < f32::EPSILON {
        return (Quat::IDENTITY, Quat::IDENTITY);
    }
    let axis = to_target / target_dist;

    // Clamp so |a-b| < d < a+b: the triangle always exists.
    let min_reach = (upper_len - lower_len).abs() + MIN_REACH_EPSILON;
    let max_reach = upper_len + lower_len - MIN_REACH_EPSILON;
    let reach = target_dist.clamp(min_reach.min(max_reach), max_reach);

    // Angle at the root between the root->target axis and the upper bone.
    let cos_root = ((upper_len * upper_len + reach * reach - lower_len * lower_len)
        / (2.0 * upper_len * reach))
        .clamp(-1.0, 1.0);
    let sin_root = (1.0 - cos_root * cos_root).sqrt();

    let bend_dir = bend_direction(axis, root, mid, pole);
    let new_mid = root + axis * (upper_len * cos_root) + bend_dir * (upper_len * sin_root);
    let new_effector = root + axis * reach;

    let root_delta = Quat::from_rotation_arc(upper / upper_len, (new_mid - root) / upper_len);
    let lower_after_root = root_delta * lower;
    let mid_delta = Quat::from_rotation_arc(
        lower_after_root / lower_len,
        (new_effector - new_mid) / lower_len,
    );
    (root_delta, mid_delta)
}

/// Bends `chain = [root, mid, tip]` (bone indices, `mid` a child of `root`) so the tip bone
/// reaches `target`. `target` and `pole` are model-space; only the rotations of `root` and
/// `mid` change in `local`.
pub fn apply_two_bone_ik(
    skeleton: &Skeleton,
    local: &mut LocalPose,
    chain: [usize; 3],
    target: Vec3,
    pole: Vec3,
) {
    let [root, mid, tip] = chain;
    let globals = skeleton.global_matrices(local);
    let position = |i: usize| globals[i].w_axis.truncate();
    let rotation = |m: Mat4| m.to_scale_rotation_translation().1;

    let (root_delta, mid_delta) =
        solve_two_bone_ik(position(root), position(mid), position(tip), target, pole);

    let parent_rotation = skeleton.bones[root]
        .parent
        .and_then(|p| globals.get(p))
        .map_or(Quat::IDENTITY, |m| rotation(*m));
    let new_root = root_delta * rotation(globals[root]);
    let new_mid = mid_delta * root_delta * rotation(globals[mid]);
    local.bones[root].rotation = (parent_rotation.inverse() * new_root).normalize();
    local.bones[mid].rotation = (new_root.inverse() * new_mid).normalize();
}

/// Stateful foot placement over terrain (F7-05): while planted, the IK
/// target stays fixed in model space (no foot sliding under the clip);
/// once the clip's foot drifts past the step threshold, the foot swings to
/// a new plant ahead of the body velocity, arcing over the ground height
/// along the way. Terrain comes from the injected `ground` height query
/// (model-space xz -> height), so this crate stays physics-free.
///
/// Feed the result to [`apply_two_bone_ik`] as the target, with a pole along
/// the model's forward axis (ozz convention: pole direction = bend facing).
#[derive(Clone, Debug)]
pub struct FootStepper {
    planted: Vec3,
    from: Vec3,
    to: Vec3,
    t: f32,
    swinging: bool,
    started: bool,
    /// Horizontal distance (m) between clip foot and plant that triggers a step.
    pub step_len: f32,
    /// Apex height above the ground line during a swing (m).
    pub step_height: f32,
    /// Swing duration in seconds.
    pub step_duration: f32,
}

impl FootStepper {
    /// A stepper with the given gait parameters (defaults in [`Default`]).
    pub fn new(step_len: f32, step_height: f32, step_duration: f32) -> Self {
        Self {
            planted: Vec3::ZERO,
            from: Vec3::ZERO,
            to: Vec3::ZERO,
            t: 0.0,
            swinging: false,
            started: false,
            step_len,
            step_height,
            step_duration,
        }
    }

    /// Current plant position (where the foot is pinned), if started.
    pub fn planted(&self) -> Option<Vec3> {
        self.started.then_some(self.planted)
    }

    /// Whether the foot is mid-swing.
    pub fn is_swinging(&self) -> bool {
        self.swinging
    }

    /// Advances the stepper: `foot` is the clip's desired foot position in
    /// model space, `vel` the body velocity in model space (m/s, used to
    /// aim the next plant), `ground` maps a model-space point to terrain
    /// height (`None` keeps the queried point's own y). Returns the IK
    /// target for this frame.
    pub fn update(
        &mut self,
        dt: f32,
        foot: Vec3,
        vel: Vec3,
        ground: &dyn Fn(Vec3) -> Option<f32>,
    ) -> Vec3 {
        let ground_y = |p: Vec3| ground(p).unwrap_or(p.y);
        if !self.started {
            self.planted = Vec3::new(foot.x, ground_y(foot), foot.z);
            self.from = self.planted;
            self.to = self.planted;
            self.started = true;
            return self.planted;
        }
        if self.swinging {
            self.t += dt / self.step_duration.max(1e-4);
            if self.t >= 1.0 {
                self.planted = self.to;
                self.swinging = false;
                return self.planted;
            }
            let s = self.t * self.t * (3.0 - 2.0 * self.t);
            let xz = self.from.lerp(self.to, s);
            // Max of ground vs straight line: the foot clears a step edge
            // instead of cutting through the riser.
            let y = f32::max(ground_y(xz), self.from.y + (self.to.y - self.from.y) * s)
                + self.step_height * (std::f32::consts::PI * self.t).sin();
            return Vec3::new(xz.x, y, xz.z);
        }
        let drift = Vec3::new(foot.x - self.planted.x, 0.0, foot.z - self.planted.z).length();
        if drift > self.step_len * 0.6 {
            self.from = self.planted;
            let ahead = self.planted + vel * (self.step_duration * 1.2);
            self.to = Vec3::new(ahead.x, ground_y(ahead), ahead.z);
            self.t = 0.0;
            self.swinging = true;
        }
        self.planted
    }
}

impl Default for FootStepper {
    fn default() -> Self {
        Self::new(0.4, 0.12, 0.25)
    }
}

/// Unit vector perpendicular to `axis`, pointing toward the pole (or the current bend
/// when the pole is collinear with the axis).
fn bend_direction(axis: Vec3, root: Vec3, mid: Vec3, pole: Vec3) -> Vec3 {
    for hint in [pole - root, mid - root] {
        let perp = hint - axis * hint.dot(axis);
        if perp.length_squared() > 1.0e-10 {
            return perp.normalize();
        }
    }
    axis.any_orthonormal_vector()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Applies the solver output and returns the resulting (mid, effector).
    fn apply(root: Vec3, mid: Vec3, effector: Vec3, rot: (Quat, Quat)) -> (Vec3, Vec3) {
        let new_mid = root + rot.0 * (mid - root);
        let eff_after_root = root + rot.0 * (effector - root);
        let new_effector = new_mid + rot.1 * (eff_after_root - new_mid);
        (new_mid, new_effector)
    }

    const ROOT: Vec3 = Vec3::new(0.0, 2.0, 0.0);
    const MID: Vec3 = Vec3::new(0.0, 1.0, 0.1);
    const FOOT: Vec3 = Vec3::new(0.0, 0.0, 0.0);
    const POLE_FRONT: Vec3 = Vec3::new(0.0, 1.0, 2.0);

    #[test]
    fn reaches_target_inside_range() {
        let target = Vec3::new(0.3, 0.4, 0.5);
        let rot = solve_two_bone_ik(ROOT, MID, FOOT, target, POLE_FRONT);
        let (_, effector) = apply(ROOT, MID, FOOT, rot);
        assert!(
            (effector - target).length() < 1.0e-3,
            "effector at {effector:?}"
        );
    }

    #[test]
    fn preserves_bone_lengths() {
        let target = Vec3::new(-0.5, 0.8, 0.4);
        let rot = solve_two_bone_ik(ROOT, MID, FOOT, target, POLE_FRONT);
        let (mid, effector) = apply(ROOT, MID, FOOT, rot);
        assert!(((mid - ROOT).length() - (MID - ROOT).length()).abs() < 1.0e-4);
        assert!(((effector - mid).length() - (FOOT - MID).length()).abs() < 1.0e-4);
    }

    #[test]
    fn bends_toward_pole() {
        let target = Vec3::new(0.0, 0.5, 0.0);
        let front = solve_two_bone_ik(ROOT, MID, FOOT, target, Vec3::new(0.0, 1.0, 5.0));
        let back = solve_two_bone_ik(ROOT, MID, FOOT, target, Vec3::new(0.0, 1.0, -5.0));
        let (mid_front, _) = apply(ROOT, MID, FOOT, front);
        let (mid_back, _) = apply(ROOT, MID, FOOT, back);
        assert!(mid_front.z > 0.0);
        assert!(mid_back.z < 0.0);
    }

    #[test]
    fn unreachable_target_stretches_toward_it() {
        let target = Vec3::new(0.0, 2.0, 10.0);
        let rot = solve_two_bone_ik(ROOT, MID, FOOT, target, POLE_FRONT);
        let (_, effector) = apply(ROOT, MID, FOOT, rot);
        let dir = (effector - ROOT).normalize();
        assert!(dir.dot((target - ROOT).normalize()) > 0.999);
        let chain = (MID - ROOT).length() + (FOOT - MID).length();
        assert!((effector - ROOT).length() <= chain + 1.0e-3);
    }

    #[test]
    fn degenerate_input_is_identity() {
        let rot = solve_two_bone_ik(ROOT, ROOT, FOOT, FOOT, POLE_FRONT);
        assert_eq!(rot, (Quat::IDENTITY, Quat::IDENTITY));
    }

    #[test]
    fn apply_moves_tip_bone_onto_target() {
        use crate::Pose;
        use crate::procedural::chain_model;

        let model = chain_model(2, 1.0, 0.1, 8);
        let mut local = model.skeleton.bind_local_pose();
        let target = Vec3::new(0.6, 1.1, 0.5);
        apply_two_bone_ik(
            &model.skeleton,
            &mut local,
            [0, 1, 2],
            target,
            Vec3::new(0.0, 1.0, 3.0),
        );
        let tip = Pose::from_local(&model.skeleton, &local).bone_transforms[2]
            .w_axis
            .truncate();
        assert!(
            tip.distance(target) < 1.0e-3,
            "tip at {tip:?}, wanted {target:?}"
        );
    }

    #[test]
    fn stepper_plants_steps_up_and_keeps_the_foot_still() {
        // Heightfield with a 0.3 m step at x = 0.
        let ground = |p: Vec3| Some(if p.x > 0.0 { 0.3 } else { 0.0 });
        let mut stepper = FootStepper::default();
        let vel = Vec3::new(0.5, 0.0, 0.0);
        let dt = 1.0 / 60.0;

        // The clip foot advances at the body velocity from x=-0.3.
        let mut foot_x = -0.3;
        let mut targets = Vec::new();
        let mut longest_still_run = 0usize;
        let mut still_run = 0usize;
        let mut prev_target: Option<Vec3> = None;
        for _ in 0..600 {
            foot_x += vel.x * dt;
            let foot = Vec3::new(foot_x, 0.0, 0.0);
            let target = stepper.update(dt, foot, vel, &ground);
            if prev_target == Some(target) {
                still_run += 1;
                longest_still_run = longest_still_run.max(still_run);
            } else {
                still_run = 0;
            }
            prev_target = Some(target);
            targets.push(target);
        }

        // Planted phases pin the target while the clip foot keeps moving.
        assert!(
            longest_still_run >= 10,
            "foot should stay planted for a run of frames (longest {longest_still_run})"
        );
        // After crossing the edge, a step lands on the upper level.
        let planted = stepper.planted().expect("stepper started");
        assert!(
            (planted.y - 0.3).abs() < 1e-6 && planted.x > 0.0,
            "should end planted on the step: {planted:?}"
        );
        // The swing cleared the riser: no target dips below the upper
        // ground level once x is past the edge (except the approach).
        for target in &targets {
            if target.x > 0.05 {
                assert!(
                    target.y >= 0.29,
                    "target tunneled through the step riser: {target:?}"
                );
            }
        }
    }

    #[test]
    fn stepper_target_is_reachable_by_the_solver() {
        use crate::Pose;
        use crate::procedural::chain_model;

        let model = chain_model(2, 1.0, 0.1, 8);
        let mut local = model.skeleton.bind_local_pose();
        let ground = |_: Vec3| Some(0.0);
        let mut stepper = FootStepper::default();
        // Drive the clip foot in a small circle above the ground; the IK
        // target must stay reachable by the two-bone chain throughout.
        let mut last_target = Vec3::ZERO;
        for step in 0..120 {
            let a = step as f32 * 0.05;
            let foot = Vec3::new(0.5 * a.sin(), 0.2, 0.8 + 0.3 * a.cos());
            last_target = stepper.update(1.0 / 60.0, foot, Vec3::ZERO, &ground);
            apply_two_bone_ik(
                &model.skeleton,
                &mut local,
                [0, 1, 2],
                last_target,
                Vec3::new(0.0, 1.0, 3.0),
            );
            let tip = Pose::from_local(&model.skeleton, &local).bone_transforms[2]
                .w_axis
                .truncate();
            assert!(
                tip.distance(last_target) < 1e-3,
                "step {step}: tip {tip:?} vs target {last_target:?}"
            );
        }
    }
}
