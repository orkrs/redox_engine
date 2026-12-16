//! Behaviour of the CPU particle simulation.

use redox_math::Vec3;
use redox_vfx::{GpuParticle, ParticleBuffer, ParticleEmitter, ParticleSystem};

fn particle(life: f32) -> GpuParticle {
    GpuParticle::from_spawn(Vec3::ZERO, Vec3::new(1.0, 0.0, 0.0), Vec3::ONE, life, 0.1)
}

#[test]
fn push_stops_at_capacity() {
    let mut buf = ParticleBuffer::with_capacity(2);
    assert!(buf.push(particle(1.0)));
    assert!(buf.push(particle(1.0)));
    assert!(!buf.push(particle(1.0)), "third push must be rejected");
    assert_eq!(buf.alive_count(), 2);
    assert_eq!(buf.capacity(), 2);
}

#[test]
fn tick_moves_ages_and_compacts() {
    let mut buf = ParticleBuffer::with_capacity(4);
    buf.push(particle(0.05)); // dies in the first tick
    buf.push(particle(1.0));
    buf.tick(0.1, Vec3::ZERO);
    assert_eq!(buf.alive_count(), 1, "the short-lived particle is removed");
    let p = buf.as_slice()[0];
    assert!((p.position[0] - 0.1).abs() < 1e-5, "moved by velocity * dt");
    assert!((p.life - 0.9).abs() < 1e-5);
}

#[test]
fn gravity_accelerates_velocity() {
    let mut buf = ParticleBuffer::with_capacity(1);
    buf.push(particle(5.0));
    buf.tick(1.0, Vec3::new(0.0, -10.0, 0.0));
    assert!((buf.as_slice()[0].velocity[1] + 10.0).abs() < 1e-4);
}

#[test]
fn negative_delta_time_does_not_rewind() {
    let mut buf = ParticleBuffer::with_capacity(1);
    buf.push(particle(1.0));
    buf.tick(-1.0, Vec3::ZERO);
    assert_eq!(buf.alive_count(), 1);
    assert!((buf.as_slice()[0].life - 1.0).abs() < 1e-6);
}

#[test]
fn upload_bytes_cover_only_alive_particles() {
    let mut buf = ParticleBuffer::with_capacity(8);
    buf.push(particle(1.0));
    assert_eq!(buf.upload_bytes().len(), GpuParticle::STRIDE);
    assert_eq!(buf.upload_bytes_full().len(), 8 * GpuParticle::STRIDE);
    assert_eq!(GpuParticle::STRIDE, 64);
}

#[test]
fn emitter_spawns_at_its_rate() {
    let mut buf = ParticleBuffer::with_capacity(1000);
    let mut e = ParticleEmitter {
        spawn_rate: 100.0,
        ..Default::default()
    };
    let n = e.emit_into(&mut buf, 0.5, Vec3::ZERO, Vec3::Y);
    assert_eq!(n, 50);
    assert_eq!(buf.alive_count(), 50);
}

#[test]
fn system_respects_global_capacity_and_returns_budget() {
    let mut sys = ParticleSystem::with_capacity(10);
    let mut e = ParticleEmitter {
        spawn_rate: 1000.0,
        ..Default::default()
    };
    let spawned = sys.spawn_from_emitter(&mut e, 1.0, Vec3::ZERO, Vec3::Y);
    assert_eq!(spawned, 10, "only the buffer capacity fits");
    assert_eq!(sys.alive_count(), 10);
    assert!(
        e.alive <= 10,
        "rejected spawns are given back to the emitter"
    );
}

#[test]
fn clear_kills_everything() {
    let mut sys = ParticleSystem::with_capacity(4);
    sys.buffer_mut().push(particle(1.0));
    sys.buffer_mut().clear();
    assert_eq!(sys.alive_count(), 0);
}

#[test]
fn emitter_refills_after_its_particles_die() {
    let mut sys = ParticleSystem::with_capacity(4);
    let mut e = ParticleEmitter {
        max_particles: 1,
        spawn_rate: 1000.0,
        lifetime: 0.05,
        ..Default::default()
    };
    assert_eq!(sys.spawn_from_emitter(&mut e, 0.01, Vec3::ZERO, Vec3::Y), 1);
    assert_eq!(
        sys.spawn_from_emitter(&mut e, 0.01, Vec3::ZERO, Vec3::Y),
        0,
        "budget exhausted while its particle lives"
    );
    sys.tick(0.1); // the particle dies; the death is credited to this emitter
    assert_eq!(
        sys.spawn_from_emitter(&mut e, 0.01, Vec3::ZERO, Vec3::Y),
        1,
        "budget must be returned after death"
    );
}

#[test]
fn two_emitters_have_independent_budgets() {
    let mut sys = ParticleSystem::with_capacity(8);
    let mut short = ParticleEmitter {
        max_particles: 1,
        spawn_rate: 1000.0,
        lifetime: 0.05,
        ..Default::default()
    };
    let mut long = ParticleEmitter {
        max_particles: 1,
        spawn_rate: 1000.0,
        lifetime: 10.0,
        ..Default::default()
    };
    assert_eq!(
        sys.spawn_from_emitter(&mut short, 0.01, Vec3::ZERO, Vec3::Y),
        1
    );
    assert_eq!(
        sys.spawn_from_emitter(&mut long, 0.01, Vec3::ZERO, Vec3::Y),
        1
    );
    sys.tick(0.1); // only the short-lived particle dies
    assert_eq!(
        sys.spawn_from_emitter(&mut short, 0.01, Vec3::ZERO, Vec3::Y),
        1,
        "short emitter refills"
    );
    assert_eq!(
        sys.spawn_from_emitter(&mut long, 0.01, Vec3::ZERO, Vec3::Y),
        0,
        "long emitter is still at budget"
    );
}

#[test]
fn spawn_debt_is_capped_at_max_particles() {
    let mut buf = ParticleBuffer::with_capacity(1000);
    let mut e = ParticleEmitter {
        max_particles: 2,
        spawn_rate: 1_000_000.0,
        lifetime: 1.0,
        ..Default::default()
    };
    let n = e.emit_into(&mut buf, 10.0, Vec3::ZERO, Vec3::Y);
    assert_eq!(n, 2);
    assert!(
        e.accumulator <= 2.0,
        "accumulated debt must stay capped, got {}",
        e.accumulator
    );
}

#[test]
fn system_clear_credits_emitter_budgets() {
    let mut sys = ParticleSystem::with_capacity(4);
    let mut e = ParticleEmitter {
        max_particles: 1,
        spawn_rate: 1000.0,
        lifetime: 100.0,
        ..Default::default()
    };
    assert_eq!(sys.spawn_from_emitter(&mut e, 0.01, Vec3::ZERO, Vec3::Y), 1);
    assert_eq!(sys.spawn_from_emitter(&mut e, 0.01, Vec3::ZERO, Vec3::Y), 0);
    sys.clear();
    assert_eq!(sys.alive_count(), 0);
    assert_eq!(
        sys.spawn_from_emitter(&mut e, 0.01, Vec3::ZERO, Vec3::Y),
        1,
        "clear must return the emitter budget"
    );
}

#[test]
fn tick_counting_aggregates_deaths_by_owner() {
    let mut buf = ParticleBuffer::with_capacity(8);
    assert!(buf.push_owned(particle(0.01), 7));
    assert!(buf.push_owned(particle(0.01), 7));
    assert!(buf.push_owned(particle(0.01), 9));
    assert!(buf.push(particle(0.01))); // unowned
    assert!(buf.push_owned(particle(10.0), 9)); // survives
    let died = buf.tick_counting(0.1, Vec3::ZERO);
    assert_eq!(died, vec![(7, 2), (9, 1), (u32::MAX, 1)]);
    assert_eq!(buf.alive_count(), 1);
}

#[test]
fn forget_emitter_drops_its_pending_credit() {
    let mut sys = ParticleSystem::with_capacity(4);
    let mut e = ParticleEmitter {
        max_particles: 1,
        spawn_rate: 1000.0,
        lifetime: 0.05,
        ..Default::default()
    };
    assert_eq!(sys.spawn_from_emitter(&mut e, 0.01, Vec3::ZERO, Vec3::Y), 1);
    sys.tick(0.1); // particle dies; credit pending for this emitter
    sys.forget_emitter(&mut e);
    assert_eq!(e.owner_id, 0);
    assert_eq!(e.alive, 0);
    // Clean slate: a fresh budget, no double credit.
    assert_eq!(sys.spawn_from_emitter(&mut e, 0.01, Vec3::ZERO, Vec3::Y), 1);
    assert_eq!(sys.spawn_from_emitter(&mut e, 0.01, Vec3::ZERO, Vec3::Y), 0);
}

#[test]
fn invalid_particle_timesteps_are_noops_and_do_not_reduce_next_spawn() {
    let invalid = [-0.75, -0.0, 0.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY];
    let mut system = ParticleSystem::with_capacity(8);
    let mut emitter = ParticleEmitter {
        spawn_rate: 2.0,
        accumulator: 0.5,
        ..Default::default()
    };

    for dt in invalid {
        assert_eq!(
            system.spawn_from_emitter(&mut emitter, dt, Vec3::ZERO, Vec3::Y),
            0
        );
        assert_eq!(emitter.owner_id, 0);
        assert_eq!(emitter.accumulator, 0.5);
        assert_eq!(
            emitter.emit_into(system.buffer_mut(), dt, Vec3::ZERO, Vec3::Y),
            0
        );
        assert_eq!(emitter.accumulator, 0.5);
    }
    assert_eq!(
        system.spawn_from_emitter(&mut emitter, 0.25, Vec3::ZERO, Vec3::Y),
        1
    );

    let before = system.buffer().upload_bytes().to_vec();
    for dt in invalid {
        system.tick(dt);
        assert_eq!(system.buffer().upload_bytes(), before.as_slice());
    }
    system.tick(0.125);
    assert_ne!(system.buffer().upload_bytes(), before.as_slice());
}
