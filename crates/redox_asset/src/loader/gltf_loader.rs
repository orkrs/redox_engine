//! glTF 2.0 scene loader.
//!
//! Loads `.gltf` / `.glb` files into plain, serde-serializable
//! [`GltfSceneData`] payloads (meshes, materials, nodes, textures).
//!
//! The asset crate cannot depend on `redox_render`, so this loader
//! intentionally does **not** produce render-side `MeshData`/`MaterialData`.
//! A render-side bridge (owned by `redox_render`, wired separately) converts
//! these payloads into GPU uploads. Current payload conventions the bridge
//! must know about:
//!
//! - One [`GltfMeshData`] per primitive; when a mesh has multiple
//!   primitives they are suffixed `.p{index}` for uniqueness.
//! - Node transforms are stored exactly as authored (local TRS); composing
//!   world matrices from the hierarchy is the consumer's job.
//! - Textures are exposed through [`GltfSceneData::textures`] in document
//!   image order, with indices in the material slots. The legacy texture
//!   path is not returned for source-backed loads.
//! - External references resolve relative to the model's directory: loose
//!   files use the filesystem, while [`AssetLoader::load_from_source`] reads
//!   them only from the same asset source. Byte-only [`load_scene_from_bytes`]
//!   cannot resolve sibling files.
//! - Double-sided materials (`doubleSided: true`, MAT-08): triangle primitives get
//!   back faces duplicated at load (reversed winding, negated normals/tangents), so
//!   every render pass (prepass, shadows, velocity, VG) sees both sides without
//!   per-pass cull variants. Triangle primitives only.
//! - Tangents: an authored `TANGENT` attribute wins; otherwise tangents are
//!   generated with Lengyel's method. The algorithm is duplicated locally
//!   from `redox_render::mesh::tangent::compute_tangents` (the dependency
//!   direction forbids sharing); both copies are unit-tested.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::AssetError;
use crate::loader::AssetLoader;

mod materials;
mod normalize;
mod source;

pub use source::gltf_dependency_path;

use materials::convert_material;

pub use materials::{GltfAlphaMode, GltfTextureRef, GltfUvTransform};

/// One renderable surface: a flattened primitive of a glTF mesh.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GltfMeshData {
    /// Mesh name (or synthesized `mesh_{index}`), suffixed `.p{n}` when the
    /// source mesh has multiple primitives.
    pub name: String,
    /// Vertex positions, tightly packed.
    pub positions: Vec<[f32; 3]>,
    /// Vertex normals; defaults to straight up when the file omits them.
    pub normals: Vec<[f32; 3]>,
    /// Primary UV set (`TEXCOORD_0`); generated when the file omits it (see
    /// [`GltfMeshData::generated_uv`]).
    pub uvs: Vec<[f32; 2]>,
    /// Per-vertex tangents `[tx, ty, tz, handedness]`.
    pub tangents: Vec<[f32; 4]>,
    /// Triangle indices (three per triangle); sequential when the primitive
    /// is non-indexed.
    pub indices: Vec<u32>,
    /// Index into [`GltfSceneData::materials`]; `None` when the primitive has
    /// no material.
    #[serde(default)]
    pub material: Option<usize>,
    /// Whether [`GltfMeshData::uvs`] were generated (cylindrical around Y)
    /// because the primitive had no `TEXCOORD_0`.
    #[serde(default)]
    pub generated_uv: bool,
    /// Vertex colors (`COLOR_0`) as linear RGBA; empty when absent.
    #[serde(default)]
    pub colors: Vec<[f32; 4]>,
    /// Secondary UV set (`TEXCOORD_1`); empty when absent.
    #[serde(default)]
    pub uvs1: Vec<[f32; 2]>,
}

/// PBR material parameters of a glTF primitive.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GltfMaterialData {
    /// `baseColorFactor` (RGBA, linear).
    pub base_color_factor: [f32; 4],
    /// Path of the base-color texture when it is an external file reference;
    /// `None` for embedded textures or when the slot is unused.
    pub base_color_texture_path: Option<PathBuf>,
    /// `metallicFactor`.
    pub metallic_factor: f32,
    /// `roughnessFactor`.
    pub roughness_factor: f32,
    /// Base-color slot (embedded or external), with its UV set and transform.
    #[serde(default)]
    pub base_color: Option<GltfTextureRef>,
    /// Normal-map slot. Its `transform` is always `None`: `KHR_texture_transform`
    /// is only read for the `textureInfo` slots.
    #[serde(default)]
    pub normal: Option<GltfTextureRef>,
    /// Metallic-roughness slot.
    #[serde(default)]
    pub metallic_roughness: Option<GltfTextureRef>,
    /// Occlusion slot. Its `transform` is always `None` (see `normal`).
    #[serde(default)]
    pub occlusion: Option<GltfTextureRef>,
    /// Emissive slot.
    #[serde(default)]
    pub emissive: Option<GltfTextureRef>,
    /// `alphaMode`.
    #[serde(default)]
    pub alpha_mode: GltfAlphaMode,
    /// `alphaCutoff` (0.5 when absent; used by `Mask` only).
    #[serde(default = "default_alpha_cutoff")]
    pub alpha_cutoff: f32,
    /// `doubleSided`.
    #[serde(default)]
    pub double_sided: bool,
    /// `emissiveFactor` (linear RGB).
    #[serde(default)]
    pub emissive_factor: [f32; 3],
}

fn default_alpha_cutoff() -> f32 {
    0.5
}

/// A scene-graph node flattened in document order.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GltfNodeData {
    /// Node name (or synthesized `node_{index}`).
    pub name: String,
    /// Local translation `[x, y, z]`.
    pub translation: [f32; 3],
    /// Local rotation quaternion `[x, y, z, w]`.
    pub rotation_quat: [f32; 4],
    /// Local scale `[x, y, z]`.
    pub scale: [f32; 3],
    /// Index of the first primitive of this node's document mesh in
    /// [`GltfSceneData::meshes`]; not a raw glTF document mesh index.
    pub mesh_index: Option<usize>,
    /// Number of contiguous primitives in the referenced mesh.
    #[serde(default = "one_primitive")]
    pub primitive_count: usize,
}

fn one_primitive() -> usize {
    1
}

/// A decoded texture image converted to RGBA8.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GltfTextureData {
    /// Image name (or synthesized `texture_{index}`).
    pub name: String,
    /// Decoded pixels, RGBA8, row-major, tightly packed.
    pub rgba_bytes: Vec<u8>,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

/// Full payload produced by [`GltfLoader`].
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GltfSceneData {
    /// Static occurrences in the default (or first declared) scene, as flat
    /// primitive indices and column-major scene-space matrices. None retains
    /// the legacy single-node fallback for documents without scene metadata.
    #[serde(default)]
    pub static_draws: Option<Vec<(usize, [[f32; 4]; 4])>>,
    /// Occurrence in `static_draws` for exactly one skinned node with one primitive.
    /// Viewport hint; static rendering and other importer consumers are unchanged.
    #[serde(skip)]
    pub viewport_skin_draw: Option<usize>,
    /// All mesh primitives in document order.
    pub meshes: Vec<GltfMeshData>,
    /// All materials in document order.
    pub materials: Vec<GltfMaterialData>,
    /// All nodes flattened in document order.
    pub nodes: Vec<GltfNodeData>,
    /// All images in document order, converted to RGBA8.
    pub textures: Vec<GltfTextureData>,
}

impl GltfSceneData {
    /// Primitives of the first mesh-bearing node, with the old first-primitive
    /// fallback for documents without mesh-bearing nodes.
    pub fn first_node_primitives(&self) -> &[GltfMeshData] {
        let span = self.nodes.iter().find_map(|node| {
            node.mesh_index.map(|start| (start, node.primitive_count))
        });
        let (start, count) = span.unwrap_or((0, 1));
        start.checked_add(count)
            .and_then(|end| self.meshes.get(start..end))
            .unwrap_or_default()
    }
}

/// Loads glTF 2.0 scenes (`.gltf` JSON or binary `.glb`) from raw bytes.
///
/// Prefer [`AssetLoader::load_from_path`] for `.gltf` files with sibling
/// `.bin` / `.png` URIs. Byte-only loading supports `.glb` and `data:` URIs.
pub struct GltfLoader;

impl AssetLoader for GltfLoader {
    type Asset = GltfSceneData;

    fn load(&self, bytes: &[u8]) -> Result<Self::Asset, AssetError> {
        load_scene_from_bytes(bytes)
    }

    fn load_from_path(&self, path: &Path, bytes: &[u8]) -> Result<Self::Asset, AssetError> {
        match load_scene_from_path(path) {
            Ok(scene) => Ok(scene),
            Err(_) => load_scene_from_bytes(bytes),
        }
    }

    fn load_from_source(
        &self,
        logical_path: &str,
        bytes: &[u8],
        source: &dyn crate::pak::AssetSource,
    ) -> Result<Self::Asset, AssetError> {
        let (document, buffers, images) = self::source::import(logical_path, bytes, source)?;
        let mut scene = assemble_scene(document, buffers, images, None)?;
        // This legacy compatibility field describes a filesystem path. A
        // source-backed model already contains pixels and image-slot indices.
        for material in &mut scene.materials {
            material.base_color_texture_path = None;
        }
        Ok(scene)
    }

    fn extensions(&self) -> Vec<&'static str> {
        vec!["gltf", "glb"]
    }
}

/// Lists external buffers and images referenced by a loose model, including absent files.
pub fn loose_gltf_dependencies(path: &Path) -> Vec<std::path::PathBuf> {
    let Ok(model) = gltf::Gltf::open(path) else { return Vec::new() };
    let base = path.parent().unwrap_or_else(|| Path::new(""));
    let buffers = model.document.buffers().filter_map(|buffer| match buffer.source() {
        gltf::buffer::Source::Uri(uri) => Some(uri),
        _ => None,
    });
    let images = model.document.images().filter_map(|image| match image.source() {
        gltf::image::Source::Uri { uri, .. } => Some(uri),
        _ => None,
    });
    let mut paths: Vec<_> = buffers.chain(images)
        .filter(|uri| !uri.starts_with("data:"))
        .filter_map(|uri| {
            let uri = uri.strip_prefix("file://").or_else(|| uri.strip_prefix("file:")).unwrap_or(uri);
            urlencoding::decode(uri).ok().map(|name| base.join(name.as_ref()))
        })
        .collect();
    paths.sort();
    paths.dedup();
    paths
}

/// Parses a glTF document from a filesystem path, resolving sibling buffers
/// and external image URIs relative to the file's directory.
pub fn load_scene_from_path(path: &Path) -> Result<GltfSceneData, AssetError> {
    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let (document, buffers, images) = read_loose_gltf(path)?;
    assemble_scene(document, buffers, images, Some(base_dir))
}

/// Reads the shared loose glTF payload for consumers such as animation
/// importers. External buffers must satisfy declared lengths before padding.
pub fn read_loose_gltf(path: &Path) -> Result<ImportedGltf, AssetError> {
    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let model = match gltf::Gltf::open(path) {
        Ok(model) => model,
        Err(error) => {
            // Retry once with `"texCoord": -1` repaired; the original error is
            // kept when the file has nothing to repair.
            let bytes = std::fs::read(path)
                .map_err(|e| AssetError::LoadFailed(format!("{path:?}: {e}")))?;
            let fixed = normalize::fix_tex_coord_minus_one(&bytes).ok_or_else(|| {
                AssetError::Gltf(format!("glTF import failed ({path:?}): {error}"))
            })?;
            gltf::Gltf::from_slice(&fixed).map_err(|error| {
                AssetError::Gltf(format!("glTF import failed ({path:?}): {error}"))
            })?
        }
    };
    import_loose_model(model, base_dir)
}

/// Parses and converts a glTF document plus its embedded resources.
pub fn load_scene_from_bytes(bytes: &[u8]) -> Result<GltfSceneData, AssetError> {
    let (document, buffers, images) = match gltf::import_slice(bytes) {
        Ok(imported) => imported,
        Err(error) => {
            let fixed = normalize::fix_tex_coord_minus_one(bytes)
                .ok_or_else(|| AssetError::Gltf(format!("glTF import failed: {error}")))?;
            import_bytes(&fixed, None)?
        }
    };
    assemble_scene(document, buffers, images, None)
}

/// Decoded document, buffers and images, as returned by the `gltf` crate.
pub type ImportedGltf = (
    gltf::Document,
    Vec<gltf::buffer::Data>,
    Vec<gltf::image::Data>,
);

fn import_loose_model(
    model: gltf::Gltf,
    base: &Path,
) -> Result<ImportedGltf, AssetError> {
    let gltf::Gltf { document, mut blob } = model;
    let to_error = |e: gltf::Error| AssetError::Gltf(format!("glTF import failed: {e}"));
    let mut buffers = Vec::new();
    for buffer in document.buffers() {
        let source = buffer.source();
        let data = match source {
            gltf::buffer::Source::Uri(uri) if !uri.starts_with("data:") => {
                let path = if let Some(path) = uri.strip_prefix("file://").or_else(|| uri.strip_prefix("file:")) {
                    std::path::PathBuf::from(path)
                } else if !uri.contains(':') {
                    let path = urlencoding::decode(uri)
                        .map_err(|e| AssetError::Gltf(format!("invalid buffer URI {uri:?}: {e}")))?;
                    base.join(path.as_ref())
                } else {
                    return Err(AssetError::Gltf(format!("unsupported buffer URI {uri:?}")));
                };
                let mut bytes = std::fs::read(&path)
                    .map_err(|e| AssetError::LoadFailed(format!("{path:?}: {e}")))?;
                // Check the bytes actually read, before adding alignment. The
                // upstream convenience importer tests the already padded length.
                if bytes.len() < buffer.length() {
                    return Err(AssetError::Gltf(format!(
                        "buffer {} at {path:?}: expected {} bytes but received {} bytes",
                        buffer.index(), buffer.length(), bytes.len()
                    )));
                }
                bytes.resize(bytes.len().next_multiple_of(4), 0);
                gltf::buffer::Data(bytes)
            }
            _ => gltf::buffer::Data::from_source_and_blob(source, Some(base), &mut blob)
                .map_err(to_error)?,
        };
        if data.len() < buffer.length() {
            return Err(to_error(gltf::Error::BufferLength {
                buffer: buffer.index(), expected: buffer.length(), actual: data.len(),
            }));
        }
        buffers.push(data);
    }
    let images = gltf::import_images(&document, Some(base), &buffers).map_err(to_error)?;
    Ok((document, buffers, images))
}

/// Imports already-repaired glTF bytes; external URIs resolve against `base`.
fn import_bytes(bytes: &[u8], base: Option<&Path>) -> Result<ImportedGltf, AssetError> {
    let to_error = |e: gltf::Error| AssetError::Gltf(format!("glTF import failed: {e}"));
    let gltf = gltf::Gltf::from_slice(bytes).map_err(to_error)?;
    let buffers = gltf::import_buffers(&gltf.document, base, gltf.blob).map_err(to_error)?;
    let images = gltf::import_images(&gltf.document, base, &buffers).map_err(to_error)?;
    Ok((gltf.document, buffers, images))
}

fn assemble_scene(
    document: gltf::Document,
    buffers: Vec<gltf::buffer::Data>,
    images: Vec<gltf::image::Data>,
    base_dir: Option<&Path>,
) -> Result<GltfSceneData, AssetError> {
    let mut scene = GltfSceneData::default();

    // glTF node indices refer to document meshes; this payload indexes primitives.
    let mut primitive_ranges = Vec::with_capacity(document.meshes().len());
    for mesh in document.meshes() {
        let base_name = mesh
            .name()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("mesh_{}", mesh.index()));
        let primitive_count = mesh.primitives().count();
        primitive_ranges.push((scene.meshes.len(), primitive_count));
        for primitive in mesh.primitives() {
            scene.meshes.push(read_primitive(
                &primitive,
                &buffers,
                &base_name,
                primitive_count > 1,
            )?);
        }
    }

    for material in document.materials() {
        scene.materials.push(convert_material(&material, base_dir));
    }

    for node in document.nodes() {
        let (first_primitive, primitive_count) = node.mesh()
            .map(|mesh| primitive_ranges[mesh.index()]).unwrap_or_default();
        let (translation, rotation_quat, scale) = match node.transform() {
            gltf::scene::Transform::Decomposed {
                translation,
                rotation,
                scale,
            } => (translation, rotation, scale),
            gltf::scene::Transform::Matrix { matrix } => decompose_trs(matrix),
        };
        scene.nodes.push(GltfNodeData {
            name: node
                .name()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("node_{}", node.index())),
            translation,
            rotation_quat,
            scale,
            mesh_index: (primitive_count != 0).then_some(first_primitive),
            primitive_count,
        });
    }

    if let Some(selected) = document.default_scene().or_else(|| document.scenes().next()) {
        let identity: [[f32; 4]; 4] = std::array::from_fn(|c| {
            std::array::from_fn(|r| f32::from(c == r))
        });
        let mut draws = Vec::new();
        let mut skinned_nodes = 0;
        let mut viewport_skin_draw = None;
        let mut seen = std::collections::HashSet::new();
        let mut stack: Vec<_> = selected.nodes().map(|node| (node, identity)).collect();
        stack.reverse();
        while let Some((node, parent)) = stack.pop() {
            if !seen.insert(node.index()) {
                return Err(AssetError::Gltf(format!(
                    "glTF scene contains repeated or cyclic node {}", node.index()
                )));
            }
            // Keep the original matrix instead of round-tripping through TRS.
            let local = node.transform().matrix();
            let model = std::array::from_fn(|c| {
                std::array::from_fn(|r| (0..4).map(|k| parent[k][r] * local[c][k]).sum())
            });
            if let Some(mesh) = node.mesh() {
                let (start, count) = primitive_ranges[mesh.index()];
                if node.skin().is_some() {
                    skinned_nodes += 1;
                    if count == 1 {
                        viewport_skin_draw = Some(draws.len());
                    }
                }
                draws.extend((start..start + count).map(|primitive| {
                    (primitive, model)
                }));
            }
            let children_start = stack.len();
            stack.extend(node.children().map(|child| (child, model)));
            stack[children_start..].reverse();
        }
        scene.static_draws = Some(draws);
        if skinned_nodes == 1 {
            scene.viewport_skin_draw = viewport_skin_draw;
        }
    }

    for (index, image_data) in images.iter().enumerate() {
        let name = document
            .images()
            .nth(index)
            .and_then(|image| image.name())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("texture_{index}"));
        scene.textures.push(GltfTextureData {
            name,
            width: image_data.width,
            height: image_data.height,
            rgba_bytes: pixels_to_rgba8(
                &image_data.pixels,
                image_data.format,
                image_data.width,
                image_data.height,
            )?,
        });
    }

    Ok(scene)
}

/// Flattens one primitive into a [`GltfMeshData`], filling sensible defaults
/// for optional attributes and computing tangents when absent.
fn read_primitive(
    primitive: &gltf::Primitive<'_>,
    buffers: &[gltf::buffer::Data],
    base_name: &str,
    suffix: bool,
) -> Result<GltfMeshData, AssetError> {
    let name = if suffix {
        format!("{base_name}.p{}", primitive.index())
    } else {
        base_name.to_owned()
    };

    let reader =
        primitive.reader(|buffer| buffers.get(buffer.index()).map(|data| data.0.as_slice()));

    // POSITION is the one attribute the spec requires.
    let mut positions: Vec<[f32; 3]> = reader
        .read_positions()
        .ok_or_else(|| {
            AssetError::LoadFailed(format!("glTF primitive '{name}' has no POSITION attribute"))
        })?
        .collect();
    let vertex_count = positions.len();

    let mut normals: Vec<[f32; 3]> = reader
        .read_normals()
        .map(Iterator::collect)
        .unwrap_or_default();
    if normals.is_empty() && vertex_count > 0 {
        // Match the OBJ loader convention: default up normal when absent.
        normals = vec![[0.0, 1.0, 0.0]; vertex_count];
    }

    // Without TEXCOORD_0 the UVs are generated (cylindrical around Y), as the forest example
    // does for its trunks, but only when the material samples a texture: a plain mesh keeps
    // zero UVs as before.
    let material = primitive.material();
    let textured = material
        .pbr_metallic_roughness()
        .base_color_texture()
        .is_some()
        || material
            .pbr_metallic_roughness()
            .metallic_roughness_texture()
            .is_some()
        || material.normal_texture().is_some()
        || material.occlusion_texture().is_some()
        || material.emissive_texture().is_some();
    let generate = |positions: &[[f32; 3]]| {
        if textured {
            (cylindrical_uvs(positions), true)
        } else {
            (vec![[0.0, 0.0]; positions.len()], false)
        }
    };
    let (mut uvs, generated_uv) = match reader.read_tex_coords(0) {
        Some(tex_coords) => {
            let uvs: Vec<[f32; 2]> = tex_coords.into_f32().collect();
            if uvs.len() == vertex_count {
                (uvs, false)
            } else {
                generate(&positions)
            }
        }
        None => generate(&positions),
    };
    let mut uvs1 = read_exact(
        reader.read_tex_coords(1).map(|t| t.into_f32().collect()),
        vertex_count,
    );
    let mut colors = read_exact(
        reader.read_colors(0).map(|c| c.into_rgba_f32().collect()),
        vertex_count,
    );

    let mut indices: Vec<u32> = match reader.read_indices() {
        Some(read) => read.into_u32().collect(),
        None => (0..vertex_count as u32).collect(), // non-indexed primitive
    };

    // Authored tangents win; otherwise generate with Lengyel's method.
    let mut tangents: Vec<[f32; 4]> = reader
        .read_tangents()
        .map(Iterator::collect)
        .unwrap_or_default();
    if tangents.len() != vertex_count {
        tangents = compute_tangents(&positions, &normals, &uvs, &indices);
    }

    // Double-sided materials (MAT-08): append back faces with reversed winding and
    // negated normals/tangents, so every pass (prepass, shadows, velocity, VG) sees
    // both sides — duplicated triangles are ordinary front faces with Back culling.
    if material.double_sided()
        && primitive.mode() == gltf::mesh::Mode::Triangles
        && !indices.is_empty()
    {
        let base = positions.len() as u32;
        positions.extend(positions.clone());
        uvs.extend(uvs.clone());
        if !uvs1.is_empty() {
            uvs1.extend(uvs1.clone());
        }
        if !colors.is_empty() {
            colors.extend(colors.clone());
        }
        let negated_normals: Vec<[f32; 3]> =
            normals.iter().map(|n| [-n[0], -n[1], -n[2]]).collect();
        normals.extend(negated_normals);
        let negated_tangents: Vec<[f32; 4]> = tangents
            .iter()
            .map(|t| [-t[0], -t[1], -t[2], t[3]])
            .collect();
        tangents.extend(negated_tangents);
        let original = indices.clone();
        for tri in original.chunks_exact(3) {
            indices.push(tri[0] + base);
            indices.push(tri[2] + base);
            indices.push(tri[1] + base);
        }
    }

    Ok(GltfMeshData {
        name,
        positions,
        normals,
        uvs,
        tangents,
        indices,
        material: primitive.material().index(),
        generated_uv,
        colors,
        uvs1,
    })
}

/// Keeps `values` only when it has one entry per vertex; otherwise empty.
fn read_exact<T>(values: Option<Vec<T>>, vertex_count: usize) -> Vec<T> {
    match values {
        Some(values) if values.len() == vertex_count => values,
        _ => Vec::new(),
    }
}

/// Cylindrical UVs around the Y axis for primitives without `TEXCOORD_0`: the
/// texture repeats twice around and every 2 m along Y (the forest trunks).
fn cylindrical_uvs(positions: &[[f32; 3]]) -> Vec<[f32; 2]> {
    positions
        .iter()
        .map(|p| [p[2].atan2(p[0]) / std::f32::consts::TAU * 2.0, p[1] * 0.5])
        .collect()
}

/// Converts decoded glTF image pixels to tightly packed RGBA8.
fn pixels_to_rgba8(
    pixels: &[u8],
    format: gltf::image::Format,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, AssetError> {
    use gltf::image::Format;

    let (channels, bytes_per_channel) = match format {
        Format::R8 => (1usize, 1usize),
        Format::R8G8 => (2, 1),
        Format::R8G8B8 => (3, 1),
        Format::R8G8B8A8 => (4, 1),
        Format::R16 => (1, 2),
        Format::R16G16 => (2, 2),
        Format::R16G16B16 => (3, 2),
        Format::R16G16B16A16 => (4, 2),
        Format::R32G32B32FLOAT => (3, 4),
        Format::R32G32B32A32FLOAT => (4, 4),
    };
    let pixel_count = width as usize * height as usize;
    if pixels.len() < pixel_count * channels * bytes_per_channel {
        return Err(AssetError::LoadFailed(format!(
            "glTF texture buffer too small: {} bytes for {width}x{height} {format:?}",
            pixels.len()
        )));
    }

    let mut rgba = Vec::with_capacity(pixel_count * 4);
    match format {
        Format::R8 => {
            for &v in pixels.iter().take(pixel_count) {
                rgba.extend_from_slice(&[v, v, v, 255]);
            }
        }
        Format::R8G8 => {
            for p in 0..pixel_count {
                // Luminance-alpha: replicate luminance, keep alpha.
                let (l, a) = (pixels[p * 2], pixels[p * 2 + 1]);
                rgba.extend_from_slice(&[l, l, l, a]);
            }
        }
        Format::R8G8B8 => {
            for p in 0..pixel_count {
                let (r, g, b) = (pixels[p * 3], pixels[p * 3 + 1], pixels[p * 3 + 2]);
                rgba.extend_from_slice(&[r, g, b, 255]);
            }
        }
        Format::R8G8B8A8 => rgba.extend_from_slice(&pixels[..pixel_count * 4]),
        Format::R16 => {
            for p in 0..pixel_count {
                let v = narrow16(u16_at(pixels, p));
                rgba.extend_from_slice(&[v, v, v, 255]);
            }
        }
        Format::R16G16 => {
            for p in 0..pixel_count {
                let l = narrow16(u16_at(pixels, p * 2));
                let a = narrow16(u16_at(pixels, p * 2 + 1));
                rgba.extend_from_slice(&[l, l, l, a]);
            }
        }
        Format::R16G16B16 => {
            for p in 0..pixel_count {
                let r = narrow16(u16_at(pixels, p * 3));
                let g = narrow16(u16_at(pixels, p * 3 + 1));
                let b = narrow16(u16_at(pixels, p * 3 + 2));
                rgba.extend_from_slice(&[r, g, b, 255]);
            }
        }
        Format::R16G16B16A16 => {
            for p in 0..pixel_count {
                let r = narrow16(u16_at(pixels, p * 4));
                let g = narrow16(u16_at(pixels, p * 4 + 1));
                let b = narrow16(u16_at(pixels, p * 4 + 2));
                let a = narrow16(u16_at(pixels, p * 4 + 3));
                rgba.extend_from_slice(&[r, g, b, a]);
            }
        }
        Format::R32G32B32FLOAT => {
            for p in 0..pixel_count {
                let r = narrow_f32(f32_at(pixels, p * 3));
                let g = narrow_f32(f32_at(pixels, p * 3 + 1));
                let b = narrow_f32(f32_at(pixels, p * 3 + 2));
                rgba.extend_from_slice(&[r, g, b, 255]);
            }
        }
        Format::R32G32B32A32FLOAT => {
            for p in 0..pixel_count {
                let r = narrow_f32(f32_at(pixels, p * 4));
                let g = narrow_f32(f32_at(pixels, p * 4 + 1));
                let b = narrow_f32(f32_at(pixels, p * 4 + 2));
                let a = narrow_f32(f32_at(pixels, p * 4 + 3));
                rgba.extend_from_slice(&[r, g, b, a]);
            }
        }
    }
    Ok(rgba)
}

/// Reads the little-endian u16 at `index`.
#[inline]
fn u16_at(pixels: &[u8], index: usize) -> u16 {
    u16::from_le_bytes([pixels[index * 2], pixels[index * 2 + 1]])
}

/// Reads the little-endian f32 at `index`.
#[inline]
fn f32_at(pixels: &[u8], index: usize) -> f32 {
    f32::from_le_bytes(
        pixels[index * 4..index * 4 + 4]
            .try_into()
            .expect("length checked"),
    )
}

/// Scales 16-bit unorm to 8-bit unorm.
#[inline]
fn narrow16(value: u16) -> u8 {
    ((value as u32 * 255 + 32_767) / 65_535) as u8
}

/// Decomposes a column-major 4x4 transform matrix into translation,
/// rotation quaternion `[x, y, z, w]`, and scale. Used for nodes authored
/// with a raw `"matrix"` instead of TRS. Mirrored matrices (negative
/// determinant) cannot be represented exactly as TRS and yield an
/// approximate rotation.
fn decompose_trs(m: [[f32; 4]; 4]) -> ([f32; 3], [f32; 4], [f32; 3]) {
    let translation = [m[3][0], m[3][1], m[3][2]];

    // Basis images are the columns of the upper-left 3x3 block.
    let mut scale = [
        len3([m[0][0], m[0][1], m[0][2]]),
        len3([m[1][0], m[1][1], m[1][2]]),
        len3([m[2][0], m[2][1], m[2][2]]),
    ];
    // Guard against singular matrices so the division below stays finite.
    for s in &mut scale {
        if *s < f32::EPSILON {
            *s = 1.0;
        }
    }

    // Normalized rotation matrix, stored row-major for quaternion extraction.
    let r = [
        [m[0][0] / scale[0], m[1][0] / scale[1], m[2][0] / scale[2]],
        [m[0][1] / scale[0], m[1][1] / scale[1], m[2][1] / scale[2]],
        [m[0][2] / scale[0], m[1][2] / scale[1], m[2][2] / scale[2]],
    ];

    (translation, quat_from_rot_matrix(&r), scale)
}

/// Extracts a unit quaternion `[x, y, z, w]` from a row-major rotation
/// matrix (Shepperd's method).
fn quat_from_rot_matrix(r: &[[f32; 3]; 3]) -> [f32; 4] {
    let trace = r[0][0] + r[1][1] + r[2][2];
    let (x, y, z, w) = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        (
            (r[2][1] - r[1][2]) / s,
            (r[0][2] - r[2][0]) / s,
            (r[1][0] - r[0][1]) / s,
            0.25 * s,
        )
    } else if r[0][0] > r[1][1] && r[0][0] > r[2][2] {
        let s = (1.0 + r[0][0] - r[1][1] - r[2][2]).sqrt() * 2.0;
        (
            0.25 * s,
            (r[0][1] + r[1][0]) / s,
            (r[0][2] + r[2][0]) / s,
            (r[2][1] - r[1][2]) / s,
        )
    } else if r[1][1] > r[2][2] {
        let s = (1.0 + r[1][1] - r[0][0] - r[2][2]).sqrt() * 2.0;
        (
            (r[0][1] + r[1][0]) / s,
            0.25 * s,
            (r[1][2] + r[2][1]) / s,
            (r[0][2] - r[2][0]) / s,
        )
    } else {
        let s = (1.0 + r[2][2] - r[0][0] - r[1][1]).sqrt() * 2.0;
        (
            (r[0][2] + r[2][0]) / s,
            (r[1][2] + r[2][1]) / s,
            0.25 * s,
            (r[1][0] - r[0][1]) / s,
        )
    };

    let norm = (x * x + y * y + z * z + w * w).sqrt();
    if norm > f32::EPSILON {
        [x / norm, y / norm, z / norm, w / norm]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

#[inline]
fn len3(v: [f32; 3]) -> f32 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

/// Clamps a float to [0, 1] and quantizes to 8-bit unorm.
#[inline]
fn narrow_f32(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Lengyel tangent generation, local copy of
/// `redox_render::mesh::tangent::compute_tangents`. Kept here because
/// `redox_asset` cannot depend on `redox_render`; keep the two in sync
/// (both are unit-tested against the same fixtures).
fn compute_tangents(
    positions: &[[f32; 3]],
    normals: &[[f32; 3]],
    uvs: &[[f32; 2]],
    indices: &[u32],
) -> Vec<[f32; 4]> {
    const FALLBACK: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

    let count = positions.len();
    let mut tan_acc = vec![[0.0f32; 3]; count];
    let mut bitan_acc = vec![[0.0f32; 3]; count];

    for tri in indices.chunks_exact(3) {
        let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
        if i0 >= count || i1 >= count || i2 >= count {
            continue;
        }

        let p0 = positions[i0];
        let p1 = positions[i1];
        let p2 = positions[i2];
        let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
        let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];

        let (u0, v0) = uvs.get(i0).map(|uv| (uv[0], uv[1])).unwrap_or((0.0, 0.0));
        let (u1, v1) = uvs.get(i1).map(|uv| (uv[0], uv[1])).unwrap_or((0.0, 0.0));
        let (u2, v2) = uvs.get(i2).map(|uv| (uv[0], uv[1])).unwrap_or((0.0, 0.0));
        let du1 = u1 - u0;
        let dv1 = v1 - v0;
        let du2 = u2 - u0;
        let dv2 = v2 - v0;

        let det = du1 * dv2 - du2 * dv1;
        if det.abs() <= f32::EPSILON {
            continue;
        }
        let r = 1.0 / det;

        let t = [
            r * (dv2 * e1[0] - dv1 * e2[0]),
            r * (dv2 * e1[1] - dv1 * e2[1]),
            r * (dv2 * e1[2] - dv1 * e2[2]),
        ];
        let b = [
            r * (-du2 * e1[0] + du1 * e2[0]),
            r * (-du2 * e1[1] + du1 * e2[1]),
            r * (-du2 * e1[2] + du1 * e2[2]),
        ];

        for &i in &[i0, i1, i2] {
            tan_acc[i][0] += t[0];
            tan_acc[i][1] += t[1];
            tan_acc[i][2] += t[2];
            bitan_acc[i][0] += b[0];
            bitan_acc[i][1] += b[1];
            bitan_acc[i][2] += b[2];
        }
    }

    let mut result = Vec::with_capacity(count);
    for i in 0..count {
        let n = normals.get(i).copied().unwrap_or([0.0, 1.0, 0.0]);
        let n_len_sq = dot3(n, n);
        let n = if n_len_sq > f32::EPSILON {
            [
                n[0] / n_len_sq.sqrt(),
                n[1] / n_len_sq.sqrt(),
                n[2] / n_len_sq.sqrt(),
            ]
        } else {
            [0.0, 1.0, 0.0]
        };

        let d = dot3(n, tan_acc[i]);
        let t = [
            tan_acc[i][0] - n[0] * d,
            tan_acc[i][1] - n[1] * d,
            tan_acc[i][2] - n[2] * d,
        ];
        let t_len_sq = dot3(t, t);
        if t_len_sq <= f32::EPSILON {
            result.push(FALLBACK);
            continue;
        }
        let inv_len = 1.0 / t_len_sq.sqrt();
        let t = [t[0] * inv_len, t[1] * inv_len, t[2] * inv_len];

        let c = [
            n[1] * t[2] - n[2] * t[1],
            n[2] * t[0] - n[0] * t[2],
            n[0] * t[1] - n[1] * t[0],
        ];
        let w = if dot3(c, bitan_acc[i]) >= 0.0 {
            1.0
        } else {
            -1.0
        };
        result.push([t[0], t[1], t[2], w]);
    }
    result
}

#[inline]
fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[cfg(test)]
mod tests;
