//! Questions to the game world: entities by name or tag, positions, overlaps, values of other
//! entities, and navigation paths. Every answer is limited by the host (see `redox_script`).

use crate::host;

/// Id of an entity as scripts see it. It is not an ECS handle and is valid only as the host
/// reports it.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct EntityId(pub u32);

/// Views an `EntityId` slice as the raw `u32` slice the host boundary uses
/// (`EntityId` is `#[repr(transparent)]` over `u32`, so the layouts agree).
fn id_slice_mut(ids: &mut [EntityId]) -> &mut [u32] {
    // SAFETY: `EntityId` is repr(transparent) over `u32`; same size, alignment
    // and validity rules for every bit pattern.
    unsafe { core::slice::from_raw_parts_mut(ids.as_mut_ptr().cast::<u32>(), ids.len()) }
}

/// Id of the entity named `name`, or `None` when no entity has that name.
pub fn find_by_name(name: &str) -> Option<EntityId> {
    let id = host::find_by_name(name);
    u32::try_from(id).ok().map(EntityId)
}

/// Writes the ids of entities tagged `tag` into `out` and returns how many were written
/// (at most `out.len()`).
pub fn find_by_tag(tag: &str, out: &mut [EntityId]) -> usize {
    let written = host::find_by_tag(tag, id_slice_mut(out));
    usize::try_from(written).unwrap_or(0).min(out.len())
}

/// Position of entity `id`, or `None` when the entity has no position.
pub fn position_of(id: EntityId) -> Option<[f32; 3]> {
    let mut position = [0.0f32; 3];
    let found = host::position_of(id.0 as i32, &mut position);
    (found == 1).then_some(position)
}

/// First entity hit by the ray and the distance to it, or `None` on a miss.
pub fn raycast_entity(
    origin: [f32; 3],
    direction: [f32; 3],
    max_distance: f32,
) -> Option<(EntityId, f32)> {
    let mut hit = (0u32, 0.0f32);
    let found = host::raycast_entity(origin, direction, max_distance, &mut hit);
    (found == 1).then_some((EntityId(hit.0), hit.1))
}

/// Writes the ids of the entities whose position lies within `radius` of `center` into `out`
/// and returns how many were written.
pub fn overlap_sphere(center: [f32; 3], radius: f32, out: &mut [EntityId]) -> usize {
    let written = host::overlap_sphere(center, radius, id_slice_mut(out));
    usize::try_from(written).unwrap_or(0).min(out.len())
}

/// As [`overlap_sphere`], for an axis-aligned box given by its centre and half extents.
pub fn overlap_box(center: [f32; 3], half_extent: [f32; 3], out: &mut [EntityId]) -> usize {
    let written = host::overlap_box(center, half_extent, id_slice_mut(out));
    usize::try_from(written).unwrap_or(0).min(out.len())
}

/// Named value `key` of entity `id` (a field the entity publishes to scripts), or `None`.
pub fn get_value_of(id: EntityId, key: &str) -> Option<f32> {
    let mut value = 0.0f32;
    let found = host::get_value_of(id.0 as i32, key, &mut value);
    (found == 1).then_some(value)
}

/// Walkable path from `from` to `to` written into `out` as waypoints; returns the number of
/// waypoints (0 when there is no path or the host has no navigation data).
pub fn nav_path(from: [f32; 3], to: [f32; 3], out: &mut [[f32; 3]]) -> usize {
    let written = host::nav_path(from, to, out);
    usize::try_from(written).unwrap_or(0).min(out.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{fake_reset, fake_with};

    #[test]
    fn find_by_name_maps_negative_to_none() {
        fake_reset();
        assert_eq!(find_by_name("ghost"), None);
        fake_with(|h| {
            h.by_name.insert("hero".into(), 7);
        });
        assert_eq!(find_by_name("hero"), Some(EntityId(7)));
    }

    #[test]
    fn find_by_tag_clamps_to_the_output_slice() {
        fake_reset();
        fake_with(|h| {
            h.by_tag.insert("enemy".into(), vec![1, 2, 3]);
        });
        let mut out = [EntityId::default(); 2];
        let written = find_by_tag("enemy", &mut out);
        assert_eq!(written, 2);
        assert_eq!(out, [EntityId(1), EntityId(2)]);
        assert_eq!(find_by_tag("missing", &mut out), 0);
    }

    #[test]
    fn position_of_roundtrips_and_misses() {
        fake_reset();
        assert_eq!(position_of(EntityId(9)), None);
        fake_with(|h| {
            h.positions.insert(9, [1.0, 2.0, 3.0]);
        });
        assert_eq!(position_of(EntityId(9)), Some([1.0, 2.0, 3.0]));
    }

    #[test]
    fn raycast_entity_decodes_hit_and_miss() {
        fake_reset();
        assert_eq!(raycast_entity([0.0; 3], [0.0, 0.0, -1.0], 10.0), None);
        fake_with(|h| h.hit = Some((5, 2.5)));
        assert_eq!(
            raycast_entity([0.0; 3], [0.0, 0.0, -1.0], 10.0),
            Some((EntityId(5), 2.5))
        );
    }

    #[test]
    fn overlaps_write_ids_and_clamp() {
        fake_reset();
        fake_with(|h| {
            h.sphere = vec![10, 11, 12];
            h.box_ = vec![20];
        });
        let mut out = [EntityId::default(); 2];
        assert_eq!(overlap_sphere([0.0; 3], 1.0, &mut out), 2);
        assert_eq!(out, [EntityId(10), EntityId(11)]);
        assert_eq!(overlap_box([0.0; 3], [1.0; 3], &mut out), 1);
        assert_eq!(out[0], EntityId(20));
    }

    #[test]
    fn get_value_of_reads_named_values() {
        fake_reset();
        assert_eq!(get_value_of(EntityId(3), "hp"), None);
        fake_with(|h| {
            h.values.insert((3, "hp".into()), 75.0);
        });
        assert_eq!(get_value_of(EntityId(3), "hp"), Some(75.0));
        assert_eq!(get_value_of(EntityId(3), "mp"), None);
    }

    #[test]
    fn nav_path_writes_waypoints_and_clamps() {
        fake_reset();
        fake_with(|h| {
            h.nav = vec![[1.0, 0.0, 0.0], [2.0, 0.0, 0.0], [3.0, 0.0, 0.0]];
        });
        let mut out = [[0.0; 3]; 2];
        assert_eq!(nav_path([0.0; 3], [3.0, 0.0, 0.0], &mut out), 2);
        assert_eq!(out, [[1.0, 0.0, 0.0], [2.0, 0.0, 0.0]]);
    }
}
