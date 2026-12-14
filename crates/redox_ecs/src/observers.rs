//! Deferred lifecycle observers (F4-09, "observers lite").
//!
//! Observers subscribe per component type to [`ObsKind::Added`],
//! [`ObsKind::Removed`] or [`ObsKind::Set`] events. Unlike the inline
//! [`World::on_add`]/[`World::on_remove`] hooks (which run immediately,
//! mid-operation, with `&mut World`), observer events are *queued* while a
//! mutation happens and delivered at drain points — never while a borrow is
//! held by the mutating code:
//!
//! - automatically at the end of `add_component`, `remove_component`,
//!   `despawn`, `spawn_bundle`/`spawn_bundle_at` and `mark_changed`;
//! - manually via [`World::flush_observers`] (e.g. after a query iteration
//!   that recorded commands is applied by the caller).
//!
//! Handlers receive `&mut World` and may freely mutate: events they cause
//! are appended to the queue and delivered by the same drain loop (FIFO).
//! Reentrant `flush_observers` calls from inside a handler are no-ops. If a
//! handler panics, the drain flag is reset before the panic propagates (the
//! world should still be considered tainted).
//!
//! Event scope:
//! - `Added`: first insertion of the component (including bundle spawns and
//!   sparse inserts). Overwrites are `Set`, not `Added`.
//! - `Removed`: `remove_component` of a present component, or despawn of an
//!   entity holding it (archetype or sparse).
//! - `Set`: overwriting `add_component`, and explicit
//!   [`World::mark_changed`]. Mutations through `get_component_mut` or
//!   mutable query iteration do **not** emit `Set` — call `mark_changed`
//!   after such writes when observers must see them.
//!
//! Inline hooks always run before observer delivery for the same operation.

use crate::component::Component;
use crate::entity::Entity;
use crate::world::World;
use std::any::TypeId;
use std::sync::Arc;

/// Lifecycle event kinds observers can subscribe to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ObsKind {
    /// Component inserted where none existed before.
    Added,
    /// Component removed (explicitly or by despawn).
    Removed,
    /// Existing component overwritten, or explicitly marked changed.
    Set,
}

/// Observer callback: runs at drain time with exclusive world access.
pub type ObserverHandler = Arc<dyn Fn(&mut World, Entity, ObsKind) + Send + Sync>;

/// Handler lists per kind for one component type.
pub(crate) struct ObserverEntry {
    pub added: Vec<ObserverHandler>,
    pub removed: Vec<ObserverHandler>,
    pub set: Vec<ObserverHandler>,
}

impl Default for ObserverEntry {
    fn default() -> Self {
        Self {
            added: Vec::new(),
            removed: Vec::new(),
            set: Vec::new(),
        }
    }
}

impl ObserverEntry {
    pub(crate) fn handlers(&self, kind: ObsKind) -> &[ObserverHandler] {
        match kind {
            ObsKind::Added => &self.added,
            ObsKind::Removed => &self.removed,
            ObsKind::Set => &self.set,
        }
    }

    fn handlers_mut(&mut self, kind: ObsKind) -> &mut Vec<ObserverHandler> {
        match kind {
            ObsKind::Added => &mut self.added,
            ObsKind::Removed => &mut self.removed,
            ObsKind::Set => &mut self.set,
        }
    }
}

impl World {
    /// Subscribes `handler` to lifecycle events of kind `kind` for
    /// component `T`. Delivery is deferred (see module docs); registering
    /// the same handler twice delivers twice.
    pub fn observe<T: Component>(
        &mut self,
        kind: ObsKind,
        handler: impl Fn(&mut World, Entity, ObsKind) + Send + Sync + 'static,
    ) {
        self.observers
            .entry(TypeId::of::<T>())
            .or_default()
            .handlers_mut(kind)
            .push(Arc::new(handler));
    }

    /// Subscribes to [`ObsKind::Added`] events for `T`.
    pub fn observe_added<T: Component>(
        &mut self,
        handler: impl Fn(&mut World, Entity, ObsKind) + Send + Sync + 'static,
    ) {
        self.observe::<T>(ObsKind::Added, handler);
    }

    /// Subscribes to [`ObsKind::Removed`] events for `T`.
    pub fn observe_removed<T: Component>(
        &mut self,
        handler: impl Fn(&mut World, Entity, ObsKind) + Send + Sync + 'static,
    ) {
        self.observe::<T>(ObsKind::Removed, handler);
    }

    /// Subscribes to [`ObsKind::Set`] events for `T`.
    pub fn observe_set<T: Component>(
        &mut self,
        handler: impl Fn(&mut World, Entity, ObsKind) + Send + Sync + 'static,
    ) {
        self.observe::<T>(ObsKind::Set, handler);
    }

    /// Whether any observer is registered for `(type_id, kind)`.
    pub(crate) fn has_observers(&self, type_id: TypeId, kind: ObsKind) -> bool {
        self.observers
            .get(&type_id)
            .is_some_and(|entry| !entry.handlers(kind).is_empty())
    }

    /// Queues an event when at least one handler is interested; otherwise a
    /// no-op (the queue stays empty in observer-free worlds).
    pub(crate) fn enqueue_observer(&mut self, type_id: TypeId, kind: ObsKind, entity: Entity) {
        if self.has_observers(type_id, kind) {
            self.observer_queue.push_back((type_id, kind, entity));
        }
    }

    /// Number of queued, undelivered observer events.
    pub fn pending_observer_events(&self) -> usize {
        self.observer_queue.len()
    }

    /// Delivers every queued observer event in FIFO order. Events caused by
    /// handlers are appended and delivered by the same drain. Calling this
    /// from inside a handler is a no-op (the outer drain continues).
    pub fn flush_observers(&mut self) {
        if self.draining_observers || self.observer_queue.is_empty() {
            return;
        }
        self.draining_observers = true;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            while let Some((type_id, kind, entity)) = self.observer_queue.pop_front() {
                let handlers: Vec<ObserverHandler> = self
                    .observers
                    .get(&type_id)
                    .map(|entry| entry.handlers(kind).to_vec())
                    .unwrap_or_default();
                for handler in handlers {
                    handler(self, entity, kind);
                }
            }
        }));
        self.draining_observers = false;
        if let Err(payload) = result {
            std::panic::resume_unwind(payload);
        }
    }
}
