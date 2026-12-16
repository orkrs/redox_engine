//! GPU-cull recording of the VG runtime: the two-phase Hi-Z cull (phase 1 on the previous pyramid,
//! phase 2 re-tests the rejects against the current one) and the readback of the draw count. The
//! flat meshlet path and the DAG path (see `dag_gpu`) share this recording.

//! DAG virtual geometry on the VG runtime (VG-02): registration of DAG assets, DAG instances, the
//! GPU traversal and its draw path, next to the flat meshlet path (mixed scenes are allowed).
//!
//! v1 limits: instances are culled against the frustum on the CPU and seeded with their roots on
//! the CPU (no `vg_instance_cull` shader); draws take the GPU count directly when
//! `MULTI_DRAW_INDIRECT_COUNT` is available (R2), else the one-frame-late readback count.
//! Capacities are constants below, because `VGConfig` is outside this change.

use std::collections::HashMap;

use crate::mesh::{CompressedVertex, bounds_vectors, compress_vertices};
use crate::virtual_geometry::culling::{Frustum, max_scale, transform_point};
use crate::virtual_geometry::dag::{ClusterDag, DagInstance, VGDagAsset};
use crate::virtual_geometry::dag_gpu::{COUNTER_CMD, DagFrame, DagTraversal, MAX_STREAM_PAGES};
use crate::virtual_geometry::gpu_cull::CullParamsUniform;
use crate::virtual_geometry::indirect::IndirectDrawBuffer;
use crate::virtual_geometry::meshlet::{MeshletDescriptor, VGInstanceData};
use crate::virtual_geometry::pool::PagePool;
use crate::virtual_geometry::rvg::{RvgIndex, decode_page, read_index};
use crate::virtual_geometry::streaming::{LoadCandidate, plan_loads};

use super::{VGAssetId, VGInstanceHandle, VGSystem};

/// Clusters of all DAG assets together.
const DAG_MAX_CLUSTERS: usize = 1 << 16;
/// Child ids of all DAG assets together.
const DAG_MAX_CHILD_IDS: usize = 1 << 17;
/// Entries of each traversal queue and of the Hi-Z reject list.
const DAG_QUEUE_CAPACITY: u32 = 1 << 15;
/// Identity transform for slots that hold no DAG instance this frame.
const IDENTITY: [[f32; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// Where a registered DAG asset lives in the global buffers.
#[derive(Clone, Copy, Debug)]
struct DagStoredAsset {
    /// Index of the hierarchy in [`DagState::hierarchies`].
    dag_index: usize,
    /// Local bounds, as the flat path stores them for vertex decoding.
    bounds_min: [f32; 4],
    bounds_extent: [f32; 4],
    /// Slot in the global meshlet table of the record that carries the asset's material: the
    /// resolve pass reads the material of an instance from `meshlets[meshlet_offset]`.
    material_slot: u32,
}

/// A streamed DAG asset: DAG resident, geometry pages paged in on GPU request (spec F3-01).
pub(super) struct StreamingAsset {
    index: RvgIndex,
    bytes: Vec<u8>,
    cluster_base: u32,
    page_base: u32,
    /// Slot holding each page, by local page id.
    slots: Vec<Option<u32>>,
    /// Consecutive frames each page has been requested while missing.
    streaks: Vec<u32>,
    /// Deepest DAG level among each page's clusters (load priority).
    page_levels: Vec<u32>,
    bounds: redox_math::Aabb,
}

/// DAG-path state of [`VGSystem`].
pub(super) struct DagState {
    pub(crate) traversal: DagTraversal,
    /// Draw commands of the traversal; drawn with the same vis state as the flat path.
    indirect: IndirectDrawBuffer,
    /// Hierarchies of all registered DAG assets, in registration order.
    hierarchies: Vec<ClusterDag>,
    /// `(vertex_base, index_base)` of every hierarchy.
    bases: Vec<(u32, u32)>,
    assets: HashMap<VGAssetId, DagStoredAsset>,
    /// Live DAG instances: `(slot in instance_data, index of the hierarchy)`.
    instances: HashMap<VGInstanceHandle, (usize, usize)>,
    /// Streamed assets (spec F3-01 step 4), in registration order.
    streaming: Vec<StreamingAsset>,
    /// Page pool over the reserved slot region of the global buffers.
    pool: Option<PagePool>,
    pool_vertex_base: u32,
    pool_index_base: u32,
    slot_verts: u32,
    slot_indices: u32,
    /// Monotone frame counter for pool LRU/hold decisions.
    frame_no: u64,
    pages_in: u64,
    pages_out: u64,
}

impl DagState {
    /// Creates the traversal and the draw-command buffer.
    pub(super) fn new(device: &wgpu::Device, max_instances: usize, max_commands: usize) -> Self {
        Self {
            traversal: DagTraversal::new(
                device,
                DAG_QUEUE_CAPACITY,
                max_instances as u32,
                DAG_MAX_CLUSTERS as u32,
                DAG_MAX_CHILD_IDS as u32,
            ),
            indirect: IndirectDrawBuffer::new(device, max_commands, "vg_dag_indirect_draw"),
            hierarchies: Vec::new(),
            bases: Vec::new(),
            assets: HashMap::new(),
            instances: HashMap::new(),
            streaming: Vec::new(),
            pool: None,
            pool_vertex_base: 0,
            pool_index_base: 0,
            slot_verts: 0,
            slot_indices: 0,
            frame_no: 0,
            pages_in: 0,
            pages_out: 0,
        }
    }
}

/// Whether the sphere of `bound` (local space, radius in w) placed with `transform` meets the frustum.
fn sphere_in_frustum(frustum: &Frustum, transform: [[f32; 4]; 4], bound: [f32; 4]) -> bool {
    let centre = transform_point(&transform, [bound[0], bound[1], bound[2]]);
    let radius = bound[3] * max_scale(&transform);
    frustum.planes.iter().all(|p| {
        let d = p[0] * centre[0] + p[1] * centre[1] + p[2] * centre[2] + p[3];
        d >= -radius
    })
}

impl VGSystem {
    /// Registers a DAG asset: its vertices and triangle indices are appended to the global buffers
    /// and its hierarchy joins the traversal. Returns `None` when a buffer or a DAG capacity is full.
    ///
    /// Stored triangle indices stay local to the asset; draws add the asset's vertex base as
    /// `base_vertex`. The cluster `index_offset` in GPU data is rebased by the index base.
    pub fn register_dag_asset(
        &mut self,
        asset: VGDagAsset,
        queue: &wgpu::Queue,
    ) -> Option<VGAssetId> {
        let vert_needed = asset.vertices.len();
        let idx_needed = asset.indices.len();
        if self.vertex_watermark as usize + vert_needed > self.config.max_vertices
            || self.index_watermark as usize + idx_needed > self.config.max_indices
        {
            log::warn!("[VGSystem] Not enough GPU buffer space for a DAG asset");
            return None;
        }

        let vertex_base = self.vertex_watermark;
        let index_base = self.index_watermark;
        let dag_index = self.dag.hierarchies.len();
        self.dag.hierarchies.push(asset.dag);
        self.dag.bases.push((vertex_base, index_base));
        if self
            .dag
            .traversal
            .upload_dags(queue, &self.dag.hierarchies, &self.dag.bases)
            .is_err()
        {
            log::warn!("[VGSystem] DAG hierarchy capacity is full");
            self.dag.hierarchies.pop();
            self.dag.bases.pop();
            return None;
        }

        let aabb = redox_math::Aabb {
            min: redox_math::Vec3::from_array(asset.aabb[0]),
            max: redox_math::Vec3::from_array(asset.aabb[1]),
        };
        let compressed = compress_vertices(&asset.vertices, &aabb);
        let (bounds_min, bounds_extent) = bounds_vectors(&aabb);
        queue.write_buffer(
            &self.vertex_buffer,
            u64::from(vertex_base) * std::mem::size_of::<CompressedVertex>() as u64,
            bytemuck::cast_slice(&compressed),
        );
        // The cluster builder preserves the source winding (counter-clockwise seen from
        // outside), exactly like the classic VG path: upload as-is. Flipping here culled
        // every near face and shaded the far side instead (the ground showed bottom normals).
        queue.write_buffer(
            &self.index_buffer,
            u64::from(index_base) * std::mem::size_of::<u32>() as u64,
            bytemuck::cast_slice(&asset.indices),
        );
        self.vertex_watermark += vert_needed as u32;
        self.index_watermark += idx_needed as u32;

        // The resolve pass finds an instance's material through a meshlet record. DAG assets draw
        // their own clusters, so this record is a stand-in that only carries the material.
        let material_slot = self.global_meshlets.len() as u32;
        self.global_meshlets.push(MeshletDescriptor {
            vertex_offset: 0,
            vertex_count: 0,
            index_offset: 0,
            index_count: 0,
            sphere_center: [0.0; 3],
            sphere_radius: 0.0,
            cone_axis: [0.0, 0.0, 1.0],
            cone_cutoff: -1.0,
            lod_error: 0.0,
            lod_level: 0,
            material_index: asset.material_index,
            _pad: 0,
        });
        self.meshlets_dirty = true;

        let id = VGAssetId(self.next_asset_id);
        self.next_asset_id += 1;
        self.dag.assets.insert(
            id,
            DagStoredAsset {
                dag_index,
                bounds_min,
                bounds_extent,
                material_slot,
            },
        );
        // NOTE: registration must not flip `config.dag_traverse` (spec F1-04): traversal is an
        // explicit config choice, otherwise "flag off by default" silently turns itself on.
        Some(id)
    }

    /// Registers a streamed DAG asset from `.rvg` bytes (spec F3-01 step 4): the DAG is
    /// uploaded resident, geometry pages are paged into a reserved slot region of the
    /// global buffers on GPU request. `pool_pages` sizes the slot region on first use;
    /// later assets must fit the established slot dimensions. Returns `None` when the
    /// file is invalid, capacities are exceeded, or the page would not fit a slot.
    pub fn register_dag_asset_streaming(
        &mut self,
        rvg_bytes: Vec<u8>,
        queue: &wgpu::Queue,
        pool_pages: u32,
    ) -> Option<VGAssetId> {
        let index = read_index(&rvg_bytes).ok()?;
        let page_count = index.page_count() as u32;
        let page_base: u32 = self
            .dag
            .streaming
            .iter()
            .map(|a| a.index.page_count() as u32)
            .sum();
        if page_base.checked_add(page_count)? > MAX_STREAM_PAGES {
            log::warn!("[VGSystem] streamed page capacity exceeded");
            return None;
        }
        // Slot dimensions from page headers (vertex_count, index_count).
        let (mut slot_verts, mut slot_indices) = (0u32, 0u32);
        for entry in &index.entries {
            let start = entry.offset as usize;
            let page = rvg_bytes.get(start..start + 8)?;
            slot_verts = slot_verts.max(u32::from_le_bytes(page[0..4].try_into().ok()?));
            slot_indices = slot_indices.max(u32::from_le_bytes(page[4..8].try_into().ok()?));
        }
        if self.dag.pool.is_none() {
            if pool_pages == 0 {
                return None;
            }
            let vert_reserve = (pool_pages as u64).checked_mul(u64::from(slot_verts))?;
            let idx_reserve = (pool_pages as u64).checked_mul(u64::from(slot_indices))?;
            if u64::from(self.vertex_watermark) + vert_reserve > self.config.max_vertices as u64
                || u64::from(self.index_watermark) + idx_reserve > self.config.max_indices as u64
            {
                log::warn!("[VGSystem] Not enough GPU buffer space for the streaming pool");
                return None;
            }
            self.dag.pool_vertex_base = self.vertex_watermark;
            self.dag.pool_index_base = self.index_watermark;
            self.dag.slot_verts = slot_verts;
            self.dag.slot_indices = slot_indices;
            self.vertex_watermark += vert_reserve as u32;
            self.index_watermark += idx_reserve as u32;
            self.dag.pool = Some(PagePool::new(pool_pages));
        } else if slot_verts > self.dag.slot_verts || slot_indices > self.dag.slot_indices {
            log::warn!("[VGSystem] streamed page exceeds the pool slot size");
            return None;
        }

        let cluster_base: u32 = self
            .dag
            .hierarchies
            .iter()
            .map(|d| d.clusters.len() as u32)
            .sum();
        let dag_index = self.dag.hierarchies.len();
        self.dag.hierarchies.push(index.dag.clone());
        self.dag.bases.push((0, 0));
        if self
            .dag
            .traversal
            .upload_dags(queue, &self.dag.hierarchies, &self.dag.bases)
            .is_err()
        {
            log::warn!("[VGSystem] DAG hierarchy capacity is full");
            self.dag.hierarchies.pop();
            self.dag.bases.pop();
            return None;
        }
        // Tag every cluster with its global page id so the traversal requests missing
        // pages instead of drawing them from stale slot contents (spec F3-01 step 4).
        {
            let cluster_count = index.dag.clusters.len();
            let mut records: Vec<crate::virtual_geometry::dag::DagClusterGpu> =
                Vec::with_capacity(cluster_count);
            let scene_clusters = self.dag.traversal.scene_clusters();
            for local in 0..cluster_count {
                let Some(mut record) = scene_clusters.get(cluster_base as usize + local).copied()
                else {
                    break;
                };
                record._pad[2] = page_base + index.cluster_page[local];
                records.push(record);
            }
            if records.len() == cluster_count {
                self.dag
                    .traversal
                    .write_cluster_records(queue, cluster_base, &records);
            }
        }

        let bounds = redox_math::Aabb {
            min: redox_math::Vec3::from_array(index.bounds_min),
            max: redox_math::Vec3::from_array(index.bounds_max),
        };
        let (bounds_min, bounds_extent) = bounds_vectors(&bounds);
        let mut page_levels = vec![0u32; index.page_count()];
        for (cluster_id, &page) in index.cluster_page.iter().enumerate() {
            let level = index.dag.clusters.get(cluster_id).map_or(0, |c| c.level);
            let slot = page_levels.get_mut(page as usize)?;
            *slot = (*slot).max(level);
        }
        let pages = index.page_count();
        let resident = index.resident_page_count;
        let material_slot = self.global_meshlets.len() as u32;
        self.global_meshlets.push(MeshletDescriptor {
            vertex_offset: 0,
            vertex_count: 0,
            index_offset: 0,
            index_count: 0,
            sphere_center: [0.0; 3],
            sphere_radius: 0.0,
            cone_axis: [0.0, 0.0, 1.0],
            cone_cutoff: -1.0,
            lod_error: 0.0,
            lod_level: 0,
            material_index: index.material_index,
            _pad: 0,
        });
        self.meshlets_dirty = true;
        let asset_pos = self.dag.streaming.len();
        self.dag.streaming.push(StreamingAsset {
            index,
            bytes: rvg_bytes,
            cluster_base,
            page_base,
            slots: vec![None; pages],
            streaks: vec![0; pages],
            page_levels,
            bounds,
        });
        let id = VGAssetId(self.next_asset_id);
        self.next_asset_id += 1;
        self.dag.assets.insert(
            id,
            DagStoredAsset {
                dag_index,
                bounds_min,
                bounds_extent,
                material_slot,
            },
        );
        for local in 0..resident {
            self.load_stream_page(asset_pos, local, queue);
        }
        Some(id)
    }

    /// Loads one streamed page into its pool slot and rewrites its cluster records.
    fn load_stream_page(&mut self, asset_pos: usize, local_page: u32, queue: &wgpu::Queue) {
        let global_page = self.dag.streaming[asset_pos].page_base + local_page;
        let frame = self.dag.frame_no;
        let Some(pool) = self.dag.pool.as_mut() else {
            return;
        };
        let Some((slot, evicted)) = pool.allocate_holding(global_page, frame, 2) else {
            log::warn!("[VGSystem] streaming pool cannot free a slot for page {global_page}");
            return;
        };
        if let Some(old) = evicted {
            self.dag.traversal.set_page_resident(queue, old, false);
            self.dag.pages_out += 1;
            for asset in &mut self.dag.streaming {
                if old >= asset.page_base && old < asset.page_base + asset.slots.len() as u32 {
                    asset.slots[(old - asset.page_base) as usize] = None;
                }
            }
        }
        let asset = &self.dag.streaming[asset_pos];
        let entry = asset.index.entries[local_page as usize];
        let start = entry.offset as usize;
        let Some(page_bytes) = asset.bytes.get(start..start + entry.len as usize) else {
            return;
        };
        let Ok(page) = decode_page(page_bytes, &asset.index, local_page) else {
            log::warn!("[VGSystem] streamed page {global_page} failed to decode");
            return;
        };
        let cluster_base = asset.cluster_base;
        let bounds = asset.bounds;
        let compressed = compress_vertices(&page.vertices, &bounds);
        let vertex_dest = (self.dag.pool_vertex_base + slot * self.dag.slot_verts) as u64
            * std::mem::size_of::<CompressedVertex>() as u64;
        queue.write_buffer(
            &self.vertex_buffer,
            vertex_dest,
            bytemuck::cast_slice(&compressed),
        );
        let index_dest = (self.dag.pool_index_base + slot * self.dag.slot_indices) as u64 * 4;
        queue.write_buffer(
            &self.index_buffer,
            index_dest,
            bytemuck::cast_slice(&page.indices),
        );

        let mut records: Vec<(u32, crate::virtual_geometry::dag::DagClusterGpu)> = Vec::new();
        {
            let scene_clusters = self.dag.traversal.scene_clusters();
            for pc in &page.clusters {
                let global_cluster = cluster_base + pc.cluster;
                let Some(mut record) = scene_clusters.get(global_cluster as usize).copied() else {
                    continue;
                };
                record.index_offset =
                    self.dag.pool_index_base + slot * self.dag.slot_indices + pc.index_offset;
                record._pad[1] = self.dag.pool_vertex_base + slot * self.dag.slot_verts;
                record._pad[2] = global_page;
                records.push((global_cluster, record));
            }
        }
        for (global_cluster, record) in &records {
            self.dag.traversal.write_cluster_records(
                queue,
                *global_cluster,
                std::slice::from_ref(record),
            );
        }
        self.dag.streaming[asset_pos].slots[local_page as usize] = Some(slot);
        self.dag.streaming[asset_pos].streaks[local_page as usize] = 0;
        self.dag
            .traversal
            .set_page_resident(queue, global_page, true);
        self.dag.traversal.clear_page_request(queue, global_page);
        self.dag.pages_in += 1;
    }

    /// Consumes the previous frame's GPU page requests: touches resident pages and
    /// loads planned pages into the pool (spec F3-01 step 4). Called at the top of
    /// [`Self::record_dag_traverse`]; loads land before this frame's traversal, so a
    /// requested page draws from the next frame at the latest.
    fn poll_stream_pages(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if self.dag.streaming.is_empty() {
            return;
        }
        self.sync_streaming_stats();
        self.dag.frame_no += 1;
        let frame = self.dag.frame_no;
        let Some(counts) = self.dag.traversal.poll_page_requests(device) else {
            return;
        };
        let mut candidates: Vec<LoadCandidate> = Vec::new();
        for asset in &mut self.dag.streaming {
            for local in 0..asset.slots.len() {
                let global = asset.page_base + local as u32;
                if counts.get(global as usize).copied().unwrap_or(0) > 0 {
                    asset.streaks[local] += 1;
                    if asset.slots[local].is_some() {
                        if let Some(pool) = self.dag.pool.as_mut() {
                            pool.touch(global, frame);
                        }
                    } else {
                        candidates.push(LoadCandidate {
                            page: global,
                            streak: asset.streaks[local],
                            level: asset.page_levels[local],
                            bytes: asset.index.entries[local].len as u64,
                        });
                    }
                } else {
                    asset.streaks[local] = 0;
                }
            }
        }
        if candidates.is_empty() {
            return;
        }
        let pool = self
            .dag
            .pool
            .as_ref()
            .expect("pool exists with streaming assets");
        let chosen = plan_loads(
            &candidates,
            |p| pool.is_resident(p),
            |_| false,
            |_| false,
            1 << 20,
        );
        for global in chosen {
            let Some(asset_pos) =
                self.dag.streaming.iter().position(|a| {
                    global >= a.page_base && global < a.page_base + a.slots.len() as u32
                })
            else {
                continue;
            };
            let local = global - self.dag.streaming[asset_pos].page_base;
            self.load_stream_page(asset_pos, local, queue);
        }
    }

    /// `(pages_in, pages_out)` streaming counters (spec F3-01: profiler-visible).
    pub fn streaming_stats(&self) -> (u64, u64) {
        (self.dag.pages_in, self.dag.pages_out)
    }

    fn sync_streaming_stats(&mut self) {
        self.stats.streamed_pages_in = self.dag.pages_in;
        self.stats.streamed_pages_out = self.dag.pages_out;
        self.stats.streamed_resident_pages = self.streaming_resident_pages() as u32;
    }

    /// Number of currently resident streamed pages.
    pub fn streaming_resident_pages(&self) -> usize {
        self.dag
            .streaming
            .iter()
            .flat_map(|a| a.slots.iter())
            .filter(|s| s.is_some())
            .count()
    }

    /// Spawns an instance of a DAG asset. Its slot also holds a `VGInstanceData` (without meshlets)
    /// so the vis pass finds the transform and the vertex decoding bounds by `first_instance`.
    pub fn spawn_dag_instance(
        &mut self,
        asset_id: VGAssetId,
        transform: [[f32; 4]; 4],
    ) -> Option<VGInstanceHandle> {
        let stored = *self.dag.assets.get(&asset_id)?;
        if self.instance_data.len() >= self.config.max_instances {
            log::warn!("[VGSystem] Max instances reached");
            return None;
        }
        let slot = self.find_free_instance_slot();
        let handle = VGInstanceHandle(self.next_instance_id);
        self.next_instance_id += 1;
        let inst = VGInstanceData {
            transform,
            meshlet_offset: stored.material_slot,
            meshlet_count: 0,
            flags: 0,
            _pad: 0,
            bounds_min: stored.bounds_min,
            bounds_extent: stored.bounds_extent,
        };
        if slot < self.instance_data.len() {
            self.instance_data[slot] = inst;
        } else {
            self.instance_data.push(inst);
        }
        self.instance_map.insert(handle, slot);
        self.dag.instances.insert(handle, (slot, stored.dag_index));
        self.instances_dirty = true;
        Some(handle)
    }

    /// Draw commands the DAG traversal of the last frame produced (read back one frame late).
    pub fn dag_draw_count(&self) -> u32 {
        self.dag.indirect.count
    }

    pub(super) fn has_counted_dag(&self) -> bool {
        self.dag.traversal.multi_draw_count()
    }

    /// Number of live DAG instances (the frame runs the traversal only when there are some).
    pub fn dag_instance_count(&self) -> usize {
        self.dag.instances.len()
    }

    /// Frees the DAG bookkeeping of an instance (called by `despawn_instance`).
    pub(super) fn forget_dag_instance(&mut self, handle: VGInstanceHandle) {
        self.dag.instances.remove(&handle);
    }

    /// Records the DAG traversal of this frame. The draw count is the one read back from the
    /// previous frame. `pixels_per_unit` is the projection scale at 1 m, `threshold_px` the error
    /// threshold (both the same as the CPU reference uses).
    pub fn record_dag_traverse(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view_proj: &[[f32; 4]; 4],
        camera_pos: redox_math::Vec3,
        hiz: &crate::virtual_geometry::hiz::HiZPyramid,
        pixels_per_unit: f32,
        threshold_px: f32,
    ) {
        if !self.config.dag_traverse {
            return;
        }
        self.poll_stream_pages(device, queue);
        // The vis pass reads the transform of every instance: upload them even when the host does
        // not call `prepare_frame` (scenes with DAG assets only).
        if self.instances_dirty && !self.instance_data.is_empty() {
            queue.write_buffer(
                &self.instance_buffer,
                0,
                bytemuck::cast_slice(&self.instance_data),
            );
            self.instances_dirty = false;
        }
        if let Some(count) = self.dag.traversal.poll_command_count(device) {
            self.dag.indirect.count = (count as usize).min(self.dag.indirect.capacity) as u32;
        }
        if self.dag.instances.is_empty() {
            self.dag.indirect.count = 0;
            return;
        }
        let frustum = Frustum::from_view_proj(view_proj);
        let instances = self.dag_frame_instances(&frustum);
        let cull = self.cull_params(view_proj, camera_pos, hiz, 0);
        let frame = DagFrame {
            instances: &instances,
            eye: [camera_pos.x, camera_pos.y, camera_pos.z],
            pixels_per_unit,
            threshold_px,
            cull_frustum: true,
        };
        self.dag.traversal.record(
            queue,
            device,
            encoder,
            &frame,
            &cull,
            (hiz.view(0), hiz.sampler()),
            &self.dag.indirect.buffer,
        );
    }

    /// Phase 2 of the DAG path: re-tests the Hi-Z rejects of this frame against the pyramid built
    /// after [`Self::record_dag_traverse`]. Call it at the same place as `record_gpu_cull_phase2`.
    pub fn record_dag_phase2(
        &mut self,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        view_proj: &[[f32; 4]; 4],
        camera_pos: redox_math::Vec3,
        hiz: &crate::virtual_geometry::hiz::HiZPyramid,
    ) {
        if !self.config.dag_traverse || self.dag.instances.is_empty() {
            return;
        }
        let cull = self.cull_params(view_proj, camera_pos, hiz, 1);
        self.dag.traversal.record_retest(
            queue,
            device,
            encoder,
            &cull,
            (hiz.view(0), hiz.sampler()),
            &self.dag.indirect.buffer,
        );
    }

    /// Issues the DAG draws with the vis pass state, as [`Self::draw_vis_indirect`] does for flat draws.
    pub fn draw_dag_vis_indirect<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        vis: &'a crate::pass::vg_resolve::VgVisPass,
        frame_bg: &'a wgpu::BindGroup,
    ) {
        if !self.config.dag_traverse || self.dag.instances.is_empty() {
            return;
        }
        let counted = if self.dag.traversal.multi_draw_count() {
            Some((
                self.dag.traversal.counters_buffer(),
                (COUNTER_CMD * 4) as u64,
            ))
        } else {
            None
        };
        if counted.is_none() && self.dag.indirect.count == 0 {
            return;
        }
        crate::pass::vg_resolve::bind_vis_draw_state(
            pass,
            vis,
            frame_bg,
            &self.instances_bind_group,
            &self.vertex_buffer,
            &self.index_buffer,
        );
        self.dag.indirect.issue_draws_counted(pass, counted);
    }

    /// One entry per slot of `instance_data`: live DAG instances that meet the frustum, the rest
    /// skipped (`dag` out of range), so that the traversal's `first_instance` is the slot.
    fn dag_frame_instances(&self, frustum: &Frustum) -> Vec<DagInstance> {
        let mut out = vec![
            DagInstance {
                dag: usize::MAX,
                transform: IDENTITY,
            };
            self.instance_data.len()
        ];
        for (&handle, &(slot, dag)) in &self.dag.instances {
            if self.instance_map.get(&handle) != Some(&slot) {
                continue;
            }
            let transform = self.instance_data[slot].transform;
            if let Some(bound) = self.dag.traversal.dag_bound(dag)
                && !sphere_in_frustum(frustum, transform, bound)
            {
                continue;
            }
            out[slot] = DagInstance { dag, transform };
        }
        out
    }
}

impl VGSystem {
    /// Poll deferred GPU-cull readback (uses last frame's count for draws).
    pub fn poll_gpu_cull_count(&mut self, device: &wgpu::Device) {
        self.gpu_cull.poll_readback(device, &mut self.indirect);
    }

    /// Record GPU cull into the main frame encoder (no CPU stall).
    pub fn record_gpu_cull(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view_proj: &[[f32; 4]; 4],
        camera_pos: redox_math::Vec3,
        hiz: &crate::virtual_geometry::hiz::HiZPyramid,
    ) {
        self.upload_meshlets_if_dirty(queue);
        let params = self.cull_params(view_proj, camera_pos, hiz, 0);
        let inst_count = self.instance_data.len() as u32;
        self.gpu_cull.record_dispatch(
            device,
            encoder,
            queue,
            &params,
            &self.instance_buffer,
            &self.meshlet_gpu_buffer,
            &self.indirect,
            inst_count,
            hiz.view(0),
            hiz.sampler(),
            true,
        );
    }

    /// Phase 2 late cull: re-test Hi-Z rejects against the current-frame pyramid.
    pub fn record_gpu_cull_phase2(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view_proj: &[[f32; 4]; 4],
        camera_pos: redox_math::Vec3,
        hiz: &crate::virtual_geometry::hiz::HiZPyramid,
    ) {
        if !self.config.gpu_cull || self.active_instance_count() == 0 {
            return;
        }
        let params = self.cull_params(view_proj, camera_pos, hiz, 1);
        let inst_count = self.instance_data.len() as u32;
        self.gpu_cull.record_dispatch(
            device,
            encoder,
            queue,
            &params,
            &self.instance_buffer,
            &self.meshlet_gpu_buffer,
            &self.indirect,
            inst_count,
            hiz.view(0),
            hiz.sampler(),
            false,
        );
    }

    fn cull_params(
        &self,
        view_proj: &[[f32; 4]; 4],
        camera_pos: redox_math::Vec3,
        hiz: &crate::virtual_geometry::hiz::HiZPyramid,
        cull_mode: u32,
    ) -> CullParamsUniform {
        let frustum = Frustum::from_view_proj(view_proj);
        CullParamsUniform {
            planes: frustum.planes,
            camera_pos: [camera_pos.x, camera_pos.y, camera_pos.z, 1.0],
            view_proj: *view_proj,
            hiz_size: [hiz.width as f32, hiz.height as f32],
            hiz_mip_count: hiz.mip_count,
            hiz_enabled: u32::from(hiz.is_ready()),
            cull_mode,
            reject_capacity: self.gpu_cull.reject_capacity(),
            _pad: [0; 2],
        }
    }

    /// Schedule async count readback on the main encoder.
    pub fn schedule_gpu_cull_readback(&mut self, encoder: &mut wgpu::CommandEncoder) {
        self.gpu_cull.schedule_readback(encoder);
    }

    /// Begin async map after submit.
    pub fn kick_gpu_cull_readback(&mut self) {
        self.gpu_cull.kick_readback();
    }

    /// Run GPU cull (requires `VGConfig::gpu_cull` and a pre-built encoder).
    #[allow(dead_code)]
    pub fn run_gpu_cull(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: wgpu::CommandEncoder,
        view_proj: &[[f32; 4]; 4],
        camera_pos: redox_math::Vec3,
        hiz: &crate::virtual_geometry::hiz::HiZPyramid,
    ) -> u32 {
        self.upload_meshlets_if_dirty(queue);
        let params = self.cull_params(view_proj, camera_pos, hiz, 0);
        let inst_count = self.instance_data.len() as u32;
        let mut enc = encoder;
        self.gpu_cull.record_dispatch(
            device,
            &mut enc,
            queue,
            &params,
            &self.instance_buffer,
            &self.meshlet_gpu_buffer,
            &self.indirect,
            inst_count,
            hiz.view(0),
            hiz.sampler(),
            true,
        );
        let count = self
            .gpu_cull
            .read_command_count(device, queue, enc, &mut self.indirect);
        self.stats.visible_meshlets = count;
        count
    }
}
