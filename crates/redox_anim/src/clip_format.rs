//! `.rclip` v1: quantized offline clip storage (F7-07).
//!
//! Layout (all little-endian):
//! - header: magic `RCLP`, `u16` version (=1), `u32` bone count,
//!   `u32` track count, `f32` duration, `u8` has_morph_weights
//! - skeleton per bone: `u16` name len + name bytes, `i32` parent (-1 none),
//!   16×`f32` bind pose matrix, 16×`f32` inverse bind matrix (column-major)
//! - morph weights (when flagged): `u32` count, then per entry `f32` time,
//!   `u32` value count, `f32` values — stored unquantized in v1
//! - per track (bones that have keys in the clip):
//!   `u16` bone index, `u32` total key count, then segments of at most
//!   [`MAX_SEGMENT_KEYS`] keys over the unified key list:
//!   `u8` key count in segment, `u8` subtrack flags (bit0 translation,
//!   bit1 rotation, bit2 scale — a subtrack constant at its bind value for
//!   the whole segment is culled and reconstituted from the bind pose),
//!   `f32` segment start time, `f32` segment span, `u16` normalized key
//!   times (first 0, last 65535 when >1 key), then per present subtrack:
//!   translation/scale: `f32` min[3] + `f32` extent[3], then `u16`×3 per key
//!   (0..=65535 over the extent); rotation: `u8` quat bits, then a bitstream
//!   of drop-largest records (2 bits largest index, 1 bit its sign, then the
//!   other three components at `quat_bits` signed bits each, LSB-first).
//!
//! Decoding rebuilds the [`Skeleton`] and [`AnimationClip`] in the exact
//! shapes the runtime sampler consumes, so playback code is unchanged.

use redox_math::{Mat4, Quat, Vec3};

use crate::{AnimationClip, Bone, BoneTransform, Keyframe, Skeleton};

const MAGIC: &[u8; 4] = b"RCLP";
const VERSION: u16 = 1;
/// Maximum keys per encoded segment (segment range reduction, F7-07).
const MAX_SEGMENT_KEYS: usize = 31;
const FLAG_TRANSLATION: u8 = 1;
const FLAG_ROTATION: u8 = 2;
const FLAG_SCALE: u8 = 4;

/// Encoding choices for [`encode_clip`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipEncodeOptions {
    /// Bits per stored quaternion component (drop-largest): 4..=16.
    pub quat_bits: u32,
}

impl Default for ClipEncodeOptions {
    fn default() -> Self {
        Self { quat_bits: 12 }
    }
}

/// Statistics from encoding (for cook reports).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClipEncodeStats {
    /// Subtracks culled as constant-at-bind across the whole clip.
    pub culled_subtracks: usize,
    /// Keys written to the file (after any decimation the caller applied).
    pub output_keys: usize,
}

/// Encodes `clip` against `skeleton` into `.rclip` v1 bytes.
pub fn encode_clip(
    skeleton: &Skeleton,
    clip: &AnimationClip,
    options: &ClipEncodeOptions,
) -> Result<(Vec<u8>, ClipEncodeStats), String> {
    if !(4..=16).contains(&options.quat_bits) {
        return Err(format!(
            "quat_bits {} out of range 4..=16",
            options.quat_bits
        ));
    }
    // Sign continuity on a scratch copy: quantization and later slerp both
    // misbehave on sign flips between neighbouring keys.
    let mut clip = clip.clone();
    for keys in clip.tracks.values_mut() {
        let mut prev: Option<Quat> = None;
        for key in keys.iter_mut() {
            if let Some(p) = prev
                && p.dot(key.rotation) < 0.0
            {
                key.rotation = -key.rotation;
            }
            prev = Some(key.rotation);
        }
    }

    let mut out: Vec<u8> = Vec::new();
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&(skeleton.len() as u32).to_le_bytes());
    let track_count = skeleton
        .bones
        .iter()
        .filter(|bone| {
            clip.tracks
                .get(&bone.name)
                .is_some_and(|keys| !keys.is_empty())
        })
        .count();
    out.extend_from_slice(&(track_count as u32).to_le_bytes());
    out.extend_from_slice(&clip.duration.to_le_bytes());
    out.push(u8::from(!clip.morph_weights.is_empty()));

    for bone in &skeleton.bones {
        write_u16_str(&mut out, &bone.name)?;
        out.extend_from_slice(&bone.parent.map_or(-1i32, |p| p as i32).to_le_bytes());
        out.extend_from_slice(
            &bone
                .bind_pose
                .to_cols_array()
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect::<Vec<_>>(),
        );
        out.extend_from_slice(
            &bone
                .inv_bind
                .to_cols_array()
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect::<Vec<_>>(),
        );
    }

    if !clip.morph_weights.is_empty() {
        out.extend_from_slice(&(clip.morph_weights.len() as u32).to_le_bytes());
        for (time, values) in &clip.morph_weights {
            out.extend_from_slice(&time.to_le_bytes());
            out.extend_from_slice(&(values.len() as u32).to_le_bytes());
            for v in values {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
    }

    let mut stats = ClipEncodeStats::default();
    for (bone_idx, bone) in skeleton.bones.iter().enumerate() {
        let Some(keys) = clip.tracks.get(&bone.name) else {
            continue;
        };
        if keys.is_empty() {
            continue;
        }
        let bind = BoneTransform::from_mat4(bone.bind_pose);
        out.extend_from_slice(&(bone_idx as u16).to_le_bytes());
        out.extend_from_slice(&(keys.len() as u32).to_le_bytes());
        stats.output_keys += keys.len();
        for segment in keys.chunks(MAX_SEGMENT_KEYS) {
            encode_segment(&mut out, segment, &bind, options);
        }
    }
    Ok((out, stats))
}

fn write_u16_str(out: &mut Vec<u8>, s: &str) -> Result<(), String> {
    let len = u16::try_from(s.len()).map_err(|_| "bone name too long for .rclip".to_string())?;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(s.as_bytes());
    Ok(())
}

fn encode_segment(
    out: &mut Vec<u8>,
    segment: &[Keyframe],
    bind: &BoneTransform,
    options: &ClipEncodeOptions,
) {
    let time0 = segment.first().map_or(0.0, |k| k.time);
    let span = segment.last().map_or(0.0, |k| k.time - time0);
    let has_t = segment
        .iter()
        .any(|k| (k.translation - bind.translation).length() > 1e-4);
    let has_s = segment
        .iter()
        .any(|k| (k.scale - bind.scale).length() > 1e-4);
    let has_r = !segment.iter().all(|k| {
        let q = bind.rotation.inverse() * k.rotation;
        // Angle from identity: 2*acos(|w|).
        let w = q.w.abs().clamp(-1.0, 1.0);
        2.0 * w.acos() <= 1e-3
    });
    let mut flags = 0u8;
    if has_t {
        flags |= FLAG_TRANSLATION;
    }
    if has_r {
        flags |= FLAG_ROTATION;
    }
    if has_s {
        flags |= FLAG_SCALE;
    }
    // A subtrack culled in every segment of the clip is reported once per
    // segment here; cook aggregates by re-deriving constancy across the clip.
    out.push(segment.len() as u8);
    out.push(flags);
    out.extend_from_slice(&time0.to_le_bytes());
    out.extend_from_slice(&span.to_le_bytes());
    for (i, key) in segment.iter().enumerate() {
        let u = if segment.len() <= 1 || span <= f32::EPSILON {
            0.0
        } else {
            (key.time - time0) / span
        };
        let _ = i;
        out.extend_from_slice(&((u.clamp(0.0, 1.0) * 65535.0).round() as u16).to_le_bytes());
    }
    if has_t {
        encode_vec3_segment(out, segment.iter().map(|k| k.translation));
    }
    if has_r {
        encode_quat_segment(out, segment, options.quat_bits);
    }
    if has_s {
        encode_vec3_segment(out, segment.iter().map(|k| k.scale));
    }
}

fn encode_vec3_segment(out: &mut Vec<u8>, values: impl Iterator<Item = Vec3>) {
    let values: Vec<Vec3> = values.collect();
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for v in &values {
        min = min.min(*v);
        max = max.max(*v);
    }
    let extent = max - min;
    for c in min.to_array() {
        out.extend_from_slice(&c.to_le_bytes());
    }
    for c in extent.to_array() {
        out.extend_from_slice(&c.to_le_bytes());
    }
    for v in &values {
        for (i, c) in v.to_array().iter().enumerate() {
            let e = extent.to_array()[i];
            let q = if e > 0.0 {
                (((c - min.to_array()[i]) / e) * 65535.0)
                    .round()
                    .clamp(0.0, 65535.0) as u16
            } else {
                0
            };
            out.extend_from_slice(&q.to_le_bytes());
        }
    }
}

/// Bit writer (LSB-first) for drop-largest quaternion records.
struct BitWriter {
    bytes: Vec<u8>,
    acc: u32,
    nbits: u32,
}

impl BitWriter {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            acc: 0,
            nbits: 0,
        }
    }

    fn write(&mut self, value: u32, bits: u32) {
        self.acc |= value << self.nbits;
        self.nbits += bits;
        while self.nbits >= 8 {
            self.bytes.push((self.acc & 0xFF) as u8);
            self.acc >>= 8;
            self.nbits -= 8;
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.nbits > 0 {
            self.bytes.push((self.acc & 0xFF) as u8);
        }
        self.bytes
    }
}

fn encode_quat_segment(out: &mut Vec<u8>, segment: &[Keyframe], quat_bits: u32) {
    out.push(quat_bits as u8);
    let mut writer = BitWriter::new();
    let max_q = ((1 << (quat_bits - 1)) - 1) as f32;
    for key in segment {
        let q = key.rotation.normalize();
        let comps = q.to_array();
        let largest = (0..4)
            .max_by(|&a, &b| {
                comps[a]
                    .abs()
                    .partial_cmp(&comps[b].abs())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .unwrap_or(0);
        writer.write(largest as u32, 2);
        writer.write(u32::from(comps[largest] < 0.0), 1);
        for (i, c) in comps.iter().enumerate() {
            if i == largest {
                continue;
            }
            let quantized = (c.clamp(-1.0, 1.0) * max_q).round() as i32;
            writer.write((quantized as u32) & ((1u32 << quat_bits) - 1), quat_bits);
        }
    }
    out.extend_from_slice(&writer.finish());
}

/// Counts subtracks constant at bind across the whole clip (the encoder's
/// per-segment culling applied clip-wide) — for cook reports.
pub fn culled_subtrack_count(skeleton: &Skeleton, clip: &AnimationClip) -> usize {
    let mut culled = 0;
    for bone in &skeleton.bones {
        let Some(keys) = clip.tracks.get(&bone.name) else {
            continue;
        };
        if keys.is_empty() {
            continue;
        }
        let bind = BoneTransform::from_mat4(bone.bind_pose);
        if keys
            .iter()
            .all(|k| (k.translation - bind.translation).length() <= 1e-4)
        {
            culled += 1;
        }
        if keys.iter().all(|k| {
            let q = bind.rotation.inverse() * k.rotation;
            2.0 * q.w.abs().clamp(-1.0, 1.0).acos() <= 1e-3
        }) {
            culled += 1;
        }
        if keys.iter().all(|k| (k.scale - bind.scale).length() <= 1e-4) {
            culled += 1;
        }
    }
    culled
}

/// Decodes `.rclip` v1 bytes into `(skeleton, clip)`.
pub fn decode_clip(bytes: &[u8]) -> Result<(Skeleton, AnimationClip), String> {
    let mut r = Reader { bytes, pos: 0 };
    if r.take(4)? != MAGIC {
        return Err("not an .rclip file (bad magic)".to_string());
    }
    let version = r.u16()?;
    if version != VERSION {
        return Err(format!("unsupported .rclip version {version}"));
    }
    let bone_count = r.u32()? as usize;
    let track_count = r.u32()? as usize;
    let duration = r.f32()?;
    let has_morph = r.u8()? != 0;

    let mut bones = Vec::with_capacity(bone_count);
    for _ in 0..bone_count {
        let name_len = r.u16()? as usize;
        let name = std::str::from_utf8(r.take(name_len)?)
            .map_err(|_| "invalid bone name in .rclip".to_string())?
            .to_string();
        let parent_raw = r.i32()?;
        let parent = if parent_raw < 0 {
            None
        } else {
            Some(parent_raw as usize)
        };
        let bind = r.mat4()?;
        let inv_bind = r.mat4()?;
        bones.push(Bone {
            name,
            parent,
            bind_pose: bind,
            inv_bind,
        });
    }
    let skeleton = Skeleton { bones };

    let mut morph_weights = Vec::new();
    if has_morph {
        let count = r.u32()? as usize;
        for _ in 0..count {
            let time = r.f32()?;
            let n = r.u32()? as usize;
            let mut values = Vec::with_capacity(n);
            for _ in 0..n {
                values.push(r.f32()?);
            }
            morph_weights.push((time, values));
        }
    }

    let mut tracks = std::collections::HashMap::new();
    for _ in 0..track_count {
        let bone_idx = r.u16()? as usize;
        let bone = skeleton
            .bones
            .get(bone_idx)
            .ok_or_else(|| format!("track bone index {bone_idx} out of range"))?;
        let bind = BoneTransform::from_mat4(bone.bind_pose);
        let total_keys = r.u32()? as usize;
        let mut keys: Vec<Keyframe> = Vec::with_capacity(total_keys);
        while keys.len() < total_keys {
            let seg_keys = r.u8()? as usize;
            let flags = r.u8()?;
            let time0 = r.f32()?;
            let span = r.f32()?;
            let mut times = Vec::with_capacity(seg_keys);
            for _ in 0..seg_keys {
                let u = f32::from(r.u16()?) / 65535.0;
                times.push(if seg_keys <= 1 {
                    time0
                } else {
                    time0 + span * u
                });
            }
            let translations = if flags & FLAG_TRANSLATION != 0 {
                decode_vec3_segment(&mut r, seg_keys)?
            } else {
                vec![bind.translation; seg_keys]
            };
            let rotations = if flags & FLAG_ROTATION != 0 {
                decode_quat_segment(&mut r, seg_keys)?
            } else {
                vec![bind.rotation; seg_keys]
            };
            let scales = if flags & FLAG_SCALE != 0 {
                decode_vec3_segment(&mut r, seg_keys)?
            } else {
                vec![bind.scale; seg_keys]
            };
            for i in 0..seg_keys {
                keys.push(Keyframe {
                    time: times[i],
                    translation: translations[i],
                    rotation: rotations[i],
                    scale: scales[i],
                });
            }
        }
        tracks.insert(bone.name.clone(), keys);
    }

    Ok((
        skeleton,
        AnimationClip {
            name: String::new(),
            duration,
            tracks,
            morph_weights,
            events: Vec::new(),
        },
    ))
}

fn decode_vec3_segment(r: &mut Reader<'_>, count: usize) -> Result<Vec<Vec3>, String> {
    let mut min = [0.0f32; 3];
    let mut extent = [0.0f32; 3];
    for c in min.iter_mut() {
        *c = r.f32()?;
    }
    for c in extent.iter_mut() {
        *c = r.f32()?;
    }
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let mut v = [0.0f32; 3];
        for i in 0..3 {
            let q = f32::from(r.u16()?);
            v[i] = min[i] + (q / 65535.0) * extent[i];
        }
        out.push(Vec3::from(v));
    }
    Ok(out)
}

/// Bit reader (LSB-first), mirror of [`BitWriter`].
struct BitReader<'a> {
    bytes: &'a [u8],
    pos: usize,
    acc: u64,
    nbits: u32,
}

impl<'a> BitReader<'a> {
    fn read(&mut self, bits: u32) -> Result<u32, String> {
        while self.nbits < bits {
            let b = *self
                .bytes
                .get(self.pos)
                .ok_or_else(|| "unexpected end of quaternion bitstream".to_string())?;
            self.acc |= u64::from(b) << self.nbits;
            self.pos += 1;
            self.nbits += 8;
        }
        let value = (self.acc & ((1u64 << bits) - 1)) as u32;
        self.acc >>= bits;
        self.nbits -= bits;
        Ok(value)
    }
}

fn decode_quat_segment(r: &mut Reader<'_>, count: usize) -> Result<Vec<Quat>, String> {
    let quat_bits = r.u8()? as u32;
    if !(4..=16).contains(&quat_bits) {
        return Err(format!("invalid quat_bits {quat_bits} in .rclip"));
    }
    let max_q = ((1 << (quat_bits - 1)) - 1) as f32;
    // The segment's bitstream is byte-aligned at both ends; decode from a
    // sub-slice sized by the record count.
    let total_bits = count as usize * (3 + 3 * quat_bits as usize);
    let byte_len = total_bits.div_ceil(8);
    let slice = r.take(byte_len)?;
    let mut br = BitReader {
        bytes: slice,
        pos: 0,
        acc: 0,
        nbits: 0,
    };
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let largest = br.read(2)? as usize;
        let negative = br.read(1)? != 0;
        let mut comps = [0.0f32; 4];
        let mut others = [0.0f32; 3];
        let mut oi = 0;
        for i in 0..4 {
            if i == largest {
                continue;
            }
            let raw_bits = br.read(quat_bits)? as i32;
            let signed = if raw_bits >= (1 << (quat_bits - 1)) {
                raw_bits - (1 << quat_bits)
            } else {
                raw_bits
            };
            others[oi] = signed as f32 / max_q;
            oi += 1;
        }
        let sum_sq: f32 = others.iter().map(|v| v * v).sum();
        let largest_val = (1.0 - sum_sq).max(0.0).sqrt();
        let mut oi = 0;
        for i in 0..4 {
            if i == largest {
                comps[i] = if negative { -largest_val } else { largest_val };
            } else {
                comps[i] = others[oi];
                oi += 1;
            }
        }
        out.push(Quat::from_array(comps).normalize());
    }
    Ok(out)
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "truncated .rclip".to_string())?;
        let slice = self
            .bytes
            .get(self.pos..end)
            .ok_or_else(|| "truncated .rclip".to_string())?;
        self.pos = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_le_bytes(
            self.take(2)?.try_into().expect("2 bytes"),
        ))
    }

    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().expect("4 bytes"),
        ))
    }

    fn i32(&mut self) -> Result<i32, String> {
        Ok(i32::from_le_bytes(
            self.take(4)?.try_into().expect("4 bytes"),
        ))
    }

    fn f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_le_bytes(
            self.take(4)?.try_into().expect("4 bytes"),
        ))
    }

    fn mat4(&mut self) -> Result<Mat4, String> {
        let mut cols = [0.0f32; 16];
        for c in cols.iter_mut() {
            *c = self.f32()?;
        }
        Ok(Mat4::from_cols_array(&cols))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Bone, BoneTransform, Keyframe};

    fn fixture() -> (Skeleton, AnimationClip) {
        let skeleton = Skeleton {
            bones: vec![
                Bone {
                    name: "root".into(),
                    parent: None,
                    bind_pose: Mat4::IDENTITY,
                    inv_bind: Mat4::IDENTITY,
                },
                Bone {
                    name: "tip".into(),
                    parent: Some(0),
                    bind_pose: Mat4::from_translation(Vec3::new(0.0, 1.0, 0.0)),
                    inv_bind: Mat4::from_translation(Vec3::new(0.0, -1.0, 0.0)),
                },
            ],
        };
        let key = |time, ty, rz, s| Keyframe {
            time,
            translation: Vec3::new(0.0, ty, 0.0),
            rotation: Quat::from_rotation_z(rz),
            scale: Vec3::splat(s),
        };
        let mut clip = AnimationClip {
            name: "fixture".into(),
            duration: 2.0,
            morph_weights: vec![(0.0, vec![0.25]), (2.0, vec![0.75])],
            ..Default::default()
        };
        clip.tracks.insert(
            "tip".into(),
            vec![
                key(0.0, 1.0, 0.0, 1.0),
                key(0.7, 1.4, 0.6, 1.2),
                key(1.3, 0.8, -0.4, 0.9),
                key(2.0, 1.0, 0.0, 1.0),
            ],
        );
        (skeleton, clip)
    }

    #[test]
    fn roundtrip_preserves_samples_within_quantisation() {
        let (skeleton, clip) = fixture();
        let (bytes, stats) =
            encode_clip(&skeleton, &clip, &ClipEncodeOptions::default()).expect("encode");
        assert!(stats.output_keys >= 4);
        let (decoded_skeleton, decoded_clip) = decode_clip(&bytes).expect("decode");
        assert_eq!(decoded_skeleton.len(), 2);
        assert_eq!(decoded_skeleton.bones[1].name, "tip");
        assert_eq!(decoded_clip.duration, 2.0);
        assert_eq!(decoded_clip.morph_weights.len(), 2);

        for t in [0.0f32, 0.35, 0.7, 1.0, 1.65, 2.0] {
            let want = clip.sample(&skeleton, t, false);
            let got = decoded_clip.sample(&decoded_skeleton, t, false);
            for (g, w) in got.bones.iter().zip(&want.bones) {
                assert!(
                    (g.translation - w.translation).length() < 2e-3,
                    "t={t}: translation {:?} vs {:?}",
                    g.translation,
                    w.translation
                );
                assert!(
                    g.rotation.dot(w.rotation).abs() > 0.9999,
                    "t={t}: rotation {:?} vs {:?}",
                    g.rotation,
                    w.rotation
                );
                assert!(
                    (g.scale - w.scale).length() < 2e-3,
                    "t={t}: scale {:?} vs {:?}",
                    g.scale,
                    w.scale
                );
            }
        }
        let want_morph = clip.sample_morph_weights(1.0, false, 1);
        let got_morph = decoded_clip.sample_morph_weights(1.0, false, 1);
        assert!((got_morph[0] - want_morph[0]).abs() < 1e-6);
    }

    #[test]
    fn truncated_and_foreign_bytes_are_errors() {
        let (skeleton, clip) = fixture();
        let (bytes, _) =
            encode_clip(&skeleton, &clip, &ClipEncodeOptions::default()).expect("encode");
        assert!(decode_clip(&bytes[..bytes.len() / 2]).is_err());
        assert!(decode_clip(b"NOPE not a clip").is_err());
        assert!(encode_clip(&skeleton, &clip, &ClipEncodeOptions { quat_bits: 3 }).is_err());
    }

    #[test]
    fn constant_subtracks_are_culled_and_restored_from_bind() {
        let (mut skeleton, mut clip) = fixture();
        // Root track constant at bind: all three subtracks culled.
        clip.tracks.insert(
            "root".into(),
            vec![
                Keyframe {
                    time: 0.0,
                    translation: Vec3::ZERO,
                    rotation: Quat::IDENTITY,
                    scale: Vec3::ONE,
                },
                Keyframe {
                    time: 2.0,
                    translation: Vec3::ZERO,
                    rotation: Quat::IDENTITY,
                    scale: Vec3::ONE,
                },
            ],
        );
        assert_eq!(culled_subtrack_count(&skeleton, &clip), 3);
        let (bytes, _) =
            encode_clip(&skeleton, &clip, &ClipEncodeOptions::default()).expect("encode");
        let (decoded_skeleton, decoded_clip) = decode_clip(&bytes).expect("decode");
        let pose = decoded_clip.sample(&decoded_skeleton, 1.0, false);
        let bind = decoded_skeleton.bind_local_pose();
        // Root was culled to bind; tip carries its real animated values.
        assert_eq!(pose.bones[0].translation, bind.bones[0].translation);
        assert!(pose.bones[0].rotation.dot(bind.bones[0].rotation).abs() > 0.999999);
        assert!((pose.bones[1].translation.y - 1.1).abs() < 0.01);
        let _ = &mut skeleton;
    }
}
