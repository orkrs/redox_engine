# Known limits (editor / profiler)

## GPU pass timings in the Profiler tab

When the wgpu backend does not expose timestamp queries, GPU pass rows show **n/a** for duration. The editor does not estimate missing milliseconds.

Enable `TIMESTAMP_QUERY` on the device (see `redox_render::profiler::PROFILER_FEATURES`) for real GPU spans.

## CPU system spans

Dispatcher timing is **off by default** in a bare `Dispatcher`; `AppBuilder`
turns it on (`set_system_timing_enabled(true)`) so applications built through
it populate per-system history for the profiler. Tracy zones (feature
`tracy`, ADR 0021) are independent of this gate. See `docs/PROFILING.md`.