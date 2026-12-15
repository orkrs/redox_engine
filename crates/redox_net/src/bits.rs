//! Bit-level writer/reader for quantized replication payloads (NET-02 step 1).
//!
//! Bits are packed MSB-first. Quantized floats map `[min, max]` onto `bits` unsigned
//! steps; quaternions use the smallest-three encoding (largest component index + the
//! other three components at 10 bits each).

use redox_math::{Quat, Vec3};

/// Bitstream decoding failures. Malformed input is an error, never a panic.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DecodeError {
    /// The stream ended before a field was complete.
    #[error("bit stream truncated")]
    Truncated,
    /// A field carried a value outside its valid range.
    #[error("invalid replicated value: {0}")]
    BadValue(&'static str),
    /// No codec is registered for this component type id.
    #[error("unknown replicated type id {0}")]
    UnknownType(u16),
    /// A type id was registered twice.
    #[error("replicated type id {0} registered twice")]
    DuplicateTypeId(u16),
}

/// Accumulating MSB-first bit writer.
#[derive(Debug, Default, Clone)]
pub struct BitWriter {
    bytes: Vec<u8>,
    bit_count: usize,
}

impl BitWriter {
    /// An empty writer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Bits written so far.
    pub fn bit_len(&self) -> usize {
        self.bit_count
    }

    /// Writes one bit.
    pub fn write_bool(&mut self, value: bool) {
        if self.bit_count % 8 == 0 {
            self.bytes.push(0);
        }
        if value {
            let byte = self.bytes.len() - 1;
            self.bytes[byte] |= 1 << (7 - (self.bit_count % 8));
        }
        self.bit_count += 1;
    }

    /// Writes the low `bits` bits of `value` (0..=32), most significant bit first.
    pub fn write_u(&mut self, value: u32, bits: u32) {
        debug_assert!(bits <= 32);
        for shift in (0..bits).rev() {
            self.write_bool((value >> shift) & 1 == 1);
        }
    }

    /// Writes the low `bits` bits of `value` (0..=64), most significant bit first.
    pub fn write_u64(&mut self, value: u64, bits: u32) {
        debug_assert!(bits <= 64);
        if bits > 32 {
            self.write_u((value >> 32) as u32, bits - 32);
            self.write_u(value as u32, 32);
        } else {
            self.write_u(value as u32, bits);
        }
    }

    /// Writes a float quantized onto `bits` steps over `[min, max]` (clamped).
    pub fn write_f32_quantized(&mut self, value: f32, min: f32, max: f32, bits: u32) {
        debug_assert!(bits >= 1 && bits <= 32);
        let steps = ((1u64 << bits) - 1) as f64;
        let t = if max > min {
            ((f64::from(value) - f64::from(min)) / f64::from(max - min)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.write_u((t * steps).round() as u32, bits);
    }

    /// Writes a raw f32 (32 bits).
    pub fn write_f32(&mut self, value: f32) {
        self.write_u(value.to_bits(), 32);
    }

    /// Writes a quaternion as smallest-three: largest-component index (2 bits) plus the
    /// other three components quantized to 10 bits over ±1/√2.
    pub fn write_quat_smallest_three(&mut self, quat: Quat) {
        // q and -q are the same rotation; canonicalize so the largest component is
        // positive and the reader can reconstruct it as +sqrt(1 - sum of squares).
        let mut comps = [quat.x, quat.y, quat.z, quat.w];
        let largest = (0..4)
            .max_by(|&a, &b| {
                comps[a]
                    .abs()
                    .partial_cmp(&comps[b].abs())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .unwrap_or(3);
        if comps[largest] < 0.0 {
            comps.iter_mut().for_each(|c| *c = -*c);
        }
        self.write_u(largest as u32, 2);
        let bound = std::f32::consts::FRAC_1_SQRT_2;
        for (index, component) in comps.iter().enumerate() {
            if index != largest {
                self.write_f32_quantized(*component, -bound, bound, 10);
            }
        }
    }

    /// Writes a raw f32 quaternion (128 bits) — for components that need exactness.
    pub fn write_quat(&mut self, quat: Quat) {
        self.write_f32(quat.x);
        self.write_f32(quat.y);
        self.write_f32(quat.z);
        self.write_f32(quat.w);
    }

    /// Finishes the stream; the final partial byte is zero-padded in its low bits.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

/// MSB-first bit reader over a byte slice.
#[derive(Debug, Clone, Copy)]
pub struct BitReader<'a> {
    bytes: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    /// A reader over `bytes`.
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, bit_pos: 0 }
    }

    /// Bits consumed so far.
    pub fn bit_pos(&self) -> usize {
        self.bit_pos
    }

    /// True when every byte is consumed up to final-byte padding.
    pub fn is_finished(&self) -> bool {
        self.bit_pos.div_ceil(8) >= self.bytes.len()
    }

    /// Reads one bit.
    pub fn read_bool(&mut self) -> Result<bool, DecodeError> {
        let byte = self
            .bytes
            .get(self.bit_pos / 8)
            .ok_or(DecodeError::Truncated)?;
        let bit = (byte >> (7 - (self.bit_pos % 8))) & 1;
        self.bit_pos += 1;
        Ok(bit == 1)
    }

    /// Reads `bits` (0..=32) bits, most significant bit first.
    pub fn read_u(&mut self, bits: u32) -> Result<u32, DecodeError> {
        debug_assert!(bits <= 32);
        let mut value = 0u32;
        for _ in 0..bits {
            value = (value << 1) | u32::from(self.read_bool()?);
        }
        Ok(value)
    }

    /// Reads `bits` (0..=64) bits, most significant bit first.
    pub fn read_u64(&mut self, bits: u32) -> Result<u64, DecodeError> {
        debug_assert!(bits <= 64);
        if bits > 32 {
            let high = self.read_u(bits - 32)?;
            let low = self.read_u(32)?;
            Ok((u64::from(high) << 32) | u64::from(low))
        } else {
            Ok(u64::from(self.read_u(bits)?))
        }
    }

    /// Reads a float quantized onto `bits` steps over `[min, max]`.
    pub fn read_f32_quantized(
        &mut self,
        min: f32,
        max: f32,
        bits: u32,
    ) -> Result<f32, DecodeError> {
        let steps = ((1u64 << bits) - 1) as f64;
        let q = f64::from(self.read_u(bits)?);
        Ok((f64::from(min) + (q / steps) * f64::from(max - min)) as f32)
    }

    /// Reads a raw f32 (32 bits).
    pub fn read_f32(&mut self) -> Result<f32, DecodeError> {
        Ok(f32::from_bits(self.read_u(32)?))
    }

    /// Reads a smallest-three quaternion (see [`BitWriter::write_quat_smallest_three`]);
    /// the largest component is reconstructed non-negative (same rotation).
    pub fn read_quat_smallest_three(&mut self) -> Result<Quat, DecodeError> {
        let largest = self.read_u(2)? as usize;
        let bound = std::f32::consts::FRAC_1_SQRT_2;
        let mut comps = [0f32; 4];
        let mut sum_sq = 0f32;
        for (index, component) in comps.iter_mut().enumerate() {
            if index != largest {
                *component = self.read_f32_quantized(-bound, bound, 10)?;
                sum_sq += *component * *component;
            }
        }
        comps[largest] = (1.0 - sum_sq).max(0.0).sqrt();
        Ok(Quat::from_xyzw(comps[0], comps[1], comps[2], comps[3]).normalize())
    }

    /// Reads a raw f32 quaternion.
    pub fn read_quat(&mut self) -> Result<Quat, DecodeError> {
        Ok(Quat::from_xyzw(
            self.read_f32()?,
            self.read_f32()?,
            self.read_f32()?,
            self.read_f32()?,
        ))
    }

    /// Reads a 3-vector of raw f32s.
    pub fn read_vec3(&mut self) -> Result<Vec3, DecodeError> {
        Ok(Vec3::new(
            self.read_f32()?,
            self.read_f32()?,
            self.read_f32()?,
        ))
    }
}

impl BitWriter {
    /// Writes a raw f32 3-vector.
    pub fn write_vec3(&mut self, value: Vec3) {
        self.write_f32(value.x);
        self.write_f32(value.y);
        self.write_f32(value.z);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn bits_roundtrip_for_every_width() {
        for bits in 1..=32u32 {
            let value = if bits == 32 {
                0xDEAD_BEEF
            } else {
                (1u32 << bits) - 1
            };
            let mut w = BitWriter::new();
            w.write_u(value, bits);
            w.write_bool(true);
            let bytes = w.into_bytes();
            let mut r = BitReader::new(&bytes);
            assert_eq!(r.read_u(bits).unwrap(), value, "width {bits}");
            assert!(r.read_bool().unwrap());
            assert!(r.is_finished());
        }
    }

    #[test]
    fn quantized_floats_stay_within_half_a_step() {
        for value in [-2.0f32, -0.3, 0.0, 0.77, 1.0, 5.0] {
            let mut w = BitWriter::new();
            w.write_f32_quantized(value, -1.0, 1.0, 12);
            let bytes = w.into_bytes();
            let mut r = BitReader::new(&bytes);
            let got = r.read_f32_quantized(-1.0, 1.0, 12).unwrap();
            let clamped = value.clamp(-1.0, 1.0);
            let step = 2.0f32 / ((1 << 12) - 1) as f32;
            assert!(
                (got - clamped).abs() <= step / 2.0 + 1e-6,
                "{value} -> {got}"
            );
        }
    }

    #[test]
    fn smallest_three_quaternions_roundtrip_within_a_degree() {
        let mut seed = 0x1234_5678u32;
        let mut next = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0
        };
        for _ in 0..10_000 {
            let q = Quat::from_xyzw(next(), next(), next(), next()).normalize();
            let mut w = BitWriter::new();
            w.write_quat_smallest_three(q);
            let bytes = w.into_bytes();
            assert_eq!(bytes.len(), 4, "2 + 3*10 bits fits in 4 bytes");
            let mut r = BitReader::new(&bytes);
            let got = r.read_quat_smallest_three().unwrap();
            let angle = 2.0 * (q.dot(got).abs().clamp(0.0, 1.0)).acos();
            assert!(
                angle.to_degrees() < 1.0,
                "angle error {} deg for {q:?} -> {got:?}",
                angle.to_degrees()
            );
        }
    }

    #[test]
    fn truncated_streams_error_instead_of_panicking() {
        let mut r = BitReader::new(&[0xFF]);
        assert!(r.read_u(32).is_err());
        assert!(r.read_f32().is_err());
        assert!(r.read_quat_smallest_three().is_err());
    }
}
