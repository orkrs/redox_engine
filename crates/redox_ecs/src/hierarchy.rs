use std::collections::{HashMap, HashSet, VecDeque};

use smallvec::SmallVec;

use crate::entity::Entity;
use crate::query::filter::{Changed, Without};
use crate::world::World;
use redox_math::{GlobalTransform, Mat4, Transform};

/// Component added to an entity to point to its parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parent(pub Entity);

/// Component added to an entity to track its children.
#[derive(Debug, Clone)]
pub struct Children {
    /// Child entities in insertion order.
    pub list: SmallVec<[Entity; 8]>,
}

impl Children {
    /// Creates an empty children list.
    pub fn new() -> Self {
        Self {
            list: SmallVec::new(),
        }
    }
}

impl Default for Children {
    fn default() -> Self {
        Self::new()
    }
}

/// Attaches `child` under `parent`, updating both [`Parent`] and [`Children`].
///
/// Refuses (leaves the hierarchy unchanged) when either side is dead, when
/// `child == parent`, or when the new parent is a descendant of `child`
/// (which would close a cycle).
pub fn set_parent(world: &mut World, child: Entity, parent: Entity) {
    if child == parent || !world.is_alive(child) || !world.is_alive(parent) {
        return;
    }
    // Cycle check: walk up from the new parent; meeting `child` would loop.
    let mut seen = HashSet::new();
    let mut cursor = parent;
    loop {
        if cursor == child {
            return;
        }
        if !seen.insert(cursor) {
            break;
        }
        match world.get_component::<Parent>(cursor).copied() {
            Some(Parent(p)) => cursor = p,
            None => break,
        }
    }
    if let Some(Parent(old)) = world.get_component::<Parent>(child).copied() {
        if old == parent {
            return;
        }
        remove_from_children_list(world, old, child);
    }
    world.add_component(child, Parent(parent));
    // Mutate the existing Children list in place (ECS-13): cloning the whole
    // list per reparent cost O(children) allocations for wide parents.
    match world.get_component_mut::<Children>(parent) {
        Some(kids) => {
            if !kids.list.contains(&child) {
                kids.list.push(child);
            }
        }
        None => world.add_component(
            parent,
            Children {
                list: std::iter::once(child).collect(),
            },
        ),
    }
}

fn remove_from_children_list(world: &mut World, parent: Entity, child: Entity) {
    if let Some(kids) = world.get_component_mut::<Children>(parent) {
        kids.list.retain(|e| *e != child);
    }
}

/// Detaches `entity`'s children (removing their [`Parent`] and invalidating
/// their [`GlobalTransform`]) and unlinks `entity` from its own parent's
/// [`Children`] list. Called by `World::despawn` so a despawned parent never
/// leaves children pointing at a dead entity with a stale global pose.
pub(crate) fn detach_children(world: &mut World, entity: Entity) {
    let children: Vec<Entity> = world
        .get_component::<Children>(entity)
        .map(|kids| kids.list.iter().copied().collect())
        .unwrap_or_default();
    for child in children {
        if world.get_component::<Parent>(child) == Some(&Parent(entity)) {
            world.remove_component::<Parent>(child);
            world.remove_component::<GlobalTransform>(child);
        }
    }
    if let Some(Parent(parent)) = world.get_component::<Parent>(entity).copied() {
        remove_from_children_list(world, parent, entity);
    }
}

use std::cell::RefCell;

struct HierarchyScratch {
    dirty: HashSet<Entity>,
    flood: VecDeque<Entity>,
    dirties: Vec<Entity>,
    cache: HashMap<Entity, Mat4>,
    visiting: HashSet<Entity>,
}

thread_local! {
    static HIERARCHY_SCRATCH: RefCell<HierarchyScratch> = RefCell::new(HierarchyScratch {
        dirty: HashSet::with_capacity(128),
        flood: VecDeque::with_capacity(128),
        dirties: Vec::with_capacity(128),
        cache: HashMap::with_capacity(128),
        visiting: HashSet::with_capacity(64),
    });
}

/// Writes [`GlobalTransform`] = parent_global × local [`Transform`].
///
/// Walks dirty subtrees (`Changed<Transform>` / `Changed<Parent>` / missing global)
/// using preallocated scratch buffers without heap allocations in the frame loop.
pub fn transform_hierarchy_system(world: &mut World) {
    HIERARCHY_SCRATCH.with(|scratch| {
        let mut s = scratch.borrow_mut();
        let HierarchyScratch {
            dirty,
            flood,
            dirties,
            cache,
            visiting,
        } = &mut *s;

        dirty.clear();
        flood.clear();
        dirties.clear();
        cache.clear();
        visiting.clear();

        // Entities with a Transform but no GlobalTransform yet are dirty by
        // definition — a targeted Without-filter query instead of scanning
        // every Transform in the world each frame (ECS-10/11).
        for (e, _) in world
            .query_filtered::<(Entity, &Transform), Without<GlobalTransform>>()
            .iter(world)
        {
            dirty.insert(e);
        }

        for e in world
            .query_filtered::<Entity, Changed<Transform>>()
            .iter(world)
        {
            dirty.insert(e);
        }
        for e in world
            .query_filtered::<Entity, Changed<Parent>>()
            .iter(world)
        {
            dirty.insert(e);
        }

        if dirty.is_empty() {
            return;
        }

        flood.extend(dirty.iter().copied());
        while let Some(e) = flood.pop_front() {
            if let Some(children) = world.get_component::<Children>(e) {
                for &child in &children.list {
                    if dirty.insert(child) {
                        flood.push_back(child);
                    }
                }
            }
        }

        dirties.extend(dirty.iter().copied());
        for &e in dirties.iter() {
            let mat = compose_global(world, e, cache, visiting);
            match world.get_component_mut::<GlobalTransform>(e) {
                Some(g) => g.matrix = mat,
                None => world.add_component(e, GlobalTransform::from_matrix(mat)),
            }
        }
    });
}

fn compose_global(
    world: &World,
    entity: Entity,
    cache: &mut HashMap<Entity, Mat4>,
    visiting: &mut HashSet<Entity>,
) -> Mat4 {
    // Iterative post-order walk (ECS-12): collect the ancestor chain down to
    // a cached/root/cyclic node, then unwind it applying locals — no
    // recursion depth limit for deep hierarchies.
    if let Some(m) = cache.get(&entity) {
        return *m;
    }
    let local = |e: Entity| {
        world
            .get_component::<Transform>(e)
            .map(|t| t.matrix())
            .unwrap_or(Mat4::IDENTITY)
    };
    let mut chain: Vec<Entity> = Vec::new();
    let mut cur = entity;
    let mut acc: Mat4;
    // `acc` starts as the matrix of the first node *above* the chain (cached
    // ancestor) or of the chain's top node itself (root/cycle).
    let mut top_in_chain = false;
    loop {
        if let Some(m) = cache.get(&cur) {
            acc = *m;
            break;
        }
        if visiting.contains(&cur) {
            acc = local(cur);
            chain.push(cur);
            top_in_chain = true;
            break;
        }
        visiting.insert(cur);
        chain.push(cur);
        match world.get_component::<Parent>(cur).copied() {
            Some(Parent(parent)) => cur = parent,
            None => {
                acc = local(cur);
                top_in_chain = true;
                break;
            }
        }
    }
    let mut nodes = chain.iter().rev();
    if top_in_chain {
        nodes.next(); // the top node's local is already in `acc`
    }
    for node in nodes {
        acc = acc * local(*node);
        cache.insert(*node, acc);
    }
    for node in &chain {
        visiting.remove(node);
    }
    acc
}

#[cfg(test)]
mod tests {
    use super::*;
    use redox_math::Vec3;

    #[test]
    fn child_follows_parent() {
        let mut world = World::new();
        world.begin_frame();
        let parent = world.spawn();
        let child = world.spawn();
        world.add_component(
            parent,
            Transform::from_translation(Vec3::new(10.0, 0.0, 0.0)),
        );
        world.add_component(child, Transform::from_translation(Vec3::new(1.0, 0.0, 0.0)));
        set_parent(&mut world, child, parent);

        transform_hierarchy_system(&mut world);
        let g = world.get_component::<GlobalTransform>(child).unwrap();
        let t = g.translation();
        assert!((t.x - 11.0).abs() < 1e-4, "got {t:?}");

        world.begin_frame();
        world
            .get_component_mut::<Transform>(parent)
            .unwrap()
            .translation
            .x = 20.0;
        transform_hierarchy_system(&mut world);
        let t = world
            .get_component::<GlobalTransform>(child)
            .unwrap()
            .translation();
        assert!((t.x - 21.0).abs() < 1e-4, "got {t:?}");
    }

    #[test]
    fn despawning_a_parent_detaches_children_and_recomputes_globals() {
        let mut world = World::new();
        world.begin_frame();
        let parent = world.spawn();
        let child = world.spawn();
        world.add_component(
            parent,
            Transform::from_translation(Vec3::new(5.0, 0.0, 0.0)),
        );
        world.add_component(child, Transform::from_translation(Vec3::new(1.0, 0.0, 0.0)));
        set_parent(&mut world, child, parent);
        transform_hierarchy_system(&mut world);
        let t = world.get_component::<GlobalTransform>(child).unwrap().translation();
        assert!((t.x - 6.0).abs() < 1e-4, "global before despawn: {t:?}");

        world.begin_frame();
        world.despawn(parent);
        assert!(
            world.get_component::<Parent>(child).is_none(),
            "child must not keep a Parent pointing at a dead entity"
        );

        world.begin_frame();
        transform_hierarchy_system(&mut world);
        let t = world.get_component::<GlobalTransform>(child).unwrap().translation();
        assert!((t.x - 1.0).abs() < 1e-4, "global after detach: {t:?}");
    }

    #[test]
    fn cyclic_parent_is_rejected() {
        let mut world = World::new();
        let parent = world.spawn();
        let child = world.spawn();
        set_parent(&mut world, child, parent);
        set_parent(&mut world, parent, child);
        assert!(
            world.get_component::<Parent>(parent).is_none(),
            "closing a parent cycle must be refused"
        );
        assert_eq!(
            world.get_component::<Parent>(child).copied(),
            Some(Parent(parent))
        );
    }

    #[test]
    fn adding_a_component_does_not_mark_existing_components_changed() {
        let mut world = World::new();
        world.begin_frame();
        let e = world.spawn();
        world.add_component(e, Transform::IDENTITY);
        world.begin_frame();

        let parent = world.spawn();
        set_parent(&mut world, e, parent);

        let changed_transform: Vec<Entity> = world
            .query_filtered::<Entity, Changed<Transform>>()
            .iter(&world)
            .collect();
        assert!(
            changed_transform.is_empty(),
            "adding Parent must not rewrite Transform ticks: {changed_transform:?}"
        );
        let changed_parent: Vec<Entity> = world
            .query_filtered::<Entity, Changed<Parent>>()
            .iter(&world)
            .collect();
        assert_eq!(changed_parent, vec![e]);
    }
}
