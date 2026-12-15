//! Deferred world mutations for systems, applied by the dispatcher between stages.
//!
//! Systems that iterate a query cannot spawn or despawn at the same time. They record the
//! changes through [`SharedCommands::record`] and the dispatcher applies the queue after
//! every stage (and after every fixed step), see [`flush_commands`].

use std::sync::{Mutex, PoisonError};

use redox_ecs::{CommandQueue, Commands, World, scratch::POOL_RETURN_CEILING_BYTES};

/// World-global command queue (resource); `Sync`, so shared-access systems can record.
#[derive(Default)]
pub struct SharedCommands(Mutex<CommandQueue>);

impl SharedCommands {
    /// Creates an empty queue.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records commands with `f`. Entity ids from `Commands::spawn` are valid immediately.
    pub fn record<R>(&self, world: &World, f: impl FnOnce(&mut Commands<'_>) -> R) -> R {
        let mut queue = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut commands = Commands::new(world, &mut queue);
        f(&mut commands)
    }

    /// Number of pending commands.
    pub fn len(&self) -> usize {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).len()
    }

    /// `true` when nothing is pending.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn take(&self) -> CommandQueue {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Returns an emptied queue for reuse when its buffer is within the
    /// retention ceiling (F12-06); oversized buffers are dropped so a spike
    /// frame cannot permanently inflate retained memory.
    fn put_back(&self, queue: CommandQueue) {
        if queue.byte_capacity() > POOL_RETURN_CEILING_BYTES {
            return;
        }
        let mut slot = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.is_empty() {
            *slot = queue;
        }
    }

    /// Buffer capacity in bytes of the pending queue (retention accounting).
    pub fn byte_capacity(&self) -> usize {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .byte_capacity()
    }
}

/// Applies the world's [`SharedCommands`] queue; no-op when the resource is absent or empty.
/// Commands recorded by commands (via hooks) wait for the next flush.
pub fn flush_commands(world: &mut World) {
    let mut queue = {
        let Some(shared) = world.get_resource::<SharedCommands>() else {
            return;
        };
        if shared.is_empty() {
            return;
        }
        shared.take()
    };
    queue.apply(world);
    // Keep the emptied buffer for the next flush (steady-state frames stop
    // regrowing the ops Vec); oversized buffers are dropped by put_back.
    // Re-borrow after apply: recording commands may have touched resources.
    if let Some(shared) = world.get_resource::<SharedCommands>() {
        shared.put_back(queue);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flush_applies_recorded_spawns_and_empties_the_queue() {
        let mut world = World::new();
        world.insert_resource(SharedCommands::new());
        let entity = {
            let shared = world.get_resource::<SharedCommands>().unwrap();
            shared.record(&world, |cmds| cmds.spawn((5u32,)))
        };
        assert!(world.get_component::<u32>(entity).is_none(), "deferred");
        flush_commands(&mut world);
        assert_eq!(world.get_component::<u32>(entity), Some(&5));
        assert!(world.get_resource::<SharedCommands>().unwrap().is_empty());
    }

    #[test]
    fn flush_without_the_resource_is_a_no_op() {
        flush_commands(&mut World::new());
    }

    #[test]
    fn flush_retains_queue_capacity_within_the_ceiling() {
        let mut world = World::new();
        world.insert_resource(SharedCommands::new());
        {
            let shared = world.get_resource::<SharedCommands>().unwrap();
            shared.record(&world, |cmds| {
                for _ in 0..64 {
                    cmds.spawn((1u8,));
                }
            });
            assert!(shared.byte_capacity() > 0);
        }
        flush_commands(&mut world);
        let shared = world.get_resource::<SharedCommands>().unwrap();
        assert!(shared.is_empty());
        assert!(
            shared.byte_capacity() > 0,
            "the emptied ops buffer is retained for the next flush"
        );
        assert!(shared.byte_capacity() <= POOL_RETURN_CEILING_BYTES);
    }

    #[test]
    fn dispatcher_flushes_between_stages() {
        use crate::dispatcher::{Dispatcher, Stage};

        let mut world = World::new();
        world.insert_resource(SharedCommands::new());
        let mut dispatcher = Dispatcher::<()>::new();
        dispatcher.add_system(Stage::Update, |world, _| {
            let shared = world.get_resource::<SharedCommands>().unwrap();
            shared.record(world, |cmds| cmds.spawn((1u8,)));
        });
        dispatcher.add_system(Stage::PostUpdate, |world, _| {
            let seen = world.query::<&u8>().iter(world).count();
            world.insert_resource(seen);
        });
        dispatcher.run(&mut world, &mut ());
        assert_eq!(world.get_resource::<usize>(), Some(&1));
    }
}
