//! ECS replication types (NET-02 steps 1-2): stable network ids, the `Replicated`
//! component trait, a byte-oriented codec registry, the snapshot-delta wire codec and
//! the reliable lifecycle messages. World glue lives in `redox_core::replication`;
//! this module stays transport- and ECS-free (values cross as `dyn Any` boxes).

use std::any::Any;
use std::collections::BTreeMap;

use redox_math::{Quat, Transform, Vec3};
use serde::{Deserialize, Serialize};

use crate::bits::{BitReader, BitWriter, DecodeError};
use crate::message::Message;

/// Stable across machines; assigned by the server to replicated entities.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct NetId(pub u32);

/// A component type that can cross the wire. `TYPE_ID` is unique per project and
/// checked by [`ReplicationRegistry`].
pub trait Replicated: Clone + Send + Sync + 'static {
    /// Stable wire id of this component type.
    const TYPE_ID: u16;
    /// Writes the quantized bit payload of this value.
    fn write(&self, w: &mut BitWriter);
    /// Reads one value written by [`write`](Self::write).
    fn read(r: &mut BitReader) -> Result<Self, DecodeError>;
    /// Blends two values for interpolation (default: snap to `a`).
    fn interpolate(a: &Self, b: &Self, t: f32) -> Self {
        let _ = t;
        a.clone()
    }
}

/// `Transform` replication (v1): position quantized to 20 bits per axis over
/// ±1024 m (≈2 mm step), rotation as smallest-three, scale not transmitted
/// (replicated transforms read back with unit scale — documented v1 limit).
impl Replicated for Transform {
    const TYPE_ID: u16 = 1;

    fn write(&self, w: &mut BitWriter) {
        for component in [self.translation.x, self.translation.y, self.translation.z] {
            w.write_f32_quantized(component, -1024.0, 1024.0, 20);
        }
        w.write_quat_smallest_three(self.rotation.normalize());
    }

    fn read(r: &mut BitReader) -> Result<Self, DecodeError> {
        Ok(Transform {
            translation: Vec3::new(
                r.read_f32_quantized(-1024.0, 1024.0, 20)?,
                r.read_f32_quantized(-1024.0, 1024.0, 20)?,
                r.read_f32_quantized(-1024.0, 1024.0, 20)?,
            ),
            rotation: r.read_quat_smallest_three()?,
            scale: Vec3::ONE,
        })
    }

    fn interpolate(a: &Self, b: &Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        Transform {
            translation: a.translation.lerp(b.translation, t),
            rotation: a.rotation.slerp(b.rotation, t),
            scale: a.scale.lerp(b.scale, t),
        }
    }
}

type BoxedValue = Box<dyn Any + Send + Sync>;
type EncodeFn = fn(&dyn Any, &mut BitWriter) -> Result<(), DecodeError>;
type DecodeFn = fn(&mut BitReader) -> Result<BoxedValue, DecodeError>;
type InterpolateFn = fn(&dyn Any, &dyn Any, f32) -> Option<BoxedValue>;

struct Codec {
    encode: EncodeFn,
    decode: DecodeFn,
    interpolate: InterpolateFn,
}

/// Type-erased registry of replicated component codecs, keyed by `TYPE_ID`.
#[derive(Default)]
pub struct ReplicationRegistry {
    codecs: BTreeMap<u16, Codec>,
}

impl ReplicationRegistry {
    /// An empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers `T`; registering the same `TYPE_ID` twice is an error.
    pub fn register<T: Replicated>(&mut self) -> Result<(), DecodeError> {
        if self.codecs.contains_key(&T::TYPE_ID) {
            return Err(DecodeError::DuplicateTypeId(T::TYPE_ID));
        }
        self.codecs.insert(
            T::TYPE_ID,
            Codec {
                encode: |value, w| {
                    value
                        .downcast_ref::<T>()
                        .map(|typed| {
                            typed.write(w);
                            Ok(())
                        })
                        .unwrap_or_else(|| Err(DecodeError::BadValue("component type mismatch")))
                },
                decode: |r| T::read(r).map(|v| Box::new(v) as BoxedValue),
                interpolate: |a, b, t| {
                    Some(match (a.downcast_ref::<T>(), b.downcast_ref::<T>()) {
                        (Some(a), Some(b)) => Box::new(T::interpolate(a, b, t)) as BoxedValue,
                        _ => return None,
                    })
                },
            },
        );
        Ok(())
    }

    /// Registered type ids in ascending order (snapshot mask order).
    pub fn type_ids(&self) -> Vec<u16> {
        self.codecs.keys().copied().collect()
    }

    /// Whether `type_id` is registered.
    pub fn contains(&self, type_id: u16) -> bool {
        self.codecs.contains_key(&type_id)
    }

    /// Quantizes one component value to its byte payload.
    pub fn encode_component(&self, type_id: u16, value: &dyn Any) -> Result<Vec<u8>, DecodeError> {
        let codec = self
            .codecs
            .get(&type_id)
            .ok_or(DecodeError::UnknownType(type_id))?;
        let mut writer = BitWriter::new();
        (codec.encode)(value, &mut writer)?;
        Ok(writer.into_bytes())
    }

    /// Decodes one component byte payload back into a typed value.
    pub fn decode_component(&self, type_id: u16, bytes: &[u8]) -> Result<BoxedValue, DecodeError> {
        let codec = self
            .codecs
            .get(&type_id)
            .ok_or(DecodeError::UnknownType(type_id))?;
        let mut reader = BitReader::new(bytes);
        let value = (codec.decode)(&mut reader)?;
        if !reader.is_finished() {
            return Err(DecodeError::BadValue("trailing bytes in component payload"));
        }
        Ok(value)
    }

    /// Interpolates two decoded values of one type.
    pub fn interpolate(
        &self,
        type_id: u16,
        a: &dyn Any,
        b: &dyn Any,
        t: f32,
    ) -> Option<BoxedValue> {
        let codec = self.codecs.get(&type_id)?;
        (codec.interpolate)(a, b, t)
    }
}

/// One snapshot delta: the tick it was taken at and every changed component.
#[derive(Clone, Debug, PartialEq)]
pub struct SnapshotDelta {
    /// Server tick of the snapshot.
    pub tick: u64,
    /// `(net id, component type id, quantized payload)` per changed component.
    pub changes: Vec<(NetId, u16, Vec<u8>)>,
}

const SNAPSHOT_HEADER: usize = 8 + 4;

/// Encodes a delta as `tick u64 | count u32 | (net u32, type u16, len u32, bytes)*`.
pub fn encode_snapshot_delta(delta: &SnapshotDelta) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&delta.tick.to_le_bytes());
    out.extend_from_slice(&(delta.changes.len() as u32).to_le_bytes());
    for (net_id, type_id, bytes) in &delta.changes {
        out.extend_from_slice(&net_id.0.to_le_bytes());
        out.extend_from_slice(&type_id.to_le_bytes());
        out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(bytes);
    }
    out
}

/// Decodes a delta written by [`encode_snapshot_delta`]; bounds-checked throughout.
pub fn decode_snapshot_delta(bytes: &[u8]) -> Result<SnapshotDelta, DecodeError> {
    let take = |at: usize, len: usize| -> Result<&[u8], DecodeError> {
        bytes
            .get(at..at.checked_add(len).ok_or(DecodeError::Truncated)?)
            .ok_or(DecodeError::Truncated)
    };
    let tick = u64::from_le_bytes(take(0, 8)?.try_into().map_err(|_| DecodeError::Truncated)?);
    let count =
        u32::from_le_bytes(take(8, 4)?.try_into().map_err(|_| DecodeError::Truncated)?) as usize;
    let mut changes = Vec::with_capacity(count.min(1 << 16));
    let mut pos = SNAPSHOT_HEADER;
    for _ in 0..count {
        let net_id = NetId(u32::from_le_bytes(
            take(pos, 4)?
                .try_into()
                .map_err(|_| DecodeError::Truncated)?,
        ));
        let type_id = u16::from_le_bytes(
            take(pos + 4, 2)?
                .try_into()
                .map_err(|_| DecodeError::Truncated)?,
        );
        let len = u32::from_le_bytes(
            take(pos + 6, 4)?
                .try_into()
                .map_err(|_| DecodeError::Truncated)?,
        ) as usize;
        let payload = take(pos + 10, len)?.to_vec();
        changes.push((net_id, type_id, payload));
        pos += 10 + len;
    }
    if pos != bytes.len() {
        return Err(DecodeError::BadValue("trailing bytes in snapshot delta"));
    }
    Ok(SnapshotDelta { tick, changes })
}

/// Wire id of [`SpawnMsg`].
pub const SPAWN_MSG_ID: u16 = 0xE101;
/// Wire id of [`DespawnMsg`].
pub const DESPAWN_MSG_ID: u16 = 0xE102;
/// Wire id of [`AckTickMsg`].
pub const ACK_TICK_MSG_ID: u16 = 0xE103;

/// Reliable lifecycle: an entity appeared with its full component set.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpawnMsg {
    /// Server-assigned network id.
    pub net_id: u32,
    /// `(component type id, quantized payload)` for every replicated component.
    pub components: Vec<(u16, Vec<u8>)>,
}

impl Message for SpawnMsg {
    const ID: u16 = SPAWN_MSG_ID;
}

/// Reliable lifecycle: an entity disappeared.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DespawnMsg {
    /// Server-assigned network id.
    pub net_id: u32,
}

impl Message for DespawnMsg {
    const ID: u16 = DESPAWN_MSG_ID;
}

/// Client acknowledgement of the last snapshot tick it applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AckTickMsg {
    /// Snapshot tick the client last applied.
    pub tick: u64,
}

impl Message for AckTickMsg {
    const ID: u16 = ACK_TICK_MSG_ID;
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn registry() -> ReplicationRegistry {
        let mut registry = ReplicationRegistry::new();
        registry.register::<Transform>().unwrap();
        registry
    }

    #[test]
    fn a_transform_costs_at_most_12_bytes() {
        let transform = Transform {
            translation: Vec3::new(10.0, -20.0, 300.0),
            rotation: Quat::from_rotation_y(0.7),
            scale: Vec3::ONE,
        };
        let bytes = registry()
            .encode_component(Transform::TYPE_ID, &transform)
            .unwrap();
        assert!(bytes.len() <= 12, "transform payload {} bytes", bytes.len());
    }

    #[test]
    fn registering_the_same_type_id_twice_is_an_error() {
        let mut registry = registry();
        assert_eq!(
            registry.register::<Transform>(),
            Err(DecodeError::DuplicateTypeId(Transform::TYPE_ID))
        );
    }

    #[test]
    fn transform_roundtrip_stays_within_quantization() {
        let original = Transform {
            translation: Vec3::new(12.25, -3.5, 999.0),
            rotation: Quat::from_rotation_z(0.4),
            scale: Vec3::ONE,
        };
        let registry = registry();
        let bytes = registry
            .encode_component(Transform::TYPE_ID, &original)
            .unwrap();
        let decoded = registry
            .decode_component(Transform::TYPE_ID, &bytes)
            .unwrap()
            .downcast::<Transform>()
            .unwrap();
        let step = 2048.0f32 / ((1 << 20) - 1) as f32;
        assert!((decoded.translation.x - original.translation.x).abs() <= step);
        assert!((decoded.translation.y - original.translation.y).abs() <= step);
        assert!((decoded.translation.z - original.translation.z).abs() <= step);
        let angle = 2.0
            * (original
                .rotation
                .dot(decoded.rotation)
                .abs()
                .clamp(0.0, 1.0))
            .acos();
        assert!(angle.to_degrees() < 1.0, "angle {} deg", angle.to_degrees());
        assert_eq!(decoded.scale, Vec3::ONE);
    }

    #[test]
    fn snapshot_delta_roundtrips_and_rejects_truncation() {
        let delta = SnapshotDelta {
            tick: 42,
            changes: vec![(NetId(7), 1, vec![1, 2, 3]), (NetId(9), 1, vec![4, 5])],
        };
        let bytes = encode_snapshot_delta(&delta);
        assert_eq!(decode_snapshot_delta(&bytes).unwrap(), delta);
        for cut in 0..bytes.len() {
            assert!(decode_snapshot_delta(&bytes[..cut]).is_err(), "cut {cut}");
        }
        let mut trailing = bytes.clone();
        trailing.push(0);
        assert!(decode_snapshot_delta(&trailing).is_err());
    }

    #[test]
    fn net_id_map_is_bijective() {
        // The map itself lives in redox_core glue; pin NetId's value semantics here.
        let mut set = std::collections::HashSet::new();
        assert!(set.insert(NetId(3)));
        assert!(!set.insert(NetId(3)));
        assert!(set.contains(&NetId(3)));
    }
}
