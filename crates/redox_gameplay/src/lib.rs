//! Gameplay attributes/abilities/effects (GAS-lite, frozen by ADR 0019) + StateTree AI/game-flow.
//!
//! Honest status: the StateTree half is live — the editor's StateTree debugger consumes it.
//! The GAS-lite half is a tested minimum with no game consumer yet: frozen, bugfix-only,
//! until a game actually drives abilities/effects. See `README.md` in this crate.

#![warn(missing_docs)]

pub mod state_tree;

use redox_ecs::{Query, World};
use redox_math::Vec3;

pub use state_tree::{
    StateId, StateNode, StateTickResult, StateTransition, StateTree, StateTreeBuilder,
    StateTreeComponent, StateTreeContext, TransitionCondition, sentinel_patrol_chase,
    sentinel_patrol_chase_ranges, state_tree_system,
};

/// Named scalar attribute (health, stamina, etc.).
#[derive(Clone, Copy, Debug, Default)]
pub struct Attribute {
    /// Current value, kept within `0..=max` by [`Attribute::clamp`].
    pub current: f32,
    /// Maximum value.
    pub max: f32,
}

impl Attribute {
    /// Creates an attribute that starts full.
    pub fn new(max: f32) -> Self {
        Self { current: max, max }
    }

    /// Clamps `current` into `0..=max`.
    pub fn clamp(&mut self) {
        self.current = self.current.clamp(0.0, self.max);
    }
}

/// Component holding a set of gameplay attributes keyed by name.
#[derive(Clone, Debug, Default)]
pub struct AttributeSet {
    /// Hit points.
    pub health: Attribute,
    /// Stamina used by abilities.
    pub stamina: Attribute,
}

impl redox_reflect::Reflect for AttributeSet {
    fn type_name() -> &'static str {
        "AttributeSet"
    }

    fn reflect_schema() -> redox_reflect::ReflectSchema {
        use redox_reflect::meta::{FieldMeta, TypeMeta};
        use redox_reflect::{ReflectField, ReflectSchema};
        ReflectSchema {
            type_name: Self::type_name(),
            fields: vec![
                ReflectField {
                    name: "health",
                    type_name: "f32",
                    meta: FieldMeta {
                        label: Some("Health"),
                        category: Some("Vitality"),
                        ..Default::default()
                    },
                },
                ReflectField {
                    name: "health_max",
                    type_name: "f32",
                    meta: FieldMeta {
                        label: Some("Max health"),
                        category: Some("Vitality"),
                        ..Default::default()
                    },
                },
                ReflectField {
                    name: "stamina",
                    type_name: "f32",
                    meta: FieldMeta {
                        label: Some("Stamina"),
                        category: Some("Vitality"),
                        ..Default::default()
                    },
                },
                ReflectField {
                    name: "stamina_max",
                    type_name: "f32",
                    meta: FieldMeta {
                        label: Some("Max stamina"),
                        category: Some("Vitality"),
                        ..Default::default()
                    },
                },
            ],
            meta: TypeMeta {
                category: Some("Gameplay"),
                tooltip: Some("Character health and stamina (GAS-lite)"),
                ..Default::default()
            },
        }
    }

    fn to_value(&self) -> redox_reflect::ReflectValue {
        use redox_reflect::ReflectValue;
        ReflectValue::Struct {
            type_name: Self::type_name().into(),
            fields: vec![
                ("health".into(), ReflectValue::f32(self.health.current)),
                ("health_max".into(), ReflectValue::f32(self.health.max)),
                ("stamina".into(), ReflectValue::f32(self.stamina.current)),
                ("stamina_max".into(), ReflectValue::f32(self.stamina.max)),
            ],
        }
    }

    fn apply(
        &mut self,
        value: &redox_reflect::ReflectValue,
    ) -> Result<(), redox_reflect::ReflectError> {
        let read = |name: &str, target: &mut f32| {
            if let Some(v) = value
                .field(name)
                .and_then(redox_reflect::ReflectValue::as_f32)
            {
                *target = v;
            }
        };
        read("health", &mut self.health.current);
        read("health_max", &mut self.health.max);
        read("stamina", &mut self.stamina.current);
        read("stamina_max", &mut self.stamina.max);
        Ok(())
    }
}

impl AttributeSet {
    /// Health and stamina of 100 each.
    pub fn default_character() -> Self {
        Self {
            health: Attribute::new(100.0),
            stamina: Attribute::new(100.0),
        }
    }
}

/// Lightweight ability descriptor attached to an entity.
#[derive(Clone, Debug)]
pub struct Ability {
    /// Application-defined ability id.
    pub id: u32,
    /// Cooldown in seconds after use.
    pub cooldown: f32,
    /// Seconds left until the ability is ready again.
    pub remaining_cooldown: f32,
    /// Stamina spent on use.
    pub cost_stamina: f32,
}

impl Ability {
    /// Creates a ready ability.
    pub fn new(id: u32, cooldown: f32, cost_stamina: f32) -> Self {
        Self {
            id,
            cooldown,
            remaining_cooldown: 0.0,
            cost_stamina,
        }
    }

    /// Whether the cooldown has elapsed.
    pub fn ready(&self) -> bool {
        self.remaining_cooldown <= 0.0
    }
}

/// Modifier applied over time (DOT, buff, debuff).
#[derive(Clone, Debug)]
pub struct GameplayEffect {
    /// Total duration in seconds (0 means instant).
    pub duration: f32,
    /// Seconds left.
    pub remaining: f32,
    /// Health change per second (negative for damage).
    pub health_delta_per_sec: f32,
    /// Stamina change per second.
    pub stamina_delta_per_sec: f32,
}

impl GameplayEffect {
    /// An instant effect that adds `amount` health.
    pub fn instant_heal(amount: f32) -> Self {
        Self {
            duration: 0.0,
            remaining: 0.0,
            health_delta_per_sec: amount,
            stamina_delta_per_sec: 0.0,
        }
    }

    /// Damage over time: `dps` health per second for `duration` seconds.
    pub fn dot(dps: f32, duration: f32) -> Self {
        Self {
            duration,
            remaining: duration,
            health_delta_per_sec: -dps,
            stamina_delta_per_sec: 0.0,
        }
    }

    /// Whether the effect still applies (time left, or an instant effect that is not yet removed).
    pub fn active(&self) -> bool {
        self.remaining > 0.0 || self.duration == 0.0
    }
}

/// Component listing active effects on an entity.
#[derive(Clone, Debug, Default)]
pub struct ActiveEffects {
    /// Effects currently applied.
    pub effects: Vec<GameplayEffect>,
}

/// Advances ability cooldowns each frame.
pub fn ability_cooldown_system(world: &mut World, delta_time: f32) {
    for ability in Query::<&mut Ability>::new().iter_mut(world) {
        if ability.remaining_cooldown > 0.0 {
            ability.remaining_cooldown = (ability.remaining_cooldown - delta_time).max(0.0);
        }
    }
}

/// Applies active gameplay effects to attribute sets.
pub fn gameplay_effect_system(world: &mut World, delta_time: f32) {
    for (attrs, effects) in Query::<(&mut AttributeSet, &mut ActiveEffects)>::new().iter_mut(world)
    {
        let mut expired = Vec::new();
        for (i, effect) in effects.effects.iter_mut().enumerate() {
            if effect.duration > 0.0 {
                let dt = delta_time.min(effect.remaining);
                attrs.health.current += effect.health_delta_per_sec * dt;
                attrs.stamina.current += effect.stamina_delta_per_sec * dt;
                effect.remaining -= dt;
                if effect.remaining <= 0.0 {
                    expired.push(i);
                }
            } else {
                attrs.health.current += effect.health_delta_per_sec;
                attrs.stamina.current += effect.stamina_delta_per_sec;
                expired.push(i);
            }
        }
        attrs.health.clamp();
        attrs.stamina.clamp();
        for i in expired.into_iter().rev() {
            effects.effects.remove(i);
        }
    }
}

/// Triggers an ability if off cooldown and stamina is sufficient.
pub fn try_activate_ability(attrs: &mut AttributeSet, ability: &mut Ability) -> bool {
    if !ability.ready() || attrs.stamina.current < ability.cost_stamina {
        return false;
    }
    attrs.stamina.current -= ability.cost_stamina;
    ability.remaining_cooldown = ability.cooldown;
    true
}

/// World-space knockback impulse stub for gameplay events.
pub fn knockback_impulse(direction: Vec3, strength: f32) -> Vec3 {
    let len_sq = direction.length_squared();
    if len_sq < 1e-8 {
        return Vec3::ZERO;
    }
    direction * (strength / len_sq.sqrt())
}
