# Руководство по скриптам на Rust (`redox_script_sdk`)

Скрипт — это WebAssembly-модуль, который экспортирует `on_update(dt)`. Крейт `redox_script_sdk`
прячет сырые импорты `env` за функциями, которые принимают `&str` и срезы.

## Минимальный скрипт

```rust
#![cfg_attr(target_arch = "wasm32", no_std)]

fn update(_dt: f32) {
    let px = redox_script_sdk::input("px");
    if px > 2.0 {
        redox_script_sdk::emit("past_gate", px);
    }
}

redox_script_sdk::script!(update);
```

Сборка: `cargo build -p <твой_крейт> --target wasm32-unknown-unknown --release`. Крейт скрипта —
`crate-type = ["cdylib"]`. В `no_std`-режиме нужен `#[panic_handler]` (минимальный гость — `crates/redox_script_sdk/examples/hello_wasm.rs`).

## Функции

| Функция | Права (`ApiPermissions`) | Что делает |
|---|---|---|
| `input(name) -> f32` | `state` | читает вход, который хост выставил перед вызовом; неизвестное имя даёт `0.0` |
| `action(name) -> f32` | `input_actions` | уровень именованного действия ввода (аналог/цифра); неизвестное имя даёт `0.0` |
| `action_pressed(name) -> bool` | `input_actions` | стало активным с прошлого вызова; импульс на один `update` |
| `action_released(name) -> bool` | `input_actions` | стало неактивным с прошлого вызова; импульс на один `update` |
| `output(name, value)` | `state` | пишет выход, который хост читает после вызова |
| `emit(name, value)` | `events` | событие; очередь — до 256 pending между `take_events` |
| `command(name, a, b, c)` | `events` | команда игре; хост применяет их после вызова по порядку |
| `system_command(op, a, b, c)` | `commands_system` | команда `sys.<op>`, например `sys.spawn.<префаб>` |
| `raycast(o, d, max) -> Option<f32>` | `world` | расстояние до поверхности или `None` |
| `raycast_entity(o, d, max) -> Option<(EntityId, f32)>` | `world` | первая попавшая сущность |
| `find_by_name(name) -> Option<EntityId>` | `query` | сущность с именем |
| `find_by_tag(tag, &mut [EntityId]) -> usize` | `query` | сущности с тегом, сколько записано |
| `position_of(id) -> Option<[f32; 3]>` | `query` | позиция сущности |
| `overlap_sphere(c, r, &mut [EntityId]) -> usize` | `query` | сущности внутри сферы |
| `overlap_box(c, half, &mut [EntityId]) -> usize` | `query` | сущности внутри бокса |
| `get_value_of(id, key) -> Option<f32>` | `entity_values` | именованное значение чужой сущности |
| `nav_path(from, to, &mut [[f32; 3]]) -> usize` | `nav` | путь по навсетке; 0 — пути нет |

Права по умолчанию в `ScriptConfig::default()` включены все. Функция, право на которую выключено,
не линкуется: вызов даёт ошибку линковки, а не молчаливый ноль.

## Ввод: именованные значения и действия

Два пути ввода, оба живут одновременно (f32-путь не тронут):

- `input(name)` / `ScriptRuntime::set_input` — простые именованные числа. Значение персистит
  до перезаписи.
- Действия (`action*` / `ScriptRuntime::set_action_state`) — полное состояние кнопки/оси:
  уровень + рёбра `pressed`/`released`. Рёбра — импульсы: видны ровно первому гостевому
  вызову после установки, дальше рантайм их гасит (уровень не трогает). Ставить состояние
  надо непосредственно перед вызовом, который должен увидеть ребро. Минимальный пример хост↔гость —
  `crates/redox_script_sdk/examples/hello_wasm.rs` (input/output и событие на том же контракте).

## Лимиты хоста

- Имя (ключ, событие, команда, тег, имя сущности) — до 64 байт; длиннее — игнорируется.
- Событий и команд в очереди — до 256 pending; запросов к миру — до 64 за вызов (общий лимит).
- `overlap_*` — до 64 результатов; `nav_path` — до 32 точек.
- Сущности видны скрипту как `EntityId` (`u32`), это не ECS-дескриптор.
- Выключенные сущности (`sys.set_active.<id>` с 0) не находятся по имени и тегу, лучи и
  оверлэпы их пропускают.

## Hot reload

`ScriptRuntime::reload(id, wasm)` заменяет модуль под тем же id (см. `ScriptWatcher` для
поллинга файла из игрового цикла). Новый модуль инстанцируется **первым**: битый или
нелинкующийся модуль оставляет старый экземпляр полностью целым. При успешной замене
хост-состояние мигрирует автоматически:

| Переносится | Нет |
|---|---|
| inputs (именованные f32), уровни действий, outputs, очередь событий и команд (ещё не забранных), буфер логов, часы гостя, установленный world queries (тот же `Box` — повторно ставить не надо) | гостевая память: globals и статики нового модуля стартуют с нуля; рёбра действий (импульсы не мигрируют, уровни — да) |

Тесты: `crates/redox_script/tests/reload.rs` (миграция + failed reload ничего не теряет).

## Бэкенды

По умолчанию — интерпретатор `wasmi`; Cranelift-JIT `wasmtime` доступен опциональной
фичей крейта `redox_script` (`--features wasmtime`, `BackendKind::Wasmtime`) — см. ADR 0013.
Оба бэкенда обслуживают одинаковый API и права.

## Пример

`crates/redox_script_sdk/examples/hello_wasm.rs` — минимальный гость: читает именованные
входы, пишет `output`, испускает событие; собирается в `wasm32-unknown-unknown`. Тест хоста:
`crates/redox_script/tests/sdk_example.rs`.

## Чего нет

Многопоточности, прямого доступа к памяти хоста и отражения компонентов целиком: скрипт работает
только с именованными полями и командами.
