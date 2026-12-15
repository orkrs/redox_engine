use crate::components::{Kinematic, Velocity};
use crate::context::PhysicsContext;
use crate::shapes::CollisionLayers;
use rapier3d::prelude::RigidBodyHandle;
use redox_ecs::query::Query;
use redox_ecs::{Changed, Entity};
use redox_ecs::world::World;
use redox_math::{Quat, Transform, Vec3};
use std::cell::RefCell;
use std::collections::HashSet;

thread_local! {
    static TO_PHYSICS_SCRATCH: RefCell<Vec<(RigidBodyHandle, Option<Transform>, Option<Velocity>)>> =
        RefCell::new(Vec::with_capacity(256));
    static FROM_PHYSICS_SCRATCH: RefCell<Vec<(Entity, Vec3, Quat, Vec3, Vec3)>> =
        RefCell::new(Vec::with_capacity(256));
    static LAYERS_SCRATCH: RefCell<Vec<(Entity, CollisionLayers)>> =
        RefCell::new(Vec::with_capacity(64));
    static CHANGED_VELOCITY_SCRATCH: RefCell<HashSet<Entity>> =
        RefCell::new(HashSet::with_capacity(64));
}

/// Применяет изменения из ECS в физический движок без удаления ресурса и без аллокаций в куче.
///
/// Lifecycle (PHYS-1): bodies whose ECS entity was despawned are removed from
/// Rapier here — ECS despawn alone never touches the physics world.
/// Kinematic transforms go through next-position (PHYS-3). Velocities are
/// applied only when the `Velocity` component changed this frame and differs
/// from the body's current velocity (PHYS-2), so impulses applied directly to
/// Rapier survive and sleeping bodies are not woken by a no-op write.
pub fn sync_to_physics(world: &mut World) {
    TO_PHYSICS_SCRATCH.with(|scratch| {
        let mut updates = scratch.borrow_mut();
        updates.clear();
        let mut dead: Vec<Entity> = Vec::new();

        // One read pass over the active bodies (layers + transforms +
        // velocities collected together; the changed-velocity set lives in
        // reused thread-local scratch so a steady-state sync allocates
        // nothing). No-op entries — unchanged kinematic poses, unchanged
        // velocities — never enter the update buffer.
        CHANGED_VELOCITY_SCRATCH.with(|changed_scratch| {
            let mut changed_velocity = changed_scratch.borrow_mut();
            changed_velocity.clear();
            changed_velocity.extend(
                Query::<(Entity, &Velocity), Changed<Velocity>>::new()
                    .iter(world)
                    .map(|(entity, _)| entity),
            );
            LAYERS_SCRATCH.with(|layers_scratch| {
                let mut changed_layers = layers_scratch.borrow_mut();
                changed_layers.clear();
                if let Some(context) = world.get_resource::<PhysicsContext>() {
                    for (&entity, &body_handle) in context.active_bodies() {
                        if !world.is_alive(entity) {
                            dead.push(entity);
                            continue;
                        }
                        if let Some(&layers) = world.get_component::<CollisionLayers>(entity)
                            && context.applied_layers.get(&entity) != Some(&layers)
                        {
                            changed_layers.push((entity, layers));
                        }
                        if world.get_component::<Kinematic>(entity).is_some() {
                            if let Some(transform) =
                                world.get_component::<Transform>(entity).copied()
                            {
                                let unchanged = context
                                    .get_rigid_body_transform(body_handle)
                                    .is_some_and(|(pos, rot)| {
                                        pos == transform.translation && rot == transform.rotation
                                    });
                                if !unchanged {
                                    updates.push((body_handle, Some(transform), None));
                                }
                            }
                        } else if changed_velocity.contains(&entity)
                            && let Some(velocity) =
                                world.get_component::<Velocity>(entity).copied()
                        {
                            updates.push((body_handle, None, Some(velocity)));
                        }
                    }
                }
            });
        });

        // Mutable pass: prune dead bodies, apply changed layers, then updates.
        if let Some(context) = world.get_resource_mut::<PhysicsContext>() {
            for entity in dead {
                let _ = context.remove_rigid_body(entity);
            }
            LAYERS_SCRATCH.with(|layers_scratch| {
                for (entity, layers) in layers_scratch.borrow_mut().drain(..) {
                    match context.set_collider_layers(entity, layers) {
                        Ok(()) => {
                            context.applied_layers.insert(entity, layers);
                        }
                        Err(err) => {
                            log::warn!("Failed to apply collision layers to {entity:?}: {err:?}");
                        }
                    }
                }
            });
            for (body_handle, transform, velocity) in updates.drain(..) {
                if let Some(t) = transform {
                    context.set_rigid_body_next_transform(body_handle, t.translation, t.rotation);
                } else if let Some(v) = velocity
                    && context.rigid_body_velocity(body_handle) != Some((v.linvel, v.angvel))
                {
                    context.set_rigid_body_velocity(body_handle, v.linvel, v.angvel);
                }
            }
        }
    });
}

/// Забирает новые координаты из физического движка и обновляет ECS без удаления ресурса и без аллокаций.
pub fn sync_from_physics(world: &mut World) {
    FROM_PHYSICS_SCRATCH.with(|scratch| {
        let mut updates = scratch.borrow_mut();
        updates.clear();

        // 1. Read-only pass: read transforms and velocities from PhysicsContext for active non-kinematic bodies
        if let Some(context) = world.get_resource::<PhysicsContext>() {
            for (&entity, &body_handle) in context.active_bodies() {
                if world.get_component::<Kinematic>(entity).is_some() {
                    continue;
                }
                if let Some((pos, rot)) = context.get_rigid_body_transform(body_handle) {
                    let (linvel, angvel) = context
                        .rigid_body_velocity(body_handle)
                        .unwrap_or((Vec3::ZERO, Vec3::ZERO));
                    updates.push((entity, pos, rot, linvel, angvel));
                }
            }
        }

        // 2. Mutable pass: apply updates to ECS Transform components while recording PreviousTransform.
        // Rapier owns dynamic velocity (PHYS-2): publish the body's actual
        // velocity back into the `Velocity` component when one is present.
        // Unchanged poses/velocities are not written at all (PHYS-5), so a
        // sleeping or resting body does not churn change ticks every frame.
        for (entity, pos, rot, linvel, angvel) in updates.drain(..) {
            let pose_changed = world
                .get_component::<Transform>(entity)
                .is_some_and(|t| t.translation != pos || t.rotation != rot);
            if pose_changed {
                let current_transform =
                    *world.get_component::<Transform>(entity).expect("checked above");
                if let Some(transform) = world.get_component_mut::<Transform>(entity) {
                    transform.translation = pos;
                    transform.rotation = rot;
                }

                // Update PreviousTransform if present, or add it for render interpolation
                if let Some(prev) =
                    world.get_component_mut::<crate::components::PreviousTransform>(entity)
                {
                    prev.0 = current_transform;
                }
            }
            let velocity_changed = world
                .get_component::<Velocity>(entity)
                .is_some_and(|v| v.linvel != linvel || v.angvel != angvel);
            if velocity_changed
                && let Some(velocity) = world.get_component_mut::<Velocity>(entity)
            {
                velocity.linvel = linvel;
                velocity.angvel = angvel;
            }
        }
    });
}

/// Interpolates between previous physics tick transform and current physics transform using alpha [0..1].
pub fn interpolate_transform(prev: &Transform, current: &Transform, alpha: f32) -> Transform {
    Transform {
        translation: prev.translation.lerp(current.translation, alpha),
        rotation: prev.rotation.slerp(current.rotation, alpha),
        scale: prev.scale.lerp(current.scale, alpha),
    }
}

/// Выполняет шаг физической симуляции (Удобная обертка)
pub fn step_physics(world: &mut World, dt: f32) {
    if let Some(context) = world.get_resource_mut::<PhysicsContext>() {
        context.step(dt);
    }
}

/// Sends contact enter/exit events into the ECS when an `Events<ContactEvent>` resource exists.
fn send_contact_events(world: &mut World, contacts: Vec<crate::contacts::ContactEvent>) {
    if contacts.is_empty() {
        return;
    }
    if let Some(events) =
        world.get_resource_mut::<redox_ecs::Events<crate::contacts::ContactEvent>>()
    {
        for contact in contacts {
            events.send(contact);
        }
    }
}

/// Sends opt-in contact stay reports into the ECS when an `Events<ContactStay>` resource exists.
fn send_contact_stays(world: &mut World, stays: Vec<crate::contacts::ContactStay>) {
    if stays.is_empty() {
        return;
    }
    if let Some(events) =
        world.get_resource_mut::<redox_ecs::Events<crate::contacts::ContactStay>>()
    {
        for stay in stays {
            events.send(stay);
        }
    }
}

/// One physics frame: KCC, Rapier step, trigger + raycast ECS events (no resource removal).
pub fn tick_physics(world: &mut World, dt: f32) {
    crate::joint_component::sync_joints(world);
    crate::character::move_character_controllers(world, dt);
    step_physics(world, dt);

    let (triggers, raycasts, contacts, stays) = {
        if let Some(context) = world.get_resource_mut::<PhysicsContext>() {
            (
                context.drain_trigger_events(),
                context.drain_raycast_results(),
                context.drain_contact_events(),
                context.drain_contact_stays(),
            )
        } else {
            (Vec::new(), Vec::new(), Vec::new(), Vec::new())
        }
    };

    send_contact_events(world, contacts);
    send_contact_stays(world, stays);

    if !triggers.is_empty() {
        if let Some(events) =
            world.get_resource_mut::<redox_ecs::Events<crate::trigger::TriggerEnter>>()
        {
            for (started, enter) in &triggers {
                if *started {
                    events.send(*enter);
                }
            }
        }
        if let Some(events) =
            world.get_resource_mut::<redox_ecs::Events<crate::trigger::TriggerExit>>()
        {
            for (started, enter) in &triggers {
                if !*started {
                    events.send(crate::trigger::TriggerExit {
                        sensor: enter.sensor,
                        other: enter.other,
                    });
                }
            }
        }
    }

    if !raycasts.is_empty()
        && let Some(events) =
            world.get_resource_mut::<redox_ecs::Events<crate::raycast::RaycastResult>>()
    {
        for res in raycasts {
            events.send(res);
        }
    }
}
