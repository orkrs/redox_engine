//! glTF / GLB import of skinned meshes: skeleton, bind-pose geometry and animation clips.
//!
//! Only nodes that have both a mesh and a skin are imported. The legacy direct
//! loader rejects nonidentity mesh nodes; the editor path follows glTF 2.0
//! §3.7.3.2 and ignores only the skinned mesh node placement, not joint transforms.
//! Cubic-spline and STEP
//! channels are densified into linear keys at import (F7-02). Images are decoded to RGBA8 and
//! carried on the model with its (single, v1) material (F7-01).

use std::collections::{HashMap, HashSet};

use redox_math::{Mat4, Quat, Vec3};

use crate::{
    AnimationClip, DecodedImage, Keyframe, MorphTarget, Skeleton, SkinnedGeometry, SkinnedMaterial,
    SkinnedModel,
};

/// Detects a glTF skin binding without decoding buffer or image payloads.
pub fn has_skinned_mesh(bytes: &[u8]) -> bool {
    gltf::Gltf::from_slice(bytes)
        .is_ok_and(|asset| asset.nodes().any(|node| node.mesh().is_some() && node.skin().is_some()))
}

/// Loads every skinned mesh in a `.glb` / self-contained `.gltf` byte slice.
pub fn load_glb(bytes: &[u8]) -> Result<Vec<SkinnedModel>, String> {
    let (document, buffers, images) = gltf::import_slice(bytes).map_err(|e| e.to_string())?;
    from_imported_gltf(&document, &buffers, &images)
}

/// Builds rigs from a validated payload under the legacy direct-loader contract.
pub fn from_imported_gltf(
    document: &gltf::Document,
    buffers: &[gltf::buffer::Data],
    images: &[gltf::image::Data],
) -> Result<Vec<SkinnedModel>, String> {
    build_imported_rigs(document, buffers, images, false)
}

/// Builds rigs for the selected editor viewport scene. glTF 2.0 §3.7.3.2
/// applies only joints and inverse binds, not the skinned mesh node's transform.
/// The viewport must apply only its external actor transform to these vertices.
pub fn from_imported_gltf_editor_preview(
    document: &gltf::Document,
    buffers: &[gltf::buffer::Data],
    images: &[gltf::image::Data],
) -> Result<Vec<SkinnedModel>, String> {
    build_imported_rigs(document, buffers, images, true)
}

fn build_imported_rigs(
    document: &gltf::Document,
    buffers: &[gltf::buffer::Data],
    images: &[gltf::image::Data],
    editor_preview: bool,
) -> Result<Vec<SkinnedModel>, String> {
    // Match the static viewport's selected scene. An inactive-scene rig must
    // never replace an active static part merely because it has one draw.
    let active = if editor_preview {
        document.default_scene().or_else(|| document.scenes().next()).map(|scene| {
            let mut active = HashSet::new();
            let mut pending: Vec<_> = scene.nodes().collect();
            while let Some(node) = pending.pop() {
                if active.insert(node.index()) {
                    pending.extend(node.children());
                }
            }
            active
        })
    } else {
        None
    };
    let images = decode_images(images)?;
    let mut models = Vec::new();
    for node in document.nodes() {
        if active.as_ref().is_some_and(|ids| !ids.contains(&node.index())) {
            continue;
        }
        if let (Some(mesh), Some(skin)) = (node.mesh(), node.skin()) {
            let local = Mat4::from_cols_array_2d(&node.transform().matrix());
            if !editor_preview && !mat4_is_identity(local) {
                return Err(format!(
                    "mesh node {} has a non-identity transform; v1 skinned import requires identity mesh-node transforms",
                    node.index()
                ));
            }
            models.push(build_model(document, buffers, &images, &mesh, &skin)?);
        }
    }
    Ok(models)
}

fn mat4_is_identity(m: Mat4) -> bool {
    m.to_cols_array()
        .iter()
        .zip(Mat4::IDENTITY.to_cols_array())
        .all(|(a, b)| (a - b).abs() <= 1e-6)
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
            // Accumulate any non-joint ancestors between this joint and its
            // nearest joint ancestor: their transforms are part of the
            // bone's local bind transform (F7-02).
            let mut acc = Mat4::IDENTITY;
            let mut cur = node.index();
            while let Some(&p) = parent_of.get(&cur) {
                if joint_of.contains_key(&p) {
                    break;
                }
                let parent_local = Mat4::from_cols_array_2d(
                    &document
                        .nodes()
                        .nth(p)
                        .expect("parent node exists")
                        .transform()
                        .matrix(),
                );
                acc = parent_local * acc;
                cur = p;
            }
            let local = acc * Mat4::from_cols_array_2d(&node.transform().matrix());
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
    // Tangents are all-or-nothing: if any primitive lacks them, the merged
    // geometry carries none and the render bind generates Lengyel tangents
    // instead of placeholder [1,0,0] frames (F7-08).
    let all_tangents = {
        let mut count = 0usize;
        let mut all = true;
        for p in mesh.primitives() {
            count += 1;
            if p.get(&gltf::Semantic::Tangents).is_none() {
                all = false;
            }
        }
        count > 0 && all
    };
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
        if all_tangents {
            g.tangents
                .extend(tangents.expect("all primitives carry tangents"));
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

/// One cubic-spline key (glTF CUBICSPLINE triple: in-tangent, value,
/// out-tangent) at `time`.
#[derive(Clone, Copy)]
struct CubicKey<T> {
    time: f32,
    in_tangent: T,
    value: T,
    out_tangent: T,
}

/// A bone channel as authored: linear pairs, held (STEP) pairs, or cubic
/// keys. Cubic and STEP channels are densified into linear pairs at import
/// (F7-02), so the runtime sampler stays purely linear/slerp.
enum Channel<T> {
    Linear(Vec<(f32, T)>),
    Step(Vec<(f32, T)>),
    Cubic(Vec<CubicKey<T>>),
}

impl<T> Default for Channel<T> {
    fn default() -> Self {
        Channel::Linear(Vec::new())
    }
}

#[derive(Default)]
struct BoneChannels {
    translation: Channel<Vec3>,
    rotation: Channel<Quat>,
    scale: Channel<Vec3>,
}

/// Interpolation kind of a glTF sampler, lifted out of the match.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Interp {
    Linear,
    Step,
    Cubic,
}

fn interp_of(channel: &gltf::animation::Channel<'_>) -> Interp {
    match channel.sampler().interpolation() {
        gltf::animation::Interpolation::CubicSpline => Interp::Cubic,
        gltf::animation::Interpolation::Step => Interp::Step,
        gltf::animation::Interpolation::Linear => Interp::Linear,
    }
}

/// Hermite basis weights at `u` for (value0, out_tangent0, value1,
/// in_tangent1) with segment span `dt` (tangents are per-second derivatives).
fn hermite_basis(u: f32) -> (f32, f32, f32, f32) {
    let u2 = u * u;
    let u3 = u2 * u;
    (
        2.0 * u3 - 3.0 * u2 + 1.0,
        u3 - 2.0 * u2 + u,
        -2.0 * u3 + 3.0 * u2,
        u3 - u2,
    )
}

fn hermite_vec3(a: &CubicKey<Vec3>, b: &CubicKey<Vec3>, u: f32) -> Vec3 {
    let dt = b.time - a.time;
    let (h00, h10, h01, h11) = hermite_basis(u);
    a.value * h00 + a.out_tangent * (h10 * dt) + b.value * h01 + b.in_tangent * (h11 * dt)
}

fn hermite_quat(a: &CubicKey<Quat>, b: &CubicKey<Quat>, u: f32) -> Quat {
    // Component-wise Hermite in R4, then normalize (documented F7-02
    // semantics; exact for fixed-axis spins, approximate for general arcs).
    let dt = b.time - a.time;
    let (h00, h10, h01, h11) = hermite_basis(u);
    let q = a.value * h00 + a.out_tangent * (h10 * dt) + b.value * h01 + b.in_tangent * (h11 * dt);
    q.normalize()
}

fn hermite_weights(a: &CubicKey<Vec<f32>>, b: &CubicKey<Vec<f32>>, u: f32) -> Vec<f32> {
    let dt = b.time - a.time;
    let (h00, h10, h01, h11) = hermite_basis(u);
    a.value
        .iter()
        .zip(&a.out_tangent)
        .zip(&b.value)
        .zip(&b.in_tangent)
        .map(|(((v0, m0), v1), m1)| v0 * h00 + m0 * (h10 * dt) + v1 * h01 + m1 * (h11 * dt))
        .collect()
}

/// Adaptive cubic densification: test the quarter points and midpoint
/// against each local chord, then split only where curvature requires it.
/// Midpoint-only testing misses cubic segments with an inflection centred
/// on the sampled interval. The error bound is sampled, not analytic;
/// at most 64 intervals per authored segment.
fn densify_cubic<T: Clone>(
    keys: &[CubicKey<T>],
    eval_cubic: &(dyn Fn(&CubicKey<T>, &CubicKey<T>, f32) -> T + '_),
    eval_linear: &(dyn Fn(&T, &T, f32) -> T + '_),
    deviation: &(dyn Fn(&T, &T) -> f32 + '_),
    tolerance: f32,
) -> Vec<(f32, T)> {
    fn append_segment<T: Clone>(
        left: (f32, &T),
        right: (f32, &T),
        depth: u8,
        sample: &impl Fn(f32) -> T,
        within_tolerance: &impl Fn(&T, &T, &T, f32) -> bool,
        append: &mut impl FnMut(f32, T),
    ) {
        let (u0, a) = left;
        let (u1, b) = right;
        const MAX_DEPTH: u8 = 6;
        if depth == MAX_DEPTH {
            append(u1, b.clone());
            return;
        }

        let span = u1 - u0;
        let mid_u = u0 + 0.5 * span;
        let mid = sample(mid_u);
        if within_tolerance(&mid, a, b, 0.5)
            && within_tolerance(&sample(u0 + 0.25 * span), a, b, 0.25)
            && within_tolerance(&sample(u0 + 0.75 * span), a, b, 0.75)
        {
            append(u1, b.clone());
        } else {
            append_segment(
                left,
                (mid_u, &mid),
                depth + 1,
                sample,
                within_tolerance,
                append,
            );
            append_segment(
                (mid_u, &mid),
                (u1, b),
                depth + 1,
                sample,
                within_tolerance,
                append,
            );
        }
    }

    let Some(first) = keys.first() else {
        return Vec::new();
    };
    let mut out = vec![(first.time, first.value.clone())];
    for pair in keys.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        append_segment(
            (0.0, &a.value),
            (1.0, &b.value),
            0,
            &|u| eval_cubic(a, b, u),
            &|cubic, start, end, u| deviation(cubic, &eval_linear(start, end, u)) <= tolerance,
            &mut |u, value| {
                let time = if u == 1.0 {
                    b.time
                } else {
                    a.time + (b.time - a.time) * u
                };
                out.push((time, value));
            },
        );
    }
    out
}

/// STEP densification: hold each value until just before the next key, so
/// plain linear sampling reproduces the step within a sub-frame epsilon
/// sliver at each jump.
fn densify_step<T: Clone>(keys: &[(f32, T)]) -> Vec<(f32, T)> {
    let mut out = Vec::with_capacity(keys.len() * 2);
    for (i, &(time, ref value)) in keys.iter().enumerate() {
        out.push((time, value.clone()));
        if let Some(&(next_time, _)) = keys.get(i + 1) {
            let span = next_time - time;
            let eps = (span * 0.001).min(1e-4);
            if eps > 0.0 && eps < span {
                out.push((next_time - eps, value.clone()));
            }
        }
    }
    out
}

fn densify_vec3(channel: &Channel<Vec3>) -> Vec<(f32, Vec3)> {
    match channel {
        Channel::Linear(pairs) => pairs.clone(),
        Channel::Step(pairs) => densify_step(pairs),
        Channel::Cubic(keys) => densify_cubic(
            keys,
            &|a, b, u| hermite_vec3(a, b, u),
            &|a, b, u| a.lerp(*b, u),
            &|a, b| (*a - *b).length(),
            1e-4,
        ),
    }
}

fn densify_quat(channel: &Channel<Quat>) -> Vec<(f32, Quat)> {
    match channel {
        Channel::Linear(pairs) => pairs.clone(),
        Channel::Step(pairs) => densify_step(pairs),
        Channel::Cubic(keys) => densify_cubic(
            keys,
            &|a, b, u| hermite_quat(a, b, u),
            &|a, b, u| a.slerp(*b, u),
            &|a, b| {
                let dot = a.dot(*b).abs().clamp(-1.0, 1.0);
                2.0 * dot.acos()
            },
            1e-3,
        ),
    }
}

fn densify_weights(channel: &Channel<Vec<f32>>) -> Vec<(f32, Vec<f32>)> {
    match channel {
        Channel::Linear(pairs) => pairs.clone(),
        Channel::Step(pairs) => densify_step(pairs),
        Channel::Cubic(keys) => densify_cubic(
            keys,
            &|a, b, u| hermite_weights(a, b, u),
            &|a, b, u| {
                a.iter()
                    .zip(b.iter())
                    .map(|(x, y)| x + (y - x) * u)
                    .collect()
            },
            &|a, b| {
                a.iter()
                    .zip(b.iter())
                    .map(|(x, y)| (x - y).abs())
                    .fold(0.0f32, f32::max)
            },
            1e-4,
        ),
    }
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
            let interp = interp_of(&channel);
            let bone = channels.entry(joint).or_default();
            match outputs {
                gltf::animation::util::ReadOutputs::Translations(v) => {
                    bone.translation = channel_vec3(&times, v.map(Vec3::from).collect(), interp);
                }
                gltf::animation::util::ReadOutputs::Rotations(r) => {
                    bone.rotation = channel_quat(
                        &times,
                        r.into_f32().map(|q| Quat::from_array(q)).collect(),
                        interp,
                    );
                }
                gltf::animation::util::ReadOutputs::Scales(v) => {
                    bone.scale = channel_vec3(&times, v.map(Vec3::from).collect(), interp);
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
        let interp = interp_of(&channel);
        let channel_data = match interp {
            Interp::Cubic => {
                let stride = 3 * target_count;
                if values.len() != times.len() * stride {
                    continue;
                }
                let keys = times
                    .iter()
                    .copied()
                    .zip(values.chunks_exact(stride))
                    .map(|(time, block)| CubicKey {
                        time,
                        in_tangent: block[..target_count].to_vec(),
                        value: block[target_count..2 * target_count].to_vec(),
                        out_tangent: block[2 * target_count..].to_vec(),
                    })
                    .collect();
                Channel::Cubic(keys)
            }
            Interp::Step => {
                if values.len() != times.len() * target_count {
                    continue;
                }
                Channel::Step(
                    times
                        .iter()
                        .copied()
                        .zip(values.chunks_exact(target_count))
                        .map(|(time, block)| (time, block.to_vec()))
                        .collect(),
                )
            }
            Interp::Linear => {
                if values.len() != times.len() * target_count {
                    continue;
                }
                Channel::Linear(
                    times
                        .iter()
                        .copied()
                        .zip(values.chunks_exact(target_count))
                        .map(|(time, block)| (time, block.to_vec()))
                        .collect(),
                )
            }
        };
        return (
            densify_weights(&channel_data),
            times.last().copied().unwrap_or(0.0),
        );
    }
    (Vec::new(), 0.0)
}

fn channel_vec3(times: &[f32], values: Vec<Vec3>, interp: Interp) -> Channel<Vec3> {
    match interp {
        Interp::Linear => Channel::Linear(pair(times, values)),
        Interp::Step => Channel::Step(pair(times, values)),
        Interp::Cubic => Channel::Cubic(cubic_keys(times, values)),
    }
}

fn channel_quat(times: &[f32], raw: Vec<Quat>, interp: Interp) -> Channel<Quat> {
    match interp {
        Interp::Cubic => Channel::Cubic(
            times
                .iter()
                .copied()
                .zip(raw.chunks_exact(3))
                .map(|(time, c)| CubicKey {
                    time,
                    in_tangent: c[0],
                    value: c[1].normalize(),
                    out_tangent: c[2],
                })
                .collect(),
        ),
        Interp::Step => Channel::Step(pair(times, raw.iter().map(|q| q.normalize()).collect())),
        Interp::Linear => Channel::Linear(pair(times, raw.iter().map(|q| q.normalize()).collect())),
    }
}

/// Cubic-spline outputs come as (in-tangent, value, out-tangent) triples.
fn cubic_keys<T: Copy>(times: &[f32], values: Vec<T>) -> Vec<CubicKey<T>> {
    times
        .iter()
        .copied()
        .zip(values.chunks_exact(3))
        .map(|(time, c)| CubicKey {
            time,
            in_tangent: c[0],
            value: c[1],
            out_tangent: c[2],
        })
        .collect()
}

fn pair<T>(times: &[f32], values: Vec<T>) -> Vec<(f32, T)> {
    times.iter().copied().zip(values).collect()
}

fn keyframes(skeleton: &Skeleton, joint: usize, data: &BoneChannels) -> Vec<Keyframe> {
    let bind = crate::BoneTransform::from_mat4(skeleton.bones[joint].bind_pose);
    // Cubic/STEP channels densify to linear pairs first (F7-02), then the
    // usual merged-time sampling runs over the dense keys.
    let translation = densify_vec3(&data.translation);
    let rotation = densify_quat(&data.rotation);
    let scale = densify_vec3(&data.scale);
    let mut times: Vec<f32> = translation
        .iter()
        .map(|k| k.0)
        .chain(rotation.iter().map(|k| k.0))
        .chain(scale.iter().map(|k| k.0))
        .collect();
    times.sort_by(f32::total_cmp);
    times.dedup();
    times
        .into_iter()
        .map(|time| Keyframe {
            time,
            translation: sample(&translation, time, bind.translation, Vec3::lerp),
            rotation: sample(&rotation, time, bind.rotation, |a, b, t| a.slerp(b, t)),
            scale: sample(&scale, time, bind.scale, Vec3::lerp),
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

    /// Builds a GLB like `sample_glb_with` but with a custom animation
    /// channel (interpolation/path/times/outputs) and custom `nodes` JSON.
    fn animated_glb(
        nodes_json: &str,
        target: usize,
        skin_tip: usize,
        interp: &str,
        path: &str,
        times: &[f32],
        outputs: &[f32],
    ) -> Vec<u8> {
        let mut bin = Vec::new();
        bin.extend(bytes_f32(&[0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.2, 0.5, 0.0]));
        bin.extend(bytes_f32(&[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0]));
        bin.extend([0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0]);
        bin.extend(bytes_f32(&[
            1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.5, 0.5, 0.0, 0.0,
        ]));
        bin.extend([0u8, 0, 1, 0, 2, 0, 0, 0]);
        bin.extend(bytes_f32(&[
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0,
            0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 1.0,
        ]));
        let times_off = bin.len();
        bin.extend(bytes_f32(times));
        let out_off = bin.len();
        bin.extend(bytes_f32(outputs));
        let out_count = match path {
            "rotation" => outputs.len() / 4,
            _ => outputs.len() / 3,
        };
        let out_type = if path == "rotation" { "VEC4" } else { "VEC3" };
        let template = r#"{
          "asset": {"version": "2.0"},
          "scene": 0,
          "scenes": [{"nodes": [0, 1]}],
          "nodes": __NODES__,
          "meshes": [{"primitives": [{"attributes":
            {"POSITION": 0, "NORMAL": 1, "JOINTS_0": 2, "WEIGHTS_0": 3}, "indices": 4}]}],
          "skins": [{"joints": [1, __TIP2__], "inverseBindMatrices": 5}],
          "animations": [{"name": "anim",
            "samplers": [{"input": 6, "output": 7, "interpolation": "__INTERP__"}],
            "channels": [{"sampler": 0, "target": {"node": __TARGET__, "path": "__PATH__"}}]}],
          "buffers": [{"byteLength": __BIN_LEN__}],
          "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": 36},
            {"buffer": 0, "byteOffset": 36, "byteLength": 36},
            {"buffer": 0, "byteOffset": 72, "byteLength": 12},
            {"buffer": 0, "byteOffset": 84, "byteLength": 48},
            {"buffer": 0, "byteOffset": 132, "byteLength": 6},
            {"buffer": 0, "byteOffset": 140, "byteLength": 128},
            {"buffer": 0, "byteOffset": __TIMES_OFF__, "byteLength": __TIMES_LEN__},
            {"buffer": 0, "byteOffset": __OUT_OFF__, "byteLength": __OUT_LEN__}
          ],
          "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
             "min": [0, 0, 0], "max": [0.2, 1, 0]},
            {"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3"},
            {"bufferView": 2, "componentType": 5121, "count": 3, "type": "VEC4"},
            {"bufferView": 3, "componentType": 5126, "count": 3, "type": "VEC4"},
            {"bufferView": 4, "componentType": 5123, "count": 3, "type": "SCALAR"},
            {"bufferView": 5, "componentType": 5126, "count": 2, "type": "MAT4"},
            {"bufferView": 6, "componentType": 5126, "count": __NTIMES__, "type": "SCALAR", "min": [0], "max": [1]},
            {"bufferView": 7, "componentType": 5126, "count": __OUT_COUNT__, "type": "__OUT_TYPE__"}
          ]
        }"#;
        let tip2 = skin_tip;
        let json = template
            .replace("__NODES__", nodes_json)
            .replace("__INTERP__", interp)
            .replace("__PATH__", path)
            .replace("__TARGET__", &target.to_string())
            .replace("__TIP2__", &tip2.to_string())
            .replace("__BIN_LEN__", &bin.len().to_string())
            .replace("__TIMES_OFF__", &times_off.to_string())
            .replace("__TIMES_LEN__", &(times.len() * 4).to_string())
            .replace("__OUT_OFF__", &out_off.to_string())
            .replace("__OUT_LEN__", &(outputs.len() * 4).to_string())
            .replace("__NTIMES__", &times.len().to_string())
            .replace("__OUT_COUNT__", &out_count.to_string())
            .replace("__OUT_TYPE__", out_type);
        glb(&json, &bin)
    }

    const NODES_PLAIN: &str = r#"[
            {"name": "Body", "mesh": 0, "skin": 0},
            {"name": "root", "children": [2]},
            {"name": "tip", "translation": [0, 1, 0]}
          ]"#;

    #[test]
    fn cubic_translation_densifies_to_the_hermite_curve() {
        // Keys: (in, value, out) per key. Segment out-tangent (4,0,0) pulls
        // the midpoint to x=1.0, where linear interpolation would give 0.5.
        let outputs = [
            0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 4.0, 0.0, 0.0, // key0: in, value, out
            0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, // key1: in, value, out
        ];
        let bytes = animated_glb(
            NODES_PLAIN,
            2,
            2,
            "CUBICSPLINE",
            "translation",
            &[0.0, 1.0],
            &outputs,
        );
        let model = load_glb(&bytes).expect("cubic GLB loads").remove(0);
        let clip = &model.clips[0];
        assert!(
            clip.tracks["tip"].len() > 2,
            "cubic channel must densify beyond the authored keys: {}",
            clip.tracks["tip"].len()
        );
        let pose = clip.sample(&model.skeleton, 0.5, false);
        let x = pose.bones[1].translation.x;
        assert!(
            (x - 1.0).abs() < 0.05,
            "hermite midpoint should be x=1.0 (linear would be 0.5), got {x}"
        );
    }

    #[test]
    fn cubic_translation_preserves_both_lobes_at_a_centred_inflection() {
        let outputs = [
            0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, // key 0: in, value, out
            1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, // key 1: in, value, out
        ];
        let bytes = animated_glb(
            NODES_PLAIN,
            2,
            2,
            "CUBICSPLINE",
            "translation",
            &[0.0, 1.0],
            &outputs,
        );
        let model = load_glb(&bytes).expect("cubic GLB loads").remove(0);
        let clip = &model.clips[0];
        for (t, expected) in [(0.25, 0.09375), (0.5, 0.0), (0.75, -0.09375)] {
            let actual = clip.sample(&model.skeleton, t, false).bones[1]
                .translation
                .x;
            assert!(
                (actual - expected).abs() <= 1e-4,
                "t={t}: {actual} != {expected}"
            );
        }
    }

    #[test]
    fn straight_cubic_channel_keeps_only_the_authored_keys() {
        let keys = [
            CubicKey {
                time: 0.0,
                value: Vec3::ZERO,
                in_tangent: Vec3::ZERO,
                out_tangent: Vec3::X,
            },
            CubicKey {
                time: 1.0,
                value: Vec3::X,
                in_tangent: Vec3::X,
                out_tangent: Vec3::ZERO,
            },
        ];
        assert_eq!(
            densify_vec3(&Channel::Cubic(keys.to_vec())),
            vec![(0.0, Vec3::ZERO), (1.0, Vec3::X)]
        );
    }

    #[test]
    fn step_rotation_holds_until_the_jump() {
        let h = std::f32::consts::FRAC_1_SQRT_2;
        // identity -> 90deg about Y, STEP: hold identity until t=1.
        let outputs = [0.0, 0.0, 0.0, 1.0, 0.0, h, 0.0, h];
        let bytes = animated_glb(NODES_PLAIN, 2, 2, "STEP", "rotation", &[0.0, 1.0], &outputs);
        let model = load_glb(&bytes).expect("step GLB loads").remove(0);
        let clip = &model.clips[0];
        let before = clip.sample(&model.skeleton, 0.9, false).bones[1].rotation;
        assert!(
            before.dot(Quat::IDENTITY) > 0.999,
            "step must hold the first value: {before:?}"
        );
        let at = clip.sample(&model.skeleton, 1.0, false).bones[1].rotation;
        let target = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        assert!(
            at.dot(target).abs() > 0.999,
            "step must jump at the key: {at:?}"
        );
    }

    #[test]
    fn a_non_identity_mesh_node_transform_is_rejected() {
        let nodes = r#"[
            {"name": "Body", "mesh": 0, "skin": 0, "translation": [1, 0, 0]},
            {"name": "root", "children": [2]},
            {"name": "tip", "translation": [0, 1, 0]}
          ]"#;
        let h = std::f32::consts::FRAC_1_SQRT_2;
        let bytes = animated_glb(
            nodes,
            2,
            2,
            "LINEAR",
            "rotation",
            &[0.0, 1.0],
            &[0.0, 0.0, 0.0, 1.0, 0.0, h, 0.0, h],
        );
        let err = load_glb(&bytes).expect_err("non-identity mesh transform must fail");
        assert!(err.contains("mesh node 0"), "error names the node: {err}");
        let (doc, buffers, images) = gltf::import_slice(&bytes).unwrap();
        let models = from_imported_gltf_editor_preview(&doc, &buffers, &images).unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].clips.len(), 1);
        assert_eq!(models[0].geometry.positions[0], [0.0, 0.0, 0.0]);
    }

    #[test]
    fn intermediate_non_joint_nodes_contribute_to_bind_pose() {
        // root -> mid (translated +2y, not a joint) -> tip (+1y): the tip
        // bone's local bind must accumulate the intermediate offset.
        let nodes = r#"[
            {"name": "Body", "mesh": 0, "skin": 0},
            {"name": "root", "children": [2]},
            {"name": "mid", "translation": [0, 2, 0], "children": [3]},
            {"name": "tip", "translation": [0, 1, 0]}
          ]"#;
        let h = std::f32::consts::FRAC_1_SQRT_2;
        let bytes = animated_glb(
            nodes,
            3,
            3,
            "LINEAR",
            "rotation",
            &[0.0, 1.0],
            &[0.0, 0.0, 0.0, 1.0, 0.0, h, 0.0, h],
        );
        let model = load_glb(&bytes).expect("loads").remove(0);
        let bind_y = model.skeleton.bones[1].bind_pose.to_cols_array()[13];
        assert!(
            (bind_y - 3.0).abs() < 1e-5,
            "tip bind accumulates intermediate +2 and own +1: got {bind_y}"
        );
    }
}
