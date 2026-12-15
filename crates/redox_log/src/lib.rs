//! Crash-tail logging for RedOx (F12-03, ADR 0022): a `log`-crate facade with
//! a memory-mapped ring of the last 1024 lines, a bounded drop-oldest queue
//! drained by a writer thread into the run's log file, and a panic hook that
//! preserves the ring so the next startup can recover it as
//! `<stem>.previous-crash.log`.
//!
//! Adoption: call [`init`] once near process start and hold the returned
//! [`LogGuard`] until exit. Clean exit removes the ring; a crash leaves it
//! for the next run's sweep. All existing `log::info!` sites (ours and
//! third-party crates') feed the ring with no call-site changes.
//!
//! Honest mechanics (the `log` crate leaves no alternative): the message
//! string is formatted at the call site — `Arguments` borrows the caller's
//! stack frame and cannot cross to the writer thread. What the writer thread
//! owns is decoration (timestamps), encoding and file IO. The ring is
//! written synchronously at the call site, *before* queueing, so lines the
//! file queue drops still survive in the crash tail.

#![warn(missing_docs)]
#![deny(unsafe_code)]

mod names;
mod queue;
mod ring;
mod sweep;
mod writer;

use std::fs::{File, OpenOptions};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use fs2::FileExt;
use log::{Level, LevelFilter, Log, Metadata, Record};

pub use queue::Entry;
pub use ring::SnapshotError;

/// Default queue capacity (drop-oldest beyond this).
pub const DEFAULT_QUEUE_CAPACITY: usize = 8192;
/// Default recovered crash tails kept per log name.
pub const DEFAULT_KEEP_CRASH_TAILS: usize = 10;

/// Configuration for [`init`].
#[derive(Clone, Debug)]
pub struct Config {
    /// Log name; run files are `<name>.<stamp>.<pid>.log[.ring]`.
    pub name: String,
    /// Directory holding run files (created if missing).
    pub dir: PathBuf,
    /// Filter directives (`info,wgpu_core=warn` style). `None` falls back to
    /// the `RUST_LOG`, then `REDOX_LOG`, environment variables, then `info`.
    pub filter: Option<String>,
    /// Mirror every accepted record to stderr (parity with env_logger).
    pub mirror_stderr: bool,
    /// Bounded queue capacity; oldest entries are dropped beyond it.
    pub queue_capacity: usize,
    /// Recovered `<stem>.previous-crash.log` files kept per name.
    pub keep_crash_tails: usize,
}

impl Config {
    /// A config with defaults: mirror on, 8192-deep queue, keep 10 tails.
    pub fn new(name: impl Into<String>, dir: impl Into<PathBuf>) -> Self {
        Self {
            name: name.into(),
            dir: dir.into(),
            filter: None,
            mirror_stderr: true,
            queue_capacity: DEFAULT_QUEUE_CAPACITY,
            keep_crash_tails: DEFAULT_KEEP_CRASH_TAILS,
        }
    }

    /// Sets the filter string (see [`Config::filter`]).
    pub fn with_filter(mut self, filter: impl Into<String>) -> Self {
        self.filter = Some(filter.into());
        self
    }

    /// Sets stderr mirroring.
    pub fn with_mirror_stderr(mut self, mirror: bool) -> Self {
        self.mirror_stderr = mirror;
        self
    }

    /// Sets the bounded queue capacity.
    pub fn with_queue_capacity(mut self, capacity: usize) -> Self {
        self.queue_capacity = capacity;
        self
    }

    /// Sets how many recovered crash tails are kept.
    pub fn with_keep_crash_tails(mut self, keep: usize) -> Self {
        self.keep_crash_tails = keep;
        self
    }
}

/// Where initialization failed. Startup must never fail because logging did;
/// callers fall back to `env_logger` on error.
#[derive(Debug)]
pub enum InitError {
    /// Creating the directory, ring or log file, or registering the logger.
    Io(String),
    /// A logger was already installed in this process.
    AlreadyInitialized,
}

impl std::fmt::Display for InitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            InitError::Io(msg) => write!(f, "redox_log init: {msg}"),
            InitError::AlreadyInitialized => {
                write!(f, "redox_log init: a logger is already installed")
            }
        }
    }
}

impl std::error::Error for InitError {}

/// Live counters, pollable per frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct LogStats {
    /// Entries waiting in the queue.
    pub queue_depth: usize,
    /// Queue capacity.
    pub queue_capacity: usize,
    /// Lines written to the log file.
    pub lines_written: u64,
    /// Bytes written to the log file.
    pub bytes_written: u64,
    /// Lines evicted by the drop-oldest policy.
    pub lines_dropped: u64,
    /// Lines discarded after a writer failure.
    pub lines_discarded: u64,
    /// Whether the writer thread lost the file.
    pub writer_failed: bool,
    /// Last ring sequence number allocated.
    pub ring_sequence: u64,
}

/// The default log directory: `$REDOX_LOG_DIR` or `<temp>/redox-logs`.
pub fn default_dir() -> PathBuf {
    match std::env::var_os("REDOX_LOG_DIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => std::env::temp_dir().join("redox-logs"),
    }
}

static GLOBAL: OnceLock<Arc<Inner>> = OnceLock::new();

/// Counters of the running logger, if [`init`] succeeded in this process.
pub fn stats() -> Option<LogStats> {
    let inner = GLOBAL.get()?;
    Some(LogStats {
        queue_depth: inner.queue.depth(),
        queue_capacity: inner.queue.capacity(),
        lines_written: inner.writer_stats.lines_written.load(Ordering::Relaxed),
        bytes_written: inner.writer_stats.bytes_written.load(Ordering::Relaxed),
        lines_dropped: inner.queue.dropped(),
        lines_discarded: inner.writer_stats.lines_discarded.load(Ordering::Relaxed),
        writer_failed: inner.writer_stats.failed.load(Ordering::Acquire),
        ring_sequence: inner.seq.load(Ordering::Relaxed),
    })
}

/// Handle keeping the logger (and its writer thread / ring lock) alive.
/// Dropping it is the clean-exit path: drain, flush, invalidate and remove
/// the ring. After a panic the preserved flag keeps the ring for recovery.
pub struct LogGuard {
    inner: Arc<Inner>,
}

impl Drop for LogGuard {
    fn drop(&mut self) {
        let preserve = self.inner.preserve.load(Ordering::Acquire);
        close(&self.inner, preserve);
    }
}

/// Initializes the global logger. Sweeps dead runs first (recovering crash
/// tails), creates this run's ring + log file, spawns the writer thread,
/// registers the facade as the `log` logger and installs the panic hook.
///
/// Filter precedence: `RUST_LOG` env, then `REDOX_LOG`, then
/// [`Config::filter`], then `info`.
pub fn init(config: Config) -> Result<LogGuard, InitError> {
    if GLOBAL.get().is_some() {
        return Err(InitError::AlreadyInitialized);
    }
    std::fs::create_dir_all(&config.dir)
        .map_err(|e| InitError::Io(format!("create {}: {e}", config.dir.display())))?;

    let recovered = sweep::sweep(&config.dir, &config.name, config.keep_crash_tails);

    let stem = names::run_stem(&config.name, &names::stamp_now(), std::process::id());
    let ring_path = config.dir.join(names::ring_file_name(&stem));
    let ring = ring::Ring::create(&ring_path, std::process::id())
        .map_err(|e| InitError::Io(format!("create ring {}: {e}", ring_path.display())))?;
    // Exclusive lock held for the whole run: the sweep's liveness probe.
    let lock_file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&ring_path)
        .map_err(|e| InitError::Io(format!("open ring for lock: {e}")))?;
    lock_file
        .lock_exclusive()
        .map_err(|e| InitError::Io(format!("lock ring: {e}")))?;

    let log_path = config.dir.join(names::log_file_name(&stem));
    let log_file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .map_err(|e| InitError::Io(format!("open log {}: {e}", log_path.display())))?;

    let filter_source = std::env::var("RUST_LOG")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("REDOX_LOG")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .or_else(|| config.filter.clone())
        .unwrap_or_else(|| "info".into());
    let filter = Filter::parse(&filter_source);

    let queue = Arc::new(queue::DropOldestQueue::new(config.queue_capacity));
    let writer_stats = Arc::new(writer::WriterStats::default());
    let inner = Arc::new(Inner {
        filter,
        queue: queue.clone(),
        ring: Mutex::new(Some(ring)),
        ring_path,
        lock_file: Mutex::new(Some(lock_file)),
        seq: AtomicU64::new(0),
        preserve: AtomicBool::new(false),
        mirror_stderr: config.mirror_stderr,
        writer_stats: writer_stats.clone(),
        writer: Mutex::new(None),
    });
    let writer_handle = writer::spawn(log_file, queue, writer_stats);
    *inner.writer.lock().unwrap_or_else(|p| p.into_inner()) = Some(writer_handle);

    let facade: &'static Facade = Box::leak(Box::new(Facade {
        inner: inner.clone(),
    }));
    log::set_logger(facade).map_err(|_| InitError::AlreadyInitialized)?;
    log::set_max_level(facade.inner.filter.max_level());
    let _ = GLOBAL.set(inner.clone());
    install_panic_hook(inner.clone());

    for stem in &recovered {
        log::warn!(
            target: "redox_log",
            "recovered crash tail from {stem}.log.ring (see {stem}.previous-crash.log)"
        );
    }
    Ok(LogGuard { inner })
}

fn close(inner: &Inner, preserve: bool) {
    inner.queue.close();
    if let Some(handle) = inner
        .writer
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take()
    {
        let _ = handle.join();
    }
    if let Some(ring) = inner.ring.lock().unwrap_or_else(|p| p.into_inner()).take() {
        if !preserve {
            ring.invalidate();
        }
        let _ = ring.flush();
        drop(ring);
    }
    // Release the exclusive lock before removing the file (Windows).
    let _ = inner
        .lock_file
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take();
    if !preserve {
        let _ = std::fs::remove_file(&inner.ring_path);
    }
}

fn install_panic_hook(inner: Arc<Inner>) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        inner.preserve.store(true, Ordering::Release);
        let message = panic_message(info);
        let location = info
            .location()
            .map_or_else(|| "?".to_string(), |l| format!("{}:{}", l.file(), l.line()));
        let line = format!("PANIC {message} at {location}");
        if let Some(ring) = inner
            .ring
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
        {
            let seq = inner.seq.fetch_add(1, Ordering::Relaxed) + 1;
            ring.write_line(seq, &line);
            let _ = ring.flush();
        }
        previous(info);
    }));
}

/// Extracts a panic payload without invoking arbitrary `Display` impls
/// (a panicking Display inside the hook would abort mid-write).
fn panic_message(info: &std::panic::PanicHookInfo<'_>) -> String {
    let payload = info.payload();
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic".to_string()
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// The ring payload for one entry (decorated, no timestamp — file lines add it).
fn ring_line(entry: &Entry) -> String {
    format!("{} {}: {}", entry.level, entry.target, entry.message)
}

struct Inner {
    filter: Filter,
    queue: Arc<queue::DropOldestQueue>,
    ring: Mutex<Option<ring::Ring>>,
    ring_path: PathBuf,
    lock_file: Mutex<Option<File>>,
    seq: AtomicU64,
    preserve: AtomicBool,
    mirror_stderr: bool,
    writer_stats: Arc<writer::WriterStats>,
    writer: Mutex<Option<std::thread::JoinHandle<()>>>,
}

struct Facade {
    inner: Arc<Inner>,
}

impl Log for Facade {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        self.inner
            .filter
            .enabled(metadata.level(), metadata.target())
    }

    fn log(&self, record: &Record<'_>) {
        let inner = &self.inner;
        // The log macros do not consult enabled(); re-check before formatting.
        if !inner.filter.enabled(record.level(), record.target()) {
            return;
        }
        let entry = Entry {
            ts_ms: now_ms(),
            level: record.level(),
            target: record.target().to_string(),
            message: format!("{}", record.args()),
        };
        // Ring first, synchronously: a crash-tail line must survive even if
        // the queue below evicts this entry before the writer drains it.
        let seq = inner.seq.fetch_add(1, Ordering::Relaxed) + 1;
        if let Some(ring) = inner
            .ring
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
        {
            ring.write_line(seq, &ring_line(&entry));
        }
        if inner.mirror_stderr {
            // Reuse the already-formatted message (LOG-02): formatting
            // `record.args()` a second time here was pure waste.
            eprintln!("{} {}: {}", entry.level, entry.target, entry.message);
        }
        inner.queue.push(entry);
    }

    /// Waits (bounded) until the writer has drained the queue, then flushes
    /// stderr. The file buffer itself flushes on the writer's 100 ms cadence,
    /// so this guarantees queue drain, not instant file visibility (LOG-03).
    fn flush(&self) {
        use std::io::Write as _;

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while self.inner.queue.depth() > 0 && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
        let _ = std::io::stderr().flush();
    }
}

/// env_logger-style directives: bare levels apply globally, `target=level`
/// applies by target prefix (longest match wins). Unmatched targets are off
/// unless a bare level exists — the same rule `RUST_LOG=wgpu=info` users
/// expect. An empty filter means `info`.
#[derive(Clone, Debug)]
struct Filter {
    default: Option<LevelFilter>,
    rules: Vec<(String, LevelFilter)>,
}

impl Filter {
    fn parse(text: &str) -> Self {
        let mut default: Option<LevelFilter> = None;
        let mut rules = Vec::new();
        for directive in text.split(',') {
            let directive = directive.trim();
            if directive.is_empty() {
                continue;
            }
            if let Some((target, level)) = directive.split_once('=') {
                if let Some(level) = parse_level(level.trim()) {
                    rules.push((target.trim().to_string(), level));
                }
            } else if let Some(level) = parse_level(directive) {
                default = Some(level);
            }
        }
        if default.is_none() && rules.is_empty() {
            default = Some(LevelFilter::Info);
        }
        Self { default, rules }
    }

    fn enabled(&self, level: Level, target: &str) -> bool {
        let allowed = self
            .rules
            .iter()
            .filter(|(prefix, _)| target.starts_with(prefix.as_str()))
            .max_by_key(|(prefix, _)| prefix.len())
            .map_or(self.default, |(_, level)| Some(*level));
        match allowed {
            None | Some(LevelFilter::Off) => false,
            Some(max) => level <= max_level_to_level(max),
        }
    }

    fn max_level(&self) -> LevelFilter {
        self.rules
            .iter()
            .map(|(_, level)| *level)
            .chain(self.default)
            .max()
            .unwrap_or(LevelFilter::Off)
    }
}

fn parse_level(text: &str) -> Option<LevelFilter> {
    Some(match text.to_ascii_lowercase().as_str() {
        "off" | "0" => LevelFilter::Off,
        "error" | "1" => LevelFilter::Error,
        "warn" | "2" => LevelFilter::Warn,
        "info" | "3" => LevelFilter::Info,
        "debug" | "4" => LevelFilter::Debug,
        "trace" | "5" => LevelFilter::Trace,
        _ => return None,
    })
}

fn max_level_to_level(filter: LevelFilter) -> Level {
    match filter {
        LevelFilter::Off => Level::Error, // compared with <=, handled by caller below
        LevelFilter::Error => Level::Error,
        LevelFilter::Warn => Level::Warn,
        LevelFilter::Info => Level::Info,
        LevelFilter::Debug => Level::Debug,
        LevelFilter::Trace => Level::Trace,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_bare_level_and_targets() {
        let f = Filter::parse("info,wgpu_core=warn,naga=warn,winit=info");
        assert!(f.enabled(Level::Info, "redox_core::dispatcher"));
        assert!(!f.enabled(Level::Debug, "redox_core::dispatcher"));
        assert!(f.enabled(Level::Warn, "wgpu_core::device"));
        assert!(!f.enabled(Level::Info, "wgpu_core::device"));
        assert!(f.enabled(Level::Info, "winit::platform"));
        assert!(!f.enabled(Level::Trace, "winit::platform"));
        assert_eq!(f.max_level(), LevelFilter::Info);
    }

    #[test]
    fn filter_target_only_disables_the_rest() {
        let f = Filter::parse("wgpu=trace");
        assert!(f.enabled(Level::Trace, "wgpu::x"));
        assert!(!f.enabled(Level::Error, "redox_core"));
        let empty = Filter::parse("");
        assert!(empty.enabled(Level::Info, "anything"));
    }

    #[test]
    fn filter_off_silences_everything() {
        let f = Filter::parse("off");
        assert!(!f.enabled(Level::Error, "redox_core"));
        assert!(!f.enabled(Level::Trace, "wgpu"));
    }
}
