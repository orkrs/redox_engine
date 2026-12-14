//! glTF / GLB import of skinned meshes: skeleton, bind-pose geometry and animation clips.
//!
//! Only nodes that have both a mesh and a skin are imported. The mesh node's own transform is
//! rejected when non-identity (F7-02). Cubic-spline channels are densified into linear keys
//! at import, STEP channels keep their value (both F7-02). Images are decoded to RGBA8 and
//! carried on the model with its (single, v1) material (F7-01).

use std::collections::HashMap;

use redox_math::{Mat4, Quat, Vec3};

use crate::{
    AnimationClip, DecodedImage, Keyframe, MorphTarget, Skeleton, SkinnedGeometry, SkinnedMaterial,
    SkinnedModel,
};

/// Loads every skinned mesh in a `.glb` / self-contained `.gltf` byte slice.
pub fn load_glb(bytes: &[u8]) -> Result<Vec<SkinnedModel>, String> {
    let (document, buffers, images) = gltf::import_slice(bytes).map_err(|e| e.to_string())?;
    let images = decode_images(&images)?;
    let mut models = Vec::new();
    for node in document.nodes() {
        if let (Some(mesh), Some(skin)) = (node.mesh(), node.skin()) {
            models.push(build_model(&document, &buffers, &images, &mesh, &skin)?);
        }
    }
    Ok(models)
}

/// Normalizes decoded glTF images to RGBA8. Formats beyond the 8-bit color
/// ones are rejected loudly instead of being silently approximated.
fn decode_images(images: &[gltf::image::Data]) -> Result<Vec<DecodedImage>, String> {
    let mut out = Vec::with_capacity(images.len());
    for image in images {
        let rgba = match image.format {
            gltf::image::Format::R8G8B8A8 => image.pixels.clone(),
            gltf::image::Format::R8G8B8 => image
                .pixels
                .chunks_exact(3)
                .flat_map(|p| [p[0], p[1], p[2], 255])
                .collect(),
            gltf::image::Format::R8 => image.pixels.iter().flat_map(|&v| [v, v, v, 255]).collect(),
            other => {
                return Err(format!(
                    "unsupported glTF image format {other:?} for skinned import (R8/R8G8B8/R8G8B8A8 supported)"
                ));
            }
        };
        let expected = (image.width as usize)
            .checked_mul(image.height as usize)
            .and_then(|n| n.checked_mul(4));
        if expected != Some(rgba.len()) {
            return Err("decoded image size does not match its dimensions".to_string());
        }
        out.push(DecodedImage {
            width: image.width,
            height: image.height,
            rgba,
        });
    }
    Ok(out)
}

/// The mesh's single material (v1): primitives disagreeing on the material
/// are an import error rather than a silent first-wins. Primitives without
/// a material (glTF default) ride along with the one real material, if any.
fn build_materials(mesh: &gltf::Mesh) -> Result<Vec<SkinnedMaterial>, String> {
    fn image_index(info: Option<gltf::texture::Info>) -> Option<usize> {
        info.map(|t| t.texture().source().index())
    }
    let mut found: Option<(usize, SkinnedMaterial)> = None;
    for primitive in mesh.primitives() {
        let material = primitive.material();
        let Some(index) = material.index() else {
            continue;
        };
        match &found {
            Some((existing, _)) if *existing == index => continue,
            Some(_) => {
                return Err(
                    "skinned mesh primitives carry multiple materials; v1 supports one material per model"
                        .to_string(),
                );
            }
            None => {
                let pbr = material.pbr_metallic_roughness();
                found = Some((
                    index,
                    SkinnedMaterial {
                        name: material.name().unwrap_or_default().to_string(),
                        base_color: pbr.base_color_factor(),
                        metallic: pbr.metallic_factor(),
                        roughness: pbr.roughness_factor(),
                        base_color_image: image_index(pbr.base_color_texture()),
                        normal_image: material
                            .normal_texture()
                            .map(|t| t.texture().source().index()),
                        metallic_roughness_image: image_index(pbr.metallic_roughness_texture()),
                    },
                ));
            }
        }
    }
    Ok(found.map(|(_, m)| m).into_iter().collect())
}

fn build_model(
    document: &gltf::Document,
    buffers: &[gltf::buffer::Data],
    images: &[DecodedImage],
    mesh: &gltf::Mesh,
    skin: &gltf::Skin,
) -> Result<SkinnedModel, String> {
    let joint_nodes: Vec<usize> = skin.joints().map(|n| n.index()).collect();
    let mut skeleton = build_skeleton(document, skin, &joint_nodes);

    let reader = skin.reader(|b| Some(&buffers[b.index()]));
    if let Some(ibm) = reader.read_inverse_bind_matrices() {
        for (bone, m) in skeleton.bones.iter_mut().zip(ibm) {
            bone.inv_bind = Mat4::from_cols_array_2d(&m);
        }
    }

    let mut geometry = build_geometry(buffers, mesh)?;
    let target_count = geometry.morph_targets.len();
    if target_count > 0 {
        geometry.morph_defaults = mesh.weights().map_or_else(Vec::new, <[f32]>::to_vec);
    }
    geometry.validate(skeleton.len())?;
    let clips = build_clips(
        document,
        buffers,
        &skeleton,
        &joint_nodes,
        (mesh.index(), target_count),
    );
    Ok(SkinnedModel {
        skeleton,
        clips,
        geometry,
        materials: build_materials(mesh)?,
        images: images.to_vec(),
    })
}

fn build_skeleton(document: &gltf::Document, skin: &gltf::Skin, joint_nodes: &[usize]) -> Skeleton {
    let mut parent_of: HashMap<usize, usize> = HashMap::new();
    for node in document.nodes() {
        for child in node.children() {
            parent_of.insert(child.index(), node.index());
        }
    }
    let joint_of: HashMap<usize, usize> = joint_nodes
        .iter()
        .enumerate()
        .map(|(joint, node)| (*node, joint))
        .collect();

    let mut used = std::collections::HashSet::new();
    let bones = skin
        .joints()
        .enumerate()
        .map(|(i, node)| {
            let mut name = node.name().unwrap_or("joint").to_string();
            if !used.insert(name.clone()) {
                name = format!("{name}_{i}");
                used.insert(name.clone());
            }
            let parent = nearest_joint_ancestor(node.index(), &parent_of, &joint_of);
            let local = Mat4::from_cols_array_2d(&node.transform().matrix());
            (name, parent, local)
        })
        .collect();
    Skeleton::from_local_bind(bones)
}

fn nearest_joint_ancestor(
    node: usize,
    parent_of: &HashMap<usize, usize>,
    joint_of: &HashMap<usize, usize>,
) -> Option<usize> {
    let mut current = node;
    // Bounded walk: a malformed (cyclic) hierarchy cannot hang the importer.
    for _ in 0..parent_of.len() + 1 {
        current = *parent_of.get(&current)?;
        if let Some(joint) = joint_of.get(&current) {
            return Some(*joint);
        }
    }
    None
}

fn build_geometry(
    buffers: &[gltf::buffer::Data],
    mesh: &gltf::Mesh,
) -> Result<SkinnedGeometry, String> {
    let mut g = SkinnedGeometry::default();
    // Tangents are all-or-nothing: if any primitive has them, the others get a placeholder.
    let any_tangents = mesh
        .primitives()
        .any(|p| p.get(&gltf::Semantic::Tangents).is_some());
    // Morph targets are numbered by glTF order; every primitive of the mesh must have the same count.
    let target_count = mesh
        .primitives()
        .next()
        .map_or(0, |p| p.morph_targets().count());
    g.morph_targets = (0..target_count)
        .map(|i| MorphTarget {
            name: format!("morph_{i}"),
            ..Default::default()
        })
        .collect();
    // Per target: whether any primitive supplied positions, normals, tangents.
    let mut presence = vec![[false; 3]; target_count];
    for primitive in mesh.primitives() {
        let reader = primitive.reader(|b| Some(&buffers[b.index()]));
        let positions: Vec<[f32; 3]> = reader
            .read_positions()
            .ok_or("primitive has no POSITION")?
            .collect();
        let count = positions.len();
        let base = g.positions.len() as u32;

        let joints: Vec<[u16; 4]> = reader
            .read_joints(0)
            .ok_or("primitive has no JOINTS_0")?
            .into_u16()
            .collect();
        let weights: Vec<[f32; 4]> = reader
            .read_weights(0)
            .ok_or("primitive has no WEIGHTS_0")?
            .into_f32()
            .collect();
        let normals: Vec<[f32; 3]> = reader
            .read_normals()
            .map_or_else(|| vec![[0.0, 1.0, 0.0]; count], |n| n.collect());
        let uvs: Vec<[f32; 2]> = reader
            .read_tex_coords(0)
            .map_or_else(|| vec![[0.0; 2]; count], |t| t.into_f32().collect());
        let tangents: Option<Vec<[f32; 3]>> = reader
            .read_tangents()
            .map(|t| t.map(|v| [v[0], v[1], v[2]]).collect());
        let indices: Vec<u32> = reader
            .read_indices()
            .map_or_else(|| (0..count as u32).collect(), |i| i.into_u32().collect());

        if [joints.len(), weights.len(), normals.len(), uvs.len()]
            .iter()
            .any(|&n| n != count)
            || tangents.as_ref().is_some_and(|t| t.len() != count)
        {
            return Err("primitive attribute counts differ".to_string());
        }
        if primitive.morph_targets().count() != target_count {
            return Err("primitives have different morph target counts".to_string());
        }
        for ((target, flags), (pos, nor, tan)) in g
            .morph_targets
            .iter_mut()
            .zip(presence.iter_mut())
            .zip(reader.read_morph_targets())
        {
            let has = [
                append_deltas(&mut target.positions, pos.map(|p| p.collect()), count)?,
                append_deltas(&mut target.normals, nor.map(|n| n.collect()), count)?,
                append_deltas(&mut target.tangents, tan.map(|t| t.collect()), count)?,
            ];
            *flags = [flags[0] || has[0], flags[1] || has[1], flags[2] || has[2]];
        }
        if any_tangents {
            g.tangents
                .extend(tangents.unwrap_or_else(|| vec![[1.0, 0.0, 0.0]; count]));
        }
        g.positions.extend(positions);
        g.normals.extend(normals);
        g.uvs.extend(uvs);
        g.joints.extend(joints);
        g.weights.extend(weights);
        g.indices.extend(indices.into_iter().map(|i| i + base));
    }
    // Arrays that no primitive supplied stay empty (= not morphed), not zero-filled.
    for (target, flags) in g.morph_targets.iter_mut().zip(&presence) {
        if !flags[0] {
            target.positions.clear();
        }
        if !flags[1] {
            target.normals.clear();
        }
        if !flags[2] {
            target.tangents.clear();
        }
    }
    Ok(g)
}

/// Appends one primitive's morph deltas to `out`. A primitive without data for this array gets
/// zeros, which keeps the arrays aligned with the merged vertex order. Returns whether data existed.
fn append_deltas(
    out: &mut Vec<[f32; 3]>,
    deltas: Option<Vec<[f32; 3]>>,
    count: usize,
) -> Result<bool, String> {
    match deltas {
        Some(d) if d.len() == count => {
            out.extend(d);
            Ok(true)
        }
        Some(_) => Err("morph target size differs from its primitive".to_string()),
        None => {
            out.resize(out.len() + count, [0.0; 3]);
            Ok(false)
        }
    }
}

#[derive(Default)]
struct BoneChannels {
    translation: Vec<(f32, Vec3)>,
    rotation: Vec<(f32, Quat)>,
    scale: Vec<(f32, Vec3)>,
}

/// `mesh` is the mesh index of the imported node and its morph target count.
fn build_clips(
    document: &gltf::Document,
    buffers: &[gltf::buffer::Data],
    skeleton: &Skeleton,
    joint_nodes: &[usize],
    mesh: (usize, usize),
) -> Vec<AnimationClip> {
    let joint_of: HashMap<usize, usize> = joint_nodes
        .iter()
        .enumerate()
        .map(|(joint, node)| (*node, joint))
        .collect();
    let mut clips = Vec::new();
    for (index, animation) in document.animations().enumerate() {
        let mut channels: HashMap<usize, BoneChannels> = HashMap::new();
        let mut duration = 0.0f32;
        for channel in animation.channels() {
            let Some(&joint) = joint_of.get(&channel.target().node().index()) else {
                continue;
            };
            let reader = channel.reader(|b| Some(&buffers[b.index()]));
            let (Some(times), Some(outputs)) = (reader.read_inputs(), reader.read_outputs()) else {
                continue;
            };
            let times: Vec<f32> = times.collect();
            duration = duration.max(times.last().copied().unwrap_or(0.0));
            let cubic =
                channel.sampler().interpolation() == gltf::animation::Interpolation::CubicSpline;
            let bone = channels.entry(joint).or_default();
            match outputs {
                gltf::animation::util::ReadOutputs::Translations(v) => {
                    bone.translation = pair(&times, pick(v.map(Vec3::from).collect(), cubic));
                }
                gltf::animation::util::ReadOutputs::Rotations(r) => {
                    let q = r
                        .into_f32()
                        .map(|q| Quat::from_array(q).normalize())
                        .collect();
                    bone.rotation = pair(&times, pick(q, cubic));
                }
                gltf::animation::util::ReadOutputs::Scales(v) => {
                    bone.scale = pair(&times, pick(v.map(Vec3::from).collect(), cubic));
                }
                gltf::animation::util::ReadOutputs::MorphTargetWeights(_) => {}
            }
        }

        let (morph_weights, morph_end) = morph_frames(&animation, buffers, mesh.0, mesh.1);
        duration = duration.max(morph_end);
        let mut clip = AnimationClip {
            name: animation
                .name()
                .map_or_else(|| format!("clip_{index}"), str::to_string),
            duration,
            morph_weights,
            ..Default::default()
        };
        for (joint, data) in channels {
            clip.tracks.insert(
                skeleton.bones[joint].name.clone(),
                keyframes(skeleton, joint, &data),
            );
        }
        clips.push(clip);
    }
    clips
}

/// Morph-weight keyframes of the channel that targets the imported mesh node, and that channel's
/// last key time. Channels of other nodes are ignored: one mesh per model is supported.
fn morph_frames(
    animation: &gltf::Animation,
    buffers: &[gltf::buffer::Data],
    mesh_index: usize,
    target_count: usize,
) -> (Vec<(f32, Vec<f32>)>, f32) {
    if target_count == 0 {
        return (Vec::new(), 0.0);
    }
    for channel in animation.channels() {
        if channel.target().node().mesh().map(|m| m.index()) != Some(mesh_index) {
            continue;
        }
        let reader = channel.reader(|b| Some(&buffers[b.index()]));
        let (Some(times), Some(gltf::animation::util::ReadOutputs::MorphTargetWeights(weights))) =
            (reader.read_inputs(), reader.read_outputs())
        else {
            continue;
        };
        let times: Vec<f32> = times.collect();
        let values: Vec<f32> = weights.into_f32().collect();
        // Cubic splines store (in-tangents, values, out-tangents) blocks per key; keep the values.
        let cubic =
            channel.sampler().interpolation() == gltf::animation::Interpolation::CubicSpline;
        let stride = if cubic {
            3 * target_count
        } else {
            target_count
        };
        if values.len() != times.len() * stride {
            continue;
        }
        let value_offset = if cubic { target_count } else { 0 };
        let frames = times
            .iter()
            .copied()
            .zip(values.chunks_exact(stride))
            .map(|(time, block)| {
                let start = value_offset;
                (time, block[start..start + target_count].to_vec())
            })
            .collect();
        return (frames, times.last().copied().unwrap_or(0.0));
    }
    (Vec::new(), 0.0)
}

/// Cubic-spline outputs come as (in-tangent, value, out-tangent) triples: keep the value.
fn pick<T: Copy>(values: Vec<T>, cubic: bool) -> Vec<T> {
    if cubic {
        values.chunks_exact(3).map(|c| c[1]).collect()
    } else {
        values
    }
}

fn pair<T>(times: &[f32], values: Vec<T>) -> Vec<(f32, T)> {
    times.iter().copied().zip(values).collect()
}

fn keyframes(skeleton: &Skeleton, joint: usize, data: &BoneChannels) -> Vec<Keyframe> {
    let bind = crate::BoneTransform::from_mat4(skeleton.bones[joint].bind_pose);
    let mut times: Vec<f32> = data
        .translation
        .iter()
        .map(|k| k.0)
        .chain(data.rotation.iter().map(|k| k.0))
        .chain(data.scale.iter().map(|k| k.0))
        .collect();
    times.sort_by(f32::total_cmp);
    times.dedup();
    times
        .into_iter()
        .map(|time| Keyframe {
            time,
            translation: sample(&data.translation, time, bind.translation, Vec3::lerp),
            rotation: sample(&data.rotation, time, bind.rotation, |a, b, t| a.slerp(b, t)),
            scale: sample(&data.scale, time, bind.scale, Vec3::lerp),
        })
        .collect()
}

fn sample<T: Copy>(keys: &[(f32, T)], time: f32, default: T, lerp: impl Fn(T, T, f32) -> T) -> T {
    let next = keys.partition_point(|k| k.0 <= time);
    match (next.checked_sub(1).map(|i| keys[i]), keys.get(next)) {
        (None, None) => default,
        (None, Some(b)) => b.1,
        (Some(a), None) => a.1,
        (Some(a), Some(b)) => lerp(
            a.1,
            b.1,
            ((time - a.0) / (b.0 - a.0).max(f32::EPSILON)).clamp(0.0, 1.0),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Pose;

    fn bytes_f32(values: &[f32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    /// One triangle skinned to two joints (root, tip) with a 90 degree tip rotation clip.
    fn sample_glb() -> Vec<u8> {
        sample_glb_with(false)
    }

    /// Same asset; `tangents` adds a TANGENT vec4 accessor (xyz is the tangent, w the handedness).
    fn sample_glb_with(tangents: bool) -> Vec<u8> {
        let mut bin = Vec::new();
        bin.extend(bytes_f32(&[0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.2, 0.5, 0.0])); // positions @0
        bin.extend(bytes_f32(&[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0])); // normals @36
        bin.extend([0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0]); // joints u8 @72
        bin.extend(bytes_f32(&[
            1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.5, 0.5, 0.0, 0.0,
        ])); // weights @84
        bin.extend([0u8, 0, 1, 0, 2, 0, 0, 0]); // indices u16 + pad @132
        #[rustfmt::skip]
        bin.extend(bytes_f32(&[
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, -1.0, 0.0, 1.0,
        ])); // inverse bind matrices @140
        bin.extend(bytes_f32(&[0.0, 1.0])); // anim times @268
        let h = std::f32::consts::FRAC_1_SQRT_2;
        bin.extend(bytes_f32(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, h, h])); // rotations @276
        assert_eq!(bin.len(), 308);
        if tangents {
            // Vertex tangents @308: (1,0,0,1), (0,0,1,-1), (1,0,0,1).
            bin.extend(bytes_f32(&[
                1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, -1.0, 1.0, 0.0, 0.0, 1.0,
            ]));
        }
        let template = r#"{
          "asset": {"version": "2.0"},
          "scene": 0,
          "scenes": [{"nodes": [0, 1]}],
          "nodes": [
            {"name": "Body", "mesh": 0, "skin": 0},
            {"name": "root", "children": [2]},
            {"name": "tip", "translation": [0, 1, 0]}
          ],
          "meshes": [{"primitives": [{"attributes":
            {"POSITION": 0, "NORMAL": 1, "JOINTS_0": 2, "WEIGHTS_0": 3__TANGENT_ATTR__}, "indices": 4}]}],
          "skins": [{"joints": [1, 2], "inverseBindMatrices": 5}],
          "animations": [{"name": "bend",
            "samplers": [{"input": 6, "output": 7, "interpolation": "LINEAR"}],
            "channels": [{"sampler": 0, "target": {"node": 2, "path": "rotation"}}]}],
          "buffers": [{"byteLength": __BIN_LEN__}],
          "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": 36},
            {"buffer": 0, "byteOffset": 36, "byteLength": 36},
            {"buffer": 0, "byteOffset": 72, "byteLength": 12},
            {"buffer": 0, "byteOffset": 84, "byteLength": 48},
            {"buffer": 0, "byteOffset": 132, "byteLength": 6},
            {"buffer": 0, "byteOffset": 140, "byteLength": 128},
            {"buffer": 0, "byteOffset": 268, "byteLength": 8},
            {"buffer": 0, "byteOffset": 276, "byteLength": 32}__TANGENT_VIEW__
          ],
          "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
             "min": [0, 0, 0], "max": [0.2, 1, 0]},
            {"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3"},
            {"bufferView": 2, "componentType": 5121, "count": 3, "type": "VEC4"},
            {"bufferView": 3, "componentType": 5126, "count": 3, "type": "VEC4"},
            {"bufferView": 4, "componentType": 5123, "count": 3, "type": "SCALAR"},
            {"bufferView": 5, "componentType": 5126, "count": 2, "type": "MAT4"},
            {"bufferView": 6, "componentType": 5126, "count": 2, "type": "SCALAR", "min": [0], "max": [1]},
            {"bufferView": 7, "componentType": 5126, "count": 2, "type": "VEC4"}__TANGENT_ACC__
          ]
        }"#;
        let json = template
            .replace("__BIN_LEN__", &bin.len().to_string())
            .replace(
                "__TANGENT_ATTR__",
                if tangents { r#", "TANGENT": 8"# } else { "" },
            )
            .replace(
                "__TANGENT_VIEW__",
                if tangents {
                    r#", {"buffer": 0, "byteOffset": 308, "byteLength": 48}"#
                } else {
                    ""
                },
            )
            .replace(
                "__TANGENT_ACC__",
                if tangents {
                    r#", {"bufferView": 8, "componentType": 5126, "count": 3, "type": "VEC4"}"#
                } else {
                    ""
                },
            );
        glb(&json, &bin)
    }

    fn glb(json: &str, bin: &[u8]) -> Vec<u8> {
        let mut json = json.as_bytes().to_vec();
        while !json.len().is_multiple_of(4) {
            json.push(b' ');
        }
        let mut bin = bin.to_vec();
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let total = 12 + 8 + json.len() + 8 + bin.len();
        let mut out = Vec::with_capacity(total);
        out.extend(b"glTF");
        out.extend(2u32.to_le_bytes());
        out.extend((total as u32).to_le_bytes());
        out.extend((json.len() as u32).to_le_bytes());
        out.extend(b"JSON");
        out.extend(&json);
        out.extend((bin.len() as u32).to_le_bytes());
        out.extend(b"BIN\0");
        out.extend(&bin);
        out
    }

    #[test]
    fn imports_skeleton_geometry_and_clip() {
        let models = load_glb(&sample_glb()).expect("valid GLB");
        assert_eq!(models.len(), 1);
        let model = &models[0];

        assert_eq!(model.skeleton.len(), 2);
        assert_eq!(model.skeleton.bones[0].name, "root");
        assert_eq!(model.skeleton.bones[1].parent, Some(0));
        let ibm_tip = model.skeleton.bones[1].inv_bind.transform_point3(Vec3::Y);
        assert!(
            ibm_tip.length() < 1.0e-5,
            "inverse bind moves tip origin back to zero"
        );

        assert_eq!(model.geometry.vertex_count(), 3);
        assert_eq!(model.geometry.indices, vec![0, 1, 2]);
        assert_eq!(model.geometry.joints[2], [0, 1, 0, 0]);
        assert!((model.geometry.weights[2][0] - 0.5).abs() < 1.0e-6);

        assert_eq!(model.clips.len(), 1);
        assert_eq!(model.clips[0].name, "bend");
        assert_eq!(model.clips[0].duration, 1.0);
        assert_eq!(model.clips[0].tracks["tip"].len(), 2);
    }

    #[test]
    fn imported_clip_bends_the_skinned_vertex() {
        let model = load_glb(&sample_glb()).unwrap().remove(0);
        let local = model.clips[0].sample(&model.skeleton, 1.0, false);
        let pose = Pose::from_local(&model.skeleton, &local);
        let (mut p, mut n) = (Vec::new(), Vec::new());
        model
            .geometry
            .deform_into(&pose.skin_matrices(&model.skeleton), &mut p, &mut n);
        // Vertex 1 is fully on the tip joint at (0,1,0): rotating it 90 deg about Z around its
        // own origin leaves it in place.
        assert!(Vec3::from(p[1]).distance(Vec3::Y) < 1.0e-4);
        // Vertex 0 is on the root and does not move.
        assert!(Vec3::from(p[0]).length() < 1.0e-5);
        // Vertex 2 is half on the tip joint, so it must have moved.
        assert!(Vec3::from(p[2]).distance(Vec3::new(0.2, 0.5, 0.0)) > 0.05);
    }

    #[test]
    fn garbage_input_is_an_error() {
        assert!(load_glb(b"not a glb").is_err());
    }

    #[test]
    fn the_gltf_import_reads_tangents() {
        let model = load_glb(&sample_glb_with(true))
            .expect("valid GLB")
            .remove(0);
        let geometry = &model.geometry;
        assert!(geometry.has_tangents());
        assert_eq!(geometry.tangents.len(), 3);
        assert_eq!(geometry.tangents[0], [1.0, 0.0, 0.0]);
        assert_eq!(geometry.tangents[1], [0.0, 0.0, 1.0]);
    }

    #[test]
    fn the_gltf_import_without_a_tangent_accessor_has_none() {
        let model = load_glb(&sample_glb()).expect("valid GLB").remove(0);
        assert!(!model.geometry.has_tangents());
    }
}
