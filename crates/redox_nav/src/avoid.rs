//! Local avoidance: agents steer around each other (ORCA, inside landmass).
//!
//! The backend keeps one set of avoidance settings per archipelago. [`NavWorld::add_agent`]
//! applies the settings it is given, so the last agent added decides them; `max_neighbours`
//! has no backend counterpart and is ignored.
//!
//! The backend step is throttled ([`AvoidanceSettings`]): between due ticks
//! [`NavWorld::update_agents`] returns the cached desired velocity of the last tick, and when
//! no listed agent has a goal and none has a neighbour the step is skipped entirely (agents
//! sleep). Status queries therefore lag the backend by at most one avoidance interval.

use redox_math::Vec3;

use crate::backend::{self, AgentHandle};
use crate::error::NavError;
use crate::world::NavWorld;

/// Avoidance settings. Units: metres and seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AvoidanceParams {
    /// Distance within which other agents are considered for avoidance.
    pub neighbour_distance: f32,
    /// Accepted by the API; not used by the backend.
    pub max_neighbours: u32,
    /// Time horizon for avoiding other agents.
    pub time_horizon: f32,
    /// Time horizon for avoiding obstacles (the mesh boundary).
    pub obstacle_time_horizon: f32,
}

impl Default for AvoidanceParams {
    fn default() -> Self {
        Self {
            // NAV-05: 2 m instead of 5 m. Cost grows with the neighbours in range, and the
            // profile in notes/nav-spike.md shows x4.3 at 200 agents for this change.
            neighbour_distance: 2.0,
            max_neighbours: 10,
            time_horizon: 2.0,
            obstacle_time_horizon: 1.0,
        }
    }
}

/// Handle of an agent added with [`NavWorld::add_agent`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NavAgentId(pub(crate) AgentHandle);

/// Update rates of the avoidance step, in hertz.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AvoidanceSettings {
    /// How often the backend avoidance (and, with the landmass backend, the path following
    /// inside it) recomputes desired velocities. Between recomputations the cached desired
    /// velocity is returned unchanged. A non-positive or non-finite rate disables throttling.
    pub avoid_hz: f32,
    /// Intended path-refresh rate. The landmass backend folds path following into its own
    /// step, so this rate is recorded for the direct-ORCA backend and has no effect yet.
    pub path_hz: f32,
}

impl Default for AvoidanceSettings {
    fn default() -> Self {
        Self {
            avoid_hz: 20.0,
            path_hz: 4.0,
        }
    }
}

/// What an agent is doing, as the navigation backend reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentStatus {
    /// No target, or paused.
    Idle,
    /// Walking towards the target.
    Moving,
    /// Arrived at the target.
    Reached,
    /// Has a target but no path to it.
    NoPath,
    /// The agent or the target is not on the mesh.
    OffMesh,
}

impl NavWorld {
    /// Adds an agent at `position` and applies `params` to the avoidance of the world.
    ///
    /// # Errors
    ///
    /// [`NavError::BadAgent`] when `radius` or `max_speed` is not positive and finite.
    pub fn add_agent(
        &mut self,
        position: Vec3,
        radius: f32,
        max_speed: f32,
        params: AvoidanceParams,
    ) -> Result<NavAgentId, NavError> {
        if !(radius.is_finite() && radius > 0.0 && max_speed.is_finite() && max_speed > 0.0) {
            return Err(NavError::BadAgent);
        }
        let options = &mut self.archipelago.archipelago_options;
        options.neighbourhood = params.neighbour_distance;
        options.avoidance_time_horizon = params.time_horizon;
        options.obstacle_avoidance_time_horizon = params.obstacle_time_horizon;
        self.neighbour_distance = params.neighbour_distance;
        let handle = self
            .archipelago
            .add_agent(backend::agent(position, radius, max_speed));
        Ok(NavAgentId(handle))
    }

    /// Removes an agent; returns whether it existed.
    pub fn remove_agent(&mut self, id: NavAgentId) -> bool {
        if self.archipelago.get_agent(id.0).is_none() {
            return false;
        }
        self.archipelago.remove_agent(id.0);
        self.goals.remove(&id);
        self.cached_desired.remove(&id);
        true
    }

    /// Sets where the agent wants to go; `None` makes it stand still (it still avoids others).
    ///
    /// Repeating the current goal does not disturb the throttle; changing it makes the next
    /// [`NavWorld::update_agents`] recompute immediately.
    pub fn set_goal(&mut self, id: NavAgentId, goal: Option<Vec3>) {
        if let Some(agent) = self.archipelago.get_agent_mut(id.0) {
            agent.current_target = goal.map(backend::to_lm);
            if self.goals.insert(id, goal) != Some(goal) {
                self.avoid_acc = self.avoid_interval();
            }
        }
    }

    /// The avoidance update rates in effect.
    pub fn avoidance_settings(&self) -> AvoidanceSettings {
        self.avoid_settings
    }

    /// Sets the avoidance update rates; the next update recomputes immediately.
    pub fn set_avoidance_settings(&mut self, settings: AvoidanceSettings) {
        self.avoid_settings = settings;
        self.avoid_acc = self.avoid_interval();
    }

    /// How many backend avoidance steps have run (diagnostic for throttling and sleeping).
    pub fn avoidance_ticks(&self) -> u64 {
        self.avoid_ticks
    }

    /// Seconds between backend steps, or 0 when throttling is disabled.
    fn avoid_interval(&self) -> f32 {
        let hz = self.avoid_settings.avoid_hz;
        if hz.is_finite() && hz > 0.0 {
            1.0 / hz
        } else {
            0.0
        }
    }

    /// Status of an agent, or `None` for an unknown id.
    pub fn agent_status(&self, id: NavAgentId) -> Option<AgentStatus> {
        self.archipelago.get_agent(id.0).map(backend::status_of)
    }

    /// Number of agents in the world.
    pub fn agent_count(&self) -> usize {
        self.archipelago.get_agent_ids().len()
    }

    /// Gives the backend the current position and velocity of each agent, advances the
    /// avoidance by `dt` seconds and returns the desired velocity of each listed agent.
    ///
    /// The backend step is throttled by [`AvoidanceSettings`]: on calls that are not due the
    /// desired velocity of the last due tick is returned unchanged, and when no listed agent
    /// has a goal and none has a neighbour within `neighbour_distance` the backend step is
    /// skipped (the agents sleep at a zero desired velocity). Pass `dt` values from the
    /// caller's frame clock; the backend advances by the accumulated interval.
    ///
    /// Agents not listed keep their last state. Unknown ids are left out of the result.
    pub fn update_agents(
        &mut self,
        dt: f32,
        poses: &[(NavAgentId, Vec3, Vec3)],
    ) -> Vec<(NavAgentId, Vec3)> {
        let mut out = Vec::new();
        self.update_agents_into(dt, poses, &mut out);
        out
    }

    /// [`update_agents`](Self::update_agents) into a caller-owned buffer
    /// (cleared first), so per-frame callers reuse one allocation (F12-06).
    pub fn update_agents_into(
        &mut self,
        dt: f32,
        poses: &[(NavAgentId, Vec3, Vec3)],
        out: &mut Vec<(NavAgentId, Vec3)>,
    ) {
        out.clear();
        for &(id, position, velocity) in poses {
            if let Some(agent) = self.archipelago.get_agent_mut(id.0) {
                agent.position = backend::to_lm(position);
                agent.velocity = backend::to_lm(velocity);
            }
        }
        self.avoid_acc += if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
        let interval = self.avoid_interval();
        let cache_complete = poses
            .iter()
            .all(|&(id, _, _)| self.cached_desired.contains_key(&id));
        if self.avoid_acc < interval && cache_complete {
            out.extend(
                poses
                    .iter()
                    .filter_map(|&(id, _, _)| self.cached_desired.get(&id).map(|v| (id, *v))),
            );
            return;
        }
        let step_dt = self.avoid_acc.min(0.25);
        self.avoid_acc = 0.0;
        if self.agents_asleep(poses) {
            for &(id, _, _) in poses {
                if self.archipelago.get_agent(id.0).is_some() {
                    self.cached_desired.insert(id, Vec3::ZERO);
                }
            }
            out.extend(
                poses
                    .iter()
                    .filter_map(|&(id, _, _)| self.cached_desired.get(&id).map(|v| (id, *v))),
            );
            return;
        }
        self.archipelago.update(step_dt);
        self.avoid_ticks += 1;
        for &(id, _, _) in poses {
            if let Some(agent) = self.archipelago.get_agent(id.0) {
                let velocity = backend::from_lm(*agent.get_desired_velocity());
                self.cached_desired.insert(id, velocity);
                out.push((id, velocity));
            }
        }
    }

    /// True when every listed agent is goal-less and no two agents of the world (listed or
    /// not) stand within `neighbour_distance` of a listed one: nobody can move or be pushed.
    fn agents_asleep(&mut self, poses: &[(NavAgentId, Vec3, Vec3)]) -> bool {
        if poses.is_empty() {
            return true;
        }
        let goal_less = poses
            .iter()
            .all(|&(id, _, _)| self.goals.get(&id).copied().flatten().is_none());
        if !goal_less {
            return false;
        }
        // Reused grid/slot scratch (F12-06): capacities persist across calls
        // instead of a fresh grid + hash map per due tick.
        let grid = self.asleep_grid.get_or_insert_with(|| {
            crate::grid::UniformGrid::new(2.0)
                .unwrap_or_else(|| crate::grid::UniformGrid::new(1.0).expect("positive cell size"))
        });
        grid.clear();
        self.asleep_slots.clear();
        for (slot, handle) in self.archipelago.get_agent_ids().enumerate() {
            let Some(agent) = self.archipelago.get_agent(handle) else {
                continue;
            };
            let position = backend::from_lm(agent.position);
            grid.insert(slot, position.x, position.z);
            self.asleep_slots.insert(handle, slot);
        }
        self.asleep_near.clear();
        for &(id, position, _) in poses {
            let Some(&slot) = self.asleep_slots.get(&id.0) else {
                continue;
            };
            self.asleep_near.clear();
            grid.query(
                position.x,
                position.z,
                self.neighbour_distance,
                &mut self.asleep_near,
            );
            if self.asleep_near.iter().any(|&other| other != slot) {
                return false;
            }
        }
        true
    }
}
