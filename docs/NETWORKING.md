# Networking and ECS replication

Transport (UDP or deterministic loopback), reliable/unreliable/snapshot
channels, HELLO v2 validation and fragmentation are in `redox_net`
(see `docs/adr/0008-networking.md` and `docs/adr/0018-hello-cookie-fragmentation.md`).
This note covers replication on top: who sends what, and what it looks like
on the wire. `crates/redox_core/examples/demo_net.rs --selftest` is the runnable
reference (prediction + snapshot replication over loopback; voice via
`--selftest-voice`).

## Flow

```text
server world (authoritative)                 client world
  game systems move entities
        |
        v
replication_send_system (once per due tick, 30 Hz)
  - assigns NetId to new Replicate entities
  - quantizes registered components (bit payloads)
  - Spawn/Despawn lifecycle  ------ Reliable ------>  replication_receive_system
  - delta vs client's acked baseline -- Snapshots -->   applies changes,
        |                                              buffers Transform samples,
        +<------------- AckTick (Reliable) ------------  acks every applied tick
replication_interp_system (client, every frame)
  render pose = sample at (server_tick_estimate - 3 ticks)
```

## Replicating a component

1. Implement `redox_net::Replicated` for the component type (stable
   `TYPE_ID`, bit-level `write`/`read`, optional `interpolate`). `Transform`
   is built in: position quantized to 20 bits per axis over ±1024 m,
   rotation as smallest-three quaternions (12 bytes total). Scale is **not**
   transmitted in v1 — replicated transforms read back with unit scale.
2. Register it on both peers through the `ReplicationTypes` resource
   (`types.register::<MyComponent>()`); `Transform` is pre-registered by
   `NetPlugin`.
3. Mark server entities with `Replicate`. The send system assigns a stable
   `NetId` automatically. Clients materialize replicas as entities with
   `NetId` + `Remote`; locally simulated entities must not carry `Remote`.

## Wire behaviour and limits

- Lifecycle (`SpawnMsg`/`DespawnMsg`) rides the reliable channel, so a lost
  snapshot can never ghost an entity.
- Deltas are computed against each client's last *acknowledged* snapshot,
  so a lost snapshot is recovered by the next delta, not by retransmission.
- Per-tick snapshot budget is 8192 encoded bytes; overflow defers by
  oldest-sent-first aging (nothing starves). Application messages are
  capped at 64 KiB by fragmentation (reliable + snapshot channels);
  unreliable stays single-datagram.
- Interpolation: 3-tick delay behind the server-tick estimate, teleport
  snap beyond 10 m between samples, velocity extrapolation for at most
  0.25 s past the newest sample, then hold.
- Measured on the arena selftest (100 entities all moving every tick):
  a full delta is 2212 B/tick ≈ 64 KB/s per client before suppression of
  unchanged components — above the NET-02 aspiration of 30 KB/s at full
  motion; scenes with mostly-static entities stay far below it because
  unchanged components are not resent.
- The loopback transport has no HELLO handshake (trusted in-process wire);
  UDP peers always run the cookie handshake (ADR 0018).

## Prediction (local player only)

```text
client tick:  PendingInput -> step_character (immediate) -> buffer.push
              send InputPacket{last 3 inputs} (Unreliable)
server tick:  queued input (repeat <=3 ticks when missing, then idle)
              wish speed clamped -> step_character -> PredictedStateMsg (Reliable)
client ack:   match within 2 cm -> drop history
              mismatch -> restore server state, replay tail, smooth the
              visual error out over ~100 ms (snap beyond 0.5 m)
```

- The step is a pure function (`redox_physics::step_character`, fixed
  1/30 s); the classic `move_character_controllers` loop calls the same code,
  and the two paths are pinned bit-identical by tests.
- The game writes one `PendingInput` per tick and registers its player entity
  as `LocalPlayer` (client) / `PredictionServerState::players` (server).
  Remote players are interpolated by replication above, never predicted.
- Ground contact crosses the wire as a `NetId`, never a raw collider handle;
  platform carry survives rollback because the ground pose is part of the
  predicted state.

