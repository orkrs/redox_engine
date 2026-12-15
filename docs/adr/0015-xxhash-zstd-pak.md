# ADR 0015: XXH64/XXH3 cache hashing and zstd as an opt-in pak codec

Status: accepted (F9-07; measured 2026-12-15 on Linux, Intel Core i5-12400F,
release profile, `cargo test -p redox_asset --release --test guid_and_pak
codec_sizes -- --ignored --nocapture`)

## Context

Persisted hashes and pack compression were FNV-1a and LZ4-only. F9-07 offered
the leaf utilities the owner pre-approved (`xxhash-rust`, `zstd`): XXH64 for
asset content hashing, XXH3 for shader-variant and VG cache keys, and zstd
frames as pak codec 2 next to LZ4 (codec 1).

Hash throughput on a 1 MiB corpus (20 reps, `black_box`-guarded):

| Hash | MB/s |
|---|---|
| FNV-1a (previous) | 988 |
| XXH64 seed 0 | 15 715 |
| XXH3-64 | 28 793 |

Pak codec results on the same 1 MiB synthetic corpus (one entry, highly
compressible pattern; textures stay raw in real packs):

| Codec | Pak bytes | Pack time | Open+read (mean) |
|---|---|---|---|
| stored | 1 048 642 | 0.001 s | 0.145 ms |
| LZ4 | 5 375 | <0.001 s | 0.129 ms |
| zstd level 1 | 4 767 | 0.001 s | 0.204 ms |
| zstd level 3 | 4 902 | 0.001 s | 0.201 ms |
| zstd level 5 | 7 563 | 0.001 s | 0.216 ms |

zstd level 1 is 11.3% smaller than LZ4 here, with open+read 1.58x slower
(absolute delta ~0.07 ms on a 1 MiB entry, file open included). Level 5 is
larger than level 1 on this corpus — small, already-tiny inputs do not
reward higher levels.

Fixed XXH64 vectors are pinned in tests (`content_hash(b"")`,
`content_hash(b"abc")`).

## Decision

**Adopt XXH64 for `redox_asset::content_hash` and XXH3 for the matgraph
variant key and the VG/DAG cache keys. Ship zstd as pak codec 2, opt-in via
`PakCompression::Zstd(level)` / `redox_cook pack --codec zstd`; LZ4 stays
the `--compress` default.** The pak format version stays 2 (additive codec;
older readers reject codec 2 cleanly as unknown).

Rationale: hashing is 16-29x faster, which matters on large assets and VG
cache keys, and the one-time invalidation (`.meta` source hashes, pak index
hashes, `.cache/vg`, matgraph shader-cache filenames) is a single re-cook.
zstd's size win over LZ4 is real but modest on this corpus and its read path
is slower, so it is the right tool for distribution packs, not the hot
default. Independent frames per entry preserve random access.

## Consequences

- Existing `.meta` files mark assets outdated once and re-cook; `.cache/vg`
  and matgraph disk caches regenerate. No mixed old/new hashes: the switch
  is atomic in `content_hash`.
- Self-consistent FNV copies that only verify their own output
  (`pipeline_cache` blob checksum, `world_bin` checksums, `pcg` name hash)
  intentionally stay FNV-1a; they are not shared cache keys.
- Cook: `--compress` still means LZ4; `--codec zstd [--zstd-level N]` opts
  into codec 2. Readers keep both LZ4 and zstd branches forever.
- Revisit the default if a real project pack measures >=10% smaller with
  zstd at a read latency the game can absorb; the codec switch is per-pack.
