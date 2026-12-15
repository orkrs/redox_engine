use crossbeam_queue::SegQueue;
use parking_lot::RwLock;
use std::sync::atomic::{AtomicU32, Ordering};

/// A unique identifier for an entity.
///
/// Combines an index and a generation to detect stale references.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Entity {
    pub(crate) id: u32,
    pub(crate) generation: u32,
}

impl Entity {
    /// Returns the raw index of the entity.
    #[inline]
    pub fn id(&self) -> u32 {
        self.id
    }

    /// Returns the generation of the entity.
    #[inline]
    pub fn generation(&self) -> u32 {
        self.generation
    }

    /// Create entity from raw parts (for editor picking).
    #[inline]
    pub fn from_raw(id: u32, generation: u32) -> Self {
        Self { id, generation }
    }
}

/// Allocator for entity IDs with generation counters.
///
/// Uses a lock-free queue for free IDs and a generation vector protected by `RwLock`.
pub struct EntityAllocator {
    generations: RwLock<Vec<u32>>,
    /// Occupancy per slot, parallel to `generations` (ECS-01): a slot whose
    /// generation matches but that was never (re)allocated is not alive.
    /// `Entity::from_raw` can fabricate the current generation of a free slot;
    /// without this flag `is_alive` would wrongly confirm it.
    alive: RwLock<Vec<bool>>,
    free_ids: SegQueue<u32>,
    next_id: AtomicU32,
}

impl EntityAllocator {
    /// Creates a new entity allocator.
    pub fn new() -> Self {
        Self {
            generations: RwLock::new(Vec::with_capacity(1024)),
            alive: RwLock::new(Vec::with_capacity(1024)),
            free_ids: SegQueue::new(),
            next_id: AtomicU32::new(0),
        }
    }

    /// Allocates a new unique entity.
    pub fn allocate(&self) -> Entity {
        let id = if let Some(free_id) = self.free_ids.pop() {
            free_id
        } else {
            self.next_id.fetch_add(1, Ordering::Relaxed)
        };

        // One read-lock hold for the size check + generation read (ECS-03);
        // the write lock is taken only when the vectors must grow.
        let generation = {
            let gens = self.generations.read();
            if (id as usize) < gens.len() {
                gens[id as usize]
            } else {
                drop(gens);
                let mut gens_mut = self.generations.write();
                gens_mut.resize((id as usize) + 1, 0);
                gens_mut[id as usize]
            }
        };

        {
            let mut alive = self.alive.write();
            if (id as usize) >= alive.len() {
                alive.resize((id as usize) + 1, false);
            }
            alive[id as usize] = true;
        }

        Entity { id, generation }
    }

    /// Whether `entity` is currently allocated: generation matches *and* the
    /// slot is occupied (ECS-01). Fabricated handles via
    /// [`Entity::from_raw`] for free slots return `false`.
    pub fn is_alive(&self, entity: Entity) -> bool {
        let gens = self.generations.read();
        let alive = self.alive.read();
        alive
            .get(entity.id as usize)
            .copied()
            .unwrap_or(false)
            && gens
                .get(entity.id as usize)
                .is_some_and(|g| *g == entity.generation)
    }

    /// Deallocates an entity, allowing its ID to be reused.
    ///
    /// Returns `true` if the entity was valid and deallocated, `false` otherwise.
    /// Generation overflow (ECS-02): a slot whose generation reaches
    /// `u32::MAX` is retired instead of recycled — wrapping to 0 and freeing
    /// it would eventually resurrect the stale `u32::MAX` handle.
    pub fn deallocate(&self, entity: Entity) -> bool {
        let mut gens = self.generations.write();
        if entity.id as usize >= gens.len() {
            return false;
        }

        let current_gen = gens[entity.id as usize];
        if current_gen != entity.generation
            || !self
                .alive
                .read()
                .get(entity.id as usize)
                .copied()
                .unwrap_or(false)
        {
            return false; // Stale handle or already free
        }

        {
            let mut alive = self.alive.write();
            if (entity.id as usize) < alive.len() {
                alive[entity.id as usize] = false;
            }
        }
        if current_gen == u32::MAX {
            // Retire the slot: generation stays MAX, id is not recycled.
            return true;
        }
        // Increment generation to invalidate old handles (wrapping is
        // unreachable here thanks to the MAX retirement above, but use
        // wrapping_add so debug builds cannot panic on the boundary).
        gens[entity.id as usize] = current_gen.wrapping_add(1);
        self.free_ids.push(entity.id);
        true
    }

}

impl Default for EntityAllocator {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fabricated_handle_for_a_free_slot_is_not_alive() {
        let alloc = EntityAllocator::new();
        let e = alloc.allocate();
        assert!(alloc.is_alive(e));
        assert!(alloc.deallocate(e));
        assert!(!alloc.is_alive(e), "despawned handle is dead");
        // ECS-01 regression: guessing the *next* generation of the free slot
        // must not resurrect it.
        let forged = Entity::from_raw(e.id, e.generation + 1);
        assert!(!alloc.is_alive(forged), "unallocated slot must not look alive");
        // Reuse allocates the bumped generation and only that one is alive.
        let e2 = alloc.allocate();
        assert_eq!(e2.id, e.id);
        assert_eq!(e2.generation, e.generation + 1);
        assert!(alloc.is_alive(e2));
        assert!(!alloc.is_alive(e));
    }

    #[test]
    fn double_deallocate_is_rejected() {
        let alloc = EntityAllocator::new();
        let e = alloc.allocate();
        assert!(alloc.deallocate(e));
        assert!(!alloc.deallocate(e));
    }

    #[test]
    fn max_generation_slot_is_retired_not_recycled() {
        let alloc = EntityAllocator::new();
        let e = alloc.allocate();
        {
            let mut gens = alloc.generations.write();
            gens[e.id as usize] = u32::MAX;
        }
        let maxed = Entity::from_raw(e.id, u32::MAX);
        assert!(alloc.is_alive(maxed));
        assert!(alloc.deallocate(maxed));
        assert!(!alloc.is_alive(maxed));
        // The id must not come back: next allocation is a fresh slot.
        let next = alloc.allocate();
        assert_ne!(next.id, e.id, "retired slot must not be recycled");
    }
}
