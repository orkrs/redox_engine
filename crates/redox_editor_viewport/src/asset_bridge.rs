//! Editor viewport mesh bridge: glTF payloads → GPU slots on the engine [`Renderer`].
//!
//! Uses [`redox_asset::load_scene_from_path`] (AST-01 loader). Materials use
//! factor colours plus embedded RGBA8 images from the same load when present.

use redox_asset::{GltfMeshData, GltfSceneData, load_scene_from_path};
use redox_math::{Aabb, Mat4, Vec3};
use redox_render::memory_budget::MemoryCategory;
use redox_render::systems::MaterialParamOverride;
use redox_render::{Material, Mesh, Renderer, mesh::Vertex, mesh::tangent};
use redox_scene::AssetRef;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant, SystemTime};

/// Kind of asset referenced from the scene (EDT-A8 merge: same fields as [`AssetRef`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ViewportAssetKind {
    /// Mesh asset (glTF / GLB / cooked mesh later).
    #[default]
    Mesh,
    /// Material asset.
    Material,
}

/// Minimal scene mesh reference when handles are not resolved yet.
///
/// **Merge assumption (EDT-A8):** replace with `redox_scene::AssetRef` only; paths
/// and GUIDs stay compatible with [`AssetRef::component`] == `"MeshHandle"`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ViewportSceneAssetRef {
    pub guid: Option<String>,
    pub path: Option<String>,
    pub kind: ViewportAssetKind,
}

impl ViewportSceneAssetRef {
    /// Builds from a reflected scene [`AssetRef`] when the component is a mesh handle.
    pub fn from_scene_ref(r: &AssetRef) -> Option<Self> {
        if r.component != "MeshHandle" {
            return None;
        }
        Some(Self {
            guid: r.guid.clone(),
            path: r.path.clone(),
            kind: ViewportAssetKind::Mesh,
        })
    }
}

/// One entity the viewport should draw.
#[derive(Clone, Debug)]
pub struct ViewportDrawItem {
    /// ECS entity id (for selection / missing overlay).
    pub entity_id: u32,
    pub transform: redox_math::Transform,
    /// Full editor-local-to-world matrix, without lossy TRS decomposition.
    /// Other draw producers can leave this unset to use their existing transform.
    pub editor_world: Option<Mat4>,
    /// Spawned glTF path from the asset browser (absolute or project-relative).
    pub mesh_path: Option<PathBuf>,
    /// Persisted GUID/path from scene [`AssetRefs`].
    pub mesh_ref: Option<ViewportSceneAssetRef>,
    /// Optional assigned material graph; editor resolves its GUID before rendering.
    pub editor_material_graph: Option<ViewportSceneAssetRef>,
    /// Per-entity material parameter overrides (F5-03); empty = shared slot.
    pub material_overrides: Vec<MaterialParamOverride>,
}

/// Resolved GPU resources for one cached file.
#[derive(Clone, Debug)]
pub struct ResolvedViewportMesh {
    pub mesh_slot: usize,
    pub material_slot: usize,
    pub local_bounds: Aabb,
    pub source_path: PathBuf,
    /// Content key for a pre-baked opaque cluster DAG.
    pub vg_dag_key: Option<u64>,
    /// CPU mesh (for wireframe overlays).
    pub cpu_mesh: Mesh,
}

/// Load / GPU-upload cache for editor viewport meshes.
///
/// One cache owns the slots for its renderer; it must not be copied.
#[derive(Debug, Default)]
pub struct ViewportMeshCache {
    entries: HashMap<PathBuf, CacheEntry>,
    part_draw_ids: HashMap<(u32, usize), u32>,
    next_part_draw_id: Option<u32>,
    missing: HashMap<u32, String>,
    retired_meshes: Vec<(usize, Weak<ResolvedViewportMesh>)>,
    mask_shadow_changes: HashMap<PathBuf, (Aabb, Aabb)>,
}

type FileStamp = Option<(u64, SystemTime)>;

/// Shared GPU resources and static draw layout for an imported file.
#[derive(Clone, Debug)]
pub struct ResolvedViewportModel {
    pub source_path: PathBuf,
    pub meshes: Arc<[Arc<ResolvedViewportMesh>]>,
    /// Entries index the shared mesh array, with one composed matrix per occurrence.
    pub draws: Arc<[(usize, Mat4)]>,
    /// Occurrence index, deliberately not the shared mesh slot.
    pub viewport_skin_draw: Option<usize>,
}

#[derive(Clone, Debug)]
struct CacheEntry {
    model: Option<ResolvedViewportModel>,
    material_keys: Vec<ViewportMaterialKey>,
    files: Vec<(PathBuf, FileStamp)>,
    check_after: Instant,
    error: Option<ViewportLoadError>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ViewportMaterialKey {
    params: [u8; 32],
    albedo: Option<[u8; 32]>,
}

#[derive(Clone, Debug)]
enum ViewportLoadError {
    Source(String),
    MeshBudget { limit: Option<u64> },
}

impl std::fmt::Display for ViewportLoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Source(reason) => f.write_str(reason),
            Self::MeshBudget { .. } => {
                f.write_str("Mesh upload rejected by the GPU limit for Meshes")
            }
        }
    }
}

fn stamp(path: &Path) -> FileStamp {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

impl ViewportMeshCache {
    /// Creates an empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Entity ids whose mesh could not be resolved (path errors, missing file).
    pub fn missing_entities(&self) -> &HashMap<u32, String> {
        &self.missing
    }

    /// Records a presentation-stage issue unless decoding already supplied one.
    pub fn add_missing(&mut self, entity: u32, detail: String) {
        self.missing.entry(entity).or_insert(detail);
    }

    /// Clears missing markers; call at the start of each resolve pass.
    pub fn clear_missing(&mut self) {
        self.missing.clear();
    }

    /// Starts a draw pass before any new draw packets are built. Slots from
    /// earlier passes can be recycled unless a CPU client still holds the old asset.
    pub fn begin_frame(&mut self, renderer: &mut Renderer) {
        self.clear_missing();
        self.mask_shadow_changes.clear();
        self.retired_meshes.retain(|(slot, owner)| {
            if owner.strong_count() > 0 {
                true
            } else {
                renderer.registry.retire_unmapped_mesh_slot(*slot);
                false
            }
        });
    }

    /// Local bounds touched by a successful masked asset reload in this pass.
    /// Each visible instance transforms the pair before invalidating shadow pages.
    pub fn mask_shadow_change(&self, path: &Path) -> Option<(Aabb, Aabb)> {
        self.mask_shadow_changes.get(path).copied()
    }

    /// Returns the first primitive (for existing first-mesh callers).
    pub fn resolve(
        &mut self,
        renderer: &mut Renderer,
        assets_root: Option<&Path>,
        item: &ViewportDrawItem,
    ) -> Option<Arc<ResolvedViewportMesh>> {
        let model = self.resolve_all(renderer, assets_root, item)?;
        model.draws.first().map(|(index, _)| model.meshes[*index].clone())
    }

    /// Returns shared primitive resources and the selected scene draw layout.
    /// One source/dependency scan and one decode build the complete draw group.
    pub fn resolve_all(
        &mut self,
        renderer: &mut Renderer,
        assets_root: Option<&Path>,
        item: &ViewportDrawItem,
    ) -> Option<ResolvedViewportModel> {
        let path = resolve_mesh_path(assets_root, item, |path| {
            self.entries
                .get(path)
                .is_some_and(|entry| entry.model.is_some())
        });
        let Some(path) = path else {
            if let Some(guid) = item.mesh_ref.as_ref().and_then(|asset| asset.guid.as_deref()) {
                self.add_missing(item.entity_id, format!("Mesh GUID {guid} is not in this project"));
            }
            return None;
        };
        let now = Instant::now();
        let entry = self
            .entries
            .entry(path.clone())
            .or_insert_with(|| CacheEntry {
                model: None,
                material_keys: Vec::new(),
                files: Vec::new(),
                check_after: now,
                error: None,
            });
        // An undo can restore a repaired dependency inside the ordinary
        // debounce window. Retry unresolved entries as soon as a stamp changes.
        let repaired = entry.error.is_some()
            && entry.files.iter().any(|(file, before)| stamp(file) != *before);
        if now >= entry.check_after || repaired {
            entry.check_after = now + Duration::from_millis(250);
            let limit_changed = match entry.error {
                Some(ViewportLoadError::MeshBudget { limit }) => {
                    limit != renderer.memory_limit(MemoryCategory::Meshes)
                }
                _ => false,
            };
            if limit_changed
                || entry.files.is_empty()
                || entry
                    .files
                    .iter()
                    .any(|(file, before)| stamp(file) != *before)
            {
                let mut files = redox_asset::loose_gltf_dependencies(&path);
                if stamp(&path).is_none() {
                    files.extend(entry.files.iter().map(|(file, _)| file.clone()));
                }
                files.push(path.clone());
                files.sort();
                files.dedup();
                entry.files = files
                    .into_iter()
                    .map(|file| {
                        let before = stamp(&file);
                        (file, before)
                    })
                    .collect();
                let old_parts = entry.model.as_ref().map(|m| m.meshes.as_ref()).unwrap_or_default();
                let old_draws = entry.model.as_ref().map(|m| m.draws.as_ref()).unwrap_or_default();
                match load_and_upload(renderer, &path, old_parts, &entry.material_keys) {
                    Ok((new_parts, new_keys, new_draws, viewport_skin_draw)) => {
                        let masked = |part: &Arc<ResolvedViewportMesh>| {
                            renderer
                                .registry
                                .legacy_material(part.material_slot)
                                .is_some_and(|m| m.alpha_cutoff.is_some())
                        };
                        let same = old_parts.len() == new_parts.len()
                            && old_parts
                                .iter()
                                .zip(&new_parts)
                                .all(|(old, new)| Arc::ptr_eq(old, new));
                        if !old_parts.is_empty()
                            && (old_parts.iter().any(masked) || new_parts.iter().any(masked))
                            && (!same || entry.material_keys != new_keys || old_draws != new_draws)
                        {
                            self.mask_shadow_changes.insert(
                                path.clone(),
                                (combined_bounds(old_parts, old_draws), combined_bounds(&new_parts, &new_draws)),
                            );
                        }
                        if !same {
                            for (i, old) in old_parts.iter().enumerate() {
                                if !new_parts.get(i).is_some_and(|part| Arc::ptr_eq(old, part)) {
                                    self.retired_meshes
                                        .push((old.mesh_slot, Arc::downgrade(old)));
                                }
                            }
                        }
                        if !same || entry.model.is_none() || old_draws != new_draws {
                            entry.model = Some(ResolvedViewportModel {
                                source_path: path.clone(),
                                meshes: new_parts.into(),
                                draws: new_draws.into(),
                                viewport_skin_draw,
                            });
                        }
                        entry.material_keys = new_keys;
                        entry.error = None;
                    }
                    Err(reason) => entry.error = Some(reason),
                }
            }
        }
        if let Some(reason) = &entry.error {
            self.missing.insert(item.entity_id, reason.to_string());
        }
        entry.model.clone()
    }

    /// Stable non-ECS draw IDs for additional primitives of one entity. The
    /// first primitive retains the entity ID for the one-primitive VG path.
    pub fn part_draw_id(&mut self, entity: u32, part: usize, draws: &[ViewportDrawItem]) -> u32 {
        if part == 0 {
            return entity;
        }
        let occupied = |id| id == 0 || draws.iter().any(|item| item.entity_id == id);
        let key = (entity, part);
        if let Some(&id) = self.part_draw_ids.get(&key)
            && !occupied(id)
        {
            return id;
        }
        let mut id = self.next_part_draw_id.unwrap_or(u32::MAX);
        while occupied(id) {
            id = id.checked_sub(1).expect("exhausted viewport draw ids");
        }
        self.next_part_draw_id = Some(id.saturating_sub(1));
        self.part_draw_ids.insert(key, id);
        id
    }
}

fn combined_bounds(parts: &[Arc<ResolvedViewportMesh>], draws: &[(usize, Mat4)]) -> Aabb {
    draws.iter().fold(Aabb::empty(), |bounds, (index, matrix)| {
        let local = parts[*index].local_bounds.transform(*matrix);
        bounds.expand(local.min).expand(local.max)
    })
}

fn resolve_mesh_path(
    assets_root: Option<&Path>,
    item: &ViewportDrawItem,
    has_cached_mesh: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let mut fallback = None;
    let mut usable = |path: PathBuf| {
        if has_cached_mesh(&path) || path.is_file() {
            Some(path)
        } else {
            // Keep a candidate even without a file, so a first-time missing
            // asset reports an error and recovers when its source appears.
            fallback.get_or_insert(path);
            None
        }
    };
    if let Some(path) = &item.mesh_path {
        if path.is_relative()
            && let Some(root) = assets_root
            && let Some(found) = usable(root.join(path))
        {
            return Some(found);
        }
        if let Some(found) = usable(path.clone()) {
            return Some(found);
        }
    }
    if let Some(reference) = item.mesh_ref.as_ref()
        && let Some(path) = reference.path.as_deref()
    {
        let path = Path::new(path);
        if path.is_relative() && let Some(root) = assets_root {
            if let Some(found) = usable(root.join(path)) {
                return Some(found);
            }
            // A registered reference is scoped to the project's asset tree.
            // Never substitute an unrelated process-CWD file after a miss.
            if reference.guid.is_some() {
                return fallback;
            }
        }
        if let Some(found) = usable(path.to_path_buf()) {
            return Some(found);
        }
    }
    fallback
}

fn load_and_upload(
    renderer: &mut Renderer,
    path: &Path,
    old_parts: &[Arc<ResolvedViewportMesh>],
    old_keys: &[ViewportMaterialKey],
) -> Result<(Vec<Arc<ResolvedViewportMesh>>, Vec<ViewportMaterialKey>, Vec<(usize, Mat4)>, Option<usize>), ViewportLoadError> {
    let scene = load_scene_from_path(path).map_err(|e| ViewportLoadError::Source(e.to_string()))?;
    let mut draws = Vec::new();
    let selected: Vec<_> = if let Some(instances) = &scene.static_draws {
        let mut slots = HashMap::new();
        let mut unique = Vec::new();
        for (primitive, matrix) in instances {
            let model = Mat4::from_cols_array_2d(matrix);
            // glTF defines the front-face winding by the sign of the global
            // node transform, including all ancestors.
            let reversed = model.determinant() < 0.0;
            let slot = slots.entry((*primitive, reversed)).or_insert_with(|| {
                unique.push((&scene.meshes[*primitive], reversed));
                unique.len() - 1
            });
            draws.push((*slot, model));
        }
        unique
    } else {
        let selected = scene.first_node_primitives();
        if selected.is_empty() {
            return Err(ViewportLoadError::Source("gltf scene has no meshes".to_string()));
        }
        draws.extend((0..selected.len()).map(|i| (i, Mat4::IDENTITY)));
        selected.iter().map(|mesh| (mesh, false)).collect()
    };
    let in_place = selected.len() == 1 && old_parts.len() <= 1;
    let mut parts: Vec<Arc<ResolvedViewportMesh>> = Vec::with_capacity(selected.len());
    let mut keys = Vec::with_capacity(selected.len());
    for (i, (mesh, reversed)) in selected.into_iter().enumerate() {
        let previous = old_keys.get(i).copied().zip(old_parts.get(i));
        let fingerprint = material_fingerprint(&scene, mesh.material.unwrap_or(0));
        let shared_material = keys.iter().position(|key| *key == fingerprint)
            .map(|j| parts[j].material_slot);
        match upload_primitive(renderer, path, &scene, mesh, reversed, previous, in_place, shared_material, fingerprint) {
            Ok((part, key)) => {
                parts.push(part);
                keys.push(key);
            }
            Err(error) => {
                // Do not publish a half-updated group. Newly staged vertex/index
                // slots never reached a draw packet; existing leases stay valid.
                for (j, part) in parts.iter().enumerate() {
                    if !old_parts.get(j).is_some_and(|old| Arc::ptr_eq(old, part)) {
                        renderer.registry.retire_unmapped_mesh_slot(part.mesh_slot);
                    }
                }
                return Err(error);
            }
        }
    }
    Ok((parts, keys, draws, scene.viewport_skin_draw))
}

fn upload_primitive(
    renderer: &mut Renderer,
    path: &Path,
    scene: &GltfSceneData,
    mesh_data: &GltfMeshData,
    reversed: bool,
    previous: Option<(ViewportMaterialKey, &Arc<ResolvedViewportMesh>)>,
    in_place: bool,
    shared_material: Option<usize>,
    material_key: ViewportMaterialKey,
) -> Result<(Arc<ResolvedViewportMesh>, ViewportMaterialKey), ViewportLoadError> {
    let mut mesh = gltf_mesh_to_render_mesh(mesh_data);
    if reversed {
        // Use the same corrected indices for color, opaque depth and classic
        // shadow paths rather than changing cull policy for the whole viewport.
        for triangle in mesh.indices.chunks_exact_mut(3) {
            triangle.swap(1, 2);
        }
    }
    let mat_index = mesh_data.material.unwrap_or(0);
    let eligible = !reversed && scene
        .materials
        .get(mat_index)
        .is_none_or(|m| m.alpha_mode == redox_asset::GltfAlphaMode::Opaque && !m.double_sided);
    let stable_material = previous.filter(|(old_key, _)| {
        *old_key == material_key
            || (in_place
                && old_key.params == material_key.params
                && old_key.albedo.is_some()
                && material_key.albedo.is_some())
    });

    // The Arc is the lifetime token for the physical GPU slot. Reuse the same
    // Arc, not a second owner token for the same index, when only the albedo
    // changes. Exact index/vertex comparison needs no GPU readback or hash.
    let stable_geometry = stable_material.filter(|(_, old)| {
        eligible == old.vg_dag_key.is_some()
            && old.cpu_mesh.indices == mesh.indices
            && bytemuck::cast_slice::<Vertex, u8>(&old.cpu_mesh.vertices)
                == bytemuck::cast_slice::<Vertex, u8>(&mesh.vertices)
    });
    let replace_albedo = |renderer: &mut Renderer, old_key, slot| {
        if old_key != material_key {
            let image = viewport_albedo(scene, mat_index)
                .ok_or_else(|| "viewport albedo is missing".to_string())?;
            renderer.replace_viewport_albedo(slot, &image.rgba_bytes, image.width, image.height)?;
        }
        Ok(())
    };
    if let Some((old_key, old)) = stable_geometry {
        replace_albedo(renderer, old_key, old.material_slot).map_err(ViewportLoadError::Source)?;
        return Ok((Arc::clone(old), material_key));
    }

    let mesh_slot =
        renderer
            .try_upload_mesh(&mesh)
            .map_err(|error| ViewportLoadError::MeshBudget {
                limit: renderer.memory_limit(error.category),
            })?;
    let material_slot = match stable_material {
        Some((old_key, old)) => {
            replace_albedo(renderer, old_key, old.material_slot).map(|()| old.material_slot)
        }
        None => match shared_material {
            Some(shared) => Ok(shared),
            None => material_from_gltf(renderer, scene, mat_index),
        },
    }
    .map_err(|reason| {
        // This anonymous mesh has not appeared in a draw packet yet.
        renderer.registry.retire_unmapped_mesh_slot(mesh_slot);
        ViewportLoadError::Source(reason)
    })?;
    let vg_dag_key = eligible.then(|| {
        use redox_render::virtual_geometry::{DagParams, cache};
        cache::dag_cache_key(&mesh, &DagParams::default(), 0)
    });
    Ok((
        Arc::new(ResolvedViewportMesh {
            mesh_slot,
            material_slot,
            local_bounds: mesh.aabb,
            source_path: path.to_path_buf(),
            cpu_mesh: mesh,
            vg_dag_key,
        }),
        material_key,
    ))
}

/// Converts [`GltfMeshData`] into engine [`Mesh`].
pub fn gltf_mesh_to_render_mesh(data: &GltfMeshData) -> Mesh {
    let n_verts = data.positions.len();
    let normals: Vec<[f32; 3]> = if data.normals.len() == n_verts {
        data.normals.clone()
    } else {
        vec![[0.0, 1.0, 0.0]; n_verts]
    };
    let uvs: Vec<[f32; 2]> = if data.uvs.len() == n_verts {
        data.uvs.clone()
    } else {
        vec![[0.0, 0.0]; n_verts]
    };
    let tangents: Vec<[f32; 3]> = if data.tangents.len() == n_verts {
        data.tangents.iter().map(|t| [t[0], t[1], t[2]]).collect()
    } else {
        tangent::compute_tangents(&data.positions, &normals, &uvs, &data.indices)
            .into_iter()
            .map(|t| [t[0], t[1], t[2]])
            .collect()
    };

    let vertices: Vec<Vertex> = (0..n_verts)
        .map(|i| Vertex {
            position: data.positions[i],
            normal: normals[i],
            uv: uvs[i],
            uv2: [0.0, 0.0],
            tangent: tangents[i],
        })
        .collect();
    Mesh::new(vertices, data.indices.clone())
}

/// Fingerprint exactly the fields uploaded by material_from_gltf. Image identity
/// comes from decoded dimensions and pixels, so file re-encoding alone doesn't reupload it.
fn viewport_albedo(scene: &GltfSceneData, index: usize) -> Option<&redox_asset::GltfTextureData> {
    let source = scene.materials.get(index)?.base_color.as_ref()?;
    scene.textures.get(source.image_index)
}

fn material_fingerprint(scene: &GltfSceneData, index: usize) -> ViewportMaterialKey {
    let mut digest = Sha256::new();
    if let Some(src) = scene.materials.get(index) {
        use redox_asset::GltfAlphaMode::{Blend, Mask, Opaque};
        let alpha_mode = match src.alpha_mode {
            Opaque => 0,
            Mask => 1,
            Blend => 2,
        };
        digest.update([1, u8::from(src.double_sided), alpha_mode]);
        if alpha_mode == 1 {
            digest.update(src.alpha_cutoff.to_le_bytes());
        }
        for value in src
            .base_color_factor
            .into_iter()
            .chain([src.roughness_factor, src.metallic_factor])
            .chain(src.emissive_factor)
        {
            digest.update(value.to_le_bytes());
        }
    } else {
        digest.update([0]);
    }
    let albedo = viewport_albedo(scene, index).map(|image| {
        let mut digest = Sha256::new();
        digest.update(image.width.to_le_bytes());
        digest.update(image.height.to_le_bytes());
        digest.update(&image.rgba_bytes);
        digest.finalize().into()
    });
    ViewportMaterialKey {
        params: digest.finalize().into(),
        albedo,
    }
}

fn material_from_gltf(
    renderer: &mut Renderer,
    scene: &GltfSceneData,
    index: usize,
) -> Result<usize, String> {
    let Some(src) = scene.materials.get(index) else {
        return Ok(renderer.add_material(Material::solid(Vec3::new(0.72, 0.74, 0.78))));
    };
    let mut material = Material::solid(Vec3::new(
        src.base_color_factor[0],
        src.base_color_factor[1],
        src.base_color_factor[2],
    ));
    material.roughness = src.roughness_factor;
    material.metallic = src.metallic_factor;
    material.emissive = Vec3::new(
        src.emissive_factor[0],
        src.emissive_factor[1],
        src.emissive_factor[2],
    );
    material.double_sided = src.double_sided;
    match src.alpha_mode {
        redox_asset::GltfAlphaMode::Opaque => {}
        redox_asset::GltfAlphaMode::Mask => {
            material.base_alpha = src.base_color_factor[3];
            material.alpha_test = true;
            material.alpha_cutoff = Some(src.alpha_cutoff);
        }
        redox_asset::GltfAlphaMode::Blend => {
            material.base_alpha = src.base_color_factor[3];
            material.straight_alpha = true;
        }
    }
    if let Some(img) = viewport_albedo(scene, index) {
        renderer.create_viewport_textured_material(material, &img.rgba_bytes, img.width, img.height)
    } else {
        Ok(renderer.add_material(material))
    }
}
