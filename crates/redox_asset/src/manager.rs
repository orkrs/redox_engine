//! Central asset manager — ECS resource for loading and accessing assets.
//!
//! Built-in loaders (`ImageLoader`, `GltfLoader`) are registered by default;
//! use [`register_loader`](AssetManager::register_loader) to add or override
//! loaders, then use [`load_async`](AssetManager::load_async) to load by path.
//! Call [`update`](AssetManager::update) each frame to process completed loads
//! and emit ECS events.
//!
//! # Lifetime
//!
//! Handles stay `Copy`; ownership is explicit. Every `load_async`/`insert` call counts as one
//! owner, [`retain`](AssetManager::retain) adds one and [`release`](AssetManager::release)
//! drops one. At zero the asset is unloaded together with the dependencies registered with
//! [`add_dependency`](AssetManager::add_dependency) (each of which loses one owner).
//! With [`set_source`](AssetManager::set_source) bytes come from a folder or `.pak` instead of
//! the file system, and [`set_completion_budget`](AssetManager::set_completion_budget) spreads
//! finished loads over frames so streaming does not stall a frame.

use std::any::{Any, TypeId};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use flume::{Receiver, Sender};
use redox_ecs::World;

use crate::error::AssetError;
use crate::event::{AssetLoadFailedEvent, AssetLoadedEvent, AssetReloadedEvent};
use crate::handle::{AssetId, AssetStatus, Handle};
use crate::hot_reload::HotReloadWatcher;
use crate::loader::{AssetLoader, GltfLoader, GltfSceneData, ImageLoader};
use crate::pak::AssetSource;
use crate::queue::{Priority, TaskQueue};
use crate::storage::AssetStorage;

/// Task sent to the loader thread.
pub(crate) struct LoadTask {
    type_id: TypeId,
    id: AssetId,
    path: PathBuf,
    is_reload: bool,
    /// Request generation for `id` (ASSET-1): completions from older
    /// generations are dropped instead of overwriting a newer reload.
    generation: u64,
    /// Alternative byte source and the path inside it (`None`: read the file system).
    pub(crate) source: Option<(Arc<dyn AssetSource>, String)>,
    /// A closure to run instead of reading a file (streaming reads); the other fields are unused.
    job: Option<Box<dyn FnOnce() + Send>>,
}

/// Result sent back from the loader thread.
pub(crate) struct LoadComplete {
    pub(crate) type_id: TypeId,
    pub(crate) id: AssetId,
    pub(crate) path: PathBuf,
    pub(crate) is_reload: bool,
    pub(crate) generation: u64,
    pub(crate) result: Result<Box<dyn Any + Send + Sync>, String>,
}

/// Type-erased loader for the registry.
trait LoaderErased: Send + Sync + 'static {
    fn load(
        &self,
        path: &Path,
        bytes: &[u8],
        source: Option<(&dyn AssetSource, &str)>,
    ) -> Result<Box<dyn Any + Send + Sync>, crate::error::AssetError>;
    #[allow(dead_code)]
    fn extensions(&self) -> Vec<&'static str>;
}

struct LoaderWrapper<L: AssetLoader> {
    inner: L,
}

impl<L: AssetLoader> LoaderErased for LoaderWrapper<L> {
    fn load(
        &self,
        path: &Path,
        bytes: &[u8],
        source: Option<(&dyn AssetSource, &str)>,
    ) -> Result<Box<dyn Any + Send + Sync>, crate::error::AssetError> {
        // A loader that panics on hostile data must not take the loading thread down with it
        // (builds with `panic = "abort"` still abort; this protects dev builds and tools).
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match source {
            Some((source, rel)) => self.inner.load_from_source(rel, bytes, source),
            None => self.inner.load_from_path(path, bytes),
        }))
        .unwrap_or_else(|_| {
            Err(crate::error::AssetError::LoadFailed(format!(
                "the loader for {path:?} panicked on this file"
            )))
        })
        .map(|a| Box::new(a) as Box<dyn Any + Send + Sync>)
    }
    fn extensions(&self) -> Vec<&'static str> {
        self.inner.extensions()
    }
}

type LoaderRegistry = Arc<RwLock<HashMap<TypeId, Box<dyn LoaderErased>>>>;

fn worker_loop(
    registry: LoaderRegistry,
    queue: Arc<TaskQueue<LoadTask>>,
    tx: Sender<LoadComplete>,
) {
    while let Some(task) = queue.pop() {
        if let Some(job) = task.job {
            // A panicking job must not take the worker down with it.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
            continue;
        }
        let read = match &task.source {
            Some((source, rel)) => source.read(rel),
            None => std::fs::File::open(&task.path).and_then(|mut f| {
                let mut v = Vec::new();
                f.read_to_end(&mut v).map(|_| v)
            }),
        };
        let bytes = match read {
            Ok(b) => b,
            Err(e) => {
                let _ = tx.send(LoadComplete {
                    type_id: task.type_id,
                    id: task.id,
                    path: task.path,
                    is_reload: task.is_reload,
                    generation: task.generation,
                    result: Err(format!("{:?}", e)),
                });
                continue;
            }
        };

        let result = {
            let guard = match registry.read() {
                Ok(g) => g,
                Err(_) => {
                    let _ = tx.send(LoadComplete {
                        type_id: task.type_id,
                        id: task.id,
                        path: task.path.clone(),
                        is_reload: task.is_reload,
                        generation: task.generation,
                        result: Err("registry lock failed".to_string()),
                    });
                    continue;
                }
            };
            match guard.get(&task.type_id) {
                Some(loader) => loader
                    .load(
                        &task.path,
                        &bytes,
                        task.source
                            .as_ref()
                            .map(|(source, rel)| (source.as_ref(), rel.as_str())),
                    )
                    .map_err(|e| e.to_string()),
                None => {
                    drop(guard);
                    let _ = tx.send(LoadComplete {
                        type_id: task.type_id,
                        id: task.id,
                        path: task.path.clone(),
                        is_reload: task.is_reload,
                        generation: task.generation,
                        result: Err("no loader for type".to_string()),
                    });
                    continue;
                }
            }
        };
        let _ = tx.send(LoadComplete {
            type_id: task.type_id,
            id: task.id,
            path: task.path,
            is_reload: task.is_reload,
            generation: task.generation,
            result,
        });
    }
}

/// Central asset manager.
///
/// Insert as an ECS resource. Register loaders, then use `load_async` to load by path.
/// Call `update(world)` each frame to process completions and emit events.
pub struct AssetManager {
    /// Base path for asset resolution.
    pub base_path: PathBuf,
    /// Per-type storages.
    pub(crate) storages: HashMap<TypeId, Box<dyn Any + Send + Sync>>,
    /// Insert loaded asset into storage (type_id -> inserter).
    pub(crate) inserters: HashMap<TypeId, fn(&mut dyn Any, AssetId, Box<dyn Any + Send + Sync>)>,
    /// Mark asset as failed (type_id -> marker).
    pub(crate) failed_markers: HashMap<TypeId, fn(&mut dyn Any, AssetId)>,
    /// Path -> (type_id, asset_id) for cache and hot-reload.
    pub(crate) path_to_handle: HashMap<PathBuf, (TypeId, AssetId)>,
    /// Reverse index for `path_to_handle` (AST-05): unload drops one entry
    /// instead of scanning the whole table.
    pub(crate) id_to_path: HashMap<AssetId, PathBuf>,
    /// Cached `status_with_dependencies` results keyed by dependency epoch
    /// (AST-04); the epoch bumps on every status-affecting change.
    dep_cache: std::cell::RefCell<HashMap<AssetId, (u64, AssetStatus)>>,
    dep_epoch: std::cell::Cell<u64>,
    /// Loader registry (shared with worker thread).
    loaders: LoaderRegistry,
    /// Pending loads, most urgent first; shared with the worker threads.
    pub(crate) queue: Arc<TaskQueue<LoadTask>>,
    pub(crate) complete_tx: Sender<LoadComplete>,
    complete_rx: Receiver<LoadComplete>,
    /// Optional file watcher for hot-reload. When set, [`update`](Self::update) drains
    /// change events and re-queues loads for affected paths.
    pub watcher: Option<HotReloadWatcher>,
    /// Owners per live asset id.
    pub(crate) refs: HashMap<AssetId, u32>,
    /// Asset type per live id (needed to unload by id).
    pub(crate) kinds: HashMap<AssetId, TypeId>,
    /// Current request generation per live id (ASSET-1); bumped on every
    /// reload so late completions from older requests are dropped.
    pub(crate) generations: HashMap<AssetId, u64>,
    /// parent -> assets it keeps alive.
    deps: HashMap<AssetId, Vec<AssetId>>,
    /// Type-erased storage removal.
    removers: HashMap<TypeId, fn(&mut dyn Any, AssetId)>,
    /// Type-erased status lookup.
    statusers: HashMap<TypeId, fn(&dyn Any, AssetId) -> AssetStatus>,
    /// Where load bytes come from; `None` reads `base_path` on disk.
    pub(crate) source: Option<Arc<dyn AssetSource>>,
    /// Max finished loads applied per [`update`](Self::update).
    completion_budget: usize,
    /// Requested priority per asset that was queued.
    pub(crate) priorities: HashMap<AssetId, Priority>,
    /// Options for streamed files that must be decoded whole.
    pub(crate) stream_options: crate::loader::LoadOptions,
    /// Mip reads requested through the streaming API.
    pub(crate) mips: crate::stream::MipState,
    pub(crate) mip_channel: Option<(
        flume::Sender<crate::stream::MipReady>,
        flume::Receiver<crate::stream::MipReady>,
    )>,
    /// Optional load tracing: counters and caller stacks (F9-04).
    load_diag: crate::trace::LoadDiagnostics,
}

impl AssetManager {
    /// Creates a new asset manager with the given base path and a default number of loading
    /// threads (up to 4, leaving a core for the main thread).
    pub fn new(base_path: impl Into<PathBuf>) -> Self {
        let workers = std::thread::available_parallelism()
            .map_or(2, |n| n.get().saturating_sub(1))
            .clamp(1, 4);
        Self::with_workers(base_path, workers)
    }

    /// Creates a manager with `workers` loading threads (at least one). Several threads let a
    /// slow decode (a big Basis texture) run beside small loads; completion order is then not
    /// the request order, but results are always applied on the thread that calls
    /// [`update`](Self::update).
    pub fn with_workers(base_path: impl Into<PathBuf>, workers: usize) -> Self {
        let queue = Arc::new(TaskQueue::new());
        let (complete_tx, complete_rx) = flume::unbounded();
        // Pre-register the built-in loaders so common formats load out of
        // the box; callers may replace any slot via `register_loader`.
        let loaders: LoaderRegistry = Arc::new(RwLock::new(HashMap::new()));
        for _ in 0..workers.max(1) {
            let registry_clone = Arc::clone(&loaders);
            let complete_tx_worker = complete_tx.clone();
            let queue = Arc::clone(&queue);
            std::thread::spawn(move || worker_loop(registry_clone, queue, complete_tx_worker));
        }

        let mut manager = Self {
            base_path: base_path.into(),
            storages: HashMap::new(),
            inserters: HashMap::new(),
            failed_markers: HashMap::new(),
            path_to_handle: HashMap::new(),
            id_to_path: HashMap::new(),
            dep_cache: std::cell::RefCell::new(HashMap::new()),
            dep_epoch: std::cell::Cell::new(0),
            loaders,
            queue,
            complete_tx,
            complete_rx,
            watcher: None,
            refs: HashMap::new(),
            kinds: HashMap::new(),
            generations: HashMap::new(),
            deps: HashMap::new(),
            removers: HashMap::new(),
            statusers: HashMap::new(),
            source: None,
            completion_budget: usize::MAX,
            priorities: HashMap::new(),
            stream_options: crate::loader::LoadOptions::default(),
            mips: crate::stream::MipState::default(),
            mip_channel: None,
            load_diag: crate::trace::LoadDiagnostics::new(),
        };
        // Built-in formats; callers may replace any of them with `register_loader`.
        manager.register_loader::<image::DynamicImage, _>(ImageLoader);
        manager.register_loader::<GltfSceneData, _>(GltfLoader);
        manager
            .register_loader::<crate::loader::Ktx2Texture, _>(crate::loader::Ktx2Loader::default());
        manager
    }

    /// Enables hot-reload by creating a file watcher. Call [`watch`](HotReloadWatcher::watch)
    /// on `self.watcher` to add paths to watch.
    pub fn enable_hot_reload(&mut self) -> notify::Result<()> {
        self.watcher = Some(HotReloadWatcher::new()?);
        Ok(())
    }

    /// Registers a loader for asset type `T`. Required before calling `load_async::<T>`.
    pub fn register_loader<T, L>(&mut self, loader: L)
    where
        T: 'static + Send + Sync,
        L: AssetLoader<Asset = T> + 'static,
    {
        let type_id = TypeId::of::<T>();
        if let Ok(mut r) = self.loaders.write() {
            r.insert(type_id, Box::new(LoaderWrapper { inner: loader }));
        }

        self.inserters.entry(type_id).or_insert(|any, id, boxed| {
            if let Some(s) = any.downcast_mut::<AssetStorage<T>>()
                && let Ok(asset) = boxed.downcast::<T>()
            {
                s.insert(Handle::new(id), *asset);
            }
        });

        self.failed_markers.entry(type_id).or_insert(|any, id| {
            if let Some(s) = any.downcast_mut::<AssetStorage<T>>() {
                s.mark_failed(Handle::new(id));
            }
        });

        self.storages
            .entry(type_id)
            .or_insert_with(|| Box::new(AssetStorage::<T>::new()));
        self.register_type_ops::<T>();
    }

    pub(crate) fn register_type_ops<T: 'static + Send + Sync>(&mut self) {
        let type_id = TypeId::of::<T>();
        self.removers.entry(type_id).or_insert(|any, id| {
            if let Some(s) = any.downcast_mut::<AssetStorage<T>>() {
                s.remove(Handle::new(id));
            }
        });
        self.statusers.entry(type_id).or_insert(|any, id| {
            any.downcast_ref::<AssetStorage<T>>()
                .map_or(AssetStatus::Failed, |s| s.status(Handle::new(id)))
        });
    }

    /// Reads load bytes from `source` (a folder or `.pak`) instead of the file system.
    /// Paths given to `load_async` are then relative to the source root.
    pub fn set_source(&mut self, source: Arc<dyn AssetSource>) {
        self.source = Some(source);
    }

    /// Caps how many finished loads one [`update`](Self::update) applies, so heavy assets
    /// stream in over several frames. Default: unlimited.
    pub fn set_completion_budget(&mut self, per_frame: usize) {
        self.completion_budget = per_frame.max(1);
    }

    /// Returns the storage for type `T`, if it exists.
    pub fn storage<T: 'static + Send + Sync>(&self) -> Option<&AssetStorage<T>> {
        self.storages
            .get(&TypeId::of::<T>())
            .and_then(|s| s.downcast_ref::<AssetStorage<T>>())
    }

    pub(crate) fn storage_mut<T: 'static + Send + Sync>(&mut self) -> &mut AssetStorage<T> {
        let type_id = TypeId::of::<T>();
        self.storages
            .entry(type_id)
            .or_insert_with(|| Box::new(AssetStorage::<T>::new()));
        self.register_type_ops::<T>();
        self.storages
            .get_mut(&type_id)
            .and_then(|s| s.downcast_mut::<AssetStorage<T>>())
            .expect("type mismatch")
    }

    /// Inserts an already-loaded asset and returns a handle.
    pub fn insert<T: 'static + Send + Sync>(&mut self, asset: T) -> Handle<T> {
        let handle = Handle::new(AssetId::next());
        self.storage_mut::<T>().insert(handle, asset);
        self.track(handle.id, TypeId::of::<T>());
        handle
    }

    /// Returns a reference to a loaded asset.
    pub fn get<T: 'static + Send + Sync>(&self, handle: Handle<T>) -> Option<&T> {
        self.storage::<T>()?.get(handle)
    }

    /// Returns a mutable reference to a loaded asset.
    pub fn get_mut<T: 'static + Send + Sync>(&mut self, handle: Handle<T>) -> Option<&mut T> {
        self.storage_mut::<T>().get_mut(handle)
    }

    /// Returns the status of an asset.
    pub fn status<T: 'static + Send + Sync>(&self, handle: Handle<T>) -> AssetStatus {
        self.storage::<T>()
            .map(|s| s.status(handle))
            .unwrap_or(AssetStatus::Failed)
    }

    /// Resolves a relative path against the base path.
    pub fn resolve_path(&self, relative: &str) -> PathBuf {
        self.base_path.join(relative)
    }

    /// Starts an asynchronous load by path. Returns a handle immediately (status `Loading` until done).
    ///
    /// If this path was already loaded or is loading, returns the existing handle (cached).
    /// Requires a loader for `T` to be registered.
    pub fn load_async<T: 'static + Send + Sync>(
        &mut self,
        path: impl AsRef<Path>,
    ) -> Result<Handle<T>, AssetError> {
        self.load_async_with_priority(path, Priority::NORMAL)
    }

    /// Like [`load_async`](Self::load_async) with an explicit priority. Asking again for a path
    /// that is still waiting raises its priority to the higher of the two.
    pub fn load_async_with_priority<T: 'static + Send + Sync>(
        &mut self,
        path: impl AsRef<Path>,
        priority: Priority,
    ) -> Result<Handle<T>, AssetError> {
        let relative = path.as_ref().to_path_buf();
        let path = self.base_path.join(&relative);

        let type_id = TypeId::of::<T>();
        if let Some((tid, id)) = self.path_to_handle.get(&path)
            && *tid == type_id
        {
            let id = *id;
            *self.refs.entry(id).or_insert(0) += 1;
            let known = self.priorities.get(&id).copied().unwrap_or(Priority::LOW);
            if priority > known {
                self.set_priority_id(id, priority);
            }
            return Ok(Handle::new(id));
        }

        if !self
            .loaders
            .read()
            .map(|r| r.contains_key(&type_id))
            .unwrap_or(false)
        {
            return Err(AssetError::UnsupportedFormat(format!(
                "no loader registered for type_id {:?}",
                type_id
            )));
        }

        let id = AssetId::next();
        self.storage_mut::<T>().mark_loading(Handle::new(id));
        self.path_to_handle.insert(path.clone(), (type_id, id));
        self.id_to_path.insert(id, path.clone());
        self.track(id, type_id);
        self.load_diag.capture(id, relative.clone());

        let source = self.source.clone().map(|s| {
            let rel = relative.to_string_lossy().replace('\\', "/");
            (s, rel)
        });
        self.priorities.insert(id, priority);
        self.queue.push(
            priority,
            id,
            LoadTask {
                type_id,
                id,
                path,
                is_reload: false,
                generation: self.generations.get(&id).copied().unwrap_or(1),
                source,
                job: None,
            },
        );

        Ok(Handle::new(id))
    }

    /// Queues a reload for an already-known path (e.g. from hot-reload). Reuses the same handle.
    /// Bumps the request generation: completions from the previous request are
    /// dropped when they eventually arrive (ASSET-1).
    pub fn reload_async(&mut self, path: PathBuf, type_id: TypeId, id: AssetId) {
        let generation = self.generations.entry(id).or_insert(1);
        *generation += 1;
        let generation = *generation;
        let source = self.source.as_ref().map(|source| {
            let rel = path.strip_prefix(&self.base_path).unwrap_or(&path);
            (Arc::clone(source), rel.to_string_lossy().replace('\\', "/"))
        });
        self.queue.push(
            Priority::NORMAL,
            id,
            LoadTask {
                type_id,
                id,
                path,
                is_reload: true,
                generation,
                source,
                job: None,
            },
        );
    }

    /// Processes completed loads and emits ECS events. Call once per frame.
    /// If a hot-reload watcher is set, also processes file-change events and re-queues loads.
    pub fn update(&mut self, world: &mut World) {
        if let Some(w) = &mut self.watcher {
            for req in w.drain_reload_requests() {
                if let Some((type_id, id)) = self.path_to_handle.get(&req.path).copied() {
                    self.reload_async(req.path, type_id, id);
                }
            }
        }

        let mut applied = 0;
        while applied < self.completion_budget
            && let Ok(item) = self.complete_rx.try_recv()
        {
            applied += 1;
            if !self.kinds.contains_key(&item.id) {
                // Unloaded while the load was in flight: drop the result.
                self.load_diag.on_failed(item.id);
                continue;
            }
            let current_generation = self.generations.get(&item.id).copied().unwrap_or(0);
            if item.generation != current_generation {
                // A newer request superseded this one (ASSET-1): publishing
                // it would resurrect stale bytes over the current value.
                log::trace!(
                    "dropping stale completion for {:?} (generation {}, current {})",
                    item.id,
                    item.generation,
                    current_generation
                );
                continue;
            }
            self.bump_dep_epoch();
            match item.result {
                Ok(boxed) => {
                    self.load_diag.on_loaded(item.id);
                    if let (Some(storage_box), Some(inserter)) = (
                        self.storages.get_mut(&item.type_id),
                        self.inserters.get(&item.type_id),
                    ) {
                        inserter(storage_box.as_mut(), item.id, boxed);
                        log::trace!("Asset {:?} loaded: {:?}", item.id, item.path);

                        if let Some(ev) =
                            world.get_resource_mut::<redox_ecs::Events<AssetLoadedEvent>>()
                        {
                            ev.send(AssetLoadedEvent {
                                type_id: item.type_id,
                                id: item.id,
                                path: item.path.clone(),
                            });
                        }
                        if item.is_reload
                            && let Some(ev) =
                                world.get_resource_mut::<redox_ecs::Events<AssetReloadedEvent>>()
                        {
                            ev.send(AssetReloadedEvent {
                                type_id: item.type_id,
                                id: item.id,
                                path: item.path.clone(),
                            });
                        }
                    }
                }
                Err(msg) => {
                    self.load_diag.on_failed(item.id);
                    if let (Some(storage_box), Some(marker)) = (
                        self.storages.get_mut(&item.type_id),
                        self.failed_markers.get(&item.type_id),
                    ) {
                        marker(storage_box.as_mut(), item.id);
                    }
                    log::error!("Asset {:?} failed: {} ({:?})", item.id, msg, item.path);
                    if let Some(ev) =
                        world.get_resource_mut::<redox_ecs::Events<AssetLoadFailedEvent>>()
                    {
                        ev.send(AssetLoadFailedEvent {
                            type_id: item.type_id,
                            id: item.id,
                            path: item.path,
                            message: msg,
                        });
                    }
                }
            }
        }
    }

    /// Returns the path for a handle if it was loaded from a path (for hot-reload lookup).
    pub fn path_for_handle(&self, type_id: TypeId, id: AssetId) -> Option<&PathBuf> {
        self.path_to_handle
            .iter()
            .find(|(_, (tid, aid))| *tid == type_id && *aid == id)
            .map(|(p, _)| p)
    }

    /// Starts an async load with a custom closure (no path cache). Use for one-off loads.
    pub fn load_async_with<T, F>(&mut self, loader_fn: F) -> Handle<T>
    where
        T: 'static + Send + Sync,
        F: FnOnce() -> Result<T, String> + Send + 'static,
    {
        let handle = Handle::<T>::new(AssetId::next());
        self.storage_mut::<T>().mark_loading(handle);
        self.track(handle.id, TypeId::of::<T>());
        let complete_tx = self.complete_tx.clone();
        let id = handle.id;
        let type_id = TypeId::of::<T>();
        let generation = self.generations.get(&id).copied().unwrap_or(1);
        std::thread::spawn(move || {
            let result = loader_fn().map(|a| Box::new(a) as Box<dyn Any + Send + Sync>);
            let _ = complete_tx.send(LoadComplete {
                type_id,
                id,
                path: PathBuf::new(),
                is_reload: false,
                generation,
                result,
            });
        });
        handle
    }
}

// --- lifetime management ---

impl AssetManager {
    pub(crate) fn track(&mut self, id: AssetId, type_id: TypeId) {
        self.kinds.insert(id, type_id);
        self.refs.insert(id, 1);
        self.generations.entry(id).or_insert(1);
        self.bump_dep_epoch();
    }

    fn bump_dep_epoch(&self) {
        self.dep_epoch.set(self.dep_epoch.get().wrapping_add(1));
    }

    /// Number of owners of the asset (0 for unknown or unloaded ids).
    pub fn ref_count(&self, id: AssetId) -> u32 {
        self.refs.get(&id).copied().unwrap_or(0)
    }

    /// Adds an owner.
    pub fn retain<T: 'static + Send + Sync>(&mut self, handle: Handle<T>) {
        if let Some(count) = self.refs.get_mut(&handle.id) {
            *count += 1;
        }
    }

    /// Drops an owner. Returns `true` when that unloaded the asset.
    pub fn release<T: 'static + Send + Sync>(&mut self, handle: Handle<T>) -> bool {
        self.release_id(handle.id)
    }

    /// Declares that `parent` needs `child`: `child` gains an owner now and loses it when
    /// `parent` is unloaded. Returns `false` (and does nothing) for unknown ids and for
    /// edges that would close a dependency cycle (ASSET-2).
    pub fn add_dependency(&mut self, parent: AssetId, child: AssetId) -> bool {
        if parent == child || !self.refs.contains_key(&parent) || !self.refs.contains_key(&child) {
            return false;
        }
        if self
            .deps
            .get(&parent)
            .is_some_and(|list| list.contains(&child))
        {
            return true;
        }
        if self.reaches(child, parent) {
            log::warn!(
                "rejecting dependency edge {parent:?} -> {child:?}: would close a cycle"
            );
            return false;
        }
        self.deps.entry(parent).or_default().push(child);
        *self.refs.entry(child).or_insert(0) += 1;
        self.bump_dep_epoch();
        true
    }

    /// Whether `target` is reachable from `from` following dependency edges.
    fn reaches(&self, from: AssetId, target: AssetId) -> bool {
        let mut stack = vec![from];
        let mut seen = HashSet::new();
        while let Some(current) = stack.pop() {
            if current == target {
                return true;
            }
            if !seen.insert(current) {
                continue;
            }
            stack.extend_from_slice(self.dependencies(current));
        }
        false
    }

    /// Direct dependencies of an asset.
    pub fn dependencies(&self, id: AssetId) -> &[AssetId] {
        self.deps.get(&id).map_or(&[], Vec::as_slice)
    }

    /// Status of an asset by id, whatever its type.
    pub fn status_of(&self, id: AssetId) -> AssetStatus {
        let Some(type_id) = self.kinds.get(&id) else {
            return AssetStatus::Failed;
        };
        match (self.storages.get(type_id), self.statusers.get(type_id)) {
            (Some(storage), Some(status)) => status(storage.as_ref(), id),
            _ => AssetStatus::Failed,
        }
    }

    /// `Ready` when the asset and everything it depends on (transitively) is ready, `Loading`
    /// while any part still loads, `Failed` when any part failed or is unknown.
    ///
    /// Results are cached per dependency epoch (AST-04): the epoch bumps on
    /// tracked inserts, applied load completions, dependency edits and
    /// unloads, so a per-frame readiness poll over many assets does not
    /// re-walk (and re-allocate) the whole graph every frame.
    pub fn status_with_dependencies(&self, id: AssetId) -> AssetStatus {
        let epoch = self.dep_epoch.get();
        if let Some(&(cached_epoch, status)) = self.dep_cache.borrow().get(&id)
            && cached_epoch == epoch
        {
            return status;
        }
        let status = self.compute_status_with_dependencies(id);
        {
            let mut cache = self.dep_cache.borrow_mut();
            if cache.len() > 4096 {
                cache.clear();
            }
            cache.insert(id, (epoch, status));
        }
        status
    }

    fn compute_status_with_dependencies(&self, id: AssetId) -> AssetStatus {
        let mut stack = vec![id];
        let mut seen = std::collections::HashSet::new();
        let mut loading = false;
        while let Some(current) = stack.pop() {
            if !seen.insert(current) {
                continue;
            }
            match self.status_of(current) {
                AssetStatus::Failed => return AssetStatus::Failed,
                AssetStatus::Loading => loading = true,
                AssetStatus::Ready => {}
            }
            stack.extend_from_slice(self.dependencies(current));
        }
        if loading {
            AssetStatus::Loading
        } else {
            AssetStatus::Ready
        }
    }

    fn release_id(&mut self, id: AssetId) -> bool {
        let Some(count) = self.refs.get_mut(&id) else {
            return false;
        };
        *count -= 1;
        if *count > 0 {
            return false;
        }
        self.unload_id(id);
        true
    }

    fn unload_id(&mut self, id: AssetId) {
        self.load_diag.on_unload(id);
        self.refs.remove(&id);
        self.generations.remove(&id);
        self.priorities.remove(&id);
        // A load nobody wants any more must not occupy a worker.
        self.queue.cancel(id);
        self.drop_mips_of(id);
        if let Some(type_id) = self.kinds.remove(&id)
            && let (Some(storage), Some(remove)) =
                (self.storages.get_mut(&type_id), self.removers.get(&type_id))
        {
            remove(storage.as_mut(), id);
        }
        // AST-05: drop the path entry through the reverse index; the scan
        // remains only as a safety net for entries recorded before it existed.
        match self.id_to_path.remove(&id) {
            Some(path) => {
                self.path_to_handle.remove(&path);
            }
            None => {
                self.path_to_handle.retain(|_, (_, asset)| *asset != id);
            }
        }
        self.bump_dep_epoch();
        for child in self.deps.remove(&id).unwrap_or_default() {
            self.release_id(child);
        }
    }

    fn set_priority_id(&mut self, id: AssetId, priority: Priority) -> bool {
        self.priorities.insert(id, priority);
        self.queue.set_priority(id, priority)
    }

    /// Changes the priority of a load that has not started yet. Returns `false` when the asset
    /// is unknown or its load already began (the new priority then has no effect).
    pub fn set_priority<T: 'static + Send + Sync>(
        &mut self,
        handle: Handle<T>,
        priority: Priority,
    ) -> bool {
        self.refs.contains_key(&handle.id) && self.set_priority_id(handle.id, priority)
    }

    /// Runs `job` on a loading thread at `priority`. `key` identifies it for
    /// [`TaskQueue::cancel`] and [`TaskQueue::set_priority`].
    pub(crate) fn push_job(
        &mut self,
        priority: Priority,
        key: AssetId,
        job: impl FnOnce() + Send + 'static,
    ) {
        self.queue.push(
            priority,
            key,
            LoadTask {
                type_id: TypeId::of::<()>(),
                id: key,
                path: PathBuf::new(),
                is_reload: false,
                generation: 0,
                source: None,
                job: Some(Box::new(job)),
            },
        );
    }

    /// Loads waiting for a worker thread.
    pub fn pending_loads(&self) -> usize {
        self.queue.len()
    }

    /// Number of live (tracked) assets.
    pub fn live_assets(&self) -> usize {
        self.kinds.len()
    }

    /// Turns load tracing (total/current counters and caller stacks, F9-04) on or off.
    /// Turning it off clears retained stacks; counters keep running either way.
    pub fn enable_load_tracing(&mut self, on: bool) {
        self.load_diag.set_enabled(on);
    }

    /// Whether load tracing stacks are being captured.
    pub fn load_tracing_enabled(&self) -> bool {
        self.load_diag.is_enabled()
    }

    /// Completed loads counted by the tracer (reloads count again).
    pub fn total_loaded(&self) -> u64 {
        self.load_diag.total_loaded()
    }

    /// Assets currently counted as loaded.
    pub fn current_loaded(&self) -> u64 {
        self.load_diag.current_loaded()
    }

    /// Diagnostics snapshot (counters + traced caller stacks) for UI panels.
    pub fn load_snapshot(&self) -> crate::trace::LoadSnapshot {
        self.load_diag.snapshot()
    }
}

impl Drop for AssetManager {
    fn drop(&mut self) {
        // Lets the worker threads finish and exit.
        self.queue.close();
    }
}

impl Default for AssetManager {
    fn default() -> Self {
        Self::new("assets")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_and_retrieve() {
        let mut mgr = AssetManager::new(".");
        let handle = mgr.insert("test_asset".to_string());
        assert_eq!(mgr.status(handle), AssetStatus::Ready);
        assert_eq!(mgr.get(handle).unwrap(), "test_asset");
    }

    #[test]
    fn multiple_types() {
        let mut mgr = AssetManager::new(".");
        let h1 = mgr.insert(42u32);
        let h2 = mgr.insert("hello".to_string());
        assert_eq!(*mgr.get(h1).unwrap(), 42u32);
        assert_eq!(mgr.get(h2).unwrap(), "hello");
    }

    #[test]
    fn missing_asset() {
        let mgr = AssetManager::new(".");
        let handle = Handle::<String>::new(AssetId::next());
        assert_eq!(mgr.status(handle), AssetStatus::Failed);
        assert!(mgr.get(handle).is_none());
    }

    struct StringLoader;

    impl AssetLoader for StringLoader {
        type Asset = String;

        fn load(&self, bytes: &[u8]) -> Result<Self::Asset, AssetError> {
            Ok(String::from_utf8_lossy(bytes).into_owned())
        }

        fn extensions(&self) -> Vec<&'static str> {
            Vec::new()
        }
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn stale_completion_is_dropped_and_failed_reload_keeps_last_good() {
        let mut mgr = AssetManager::new(".");
        mgr.register_loader::<String, _>(StringLoader);
        let handle = mgr.insert("old".to_string());
        // Simulate the generation bump `reload_async` performs.
        mgr.generations.insert(handle.id, 2);
        let mut world = World::new();

        // A late completion from generation 1 must not overwrite anything.
        mgr.complete_tx
            .send(LoadComplete {
                type_id: TypeId::of::<String>(),
                id: handle.id,
                path: PathBuf::new(),
                is_reload: false,
                generation: 1,
                result: Ok(Box::new("stale".to_string())),
            })
            .unwrap();
        mgr.update(&mut world);
        assert_eq!(mgr.get(handle).unwrap(), "old");

        // A failed reload at the current generation keeps the last-good value.
        mgr.complete_tx
            .send(LoadComplete {
                type_id: TypeId::of::<String>(),
                id: handle.id,
                path: PathBuf::new(),
                is_reload: true,
                generation: 2,
                result: Err("boom".to_string()),
            })
            .unwrap();
        mgr.update(&mut world);
        assert_eq!(mgr.status(handle), AssetStatus::Ready);
        assert_eq!(mgr.get(handle).unwrap(), "old");

        // A current-generation success publishes normally.
        mgr.complete_tx
            .send(LoadComplete {
                type_id: TypeId::of::<String>(),
                id: handle.id,
                path: PathBuf::new(),
                is_reload: true,
                generation: 2,
                result: Ok(Box::new("new".to_string())),
            })
            .unwrap();
        mgr.update(&mut world);
        assert_eq!(mgr.get(handle).unwrap(), "new");
    }

    #[test]
    fn dependency_cycle_is_rejected() {
        let mut mgr = AssetManager::new(".");
        let a = mgr.insert("a".to_string());
        let b = mgr.insert("b".to_string());
        let c = mgr.insert("c".to_string());
        let d = mgr.insert("d".to_string());

        assert!(mgr.add_dependency(a.id, b.id));
        assert!(mgr.add_dependency(b.id, c.id));
        assert!(!mgr.add_dependency(c.id, a.id));
        assert!(mgr.dependencies(c.id).is_empty());

        // Diamond sharing is fine; closing it back to the root is not.
        assert!(mgr.add_dependency(b.id, d.id));
        assert!(mgr.add_dependency(c.id, d.id));
        assert!(!mgr.add_dependency(d.id, a.id));

        assert!(!mgr.add_dependency(a.id, a.id));
        assert!(mgr.add_dependency(a.id, b.id));
    }
}
