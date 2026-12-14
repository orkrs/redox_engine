//! Vertex quantization: 48-byte [`super::Vertex`] → 20-byte [`CompressedVertex`].

use half::f16;
use redox_math::{Aabb, Vec3};

use super::Vertex;

/// GPU vertex layout: snorm16×4 pos (8) + snorm8×2 normal oct (2) +
/// snorm8×2 tangent oct (2) + f16×2 uv (4) + unorm8×4 colour (4) = 20 bytes.
/// The colour is white unless the mesh was compressed with per-vertex colours
/// (spec F3-02, HLOD proxies); the forward shader multiplies it into the base colour.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct CompressedVertex {
    /// Quantized local position (xyz) + tangent handedness sign in w (±1 as snorm16).
    pub position: [i16; 4],
    /// Octahedral-encoded normal.
    pub normal_oct: [i8; 2],
    /// Octahedral-encoded tangent direction.
    pub tangent_oct: [i8; 2],
    /// Half-precision UV (stored as raw f16 bits).
    pub uv: [u16; 2],
    /// Per-vertex colour (unorm8 RGBA); white by default.
    pub color: [u8; 4],
}

impl CompressedVertex {
    /// Vertex buffer layout of the compressed vertex format.
    pub fn buffer_layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Snorm16x4,
                },
                wgpu::VertexAttribute {
                    offset: 8,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Snorm8x2,
                },
                wgpu::VertexAttribute {
                    offset: 10,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Snorm8x2,
                },
                wgpu::VertexAttribute {
                    offset: 12,
                    shader_location: 3,
                    format: wgpu::VertexFormat::Float16x2,
                },
                wgpu::VertexAttribute {
                    offset: 16,
                    shader_location: 4,
                    format: wgpu::VertexFormat::Unorm8x4,
                },
            ],
        }
    }
}

/// Position-only layout for depth-only passes (reads snorm16×4 at location 0).
pub fn compressed_position_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<CompressedVertex>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[wgpu::VertexAttribute {
            offset: 0,
            shader_location: 0,
            format: wgpu::VertexFormat::Snorm16x4,
        }],
    }
}

/// Position and UV layout for alpha-tested depth passes: position at location 0, UV at 1.
pub fn compressed_position_uv_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<CompressedVertex>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[
            wgpu::VertexAttribute {
                offset: 0,
                shader_location: 0,
                format: wgpu::VertexFormat::Snorm16x4,
            },
            wgpu::VertexAttribute {
                offset: 12,
                shader_location: 1,
                format: wgpu::VertexFormat::Float16x2,
            },
        ],
    }
}

/// Returns `(min, extent)` vectors for shader dequantization.
pub fn bounds_vectors(aabb: &Aabb) -> ([f32; 4], [f32; 4]) {
    let min = aabb.min;
    let max = aabb.max;
    let ext = max - min;
    let ext = Vec3::new(ext.x.max(1e-6), ext.y.max(1e-6), ext.z.max(1e-6));
    ([min.x, min.y, min.z, 0.0], [ext.x, ext.y, ext.z, 0.0])
}

/// Quantize vertices relative to `aabb` into 20-byte records (white vertex colour).
pub fn compress_vertices(vertices: &[Vertex], aabb: &Aabb) -> Vec<CompressedVertex> {
    compress_vertices_inner(vertices, aabb, None)
}

/// Like [`compress_vertices`], but takes the per-vertex colour (RGBA, linear 0..1)
/// from `colors` (one entry per vertex; missing entries are white). Spec F3-02.
pub fn compress_vertices_with_colors(
    vertices: &[Vertex],
    aabb: &Aabb,
    colors: &[[f32; 4]],
) -> Vec<CompressedVertex> {
    compress_vertices_inner(vertices, aabb, Some(colors))
}

fn compress_vertices_inner(
    vertices: &[Vertex],
    aabb: &Aabb,
    colors: Option<&[[f32; 4]]>,
) -> Vec<CompressedVertex> {
    let (min_arr, ext_arr) = bounds_vectors(aabb);
    let min = Vec3::from_array([min_arr[0], min_arr[1], min_arr[2]]);
    let ext = Vec3::from_array([ext_arr[0], ext_arr[1], ext_arr[2]]);

    vertices
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let color = colors
                .and_then(|c| c.get(i))
                .map(|c| c.map(|x| (x.clamp(0.0, 1.0) * 255.0).round() as u8))
                .unwrap_or([255, 255, 255, 255]);
            compress_one(v, min, ext, color)
        })
        .collect()
}

fn compress_one(v: &Vertex, min: Vec3, ext: Vec3, color: [u8; 4]) -> CompressedVertex {
    let p = Vec3::new(v.position[0], v.position[1], v.position[2]);
    let n = Vec3::new(v.normal[0], v.normal[1], v.normal[2]).normalize_or_zero();
    let t = Vec3::new(v.tangent[0], v.tangent[1], v.tangent[2]).normalize_or_zero();
    let sign = if n.cross(t).dot(Vec3::new(0.0, 1.0, 0.0)) >= 0.0 {
        1.0_f32
    } else {
        -1.0_f32
    };

    let t_norm = (p - min) / ext;
    let snorm = |x: f32| -> i16 { (x.clamp(-1.0, 1.0) * 32767.0).round() as i16 };

    CompressedVertex {
        position: [
            snorm(t_norm.x * 2.0 - 1.0),
            snorm(t_norm.y * 2.0 - 1.0),
            snorm(t_norm.z * 2.0 - 1.0),
            snorm(sign),
        ],
        normal_oct: oct_encode_snorm8(n),
        tangent_oct: oct_encode_snorm8(t),
        uv: [
            f16::from_f32(v.uv[0]).to_bits(),
            f16::from_f32(v.uv[1]).to_bits(),
        ],
        color,
    }
}

fn oct_encode_snorm8(n: Vec3) -> [i8; 2] {
    let o = oct_encode_f32(n);
    [
        (o[0].clamp(-1.0, 1.0) * 127.0).round() as i8,
        (o[1].clamp(-1.0, 1.0) * 127.0).round() as i8,
    ]
}

fn oct_encode_f32(n: Vec3) -> [f32; 2] {
    let inv = (n.x.abs() + n.y.abs() + n.z.abs()).max(1e-6);
    let mut v = n / inv;
    if v.y < 0.0 {
        let ox = v.x;
        v.x = (1.0 - v.z.abs()) * if ox >= 0.0 { 1.0 } else { -1.0 };
        v.z = (1.0 - ox.abs()) * if v.z >= 0.0 { 1.0 } else { -1.0 };
    }
    [v.x, v.z]
}
