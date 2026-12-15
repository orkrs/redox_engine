//! Runtime entity search by name or GUID during PIE.

use redox_ecs::{Entity, World};
use redox_scene::{Name, components::EntityGuid};

/// Match criteria for the runtime inspector search box.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RuntimeSearchQuery {
    /// Lowercase needle matched against entity names and GUID strings.
    pub text: String,
}

/// One hit in the runtime search list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeSearchHit {
    /// ECS entity.
    pub entity: Entity,
    /// Display name, if any.
    pub name: Option<String>,
    /// Stable GUID string, if any.
    pub guid: Option<String>,
}

/// Searches `world` for entities matching `query`.
///
/// Allocation-light (DEBUG-01): names are compared case-insensitively in
/// place (no lowercase copy per entity), GUID hex is matched nibble-wise
/// without formatting, and results are capped at `MAX_SEARCH_HITS`.
pub fn search_runtime_entities(world: &World, query: &RuntimeSearchQuery) -> Vec<RuntimeSearchHit> {
    let needle = query.text.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    for entity in world.all_entities() {
        if hits.len() >= MAX_SEARCH_HITS {
            break;
        }
        let name_ref = world.get_component::<Name>(entity).map(|n| n.0.as_str());
        let name_hit = name_ref.is_some_and(|n| contains_ignore_case(n, &needle));
        let guid_hit = !name_hit
            && world
                .get_component::<EntityGuid>(entity)
                .is_some_and(|g| guid_contains(g.0, &needle));
        if name_hit || guid_hit {
            hits.push(RuntimeSearchHit {
                entity,
                name: name_ref.map(str::to_string),
                guid: world
                    .get_component::<EntityGuid>(entity)
                    .map(|g| format!("{:032x}", g.0)),
            });
        }
    }
    hits
}

/// Cap on search hits returned for one query.
pub const MAX_SEARCH_HITS: usize = 200;

/// Case-insensitive substring test without allocating a lowercase copy of
/// the haystack (`needle` must already be ASCII-lowercase).
fn contains_ignore_case(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    let mut starts = haystack.char_indices().peekable();
    while let Some((start, _)) = starts.next() {
        let mut it = haystack[start..].chars();
        if needle
            .chars()
            .all(|nc| it.next().is_some_and(|hc| hc.eq_ignore_ascii_case(&nc)))
        {
            return true;
        }
    }
    false
}

/// Whether the 32-digit lowercase hex form of `guid` contains `needle`
/// (already lowercase), computed nibble by nibble without formatting.
fn guid_contains(guid: u128, needle: &str) -> bool {
    let needle = needle.as_bytes();
    if needle.is_empty() || needle.len() > 32 {
        return false;
    }
    let digit = |pos: usize| -> u8 {
        let shift = 124 - 4 * pos as u32;
        let nibble = ((guid >> shift) & 0xF) as u8;
        if nibble < 10 {
            b'0' + nibble
        } else {
            b'a' + nibble - 10
        }
    };
    (0..=(32 - needle.len())).any(|start| {
        (0..needle.len()).all(|i| digit(start + i) == needle[i])
    })
}

/// Viewport overlay flag: highlight this entity during PIE (consumed by B3 integrator).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RuntimeInspectorHighlight {
    /// Entity to outline in the viewport; `None` clears the highlight.
    pub entity: Option<Entity>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use redox_scene::components::EntityGuid;

    #[test]
    fn search_finds_name_and_guid_without_ui() {
        let mut world = World::new();
        let e = world.spawn();
        world.add_component(e, Name("Hero".into()));
        world.add_component(e, EntityGuid(0xabc));
        let hits = search_runtime_entities(
            &world,
            &RuntimeSearchQuery {
                text: "hero".into(),
            },
        );
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].entity, e);

        let guid_hits = search_runtime_entities(
            &world,
            &RuntimeSearchQuery {
                text: "00000000000000000000000000000abc".into(),
            },
        );
        assert_eq!(guid_hits.len(), 1);
    }
}
