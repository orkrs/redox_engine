# ADR 0013: wasmi stays the default script backend; wasmtime is opt-in

Status: accepted (F6-04; deny verified green 2026-12-14 with cargo-deny 0.22.3)

## Context

`redox_script` ships two backends behind `BackendKind`: the `wasmi`
interpreter (default) and the `wasmtime` Cranelift JIT (cargo feature
`wasmtime`, 548-line backend implementation). F6-04 offered two exits:
fix the `cargo deny` problems in the Cranelift tree and make wasmtime the
default, or record wasmi-only in an ADR.

Measured state (2026-12-14):

- `cargo deny check` on the default-feature graph was RED on fresh
  advisories, not on Cranelift: `url` 2.5.8 (RUSTSEC-2026-0592) and
  `serde_json` 1.0.154 (RUSTSEC-2026-0649/-0650/-0651), plus three stale
  `ignore` entries whose crates had already left the tree.
- After `cargo update -p url -p serde_json` (url 2.5.9, serde_json
  1.0.157) and removing the stale ignores, deny is green (`exit 0`,
  advisories/bans/licenses/sources ok) for BOTH the default graph and the
  graph with the wasmtime/Cranelift stack resolved into the lockfile
  (`cargo tree -p redox_script --features wasmtime`). The Cranelift tree
  introduces no license or advisory violations under the current policy;
  duplicate-version findings remain warnings by config.
- `cargo check -p redox_script --features wasmtime` is green: the JIT
  backend is functional, not a stub.

## Decision

**wasmi-only as the default.** `ScriptRuntime::new` keeps constructing the
wasmi backend; wasmtime remains an opt-in cargo feature
(`--features wasmtime` + `BackendKind::Wasmtime`) for workloads that
measure a need for JIT speed.

Rationale: making wasmtime the default would force the Cranelift stack
(13+ crates, long compile times, platform variance in JIT availability)
onto every consumer and every CI job, including wasm32-adjacent and
low-end targets where wasmi's pure-Rust portability is the point. The
interpreter is fast enough for gameplay-overhead scripting (tail-call
dispatch, fuel limits), and nothing in-tree currently profiles as
script-bound. The deny problem that motivated this ADR turned out to be
unrelated to Cranelift and is fixed either way.

## Consequences

- `deny.toml` carries no ignored advisories; lockfile pins url 2.5.9 /
  serde_json 1.0.157 (advisory-free as of the check date).
- The wasmtime feature keeps compiling in CI-adjacent checks only when
  enabled; default builds never link Cranelift.
- Revisit if a profiled title shows script CPU-bound on interpreter
  dispatch, or wasmi upstream stalls; switching the default then is a
  one-line `BackendKind` choice because the backend is already complete.
