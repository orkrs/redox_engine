//! Prefab v1 snapshots (F4-10).
//!
//! A [`Prefab`] is a frozen copy of an entity subtree: every archetype
//! component of every node, plus the hierarchy shape. Instantiating spawns
//! fresh entities with cloned components and rebuilds parent/child links
//! with [`set_parent`](crate::hierarchy::set_parent). There is deliberately
//! no live `IsA` link in v1 — instances are fully independent copies
//! (mutating one never affects the prefab or sibling instances).
//!
//! Cloning is opt-in per type: call [`World::register_cloneable`] for every
//! component type the prefab contains. The stored glue turns `&T` into an
//! owned byte copy of a `Clone::clone` result. Spawn applies the glue again
//! to the snapshot bytes, so every instance owns independent storage (no
//! shared heap pointers with the snapshot — heap-owning components like
//! `String` are safe).
//!
//! Captured components are archetype components only. Sparse components are
//! not captured (documented limitation), and the structural
//! [`Parent`](crate::hierarchy::Parent)/[`Children`](crate::hierarchy::Children)
//! components are excluded and rebuilt from the tree shape on spawn.

use crate::component::{Component, ComponentInfo};
use crate::entity::Entity;
use crate::hierarchy::{Children, Parent};
use crate::observers::ObsKind;
use crate::world::World;
use std::any::TypeId;
use std::fmt;

/// Type-erased clone glue: reads a live `T` at the pointer and returns the
/// bytes of an owned clone (exactly `size_of::<T>()` bytes).
///
/// # Safety
/// `ptr` must point to a live, properly aligned `T` that stays valid for the
/// call and is not mutated concurrently.
pub(crate) type CloneGlueFn = unsafe fn(*const u8) -> Vec<u8>;

/// Clones `*ptr` (`T: Clone`) and copies the clone's bytes into a fresh
/// allocation; the clone value itself is forgotten (ownership of its bytes
/// moves into the returned vec, whose eventual drop runs `T`'s destructor
/// through the column drop glue).
///
/// # Safety
/// Same contract as [`CloneGlueFn`].
unsafe fn clone_to_bytes<T: Clone>(ptr: *const u8) -> Vec<u8> {
    // SAFETY: caller guarantees `ptr` points to a live, aligned `T` (see the
    // `# Safety` contract above); the clone is immediately wrapped in
    // `ManuallyDrop` so it is never dropped normally.
    let value = std::mem::ManuallyDrop::new(unsafe { &*ptr.cast::<T>() }.clone());
    let size = std::mem::size_of::<T>();
    let mut bytes = Vec::with_capacity(size);
    // SAFETY: `value` is a live `T` that outlives the copy and is never
    // dropped normally (ManuallyDrop); the destination has capacity for
    // `size` bytes. For ZSTs both pointers are valid for zero bytes.
    unsafe {
        std::ptr::copy_nonoverlapping((&*value as *const T).cast::<u8>(), bytes.as_mut_ptr(), size);
        bytes.set_len(size);
    }
    bytes
}

/// Drops cloned `T` bytes exactly once via the component's drop glue.
fn drop_cloned_bytes(info: ComponentInfo, bytes: &mut [u8]) {
    if let Some(drop_fn) = info.drop_fn {
        let ptr = if info.size == 0 {
            std::ptr::without_provenance_mut(info.align)
        } else {
            bytes.as_mut_ptr()
        };
        // SAFETY: `bytes` holds a live cloned `T` built by `clone_to_bytes`
        // (length == size) whose ownership has not moved elsewhere; the
        // pointer is aligned (data allocation, or provenance at `align` for
        // ZSTs). Dropped exactly once here.
        unsafe { drop_fn(ptr) };
    }
}

/// Pointer to a component's bytes with correct alignment for ZSTs.
fn bytes_ptr(info: ComponentInfo, bytes: &[u8]) -> *const u8 {
    if info.size == 0 {
        std::ptr::without_provenance_mut(info.align)
    } else {
        bytes.as_ptr()
    }
}

/// One captured component: metadata plus owned clone bytes.
struct PrefabComponent {
    info: ComponentInfo,
    bytes: Vec<u8>,
}

impl Drop for PrefabComponent {
    fn drop(&mut self) {
        drop_cloned_bytes(self.info, &mut self.bytes);
    }
}

/// One node of the captured tree.
struct PrefabNode {
    components: Vec<PrefabComponent>,
    children: Vec<PrefabNode>,
}

/// A frozen entity subtree (see module docs). Spawn any number of
/// independent instances with [`World::spawn_prefab`].
pub struct Prefab {
    root: PrefabNode,
}

impl Prefab {
    /// Total number of entity nodes in the captured tree.
    pub fn entity_count(&self) -> usize {
        fn count(node: &PrefabNode) -> usize {
            1 + node.children.iter().map(count).sum::<usize>()
        }
        count(&self.root)
    }
}

impl fmt::Debug for Prefab {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Prefab")
            .field("entity_count", &self.entity_count())
            .finish()
    }
}

/// Capture failure: components without registered clone glue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrefabCaptureError {
    /// TypeIds of archetype components that were never registered with
    /// [`World::register_cloneable`] (deduplicated, in encounter order).
    pub missing: Vec<TypeId>,
}

impl fmt::Display for PrefabCaptureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "prefab capture: {} component type(s) lack clone glue (call register_cloneable): {:?}",
            self.missing.len(),
            self.missing
        )
    }
}

impl std::error::Error for PrefabCaptureError {}

impl World {
    /// Registers clone glue for component `T` so prefabs can capture it.
    /// Returns `false` when `T` was already registered.
    pub fn register_cloneable<T: Component + Clone>(&mut self) -> bool {
        let type_id = TypeId::of::<T>();
        if self.cloneables.contains_key(&type_id) {
            return false;
        }
        self.cloneables.insert(type_id, clone_to_bytes::<T>);
        true
    }

    /// Whether clone glue is registered for `T`.
    pub fn is_cloneable<T: Component>(&self) -> bool {
        self.cloneables.contains_key(&TypeId::of::<T>())
    }

    /// Captures the subtree rooted at `root` (following
    /// [`Children`](crate::hierarchy::Children)) into a [`Prefab`].
    ///
    /// Fails listing every archetype component type in the subtree that was
    /// never registered with [`World::register_cloneable`]. Sparse
    /// components are skipped; `Parent`/`Children` are structural and
    /// rebuilt on spawn.
    pub fn capture_prefab(&self, root: Entity) -> Result<Prefab, PrefabCaptureError> {
        let mut missing: Vec<TypeId> = Vec::new();
        let node = self.capture_node(root, &mut missing);
        if !missing.is_empty() {
            return Err(PrefabCaptureError { missing });
        }
        Ok(Prefab { root: node })
    }

    fn capture_node(&self, entity: Entity, missing: &mut Vec<TypeId>) -> PrefabNode {
        let mut components = Vec::new();
        if let Some(&(arch_idx, row)) = self.entity_locations.get(&entity) {
            let arch = &self.archetypes[arch_idx];
            for info in &arch.component_infos {
                if info.type_id == TypeId::of::<Parent>()
                    || info.type_id == TypeId::of::<Children>()
                {
                    continue;
                }
                let Some(glue) = self.cloneables.get(&info.type_id).copied() else {
                    if !missing.contains(&info.type_id) {
                        missing.push(info.type_id);
                    }
                    continue;
                };
                // SAFETY: `row` is the entity's live row in this archetype and
                // the column for `info.type_id` exists by construction.
                let ptr = unsafe {
                    arch.table
                        .get_component_ptr(info.type_id, row)
                        .expect("archetype column for its own component info")
                };
                // SAFETY: `ptr` addresses a live `T` for the duration of the
                // call; capture takes `&World`, so nothing mutates it.
                let bytes = unsafe { glue(ptr) };
                debug_assert_eq!(bytes.len(), info.size, "clone glue byte count");
                components.push(PrefabComponent { info: *info, bytes });
            }
        }

        let mut children = Vec::new();
        if let Some(kids) = self.get_component::<Children>(entity) {
            let kid_list: Vec<Entity> = kids.list.iter().copied().collect();
            for kid in kid_list {
                children.push(self.capture_node(kid, missing));
            }
        }

        PrefabNode {
            components,
            children,
        }
    }

    /// Spawns a fresh independent copy of `prefab`'s subtree and returns the
    /// new root entity. Every instance gets fresh clones of the captured
    /// bytes; the prefab itself is unchanged and reusable.
    ///
    /// # Panics
    /// Panics if a captured component type has since been registered as
    /// sparse (sparse types must never enter archetypes).
    pub fn spawn_prefab(&mut self, prefab: &Prefab) -> Entity {
        self.spawn_prefab_node(&prefab.root)
    }

    fn spawn_prefab_node(&mut self, node: &PrefabNode) -> Entity {
        let entity = self.spawn();
        self.spawn_prefab_components(entity, node);
        for child in &node.children {
            let child_entity = self.spawn_prefab_node(child);
            crate::hierarchy::set_parent(self, child_entity, entity);
        }
        entity
    }

    /// Type-erased analog of `spawn_bundle_at_inner` + hooks/observers:
    /// creates the archetype for all captured infos, then pushes one fresh
    /// clone per component.
    fn spawn_prefab_components(&mut self, entity: Entity, node: &PrefabNode) {
        let infos: Vec<ComponentInfo> = node.components.iter().map(|c| c.info).collect();
        for info in &infos {
            assert!(
                !self.sparse_stores.contains_key(&info.type_id),
                "spawn_prefab: {:?} is registered as sparse; prefab components must live in archetypes",
                info.type_id
            );
        }
        // Resolve glue + source pointers before borrowing archetypes mutably;
        // the prefab is immutable for the whole spawn, so pointers stay valid.
        let plan: Vec<(ComponentInfo, CloneGlueFn, *const u8)> =
            node.components
                .iter()
                .map(|comp| {
                    let glue = self.cloneables.get(&comp.info.type_id).copied().expect(
                        "component was cloneable at capture time and glue is never removed",
                    );
                    (comp.info, glue, bytes_ptr(comp.info, &comp.bytes))
                })
                .collect();

        let tick = self.next_tick();
        let target = self.find_or_create_archetype(infos);

        // SAFETY: `target` was created from the plan's infos, so its table has
        // a column per component. `push_entity` is immediately followed by
        // exactly one `push_component_raw` per plan entry. Each push memcpy's
        // the bytes of a fresh clone into the column — ownership of the value
        // moves to the column (it is now the sole owner, exactly like
        // `Bundle::push_into` + `mem::forget`). The local `fresh` vec is then
        // dropped as a plain byte buffer: `Vec<u8>` never runs `T`'s
        // destructor, and no drop glue is invoked on it, so nothing is
        // dropped twice. The prefab's snapshot bytes are a separate clone and
        // stay owned by the prefab.
        unsafe {
            let arch = &mut self.archetypes[target];
            arch.table.push_entity(entity);
            for (info, glue, src) in &plan {
                // SAFETY: `src` addresses the prefab's captured clone bytes,
                // which outlive this call; the glue's contract is satisfied.
                let fresh = glue(*src);
                arch.table
                    .push_component_raw(info.type_id, bytes_ptr(*info, &fresh), tick);
            }
        }

        let row = self.archetypes[target].table.row_count() - 1;
        self.entity_locations.insert(entity, (target, row));

        if !self.on_add_hooks.is_empty() {
            for info in &plan {
                self.run_hooks(true, info.0.type_id, entity);
            }
        }
        if !self.observers.is_empty() {
            for info in &plan {
                self.enqueue_observer(info.0.type_id, ObsKind::Added, entity);
            }
        }
        self.flush_observers();
    }
}
