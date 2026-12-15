//! FBX import through the vendored ufbx loader (F9-05, feature `fbx`).
//!
//! `vendor/ufbx/shim.c` flattens a loaded scene into plain C DTOs (nodes, one mesh's
//! corners/skin weights, animation stacks sampled at the scene frame rate); this module
//! converts them into the engine's [`SkinnedModel`], mirroring the glTF import conventions
//! (skeleton from bind locals, split vertices at attribute seams, per-bone TRS tracks).
//! V1 limits, all reported as errors rather than silent drops: exactly one mesh, no
//! materials or morphs, animation sampled (not curve-exact — `bake-fbx` decimates after).

use std::collections::{HashMap, HashSet};
use std::ffi::{CString, c_char, c_int, c_void};
use std::path::Path;

use redox_anim::skinning::SkinnedGeometry;
use redox_anim::{AnimationClip, Keyframe, Skeleton, SkinnedModel};
use redox_math::Mat4;

#[repr(C)]
struct FbxNode {
    name: [u8; 128],
    parent: i32,
    bind_local: [f32; 16],
}

#[repr(C)]
struct FbxMesh {
    node: i32,
    num_vertices: u32,
    num_corners: u32,
    positions: *const f32,
    corner_vertex: *const u32,
    corner_normal: *const f32,
    corner_uv: *const f32,
    corner_tangent: *const f32,
    face_begin: *const u32,
    face_count: *const u32,
    num_faces: u32,
    skin_bones: *const u32,
    skin_weights: *const f32,
}

#[repr(C)]
struct FbxStack {
    name: [u8; 128],
    time_begin: f64,
    time_end: f64,
    num_frames: u32,
    transforms: *const f32,
}

#[repr(C)]
struct FbxScene {
    nodes: *const FbxNode,
    num_nodes: u32,
    meshes: *const FbxMesh,
    num_meshes: u32,
    stacks: *const FbxStack,
    num_stacks: u32,
    fps: f64,
    internal: *mut c_void,
}

unsafe extern "C" {
    fn redox_fbx_load(
        path: *const c_char,
        out: *mut *mut FbxScene,
        err: *mut c_char,
        err_cap: usize,
    ) -> c_int;
    fn redox_fbx_free(scene: *mut FbxScene);
}

/// Owned C scene, freed on drop.
struct Scene(*mut FbxScene);

impl Drop for Scene {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { redox_fbx_free(self.0) };
        }
    }
}

fn c_name(bytes: &[u8; 128]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

unsafe fn slice<'a, T>(ptr: *const T, count: usize) -> &'a [T] {
    if ptr.is_null() || count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(ptr, count) }
    }
}

/// Loads an FBX file into engine skinned models (exactly one model in v1; see module doc).
///
/// # Errors
///
/// Returns `Err` when the file cannot be loaded, has no nodes, has zero or several meshes,
/// or the converted geometry fails validation.
pub fn load_fbx(path: &Path) -> Result<Vec<SkinnedModel>, String> {
    let c_path = CString::new(path.to_string_lossy().as_bytes())
        .map_err(|_| format!("{}: path contains a NUL byte", path.display()))?;
    let mut err_buf = vec![0u8; 512];
    let mut raw: *mut FbxScene = std::ptr::null_mut();
    let rc = unsafe {
        redox_fbx_load(
            c_path.as_ptr(),
            &mut raw,
            err_buf.as_mut_ptr().cast::<c_char>(),
            err_buf.len(),
        )
    };
    if rc != 0 || raw.is_null() {
        let message = String::from_utf8_lossy(&err_buf);
        let message = message.trim_end_matches('\0').trim();
        return Err(format!(
            "{}: {}",
            path.display(),
            if message.is_empty() {
                "ufbx failed to load the file"
            } else {
                message
            }
        ));
    }
    let scene = Scene(raw);
    convert(scene.0, path)
}

fn convert(raw: *mut FbxScene, path: &Path) -> Result<Vec<SkinnedModel>, String> {
    // SAFETY: `raw` is a live shim scene owned by the caller-held guard in load_fbx; all
    // counts/slices below come from that allocation and outlive the conversion.
    let scene = unsafe { &*raw };
    let nodes = unsafe { slice(scene.nodes, scene.num_nodes as usize) };
    let meshes = unsafe { slice(scene.meshes, scene.num_meshes as usize) };
    let stacks = unsafe { slice(scene.stacks, scene.num_stacks as usize) };
    if nodes.is_empty() {
        return Err(format!("{}: FBX scene has no nodes", path.display()));
    }
    let mesh = match meshes {
        [] => return Err(format!("{}: FBX scene has no mesh", path.display())),
        [only] => only,
        many => {
            return Err(format!(
                "{}: {} meshes (v1 imports exactly one mesh)",
                path.display(),
                many.len()
            ));
        }
    };

    // Skeleton: every node becomes a bone (FBX hierarchies carry the joints); duplicate
    // names gain a numeric suffix, mirroring the glTF importer.
    let mut seen: HashMap<String, u32> = HashMap::new();
    let mut bone_names: Vec<String> = Vec::with_capacity(nodes.len());
    let bind: Vec<(String, Option<usize>, Mat4)> = nodes
        .iter()
        .map(|node| {
            let base = c_name(&node.name);
            let count = seen.entry(base.clone()).or_insert(0);
            let name = if *count == 0 {
                base
            } else {
                format!("{base}_{count}")
            };
            *count += 1;
            bone_names.push(name.clone());
            (
                name,
                (node.parent >= 0).then(|| node.parent as usize),
                Mat4::from_cols_array(&node.bind_local),
            )
        })
        .collect();
    let skeleton = Skeleton::from_local_bind(bind);

    let geometry = convert_mesh(mesh, path)?;
    geometry
        .validate(skeleton.len())
        .map_err(|e| format!("{}: {e}", path.display()))?;

    let fps = if scene.fps > 0.0 && scene.fps.is_finite() {
        scene.fps
    } else {
        30.0
    };
    let mut clips = Vec::with_capacity(stacks.len());
    for (index, stack) in stacks.iter().enumerate() {
        let frames = unsafe {
            slice(
                stack.transforms,
                stack.num_frames as usize * nodes.len() * 16,
            )
        };
        let mut tracks: HashMap<String, Vec<Keyframe>> = HashMap::new();
        for (node_index, bone_name) in bone_names.iter().enumerate() {
            let mut keys = Vec::with_capacity(stack.num_frames as usize);
            for frame in 0..stack.num_frames as usize {
                let at = (frame * nodes.len() + node_index) * 16;
                let Some(mat) = frames.get(at..at + 16) else {
                    break;
                };
                let mut local = [0f32; 16];
                local.copy_from_slice(mat);
                let (translation, rotation, scale) =
                    Mat4::from_cols_array(&local).to_scale_rotation_translation();
                keys.push(Keyframe {
                    time: (stack.time_begin + frame as f64 / fps) as f32,
                    translation,
                    rotation: rotation.normalize(),
                    scale,
                });
            }
            if !keys.is_empty() {
                tracks.insert(bone_name.clone(), keys);
            }
        }
        let name = c_name(&stack.name);
        clips.push(AnimationClip {
            name: if name.is_empty() {
                format!("clip{index}")
            } else {
                name
            },
            duration: (stack.time_end - stack.time_begin).max(0.0) as f32,
            tracks,
            morph_weights: Vec::new(),
            events: Vec::new(),
        });
    }

    Ok(vec![SkinnedModel {
        skeleton,
        clips,
        geometry,
        materials: Vec::new(),
        images: Vec::new(),
    }])
}

fn convert_mesh(mesh: &FbxMesh, path: &Path) -> Result<SkinnedGeometry, String> {
    let positions = unsafe { slice(mesh.positions, mesh.num_vertices as usize * 3) };
    let corner_vertex = unsafe { slice(mesh.corner_vertex, mesh.num_corners as usize) };
    let corner_normal = unsafe { slice(mesh.corner_normal, mesh.num_corners as usize * 3) };
    let corner_uv = unsafe { slice(mesh.corner_uv, mesh.num_corners as usize * 2) };
    let corner_tangent = unsafe { slice(mesh.corner_tangent, mesh.num_corners as usize * 3) };
    let face_begin = unsafe { slice(mesh.face_begin, mesh.num_faces as usize) };
    let face_count = unsafe { slice(mesh.face_count, mesh.num_faces as usize) };
    let skin_bones = unsafe { slice(mesh.skin_bones, mesh.num_vertices as usize * 4) };
    let skin_weights = unsafe { slice(mesh.skin_weights, mesh.num_vertices as usize * 4) };

    let mut geometry = SkinnedGeometry {
        positions: Vec::new(),
        normals: Vec::new(),
        tangents: Vec::new(),
        uvs: Vec::new(),
        joints: Vec::new(),
        weights: Vec::new(),
        indices: Vec::new(),
        morph_targets: Vec::new(),
        morph_defaults: Vec::new(),
    };
    let mut split: HashMap<(u32, [u32; 3], [u32; 2], [u32; 3]), u32> = HashMap::new();
    let mut seen_vertices: HashSet<u32> = HashSet::new();

    let split_id = |geometry: &mut SkinnedGeometry,
                    split: &mut HashMap<(u32, [u32; 3], [u32; 2], [u32; 3]), u32>,
                    corner: usize|
     -> Result<u32, String> {
        let vertex = *corner_vertex
            .get(corner)
            .ok_or_else(|| format!("{}: corner {corner} out of range", path.display()))?;
        let take3 = |data: &[f32], at: usize| -> [f32; 3] {
            let s = &data[at * 3..at * 3 + 3];
            [s[0], s[1], s[2]]
        };
        let normal = take3(corner_normal, corner);
        let tangent = take3(corner_tangent, corner);
        let uv_at = corner * 2;
        let uv = [corner_uv[uv_at], corner_uv[uv_at + 1]];
        let key = (
            vertex,
            normal.map(f32::to_bits),
            uv.map(f32::to_bits),
            tangent.map(f32::to_bits),
        );
        if let Some(&id) = split.get(&key) {
            return Ok(id);
        }
        let base = vertex as usize * 3;
        let position = [positions[base], positions[base + 1], positions[base + 2]];
        let id = geometry.positions.len() as u32;
        geometry.positions.push(position);
        geometry.normals.push(normal);
        geometry.tangents.push(tangent);
        geometry.uvs.push(uv);
        // Skin influences live on the logical vertex.
        let mut joints = [0u16; 4];
        let mut weights = [0f32; 4];
        for k in 0..4 {
            let bone = skin_bones[vertex as usize * 4 + k];
            if bone != u32::MAX {
                joints[k] = u16::try_from(bone).unwrap_or(u16::MAX);
                weights[k] = skin_weights[vertex as usize * 4 + k];
            }
        }
        let sum: f32 = weights.iter().sum();
        if sum > 0.0 {
            weights.iter_mut().for_each(|w| *w /= sum);
        } else {
            joints = [0, 0, 0, 0];
            weights = [1.0, 0.0, 0.0, 0.0];
        }
        geometry.joints.push(joints);
        geometry.weights.push(weights);
        split.insert(key, id);
        Ok(id)
    };

    for face in 0..mesh.num_faces as usize {
        let begin = face_begin[face] as usize;
        let count = face_count[face] as usize;
        if count < 3 {
            continue;
        }
        for k in 1..count - 1 {
            seen_vertices.insert(corner_vertex[begin]);
            seen_vertices.insert(corner_vertex[begin + k]);
            seen_vertices.insert(corner_vertex[begin + k + 1]);
            let a = split_id(&mut geometry, &mut split, begin)?;
            let b = split_id(&mut geometry, &mut split, begin + k)?;
            let c = split_id(&mut geometry, &mut split, begin + k + 1)?;
            geometry.indices.extend([a, b, c]);
        }
    }
    if geometry.indices.is_empty() {
        return Err(format!("{}: FBX mesh has no triangles", path.display()));
    }
    Ok(geometry)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn load_fixture(name: &str, bytes: &[u8]) -> Vec<SkinnedModel> {
        let dir = std::env::temp_dir().join(format!("redox_fbx_{name}_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        let models = load_fbx(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        models
    }

    #[test]
    fn cube_anim_fixture_yields_skeleton_clip_and_geometry() {
        let models = load_fixture(
            "cube_anim.fbx",
            include_bytes!("../tests/data/cube_anim.fbx"),
        );
        assert_eq!(models.len(), 1);
        let model = &models[0];
        assert!(model.skeleton.len() >= 2, "bones: {}", model.skeleton.len());
        assert_eq!(model.clips.len(), 1, "one animation stack");
        assert!(!model.clips[0].tracks.is_empty());
        assert!(!model.geometry.indices.is_empty());
        model.geometry.validate(model.skeleton.len()).unwrap();
    }

    #[test]
    fn half_skinned_fixture_carries_real_skin_weights() {
        let models = load_fixture(
            "half_skinned.fbx",
            include_bytes!("../tests/data/half_skinned.fbx"),
        );
        let model = &models[0];
        assert!(model.skeleton.len() >= 2, "bones: {}", model.skeleton.len());
        // Rigidly bound per vertex, but bound to real bones (not just the root).
        let skinned = model
            .geometry
            .joints
            .iter()
            .any(|joints| joints.iter().any(|&bone| bone != 0));
        assert!(skinned, "some vertex is bound to a non-root bone");
        model.geometry.validate(model.skeleton.len()).unwrap();
    }

    #[test]
    fn garbage_bytes_are_an_error_not_a_panic() {
        let dir = std::env::temp_dir().join(format!("redox_fbx_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bad = dir.join("bad.fbx");
        std::fs::write(&bad, b"this is not an fbx file").unwrap();
        let err = load_fbx(&bad).unwrap_err();
        assert!(!err.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
