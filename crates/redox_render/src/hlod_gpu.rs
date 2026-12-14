//! GPU side of HLOD: uploads a cell proxy as a regular mesh and material, and
//! builds the render object that draws it. CPU logic lives in [`crate::hlod`].

use redox_math::{Aabb, Mat4, Vec3};

use crate::hlod::HlodProxy;
use crate::material::Material;
use crate::mesh::{Mesh, Vertex};
use crate::renderer::Renderer;
use crate::shadow::ShadowClass;
use crate::systems::RenderObject;

/// Mesh and material slots of an uploaded proxy.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProxyGpu {
    /// Mesh slot (the `mesh_index` of the render object).
    pub mesh_slot: usize,
    /// Material slot (the `material_index` of the render object).
    pub material_slot: usize,
    /// World-space bounds of the proxy, for culling.
    pub bounds: Aabb,
}

/// A tangent perpendicular to `normal`, for vertices that have no UV-based tangent.
fn perpendicular(normal: [f32; 3]) -> [f32; 3] {
    let n = Vec3::from_array(normal);
    let axis = if n.x.abs() < 0.9 { Vec3::X } else { Vec3::Y };
    n.cross(axis).normalize_or_zero().to_array()
}

/// The proxy as a CPU mesh (world space, UVs zero).
pub fn proxy_mesh(proxy: &HlodProxy) -> Mesh {
    let vertices = proxy
        .vertices
        .iter()
        .zip(&proxy.normals)
        .map(|(position, normal)| Vertex {
            position: *position,
            normal: *normal,
            uv: [0.0; 2],
            uv2: [0.0, 0.0],
            tangent: perpendicular(*normal),
        })
        .collect();
    Mesh::new(vertices, proxy.indices.clone())
}

/// Uploads a proxy mesh with its per-vertex colours (spec F3-02): the colours ride the
/// compressed vertex stream and tint the base colour in the forward shader, so the proxy
/// keeps the detailed mesh's colour distribution instead of one flat mean. The material
/// itself is white; [`HlodProxy::mean_colour`] remains for callers that want the average.
pub fn upload_proxy(renderer: &mut Renderer, proxy: &HlodProxy) -> ProxyGpu {
    let mesh = proxy_mesh(proxy);
    let bounds = mesh.aabb;
    let colors: Vec<[f32; 4]> = proxy
        .colors
        .iter()
        .map(|c| [c[0], c[1], c[2], 1.0])
        .collect();
    let mesh_slot = renderer.upload_mesh_with_colors(&mesh, &colors);
    let material_slot = renderer.add_material(Material::solid(Vec3::ONE));
    ProxyGpu {
        mesh_slot,
        material_slot,
        bounds,
    }
}

/// Render object that draws an uploaded proxy with the given opacity (the
/// renderer dithers on `color[3]`, see `pbr.wgsl`). `id` must be unique among
/// the shadow casters of the frame.
pub fn proxy_render_object(gpu: &ProxyGpu, id: u32, opacity: f32) -> RenderObject {
    RenderObject {
        id,
        shadow_class: ShadowClass::Auto,
        deforms: false,
        pose_version: 0,
        model_matrix: Mat4::IDENTITY,
        color: [1.0, 1.0, 1.0, opacity],
        mesh_index: gpu.mesh_slot,
        material_index: gpu.material_slot,
        bounds: gpu.bounds,
    }
}

/// A cell's bounding sphere for the GPU screen-size measurement (spec F3-02).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HlodCellSphere {
    /// World-space centre.
    pub center: [f32; 3],
    /// Bounding radius in metres.
    pub radius: f32,
}

/// Distance at which a sphere of `radius_m` projects to `diameter_px` pixels:
/// the inverse of the chooser shader's `r * proj11 * screen_h / depth`.
/// `diameter_px <= 0` (behind the camera or degenerate) reads as infinitely far.
pub fn distance_from_screen_diameter(
    radius_m: f32,
    diameter_px: f32,
    proj11: f32,
    screen_h: f32,
) -> f32 {
    if diameter_px <= 0.0 || radius_m <= 0.0 {
        return f32::INFINITY;
    }
    radius_m * proj11 * screen_h / diameter_px
}

/// GPU measurement of HLOD cell screen sizes (spec F3-02): one compute dispatch
/// projects every cell's bounding sphere; sizes are read back on CPU and turned
/// into distances with [`distance_from_screen_diameter`] for `step_cell_lod`.
pub struct HlodChooser {
    pipeline: wgpu::ComputePipeline,
    bind_group: wgpu::BindGroup,
    uniform: wgpu::Buffer,
    cells: wgpu::Buffer,
    sizes: wgpu::Buffer,
    staging: wgpu::Buffer,
    capacity: usize,
    count: usize,
    pending: bool,
    map_ready: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl HlodChooser {
    /// Chooser for up to `capacity` cells.
    pub fn new(device: &wgpu::Device, capacity: usize) -> Self {
        let capacity = capacity.max(1);
        let module = crate::shader::create_shader_module(
            device,
            "hlod_choose",
            crate::shader::HLOD_CHOOSE_WGSL,
        );
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("hlod_choose_pipeline"),
            layout: None,
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("hlod_choose_uniform"),
            size: 80,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let cells = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("hlod_choose_cells"),
            size: (capacity * 16) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sizes = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("hlod_choose_sizes"),
            size: (capacity * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("hlod_choose_staging"),
            size: (capacity * 4) as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("hlod_choose_bg"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: cells.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: sizes.as_entire_binding(),
                },
            ],
        });
        Self {
            pipeline,
            bind_group,
            uniform,
            cells,
            sizes,
            staging,
            capacity,
            count: 0,
            pending: false,
            map_ready: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    /// Records and submits the measurement for `cells` (at most the capacity;
    /// extras are dropped). Call [`Self::poll_sizes`] for the result.
    pub fn dispatch(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        view_proj: &Mat4,
        proj11: f32,
        screen_h: f32,
        cells: &[HlodCellSphere],
    ) {
        let count = cells.len().min(self.capacity);
        self.count = count;
        if count == 0 {
            self.pending = false;
            return;
        }
        let mut cell_bytes = Vec::with_capacity(count * 16);
        for cell in &cells[..count] {
            cell_bytes.extend_from_slice(&cell.center[0].to_le_bytes());
            cell_bytes.extend_from_slice(&cell.center[1].to_le_bytes());
            cell_bytes.extend_from_slice(&cell.center[2].to_le_bytes());
            cell_bytes.extend_from_slice(&cell.radius.to_le_bytes());
        }
        queue.write_buffer(&self.cells, 0, &cell_bytes);
        let mut uniform_bytes = Vec::with_capacity(80);
        for c in view_proj.to_cols_array() {
            uniform_bytes.extend_from_slice(&c.to_le_bytes());
        }
        for v in [proj11, screen_h, count as f32, 0.0] {
            uniform_bytes.extend_from_slice(&v.to_le_bytes());
        }
        queue.write_buffer(&self.uniform, 0, &uniform_bytes);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("hlod_choose_encoder"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("hlod_choose_pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.dispatch_workgroups(count.div_ceil(64) as u32, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&self.sizes, 0, &self.staging, 0, (count * 4) as u64);
        queue.submit(Some(encoder.finish()));
        let ready = std::sync::Arc::clone(&self.map_ready);
        self.staging
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |_| {
                ready.store(true, std::sync::atomic::Ordering::Release);
            });
        self.pending = true;
    }

    /// Measured screen diameters (px) from the last [`Self::dispatch`], or `None`
    /// while the readback is in flight or nothing was dispatched.
    pub fn poll_sizes(&mut self, device: &wgpu::Device) -> Option<Vec<f32>> {
        if !self.pending {
            return None;
        }
        if !self.map_ready.load(std::sync::atomic::Ordering::Acquire) {
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
        }
        if !self.map_ready.load(std::sync::atomic::Ordering::Acquire) {
            return None;
        }
        let slice = self.staging.slice(..);
        let mapped = slice.get_mapped_range().expect("mapped after ready");
        let sizes: Vec<f32> = mapped
            .chunks_exact(4)
            .take(self.count)
            .map(|b| f32::from_le_bytes(b.try_into().expect("4 bytes")))
            .collect();
        drop(mapped);
        self.staging.unmap();
        self.map_ready
            .store(false, std::sync::atomic::Ordering::Release);
        self.pending = false;
        Some(sizes)
    }

    /// Capacity in cells.
    pub fn capacity(&self) -> usize {
        self.capacity
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mean_colour_is_the_average_of_the_vertex_colours() {
        let proxy = HlodProxy {
            vertices: Vec::new(),
            normals: Vec::new(),
            colors: vec![[1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
            indices: Vec::new(),
            source_triangles: 0,
        };
        let mean = Vec3::from_array(proxy.mean_colour());
        assert!(mean.abs_diff_eq(Vec3::new(0.5, 0.0, 0.5), 1e-6));
    }

    #[test]
    fn a_tangent_is_perpendicular_to_its_normal() {
        for normal in [[0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.3, 0.4, 0.866]] {
            let t = Vec3::from_array(perpendicular(normal));
            assert!(t.dot(Vec3::from_array(normal)).abs() < 1e-5);
            assert!((t.length() - 1.0).abs() < 1e-5);
        }
    }

    #[test]
    fn screen_diameter_inverts_to_distance() {
        // r=10 m, proj11=2 (fov 90°), h=1000 px: diameter 200 px means 100 m away.
        let d = distance_from_screen_diameter(10.0, 200.0, 2.0, 1000.0);
        assert!((d - 100.0).abs() < 1e-3, "distance {d}");
        assert!(distance_from_screen_diameter(10.0, 0.0, 2.0, 1000.0).is_infinite());
        assert!(distance_from_screen_diameter(0.0, 200.0, 2.0, 1000.0).is_infinite());
    }
}
