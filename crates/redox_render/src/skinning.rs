//! Skinned meshes: the pose is applied on the CPU and the deformed vertices are streamed into
//! an ordinary mesh slot, so every existing pass (PBR, VSM / point shadows, normal
//! prepass, GTAO, TAA) draws it unchanged.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use redox_anim::SkinnedGeometry;
use redox_math::{Aabb, Mat4, Vec3};

use crate::mesh::{Mesh, Vertex};
use crate::renderer::Renderer;
use crate::skinning_gpu::{GpuSkin, run_batch};

/// Counts the pose changes of a skinned mesh. Its `version` only moves when the matrices or the
/// morph weights written by a call differ from the previous ones, so a paused animation keeps the
/// same version and its shadow pages are left alone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct PoseTracker {
    skin_key: u64,
    morph_key: u64,
    version: u32,
}

impl PoseTracker {
    /// Records the keys of the pose written by one call; bumps the version if either changed.
    fn record(&mut self, skin_key: u64, morph_key: u64) {
        if (skin_key, morph_key) != (self.skin_key, self.morph_key) {
            self.skin_key = skin_key;
            self.morph_key = morph_key;
            self.version = self.version.wrapping_add(1);
        }
    }
}

/// Hash of the skin matrices' bit patterns.
fn hash_matrices(matrices: &[Mat4]) -> u64 {
    let mut hasher = DefaultHasher::new();
    for matrix in matrices {
        for column in matrix.to_cols_array_2d() {
            for value in column {
                value.to_bits().hash(&mut hasher);
            }
        }
    }
    hasher.finish()
}

/// Hash of the morph weights' bit patterns.
fn hash_weights(weights: &[f32]) -> u64 {
    let mut hasher = DefaultHasher::new();
    for weight in weights {
        weight.to_bits().hash(&mut hasher);
    }
    hasher.finish()
}

/// Tangent used for vertices of geometry that carries no tangents (`SkinnedGeometry::tangents`
/// empty). Such geometry gets a fixed direction, which normal maps cannot use meaningfully.
const DEFAULT_TANGENT: [f32; 3] = [1.0, 0.0, 0.0];

/// Which path deforms a skinned mesh: the CPU (`update`) or the compute pass (`update_gpu`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SkinningMode {
    /// Chosen per frame by [`choose_skinning_mode`]: GPU when the mesh is large enough or the
    /// frame has enough skinned meshes, otherwise CPU.
    #[default]
    Auto,
    /// Always the CPU path.
    Cpu,
    /// Always the GPU path, when the renderer and the geometry allow it.
    Gpu,
}

/// Vertex count from which one skinned mesh goes to the GPU on its own.
///
/// Measured with `threshold_bench` (release, RTX 4060 Ti, 2026-10-30, `docs/BENCHMARKS.md`): at
/// 500 vertices one mesh costs the same on both paths (0.076 ms CPU, 0.071 ms GPU with its own
/// submit); at 2000 the GPU is 3.7 times faster (0.099 against 0.027 ms).
pub const GPU_SKIN_MIN_VERTICES: usize = 1024;

/// Number of skinned meshes in a frame from which every one of them goes to the GPU batch.
///
/// Measured: 500-vertex meshes in one batch cost 0.036 ms for 1, 0.068 ms for 10 and 0.24 ms for
/// 100, against 0.076, 0.26 and 2.5 ms on the CPU; one submit per mesh is slower than the CPU
/// there (0.38 against 0.26 ms for 10), so this only pays when the meshes are skinned together
/// with `SkinnedMeshBinding::update_gpu_batch`.
pub const GPU_BATCH_MIN_MESHES: usize = 4;

/// Cost of a mesh with morph targets relative to one without (the morph pass reads every target).
/// An estimate, not a measurement (`threshold_bench` has no morph case yet).
pub const MORPH_COST_FACTOR: usize = 2;

/// The `Auto` choice: GPU when the (morph-weighted) vertex count alone reaches
/// [`GPU_SKIN_MIN_VERTICES`], or the frame has at least [`GPU_BATCH_MIN_MESHES`] skinned meshes.
pub fn choose_skinning_mode(
    vertices: usize,
    meshes_in_frame: usize,
    has_morphs: bool,
) -> SkinningMode {
    let cost = if has_morphs {
        vertices.saturating_mul(MORPH_COST_FACTOR)
    } else {
        vertices
    };
    if cost >= GPU_SKIN_MIN_VERTICES || meshes_in_frame >= GPU_BATCH_MIN_MESHES {
        SkinningMode::Gpu
    } else {
        SkinningMode::Cpu
    }
}

/// The path a mesh takes: an explicit mode wins over `Auto`; without GPU skinning it is always CPU.
pub fn resolve_skinning_mode(
    requested: SkinningMode,
    gpu_available: bool,
    vertices: usize,
    meshes_in_frame: usize,
    has_morphs: bool,
) -> SkinningMode {
    if !gpu_available {
        return SkinningMode::Cpu;
    }
    match requested {
        SkinningMode::Auto => choose_skinning_mode(vertices, meshes_in_frame, has_morphs),
        explicit => explicit,
    }
}

/// A skinned mesh uploaded to the renderer plus the scratch buffers to refresh it each frame.
pub struct SkinnedMeshBinding {
    geometry: SkinnedGeometry,
    /// Mesh slot to put into [`crate::RenderObject::mesh_index`].
    pub mesh_slot: usize,
    /// Local-space bounds the vertices are quantised against (also valid for culling).
    pub bounds: Aabb,
    vertices: Vec<Vertex>,
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    /// Deformed tangents; stays empty when the geometry has no tangents.
    tangents: Vec<[f32; 3]>,
    /// Bounds of the vertices before the most recent [`Self::update`].
    previous_bounds: Option<Aabb>,
    /// GPU skinning resources; `None` when the renderer or geometry cannot skin on the GPU.
    gpu: Option<GpuSkin>,
    /// Set once [`Self::update_gpu`] ran: `deformed_bounds` is then the conservative `bounds`.
    gpu_skinned: bool,
    /// Morph target weights applied by [`Self::update`] (CPU path); see [`Self::set_morph_weights`].
    morph_weights: Vec<f32>,
    /// Requested skinning path; `Auto` is resolved per frame by [`Self::resolved_mode`].
    mode: SkinningMode,
    /// Pose version for the shadow code; see [`Self::pose_version`].
    pose: PoseTracker,
}

impl SkinnedMeshBinding {
    /// Uploads the bind pose. `bounds_margin` inflates the bind-pose bounds on every side; it
    /// must cover how far any animation can move a vertex away from the bind pose.
    pub fn new(renderer: &mut Renderer, geometry: &SkinnedGeometry, bounds_margin: f32) -> Self {
        // F7-08: geometries without tangents get Lengyel-generated ones up
        // front, so CPU deformation, GPU skinning and the mesh slot all see
        // real tangent frames instead of the fixed placeholder tangent.
        let owned_geometry;
        let geometry = if geometry.has_tangents() {
            geometry
        } else {
            owned_geometry = {
                let mut owned = geometry.clone();
                owned.tangents = crate::mesh::tangent::compute_tangents(
                    &owned.positions,
                    &owned.normals,
                    &owned.uvs,
                    &owned.indices,
                )
                .iter()
                .map(|t| [t[0], t[1], t[2]])
                .collect();
                owned
            };
            &owned_geometry
        };
        let vertices = bind_vertices(geometry);
        let bind_bounds = vertices
            .iter()
            .fold(Aabb::empty(), |b, v| b.expand(Vec3::from(v.position)));
        let bounds = Aabb::from_center_size(
            bind_bounds.center(),
            bind_bounds.half_extents() + Vec3::splat(bounds_margin.max(0.0)),
        );
        let mesh = Mesh {
            vertices: vertices.clone(),
            indices: geometry.indices.clone(),
            aabb: bounds,
        };
        let mesh_slot = renderer.upload_mesh(&mesh);
        let gpu = if renderer.use_compressed_vertices {
            renderer.mesh_vertex_buffer(mesh_slot).and_then(|vb| {
                GpuSkin::new(
                    renderer.device(),
                    renderer.skin_pipeline(),
                    geometry,
                    &bounds,
                    vb,
                )
            })
        } else {
            None
        };
        Self {
            geometry: geometry.clone(),
            mesh_slot,
            bounds,
            vertices,
            positions: Vec::new(),
            normals: Vec::new(),
            tangents: Vec::new(),
            previous_bounds: None,
            gpu,
            gpu_skinned: false,
            morph_weights: Vec::new(),
            mode: SkinningMode::Auto,
            pose: PoseTracker::default(),
        }
    }

    /// Version of the deformed pose: bumped by a skin or morph write that changes the pose, and
    /// left alone by a write of the same pose. Put it into `RenderObject::pose_version`, so the
    /// shadow pages under a running animation refresh and a paused one does not.
    pub fn pose_version(&self) -> u32 {
        self.pose.version
    }

    /// The requested skinning path (default [`SkinningMode::Auto`]).
    pub fn skinning_mode(&self) -> SkinningMode {
        self.mode
    }

    /// Sets the requested skinning path; the caller uses [`Self::resolved_mode`] to pick the call.
    pub fn set_skinning_mode(&mut self, mode: SkinningMode) {
        self.mode = mode;
    }

    /// The path this mesh takes in a frame with `meshes_in_frame` skinned meshes.
    pub fn resolved_mode(&self, meshes_in_frame: usize) -> SkinningMode {
        resolve_skinning_mode(
            self.mode,
            self.gpu.is_some(),
            self.geometry.vertex_count(),
            meshes_in_frame,
            !self.geometry.morph_targets.is_empty(),
        )
    }

    /// Sets the morph target weights (one per target; missing ones count as 0). Applied by the next
    /// [`Self::update`] on the CPU path, and written to the GPU skinning pass immediately. Does
    /// nothing for a mesh without morph targets.
    pub fn set_morph_weights(&mut self, renderer: &Renderer, weights: &[f32]) {
        if self.geometry.morph_targets.is_empty() {
            return;
        }
        self.morph_weights = weights.to_vec();
        self.pose
            .record(self.pose.skin_key, hash_weights(&self.morph_weights));
        if let Some(gpu) = &self.gpu {
            gpu.upload_morph_weights(renderer.queue(), weights);
        }
    }

    /// Skins on the GPU: uploads `skin_matrices`, runs a compute pass that blends the bind pose
    /// and writes the quantised vertices straight into the mesh slot's vertex buffer.
    ///
    ///
    /// Returns `false` (leaving the mesh untouched) when `skin_matrices` has fewer matrices than
    /// the highest joint index needs, or the renderer cannot skin on the GPU. Nothing is read
    /// back, so afterwards [`Self::deformed_bounds`] and [`Self::swept_bounds`] return the
    /// conservative quantisation [`Self::bounds`].
    pub fn update_gpu(&mut self, renderer: &Renderer, skin_matrices: &[Mat4]) -> bool {
        let Some(gpu) = &self.gpu else {
            return false;
        };
        let ran = gpu.run(
            renderer.device(),
            renderer.queue(),
            renderer.skin_pipeline(),
            skin_matrices,
        );
        if ran {
            self.gpu_skinned = true;
            self.positions.clear();
            self.previous_bounds = None;
            self.pose.record(
                hash_matrices(skin_matrices),
                hash_weights(&self.morph_weights),
            );
        }
        ran
    }

    /// Skins many bindings in one command buffer and one queue submit (the per-binding
    /// [`Self::update_gpu`] submits every time, which dominates for small meshes).
    ///
    /// Entries that cannot be skinned on the GPU, or have too few matrices, are skipped and left
    /// untouched. Returns how many were skinned; those behave as after [`Self::update_gpu`].
    pub fn update_gpu_batch(
        renderer: &Renderer,
        items: &mut [(&mut SkinnedMeshBinding, &[Mat4])],
    ) -> usize {
        let accepted: Vec<bool> = items
            .iter()
            .map(|(binding, matrices)| {
                binding
                    .gpu
                    .as_ref()
                    .is_some_and(|gpu| matrices.len() >= gpu.required_matrices())
            })
            .collect();
        let jobs: Vec<(&GpuSkin, &[Mat4])> = items
            .iter()
            .zip(&accepted)
            .filter(|(_, ok)| **ok)
            .filter_map(|((binding, matrices), _)| binding.gpu.as_ref().map(|gpu| (gpu, *matrices)))
            .collect();
        let skinned = run_batch(
            renderer.device(),
            renderer.queue(),
            renderer.skin_pipeline(),
            &jobs,
        );
        drop(jobs);
        for ((binding, matrices), ok) in items.iter_mut().zip(accepted) {
            if ok {
                binding.gpu_skinned = true;
                binding.positions.clear();
                binding.previous_bounds = None;
                binding.pose.record(
                    hash_matrices(matrices),
                    hash_weights(&binding.morph_weights),
                );
            }
        }
        skinned
    }

    /// Deforms the mesh with `skin_matrices` (`Pose::skin_matrices`) and uploads the result.
    /// Tangents are deformed too when the geometry has them; otherwise the bind-pose tangent
    /// is kept. Returns `false` if the renderer rejected the update.
    pub fn update(&mut self, renderer: &Renderer, skin_matrices: &[Mat4]) -> bool {
        self.gpu_skinned = false;
        self.pose.record(
            hash_matrices(skin_matrices),
            hash_weights(&self.morph_weights),
        );
        self.previous_bounds = (!self.positions.is_empty()).then(|| self.deformed_bounds());
        self.geometry.deform_morphed_all_into(
            skin_matrices,
            &self.morph_weights,
            &mut self.positions,
            &mut self.normals,
            &mut self.tangents,
        );
        for (index, ((vertex, position), normal)) in self
            .vertices
            .iter_mut()
            .zip(&self.positions)
            .zip(&self.normals)
            .enumerate()
        {
            vertex.position = *position;
            vertex.normal = *normal;
            if let Some(tangent) = self.tangents.get(index) {
                vertex.tangent = *tangent;
            }
        }
        renderer.update_mesh_vertices(self.mesh_slot, &self.vertices)
    }

    /// Tight local-space bounds of the vertices from the last [`Self::update`] (the bind-pose
    /// bounds before the first update).
    pub fn deformed_bounds(&self) -> Aabb {
        if self.gpu_skinned {
            return self.bounds;
        }
        let points: &[[f32; 3]] = if self.positions.is_empty() {
            &self.geometry.positions
        } else {
            &self.positions
        };
        points
            .iter()
            .fold(Aabb::empty(), |b, p| b.expand(Vec3::from(*p)))
    }

    /// Bounds covering where the mesh was before the last update and where it is now.
    ///
    /// Shadow pages must be invalidated over this region: pages at the *old* position still
    /// hold the old shadow, and clearing only the new footprint leaves it behind.
    pub fn swept_bounds(&self) -> Aabb {
        let now = self.deformed_bounds();
        match self.previous_bounds {
            Some(prev) => Aabb {
                min: now.min.min(prev.min),
                max: now.max.max(prev.max),
            },
            None => now,
        }
    }

    /// Whether `point` lies inside the quantisation bounds (deformed vertices outside would clip).
    pub fn bounds_contain(&self, point: Vec3) -> bool {
        self.bounds.contains_point(point)
    }

    /// Largest distance any deformed vertex of the last [`Self::update`] lies outside `bounds`.
    pub fn last_overshoot(&self) -> f32 {
        let (min, max) = (
            self.bounds.center() - self.bounds.half_extents(),
            self.bounds.center() + self.bounds.half_extents(),
        );
        self.positions
            .iter()
            .map(|p| {
                let p = Vec3::from(*p);
                (min - p).max(p - max).max(Vec3::ZERO).max_element()
            })
            .fold(0.0, f32::max)
    }
}

fn bind_vertices(geometry: &SkinnedGeometry) -> Vec<Vertex> {
    (0..geometry.vertex_count())
        .map(|i| Vertex {
            position: geometry.positions[i],
            normal: geometry.normals[i],
            uv: geometry.uvs[i],
            uv2: [0.0, 0.0],
            tangent: geometry.tangents.get(i).copied().unwrap_or(DEFAULT_TANGENT),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use redox_anim::Pose;
    use redox_anim::procedural::chain_model;

    #[test]
    fn a_repeated_pose_keeps_the_pose_version() {
        let matrices = [Mat4::IDENTITY, Mat4::from_translation(Vec3::X)];
        let mut tracker = PoseTracker::default();
        tracker.record(hash_matrices(&matrices), hash_weights(&[]));
        let version = tracker.version;
        tracker.record(hash_matrices(&matrices), hash_weights(&[]));
        assert_eq!(tracker.version, version);
    }

    #[test]
    fn a_changed_skin_pose_bumps_the_pose_version() {
        let mut tracker = PoseTracker::default();
        tracker.record(hash_matrices(&[Mat4::IDENTITY]), 0);
        let version = tracker.version;
        tracker.record(hash_matrices(&[Mat4::from_translation(Vec3::Y)]), 0);
        assert_ne!(tracker.version, version);
    }

    #[test]
    fn a_morph_weight_change_bumps_the_pose_version() {
        let mut tracker = PoseTracker::default();
        tracker.record(0, hash_weights(&[0.0, 1.0]));
        let version = tracker.version;
        tracker.record(0, hash_weights(&[0.5, 1.0]));
        assert_ne!(tracker.version, version);
    }

    #[test]
    fn bind_vertices_copy_geometry() {
        let model = chain_model(2, 0.5, 0.1, 6);
        let v = bind_vertices(&model.geometry);
        assert_eq!(v.len(), model.geometry.vertex_count());
        assert_eq!(v[3].position, model.geometry.positions[3]);
        assert_eq!(v[3].tangent, DEFAULT_TANGENT);
    }

    /// The margin used by the demo must keep every animated vertex inside the quantisation box.
    #[test]
    fn demo_animation_stays_inside_inflated_bounds() {
        let model = redox_anim::procedural::demo_rig();
        let vertices = bind_vertices(&model.geometry);
        let bind = vertices
            .iter()
            .fold(Aabb::empty(), |b, v| b.expand(Vec3::from(v.position)));
        let margin = bind.half_extents().max_element();
        let bounds =
            Aabb::from_center_size(bind.center(), bind.half_extents() + Vec3::splat(margin));

        let (mut p, mut n) = (Vec::new(), Vec::new());
        for clip in &model.clips {
            for step in 0..40 {
                let t = clip.duration * step as f32 / 40.0;
                let local = clip.sample(&model.skeleton, t, true);
                let pose = Pose::from_local(&model.skeleton, &local);
                model
                    .geometry
                    .deform_into(&pose.skin_matrices(&model.skeleton), &mut p, &mut n);
                for pos in &p {
                    assert!(
                        bounds.contains_point(Vec3::from(*pos)),
                        "{} t={t}: {pos:?} outside {bounds:?}",
                        clip.name
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod skinning_mode_tests {
    use super::*;

    #[test]
    fn the_default_mode_is_auto() {
        assert_eq!(SkinningMode::default(), SkinningMode::Auto);
    }

    #[test]
    fn small_meshes_alone_use_the_cpu() {
        let mode = choose_skinning_mode(GPU_SKIN_MIN_VERTICES - 1, 1, false);
        assert_eq!(mode, SkinningMode::Cpu);
    }

    #[test]
    fn many_meshes_switch_to_the_gpu_batch() {
        assert_eq!(
            choose_skinning_mode(500, GPU_BATCH_MIN_MESHES, false),
            SkinningMode::Gpu
        );
        assert_eq!(
            choose_skinning_mode(500, GPU_BATCH_MIN_MESHES - 1, false),
            SkinningMode::Cpu
        );
    }

    #[test]
    fn large_meshes_use_the_gpu_even_alone() {
        assert_eq!(
            choose_skinning_mode(GPU_SKIN_MIN_VERTICES, 1, false),
            SkinningMode::Gpu
        );
    }

    #[test]
    fn morph_targets_count_towards_the_cost() {
        let vertices = GPU_SKIN_MIN_VERTICES / MORPH_COST_FACTOR;
        assert_eq!(choose_skinning_mode(vertices, 1, true), SkinningMode::Gpu);
        assert_eq!(choose_skinning_mode(vertices, 1, false), SkinningMode::Cpu);
    }

    #[test]
    fn explicit_modes_override_auto() {
        let small = (10, 1, false);
        let large = (1_000_000, 100, false);
        assert_eq!(
            resolve_skinning_mode(SkinningMode::Gpu, true, small.0, small.1, small.2),
            SkinningMode::Gpu
        );
        assert_eq!(
            resolve_skinning_mode(SkinningMode::Cpu, true, large.0, large.1, large.2),
            SkinningMode::Cpu
        );
        assert_eq!(
            resolve_skinning_mode(SkinningMode::Auto, true, large.0, large.1, large.2),
            SkinningMode::Gpu
        );
    }

    #[test]
    fn without_gpu_skinning_every_mode_is_cpu() {
        for requested in [SkinningMode::Auto, SkinningMode::Gpu] {
            let mode = resolve_skinning_mode(requested, false, 1_000_000, 100, true);
            assert_eq!(mode, SkinningMode::Cpu);
        }
    }
}

#[cfg(test)]
mod tangent_tests {
    use super::*;

    #[test]
    fn bind_vertices_use_geometry_tangents_when_present() {
        let mut g = redox_anim::procedural::chain_model(2, 0.5, 0.1, 6).geometry;
        g.tangents = (0..g.vertex_count())
            .map(|i| [0.0, 0.0, 1.0 + i as f32])
            .collect();
        let v = bind_vertices(&g);
        assert_eq!(v[3].tangent, [0.0, 0.0, 4.0]);
    }

    #[test]
    fn bind_vertices_fall_back_to_the_default_tangent() {
        let g = redox_anim::procedural::chain_model(2, 0.5, 0.1, 6).geometry;
        assert!(!g.has_tangents());
        assert!(
            bind_vertices(&g)
                .iter()
                .all(|v| v.tangent == DEFAULT_TANGENT)
        );
    }
}
