# Profiling: Tracy traces and RenderDoc captures (F12-01, F12-02)

Two external tools, both opt-in. Neither is required to build or run the
engine; without their features the binaries behave exactly as before.

## Tracy (CPU zones + GPU zones + frame marks)

Build with the `tracy` feature:

```sh
cargo run -p redox_core --features tracy --example demo_game
cargo run -p redox_core --features tracy --example demo_skinned
```

Then start the external Tracy server (`tracy-profiler`, from a Tracy 0.11+
release) and connect it to `127.0.0.1:8086`. The client is built with
`ondemand` + `only-localhost` (ADR 0021): nothing is collected until a server
connects, and nothing leaves the machine. Connecting mid-run starts the
trace from that moment.

What you see:

- **CPU zones per dispatcher system** — every system registered with the
  dispatcher gets a zone named by its label (or `#idx`), independent of the
  built-in `SystemTiming` gate. `AppBuilder` calls `redox_profile::init()`;
  the windowed examples call it in `main`.
- **Frame marks** after each present — one frame marker per presented frame.
- **GPU zones per frame-graph pass** — from the renderer's existing timestamp
  queries (`GpuProfiler`). One zone per pass interval, uploaded with real
  GPU tick timestamps. Vulkan, D3D12 and OpenGL adapters get GPU zones;
  Metal does not (Tracy has no Metal GPU context type) — CPU zones still work.

Costs, honestly: with the feature **off**, zones compile away entirely. With
it **on** and no server attached, you pay a `Client::running()` check and a
no-op span construction per system/frame. Enabling the feature also pulls a
C++ build (`tracy-client-sys` via `cc`) into that build.

CI smoke (`redox_profile` + dispatcher tests under `--features tracy`)
proves zones neither panic nor hang without a server; it cannot prove the
trace looks right — that needs a server and a GPU, which CI does not have.

## RenderDoc (frame captures, `.rdc`)

RenderDoc captures **presented** frames only, on the **Vulkan** path (also
DX12/GL in general, but that is the path these examples document). Two ways
to capture from the windowed examples (`demo_game`, `demo_skinned`):

1. **Zero-code route (primary):** launch under RenderDoc and press
   RenderDoc's own capture key (F12 by default):

   ```sh
   WGPU_BACKEND=vulkan renderdoccmd capture -w cargo run --example demo_game
   # then F12 in the running app; the .rdc lands in the capture template's cwd
   ```

   `WGPU_BACKEND=vulkan` matters: adapter selection is `Backends::all()` and
   may pick D3D12 on Windows. The startup log prints the chosen adapter.

2. **In-app key (convenience):** when the process runs under RenderDoc, the
   examples dlopen `librenderdoc` at startup and **F9** triggers a capture of
   the next presented frame (`TriggerCapture`). If the library is not
   loadable (typical bare Linux without injection), startup logs a hint and
   F9 logs a warning — nothing crashes. F9 was chosen over F12 precisely so
   the in-app key never double-triggers with RenderDoc's own default.

Limits:

- Windowed mode only. The offscreen `--screenshot`/`--golden` paths never
  present, so RenderDoc cannot capture them.
- Debug group labels name the frame-graph passes inside the capture; they do
  not trigger it.
- No capture at all usually means one of: wrong backend (set
  `WGPU_BACKEND=vulkan`), offscreen mode, or not launched under RenderDoc.

## See also

- `docs/adr/0021-tracy-client-opt-in.md` — why Tracy, why the shim crate, the
  exact pin, and the `ondemand`/`only-localhost` rationale.
- `docs/BENCHMARKS.md` — criterion numbers and the editor bench runner.
- `docs/KNOWN_LIMITS.md` — profiler honesty rules (n/a stays n/a).
