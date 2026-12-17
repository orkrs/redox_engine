//! Commands that work on the domain state (world, selection, log).
//!
//! Each command that changes the world runs as one named transaction of the undo history.

use crate::command::EditorCommand;
use crate::context::EditorContext;
use crate::guid::GuidResolver;
use crate::undo::{UndoCommand, capture_entity};
use redox_ecs::Entity;
use redox_math::Transform;
use redox_reflect::EntitySnapshot;

/// Records the creation of `entity` in the open transaction. The entity and its components must
/// already be in the world; the caller opens and commits the transaction.
pub fn record_spawn(ctx: &EditorContext, entity: Entity) {
    let guid = GuidResolver::ensure(&mut ctx.world.lock(), entity);
    let snapshot = snapshot_of(ctx, entity);
    ctx.undo.lock().push(UndoCommand::Spawn { guid, snapshot });
}

/// Captures the registered components of `entity`.
fn snapshot_of(ctx: &EditorContext, entity: Entity) -> EntitySnapshot {
    let world = ctx.world.lock();
    let registry = ctx.registry.lock();
    capture_entity(&world, entity, &registry)
}

/// Spawns an entity with `transform`; the caller records it.
fn spawn_with_transform(ctx: &EditorContext, transform: Transform) -> Entity {
    let mut world = ctx.world.lock();
    let entity = world.spawn(); // undo: tx
    world.add_component(entity, transform); // undo: tx
    entity
}

/// Spawns an entity with a default transform and a new guid, and selects it.
pub struct CreateEntity;

impl EditorCommand for CreateEntity {
    fn id(&self) -> &str {
        "create_entity"
    }

    fn label(&self) -> &str {
        "> Create Empty Entity"
    }

    fn execute(&self, ctx: &EditorContext) {
        ctx.undo.lock().begin("Create Entity");
        let entity = spawn_with_transform(ctx, Transform::default());
        record_spawn(ctx, entity);
        ctx.undo.lock().commit();
        ctx.selection.lock().set_primary(Some(entity));
        ctx.log.info(format!("Created entity #{}", entity.id()));
    }
}

/// Copies the selected branch and registered components with fresh GUIDs,
/// moves the copied root one local unit along X, and selects it.
pub struct DuplicateEntity;

impl EditorCommand for DuplicateEntity {
    fn id(&self) -> &str {
        "duplicate"
    }

    fn label(&self) -> &str {
        "> Duplicate Entity"
    }

    fn execute(&self, ctx: &EditorContext) {
        let primary = ctx.selection.lock().primary;
        let Some(source) = primary else {
            return;
        };
        let result = {
            let mut world = ctx.world.lock();
            let registry = ctx.registry.lock();
            duplicate_branch(&mut world,&registry,source)
        };
        match result {
            Ok((copy,command)) => {
                let mut undo = ctx.undo.lock();
                undo.begin("Duplicate Entity");
                undo.push(command);
                undo.commit();
                ctx.selection.lock().set_primary(Some(copy));
                ctx.log.info(format!("Duplicated branch #{} → #{}",source.id(),copy.id()));
            }
            Err(error) => ctx.log.warn(format!("Duplicate failed: {error}")),
        }
    }
}

fn duplicate_branch(
    world: &mut redox_ecs::World,registry: &redox_reflect::TypeRegistry,source: Entity,
) -> Result<(Entity,UndoCommand),crate::undo::UndoError> {
    use crate::undo::{BranchMember,UndoError};
    use redox_ecs::hierarchy::{Children,Parent};
    use redox_reflect::{Reflect,ReflectValue};
    use redox_scene::EntityGuid;

    if !world.is_alive(source) { return Err(UndoError::Apply("selection is no longer alive".into())); }
    let parent = world.get_component::<Parent>(source).map(|p| {
        GuidResolver::guid_of(world,p.0).ok_or_else(|| UndoError::Apply("parent has no registered identity".into()))
    }).transpose()?;
    let mut pending = vec![(source,parent)];
    let mut seen = std::collections::HashSet::new();
    let mut members = Vec::new();
    while let Some((entity,parent)) = pending.pop() {
        if !seen.insert(entity) { return Err(UndoError::Cycle); }
        let guid = EntityGuid::new_random();
        let mut snapshot = capture_entity(world,entity,registry);
        snapshot.components.retain(|component| !matches!(component,
            ReflectValue::Struct { type_name,.. } if matches!(type_name.as_str(),"EntityGuid" | "ParentRef" | "Parent" | "Children")
                || (entity == source && type_name == "Transform")));
        if entity == source {
            let mut transform = world.get_component::<Transform>(source).copied().unwrap_or_default();
            transform.translation.x += 1.0;
            snapshot.components.push(transform.to_value());
        }
        members.push(BranchMember { guid,parent,snapshot });
        if let Some(children) = world.get_component::<Children>(entity) {
            for child in children.list.iter().rev() {
                if world.get_component::<Parent>(*child).is_some_and(|p| p.0 == entity) {
                    pending.push((*child,Some(guid)));
                }
            }
        }
    }
    let guid = members[0].guid;
    let cmd = UndoCommand::DuplicateBranch { members,spawn:true };
    cmd.apply(world,registry)?;
    let copy = GuidResolver::resolve(world,guid).expect("successful duplicate publishes its root GUID");
    Ok((copy,cmd))
}

/// Despawns the primary selected entity and clears the selection.
pub struct DeleteEntity;

impl EditorCommand for DeleteEntity {
    fn id(&self) -> &str {
        "delete"
    }

    fn label(&self) -> &str {
        "> Delete Entity"
    }

    fn execute(&self, ctx: &EditorContext) {
        let primary = ctx.selection.lock().primary.take();
        let Some(entity) = primary else {
            return;
        };
        ctx.undo.lock().begin("Delete Entity");
        let guid = GuidResolver::ensure(&mut ctx.world.lock(), entity);
        let snapshot = snapshot_of(ctx, entity);
        ctx.undo
            .lock()
            .push(UndoCommand::Despawn { guid, snapshot });
        ctx.world.lock().despawn(entity); // undo: tx
        ctx.undo.lock().commit();
        ctx.selection.lock().clear();
        ctx.log.info(format!("Deleted entity #{}", entity.id()));
    }
}
