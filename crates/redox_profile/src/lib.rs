//! Opt-in Tracy profiling shim (F12-01, ADR 0021).
//!
//! CPU zones and frame marks for the external Tracy profiler, behind the
//! `tracy` feature. Without the feature every entry point is a compile-time
//! no-op: the [`Zone`] guard is an empty struct and [`init`] does nothing, so
//! instrumented code pays literally zero runtime cost.
//!
//! With the feature on, [`init`] starts the Tracy client once (the handle is
//! kept in a static for the process lifetime — dropping the last handle would
//! shut the client down and discard buffered data). Zones created before
//! [`init`] or while no client runs are inert: the guard checks
//! `Client::running()` instead of calling the raw `span!` macro, which
//! **panics** when no client is running.
//!
//! GPU zones live in `redox_render`'s profiler, which uses the re-exported
//! [`tracy_client`] types behind this same feature.

#![warn(missing_docs)]

/// The underlying client crate, re-exported for downstream GPU-zone wiring
/// (feature `tracy` only).
#[cfg(feature = "tracy")]
pub use tracy_client;

/// Starts the Tracy client (idempotent). Without the `tracy` feature this is
/// a no-op. Zones are safe to create before this is ever called.
pub fn init() {
    #[cfg(feature = "tracy")]
    {
        use std::sync::OnceLock;
        static CLIENT: OnceLock<tracy_client::Client> = OnceLock::new();
        let _ = CLIENT.get_or_init(|| tracy_client::Client::start());
    }
}

/// Whether a Tracy client is currently running (always `false` without the
/// `tracy` feature).
pub fn is_running() -> bool {
    #[cfg(feature = "tracy")]
    {
        tracy_client::Client::running().is_some()
    }
    #[cfg(not(feature = "tracy"))]
    {
        false
    }
}

/// Whether a Tracy server is connected and collecting (always `false`
/// without the `tracy` feature, and `false` with it while no server is
/// attached — the client is built with `ondemand`, so nothing is collected
/// until a server connects).
pub fn is_connected() -> bool {
    #[cfg(feature = "tracy")]
    {
        tracy_client::Client::is_connected()
    }
    #[cfg(not(feature = "tracy"))]
    {
        false
    }
}

/// Marks the end of a presented frame in Tracy (call after present).
pub fn frame_mark() {
    #[cfg(feature = "tracy")]
    if let Some(client) = tracy_client::Client::running() {
        client.frame_mark();
    }
}

/// RAII CPU zone guard: the zone ends when this value drops. With the `tracy`
/// feature off (or no client running) it is an inert empty struct.
pub struct Zone {
    #[cfg(feature = "tracy")]
    span: Option<tracy_client::Span>,
    #[cfg(not(feature = "tracy"))]
    _private: (),
}

impl Zone {
    /// An inert zone (no Tracy span), whatever the features.
    pub fn inactive() -> Self {
        #[cfg(feature = "tracy")]
        {
            Self { span: None }
        }
        #[cfg(not(feature = "tracy"))]
        {
            Self { _private: () }
        }
    }
}

/// Creates a zone with a runtime name (for dispatcher system labels, which
/// are `String`s). The zone's source location is the caller's.
#[track_caller]
pub fn zone_named(name: &str) -> Zone {
    #[cfg(feature = "tracy")]
    {
        let span = tracy_client::Client::running().map(|client| {
            let loc = std::panic::Location::caller();
            // Location has no function path; "" is fine — file:line identify the site.
            client.span_alloc(Some(name), "", loc.file(), loc.line(), 0)
        });
        Zone { span }
    }
    #[cfg(not(feature = "tracy"))]
    {
        let _ = name;
        Zone::inactive()
    }
}

/// Creates a zone with a call-site literal name; equivalent to
/// [`zone_named`], kept as a macro for the familiar `zone!("name")` shape.
#[macro_export]
macro_rules! zone {
    ($name:expr) => {
        $crate::zone_named($name)
    };
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn zones_without_init_or_the_feature_never_panic() {
        // Order-independent by design: the guard checks Client::running()
        // (or compiles away), so this is safe before init() and with the
        // feature off.
        let zone = zone_named("test-zone");
        drop(zone);
        let zone = crate::zone!("literal");
        drop(zone);
        frame_mark();
    }

    #[cfg(feature = "tracy")]
    #[test]
    fn init_starts_a_running_but_unconnected_client() {
        init();
        assert!(is_running(), "client runs after init without any server");
        // No Tracy server in CI: the client must simply not collect, and
        // zones/marks must not panic or block on exit (no flush-on-exit).
        assert!(!is_connected());
        let zone = zone_named("post-init");
        drop(zone);
        frame_mark();
    }
}
