//! Ragdolls: a template of bodies and joints that follows a skeleton, spawned as rigid bodies.
//!
//! A [`RagdollTemplate`] lists one body per bone. Each body is a collider centred `offset` away
//! from its bone, in the bone's local axes; a capsule's axis is the bone direction in that frame.
//!
//! Joint axes and limits are given in the local frame of the child bone and applied to both
//! bodies, as `JointDesc` does. [`RagdollTemplate::humanoid`] derives offsets, capsule axes and
//! hinge axes from the skeleton's bind pose, so bones with rotated frames need no hand-written
//! template; [`RagdollTemplate::validate`] rejects a hand-written template whose offsets or axes
//! disagree with the bind frame.

use rapier3d::prelude::{ColliderBuilder, Pose, RigidBodyBuilder};
use redox_anim::Skeleton;
use redox_ecs::{Entity, World};
use redox_math::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::context::{PhysicsContext, PhysicsError};
use crate::joints::{JointDesc, JointKind};
use crate::shapes::CollisionLayers;

/// Length used for a bone without a child, in metres.
const LEAF_BONE_LENGTH: f32 = 0.15;
/// Capsule radius as a share of the bone length.
const RADIUS_PER_LENGTH: f32 = 0.12;
/// Smallest capsule radius in metres.
const MIN_RADIUS: f32 = 0.03;
/// Largest bend of knees and elbows in radians.
const HINGE_MAX: f32 = 2.4;
/// Twist allowed for most joints, in degrees.
const TWIST_DEG: f32 = 25.0;
/// Cosine of the largest angle allowed between an offset and the bone direction (15 degrees).
const FRAME_COS_TOL: f32 = 0.965_925_8;
/// Sine of the largest angle allowed between a hinge axis and the bone direction (15 degrees).
const FRAME_SIN_TOL: f32 = 0.258_819_05;

/// Direction of a capsule along the bone when a template does not spell one out.
fn default_capsule_axis() -> [f32; 3] {
    [0.0, 1.0, 0.0]
}

/// Shape of one ragdoll body, in the body's local frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum RagdollShape {
    /// Capsule along `axis` in the bone's local frame (the bone-to-child direction).
    Capsule {
        /// Radius in metres.
        radius: f32,
        /// Half of the cylindrical part's length in metres.
        half_height: f32,
        /// Capsule axis in the bone's local frame; defaults to +Y for older templates.
        #[serde(default = "default_capsule_axis")]
        axis: [f32; 3],
    },
    /// Box with the given half extents.
    Box {
        /// Half extents along X, Y and Z in metres.
        half_extents: [f32; 3],
    },
    /// Sphere.
    Sphere {
        /// Radius in metres.
        radius: f32,
    },
}

/// Joint kind of a ragdoll bone, relative to its parent body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum RagdollJointKind {
    /// Rotation about `axis` within `[min, max]` radians.
    Hinge {
        /// Hinge axis in the child bone's local frame.
        axis: [f32; 3],
        /// Smallest angle in radians.
        min: f32,
        /// Largest angle in radians.
        max: f32,
    },
    /// Rotation about the anchor with a swing cone and a twist range.
    Ball {
        /// Largest swing in radians on each of the two swing axes.
        swing: f32,
        /// Smallest twist in radians.
        twist_min: f32,
        /// Largest twist in radians.
        twist_max: f32,
    },
}

/// A joint between a bone's body and its parent body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RagdollJoint {
    /// The constraint.
    pub kind: RagdollJointKind,
    /// Joint point in the child bone's local frame.
    pub anchor: [f32; 3],
}

/// One body of a ragdoll template.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RagdollBone {
    /// Name of the skeleton bone this body follows.
    pub bone: String,
    /// Index of the parent body in the template, `None` for the root.
    pub parent: Option<usize>,
    /// Collision shape.
    pub shape: RagdollShape,
    /// Mass in kilograms, must be positive.
    pub mass: f32,
    /// Joint to the parent body; `None` for the root.
    pub joint: Option<RagdollJoint>,
    /// Body centre relative to the bone, in the bone's local axes.
    pub offset: [f32; 3],
}

/// A set of ragdoll bodies with their joints, one body per listed bone.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RagdollTemplate {
    /// Name of the template.
    pub name: String,
    /// Bodies, parents before children; the first has no parent.
    pub bones: Vec<RagdollBone>,
}

/// Errors of ragdoll templates and their spawning.
#[derive(Debug, thiserror::Error)]
pub enum RagdollError {
    /// The text is not a valid RON template.
    #[error("ragdoll template is not valid RON: {0}")]
    Parse(String),
    /// The template has no bones.
    #[error("ragdoll template has no bones")]
    Empty,
    /// A bone of the template or of the humanoid layout is missing from the skeleton.
    #[error("skeleton has no bone for `{0}`")]
    MissingBone(String),
    /// The template does not have exactly one root.
    #[error("ragdoll needs exactly one root bone, found {0}")]
    RootCount(usize),
    /// A bone's parent is not listed before it.
    #[error("bone `{0}` has a parent that is not listed before it")]
    ParentOrder(String),
    /// A bone's mass is not positive and finite.
    #[error("bone `{0}` needs a positive mass")]
    InvalidMass(String),
    /// The same bone name appears twice in the template (or in the skeleton).
    #[error("bone `{0}` is listed more than once")]
    DuplicateBone(String),
    /// A shape of the named bone is not finite and positive (radius, extents, axis).
    #[error("bone `{0}` has an invalid shape")]
    InvalidShape(String),
    /// A joint of the named bone is malformed (axis, anchor, limits, presence).
    #[error("bone `{0}` has an invalid joint")]
    InvalidJoint(String),
    /// The template parent of the named bone is not an ancestor of it in the skeleton.
    #[error("bone `{0}` is parented outside its skeleton ancestry")]
    ParentMismatch(String),
    /// The offset or hinge axis of the named bone disagrees with its bind-pose bone direction.
    #[error("bone `{0}` offset or hinge axis disagrees with its bind frame")]
    FrameMismatch(String),
    /// The number of bone poses does not match the template.
    #[error("expected {expected} bone poses, got {got}")]
    PoseCount {
        /// Number of template bones.
        expected: usize,
        /// Number of poses given.
        got: usize,
    },
    /// The physics world refused a body or joint.
    #[error(transparent)]
    Physics(#[from] PhysicsError),
}

/// Handle of a spawned ragdoll: its bodies in template order and each body's offset.
#[derive(Clone, Debug, PartialEq)]
pub struct RagdollHandle {
    bodies: Vec<Entity>,
    offsets: Vec<Vec3>,
}

impl RagdollHandle {
    /// Entities of the bodies, in template order.
    pub fn bodies(&self) -> &[Entity] {
        &self.bodies
    }

    /// Offset of each body from its bone, in template order.
    pub fn offsets(&self) -> &[Vec3] {
        &self.offsets
    }
}

/// ECS component on a ragdoll body entity.
#[derive(Clone, Debug, PartialEq)]
pub struct RagdollBody {
    /// The ragdoll this body belongs to.
    pub ragdoll: RagdollHandle,
    /// Index of the body's bone in the template.
    pub bone_index: usize,
}

/// Bone matrix (model space) of a body with the given `offset`: the inverse of the body's offset.
pub fn bone_world_from_body(body_world: Mat4, offset: Vec3) -> Mat4 {
    body_world * Mat4::from_translation(-offset)
}

/// Which body of a humanoid a bone plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Part {
    Hips,
    Spine,
    Head,
    UpperArm,
    Forearm,
    Hand,
    Thigh,
    Calf,
    Foot,
}

/// Side of a limb; `Centre` for hips, spine and head.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Side {
    Left,
    Right,
    Centre,
}

/// Joint preset of the humanoid layout, in degrees for the swing and twist.
#[derive(Clone, Copy, PartialEq)]
enum Preset {
    Root,
    Ball { swing_deg: f32, twist_deg: f32 },
    Hinge,
}

/// Humanoid layout: part, side, parent index into this table, joint preset. Parents come first.
const HUMANOID_LAYOUT: [(Part, Side, Option<usize>, Preset); 15] = [
    (Part::Hips, Side::Centre, None, Preset::Root),
    (
        Part::Spine,
        Side::Centre,
        Some(0),
        Preset::Ball {
            swing_deg: 20.0,
            twist_deg: TWIST_DEG,
        },
    ),
    (
        Part::Head,
        Side::Centre,
        Some(1),
        Preset::Ball {
            swing_deg: 35.0,
            twist_deg: TWIST_DEG,
        },
    ),
    (
        Part::UpperArm,
        Side::Left,
        Some(1),
        Preset::Ball {
            swing_deg: 60.0,
            twist_deg: TWIST_DEG,
        },
    ),
    (Part::Forearm, Side::Left, Some(3), Preset::Hinge),
    (
        Part::Hand,
        Side::Left,
        Some(4),
        Preset::Ball {
            swing_deg: 40.0,
            twist_deg: TWIST_DEG,
        },
    ),
    (
        Part::UpperArm,
        Side::Right,
        Some(1),
        Preset::Ball {
            swing_deg: 60.0,
            twist_deg: TWIST_DEG,
        },
    ),
    (Part::Forearm, Side::Right, Some(6), Preset::Hinge),
    (
        Part::Hand,
        Side::Right,
        Some(7),
        Preset::Ball {
            swing_deg: 40.0,
            twist_deg: TWIST_DEG,
        },
    ),
    (
        Part::Thigh,
        Side::Left,
        Some(0),
        Preset::Ball {
            swing_deg: 70.0,
            twist_deg: TWIST_DEG,
        },
    ),
    (Part::Calf, Side::Left, Some(9), Preset::Hinge),
    (
        Part::Foot,
        Side::Left,
        Some(10),
        Preset::Ball {
            swing_deg: 30.0,
            twist_deg: 15.0,
        },
    ),
    (
        Part::Thigh,
        Side::Right,
        Some(0),
        Preset::Ball {
            swing_deg: 70.0,
            twist_deg: TWIST_DEG,
        },
    ),
    (Part::Calf, Side::Right, Some(12), Preset::Hinge),
    (
        Part::Foot,
        Side::Right,
        Some(13),
        Preset::Ball {
            swing_deg: 30.0,
            twist_deg: 15.0,
        },
    ),
];

/// Mass in kilograms of each humanoid part (one body per side for limbs).
fn part_mass(part: Part) -> f32 {
    match part {
        Part::Hips => 12.0,
        Part::Spine => 15.0,
        Part::Head => 5.0,
        Part::UpperArm => 2.5,
        Part::Forearm => 1.5,
        Part::Hand => 0.6,
        Part::Thigh => 7.0,
        Part::Calf => 3.5,
        Part::Foot => 1.0,
    }
}

/// Splits a bone name into its side and the rest of the lowercase name.
fn strip_side(name: &str) -> (&str, Side) {
    for (word, side) in [("left", Side::Left), ("right", Side::Right)] {
        if let Some(rest) = name.strip_prefix(word).or_else(|| name.strip_suffix(word)) {
            return (rest, side);
        }
    }
    if let Some(rest) = name.strip_suffix('l') {
        return (rest, Side::Left);
    }
    if let Some(rest) = name.strip_suffix('r') {
        return (rest, Side::Right);
    }
    (name, Side::Centre)
}

/// The humanoid part a lowercase, alphanumeric name stands for.
fn part_of(name: &str) -> Option<Part> {
    if name.contains("hip") || name.contains("pelvis") {
        Some(Part::Hips)
    } else if name.contains("spine") {
        Some(Part::Spine)
    } else if name.contains("head") {
        Some(Part::Head)
    } else if name.contains("forearm") || name.contains("lowerarm") {
        Some(Part::Forearm)
    } else if name.ends_with("arm") {
        Some(Part::UpperArm)
    } else if name.contains("hand") {
        Some(Part::Hand)
    } else if name.contains("upleg") || name.contains("thigh") {
        Some(Part::Thigh)
    } else if name.contains("calf") || name.contains("leg") || name.contains("shin") {
        Some(Part::Calf)
    } else if name.contains("foot") {
        Some(Part::Foot)
    } else {
        None
    }
}

/// Recognises a skeleton bone name such as `mixamorig:LeftUpLeg`, `upperarm.L` or `calf_r`.
fn classify(name: &str) -> Option<(Part, Side)> {
    let folded: String = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let without_rig = folded.strip_prefix("mixamorig").unwrap_or(&folded);
    let digitless = without_rig.trim_end_matches(|c: char| c.is_ascii_digit());
    let (rest, side) = strip_side(digitless);
    part_of(rest).map(|part| (part, side))
}

/// Human-readable label of a humanoid part, used in error messages.
fn label(part: Part, side: Side) -> String {
    let side = match side {
        Side::Left => "left ",
        Side::Right => "right ",
        Side::Centre => "",
    };
    let part = match part {
        Part::Hips => "hips",
        Part::Spine => "spine",
        Part::Head => "head",
        Part::UpperArm => "upper arm",
        Part::Forearm => "forearm",
        Part::Hand => "hand",
        Part::Thigh => "thigh",
        Part::Calf => "calf",
        Part::Foot => "foot",
    };
    format!("{side}{part}")
}

impl RagdollTemplate {
    /// Parses a template from RON text.
    ///
    /// # Errors
    /// Returns [`RagdollError::Parse`] when the text is not a template in RON form.
    pub fn parse_ron(text: &str) -> Result<Self, RagdollError> {
        ron::from_str(text).map_err(|e| RagdollError::Parse(e.to_string()))
    }

    /// Checks that every bone exists in `skeleton`, that template parents are skeleton
    /// ancestors, and that offsets and hinge axes agree with the bind-pose bone directions,
    /// then the structural checks of [`Self::check_structure`].
    ///
    /// # Errors
    /// Returns [`RagdollError::MissingBone`] for a bone the skeleton lacks,
    /// [`RagdollError::ParentMismatch`] or [`RagdollError::FrameMismatch`] for a template
    /// written for different bone frames, and the structural errors of
    /// [`Self::check_structure`].
    pub fn validate(&self, skeleton: &Skeleton) -> Result<(), RagdollError> {
        let mut seen = std::collections::HashSet::new();
        for bone in &skeleton.bones {
            if !seen.insert(bone.name.as_str()) {
                return Err(RagdollError::DuplicateBone(bone.name.clone()));
            }
        }
        for bone in &self.bones {
            if skeleton.bone_index(&bone.bone).is_none() {
                return Err(RagdollError::MissingBone(bone.bone.clone()));
            }
        }
        self.check_structure()?;
        self.check_parents(skeleton)?;
        self.check_frames(skeleton)
    }

    /// Every template parent must be a skeleton ancestor of its bone (intermediate skeleton
    /// bones such as Spine1 are fine), and no template bone may sit above the template root.
    fn check_parents(&self, skeleton: &Skeleton) -> Result<(), RagdollError> {
        let template_bones: std::collections::HashSet<&str> =
            self.bones.iter().map(|b| b.bone.as_str()).collect();
        for bone in &self.bones {
            let index = skeleton.bone_index(&bone.bone).unwrap_or(usize::MAX);
            let mut ancestors: Vec<usize> = Vec::new();
            let mut current = skeleton.bones.get(index).and_then(|b| b.parent);
            for _ in 0..=skeleton.len() {
                match current {
                    Some(parent) => {
                        ancestors.push(parent);
                        current = skeleton.bones.get(parent).and_then(|b| b.parent);
                    }
                    None => break,
                }
            }
            match bone.parent {
                Some(parent) => {
                    let parent_name = self.bones[parent].bone.as_str();
                    let parent_index = skeleton.bone_index(parent_name).unwrap_or(usize::MAX);
                    if !ancestors.contains(&parent_index) {
                        return Err(RagdollError::ParentMismatch(bone.bone.clone()));
                    }
                }
                None => {
                    if ancestors
                        .iter()
                        .any(|&a| template_bones.contains(skeleton.bones[a].name.as_str()))
                    {
                        return Err(RagdollError::ParentMismatch(bone.bone.clone()));
                    }
                }
            }
        }
        Ok(())
    }

    /// Each offset must point along the bone direction (bone to template child) in the bone's
    /// bind frame, and a hinge axis must stand perpendicular to that direction.
    fn check_frames(&self, skeleton: &Skeleton) -> Result<(), RagdollError> {
        let globals = skeleton.global_matrices(&skeleton.bind_local_pose());
        for (index, bone) in self.bones.iter().enumerate() {
            let Some(child) = self
                .bones
                .iter()
                .find(|candidate| candidate.parent == Some(index))
            else {
                continue;
            };
            let Some(dir_local) = bone_direction_local(skeleton, &globals, &bone.bone, &child.bone)
            else {
                continue;
            };
            let offset = Vec3::from_array(bone.offset);
            if offset.length() > 1e-6 {
                let along = offset.normalize().dot(dir_local);
                if along < FRAME_COS_TOL {
                    return Err(RagdollError::FrameMismatch(bone.bone.clone()));
                }
            }
            if let Some(RagdollJoint {
                kind: RagdollJointKind::Hinge { axis, .. },
                ..
            }) = &bone.joint
            {
                let axis = Vec3::from_array(*axis);
                if axis.length() > 1e-6
                    && axis.normalize().dot(dir_local).abs() > FRAME_SIN_TOL
                {
                    return Err(RagdollError::FrameMismatch(bone.bone.clone()));
                }
            }
        }
        Ok(())
    }

    /// Checks the template without a skeleton: no duplicate bones, one root, parents first,
    /// masses positive, offsets finite, shapes finite and positive, joints well-formed and
    /// present exactly on the non-root bones.
    ///
    /// # Errors
    /// Returns the structural error found first.
    pub fn check_structure(&self) -> Result<(), RagdollError> {
        if self.bones.is_empty() {
            return Err(RagdollError::Empty);
        }
        let roots = self.bones.iter().filter(|b| b.parent.is_none()).count();
        if roots != 1 {
            return Err(RagdollError::RootCount(roots));
        }
        let mut seen = std::collections::HashSet::new();
        for (index, bone) in self.bones.iter().enumerate() {
            if !seen.insert(bone.bone.as_str()) {
                return Err(RagdollError::DuplicateBone(bone.bone.clone()));
            }
            if bone.parent.is_some_and(|p| p >= index) {
                return Err(RagdollError::ParentOrder(bone.bone.clone()));
            }
            if !(bone.mass.is_finite() && bone.mass > 0.0) {
                return Err(RagdollError::InvalidMass(bone.bone.clone()));
            }
            if !bone.offset.iter().all(|value| value.is_finite()) {
                return Err(RagdollError::InvalidShape(bone.bone.clone()));
            }
            check_shape(&bone.bone, &bone.shape)?;
            match (&bone.parent, &bone.joint) {
                (None, None) => {}
                (Some(_), Some(joint)) => check_joint(&bone.bone, joint)?,
                _ => return Err(RagdollError::InvalidJoint(bone.bone.clone())),
            }
        }
        Ok(())
    }

    /// Builds the humanoid template for a skeleton, recognising bones by name.
    ///
    /// Needs hips, spine, head, and upper arm, forearm, hand, thigh, calf and foot on both sides.
    /// Offsets, capsule axes and hinge axes are derived from the bind pose: each body is centred
    /// halfway towards the bone's template child (or its first skeleton child; leaf bones use
    /// +Y and 0.15 m), the capsule runs along that direction, and a hinge axis stands
    /// perpendicular to the limb, facing the hips' forward. The result is validated against the
    /// skeleton before it is returned.
    ///
    /// # Errors
    /// Returns [`RagdollError::MissingBone`] naming the first missing part, or the validation
    /// error of the built template.
    pub fn humanoid(skeleton: &Skeleton) -> Result<Self, RagdollError> {
        let classes: Vec<Option<(Part, Side)>> =
            skeleton.bones.iter().map(|b| classify(&b.name)).collect();
        let globals = skeleton.global_matrices(&skeleton.bind_local_pose());
        let indices: Vec<usize> = HUMANOID_LAYOUT
            .iter()
            .map(|(part, side, _, _)| {
                classes
                    .iter()
                    .position(|c| c == &Some((*part, *side)))
                    .ok_or_else(|| RagdollError::MissingBone(label(*part, *side)))
            })
            .collect::<Result<_, _>>()?;
        let hips_rotation = bind_rotation(&globals, indices[0]);
        let forward_world = hips_rotation * Vec3::Z;
        let mut bones = Vec::with_capacity(HUMANOID_LAYOUT.len());
        for (entry, (part, _side, parent, preset)) in HUMANOID_LAYOUT.iter().enumerate() {
            let index = indices[entry];
            let child = template_child_index(&indices, entry)
                .or_else(|| skeleton_child_index(skeleton, index));
            let (length, dir_local, dir_world) = match child {
                Some(child_index) => {
                    let origin = globals[index].w_axis.truncate();
                    let delta = globals[child_index].w_axis.truncate() - origin;
                    let length = delta.length();
                    if length > 1e-4 {
                        let world = delta / length;
                        (length, bind_rotation_inverse(&globals, index) * world, world)
                    } else {
                        (LEAF_BONE_LENGTH, Vec3::Y, Vec3::Y)
                    }
                }
                None => (LEAF_BONE_LENGTH, Vec3::Y, Vec3::Y),
            };
            let radius = (length * RADIUS_PER_LENGTH).max(MIN_RADIUS);
            let hinge_axis = (*preset == Preset::Hinge).then(|| {
                let axis_world = forward_world.cross(dir_world);
                if axis_world.length() > 1e-6 {
                    (bind_rotation_inverse(&globals, index) * axis_world.normalize()).to_array()
                } else {
                    [1.0, 0.0, 0.0]
                }
            });
            bones.push(RagdollBone {
                bone: skeleton.bones[index].name.clone(),
                parent: *parent,
                shape: RagdollShape::Capsule {
                    radius,
                    half_height: (length * 0.5 - radius).max(0.0),
                    axis: dir_local.to_array(),
                },
                mass: part_mass(*part),
                joint: humanoid_joint(*preset, hinge_axis),
                offset: (dir_local * (length * 0.5)).to_array(),
            });
        }
        let template = Self {
            name: "humanoid".to_string(),
            bones,
        };
        template.validate(skeleton)?;
        Ok(template)
    }

    /// Bone poses in template order, taken from `model` (model-space matrices in skeleton order).
    ///
    /// # Errors
    /// Returns [`RagdollError::MissingBone`] when a template bone is not in the skeleton, or
    /// [`RagdollError::PoseCount`] when `model` does not cover the skeleton.
    pub fn bone_poses(
        &self,
        skeleton: &Skeleton,
        model: &[Mat4],
    ) -> Result<Vec<Mat4>, RagdollError> {
        if model.len() != skeleton.len() {
            return Err(RagdollError::PoseCount {
                expected: skeleton.len(),
                got: model.len(),
            });
        }
        self.bones
            .iter()
            .map(|bone| {
                skeleton
                    .bone_index(&bone.bone)
                    .map(|index| model[index])
                    .ok_or_else(|| RagdollError::MissingBone(bone.bone.clone()))
            })
            .collect()
    }
}

/// Rotation part of a bind global matrix (scale ignored).
fn bind_rotation(globals: &[Mat4], index: usize) -> Quat {
    globals[index].to_scale_rotation_translation().1
}

/// Inverse rotation of a bind global matrix, for world-to-bone-local directions.
fn bind_rotation_inverse(globals: &[Mat4], index: usize) -> Quat {
    bind_rotation(globals, index).inverse()
}

/// Skeleton index of the first layout entry parented to `entry`, if any.
fn template_child_index(indices: &[usize], entry: usize) -> Option<usize> {
    HUMANOID_LAYOUT
        .iter()
        .position(|(_, _, parent, _)| *parent == Some(entry))
        .map(|child| indices[child])
}

/// Skeleton index of the first skeleton child of `index`, if any.
fn skeleton_child_index(skeleton: &Skeleton, index: usize) -> Option<usize> {
    skeleton.bones.iter().position(|b| b.parent == Some(index))
}

/// Direction from bone `bone` to bone `child` in `bone`'s bind-local frame, if both exist and
/// the bones are not coincident.
fn bone_direction_local(
    skeleton: &Skeleton,
    globals: &[Mat4],
    bone: &str,
    child: &str,
) -> Option<Vec3> {
    let bone_index = skeleton.bone_index(bone)?;
    let child_index = skeleton.bone_index(child)?;
    let delta =
        globals[child_index].w_axis.truncate() - globals[bone_index].w_axis.truncate();
    let length = delta.length();
    if length <= 1e-4 {
        return None;
    }
    Some(bind_rotation_inverse(globals, bone_index) * (delta / length))
}

/// A shape is valid when every measure is finite and positive (capsule half height may be 0)
/// and a capsule axis is finite and non-zero.
fn check_shape(bone: &str, shape: &RagdollShape) -> Result<(), RagdollError> {
    let valid = match shape {
        RagdollShape::Capsule {
            radius,
            half_height,
            axis,
        } => {
            *radius > 0.0
                && radius.is_finite()
                && *half_height >= 0.0
                && half_height.is_finite()
                && axis.iter().all(|value| value.is_finite())
                && Vec3::from_array(*axis).length() > 1e-6
        }
        RagdollShape::Box { half_extents } => {
            half_extents.iter().all(|value| value.is_finite() && *value > 0.0)
        }
        RagdollShape::Sphere { radius } => *radius > 0.0 && radius.is_finite(),
    };
    if valid {
        Ok(())
    } else {
        Err(RagdollError::InvalidShape(bone.to_string()))
    }
}

/// A joint is valid when its anchor is finite and its kind carries a non-degenerate axis and
/// ordered finite limits.
fn check_joint(bone: &str, joint: &RagdollJoint) -> Result<(), RagdollError> {
    if !joint.anchor.iter().all(|value| value.is_finite()) {
        return Err(RagdollError::InvalidJoint(bone.to_string()));
    }
    let valid = match &joint.kind {
        RagdollJointKind::Hinge { axis, min, max } => {
            axis.iter().all(|value| value.is_finite())
                && Vec3::from_array(*axis).length() > 1e-6
                && min.is_finite()
                && max.is_finite()
                && min <= max
        }
        RagdollJointKind::Ball {
            swing,
            twist_min,
            twist_max,
        } => {
            swing.is_finite()
                && *swing >= 0.0
                && twist_min.is_finite()
                && twist_max.is_finite()
                && twist_min <= twist_max
        }
    };
    if valid {
        Ok(())
    } else {
        Err(RagdollError::InvalidJoint(bone.to_string()))
    }
}

/// The joint of a humanoid layout entry; a hinge takes the bind-derived `hinge_axis` in the
/// child bone's local frame.
fn humanoid_joint(preset: Preset, hinge_axis: Option<[f32; 3]>) -> Option<RagdollJoint> {
    let kind = match preset {
        Preset::Root => return None,
        Preset::Hinge => RagdollJointKind::Hinge {
            axis: hinge_axis.unwrap_or([1.0, 0.0, 0.0]),
            min: 0.0,
            max: HINGE_MAX,
        },
        Preset::Ball {
            swing_deg,
            twist_deg,
        } => RagdollJointKind::Ball {
            swing: swing_deg.to_radians(),
            twist_min: -twist_deg.to_radians(),
            twist_max: twist_deg.to_radians(),
        },
    };
    Some(RagdollJoint {
        kind,
        anchor: [0.0; 3],
    })
}

impl RagdollBone {
    /// Collider of the body, centred on the body's origin.
    fn collider(&self) -> ColliderBuilder {
        match self.shape {
            RagdollShape::Capsule {
                radius,
                half_height,
                axis,
            } => {
                let axis = Vec3::from_array(axis);
                let axis = if axis.length() > 1e-6 {
                    axis.normalize()
                } else {
                    Vec3::Y
                };
                let (arc_axis, arc_angle) = Quat::from_rotation_arc(Vec3::Y, axis).to_axis_angle();
                ColliderBuilder::capsule_y(half_height, radius).rotation(arc_axis * arc_angle)
            }
            RagdollShape::Box { half_extents: h } => ColliderBuilder::cuboid(h[0], h[1], h[2]),
            RagdollShape::Sphere { radius } => ColliderBuilder::ball(radius),
        }
    }
}

/// Physics joint description for a template joint whose anchors are already in body space.
fn joint_desc(joint: &RagdollJoint, anchor_a: Vec3, anchor_b: Vec3) -> JointDesc {
    let mut desc = match joint.kind {
        RagdollJointKind::Hinge { axis, min, max } => {
            let mut desc = JointDesc::new(JointKind::Hinge {
                axis: Vec3::from_array(axis),
            });
            desc.limits = Some((min, max));
            desc
        }
        RagdollJointKind::Ball {
            swing,
            twist_min,
            twist_max,
        } => JointDesc::new(JointKind::BallLimited {
            swing_limit: swing,
            twist_min,
            twist_max,
        }),
    };
    desc.anchor_a = anchor_a;
    desc.anchor_b = anchor_b;
    desc
}

impl PhysicsContext {
    /// Spawns the template as dynamic bodies at the given bone poses, joined by its joints.
    ///
    /// `bone_poses` are world matrices in template order. Every body starts with `root_velocity`.
    /// `group` is a collision membership mask: bodies of one ragdoll do not collide with each
    /// other, and collide with everything else. Joints disable contacts between joined bodies.
    ///
    /// # Errors
    /// Returns the structural error of the template, [`RagdollError::PoseCount`] for a pose count
    /// that does not match, or a physics error.
    pub fn spawn_ragdoll(
        &mut self,
        world: &mut World,
        template: &RagdollTemplate,
        bone_poses: &[Mat4],
        root_velocity: Vec3,
        group: u32,
    ) -> Result<RagdollHandle, RagdollError> {
        template.check_structure()?;
        if bone_poses.len() != template.bones.len() {
            return Err(RagdollError::PoseCount {
                expected: template.bones.len(),
                got: bone_poses.len(),
            });
        }
        let groups = CollisionLayers::new(group, !group).to_interaction_groups();
        let entities: Vec<Entity> = template.bones.iter().map(|_| world.spawn()).collect();
        let offsets: Vec<Vec3> = template
            .bones
            .iter()
            .map(|b| Vec3::from_array(b.offset))
            .collect();
        let body_poses: Vec<Mat4> = bone_poses
            .iter()
            .zip(&offsets)
            .map(|(pose, offset)| *pose * Mat4::from_translation(*offset))
            .collect();
        for (index, bone) in template.bones.iter().enumerate() {
            let (_, rotation, translation) = body_poses[index].to_scale_rotation_translation();
            let body = RigidBodyBuilder::dynamic()
                .pose(Pose::from_parts(translation, rotation))
                .linvel(root_velocity);
            let collider = bone.collider().mass(bone.mass).collision_groups(groups);
            self.add_rigid_body(entities[index], body, vec![collider])?;
        }
        for (index, bone) in template.bones.iter().enumerate() {
            let (Some(parent), Some(joint)) = (bone.parent, &bone.joint) else {
                continue;
            };
            let anchor_world = bone_poses[index].transform_point3(Vec3::from_array(joint.anchor));
            let desc = joint_desc(
                joint,
                body_poses[parent].inverse().transform_point3(anchor_world),
                body_poses[index].inverse().transform_point3(anchor_world),
            );
            self.add_joint(entities[parent], entities[index], desc)?;
        }
        let handle = RagdollHandle {
            bodies: entities.clone(),
            offsets,
        };
        for (index, entity) in entities.into_iter().enumerate() {
            world.add_component(
                entity,
                RagdollBody {
                    ragdoll: handle.clone(),
                    bone_index: index,
                },
            );
        }
        Ok(handle)
    }

    /// Removes the ragdoll's bodies and, with them, their joints. Bodies already gone are skipped.
    ///
    /// The ECS entities and their [`RagdollBody`] components stay in the world.
    pub fn remove_ragdoll(&mut self, ragdoll: &RagdollHandle) {
        for entity in ragdoll.bodies() {
            let _ = self.remove_rigid_body(*entity);
        }
    }
}
