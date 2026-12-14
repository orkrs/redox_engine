//! Animation stack — skeleton, clips, inertialization, two-bone IK.

#![warn(missing_docs)]

pub mod animator;
/// Quantized `.rclip` clip storage: encode/decode (F7-07).
pub mod clip_format;
pub mod gltf_import;
/// Parameters, state machines, blend trees, layers and root motion.
pub mod graph;
/// Binding of a graph to a glTF model: clip roles, bone masks and index checks (ANM-04).
pub mod graph_binding;
pub mod ik;
/// Hides the visible jump when switching clips by decaying the pose difference.
pub mod inertialization;
pub mod procedural;
pub mod skeleton;
pub mod skinning;

pub use animator::{Animator, DecodedImage, SkinnedMaterial, SkinnedModel};
pub use clip_format::{
    ClipEncodeOptions, ClipEncodeStats, culled_subtrack_count, decode_clip, encode_clip,
};
pub use graph::{
    AnimGraph, Compare, Condition, GraphOutput, GraphPlayer, LayerDef, Motion, Params, RootMotion,
    StateDef, TransitionDef,
};
pub use graph_binding::{
    BindingError, ClipBinding, ClipRole, bind_clips, required_bones, validate_binding,
};
pub use ik::{FootStepper, apply_two_bone_ik, solve_two_bone_ik};
pub use inertialization::{InertialBoneDiff, Inertializer};
pub use skeleton::{
    AnimationClip, Bone, BoneTransform, ClipEvent, ClipSampler, Keyframe, LocalPose, Pose,
    Skeleton, SkinnedMesh,
};
pub use skinning::{MorphTarget, SkinnedGeometry};
