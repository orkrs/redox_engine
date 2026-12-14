//! Host module `env` boundary: slice/value-shaped wrappers over the raw
//! `(pointer, length)` imports a wasm guest sees. The safe wrappers in
//! `api` and `world` call these; the pointer conversion lives only here
//! (and only on wasm32).
//!
//! Three implementations of the same `pub(crate)` surface:
//! - `wasm32`: real host imports.
//! - host builds: stubs answering like an empty world.
//! - `cfg(test)` on host builds: a thread-local fake (see `fake` below) so
//!   the SDK's safe wrappers are unit-testable without a wasm runtime.

use crate::{addr_of_slice, len_of};

/// Reads the host-set input `name` (0.0 when unknown).
pub(crate) fn get_f32(name: &str) -> f32 {
    imp::get_f32(name)
}

/// Writes output `name` for the host to read back.
pub(crate) fn set_f32(name: &str, value: f32) {
    imp::set_f32(name, value);
}

/// Level of named action `name` (0.0 when never set).
pub(crate) fn input_action(name: &str) -> f32 {
    imp::input_action(name)
}

/// 1 while action `name`'s pressed edge lives (-pulse, see `redox_script`).
pub(crate) fn input_pressed(name: &str) -> i32 {
    imp::input_pressed(name)
}

/// 1 while action `name`'s released edge lives.
pub(crate) fn input_released(name: &str) -> i32 {
    imp::input_released(name)
}

/// Emits event `name` with `value`.
pub(crate) fn emit_event(name: &str, value: f32) {
    imp::emit_event(name, value);
}

/// Emits command `name` with three numbers.
pub(crate) fn emit_command(name: &str, args: [f32; 3]) {
    imp::emit_command(name, args);
}

/// First solid surface distance along the ray, or -1.0 on a miss.
pub(crate) fn raycast(origin: [f32; 3], direction: [f32; 3], max: f32) -> f32 {
    imp::raycast(origin, direction, max)
}

/// Id of the entity named `name`, or -1.
pub(crate) fn find_by_name(name: &str) -> i32 {
    imp::find_by_name(name)
}

/// Writes up to `out.len()` ids of entities tagged `tag`; returns the count.
pub(crate) fn find_by_tag(tag: &str, out: &mut [u32]) -> i32 {
    imp::find_by_tag(tag, out)
}

/// Writes the position of entity `id`; returns 1 when found.
pub(crate) fn position_of(id: i32, out: &mut [f32; 3]) -> i32 {
    imp::position_of(id, out)
}

/// First entity hit by the ray into `out` as `(id, distance)`; returns 1 on a hit.
pub(crate) fn raycast_entity(
    origin: [f32; 3],
    direction: [f32; 3],
    max: f32,
    out: &mut (u32, f32),
) -> i32 {
    imp::raycast_entity(origin, direction, max, out)
}

/// Writes ids within `radius` of `center`; returns the count written.
pub(crate) fn overlap_sphere(center: [f32; 3], radius: f32, out: &mut [u32]) -> i32 {
    imp::overlap_sphere(center, radius, out)
}

/// Writes ids inside the box; returns the count written.
pub(crate) fn overlap_box(center: [f32; 3], half_extents: [f32; 3], out: &mut [u32]) -> i32 {
    imp::overlap_box(center, half_extents, out)
}

/// Reads named value `key` of entity `id` into `out`; returns 1 when present.
pub(crate) fn get_value_of(id: i32, key: &str, out: &mut f32) -> i32 {
    imp::get_value_of(id, key, out)
}

/// Writes waypoints of the walkable path into `out`; returns their count.
pub(crate) fn nav_path(from: [f32; 3], to: [f32; 3], out: &mut [[f32; 3]]) -> i32 {
    imp::nav_path(from, to, out)
}

#[cfg(target_arch = "wasm32")]
mod imp {
    use super::{addr_of_slice, len_of};
    use core::ptr;

    #[link(wasm_import_module = "env")]
    unsafe extern "C" {
        #[link_name = "get_f32"]
        fn raw_get_f32(name: i32, name_len: i32) -> f32;
        #[link_name = "set_f32"]
        fn raw_set_f32(name: i32, name_len: i32, value: f32);
        #[link_name = "input_action"]
        fn raw_input_action(name: i32, name_len: i32) -> f32;
        #[link_name = "input_pressed"]
        fn raw_input_pressed(name: i32, name_len: i32) -> i32;
        #[link_name = "input_released"]
        fn raw_input_released(name: i32, name_len: i32) -> i32;
        #[link_name = "emit_event"]
        fn raw_emit_event(name: i32, name_len: i32, value: f32);
        #[link_name = "emit_command"]
        fn raw_emit_command(name: i32, name_len: i32, a: f32, b: f32, c: f32);
        #[link_name = "raycast"]
        fn raw_raycast(ox: f32, oy: f32, oz: f32, dx: f32, dy: f32, dz: f32, max: f32) -> f32;
        #[link_name = "find_by_name"]
        fn raw_find_by_name(name: i32, name_len: i32) -> i32;
        #[link_name = "find_by_tag"]
        fn raw_find_by_tag(tag: i32, tag_len: i32, out: i32, out_cap: i32) -> i32;
        #[link_name = "position_of"]
        fn raw_position_of(id: i32, out: i32) -> i32;
        #[link_name = "raycast_entity"]
        fn raw_raycast_entity(origin: i32, direction: i32, max: f32, out: i32) -> i32;
        #[link_name = "overlap_sphere"]
        fn raw_overlap_sphere(
            cx: f32,
            cy: f32,
            cz: f32,
            radius: f32,
            out: i32,
            out_cap: i32,
        ) -> i32;
        #[link_name = "overlap_box"]
        fn raw_overlap_box(
            cx: f32,
            cy: f32,
            cz: f32,
            hx: f32,
            hy: f32,
            hz: f32,
            out: i32,
            out_cap: i32,
        ) -> i32;
        #[link_name = "get_value_of"]
        fn raw_get_value_of(id: i32, key: i32, key_len: i32, out: i32) -> i32;
        #[link_name = "nav_path"]
        fn raw_nav_path(from: i32, to: i32, out: i32, out_cap: i32) -> i32;
    }

    /// Layout the host writes for `raycast_entity`: entity id, then distance.
    #[repr(C)]
    struct Hit {
        id: u32,
        distance: f32,
    }

    pub(super) fn get_f32(name: &str) -> f32 {
        // SAFETY: the host reads `name`'s bytes during the call only.
        unsafe { raw_get_f32(addr_of_slice(name.as_bytes()), len_of(name.as_bytes())) }
    }

    pub(super) fn set_f32(name: &str, value: f32) {
        // SAFETY: as in `get_f32`.
        unsafe {
            raw_set_f32(
                addr_of_slice(name.as_bytes()),
                len_of(name.as_bytes()),
                value,
            )
        }
    }

    pub(super) fn input_action(name: &str) -> f32 {
        // SAFETY: as in `get_f32`.
        unsafe { raw_input_action(addr_of_slice(name.as_bytes()), len_of(name.as_bytes())) }
    }

    pub(super) fn input_pressed(name: &str) -> i32 {
        // SAFETY: as in `get_f32`.
        unsafe { raw_input_pressed(addr_of_slice(name.as_bytes()), len_of(name.as_bytes())) }
    }

    pub(super) fn input_released(name: &str) -> i32 {
        // SAFETY: as in `get_f32`.
        unsafe { raw_input_released(addr_of_slice(name.as_bytes()), len_of(name.as_bytes())) }
    }

    pub(super) fn emit_event(name: &str, value: f32) {
        // SAFETY: as in `get_f32`.
        unsafe {
            raw_emit_event(
                addr_of_slice(name.as_bytes()),
                len_of(name.as_bytes()),
                value,
            )
        }
    }

    pub(super) fn emit_command(name: &str, args: [f32; 3]) {
        // SAFETY: as in `get_f32`.
        unsafe {
            raw_emit_command(
                addr_of_slice(name.as_bytes()),
                len_of(name.as_bytes()),
                args[0],
                args[1],
                args[2],
            )
        }
    }

    pub(super) fn raycast(origin: [f32; 3], direction: [f32; 3], max: f32) -> f32 {
        // SAFETY: plain scalar arguments.
        unsafe {
            raw_raycast(
                origin[0],
                origin[1],
                origin[2],
                direction[0],
                direction[1],
                direction[2],
                max,
            )
        }
    }

    pub(super) fn find_by_name(name: &str) -> i32 {
        // SAFETY: as in `get_f32`.
        unsafe { raw_find_by_name(addr_of_slice(name.as_bytes()), len_of(name.as_bytes())) }
    }

    pub(super) fn find_by_tag(tag: &str, out: &mut [u32]) -> i32 {
        // SAFETY: the host writes at most `out.len()` u32 values into `out`.
        unsafe {
            raw_find_by_tag(
                addr_of_slice(tag.as_bytes()),
                len_of(tag.as_bytes()),
                addr_of_slice(out),
                len_of(out),
            )
        }
    }

    pub(super) fn position_of(id: i32, out: &mut [f32; 3]) -> i32 {
        // SAFETY: the host writes three f32 values into `out`.
        unsafe { raw_position_of(id, addr_of_slice(out)) }
    }

    pub(super) fn raycast_entity(
        origin: [f32; 3],
        direction: [f32; 3],
        max: f32,
        out: &mut (u32, f32),
    ) -> i32 {
        let mut hit = Hit {
            id: 0,
            distance: 0.0,
        };
        // SAFETY: the host reads two 12-byte vectors and writes one 8-byte `Hit`.
        let found = unsafe {
            raw_raycast_entity(
                addr_of_slice(&origin),
                addr_of_slice(&direction),
                max,
                ptr::addr_of_mut!(hit) as i32,
            )
        };
        if found == 1 {
            *out = (hit.id, hit.distance);
        }
        found
    }

    pub(super) fn overlap_sphere(center: [f32; 3], radius: f32, out: &mut [u32]) -> i32 {
        // SAFETY: the host writes at most `out.len()` u32 values into `out`.
        unsafe {
            raw_overlap_sphere(
                center[0],
                center[1],
                center[2],
                radius,
                addr_of_slice(out),
                len_of(out),
            )
        }
    }

    pub(super) fn overlap_box(center: [f32; 3], half_extents: [f32; 3], out: &mut [u32]) -> i32 {
        // SAFETY: as in `overlap_sphere`.
        unsafe {
            raw_overlap_box(
                center[0],
                center[1],
                center[2],
                half_extents[0],
                half_extents[1],
                half_extents[2],
                addr_of_slice(out),
                len_of(out),
            )
        }
    }

    pub(super) fn get_value_of(id: i32, key: &str, out: &mut f32) -> i32 {
        // SAFETY: the host reads the key during the call and writes one f32.
        unsafe {
            raw_get_value_of(
                id,
                addr_of_slice(key.as_bytes()),
                len_of(key.as_bytes()),
                ptr::addr_of_mut!(*out) as i32,
            )
        }
    }

    pub(super) fn nav_path(from: [f32; 3], to: [f32; 3], out: &mut [[f32; 3]]) -> i32 {
        // SAFETY: the host reads two vectors and writes at most `out.len()` points.
        unsafe {
            raw_nav_path(
                addr_of_slice(&from),
                addr_of_slice(&to),
                addr_of_slice(out),
                len_of(out),
            )
        }
    }
}

/// Stubs for host builds without tests: no world, no values, no paths.
#[cfg(all(not(target_arch = "wasm32"), not(test)))]
mod imp {
    pub(super) fn get_f32(_name: &str) -> f32 {
        0.0
    }
    pub(super) fn set_f32(_name: &str, _value: f32) {}
    pub(super) fn input_action(_name: &str) -> f32 {
        0.0
    }
    pub(super) fn input_pressed(_name: &str) -> i32 {
        0
    }
    pub(super) fn input_released(_name: &str) -> i32 {
        0
    }
    pub(super) fn emit_event(_name: &str, _value: f32) {}
    pub(super) fn emit_command(_name: &str, _args: [f32; 3]) {}
    pub(super) fn raycast(_origin: [f32; 3], _direction: [f32; 3], _max: f32) -> f32 {
        -1.0
    }
    pub(super) fn find_by_name(_name: &str) -> i32 {
        -1
    }
    pub(super) fn find_by_tag(_tag: &str, _out: &mut [u32]) -> i32 {
        0
    }
    pub(super) fn position_of(_id: i32, _out: &mut [f32; 3]) -> i32 {
        0
    }
    pub(super) fn raycast_entity(
        _origin: [f32; 3],
        _direction: [f32; 3],
        _max: f32,
        _out: &mut (u32, f32),
    ) -> i32 {
        0
    }
    pub(super) fn overlap_sphere(_center: [f32; 3], _radius: f32, _out: &mut [u32]) -> i32 {
        0
    }
    pub(super) fn overlap_box(_center: [f32; 3], _half_extents: [f32; 3], _out: &mut [u32]) -> i32 {
        0
    }
    pub(super) fn get_value_of(_id: i32, _key: &str, _out: &mut f32) -> i32 {
        0
    }
    pub(super) fn nav_path(_from: [f32; 3], _to: [f32; 3], _out: &mut [[f32; 3]]) -> i32 {
        0
    }
}

/// Thread-local fake host for in-crate unit tests (host builds only).
/// Tests preset answers and inspect recorded outputs/events/commands.
#[cfg(all(test, not(target_arch = "wasm32")))]
mod imp {
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// One preset action state in the fake host (F6-02 tests).
    #[derive(Clone, Copy, Debug, Default)]
    pub(crate) struct FakeAction {
        pub(crate) value: f32,
        pub(crate) pressed: bool,
        pub(crate) released: bool,
    }

    pub(crate) struct FakeHost {
        pub(crate) inputs: HashMap<String, f32>,
        pub(crate) actions: HashMap<String, FakeAction>,
        pub(crate) outputs: HashMap<String, f32>,
        pub(crate) events: Vec<(String, f32)>,
        pub(crate) commands: Vec<(String, [f32; 3])>,
        pub(crate) raycast: f32,
        pub(crate) by_name: HashMap<String, i32>,
        pub(crate) by_tag: HashMap<String, Vec<u32>>,
        pub(crate) positions: HashMap<i32, [f32; 3]>,
        pub(crate) hit: Option<(u32, f32)>,
        pub(crate) sphere: Vec<u32>,
        pub(crate) box_: Vec<u32>,
        pub(crate) values: HashMap<(i32, String), f32>,
        pub(crate) nav: Vec<[f32; 3]>,
    }

    impl Default for FakeHost {
        fn default() -> Self {
            Self {
                inputs: HashMap::new(),
                actions: HashMap::new(),
                outputs: HashMap::new(),
                events: Vec::new(),
                commands: Vec::new(),
                raycast: -1.0,
                by_name: HashMap::new(),
                by_tag: HashMap::new(),
                positions: HashMap::new(),
                hit: None,
                sphere: Vec::new(),
                box_: Vec::new(),
                values: HashMap::new(),
                nav: Vec::new(),
            }
        }
    }

    thread_local! {
        pub(super) static FAKE: RefCell<FakeHost> = RefCell::new(FakeHost::default());
    }

    pub(super) fn with<R>(f: impl FnOnce(&mut FakeHost) -> R) -> R {
        FAKE.with(|cell| f(&mut cell.borrow_mut()))
    }

    pub(super) fn get_f32(name: &str) -> f32 {
        with(|h| h.inputs.get(name).copied().unwrap_or(0.0))
    }

    pub(super) fn set_f32(name: &str, value: f32) {
        with(|h| {
            h.outputs.insert(name.to_string(), value);
        });
    }

    pub(super) fn input_action(name: &str) -> f32 {
        with(|h| h.actions.get(name).map_or(0.0, |a| a.value))
    }

    pub(super) fn input_pressed(name: &str) -> i32 {
        with(|h| i32::from(h.actions.get(name).is_some_and(|a| a.pressed)))
    }

    pub(super) fn input_released(name: &str) -> i32 {
        with(|h| i32::from(h.actions.get(name).is_some_and(|a| a.released)))
    }

    pub(super) fn emit_event(name: &str, value: f32) {
        with(|h| h.events.push((name.to_string(), value)));
    }

    pub(super) fn emit_command(name: &str, args: [f32; 3]) {
        with(|h| h.commands.push((name.to_string(), args)));
    }

    pub(super) fn raycast(_origin: [f32; 3], _direction: [f32; 3], _max: f32) -> f32 {
        with(|h| h.raycast)
    }

    pub(super) fn find_by_name(name: &str) -> i32 {
        with(|h| h.by_name.get(name).copied().unwrap_or(-1))
    }

    fn write_ids(ids: &[u32], out: &mut [u32]) -> i32 {
        let written = ids.len().min(out.len());
        out[..written].copy_from_slice(&ids[..written]);
        i32::try_from(written).unwrap_or(i32::MAX)
    }

    pub(super) fn find_by_tag(tag: &str, out: &mut [u32]) -> i32 {
        // Clone the answer out so the borrow ends before writing `out`.
        let ids = with(|h| h.by_tag.get(tag).cloned().unwrap_or_default());
        write_ids(&ids, out)
    }

    pub(super) fn position_of(id: i32, out: &mut [f32; 3]) -> i32 {
        match with(|h| h.positions.get(&id).copied()) {
            Some(position) => {
                *out = position;
                1
            }
            None => 0,
        }
    }

    pub(super) fn raycast_entity(
        _origin: [f32; 3],
        _direction: [f32; 3],
        _max: f32,
        out: &mut (u32, f32),
    ) -> i32 {
        match with(|h| h.hit) {
            Some(hit) => {
                *out = hit;
                1
            }
            None => 0,
        }
    }

    pub(super) fn overlap_sphere(_center: [f32; 3], _radius: f32, out: &mut [u32]) -> i32 {
        let ids = with(|h| h.sphere.clone());
        write_ids(&ids, out)
    }

    pub(super) fn overlap_box(_center: [f32; 3], _half_extents: [f32; 3], out: &mut [u32]) -> i32 {
        let ids = with(|h| h.box_.clone());
        write_ids(&ids, out)
    }

    pub(super) fn get_value_of(id: i32, key: &str, out: &mut f32) -> i32 {
        match with(|h| h.values.get(&(id, key.to_string())).copied()) {
            Some(value) => {
                *out = value;
                1
            }
            None => 0,
        }
    }

    pub(super) fn nav_path(_from: [f32; 3], _to: [f32; 3], out: &mut [[f32; 3]]) -> i32 {
        let path = with(|h| h.nav.clone());
        let written = path.len().min(out.len());
        out[..written].copy_from_slice(&path[..written]);
        i32::try_from(written).unwrap_or(i32::MAX)
    }
}

/// Resets the fake host (test builds only).
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn fake_reset() {
    imp::with(|h| *h = imp::FakeHost::default());
}

/// Runs `f` with mutable access to the fake host state (test builds only).
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn fake_with<R>(f: impl FnOnce(&mut imp::FakeHost) -> R) -> R {
    imp::with(f)
}

/// The fake host's per-action state record (test builds only).
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use imp::FakeAction;
