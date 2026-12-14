//! GPU frustum culling of forward instances (spec F2-04): a compute shader
//! tests each object's bounding sphere against the camera frustum and writes
//! an atomic visible count. With draws enabled it also histograms per group,
//! scans group offsets and fills indirect draw args, then scatters visible
//! instances (model + previous model) into compact buffers the CPU submits
//! with one `draw_indexed_indirect` per (mesh, material) group.
//! Until draws are enabled this is verification-only (count readback).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use bytemuck::{Pod, Zeroable};
use redox_math::Mat4;

use crate::shader::{FORWARD_CULL_WGSL, create_shader_module};
use crate::systems::RenderObject;

/// Per-instance cull descriptor uploaded from the CPU each frame.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct DescGpu {
    center_radius: [f32; 4],
    group: u32,
    _pad: [u32; 3],
}

/// Group table entry: which mesh/material slot a group draws.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct GroupEntryGpu {
    mesh_slot: u32,
    material_slot: u32,
    _pad: [u32; 2],
}

/// Mesh table entry: index count of a mesh slot.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct MeshEntryGpu {
    index_count: u32,
    _pad: [u32; 3],
}

/// Cull uniform: six frustum planes (xyz = normal, w = distance), instance
/// count, group count and dispatch mode (0 count, 1 histogram, 2 scan, 3 scatter).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct CullParamsGpu {
    planes: [[f32; 4]; 6],
    count: u32,
    group_count: u32,
    mode: u32,
    _pad: u32,
}

/// Max entries of the mesh table (index counts by registry mesh slot).
const MAX_MESH_SLOTS: usize = 16_384;
/// Bytes of one `DrawIndirectArgs` (wgpu `draw_indexed_indirect` record).
const INDIRECT_BYTES: u64 = 20;

/// GPU cull state: pipeline, descriptor/params/counter buffers, the grouping
/// tables and compact model buffers, plus the count readback.
pub struct ForwardCull {
    pipeline: wgpu::ComputePipeline,
    /// Bind groups per mode (0 = count/histogram share params[0], 1 = scan
    /// params[1], 2 = scatter params[2]); only binding 0 differs.
    bind_groups: [wgpu::BindGroup; 3],
    params_buffers: [wgpu::Buffer; 3],
    desc_buffer: wgpu::Buffer,
    counter_buffer: wgpu::Buffer,
    group_counts: wgpu::Buffer,
    group_offsets: wgpu::Buffer,
    group_cursors: wgpu::Buffer,
    compact_models: wgpu::Buffer,
    compact_prev: wgpu::Buffer,
    group_table: wgpu::Buffer,
    mesh_table: wgpu::Buffer,
    indirect_buffer: wgpu::Buffer,
    staging_buffer: wgpu::Buffer,
    compact_bind_group: wgpu::BindGroup,
    scratch: Vec<DescGpu>,
    group_scratch: Vec<GroupEntryGpu>,
    /// (mesh_slot, material_slot) per group, in draw order (from the last fill).
    groups: Vec<(usize, usize)>,
    group_count: u32,
    readback_pending: bool,
    map_requested: bool,
    map_ready: Arc<AtomicBool>,
    visible_count: Option<u32>,
}

fn storage(_size: u64, _label: &str) -> wgpu::BufferUsages {
    wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST
}

impl ForwardCull {
    /// Creates the cull pipeline and buffers sized for `capacity` instances.
    /// `model_bgl` is the shared-layout model bind-group layout used for the
    /// compact bind group (compact models, compact prev models, velocity uniform).
    pub fn new(
        device: &wgpu::Device,
        capacity: usize,
        model_buffer: &wgpu::Buffer,
        prev_model_buffer: &wgpu::Buffer,
        velocity_buffer: &wgpu::Buffer,
        model_bgl: &wgpu::BindGroupLayout,
    ) -> Self {
        let capacity = capacity.max(1);
        let make_buffer = |label: &str, size: u64, usage: wgpu::BufferUsages| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let desc_buffer = make_buffer(
            "forward_cull_descs",
            (capacity * std::mem::size_of::<DescGpu>()) as u64,
            storage(0, "descs"),
        );
        let params_buffers: [wgpu::Buffer; 3] = [
            make_buffer(
                "forward_cull_params0",
                128.max(std::mem::size_of::<CullParamsGpu>() as u64),
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            ),
            make_buffer(
                "forward_cull_params1",
                128.max(std::mem::size_of::<CullParamsGpu>() as u64),
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            ),
            make_buffer(
                "forward_cull_params2",
                128.max(std::mem::size_of::<CullParamsGpu>() as u64),
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            ),
        ];
        let counter_buffer = make_buffer(
            "forward_cull_counter",
            4,
            wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
        );
        let group_counts = make_buffer(
            "forward_cull_group_counts",
            (capacity * 4) as u64,
            storage((capacity * 4) as u64, "counts"),
        );
        let group_offsets = make_buffer(
            "forward_cull_group_offsets",
            (capacity * 4) as u64,
            storage((capacity * 4) as u64, "offsets"),
        );
        let group_cursors = make_buffer(
            "forward_cull_group_cursors",
            (capacity * 4) as u64,
            storage((capacity * 4) as u64, "cursors"),
        );
        let compact_models = make_buffer(
            "forward_cull_compact_models",
            (capacity * std::mem::size_of::<crate::pass::shared_layouts::ModelUniform>()) as u64,
            storage(0, "compact"),
        );
        let compact_prev = make_buffer(
            "forward_cull_compact_prev",
            (capacity * 64) as u64,
            storage(0, "compact_prev"),
        );
        let group_table = make_buffer(
            "forward_cull_group_table",
            (capacity * std::mem::size_of::<GroupEntryGpu>()) as u64,
            storage(0, "groups"),
        );
        let mesh_table = make_buffer(
            "forward_cull_mesh_table",
            (MAX_MESH_SLOTS * std::mem::size_of::<MeshEntryGpu>()) as u64,
            storage(0, "meshes"),
        );
        let indirect_buffer = make_buffer(
            "forward_cull_indirect",
            capacity as u64 * INDIRECT_BYTES,
            wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::INDIRECT
                | wgpu::BufferUsages::COPY_DST,
        );
        let staging_buffer = make_buffer(
            "forward_cull_staging",
            4,
            wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        );
        let shader = create_shader_module(device, "forward_cull_shader", FORWARD_CULL_WGSL);
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            cache: crate::pipeline_cache::get(),
            label: Some("forward_cull_pipeline"),
            layout: None,
            module: &shader,
            entry_point: Some("cs_main"),
            compilation_options: Default::default(),
        });
        let bgl = pipeline.get_bind_group_layout(0);
        let make_bg = |params: &wgpu::Buffer| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("forward_cull_bg"),
                layout: &bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: params.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: desc_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: counter_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: group_counts.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: group_offsets.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: group_cursors.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: model_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 7,
                        resource: prev_model_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 8,
                        resource: compact_models.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 9,
                        resource: compact_prev.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 10,
                        resource: group_table.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 11,
                        resource: mesh_table.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 12,
                        resource: indirect_buffer.as_entire_binding(),
                    },
                ],
            })
        };
        let bind_groups = [
            make_bg(&params_buffers[0]),
            make_bg(&params_buffers[1]),
            make_bg(&params_buffers[2]),
        ];
        let compact_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("forward_cull_compact_bg"),
            layout: model_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: compact_models.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: compact_prev.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: velocity_buffer.as_entire_binding(),
                },
            ],
        });
        Self {
            pipeline,
            bind_groups,
            params_buffers,
            desc_buffer,
            counter_buffer,
            group_counts,
            group_offsets,
            group_cursors,
            compact_models,
            compact_prev,
            group_table,
            mesh_table,
            indirect_buffer,
            staging_buffer,
            compact_bind_group,
            scratch: Vec::new(),
            group_scratch: Vec::new(),
            groups: Vec::new(),
            group_count: 0,
            readback_pending: false,
            map_requested: false,
            map_ready: Arc::new(AtomicBool::new(false)),
            visible_count: None,
        }
    }

    /// Visible-instance count measured for the last completed readback, if any.
    pub fn visible_count(&self) -> Option<u32> {
        self.visible_count
    }

    /// (mesh_slot, material_slot) per group in draw order, from the last fill.
    pub fn groups(&self) -> &[(usize, usize)] {
        &self.groups
    }

    /// The compact-model bind group (group 3 replacement for indirect draws).
    pub fn compact_bind_group(&self) -> &wgpu::BindGroup {
        &self.compact_bind_group
    }

    /// Indirect draw args buffer (one 20-byte record per group).
    pub fn indirect_buffer(&self) -> &wgpu::Buffer {
        &self.indirect_buffer
    }

    /// Total GPU bytes held by this cull (for the memory budget report).
    pub fn gpu_bytes(&self) -> u64 {
        [
            &self.desc_buffer,
            &self.counter_buffer,
            &self.group_counts,
            &self.group_offsets,
            &self.group_cursors,
            &self.compact_models,
            &self.compact_prev,
            &self.group_table,
            &self.mesh_table,
            &self.indirect_buffer,
            &self.staging_buffer,
        ]
        .iter()
        .map(|b| b.size())
        .sum::<u64>()
            + self.params_buffers.iter().map(|b| b.size()).sum::<u64>()
    }

    /// Uploads per-instance spheres (world AABB of each object), run groups
    /// (consecutive objects sharing mesh+material, in draw order), the group
    /// table and the mesh index-count table (by registry mesh slot).
    pub fn fill(&mut self, queue: &wgpu::Queue, objects: &[RenderObject], index_counts: &[u32]) {
        self.scratch.clear();
        self.scratch.reserve(objects.len());
        self.groups.clear();
        let mut prev_key: Option<(usize, usize)> = None;
        for obj in objects {
            let key = (obj.mesh_index, obj.material_index);
            if prev_key != Some(key) {
                self.groups.push(key);
            }
            prev_key = Some(key);
            let group = (self.groups.len() - 1) as u32;
            let center = (obj.bounds.min + obj.bounds.max) * 0.5;
            let radius = ((obj.bounds.max - obj.bounds.min) * 0.5).length();
            self.scratch.push(DescGpu {
                center_radius: [center.x, center.y, center.z, radius],
                group,
                _pad: [0; 3],
            });
        }
        self.group_count = self.groups.len() as u32;
        queue.write_buffer(&self.desc_buffer, 0, bytemuck::cast_slice(&self.scratch));
        self.group_scratch.clear();
        self.group_scratch
            .extend(
                self.groups
                    .iter()
                    .map(|&(mesh_slot, material_slot)| GroupEntryGpu {
                        mesh_slot: mesh_slot as u32,
                        material_slot: material_slot as u32,
                        _pad: [0; 2],
                    }),
            );
        queue.write_buffer(
            &self.group_table,
            0,
            bytemuck::cast_slice(&self.group_scratch),
        );
        let mesh_entries: Vec<MeshEntryGpu> = index_counts
            .iter()
            .map(|&index_count| MeshEntryGpu {
                index_count,
                _pad: [0; 3],
            })
            .collect();
        queue.write_buffer(&self.mesh_table, 0, bytemuck::cast_slice(&mesh_entries));
    }

    /// Runs the cull for `count` instances: count-only mode, or with `draws`
    /// the histogram/scan/scatter sequence for indirect submission. Schedules
    /// the total-count readback for the next call.
    pub fn record(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        view_proj: &Mat4,
        count: u32,
        draws: bool,
    ) {
        self.poll_readback(device);
        let planes = frustum_planes(view_proj);
        let write_params = |slot: usize, mode: u32| {
            let params = CullParamsGpu {
                planes,
                count,
                group_count: self.group_count,
                mode,
                _pad: 0,
            };
            queue.write_buffer(&self.params_buffers[slot], 0, bytemuck::bytes_of(&params));
        };
        encoder.clear_buffer(&self.counter_buffer, 0, Some(4));
        let groups = (count.div_ceil(64)).max(1);
        if draws {
            encoder.clear_buffer(&self.group_counts, 0, None);
            encoder.clear_buffer(&self.group_cursors, 0, None);
            write_params(0, 1);
            write_params(1, 2);
            write_params(2, 3);
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("forward_cull_histogram"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &self.bind_groups[0], &[]);
                pass.dispatch_workgroups(groups, 1, 1);
            }
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("forward_cull_scan"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &self.bind_groups[1], &[]);
                pass.dispatch_workgroups(1, 1, 1);
            }
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("forward_cull_scatter"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &self.bind_groups[2], &[]);
                pass.dispatch_workgroups(groups, 1, 1);
            }
        } else {
            write_params(0, 0);
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("forward_cull"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_groups[0], &[]);
            pass.dispatch_workgroups(groups, 1, 1);
        }
        if !self.map_requested {
            encoder.copy_buffer_to_buffer(&self.counter_buffer, 0, &self.staging_buffer, 0, 4);
            self.readback_pending = true;
        }
    }

    fn poll_readback(&mut self, device: &wgpu::Device) {
        if self.map_requested {
            self.finish_mapped_read(device);
            return;
        }
        if !self.readback_pending {
            return;
        }
        self.map_requested = true;
        self.map_ready.store(false, Ordering::Release);
        let ready = Arc::clone(&self.map_ready);
        self.staging_buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |_| {
                ready.store(true, Ordering::Release);
            });
        self.finish_mapped_read(device);
    }

    fn finish_mapped_read(&mut self, device: &wgpu::Device) {
        if !self.map_ready.load(Ordering::Acquire) {
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
        }
        if !self.map_ready.load(Ordering::Acquire) {
            return;
        }
        let slice = self.staging_buffer.slice(..);
        let mapped = slice
            .get_mapped_range()
            .expect("buffer was mapped before reading");
        let count = u32::from_le_bytes(mapped[0..4].try_into().expect("slice is exactly 4 bytes"));
        drop(mapped);
        self.staging_buffer.unmap();
        self.visible_count = Some(count);
        self.readback_pending = false;
        self.map_requested = false;
        self.map_ready.store(false, Ordering::Release);
    }
}

/// Gribb–Hartmann frustum planes of a view-projection matrix (wgpu clip space,
/// z in [0, w]), normalized so `dot(n, p) + d >= 0` is inside.
fn frustum_planes(m: &Mat4) -> [[f32; 4]; 6] {
    let c = m.to_cols_array_2d();
    let row = |i: usize| [c[0][i], c[1][i], c[2][i], c[3][i]];
    let (r0, r1, r2, r3) = (row(0), row(1), row(2), row(3));
    let add = |a: [f32; 4], b: [f32; 4]| [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]];
    let sub = |a: [f32; 4], b: [f32; 4]| [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]];
    let mut planes = [
        add(r3, r0),
        sub(r3, r0),
        add(r3, r1),
        sub(r3, r1),
        r2,
        sub(r3, r2),
    ];
    for plane in &mut planes {
        let len = (plane[0] * plane[0] + plane[1] * plane[1] + plane[2] * plane[2]).sqrt();
        if len > 1e-12 {
            plane[0] /= len;
            plane[1] /= len;
            plane[2] /= len;
            plane[3] /= len;
        }
    }
    planes
}

#[cfg(test)]
mod tests {
    use super::frustum_planes;
    use redox_math::{Mat4, Vec3};

    #[test]
    fn planes_classify_inside_and_behind() {
        let proj = Mat4::perspective_rh(0.9, 1.0, 0.1, 100.0);
        let planes = frustum_planes(&proj);
        let inside = |p: Vec3| {
            planes
                .iter()
                .all(|pl| pl[0] * p.x + pl[1] * p.y + pl[2] * p.z + pl[3] >= 0.0)
        };
        assert!(inside(Vec3::new(0.0, 0.0, -5.0)));
        assert!(!inside(Vec3::new(0.0, 0.0, 5.0)), "behind the camera");
        assert!(!inside(Vec3::new(-50.0, 0.0, -5.0)), "far left");
    }
}
