//! Path requests answered in batches: at most a fixed number of searches per frame.

use std::collections::{HashMap, VecDeque};

use redox_ecs::Entity;
use redox_math::Vec3;

use crate::world::{AgentClass, NavWorld};

/// Identifier of a submitted path request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PathTicket(pub(crate) u64);

#[derive(Clone, Copy, Debug)]
struct PathRequest {
    ticket: PathTicket,
    entity: Entity,
    /// Per-entity submission revision at queue time. A newer submit for the
    /// same entity supersedes this request: it is dropped without a search.
    revision: u64,
    from: Vec3,
    to: Vec3,
    class: AgentClass,
}

/// First-in first-out queue of path requests.
///
/// Requests are answered in submission order. [`PathQueue::run`] does at most `budget` searches,
/// so a burst of requests is spread over several frames. Every submit bumps the
/// entity's revision: queued requests with an older revision (retargets,
/// deactivations, despawns cancelled via [`PathQueue::cancel_entity`]) are
/// discarded by `run` without spending a search on them.
#[derive(Debug, Default)]
pub struct PathQueue {
    pending: VecDeque<PathRequest>,
    owners: HashMap<PathTicket, (Entity, Vec3)>,
    /// Live owner count per entity, so `is_pending` is O(1).
    pending_by_entity: HashMap<Entity, u32>,
    /// Latest revision submitted per entity.
    revisions: HashMap<Entity, u64>,
    next_ticket: u64,
}

impl PathQueue {
    /// An empty queue.
    pub fn new() -> Self {
        Self::default()
    }

    /// Queues a request for `entity` from `from` to `to`; `to` is remembered as the goal.
    /// Supersedes any still-queued request for the same entity.
    pub fn submit(
        &mut self,
        entity: Entity,
        from: Vec3,
        to: Vec3,
        class: AgentClass,
    ) -> PathTicket {
        let ticket = PathTicket(self.next_ticket);
        self.next_ticket = self.next_ticket.wrapping_add(1);
        let revision = self.revisions.entry(entity).or_insert(0);
        *revision = revision.wrapping_add(1);
        let revision = *revision;
        self.owners.insert(ticket, (entity, to));
        *self.pending_by_entity.entry(entity).or_insert(0) += 1;
        self.pending.push_back(PathRequest {
            ticket,
            entity,
            revision,
            from,
            to,
            class,
        });
        ticket
    }

    /// Answers up to `budget` requests in submission order. `None` is a failed search.
    /// Superseded requests do not consume budget, are not searched, and produce
    /// no result (their owner bookkeeping is cleaned up here).
    pub fn run(&mut self, world: &NavWorld, budget: usize) -> Vec<(PathTicket, Option<Vec<Vec3>>)> {
        let mut results = Vec::with_capacity(budget.min(self.pending.len()));
        let mut answered = 0usize;
        while answered < budget {
            let Some(request) = self.pending.pop_front() else {
                break;
            };
            let current = self.revisions.get(&request.entity).copied().unwrap_or(0);
            if request.revision != current {
                self.remove_owner(request.ticket);
                continue;
            }
            answered += 1;
            let path = world.find_path(request.from, request.to, request.class);
            results.push((request.ticket, path));
        }
        results
    }

    /// Entity and goal of a ticket, removed from the queue's bookkeeping.
    pub fn take_owner(&mut self, ticket: PathTicket) -> Option<(Entity, Vec3)> {
        self.remove_owner(ticket)
    }

    fn remove_owner(&mut self, ticket: PathTicket) -> Option<(Entity, Vec3)> {
        let owner = self.owners.remove(&ticket);
        if let Some((entity, _)) = owner {
            if let Some(count) = self.pending_by_entity.get_mut(&entity) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    self.pending_by_entity.remove(&entity);
                }
            }
        }
        owner
    }

    /// Cancels every queued (not yet answered) request of `entity` and
    /// invalidates its current revision, so answers to already-run requests
    /// carry stale revisions. Returns how many queued requests were removed.
    pub fn cancel_entity(&mut self, entity: Entity) -> usize {
        let revision = self.revisions.entry(entity).or_insert(0);
        *revision = revision.wrapping_add(1);
        let tickets: Vec<PathTicket> = self
            .pending
            .iter()
            .filter(|r| r.entity == entity)
            .map(|r| r.ticket)
            .collect();
        let removed = tickets.len();
        for ticket in tickets {
            self.remove_owner(ticket);
        }
        self.pending.retain(|r| r.entity != entity);
        removed
    }

    /// Entities that currently have a queued or answered-but-untaken request.
    pub fn owner_entities(&self) -> Vec<Entity> {
        self.pending_by_entity.keys().copied().collect()
    }

    /// Whether `entity` has a request that is not yet taken.
    pub fn is_pending(&self, entity: Entity) -> bool {
        self.pending_by_entity.get(&entity).is_some_and(|n| *n > 0)
    }

    /// Number of requests not yet answered.
    pub fn len(&self) -> usize {
        self.pending.len()
    }

    /// Whether no request waits for an answer.
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}
