//! Shared RenderDoc capture loader for windowed examples (F14).
//!
//! RenderDoc is not linked: the loader dlopens `librenderdoc.so` /
//! `renderdoc.dll` when the process was launched under RenderDoc (or the
//! library is otherwise loadable) and fetches the in-application API once.
//! `TriggerCapture` then tells the injected RenderDoc to capture the next
//! presented frame. When the library is absent this is a log line, never a
//! panic — the supported zero-code route is RenderDoc's own capture key
//! under `renderdoccmd capture` (see `docs/PROFILING.md`).
//!
//! Included by examples via `#[path = "common/renderdoc.rs"]` (flat files) or
//! `#[path = "../common/renderdoc.rs"]` (subdirectory mains).
//! Dev-dependencies: `renderdoc-sys`, `libloading` (already in the lockfile
//! transitively via wgpu-hal).

#![allow(dead_code)]

/// `RENDERDOC_API_Version_1_6_0` encoded as major*10000 + minor*100 + patch.
const API_VERSION_1_6_0: u32 = 1_0600;

/// dllopen candidate names, in order.
#[cfg(target_os = "windows")]
const LIB_NAMES: [&str; 2] = ["renderdoc.dll", r"C:\Program Files\RenderDoc\renderdoc.dll"];
#[cfg(not(target_os = "windows"))]
const LIB_NAMES: [&str; 1] = ["librenderdoc.so"];

type GetApiFn =
    unsafe extern "C" fn(version: u32, api: *mut *mut std::ffi::c_void) -> std::ffi::c_int;

/// A loaded RenderDoc in-application API. Not `Send`/`Sync` by construction:
/// keep it on the thread that calls [`trigger_capture`].
pub struct RenderDoc {
    api: *mut renderdoc_sys::RENDERDOC_API_1_6_0,
    // Keeps the library mapped while the API function pointers are live.
    _lib: libloading::Library,
}

/// Tries to load the RenderDoc API; `None` (with a hint logged) when the
/// library is not loadable — i.e. the process was not launched under
/// RenderDoc. Never panics.
pub fn try_load() -> Option<RenderDoc> {
    for name in LIB_NAMES {
        // SAFETY: loading the system RenderDoc library by name; all entry
        // points used afterwards come from its own RENDERDOC_GetAPI export.
        let Ok(lib) = (unsafe { libloading::Library::new(name) }) else {
            continue;
        };
        let symbol: Result<libloading::Symbol<GetApiFn>, _> =
            unsafe { lib.get(b"RENDERDOC_GetAPI") };
        let Ok(get_api) = symbol else {
            continue;
        };
        let mut raw: *mut std::ffi::c_void = std::ptr::null_mut();
        let ok = unsafe { get_api(API_VERSION_1_6_0, &mut raw) };
        if ok == 1 && !raw.is_null() {
            let api = raw.cast::<renderdoc_sys::RENDERDOC_API_1_6_0>();
            log_version(api);
            return Some(RenderDoc { api, _lib: lib });
        }
        log::warn!("renderdoc: {name} loaded but RENDERDOC_GetAPI(1.6.0) failed");
    }
    log::info!(
        "renderdoc: librenderdoc not loadable — launch under RenderDoc \
         (renderdoccmd capture) for F9 captures; F12 is RenderDoc's own key there"
    );
    None
}

fn log_version(api: *const renderdoc_sys::RENDERDOC_API_1_6_0) {
    let Some(get_version) = (unsafe { (*api).GetAPIVersion }) else {
        return;
    };
    let (mut major, mut minor, mut patch) = (0i32, 0i32, 0i32);
    unsafe { get_version(&mut major, &mut minor, &mut patch) };
    log::info!("renderdoc: API {major}.{minor}.{patch} loaded (F9 = capture next frame)");
}

/// Asks the injected RenderDoc to capture the next presented frame.
pub fn trigger_capture(doc: &RenderDoc) {
    let trigger = unsafe { (*doc.api).TriggerCapture };
    match trigger {
        Some(f) => unsafe { f() },
        None => log::warn!("renderdoc: TriggerCapture unavailable in this API version"),
    }
}
