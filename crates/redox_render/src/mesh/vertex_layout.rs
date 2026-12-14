//! Vertex layouts derived from the vertex struct (spec F2-14, after BRUTAL's
//! `VertexInput`): field order in the struct defines attribute offsets via
//! `offset_of!`, shader locations are declared per field, formats come from
//! the field types. One cached layout per vertex type — no per-frame allocation.

/// GPU vertex format of a field type.
pub trait VertexField {
    /// The `wgpu` vertex format this Rust type uploads as.
    const FORMAT: wgpu::VertexFormat;
}

impl VertexField for f32 {
    const FORMAT: wgpu::VertexFormat = wgpu::VertexFormat::Float32;
}
impl VertexField for [f32; 2] {
    const FORMAT: wgpu::VertexFormat = wgpu::VertexFormat::Float32x2;
}
impl VertexField for [f32; 3] {
    const FORMAT: wgpu::VertexFormat = wgpu::VertexFormat::Float32x3;
}
impl VertexField for [f32; 4] {
    const FORMAT: wgpu::VertexFormat = wgpu::VertexFormat::Float32x4;
}
impl VertexField for i32 {
    const FORMAT: wgpu::VertexFormat = wgpu::VertexFormat::Sint32;
}
impl VertexField for u32 {
    const FORMAT: wgpu::VertexFormat = wgpu::VertexFormat::Uint32;
}
impl VertexField for [u32; 4] {
    const FORMAT: wgpu::VertexFormat = wgpu::VertexFormat::Uint32x4;
}
impl VertexField for [u8; 4] {
    const FORMAT: wgpu::VertexFormat = wgpu::VertexFormat::Unorm8x4;
}
impl VertexField for [u8; 2] {
    const FORMAT: wgpu::VertexFormat = wgpu::VertexFormat::Unorm8x2;
}

/// A vertex type with a statically derived `wgpu` buffer layout.
pub trait VertexLayout: Sized {
    /// Attributes in declaration order (offsets from `offset_of!`).
    const ATTRIBUTES: &'static [wgpu::VertexAttribute];
    /// `size_of::<Self>()` — the array stride.
    const STRIDE: u64;

    /// The `wgpu::VertexBufferLayout` for this vertex type.
    fn buffer_layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: Self::STRIDE,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: Self::ATTRIBUTES,
        }
    }

    /// Validates the derived layout: stride matches the struct size, offsets are
    /// unique and inside the stride, shader locations are unique.
    fn validate() -> Result<(), &'static str> {
        if Self::STRIDE != std::mem::size_of::<Self>() as u64 {
            return Err("stride does not match struct size");
        }
        for (i, attr) in Self::ATTRIBUTES.iter().enumerate() {
            if attr.offset >= Self::STRIDE {
                return Err("attribute offset outside stride");
            }
            for other in &Self::ATTRIBUTES[i + 1..] {
                if attr.shader_location == other.shader_location {
                    return Err("duplicate shader location");
                }
                if attr.offset == other.offset {
                    return Err("duplicate attribute offset");
                }
            }
        }
        Ok(())
    }
}

/// Implements [`VertexLayout`] for a `#[repr(C)]` vertex struct: fields are listed
/// with their shader locations (`field: Type @ location`), offsets come from
/// `offset_of!`, formats from [`VertexField`].
///
/// ```ignore
/// impl_vertex_layout!(MyVertex { position: [f32; 3] @ 0, uv: [f32; 2] @ 1 });
/// ```
#[macro_export]
macro_rules! impl_vertex_layout {
    ($ty:ty { $($field:ident : $fty:tt @ $loc:expr),+ $(,)? }) => {
        impl $crate::mesh::vertex_layout::VertexLayout for $ty {
            const ATTRIBUTES: &'static [wgpu::VertexAttribute] = &[
                $(
                    wgpu::VertexAttribute {
                        offset: std::mem::offset_of!($ty, $field) as wgpu::BufferAddress,
                        shader_location: $loc,
                        format: <$fty as $crate::mesh::vertex_layout::VertexField>::FORMAT,
                    }
                ),+
            ];
            const STRIDE: u64 = std::mem::size_of::<$ty>() as u64;
        }
    };
}

#[cfg(test)]
mod tests {
    use super::{VertexField, VertexLayout};

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct TestVert {
        pos: [f32; 3],
        uv: [f32; 2],
        color: [u8; 4],
    }

    crate::impl_vertex_layout!(TestVert {
        pos: [f32; 3] @ 0,
        uv: [f32; 2] @ 1,
        color: [u8; 4] @ 2
    });

    #[test]
    fn layout_matches_struct() {
        let layout = TestVert::buffer_layout();
        assert_eq!(layout.array_stride, std::mem::size_of::<TestVert>() as u64);
        assert_eq!(layout.attributes.len(), 3);
        assert_eq!(layout.attributes[0].offset, 0);
        assert_eq!(layout.attributes[0].format, <[f32; 3]>::FORMAT);
        assert_eq!(layout.attributes[1].offset, 12);
        assert_eq!(layout.attributes[1].shader_location, 1);
        assert_eq!(layout.attributes[2].offset, 20);
        assert_eq!(layout.attributes[2].format, wgpu::VertexFormat::Unorm8x4);
        assert!(TestVert::validate().is_ok());
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct DupVert {
        a: [f32; 3],
        b: [f32; 3],
    }

    crate::impl_vertex_layout!(DupVert {
        a: [f32; 3] @ 0,
        b: [f32; 3] @ 0
    });

    #[test]
    fn duplicate_locations_fail_validation() {
        assert!(DupVert::validate().is_err());
    }
}
