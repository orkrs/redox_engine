# ADR 0018: HELLO cookie validation, optional shared-secret MAC, and fragmentation

Status: accepted (F10-01; autonomous decision within the owner's Phase 10
scope, 2026-12-15)

## Context

`UdpTransport` allocated a player slot and answered `ACCEPT` for any
datagram with a `HELLO` class byte — source-address spoofing squatted slots,
rotating-source floods grew the peer map unboundedly, and `receive_all`
drained the socket without budget. Payloads over 1200 bytes were rejected
outright on every channel ("fragmentation is not implemented"), which capped
snapshots at 1187 bytes. ADR 0008 was still *proposed* with these open.

Decisions taken (dossier D1-D8):

- **D1/D2 (auth model + crypto):** stateless return-routability cookie
  (`HELLO1{ver,nonce} -> CHALLENGE{cookie} -> HELLO2{nonce,cookie} ->
  ACCEPT`), cookie = truncated HMAC-SHA256 over (source addr, nonce, 300 s
  epoch window) under a random per-instance key. A shared secret is optional:
  transports built with `*_with_secret` additionally require
  `MAC = HMAC(secret, cookie||nonce)` in HELLO2 and prove it back in ACCEPT.
  `NetPlugin` derives the secret from `REDOX_NET_SECRET` when set. Cookie-only
  remains the default, so existing callers/tests are unchanged. Deps added:
  `sha2`, `hmac`, `getrandom` (workspace deny policy already allows BSD/MIT).
- **D3 (wire compat):** flag-day break accepted (pre-1.0, ADR 0008 never
  confirmed). Legacy empty HELLOs are dropped; reliable payloads gained a
  1-byte tag; snapshot fragments are a new frame kind (4).
- **D4 (size cap):** `MAX_MESSAGE_BYTES = 64 KiB` for reliable and snapshot
  channels (≤56 fragments/message). Unreliable stays single-datagram.
- **D5 (scope):** fragmentation for reliable (below ARQ, per-fragment
  retransmit via the existing machinery) and snapshots (new frame kind,
  newest-wins reassembly, 1 s partial expiry). Unreliable unchanged.
- **D6 (limits):** per-address HELLO token bucket (burst 8, refill 4/s),
  global challenge bucket (256/s), 1024 datagrams processed per poll,
  transport peer cap 16 with `BYE{Full}` *without* allocating, oversized
  datagrams dropped before inboxing, idle buckets swept after 60 s.
  Counters exposed as `TransportStats`.
- **D7 (scope of auth):** `UdpTransport` only; the loopback transport has no
  handshake by design (in-process trusted wire). Per-datagram session MACs
  against spoofed `BYE`/`DATA` from a known address are deferred (ADR 0008's
  encryption deferral); the cookie stops slot squatting and floods, which
  are the F10-01 acceptance risks.
- **D8:** this ADR; ADR 0008 remains `proposed` and is amended by reference
  here, not rewritten.

## Decision

**Accepted as above.** Spam-HELLO flood tests, wrong-secret rejection,
HELLO2 replay rejection across source addresses, and 32 KiB
snapshot+reliable delivery over real UDP are green (`tests/udp_auth.rs`,
`tests/loopback.rs`).

## Consequences

- Peers must both speak HELLO v2 (+ reliable tags); mixed-version peers fail
  closed (timeout), never half-open.
- Reassembly memory is bounded by `MAX_MESSAGE_BYTES` per in-flight message
  per peer; snapshot partials expire after 1 s.
- Anyone can still complete the cookie handshake from a real address; real
  adversaries are bounded by the player cap and bucket limits, not identity.
  Deployments needing identity set `REDOX_NET_SECRET` (or the `_with_secret`
  constructors).
