//! Type reflection and RON snapshots for registered ECS components.

#![warn(missing_docs)]

use std::any::TypeId;
use std::collections::HashMap;

use redox_ecs::{Entity, World};
use serde::{Deserialize, Serialize};

// Lets `#[derive(Reflect)]` refer to `::redox_reflect` inside this crate too.
extern crate self as redox_reflect;

mod field;
mod impls;
pub mod meta;

pub use field::FieldValue;
pub use impls::register_engine_defaults;
pub use meta::{FieldError, FieldMeta, TypeMeta, WidgetHint};
pub use redox_reflect_derive::Reflect;

/// Serializable, type-erased value used by the inspector and scene save.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ReflectValue {
    /// No value.
    Null,
    /// Boolean.
    Bool(bool),
    /// Signed integer (all integer widths are stored as `i64`).
    I64(i64),
    /// Floating-point number (all float widths are stored as `f64`).
    F64(f64),
    /// Text.
    String(String),
    /// Ordered sequence of values (also used for vectors and quaternions).
    List(Vec<ReflectValue>),
    /// Named record, e.g. a component.
    Struct {
        /// Registered name of the reflected type.
        type_name: String,
        /// Field names and values in declaration order.
        fields: Vec<(String, ReflectValue)>,
    },
}

impl ReflectValue {
    /// Wraps an `f32` as a [`ReflectValue::F64`].
    pub fn f32(v: f32) -> Self {
        Self::F64(v as f64)
    }

    /// Builds a three-element list `[x, y, z]`.
    pub fn vec3(x: f32, y: f32, z: f32) -> Self {
        Self::List(vec![Self::f32(x), Self::f32(y), Self::f32(z)])
    }

    /// Builds a four-element list `[x, y, z, w]`.
    pub fn quat(x: f32, y: f32, z: f32, w: f32) -> Self {
        Self::List(vec![Self::f32(x), Self::f32(y), Self::f32(z), Self::f32(w)])
    }

    /// Reads a number as `f32`.
    pub fn as_f32(&self) -> Option<f32> {
        match self {
            Self::F64(v) => Some(*v as f32),
            Self::I64(v) => Some(*v as f32),
            _ => None,
        }
    }

    /// Reads a three-element numeric list as `[x, y, z]`.
    pub fn as_vec3(&self) -> Option<[f32; 3]> {
        match self {
            Self::List(items) if items.len() == 3 => {
                Some([items[0].as_f32()?, items[1].as_f32()?, items[2].as_f32()?])
            }
            _ => None,
        }
    }

    /// Reads a four-element numeric list as `[x, y, z, w]`.
    pub fn as_quat(&self) -> Option<[f32; 4]> {
        match self {
            Self::List(items) if items.len() == 4 => Some([
                items[0].as_f32()?,
                items[1].as_f32()?,
                items[2].as_f32()?,
                items[3].as_f32()?,
            ]),
            _ => None,
        }
    }

    /// Reads a boolean.
    pub fn as_bool(&self) -> Option<bool> {
        if let Self::Bool(b) = self {
            Some(*b)
        } else {
            None
        }
    }

    /// Reads an integer.
    pub fn as_i64(&self) -> Option<i64> {
        if let Self::I64(v) = self {
            Some(*v)
        } else {
            None
        }
    }

    /// Reads an integer as `u32` (`None` when out of range): negative,
    /// overflowing, non-finite and fractional values are all rejected instead
    /// of wrapping, saturating or truncating.
    pub fn as_u32(&self) -> Option<u32> {
        match self {
            Self::I64(v) => u32::try_from(*v).ok(),
            Self::F64(v) if v.is_finite() && v.fract() == 0.0 && *v >= 0.0 => {
                u32::try_from(*v as i64).ok().filter(|_| *v <= f64::from(u32::MAX))
            }
            _ => None,
        }
    }

    /// Reads text.
    pub fn as_string(&self) -> Option<&str> {
        if let Self::String(s) = self {
            Some(s)
        } else {
            None
        }
    }

    /// Builds an asset-handle value with only a `path` hint (compatibility wrapper over [`Self::asset_ref`]).
    pub fn handle(type_name: impl Into<String>, asset_path: Option<String>) -> Self {
        Self::asset_ref(type_name, None, asset_path)
    }

    /// Builds an asset-reference value: a struct with `guid` (32 hex digits, `Null` when unset)
    /// and `path` (a hint relative to the assets root, `Null` when unset). The GUID is the source of truth.
    pub fn asset_ref(
        type_name: impl Into<String>,
        guid: Option<String>,
        path: Option<String>,
    ) -> Self {
        Self::Struct {
            type_name: type_name.into(),
            fields: vec![
                ("guid".into(), guid.map(Self::String).unwrap_or(Self::Null)),
                ("path".into(), path.map(Self::String).unwrap_or(Self::Null)),
            ],
        }
    }

    /// Reads the GUID text of an asset reference.
    /// `None` when the value has no `guid` field (old format); `Some(None)` when the reference is unset.
    pub fn as_asset_guid(&self) -> Option<Option<&str>> {
        match self {
            Self::Struct { .. } => self.field("guid").map(|v| v.as_string()),
            _ => None,
        }
    }

    /// For a handle value, returns `Some(path)` (`None` inside when unset); `None` when this is not a handle.
    pub fn as_handle_path(&self) -> Option<Option<String>> {
        match self {
            Self::Struct { fields, .. } => {
                fields
                    .iter()
                    .find(|(k, _)| k == "path")
                    .map(|(_, v)| match v {
                        Self::String(s) => Some(s.clone()),
                        Self::Null => None,
                        _ => None,
                    })
            }
            _ => None,
        }
    }

    /// Looks up a field of a struct value by name.
    pub fn field(&self, name: &str) -> Option<&ReflectValue> {
        match self {
            Self::Struct { fields, .. } => fields.iter().find(|(n, _)| n == name).map(|(_, v)| v),
            _ => None,
        }
    }
}

/// Describes a reflectable type for the auto-inspector
#[derive(Clone, Debug, Default)]
pub struct ReflectSchema {
    /// Registered name of the type.
    pub type_name: &'static str,
    /// Fields in declaration order.
    pub fields: Vec<ReflectField>,
    /// Editor metadata of the type (category, required components, version).
    pub meta: TypeMeta,
}

/// Description of one field of a [`ReflectSchema`].
#[derive(Clone, Debug, Default)]
pub struct ReflectField {
    /// Field name.
    pub name: &'static str,
    /// Name of the field's type.
    pub type_name: &'static str,
    /// Editor metadata of the field (range, label, flags, default).
    pub meta: FieldMeta,
}

/// Error from reading or writing reflected values.
#[derive(Debug)]
pub enum ReflectError {
    /// Human-readable failure message.
    Message(String),
}

impl std::fmt::Display for ReflectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Message(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for ReflectError {}

impl ReflectError {
    /// Creates an error from a message.
    pub fn msg(m: impl Into<String>) -> Self {
        Self::Message(m.into())
    }
}

/// Component that can be inspected and written to RON via [`TypeRegistry`].
pub trait Reflect: Send + Sync + 'static {
    /// Stable registered name of the type.
    fn type_name() -> &'static str
    where
        Self: Sized;
    /// Converts the value to its reflected form.
    fn to_value(&self) -> ReflectValue;
    /// Overwrites the value from a reflected form.
    fn apply(&mut self, value: &ReflectValue) -> Result<(), ReflectError>;
    /// Describes the type's fields and editor metadata for inspectors.
    fn reflect_schema() -> ReflectSchema
    where
        Self: Sized,
    {
        ReflectSchema {
            type_name: Self::type_name(),
            fields: Vec::new(),
            meta: TypeMeta::default(),
        }
    }
    /// Schema version of the type, taken from its [`TypeMeta`].
    fn version() -> u32
    where
        Self: Sized,
    {
        Self::reflect_schema().meta.version
    }
    /// Upgrades a value written with schema version `from` to `from + 1`.
    ///
    /// [`TypeRegistry::migrate_value`] calls this once for every version step, so an
    /// implementation only handles its own `from`. The default changes nothing.
    fn migrate(_from: u32, _value: &mut ReflectValue)
    where
        Self: Sized,
    {
    }
}

type InsertFn = fn(&mut World, Entity, &ReflectValue) -> Result<(), ReflectError>;

/// A validated, owned component waiting to be added to an entity.
pub struct PreparedComponent(Box<dyn FnOnce(&mut World, Entity) + Send + Sync>);

impl PreparedComponent {
    /// Inserts the validated component without decoding it again.
    pub fn insert_into(self, world: &mut World, entity: Entity) {
        (self.0)(world, entity);
    }
}

type PrepareFn = fn(&ReflectValue) -> Result<PreparedComponent, ReflectError>;
type ApplyFn = fn(&mut World, Entity, &ReflectValue) -> Result<(), ReflectError>;
type ReadFn = fn(&World, Entity) -> Option<ReflectValue>;
type HasFn = fn(&World, Entity) -> bool;
type RemoveFn = fn(&mut World, Entity) -> bool;
type MigrateFn = fn(u32, &mut ReflectValue);
type DefaultFn = fn() -> ReflectValue;

#[derive(Clone)]
#[allow(dead_code)]
struct Registration {
    type_name: &'static str,
    #[allow(dead_code)]
    type_id: TypeId,
    insert: InsertFn,
    prepare: PrepareFn,
    /// Writes the fields present in a partial value into an existing component.
    apply_existing: ApplyFn,
    read: ReadFn,
    has: HasFn,
    remove: RemoveFn,
    migrate: MigrateFn,
    version: u32,
    /// The type's `Default` value in reflected form.
    default: DefaultFn,
    schema: ReflectSchema,
}

/// Maps registered component types to read/write/RON helpers.
#[derive(Clone, Default)]
pub struct TypeRegistry {
    by_name: HashMap<&'static str, Registration>,
    by_id: HashMap<TypeId, Registration>,
}

impl TypeRegistry {
    /// Creates an empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a component type under its reflected name.
    pub fn register<T: Reflect + Default + redox_ecs::Component>(&mut self) {
        let reg = Registration {
            type_name: T::type_name(),
            type_id: TypeId::of::<T>(),
            insert: insert_typed::<T>,
            prepare: prepare_typed::<T>,
            apply_existing: apply_existing_typed::<T>,
            read: read_typed::<T>,
            has: has_typed::<T>,
            remove: remove_typed::<T>,
            migrate: migrate_typed::<T>,
            version: T::version(),
            default: default_typed::<T>,
            schema: T::reflect_schema(),
        };
        self.by_name.insert(T::type_name(), reg.clone());
        self.by_id.insert(TypeId::of::<T>(), reg);
    }

    /// Returns the schema of a registered type.
    pub fn schema(&self, type_name: &str) -> Option<&ReflectSchema> {
        self.by_name.get(type_name).map(|r| &r.schema)
    }

    /// Schema version of a registered type; scene files store it per component.
    pub fn version(&self, type_name: &str) -> Option<u32> {
        self.by_name.get(type_name).map(|r| r.version)
    }

    /// The `Default` value of a registered type in reflected form.
    pub fn default_value(&self, type_name: &str) -> Option<ReflectValue> {
        self.by_name.get(type_name).map(|r| (r.default)())
    }

    /// Adds a component with its `Default` value. Fails when the entity already has it.
    pub fn add_default(
        &self,
        world: &mut World,
        entity: Entity,
        type_name: &str,
    ) -> Result<(), ReflectError> {
        let reg = self
            .by_name
            .get(type_name)
            .ok_or_else(|| ReflectError::msg(format!("unregistered type {type_name}")))?;
        if (reg.has)(&*world, entity) {
            return Err(ReflectError::msg(format!("entity already has {type_name}")));
        }
        let value = (reg.default)();
        (reg.insert)(world, entity, &value)
    }

    /// Upgrades a value saved with schema version `from` to the current version of `type_name`,
    /// one [`Reflect::migrate`] step at a time. A value already at the current version is unchanged.
    pub fn migrate_value(
        &self,
        type_name: &str,
        from: u32,
        value: &mut ReflectValue,
    ) -> Result<(), ReflectError> {
        let reg = self
            .by_name
            .get(type_name)
            .ok_or_else(|| ReflectError::msg(format!("unregistered type {type_name}")))?;
        for step in from..reg.version {
            (reg.migrate)(step, value);
        }
        Ok(())
    }

    /// Writes one field of an existing component. The value goes through the field's metadata
    /// (read-only flag, type shape, range and step) before it is applied.
    pub fn set_field(
        &self,
        world: &mut World,
        entity: Entity,
        type_name: &str,
        field: &str,
        value: &ReflectValue,
    ) -> Result<(), FieldError> {
        let reg = self
            .by_name
            .get(type_name)
            .ok_or_else(|| FieldError::UnknownType(type_name.to_string()))?;
        let definition = reg
            .schema
            .fields
            .iter()
            .find(|f| f.name == field)
            .ok_or_else(|| FieldError::UnknownField(field.to_string()))?;
        let checked = definition.validate(value)?;
        if !(reg.has)(&*world, entity) {
            return Err(FieldError::MissingComponent(type_name.to_string()));
        }
        let partial = ReflectValue::Struct {
            type_name: type_name.to_string(),
            fields: vec![(field.to_string(), checked)],
        };
        (reg.apply_existing)(world, entity, &partial)
            .map_err(|e| FieldError::Reflect(e.to_string()))
    }

    /// Names of all registered types.
    pub fn type_names(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.by_name.keys().copied()
    }

    /// Replaces the read hook of a registered type (for example merging side storage into the
    /// reflected value).
    pub fn override_read(&mut self, type_name: &'static str, read: ReadFn) {
        let type_id = self.by_name.get(type_name).map(|r| r.type_id);
        if let Some(reg) = self.by_name.get_mut(type_name) {
            reg.read = read;
        }
        if let Some(id) = type_id
            && let Some(reg) = self.by_id.get_mut(&id)
        {
            reg.read = read;
        }
    }

    /// Creates (or overwrites) a component on `entity` from a struct value; the type must be registered.
    pub fn insert_component(
        &self,
        world: &mut World,
        entity: Entity,
        value: &ReflectValue,
    ) -> Result<(), ReflectError> {
        let type_name = match value {
            ReflectValue::Struct { type_name, .. } => type_name.as_str(),
            _ => return Err(ReflectError::msg("expected struct ReflectValue")),
        };
        let reg = self
            .by_name
            .get(type_name)
            .ok_or_else(|| ReflectError::msg(format!("unregistered type {type_name}")))?;
        (reg.insert)(world, entity, value)
    }

    /// Decodes a registered component without touching a world.
    pub fn prepare_component(
        &self,
        value: &ReflectValue,
    ) -> Result<PreparedComponent, ReflectError> {
        let ReflectValue::Struct { type_name, .. } = value else {
            return Err(ReflectError::msg("expected struct ReflectValue"));
        };
        let reg = self
            .by_name
            .get(type_name.as_str())
            .ok_or_else(|| ReflectError::msg(format!("unregistered type {type_name}")))?;
        (reg.prepare)(value)
    }

    /// Removes the entity's component of the given registered type; returns whether one was removed.
    /// An unregistered type name removes nothing and returns `false`.
    pub fn remove_component(&self, world: &mut World, entity: Entity, type_name: &str) -> bool {
        match self.by_name.get(type_name) {
            Some(reg) => (reg.remove)(world, entity),
            None => false,
        }
    }

    /// Reads the entity's component of the given registered type, if it has one.
    pub fn read_component(
        &self,
        world: &World,
        entity: Entity,
        type_name: &str,
    ) -> Option<ReflectValue> {
        let reg = self.by_name.get(type_name)?;
        (reg.read)(world, entity)
    }

    /// Serializes every registered component present on `entity`.
    pub fn snapshot_entity(&self, world: &World, entity: Entity) -> Vec<ReflectValue> {
        let mut out = Vec::new();
        for reg in self.by_id.values() {
            if (reg.has)(world, entity)
                && let Some(v) = (reg.read)(world, entity)
            {
                out.push(v);
            }
        }
        out.sort_by(|a, b| match (a, b) {
            (
                ReflectValue::Struct { type_name: l, .. },
                ReflectValue::Struct { type_name: r, .. },
            ) => l.cmp(r),
            _ => std::cmp::Ordering::Equal,
        });
        out
    }

    /// Captures every entity that has at least one registered component.
    pub fn snapshot_world(&self, world: &World) -> WorldSnapshot {
        let mut entities = Vec::new();
        for entity in world.all_entities() {
            let components = self.snapshot_entity(world, entity);
            if !components.is_empty() {
                entities.push(EntitySnapshot { components });
            }
        }
        WorldSnapshot { entities }
    }

    /// Spawns a new entity for each snapshot entity and inserts its components.
    pub fn apply_snapshot(
        &self,
        world: &mut World,
        snap: &WorldSnapshot,
    ) -> Result<(), ReflectError> {
        for ent in &snap.entities {
            let e = world.spawn();
            for c in &ent.components {
                self.insert_component(world, e, c)?;
            }
        }
        Ok(())
    }

    /// Serializes the world's registered components to pretty RON.
    pub fn to_ron(&self, world: &World) -> Result<String, ron::Error> {
        ron::ser::to_string_pretty(
            &self.snapshot_world(world),
            ron::ser::PrettyConfig::default(),
        )
    }

    /// Parses RON produced by [`Self::to_ron`] and spawns the entities it describes.
    pub fn from_ron(&self, world: &mut World, ron_src: &str) -> Result<(), ReflectError> {
        let snap: WorldSnapshot =
            ron::from_str(ron_src).map_err(|e| ReflectError::msg(e.to_string()))?;
        self.apply_snapshot(world, &snap)
    }
}

fn insert_typed<T: Reflect + Default>(
    world: &mut World,
    entity: Entity,
    value: &ReflectValue,
) -> Result<(), ReflectError> {
    let mut c = T::default();
    c.apply(value)?;
    world.add_component(entity, c);
    Ok(())
}

fn prepare_typed<T: Reflect + Default>(
    value: &ReflectValue,
) -> Result<PreparedComponent, ReflectError> {
    let mut component = T::default();
    component.apply(value)?;
    Ok(PreparedComponent(Box::new(move |world, entity| {
        world.add_component(entity, component);
    })))
}

fn apply_existing_typed<T: Reflect>(
    world: &mut World,
    entity: Entity,
    value: &ReflectValue,
) -> Result<(), ReflectError> {
    match world.get_component_mut::<T>(entity) {
        Some(component) => component.apply(value),
        None => Err(ReflectError::msg(format!(
            "entity has no {} component",
            T::type_name()
        ))),
    }
}

fn migrate_typed<T: Reflect>(from: u32, value: &mut ReflectValue) {
    T::migrate(from, value);
}

fn default_typed<T: Reflect + Default>() -> ReflectValue {
    T::default().to_value()
}

fn read_typed<T: Reflect>(world: &World, entity: Entity) -> Option<ReflectValue> {
    world.get_component::<T>(entity).map(|c| c.to_value())
}

fn has_typed<T: Reflect>(world: &World, entity: Entity) -> bool {
    world.get_component::<T>(entity).is_some()
}

fn remove_typed<T: Reflect>(world: &mut World, entity: Entity) -> bool {
    world.remove_component::<T>(entity)
}

/// Reflected components of one entity.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct EntitySnapshot {
    /// One struct value per registered component.
    pub components: Vec<ReflectValue>,
}

/// Reflected state of a whole world.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
pub struct WorldSnapshot {
    /// Entities that have at least one registered component.
    pub entities: Vec<EntitySnapshot>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use redox_math::{Transform, Vec3};

    #[test]
    fn transform_ron_roundtrip() {
        let mut registry = TypeRegistry::new();
        register_engine_defaults(&mut registry);

        let mut world = World::new();
        let e = world.spawn();
        world.add_component(e, Transform::from_translation(Vec3::new(1.0, 2.0, 3.0)));

        let ron = registry.to_ron(&world).unwrap();
        assert!(ron.contains("Transform"));
        assert!(ron.contains("1.0") || ron.contains("1"));

        let mut world2 = World::new();
        registry.from_ron(&mut world2, &ron).unwrap();
        let t = world2
            .all_entities()
            .find_map(|id| world2.get_component::<Transform>(id).copied())
            .expect("restored transform");
        assert!((t.translation - Vec3::new(1.0, 2.0, 3.0)).length() < 1e-4);
    }

    #[test]
    fn asset_ref_keeps_guid_and_path_hint_through_ron() {
        let guid = "0123456789abcdef0123456789abcdef".to_string();
        let value = ReflectValue::asset_ref(
            "MeshHandle",
            Some(guid.clone()),
            Some("models/crate.glb".into()),
        );
        assert_eq!(value.as_asset_guid(), Some(Some(guid.as_str())));
        assert_eq!(
            value.as_handle_path(),
            Some(Some("models/crate.glb".to_string()))
        );

        let text = ron::to_string(&value).expect("serialize reference");
        let back: ReflectValue = ron::from_str(&text).expect("parse reference");
        assert_eq!(back, value);
    }

    #[test]
    fn legacy_path_only_reference_has_no_guid_field() {
        let legacy = ReflectValue::Struct {
            type_name: "MeshHandle".into(),
            fields: vec![("path".into(), ReflectValue::String("models/a.glb".into()))],
        };
        assert_eq!(legacy.as_asset_guid(), None);
        assert_eq!(
            legacy.as_handle_path(),
            Some(Some("models/a.glb".to_string()))
        );
    }

    #[test]
    fn unset_reference_reports_guid_field_as_none() {
        let unset = ReflectValue::handle("MaterialHandle", None);
        assert_eq!(unset.as_asset_guid(), Some(None));
        assert_eq!(unset.as_handle_path(), Some(None));
    }

    #[test]
    fn as_u32_rejects_overflow_fraction_and_non_finite() {
        assert_eq!(ReflectValue::I64(42).as_u32(), Some(42));
        assert_eq!(ReflectValue::I64(-1).as_u32(), None);
        assert_eq!(ReflectValue::I64(4_294_967_296).as_u32(), None);
        assert_eq!(ReflectValue::F64(7.0).as_u32(), Some(7));
        assert_eq!(ReflectValue::F64(1.9).as_u32(), None);
        assert_eq!(ReflectValue::F64(-1.0).as_u32(), None);
        assert_eq!(ReflectValue::F64(f64::INFINITY).as_u32(), None);
        assert_eq!(ReflectValue::F64(f64::NAN).as_u32(), None);
    }
}
