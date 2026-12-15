//! Dispatcher and stage management for organizing system execution order.
//!
//! Sequential execution remains the default via [`Dispatcher::add_system`].
//! Parallel systems within a stage declare resource access via [`SystemMeta`];
//! non-conflicting writers are batched and executed with `rayon`.

use std::any::TypeId;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Instant;

use redox_ecs::World;

use crate::metrics::WindowStats;
use crate::time::Time;

/// `&World` is shared read-only across the systems of one parallel layer;
/// this assertion keeps that contract compile-checked.
const _: fn() = || {
    fn assert_sync<T: Sync>() {}
    assert_sync::<World>();
};

/// Shared-reference wrapper for rayon tasks in one parallel layer.
///
/// Systems in a layer are pairwise conflict-free by their `SystemMeta`
/// access declarations and only ever receive `&World`/`&Context`, which is
/// the contract `add_system_parallel` already requires of registrants
/// (`Fn(&World, &Context) + Send + Sync`). The wrapper supplies the
/// `Send`/`Sync` bounds rayon needs for the shared references; the layer
/// construction (`parallel_layers_into_with`) is what keeps the concurrent
/// accesses themselves race-free.
#[derive(Clone, Copy)]
struct SharedRef<'a, T>(&'a T);

unsafe impl<T> Send for SharedRef<'_, T> {}
unsafe impl<T> Sync for SharedRef<'_, T> {}

impl<'a, T> SharedRef<'a, T> {
    fn get(&self) -> &'a T {
        self.0
    }
}

/// Stage planning helpers ([`resolve_system_order`], [`parallel_layers`]).
pub mod plan;

pub use plan::{
    OrderCycle, access_compatible, parallel_layers, parallel_layers_into_with, resolve_system_order,
};

/// Maximum fixed steps executed per frame before the accumulator is reset.
///
/// Prevents the spiral of death: a slow frame cannot queue unbounded physics
/// work that makes the next frame slower still.
pub const MAX_FIXED_STEPS: u32 = 5;

/// Number of per-frame samples kept per system in the timing history.
const SYSTEM_HISTORY_CAPACITY: usize = 120;

/// CPU time attributed to one dispatcher system invocation in a frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemTiming {
    /// Pipeline stage the system ran in.
    pub stage: Stage,
    /// System label or synthetic name.
    pub name: String,
    /// Wall time in nanoseconds.
    pub duration_ns: u64,
}

/// Aggregated CPU-time history of one system over recent frames.
#[derive(Clone, Debug, PartialEq)]
pub struct SystemHistoryEntry {
    /// Pipeline stage the system runs in.
    pub stage: Stage,
    /// System label or synthetic name.
    pub name: String,
    /// Number of frames in the retained window.
    pub samples: usize,
    /// Mean duration in nanoseconds over the retained window.
    pub mean_ns: f64,
    /// Median duration in nanoseconds over the retained window.
    pub p50_ns: u64,
    /// 95th-percentile duration in nanoseconds over the retained window.
    pub p95_ns: u64,
    /// Largest duration in nanoseconds over the retained window.
    pub peak_ns: u64,
}

/// Stages defining the execution order of systems.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Stage {
    /// Reading input states or window events.
    Input,
    /// Main frame update logic.
    Update,
    /// Fixed-step updates (e.g. physics steps).
    PhysicsSync,
    /// Logic executed after physics and standard updates.
    PostUpdate,
    /// Preparing data to send to the GPU (collecting models, extracting transforms, etc).
    RenderPrep,
    /// Issuing draw commands to the renderer.
    Render,
}

/// Declared read/write resource access for parallel scheduling (MVP: type-id sets).
#[derive(Clone, Debug, Default)]
pub struct SystemMeta {
    /// Resource types the system only reads.
    pub reads: Vec<TypeId>,
    /// Resource types the system writes.
    pub writes: Vec<TypeId>,
    /// When true and access does not conflict, the system may run in parallel.
    pub parallel: bool,
}

impl SystemMeta {
    /// Creates metadata with no declared access.
    pub fn new() -> Self {
        Self::default()
    }

    /// Declares resources the system reads.
    pub fn reads(mut self, ids: &[TypeId]) -> Self {
        self.reads.extend_from_slice(ids);
        self
    }

    /// Declares resources the system writes.
    pub fn writes(mut self, ids: &[TypeId]) -> Self {
        self.writes.extend_from_slice(ids);
        self
    }

    /// Allows (or forbids) running in parallel with non-conflicting systems.
    pub fn parallel(mut self, parallel: bool) -> Self {
        self.parallel = parallel;
        self
    }

    /// Exclusive write of a single resource type (Physics / Audio / AI DAG nodes).
    pub fn write_resource<T: 'static>() -> Self {
        Self::new().writes(&[TypeId::of::<T>()]).parallel(true)
    }

    /// Read-only access to a single resource type.
    pub fn read_resource<T: 'static>() -> Self {
        Self::new().reads(&[TypeId::of::<T>()]).parallel(true)
    }
}

/// Optional label and ordering constraints of one system inside its stage.
///
/// Systems without constraints keep their registration order. A constraint names the
/// label of another system of the same stage: `after("physics")` runs behind it,
/// `before("render")` runs ahead of it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SystemOrder {
    /// Name other systems can refer to.
    pub label: Option<&'static str>,
    /// Labels of systems this one must run before.
    pub before: Vec<&'static str>,
    /// Labels of systems this one must run after.
    pub after: Vec<&'static str>,
}

impl SystemOrder {
    /// No label and no constraints.
    pub fn new() -> Self {
        Self::default()
    }

    /// Names the system.
    pub fn label(mut self, label: &'static str) -> Self {
        self.label = Some(label);
        self
    }

    /// Requires this system to run before the one labelled `label`.
    pub fn before(mut self, label: &'static str) -> Self {
        self.before.push(label);
        self
    }

    /// Requires this system to run after the one labelled `label`.
    pub fn after(mut self, label: &'static str) -> Self {
        self.after.push(label);
        self
    }
}

enum SystemSlot<Context> {
    Sequential(Box<dyn FnMut(&mut World, &mut Context)>),
    Parallel {
        meta: SystemMeta,
        func: Arc<dyn Fn(&World, &Context) + Send + Sync>,
        /// Wall time of the last invocation (ns), measured on every flush so
        /// the layer executor can tell trivial systems (stay sequential) from
        /// heavy ones worth parallelizing.
        last_ns: std::cell::Cell<u64>,
    },
}

/// A dispatcher that executes systems registered to different stages.
///
/// Generic over `Context` (usually `RenderContext`).
/// Display name of a system slot: its label, or `#idx` when unlabeled
/// (used by the timing recorder and the Tracy zones).
fn system_name(orders: &[SystemOrder], idx: usize) -> String {
    orders
        .get(idx)
        .and_then(|o| o.label.map(str::to_owned))
        .unwrap_or_else(|| format!("#{idx}"))
}

pub struct Dispatcher<Context> {
    systems: HashMap<Stage, Vec<SystemSlot<Context>>>,
    /// Ordering constraints, kept in lockstep with `systems` (same stage, same index).
    orders: HashMap<Stage, Vec<SystemOrder>>,
    /// Set when systems were added since the stage orders were last resolved.
    order_dirty: bool,
    /// Per-frame maintenance hooks (e.g. `Events::update` for registered event types).
    frame_end_hooks: Vec<Box<dyn FnMut(&mut World)>>,
    /// Optional per-system CPU timings for the current frame (default off).
    system_timing_enabled: bool,
    frame_system_timings: Vec<SystemTiming>,
    /// Per-system duration history (last 120 frames), fed only while timing is enabled.
    system_history: HashMap<(Stage, String), WindowStats>,
    // Reused parallel-batch scratch (F12-06): capacities persist across
    // frames so steady-state runs allocate nothing in stage scheduling.
    batch_scratch: Vec<usize>,
    layers_scratch: Vec<Vec<usize>>,
    indegree_scratch: Vec<usize>,
    edges_scratch: Vec<Vec<usize>>,
    ready_scratch: VecDeque<usize>,
}

impl<Context> Dispatcher<Context>
where
    Context: Send + Sync,
{
    /// Initializes an empty dispatcher.
    ///
    /// Per-system timing is off by default (zero timing overhead); enable it
    /// with [`set_system_timing_enabled`](Self::set_system_timing_enabled).
    /// `AppBuilder` turns it on for applications it creates.
    pub fn new() -> Self {
        Self {
            systems: HashMap::new(),
            orders: HashMap::new(),
            order_dirty: false,
            frame_end_hooks: Vec::new(),
            system_timing_enabled: false,
            frame_system_timings: Vec::new(),
            system_history: HashMap::new(),
            batch_scratch: Vec::new(),
            layers_scratch: Vec::new(),
            indegree_scratch: Vec::new(),
            edges_scratch: Vec::new(),
            ready_scratch: VecDeque::new(),
        }
    }

    /// Enables or disables per-system CPU spans for the next frames (default off).
    pub fn set_system_timing_enabled(&mut self, enabled: bool) {
        self.system_timing_enabled = enabled;
        if !enabled {
            self.frame_system_timings.clear();
        }
    }

    /// Whether CPU spans are recorded.
    pub fn system_timing_enabled(&self) -> bool {
        self.system_timing_enabled
    }

    /// Timings collected for the current or most recently completed frame.
    pub fn frame_system_timings(&self) -> &[SystemTiming] {
        &self.frame_system_timings
    }

    /// Takes timings after the editor has read them.
    pub fn take_frame_system_timings(&mut self) -> Vec<SystemTiming> {
        std::mem::take(&mut self.frame_system_timings)
    }

    /// Snapshot of the per-system duration history fed by [`Self::run`]
    /// while timing is enabled (empty while it never ran enabled).
    ///
    /// Sorted by stage, then name.
    pub fn system_history(&self) -> Vec<SystemHistoryEntry> {
        let mut entries: Vec<SystemHistoryEntry> = self
            .system_history
            .iter()
            .map(|((stage, name), window)| SystemHistoryEntry {
                stage: *stage,
                name: name.clone(),
                samples: window.len(),
                mean_ns: window.mean(),
                p50_ns: window.p50(),
                p95_ns: window.p95(),
                peak_ns: window.max(),
            })
            .collect();
        entries.sort_by(|a, b| a.stage.cmp(&b.stage).then_with(|| a.name.cmp(&b.name)));
        entries
    }

    /// The `n` systems with the largest p95 duration, slowest first.
    pub fn top_systems(&self, n: usize) -> Vec<SystemHistoryEntry> {
        let mut entries = self.system_history();
        entries.sort_by(|a, b| {
            b.p95_ns
                .cmp(&a.p95_ns)
                .then_with(|| a.stage.cmp(&b.stage))
                .then_with(|| a.name.cmp(&b.name))
        });
        entries.truncate(n);
        entries
    }

    /// Registers a sequential system (default, preserves existing behaviour).
    pub fn add_system<F>(&mut self, stage: Stage, system: F)
    where
        F: FnMut(&mut World, &mut Context) + 'static,
    {
        self.add_system_ordered(stage, SystemOrder::new(), system);
    }

    /// Registers a sequential system with a label and/or ordering constraints.
    pub fn add_system_ordered<F>(&mut self, stage: Stage, order: SystemOrder, system: F)
    where
        F: FnMut(&mut World, &mut Context) + 'static,
    {
        self.systems
            .entry(stage)
            .or_default()
            .push(SystemSlot::Sequential(Box::new(system)));
        self.orders.entry(stage).or_default().push(order);
        self.order_dirty = true;
    }

    /// Registers a sequential system that only runs while `condition` returns true.
    ///
    /// The condition is evaluated every frame (every fixed step for
    /// [`Stage::PhysicsSync`]) right before the system.
    pub fn add_system_if<C, F>(&mut self, stage: Stage, condition: C, mut system: F)
    where
        C: Fn(&World, &Context) -> bool + 'static,
        F: FnMut(&mut World, &mut Context) + 'static,
    {
        self.add_system(stage, move |world, context| {
            if condition(world, context) {
                system(world, context);
            }
        });
    }

    /// Registers a parallel-safe system with explicit access metadata.
    ///
    /// Parallel systems receive `&World` and `&Context` (immutable). Mutating
    /// ECS state requires the sequential [`Self::add_system`] path.
    pub fn add_system_parallel<F>(&mut self, stage: Stage, meta: SystemMeta, system: F)
    where
        F: Fn(&World, &Context) + Send + Sync + 'static,
    {
        self.systems
            .entry(stage)
            .or_default()
            .push(SystemSlot::Parallel {
                meta,
                func: Arc::new(system),
                last_ns: std::cell::Cell::new(0),
            });
        self.orders
            .entry(stage)
            .or_default()
            .push(SystemOrder::new());
        self.order_dirty = true;
    }

    /// Re-sorts every stage according to its ordering constraints. Called automatically
    /// by [`Self::run`]; a cycle is logged and that stage keeps its registration order.
    pub fn resolve_orders(&mut self) {
        if !self.order_dirty {
            return;
        }
        self.order_dirty = false;
        for (stage, orders) in self.orders.iter_mut() {
            if orders.iter().all(|o| *o == SystemOrder::default()) {
                continue;
            }
            let order = match resolve_system_order(orders) {
                Ok(order) => order,
                Err(cycle) => {
                    log::error!("{stage:?}: {cycle}; keeping registration order");
                    continue;
                }
            };
            let Some(slots) = self.systems.get_mut(stage) else {
                continue;
            };
            let mut taken_slots: Vec<Option<SystemSlot<Context>>> =
                std::mem::take(slots).into_iter().map(Some).collect();
            let mut taken_orders: Vec<Option<SystemOrder>> =
                std::mem::take(orders).into_iter().map(Some).collect();
            for i in order {
                slots.extend(taken_slots[i].take());
                orders.extend(taken_orders[i].take());
            }
        }
    }

    /// Register several independent sim systems (Physics / Audio / AI) on
    /// [`Stage::Update`]. Non-overlapping `writes` run in the same rayon layer.
    pub fn add_sim_systems<I, F>(&mut self, systems: I)
    where
        I: IntoIterator<Item = (SystemMeta, F)>,
        F: Fn(&World, &Context) + Send + Sync + 'static,
    {
        for (meta, func) in systems {
            self.add_system_parallel(Stage::Update, meta.parallel(true), func);
        }
    }

    /// Registers a hook called once at the end of every frame.
    pub fn add_frame_end_hook<F>(&mut self, hook: F)
    where
        F: FnMut(&mut World) + 'static,
    {
        self.frame_end_hooks.push(Box::new(hook));
    }

    fn run_stage_parallel(
        slots: &mut [SystemSlot<Context>],
        world: &mut World,
        context: &mut Context,
        stage: Stage,
        orders: &[SystemOrder],
        timings: Option<&mut Vec<SystemTiming>>,
        batch: &mut Vec<usize>,
        layers: &mut Vec<Vec<usize>>,
        indegree: &mut Vec<usize>,
        edges: &mut Vec<Vec<usize>>,
        ready: &mut VecDeque<usize>,
    ) {
        let mut timings = timings;
        let record = |idx: usize, start: Instant, timings: &mut Vec<SystemTiming>| {
            timings.push(SystemTiming {
                stage,
                name: system_name(orders, idx),
                duration_ns: start.elapsed().as_nanos() as u64,
            });
        };
        batch.clear();

        for idx in 0..slots.len() {
            let is_sequential = matches!(slots[idx], SystemSlot::Sequential(_));
            if is_sequential {
                if !batch.is_empty() {
                    Self::flush_parallel_batch(
                        batch,
                        layers,
                        indegree,
                        edges,
                        ready,
                        slots,
                        world,
                        context,
                        stage,
                        orders,
                        timings.as_mut().map(|slot| &mut **slot),
                    );
                }
                if let SystemSlot::Sequential(func) = &mut slots[idx] {
                    #[cfg(feature = "tracy")]
                    let _zone = redox_profile::zone_named(&system_name(orders, idx));
                    let start = timings.is_some().then(Instant::now);
                    func(world, context);
                    if let Some(start) = start
                        && let Some(out) = timings.as_mut()
                    {
                        record(idx, start, out);
                    }
                }
                continue;
            }

            let run_parallel = matches!(
                &slots[idx],
                SystemSlot::Parallel { meta, .. } if meta.parallel
            );
            if run_parallel {
                batch.push(idx);
            } else {
                if !batch.is_empty() {
                    Self::flush_parallel_batch(
                        batch,
                        layers,
                        indegree,
                        edges,
                        ready,
                        slots,
                        world,
                        context,
                        stage,
                        orders,
                        timings.as_mut().map(|slot| &mut **slot),
                    );
                }
                if let SystemSlot::Parallel { func, .. } = &slots[idx] {
                    #[cfg(feature = "tracy")]
                    let _zone = redox_profile::zone_named(&system_name(orders, idx));
                    let start = timings.is_some().then(Instant::now);
                    func(world, &*context);
                    if let Some(start) = start
                        && let Some(out) = timings.as_mut()
                    {
                        record(idx, start, out);
                    }
                }
            }
        }

        if !batch.is_empty() {
            Self::flush_parallel_batch(
                batch,
                layers,
                indegree,
                edges,
                ready,
                slots,
                world,
                context,
                stage,
                orders,
                timings.as_mut().map(|slot| &mut **slot),
            );
        }
    }

    fn flush_parallel_batch(
        batch: &mut Vec<usize>,
        layers: &mut Vec<Vec<usize>>,
        indegree: &mut Vec<usize>,
        edges: &mut Vec<Vec<usize>>,
        ready: &mut VecDeque<usize>,
        slots: &[SystemSlot<Context>],
        world: &World,
        context: &Context,
        stage: Stage,
        orders: &[SystemOrder],
        timings: Option<&mut Vec<SystemTiming>>,
    ) {
        let mut timings = timings;
        // Metadata is borrowed straight from the slots — no clones (F12-06).
        // Batch entries are parallel slots by construction; the fallback
        // meta is never consulted for layering decisions.
        static NO_META: SystemMeta = SystemMeta {
            reads: Vec::new(),
            writes: Vec::new(),
            parallel: false,
        };
        parallel_layers_into_with(
            batch.len(),
            |pos| match &slots[batch[pos]] {
                SystemSlot::Parallel { meta, .. } => meta,
                SystemSlot::Sequential(_) => &NO_META,
            },
            layers,
            indegree,
            edges,
            ready,
        );

        // Estimated work of this layer from the last measured invocation
        // durations. Rayon task overhead makes parallelizing trivial systems
        // a pessimization (the parallel_10 bench regressed ~5x when layers
        // ran unconditionally), so layers below the threshold stay
        // sequential until their systems prove worth splitting.
        const PARALLEL_MIN_WORK_NS: u64 = 100_000;
        for layer in layers.iter() {
            let layer_work_ns: u64 = layer
                .iter()
                .map(|&layer_pos| match &slots[batch[layer_pos]] {
                    SystemSlot::Parallel { last_ns, .. } => last_ns.get(),
                    SystemSlot::Sequential(_) => 0,
                })
                .sum();
            if layer.len() < 2 || layer_work_ns < PARALLEL_MIN_WORK_NS {
                for &layer_pos in layer {
                    let slot_idx = batch[layer_pos];
                    let was_timing = timings.is_some();
                    let start = Instant::now();
                    let func = match &slots[slot_idx] {
                        SystemSlot::Parallel { func, .. } => func,
                        SystemSlot::Sequential(_) => continue,
                    };
                    #[cfg(feature = "tracy")]
                    let _zone = redox_profile::zone_named(&system_name(orders, slot_idx));
                    func(world, context);
                    let duration_ns = start.elapsed().as_nanos() as u64;
                    if let SystemSlot::Parallel { last_ns, .. } = &slots[slot_idx] {
                        last_ns.set(duration_ns);
                    }
                    if was_timing
                        && let Some(out) = timings.as_mut()
                    {
                        (*out).push(SystemTiming {
                            stage,
                            name: system_name(orders, slot_idx),
                            duration_ns,
                        });
                    }
                }
                continue;
            }

            // Multi-system layer: the systems are pairwise conflict-free by
            // construction (parallel_layers_into_with), so run them for real
            // in parallel instead of walking the layer sequentially. The
            // `Arc` clones are collected first so the scope never borrows the
            // slot list (which also holds non-`Sync` sequential closures).
            let mut tasks: Vec<(usize, Arc<dyn Fn(&World, &Context) + Send + Sync>)> =
                Vec::with_capacity(layer.len());
            for &layer_pos in layer {
                let slot_idx = batch[layer_pos];
                if let SystemSlot::Parallel { func, .. } = &slots[slot_idx] {
                    tasks.push((slot_idx, func.clone()));
                }
            }
            let (tx, rx) = std::sync::mpsc::channel::<(usize, u64)>();
            rayon::scope(|scope| {
                for (slot_idx, func) in &tasks {
                    let slot_idx = *slot_idx;
                    let tx = tx.clone();
                    let world_ref = SharedRef(world);
                    let context_ref = SharedRef(context);
                    scope.spawn(move |_| {
                        #[cfg(feature = "tracy")]
                        let _zone = redox_profile::zone_named(&system_name(orders, slot_idx));
                        let start = Instant::now();
                        func(world_ref.get(), context_ref.get());
                        let _ = tx.send((slot_idx, start.elapsed().as_nanos() as u64));
                    });
                }
            });
            drop(tx);
            let mut layer_results: Vec<(usize, u64)> = rx.try_iter().collect();
            layer_results.sort_by_key(|(slot_idx, _)| *slot_idx);
            for (slot_idx, duration_ns) in layer_results {
                if let SystemSlot::Parallel { last_ns, .. } = &slots[slot_idx] {
                    last_ns.set(duration_ns);
                }
                if let Some(out) = timings.as_mut() {
                    out.push(SystemTiming {
                        stage,
                        name: system_name(orders, slot_idx),
                        duration_ns,
                    });
                }
            }
        }
        batch.clear();
    }

    /// Runs all registered systems in order.
    pub fn run(&mut self, world: &mut World, context: &mut Context) {
        self.resolve_orders();
        world.begin_frame();
        let mut local_timings = Vec::new();
        let collect_timings = self.system_timing_enabled;

        let stages_in_order = [
            Stage::Input,
            Stage::Update,
            Stage::PhysicsSync,
            Stage::PostUpdate,
            Stage::RenderPrep,
            Stage::Render,
        ];

        for stage in stages_in_order {
            if let Some(systems) = self.systems.get_mut(&stage) {
                let orders = self.orders.get(&stage).map(Vec::as_slice).unwrap_or(&[]);
                let mut timings = collect_timings.then(|| &mut local_timings);
                if stage == Stage::PhysicsSync {
                    let mut steps = 0u32;
                    while steps < MAX_FIXED_STEPS {
                        let should_step = world
                            .get_resource::<Time>()
                            .is_some_and(|t| t.should_step_fixed());
                        if !should_step {
                            break;
                        }
                        Self::run_stage_parallel(
                            systems,
                            world,
                            context,
                            stage,
                            orders,
                            timings.as_mut().map(|slot| &mut **slot),
                            &mut self.batch_scratch,
                            &mut self.layers_scratch,
                            &mut self.indegree_scratch,
                            &mut self.edges_scratch,
                            &mut self.ready_scratch,
                        );
                        crate::commands::flush_commands(world);
                        world
                            .get_resource_mut::<Time>()
                            .expect("Time resource removed mid-frame")
                            .consume_fixed_step();
                        steps += 1;
                    }
                    if steps == MAX_FIXED_STEPS {
                        log::warn!("Fixed-step cap ({MAX_FIXED_STEPS}) hit; resetting accumulator");
                        world
                            .get_resource_mut::<Time>()
                            .expect("Time resource removed mid-frame")
                            .reset_accumulator();
                    } else if let Some(time) = world.get_resource_mut::<Time>() {
                        time.update_alpha();
                    }
                } else {
                    Self::run_stage_parallel(
                        systems,
                        world,
                        context,
                        stage,
                        orders,
                        timings.as_mut().map(|slot| &mut **slot),
                        &mut self.batch_scratch,
                        &mut self.layers_scratch,
                        &mut self.indegree_scratch,
                        &mut self.edges_scratch,
                        &mut self.ready_scratch,
                    );
                    crate::commands::flush_commands(world);
                }
            }
        }

        for hook in self.frame_end_hooks.iter_mut() {
            hook(world);
        }
        if collect_timings {
            self.frame_system_timings = local_timings;
            for timing in &self.frame_system_timings {
                self.system_history
                    .entry((timing.stage, timing.name.clone()))
                    .or_insert_with(|| WindowStats::new(SYSTEM_HISTORY_CAPACITY))
                    .push(timing.duration_ns);
            }
        }
    }
}

impl<Context> Default for Dispatcher<Context>
where
    Context: Send + Sync,
{
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labelled(label: &'static str) -> SystemOrder {
        SystemOrder::new().label(label)
    }

    #[test]
    fn dispatcher_runs_ordered_systems_and_skips_false_conditions() {
        let mut dispatcher: Dispatcher<Vec<&'static str>> = Dispatcher::new();
        dispatcher.add_system_ordered(Stage::Update, labelled("late").after("early"), |_, log| {
            log.push("late")
        });
        dispatcher.add_system_ordered(Stage::Update, labelled("early"), |_, log| log.push("early"));
        dispatcher.add_system_if(Stage::Update, |_, _| false, |_, log| log.push("skipped"));
        dispatcher.add_system_if(Stage::Update, |_, _| true, |_, log| log.push("ran"));

        let mut world = World::new();
        let mut log = Vec::new();
        dispatcher.run(&mut world, &mut log);
        assert_eq!(log, vec!["early", "late", "ran"]);
    }

    #[test]
    fn system_timing_records_each_dummy_system() {
        let mut dispatcher: Dispatcher<Vec<&'static str>> = Dispatcher::new();
        dispatcher.add_system_ordered(Stage::Update, labelled("a"), |_, _| {});
        dispatcher.add_system_ordered(Stage::Update, labelled("b"), |_, _| {});
        dispatcher.set_system_timing_enabled(true);
        let mut world = World::new();
        let mut ctx = Vec::new();
        dispatcher.run(&mut world, &mut ctx);
        assert_eq!(dispatcher.frame_system_timings().len(), 2);
        assert!(
            dispatcher
                .frame_system_timings()
                .iter()
                .any(|t| t.name == "a")
        );
    }

    #[test]
    fn system_timing_default_off_yields_empty() {
        let mut dispatcher: Dispatcher<()> = Dispatcher::new();
        dispatcher.add_system(Stage::Update, |_, ()| {});
        let mut world = World::new();
        dispatcher.run(&mut world, &mut ());
        assert!(dispatcher.frame_system_timings().is_empty());
    }

    #[test]
    fn history_accumulates_across_runs() {
        let mut dispatcher: Dispatcher<()> = Dispatcher::new();
        dispatcher.add_system_ordered(Stage::Update, labelled("a"), |_, ()| {});
        dispatcher.add_system_ordered(Stage::Update, labelled("b"), |_, ()| {});
        dispatcher.set_system_timing_enabled(true);
        let mut world = World::new();
        dispatcher.run(&mut world, &mut ());
        dispatcher.run(&mut world, &mut ());

        let history = dispatcher.system_history();
        assert_eq!(history.len(), 2);
        for entry in &history {
            assert_eq!(entry.stage, Stage::Update);
            assert_eq!(entry.samples, 2, "{}", entry.name);
            assert!(entry.p95_ns >= entry.p50_ns, "{entry:?}");
            assert!(entry.peak_ns >= entry.p95_ns, "{entry:?}");
            assert!(entry.mean_ns <= entry.peak_ns as f64, "{entry:?}");
        }
        assert!(history.iter().any(|e| e.name == "a"));
        assert!(history.iter().any(|e| e.name == "b"));
    }

    #[test]
    fn top_systems_sorted_desc_by_p95() {
        let mut dispatcher: Dispatcher<()> = Dispatcher::new();
        dispatcher.add_system_ordered(Stage::Update, labelled("busy"), |_, ()| {
            for _ in 0..200_000 {
                std::hint::spin_loop();
            }
        });
        dispatcher.add_system_ordered(Stage::Update, labelled("idle"), |_, ()| {});
        dispatcher.set_system_timing_enabled(true);
        let mut world = World::new();
        dispatcher.run(&mut world, &mut ());
        dispatcher.run(&mut world, &mut ());

        let top = dispatcher.top_systems(2);
        assert_eq!(top.len(), 2);
        assert!(
            top.windows(2).all(|pair| pair[0].p95_ns >= pair[1].p95_ns),
            "{top:?}"
        );
        assert_eq!(dispatcher.top_systems(1).len(), 1);
        assert_eq!(dispatcher.top_systems(1)[0].name, top[0].name);
        assert_eq!(dispatcher.top_systems(0).len(), 0);
    }

    #[test]
    fn history_empty_when_timing_disabled() {
        let mut dispatcher: Dispatcher<()> = Dispatcher::new();
        dispatcher.add_system_ordered(Stage::Update, labelled("a"), |_, ()| {});
        let mut world = World::new();
        dispatcher.run(&mut world, &mut ());
        assert!(dispatcher.system_history().is_empty());
        assert!(dispatcher.top_systems(4).is_empty());
    }

    #[test]
    fn independent_systems_in_a_layer_run_concurrently() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        use std::time::Duration;

        // Each system marks itself inside its body, records the peak number of
        // simultaneously-inside systems, then burns ~60 ms of work. The first
        // run teaches the adaptive gate the work size (sequential); the second
        // run must overlap (peak == 2) once the layer is worth parallelizing.
        let inside = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let make = |inside: Arc<AtomicUsize>, peak: Arc<AtomicUsize>| {
            move |_world: &World, _ctx: &()| {
                let now = inside.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                let deadline = Instant::now() + Duration::from_millis(60);
                while Instant::now() < deadline {
                    std::thread::yield_now();
                }
                inside.fetch_sub(1, Ordering::SeqCst);
            }
        };

        let mut dispatcher: Dispatcher<()> = Dispatcher::new();
        dispatcher.add_system_parallel(
            Stage::Update,
            SystemMeta::new().writes(&[TypeId::of::<u32>()]).parallel(true),
            make(inside.clone(), peak.clone()),
        );
        dispatcher.add_system_parallel(
            Stage::Update,
            SystemMeta::new().writes(&[TypeId::of::<u64>()]).parallel(true),
            make(inside.clone(), peak.clone()),
        );
        let mut world = World::new();
        dispatcher.run(&mut world, &mut ()); // measures both systems
        dispatcher.run(&mut world, &mut ()); // layer now exceeds the work gate
        assert_eq!(
            peak.load(Ordering::SeqCst),
            2,
            "both systems of the layer must overlap on the second run"
        );
    }
}
