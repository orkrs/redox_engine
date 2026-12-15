# ADR 0022: `redox_log` crash-tail ring + background writer; memmap2/fs2 adopted

Status: accepted (F12-03; autonomous decision within the owner's Phase 12
scope, 2026-12-15)

## Context

Phase 12 (F12-03) requires crash diagnostics in the spirit of BRUTAL's
Monitor: a memory-mapped ring holding the last log lines so a crash leaves a
readable tail (`<stem>.previous-crash.log`) at next startup; a bounded
drop-oldest queue feeding a writer thread (formatting off game threads,
level-gated before formatting, drops counted); run naming
`<name>.<stamp>.<pid>` with a startup sweep of dead runs; clean exit removes
the ring. The watchdog subprocess stays optional/future (BRUTAL's own
subprocess sources are not in their repo — nothing to port).

Two spec wordings needed reinterpretation, both forced by the `log` crate
and matching BRUTAL's actual implementation:

- "Panic hook writes the last log into the ring": the hook cannot recover
  queued-but-unwritten lines. Instead the ring is written **synchronously at
  every log call** (before queueing), so queued lines are in the ring even
  when the file queue drops them; the hook writes only the panic record
  itself, bypassing queue and locks.
- "Formatting on the writer thread": `Record::args()` borrows the caller's
  stack frame and cannot cross threads. The message string is formatted at
  the call site (unavoidable); the writer thread owns decoration
  (timestamps), encoding and IO — BRUTAL's split as well.

## Decision

- **New leaf crate `redox_log`** implementing a `log::Log` facade: all
  existing `log::*!` call sites (ours and third-party crates') feed ring +
  file with zero rewrites. `init()` is once-per-process; on failure the host
  falls back to `env_logger` (startup never fails because logging did).
- **Deps (new external crates, leaf utilities):** `memmap2` (MIT/Apache-2.0,
  already transitive in the lockfile) for the ring; `fs2` (MIT/Apache-2.0)
  for the exclusive-lock liveness probe. Both pass the workspace deny
  allow-list without changes.
- **Ring:** 64 B header (magic/version/counts/pid) + 1024 slots × 4096 B,
  seqlock publish (seq=0 → fence → payload → seq), char-boundary truncation
  with marker, native endianness (same-machine only, stated in code).
  `unsafe` is confined to `ring.rs` (`#![deny(unsafe_code)]` at crate root).
- **Dead-run detection by lock probe, not pid:** the owner holds an
  exclusive `fs2` lock on its ring file for the whole run; the sweep
  snapshots rings it can lock (owner gone) and deletes them, leaving locked
  (live) and corrupt rings untouched. Pid appears only in names/telemetry.
- **Queue:** custom drop-oldest (cap 8192, eviction counted, never blocks
  callers beyond a brief mutex; poison-recovering locks so logging can never
  panic a caller). Writer flushes ≥ every 100 ms when dirty; IO failure
  drops the file, keeps draining, counts discards.
- **Level gate:** `set_max_level` fast-gates the macros; the facade
  re-checks its env_logger-style filter (`target=level` prefix rules, bare
  level global, unmatched off) before formatting. Precedence: `RUST_LOG` →
  `REDOX_LOG` → config → `info`.
- **Naming/sweep:** `<name>.<stamp>.<pid>` (UTC stamp, hand-rolled civil-date
  conversion — no time crate), strict stem parsing (foreign/archived files
  never swept), recovered tails pruned to the newest 10. Log-file rotation
  into archives is a follow-up, not in this change.
- **Adoption v1:** editor binary and courier example only. `App::run`'s
  `env_logger::try_init()` stays (already a no-op when a host logger exists);
  the editor's UI `EditorLog` buffer is not bridged (separate concern,
  recursion risk).
- **Acceptance:** `crates/redox_log/tests/crash_tail.rs` — subprocess child
  panics after logging; the next (clean) child recovers
  `previous-crash.log` containing the last line and the PANIC record, exits
  clean, and leaves no ring behind. Works under dev (unwind, preserve flag)
  and release (`panic=abort`, file simply remains).

## Consequences

- Every enabled `log()` call now does one atomic seq allocation, one ring
  slot write and one queue push (plus stderr mirror if enabled). Filtered-out
  levels cost only the macro gate.
- The ring file is 4 MiB per running process — acceptable for editor/games,
  stated here so nobody is surprised.
- Unfreeze/extend triggers: log rotation/archival, a watchdog subprocess
  (our own minimal binary), or bridging the editor UI log — each its own
  change with tests.
