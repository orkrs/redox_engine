# Editor plugins (in-process)

RedOx Studio loads **in-process Rust plugins** through `redox_editor_plugins::PluginHost`. Gameplay WASM scripts (`redox_script`) are a separate stack and are not editor plugins.

## Project manifest

List plugin names in `project.ron`:

```ron
(
    // ...
    plugins: ["hello"],
)
```

Built-in plugins today: `hello` (demo command `hello.greet` and a **Hello Plugin** dock tab).

## Plugin API v1

- `EditorPlugin`: `name()`, `api_version()` (must match `PLUGIN_API_VERSION`), `register(&mut PluginRegistry)`.
- `PluginRegistry`: `register_command`, `register_panel(id, title)`, `register_importer`, `register_validation_rule`.
- Incompatible `api_version` → plugin not enabled; warning in the log.

## Safe mode

When **Safe mode** is on in **Project → Plugins**, a panic in `register` or in a plugin command disables that plugin, logs an error, and shows a red banner. Other plugins and the editor keep running.

## Native cdylib plugins (not supported)

Native plugin loading is **not supported** (F5-06 decision, 2026-12-14): the
editor plugin API is a Rust trait (`EditorPlugin::register` with
`PluginRegistry` callbacks), which cannot cross a dlopen boundary by
construction, and no stable C ABI exists yet. The former stub loader and its
UI probe button were removed rather than left as a silent dead end; the
Plugins window states builtins-only plainly. In-process (built-in) plugins
are the supported extension mechanism. A future native loader needs a
designed C ABI v1 (opaque context + host callbacks, library kept loaded for
the host's lifetime) — see [`KNOWN_LIMITS.md`](KNOWN_LIMITS.md) PLUGIN-01.

## UI

**Project → Plugins…** lists built-ins, toggles the manifest list, and edits safe mode. Changes are written to `project.ron` on Save.