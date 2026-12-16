//! Per-frame systems: answering path requests, walking agents along their paths, and local
//! avoidance with movement.

use std::collections::HashMap;

use redox_ecs::{Entity, Events, Inactive, World};
use redox_math::{Transform, Vec3};
use redox_physics::CharacterController;

use crate::avoid::{AgentStatus, AvoidanceParams, NavAgentId};
use crate::components::{
    NavAgent, NavDesiredVelocity, NavHandle, NavPath, NavPrevious, NavTarget, NavVelocity,
    PathFailed, PathReached,
};
use crate::queue::PathQueue;
use crate::world::NavWorld;

/// Path searches answered per frame.
pub const PATH_QUERIES_PER_FRAME: usize = 16;
/// Distance at which a waypoint counts as reached, in metres.
pub const ARRIVE_DISTANCE: f32 = 0.1;
/// Largest distance between an agent and the mesh for the height to follow the mesh, in metres.
const GROUND_SNAP_DISTANCE: f32 = 0.5;
/// Share of the height gap closed per frame when following the mesh.
const GROUND_SNAP_RATE: f32 = 0.5;

/// Requests paths for agents with a target and no current path, then stores the answers.
///
/// Needs the [`NavWorld`] and [`PathQueue`] resources; does nothing without them.
/// A failed search sends [`PathFailed`] and removes the target.
pub fn nav_path_system(world: &mut World) {
    if world.get_resource::<NavWorld>().is_none() || world.get_resource::<PathQueue>().is_none() {
        return;
    }
    let (Some(nav), Some(mut queue)) = (
        world.remove_resource::<NavWorld>(),
        world.remove_resource::<PathQueue>(),
    ) else {
        return;
    };
    // Deactivated or despawned agents must not burn searches on queued
    // requests (their answers would be discarded by the target check anyway).
    for entity in queue.owner_entities() {
        if !world.is_alive(entity) || world.get_component::<Inactive>(entity).is_some() {
            queue.cancel_entity(entity);
        }
    }
    submit_requests(world, &mut queue);
    let mut failed = Vec::new();
    for (ticket, path) in queue.run(&nav, PATH_QUERIES_PER_FRAME) {
        let Some((entity, goal)) = queue.take_owner(ticket) else {
            continue;
        };
        if !is_current_target(world, entity, goal) {
            continue;
        }
        match path {
            Some(points) => world.add_component(
                entity,
                NavPath {
                    points,
                    next: 0,
                    goal,
                },
            ),
            None => {
                world.remove_component::<NavTarget>(entity);
                world.remove_component::<NavPath>(entity);
                failed.push(entity);
            }
        }
    }
    world.insert_resource(nav);
    world.insert_resource(queue);
    send_events::<PathFailed>(world, failed, |entity| PathFailed { entity });
}

/// Queues a request for every agent whose target has no path yet.
fn submit_requests(world: &World, queue: &mut PathQueue) {
    // Inline iteration (F12-06): the world is only read here, so no
    // per-frame collect of the agent list is needed.
    for (entity, agent, target, transform) in world
        .query::<(Entity, &NavAgent, &NavTarget, &Transform)>()
        .iter(world)
    {
        if world.get_component::<Inactive>(entity).is_some() {
            continue;
        }
        let goal = target.0;
        let has_path = world
            .get_component::<NavPath>(entity)
            .is_some_and(|path| path.goal == goal);
        if has_path || queue.is_pending(entity) {
            continue;
        }
        queue.submit(entity, transform.translation, goal, agent.class);
    }
}

/// True while the entity still wants to reach `goal`.
fn is_current_target(world: &World, entity: Entity, goal: Vec3) -> bool {
    world.get_component::<NavAgent>(entity).is_some()
        && world
            .get_component::<NavTarget>(entity)
            .is_some_and(|target| target.0 == goal)
}

/// Walks agents along their paths.
///
/// Each agent moves towards its next waypoint with its speed and acceleration. A waypoint
/// within [`ARRIVE_DISTANCE`] is passed; after the last one the agent sends [`PathReached`],
/// and its target and path are removed. Agents with a path that does not lead to their target
/// wait for a new path.
pub fn nav_follow_system(world: &mut World, dt: f32) {
    // Snapshot only cheap scalars (entity, agent tuning, position). The
    // `NavPath` itself stays in the ECS and is mutated in place below — no
    // per-agent path clone per frame (NAV-01), and inactive agents are
    // filtered before anything is copied (NAV-02).
    let mut movers: Vec<(Entity, NavAgent, Vec3)> = Vec::new();
    for (entity, agent, _path, transform) in world
        .query::<(Entity, &NavAgent, &NavPath, &Transform)>()
        .iter(world)
    {
        if world.get_component::<Inactive>(entity).is_some() {
            continue;
        }
        movers.push((entity, *agent, transform.translation));
    }
    let mut reached = Vec::new();
    for (entity, agent, position) in movers {
        let Some(goal) = world.get_component::<NavPath>(entity).map(|p| p.goal) else {
            continue;
        };
        if !is_current_target(world, entity, goal) {
            continue;
        }
        let velocity = world
            .get_component::<NavVelocity>(entity)
            .map(|v| v.0)
            .unwrap_or(Vec3::ZERO);
        let outcome = {
            let Some(path) = world.get_component_mut::<NavPath>(entity) else {
                continue;
            };
            advance(&agent, path, position, velocity, dt)
        };
        match outcome {
            Advance::Moved {
                position,
                velocity,
            } => {
                if let Some(transform) = world.get_component_mut::<Transform>(entity) {
                    transform.translation = position;
                }
                store_velocity(world, entity, velocity);
            }
            Advance::Reached => {
                world.remove_component::<NavPath>(entity);
                world.remove_component::<NavTarget>(entity);
                reached.push(entity);
            }
        }
    }
    send_events::<PathReached>(world, reached, |entity| PathReached { entity });
}

/// Result of one movement step.
enum Advance {
    Moved { position: Vec3, velocity: Vec3 },
    Reached,
}

/// One step of movement towards the next waypoint, passing waypoints already reached.
/// Mutates `path.next` in place (no path clone, NAV-01); the arrival test
/// compares squared distances (NAV-03).
fn advance(
    agent: &NavAgent,
    path: &mut NavPath,
    position: Vec3,
    velocity: Vec3,
    dt: f32,
) -> Advance {
    while path.next < path.points.len()
        && position.distance_squared(path.points[path.next]) <= ARRIVE_DISTANCE * ARRIVE_DISTANCE
    {
        path.next += 1;
    }
    let Some(&waypoint) = path.points.get(path.next) else {
        return Advance::Reached;
    };
    let to_waypoint = waypoint - position;
    let distance = to_waypoint.length();
    let desired = if distance > f32::EPSILON {
        to_waypoint / distance * agent.speed
    } else {
        Vec3::ZERO
    };
    let new_velocity = velocity + (desired - velocity).clamp_length_max(agent.accel.max(0.0) * dt);
    let step = new_velocity * dt;
    let new_position = if step.length() >= distance {
        waypoint
    } else {
        position + step
    };
    Advance::Moved {
        position: new_position,
        velocity: new_velocity,
    }
}

/// Reused per-frame buffers for the avoidance/move systems (F12-06).
/// Lives on [`NavWorld`] so capacities survive across frames; taken out
/// for the duration of a system call and put back before reinsertion.
#[derive(Default)]
pub(crate) struct NavSystemScratch {
    pub(crate) entries: Vec<(Entity, NavAgentId, (Vec3, Vec3))>,
    pub(crate) poses: Vec<(NavAgentId, Vec3, Vec3)>,
    pub(crate) desired: Vec<(NavAgentId, Vec3)>,
    pub(crate) reached: Vec<Entity>,
    pub(crate) failed: Vec<Entity>,
    pub(crate) new_agents: Vec<(Entity, NavAgent, Vec3)>,
    // Only agents created by the ECS system are owned by it.
    ecs_agents: HashMap<Entity, NavAgentId>,
    pub(crate) plan: Vec<Move>,
}

/// Local avoidance for every agent: adds new agents to the [`NavWorld`], sends their targets as
/// goals, asks the backend for desired velocities ([`NavDesiredVelocity`]) and reports arrivals.
///
/// Used instead of [`nav_path_system`] and [`nav_follow_system`] when the world has agents.
/// An agent whose target is reached sends [`PathReached`]; one with no path or off the mesh
/// sends [`PathFailed`]. Both lose their target.
pub fn nav_avoid_system(world: &mut World, dt: f32) {
    if world.get_resource::<NavWorld>().is_none() {
        return;
    }
    let Some(mut nav) = world.remove_resource::<NavWorld>() else {
        return;
    };
    // Scratch is taken out for the call so backend methods can borrow the
    // world freely; capacities go back in before reinsertion (F12-06).
    let mut scratch = std::mem::take(&mut nav.scratch);
    remove_orphan_agents(world, &mut nav, &mut scratch.ecs_agents);
    add_missing_agents(
        world,
        &mut nav,
        &mut scratch.new_agents,
        &mut scratch.ecs_agents,
    );
    avoidance_entries(world, &mut scratch.entries);
    for (entity, id, _) in &scratch.entries {
        let goal = world
            .get_component::<NavTarget>(*entity)
            .map(|target| target.0);
        nav.set_goal(*id, goal);
    }
    scratch.poses.clear();
    scratch.poses.extend(
        scratch
            .entries
            .iter()
            .map(|(_, id, (position, velocity))| (*id, *position, *velocity)),
    );
    nav.update_agents_into(dt, &scratch.poses, &mut scratch.desired);
    scratch.reached.clear();
    scratch.failed.clear();
    for (entity, id, _) in &scratch.entries {
        // Desired velocities come back in pose order, but lookup by id keeps
        // this correct regardless of backend ordering (F12-06: was a HashMap
        // built per frame; the list is agent-count sized).
        if let Some(&(_, velocity)) = scratch.desired.iter().find(|(d, _)| d == id) {
            store_desired(world, *entity, velocity);
        }
        if world.get_component::<NavTarget>(*entity).is_none() {
            continue;
        }
        match nav.agent_status(*id) {
            Some(AgentStatus::Reached) => scratch.reached.push(*entity),
            Some(AgentStatus::NoPath | AgentStatus::OffMesh) => scratch.failed.push(*entity),
            _ => {}
        }
    }
    for entity in scratch.reached.iter().chain(scratch.failed.iter()) {
        world.remove_component::<NavTarget>(*entity);
    }
    let reached = std::mem::take(&mut scratch.reached);
    let failed = std::mem::take(&mut scratch.failed);
    nav.scratch = scratch;
    world.insert_resource(nav);
    send_events::<PathReached>(world, reached, |entity| PathReached { entity });
    send_events::<PathFailed>(world, failed, |entity| PathFailed { entity });
}

/// Creates an avoidance agent for every entity with [`NavAgent`] and a transform, but no handle.
fn add_missing_agents(
    world: &mut World,
    nav: &mut NavWorld,
    new_agents: &mut Vec<(Entity, NavAgent, Vec3)>,
    ecs_agents: &mut HashMap<Entity, NavAgentId>,
) {
    new_agents.clear();
    new_agents.extend(
        world
            .query::<(Entity, &NavAgent, &Transform)>()
            .iter(world)
            .filter(|(entity, _, _)| world.get_component::<NavHandle>(*entity).is_none())
            .map(|(entity, agent, transform)| (entity, *agent, transform.translation)),
    );
    for (entity, agent, position) in new_agents.drain(..) {
        match nav.add_agent(
            position,
            agent.radius,
            agent.speed,
            AvoidanceParams::default(),
        ) {
            Ok(id) => {
                world.add_component(entity, NavHandle(id));
                ecs_agents.insert(entity, id);
            }
            Err(error) => log::warn!("agent {entity:?} is not in avoidance: {error}"),
        }
    }
}

/// Retires system-owned agents no longer represented by a complete ECS entity.
fn remove_orphan_agents(
    world: &mut World,
    nav: &mut NavWorld,
    ecs_agents: &mut HashMap<Entity, NavAgentId>,
) {
    ecs_agents.retain(|&entity, &mut id| {
        let handle = world.get_component::<NavHandle>(entity).copied();
        let same_handle = handle == Some(NavHandle(id));
        if same_handle
            && world.get_component::<NavAgent>(entity).is_some()
            && world.get_component::<Transform>(entity).is_some()
            && nav.agent_status(id).is_some()
        {
            return true;
        }

        nav.remove_agent(id);
        if same_handle {
            world.remove_component::<NavHandle>(entity);
        }
        // A replacement handle (if manually supplied) will be updated below.
        world.remove_component::<NavDesiredVelocity>(entity);
        false
    });
}

/// Entity, avoidance id and (position, velocity) of every agent with a handle.
fn avoidance_entries(world: &World, out: &mut Vec<(Entity, NavAgentId, (Vec3, Vec3))>) {
    out.clear();
    out.extend(
        world
            .query::<(Entity, &NavHandle, &Transform)>()
            .iter(world)
            .filter_map(|(entity, handle, transform)| {
                if world.get_component::<Inactive>(entity).is_some() {
                    return None;
                }
                let velocity = world
                    .get_component::<NavVelocity>(entity)
                    .map(|v| v.0)
                    .unwrap_or(Vec3::ZERO);
                Some((entity, handle.0, (transform.translation, velocity)))
            }),
    );
}

/// Moves agents by their [`NavDesiredVelocity`].
///
/// An agent with a [`CharacterController`] gets the step as its `desired_translation`; the
/// physics moves it, and its velocity is measured from the position at the next frame. An agent
/// without one moves directly, only to a point that is still on the mesh, and its height is
/// pulled towards the mesh.
pub fn nav_move_system(world: &mut World, dt: f32) {
    // Take the NavWorld (and its scratch plan) out for planning, then put
    // both back before executing moves — the world sees the resource
    // throughout execution, as before (F12-06).
    let mut nav = world.remove_resource::<NavWorld>();
    let mut scratch = match nav.as_mut() {
        Some(n) => std::mem::take(&mut n.scratch),
        None => NavSystemScratch::default(),
    };
    plan_moves(world, dt, nav.as_ref(), &mut scratch.plan);
    let plan = std::mem::take(&mut scratch.plan);
    if let Some(mut n) = nav.take() {
        n.scratch = scratch;
        world.insert_resource(n);
    }
    for step in plan {
        match step {
            Move::Controlled {
                entity,
                step,
                translation,
            } => {
                if let Some(controller) = world.get_component_mut::<CharacterController>(entity) {
                    controller.desired_translation = step;
                }
                let previous = world
                    .get_component::<NavPrevious>(entity)
                    .map(|p| p.0)
                    .unwrap_or(translation);
                let velocity = if dt > 0.0 {
                    (translation - previous) / dt
                } else {
                    Vec3::ZERO
                };
                store_velocity(world, entity, velocity);
                store_previous(world, entity, translation);
            }
            Move::Direct {
                entity,
                translation,
                velocity,
            } => {
                if let Some(transform) = world.get_component_mut::<Transform>(entity) {
                    transform.translation = translation;
                }
                store_velocity(world, entity, velocity);
            }
        }
    }
}

/// One agent's movement for this frame.
#[derive(Clone, Copy)]
pub(crate) enum Move {
    Controlled {
        entity: Entity,
        step: Vec3,
        translation: Vec3,
    },
    Direct {
        entity: Entity,
        translation: Vec3,
        velocity: Vec3,
    },
}

/// Works out every agent's movement while only reading the world,
/// appending into the caller's reused `out` buffer (F12-06).
fn plan_moves(world: &World, dt: f32, nav: Option<&NavWorld>, out: &mut Vec<Move>) {
    out.clear();
    for (entity, desired) in world.query::<(Entity, &NavDesiredVelocity)>().iter(world) {
        let velocity = desired.0;
        if world.get_component::<Inactive>(entity).is_some() {
            continue;
        }
        let Some(translation) = world
            .get_component::<Transform>(entity)
            .map(|t| t.translation)
        else {
            continue;
        };
        let step = velocity * dt;
        if world.get_component::<CharacterController>(entity).is_some() {
            out.push(Move::Controlled {
                entity,
                step,
                translation,
            });
            continue;
        }
        let next = translation + step;
        let ground = match nav {
            Some(nav) => nav.nearest_point(next, GROUND_SNAP_DISTANCE),
            None => Some(next),
        };
        let Some(ground) = ground else {
            continue;
        };
        let height = next.y + (ground.y - next.y) * GROUND_SNAP_RATE;
        out.push(Move::Direct {
            entity,
            translation: Vec3::new(next.x, height, next.z),
            velocity,
        });
    }
}

fn store_desired(world: &mut World, entity: Entity, velocity: Vec3) {
    if let Some(slot) = world.get_component_mut::<NavDesiredVelocity>(entity) {
        slot.0 = velocity;
    } else {
        world.add_component(entity, NavDesiredVelocity(velocity));
    }
}

fn store_velocity(world: &mut World, entity: Entity, velocity: Vec3) {
    if let Some(slot) = world.get_component_mut::<NavVelocity>(entity) {
        slot.0 = velocity;
    } else {
        world.add_component(entity, NavVelocity(velocity));
    }
}

fn store_previous(world: &mut World, entity: Entity, translation: Vec3) {
    if let Some(slot) = world.get_component_mut::<NavPrevious>(entity) {
        slot.0 = translation;
    } else {
        world.add_component(entity, NavPrevious(translation));
    }
}

/// Sends one event per entity, if the event resource exists.
fn send_events<T: Send + Sync + 'static>(
    world: &mut World,
    entities: Vec<Entity>,
    make: impl Fn(Entity) -> T,
) {
    if entities.is_empty() {
        return;
    }
    if let Some(events) = world.get_resource_mut::<Events<T>>() {
        for entity in entities {
            events.send(make(entity));
        }
    }
}
