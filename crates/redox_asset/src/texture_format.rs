//! Backend-independent texture format descriptors, mip layout math and upload planning (F9-03).
//!
//! The split (descriptor table / per-image layout / upload planner) follows the shape of
//! BRUTAL's `Brutal.Texture.Abstractions`, rewritten as pure functions over
//! [`TextureFormat`]/[`Ktx2Texture`] with no wgpu or Vulkan dependency, so encoders, the
//! streamer and tests all share one definition of block sizes and pitches.

use crate::loader::{Ktx2Texture, TextureFormat};

/// Capability flags of a texture format.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FormatFlags(pub u32);

impl FormatFlags {
    /// Bits are packed (one texel is a contiguous value, no block compression).
    pub const PACKED: Self = Self(1 << 0);
    /// Bits are block-compressed (texels are grouped into fixed-size blocks).
    pub const COMPRESSED: Self = Self(1 << 1);
    /// Depth-only or depth-carrying format.
    pub const DEPTH: Self = Self(1 << 2);
    /// Stencil-carrying format.
    pub const STENCIL: Self = Self(1 << 3);
    /// Planar layout (separate planes per channel group).
    pub const PLANAR: Self = Self(1 << 4);

    /// Whether all flags of `other` are set.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

/// Backend-independent description of one texel/block layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormatDescriptor {
    /// Capability flags.
    pub flags: FormatFlags,
    /// Bits per block (compressed) or per texel (packed); a multiple of 8.
    pub block_size_bits: u16,
    /// Block width in texels (1 for packed formats).
    pub block_width: u8,
    /// Block height in texels (1 for packed formats).
    pub block_height: u8,
    /// Block depth in slices (1 for 2D formats).
    pub block_depth: u8,
    /// Minimum blocks along X (1 for every format we ship).
    pub min_blocks_x: u8,
    /// Minimum blocks along Y (1 for every format we ship).
    pub min_blocks_y: u8,
}

impl FormatDescriptor {
    const fn new(
        flags: FormatFlags,
        block_size_bits: u16,
        block_width: u8,
        block_height: u8,
        block_depth: u8,
        min_blocks_x: u8,
        min_blocks_y: u8,
    ) -> Self {
        Self {
            flags,
            block_size_bits,
            block_width,
            block_height,
            block_depth,
            min_blocks_x,
            min_blocks_y,
        }
    }

    /// A packed (uncompressed) format of `bits` bits per texel.
    pub const fn packed(block_size_bits: u16) -> Self {
        Self::new(FormatFlags::PACKED, block_size_bits, 1, 1, 1, 1, 1)
    }

    /// A 4x4x1 block-compressed format of `block_size_bits` bits per block.
    pub const fn compressed(block_size_bits: u16) -> Self {
        Self::new(FormatFlags::COMPRESSED, block_size_bits, 4, 4, 1, 1, 1)
    }

    /// Whether the format packs one texel contiguously.
    pub const fn is_packed(self) -> bool {
        self.flags.contains(FormatFlags::PACKED)
    }

    /// Whether the format is block-compressed.
    pub const fn is_block_compressed(self) -> bool {
        self.flags.contains(FormatFlags::COMPRESSED)
    }

    /// Whether the format carries depth.
    pub const fn is_depth(self) -> bool {
        self.flags.contains(FormatFlags::DEPTH)
    }

    /// Whether the format carries stencil.
    pub const fn is_stencil(self) -> bool {
        self.flags.contains(FormatFlags::STENCIL)
    }

    /// Whether the format is planar.
    pub const fn is_planar(self) -> bool {
        self.flags.contains(FormatFlags::PLANAR)
    }

    /// Bytes per block (compressed) or per texel (packed).
    pub fn block_size_bytes(self) -> u64 {
        u64::from(self.block_size_bits / 8).max(1)
    }

    /// Block extent in texels along `x`, `y`, `z`.
    pub fn block_extent(self) -> (u32, u32, u32) {
        (
            u32::from(self.block_width.max(1)),
            u32::from(self.block_height.max(1)),
            u32::from(self.block_depth.max(1)),
        )
    }
}

/// Block layout of UASTC payloads before transcoding (128-bit 4x4 blocks). ETC1S has no
/// fixed block layout and deliberately gets no descriptor: upload planning applies to the
/// transcoded BC/RGBA result (and to UASTC validation), never to raw ETC1S.
pub const UASTC_BLOCK_DESCRIPTOR: FormatDescriptor = FormatDescriptor::compressed(128);

impl TextureFormat {
    /// The backend-independent descriptor of this format.
    pub fn descriptor(self) -> FormatDescriptor {
        match self {
            Self::Rgba8Unorm | Self::Rgba8Srgb => FormatDescriptor::packed(32),
            Self::Rgba16Float => FormatDescriptor::packed(64),
            Self::Bc1Unorm | Self::Bc1Srgb => FormatDescriptor::compressed(64),
            Self::Bc3Unorm | Self::Bc3Srgb | Self::Bc5Unorm | Self::Bc7Unorm | Self::Bc7Srgb => {
                FormatDescriptor::compressed(128)
            }
        }
    }
}

/// Texel size of `mip` of a `width`x`height`x`depth` image: shifted down, clamped to 1.
pub fn mip_texel_size(width: u32, height: u32, depth: u32, mip: u32) -> (u32, u32, u32) {
    let shift = |n: u32| n.checked_shr(mip).unwrap_or(0).max(1);
    (shift(width), shift(height), shift(depth))
}

/// Errors of the layout math.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum LayoutError {
    /// A requested row pitch is smaller than the tight row extent; rows would overlap.
    #[error("row pitch {pitch} bytes is smaller than the tight row extent {required} bytes")]
    PitchTooSmall {
        /// The requested pitch.
        pitch: u64,
        /// The tight row extent the format requires.
        required: u64,
    },
}

/// Memory layout of one image (one sub-image of one mip).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageLayout {
    /// Texel extent.
    pub texels: (u32, u32, u32),
    /// Block extent (ceiling division by the block size, honoring minimum block counts).
    pub blocks: (u32, u32, u32),
    /// Bytes per row including padding (`row_pad_bytes` beyond the tight extent).
    pub row_pitch_bytes: u64,
    /// Padding bytes at the end of each row.
    pub row_pad_bytes: u64,
    /// Tight bytes of one row.
    pub row_extent_bytes: u64,
}

impl ImageLayout {
    /// Tight size of the whole image in bytes.
    pub fn tight_bytes(self, descriptor: &FormatDescriptor) -> u64 {
        u64::from(self.blocks.0)
            * u64::from(self.blocks.1)
            * u64::from(self.blocks.2)
            * descriptor.block_size_bytes()
    }
}

/// Layout of one image. `row_pitch_bytes = None` means tightly packed (KTX2-style);
/// `Some(pitch)` preserves a padded source layout (KTX1-style public data) and fails when
/// the pitch is smaller than the tight row extent.
pub fn image_layout(
    descriptor: &FormatDescriptor,
    texels: (u32, u32, u32),
    row_pitch_bytes: Option<u64>,
) -> Result<ImageLayout, LayoutError> {
    let (bw, bh, bd) = descriptor.block_extent();
    let blocks = (
        texels
            .0
            .div_ceil(bw)
            .max(u32::from(descriptor.min_blocks_x)),
        texels
            .1
            .div_ceil(bh)
            .max(u32::from(descriptor.min_blocks_y)),
        texels.2.div_ceil(bd).max(1),
    );
    let row_extent_bytes = u64::from(blocks.0) * descriptor.block_size_bytes();
    let row_pitch_bytes = row_pitch_bytes.unwrap_or(row_extent_bytes);
    if row_pitch_bytes < row_extent_bytes {
        return Err(LayoutError::PitchTooSmall {
            pitch: row_pitch_bytes,
            required: row_extent_bytes,
        });
    }
    Ok(ImageLayout {
        texels,
        blocks,
        row_pitch_bytes,
        row_pad_bytes: row_pitch_bytes - row_extent_bytes,
        row_extent_bytes,
    })
}

/// Tight byte size of one mip level with the given pixel dimensions.
pub fn tight_level_size(descriptor: &FormatDescriptor, width: u32, height: u32) -> usize {
    let layout = image_layout(descriptor, (width.max(1), height.max(1), 1), None)
        .expect("a tight pitch cannot be too small");
    let blocks = layout.blocks.0 as usize * layout.blocks.1 as usize * layout.blocks.2 as usize;
    blocks * descriptor.block_size_bytes() as usize
}

/// Tight byte size of one UASTC sub-image with the given pixel dimensions.
pub fn uastc_level_size(width: u32, height: u32) -> usize {
    tight_level_size(&UASTC_BLOCK_DESCRIPTOR, width, height)
}

/// Upload grouping mode of a plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UploadMode {
    /// One upload region per mip level (sub-images of a level may share it).
    Batch,
    /// One upload region per source image.
    PerImage,
}

/// One source image to upload (level/layer/face/slice addressed).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceImage {
    /// Mip level (absolute; plans rebase it).
    pub level: u32,
    /// Array layer.
    pub layer: u32,
    /// Cube face.
    pub face: u32,
    /// Depth slice within the sub-image.
    pub slice: u32,
    /// Offset of the image in the source byte stream.
    pub source_offset: u64,
    /// Bytes the image spans in the source (including any row padding).
    pub source_len: u64,
    /// Source row pitch in bytes (tight or padded).
    pub row_pitch_bytes: u64,
    /// Texel width of this image at its mip.
    pub texel_width: u32,
    /// Texel height of this image at its mip.
    pub texel_height: u32,
    /// Texel depth of this image.
    pub texel_depth: u32,
}

/// A contiguous staging-buffer span holding tight (unpadded) image data copied from a
/// possibly padded source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StagingRegion {
    /// Offset of the first source byte.
    pub source_offset: u64,
    /// Offset in the staging buffer (tight destination).
    pub destination_offset: u64,
    /// Destination (tight) byte span.
    pub size_bytes: u64,
    /// Blocks per row of the destination rows.
    pub row_width_blocks: u32,
    /// Bytes per block of the format.
    pub block_size_bytes: u64,
    /// Source row pitch this span was copied from.
    pub row_pitch_bytes: u64,
}

/// One copy-to-image region: a contiguous staging span uploaded at a rebased level/layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UploadRegion {
    /// Staging buffer offset of the region.
    pub buffer_offset: u64,
    /// First mip level, rebased so the plan's first level is 0.
    pub base_level: u32,
    /// First array layer.
    pub base_layer: u32,
    /// Number of array layers spanned (1 for cube faces of one layer).
    pub layer_count: u32,
}

/// A complete upload plan.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UploadPlan {
    /// Staging spans in source order.
    pub staging_regions: Vec<StagingRegion>,
    /// Copy-to-image regions in source order.
    pub upload_regions: Vec<UploadRegion>,
    /// Staging buffer size needed: end of the last destination span (source padding excluded).
    pub required_buffer_size_bytes: u64,
}

/// Errors of upload planning.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PlanError {
    /// A source pitch is smaller than the tight row extent.
    #[error(transparent)]
    Layout(#[from] LayoutError),
    /// The requested level range is outside the texture.
    #[error("level range {first}..{first}+{count} is outside {available} levels")]
    LevelRange {
        /// First requested level.
        first: u32,
        /// Requested level count (0 = the rest).
        count: u32,
        /// Levels the texture actually has.
        available: u32,
    },
    /// A level's byte length disagrees with the descriptor math.
    #[error("level {level} has {actual} bytes, expected {expected}")]
    LevelSize {
        /// The mip level.
        level: u32,
        /// Bytes the descriptor requires.
        expected: u64,
        /// Bytes present.
        actual: u64,
    },
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.max(1)
}

fn align_up(value: u64, align: u64) -> u64 {
    value.div_ceil(align) * align
}

/// Plans the staging layout of `images` (given in level, layer, face, slice order).
///
/// Destination offsets align to `lcm(4, block_size_bytes)`. Staging regions merge only
/// when source spans and destination spans are both exactly contiguous with equal row
/// pitch and block geometry (padding in the source never merges across unlike pitches).
/// `required_buffer_size_bytes` is the end of the last destination span, so source row
/// padding is not counted.
pub fn plan_upload(
    descriptor: &FormatDescriptor,
    images: &[SourceImage],
    mode: UploadMode,
) -> Result<UploadPlan, PlanError> {
    let mut plan = UploadPlan::default();
    let Some(first) = images.first() else {
        return Ok(plan);
    };
    let first_level = first.level;
    let align = {
        let b = descriptor.block_size_bytes();
        4 / gcd(4, b) * b
    };
    let mut cursor: u64 = 0;
    let mut last_source_end: u64 = 0;
    let mut current_level: Option<u32> = None;
    for image in images {
        let layout = image_layout(
            descriptor,
            (image.texel_width, image.texel_height, image.texel_depth),
            Some(image.row_pitch_bytes),
        )?;
        let tight = layout.tight_bytes(descriptor);
        let destination = align_up(cursor, align);
        let block_size = descriptor.block_size_bytes();
        let can_merge = matches!(plan.staging_regions.last(), Some(last)
            if last.destination_offset + last.size_bytes == destination
                && last.row_pitch_bytes == image.row_pitch_bytes
                && last.block_size_bytes == block_size)
            && last_source_end == image.source_offset;
        if can_merge {
            if let Some(last) = plan.staging_regions.last_mut() {
                last.size_bytes += tight;
            }
        } else {
            plan.staging_regions.push(StagingRegion {
                source_offset: image.source_offset,
                destination_offset: destination,
                size_bytes: tight,
                row_width_blocks: layout.blocks.0,
                block_size_bytes: block_size,
                row_pitch_bytes: image.row_pitch_bytes,
            });
        }
        cursor = destination + tight;
        last_source_end = image.source_offset + image.source_len;
        let new_region = match mode {
            UploadMode::PerImage => true,
            UploadMode::Batch => current_level != Some(image.level),
        };
        if new_region {
            plan.upload_regions.push(UploadRegion {
                buffer_offset: destination,
                base_level: image.level - first_level,
                base_layer: image.layer,
                layer_count: 1,
            });
            current_level = Some(image.level);
        } else if let Some(region) = plan.upload_regions.last_mut() {
            region.layer_count = region.layer_count.max(image.layer + 1 - region.base_layer);
        }
    }
    plan.required_buffer_size_bytes = cursor;
    Ok(plan)
}

/// Plans the upload of `ktx` levels `first_level..first_level + maximum_levels`
/// (`maximum_levels = 0` means all remaining levels). Source offsets run over the
/// concatenation of the selected levels in order. Output levels rebase to 0.
pub fn plan_ktx2_upload(
    ktx: &Ktx2Texture,
    first_level: u32,
    maximum_levels: u32,
    mode: UploadMode,
) -> Result<UploadPlan, PlanError> {
    let available = ktx.levels.len() as u32;
    if available == 0 || first_level >= available {
        return Err(PlanError::LevelRange {
            first: first_level,
            count: maximum_levels,
            available,
        });
    }
    let count = if maximum_levels == 0 {
        available - first_level
    } else {
        maximum_levels.min(available - first_level)
    };
    let descriptor = ktx.format.descriptor();
    let mut images = Vec::new();
    let mut source_offset: u64 = 0;
    for level in first_level..first_level + count {
        let mip = level as usize;
        let sub_size = ktx.subimage_size(mip) as u64;
        let expected = sub_size * u64::from(ktx.subimage_count());
        let actual = ktx.levels[mip].len() as u64;
        if actual != expected {
            return Err(PlanError::LevelSize {
                level,
                expected,
                actual,
            });
        }
        let (w, h) = ktx.mip_size(mip);
        let layout = image_layout(&descriptor, (w, h, 1), None)?;
        for layer in 0..ktx.layers {
            for face in 0..ktx.faces {
                images.push(SourceImage {
                    level,
                    layer,
                    face,
                    slice: 0,
                    source_offset,
                    source_len: sub_size,
                    row_pitch_bytes: layout.row_pitch_bytes,
                    texel_width: w,
                    texel_height: h,
                    texel_depth: 1,
                });
                source_offset += sub_size;
            }
        }
    }
    plan_upload(&descriptor, &images, mode)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::loader::TextureFormat as F;

    #[test]
    fn descriptors_match_the_format_table() {
        let cases = [
            (F::Rgba8Unorm, 32, 1, false),
            (F::Rgba8Srgb, 32, 1, false),
            (F::Rgba16Float, 64, 1, false),
            (F::Bc1Unorm, 64, 4, true),
            (F::Bc1Srgb, 64, 4, true),
            (F::Bc3Unorm, 128, 4, true),
            (F::Bc3Srgb, 128, 4, true),
            (F::Bc5Unorm, 128, 4, true),
            (F::Bc7Unorm, 128, 4, true),
            (F::Bc7Srgb, 128, 4, true),
        ];
        for (format, bits, block, compressed) in cases {
            let d = format.descriptor();
            assert_eq!(d.block_size_bits, bits, "{format:?}");
            assert_eq!(d.block_extent().0, block, "{format:?}");
            assert_eq!(d.is_block_compressed(), compressed, "{format:?}");
            assert_eq!(d.is_packed(), !compressed, "{format:?}");
            assert!(
                !d.is_depth() && !d.is_stencil() && !d.is_planar(),
                "{format:?}"
            );
        }
        let uastc = UASTC_BLOCK_DESCRIPTOR;
        assert!(uastc.is_block_compressed());
        assert_eq!(uastc.block_size_bits, 128);
        assert_eq!(uastc.block_extent(), (4, 4, 1));
    }

    #[test]
    fn level_sizes_keep_the_old_semantics() {
        assert_eq!(F::Bc1Unorm.level_size(5, 5), 4 * 8);
        assert_eq!(F::Bc7Unorm.level_size(1, 1), 16);
        assert_eq!(F::Rgba8Unorm.level_size(3, 2), 24);
        assert_eq!(F::Rgba16Float.level_size(3, 2), 48);
        assert_eq!(uastc_level_size(17, 9), 5 * 3 * 16);
        assert_eq!(mip_texel_size(17, 9, 1, 2), (4, 2, 1));
        assert_eq!(mip_texel_size(17, 9, 1, 99), (1, 1, 1));
    }

    #[test]
    fn padded_layout_reports_pad_and_rejects_tight_pitches() {
        let d = F::Bc1Unorm.descriptor();
        let layout = image_layout(&d, (8, 8, 1), Some(32)).unwrap();
        assert_eq!(layout.row_extent_bytes, 16);
        assert_eq!(layout.row_pad_bytes, 16);
        assert_eq!(layout.tight_bytes(&d), 32);
        assert_eq!(
            image_layout(&d, (8, 8, 1), Some(8)),
            Err(LayoutError::PitchTooSmall {
                pitch: 8,
                required: 16
            })
        );
    }

    fn texture(layers: u32, faces: u32) -> Ktx2Texture {
        let format = F::Bc7Unorm;
        let subs = layers * faces;
        let levels: Vec<Vec<u8>> = (0u32..3)
            .map(|mip| {
                let (w, h, _) = mip_texel_size(17, 9, 1, mip);
                vec![0u8; tight_level_size(&format.descriptor(), w, h) * subs as usize]
            })
            .collect();
        Ktx2Texture {
            width: 17,
            height: 9,
            format,
            layers,
            faces,
            levels,
        }
    }

    #[test]
    fn ktx2_plan_batches_by_level_and_rebases() {
        let ktx = texture(2, 6);
        let plan = plan_ktx2_upload(&ktx, 0, 0, UploadMode::Batch).unwrap();
        assert_eq!(plan.upload_regions.len(), 3, "one region per level");
        for (i, region) in plan.upload_regions.iter().enumerate() {
            assert_eq!(region.base_level, i as u32);
            assert_eq!(region.base_layer, 0);
            assert_eq!(region.layer_count, 2);
        }
        let tight_total: u64 = ktx.levels.iter().map(|l| l.len() as u64).sum();
        assert_eq!(plan.required_buffer_size_bytes, tight_total);
        // Destination offsets are aligned and monotonic.
        let mut at = 0;
        for region in &plan.staging_regions {
            assert!(region.destination_offset >= at);
            assert_eq!(region.destination_offset % 16, 0);
            at = region.destination_offset + region.size_bytes;
        }

        let per_image = plan_ktx2_upload(&ktx, 0, 0, UploadMode::PerImage).unwrap();
        assert_eq!(per_image.upload_regions.len(), 3 * 2 * 6);
        assert_eq!(per_image.required_buffer_size_bytes, tight_total);
    }

    #[test]
    fn ktx2_plan_first_level_rebases_to_zero() {
        let ktx = texture(1, 1);
        let plan = plan_ktx2_upload(&ktx, 2, 0, UploadMode::Batch).unwrap();
        assert_eq!(plan.upload_regions.len(), 1);
        assert_eq!(plan.upload_regions[0].base_level, 0);
        assert_eq!(
            plan_ktx2_upload(&ktx, 3, 0, UploadMode::Batch),
            Err(PlanError::LevelRange {
                first: 3,
                count: 0,
                available: 3
            })
        );
        let mut broken = texture(1, 1);
        broken.levels[1].truncate(1);
        assert!(matches!(
            plan_ktx2_upload(&broken, 0, 0, UploadMode::Batch),
            Err(PlanError::LevelSize { level: 1, .. })
        ));
    }

    #[test]
    fn padded_sources_do_not_count_padding_in_required_bytes() {
        let d = F::Bc1Unorm.descriptor();
        // Two 8x8 images, source rows padded from 16 to 32 bytes: source span 64 each,
        // tight destination 32 each. Same pitch and contiguous sources may merge, but
        // the required buffer counts only tight destination bytes.
        let images = [
            SourceImage {
                level: 0,
                layer: 0,
                face: 0,
                slice: 0,
                source_offset: 0,
                source_len: 64,
                row_pitch_bytes: 32,
                texel_width: 8,
                texel_height: 8,
                texel_depth: 1,
            },
            SourceImage {
                level: 0,
                layer: 1,
                face: 0,
                slice: 0,
                source_offset: 64,
                source_len: 64,
                row_pitch_bytes: 32,
                texel_width: 8,
                texel_height: 8,
                texel_depth: 1,
            },
        ];
        let plan = plan_upload(&d, &images, UploadMode::Batch).unwrap();
        assert_eq!(
            plan.required_buffer_size_bytes, 64,
            "tight bytes only, no padding"
        );
        assert_eq!(plan.staging_regions.len(), 1);
        assert_eq!(plan.staging_regions[0].size_bytes, 64);
    }
}
