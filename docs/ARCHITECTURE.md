# RedOx Engine — архитектура (as-built)

> Сверено с кодом 2026-12-15. Источник истины для порядка кадра —
> `crates/redox_render/src/renderer/frame.rs`; тот же порядок продублирован как декларация в
> `crates/redox_render/src/frame_graph.rs`, а тесты `every_declared_pass_has_an_implementation_in_the_renderer`
> и `execution_order_is_the_compiled_graph_order` падают, если они разошлись.

## Что это

Рендерер: forward-пайплайн с кластерным светом, Virtual Geometry (meshlet'ы, visibility-буфер,
GPU-обход DAG за флагом `dag_traverse`, стриминг страниц по GPU-запросам за флагом) и виртуальные
карты теней (VSM) как единственный источник прямых теней. Каскадные карты теней (CSM) удалены.
Всё на wgpu 30 и WGSL; окно — winit 0.30. AA по умолчанию — Sharp pipeline
(MSAA + Smart Resolve + SMAA + RCAS); TAA/TSR (апскейл при `render_scale < 1`) — opt-in через
`enable_taa(true)`, режимы взаимоисключающие.

## Слои

| Группа | Крейты |
|---|---|
| Ядро | `redox_core` (цикл приложения, окно, диспетчер систем, состояния), `redox_ecs` (archetype ECS), `redox_math`, `redox_reflect` + `redox_reflect_derive` |
| Рендер | `redox_render` (wgpu-рендерер; зависит от anim, asset, ecs, math, reflect, vfx), `redox_matgraph`, `redox_vfx` |
| Мир и контент | `redox_scene` (OFPA-мир, `world.bin`, сохранения, PCG), `redox_asset` (GUID/.meta, `.pak`, KTX2), `redox_cook` (офлайн-пайплайн), `redox_physics` (rapier3d), `redox_nav` (navmesh, avoidance) |
| Персонажи и ввод | `redox_anim` (скелет, клипы `.rclip`, скиннинг CPU/GPU Auto, IK, граф), `redox_audio` (kira + окклюзия через raycast физики), `redox_voice` (libopus, jitter buffer), `redox_input` (клавиатура, мышь, геймпады, IME), `redox_gameplay` (GAS-lite заморожен ADR 0019, StateTree жив), `redox_ui` (egui + собственный game-UI) |
| Сеть и скриптинг | `redox_net` (UDP-транспорт с HELLO v2, репликация, предсказание), `redox_script` + `redox_script_sdk` (WASM: wasmi по умолчанию, wasmtime opt-in, ADR 0013) |
| Платформа | `redox_profile` (opt-in Tracy-шим, ADR 0021), `redox_log` (crash-tail лог, ADR 0022) |
| Редактор | девять `redox_editor*`: core, ui, viewport, scene, assets, build, debugger, plugins + бинарь `redox_editor` |

Граф внутренних зависимостей генерируется: [`CRATES.md`](CRATES.md).

## Кадр: порядок проходов

Метки совпадают с GPU-профайлером (`gpu_profiler.mark`) и с `frame_graph.rs`.
Часть проходов условна (VG-resolve только при контенте Virtual Geometry, scatter_light — только в режиме ScatterLight).

| # | Проход | Что делает |
|---|---|---|
| 1 | `shadow_passes` | запрошенные страницы VSM и точечные тени |
| 2 | `gi_update` | обновление GI-проб: GPU-трассировка по глобальному SDF, семплирование на GPU |
| 3 | `cluster_vg_cull` | кластерное отсечение света, фаза 1 отсечения VG (читает прошлый кадр Hi-Z) |
| 4 | `normal_prepass_hiz` | глубина + нормали + material surface, пирамида Hi-Z |
| 5 | `gtao` | GTAO: raw в половинном разрешении, blur, апсемплинг на весь кадр |
| 6 | `vsm_screen_shadow` | экранная (темпорально фильтрованная) маска теней из VSM |
| 7 | `forward` | непрозрачный PBR (с субстрейт-слоями) в HDR `Rgba16Float`; MRT: velocity, diffuse-only radiance для SSS, реактивная маска |
| 8 | `vg_visibility_resolve` | VG: visibility-буфер → полноэкранный resolve в HDR |
| 9 | `transparent` | прозрачные объекты |
| 10 | `msaa_resolve_particles` | MSAA-resolve, затем GPU-частицы |
| 11 | `scatter_light` | стохастический путь точечных света (режим ScatterLight) |
| 12 | `taa_tonemap_bloom_smaa` | пост-цепочка: эффекты (SSS/SSR/GI-reflect/fog/motion blur при включённых настройках), bloom, TAA или Sharp AA (тонмаппинг + SMAA + RCAS), запись в backbuffer |
| 13 | `frame_tail` | копия глубины для TAA следующего кадра, отправка очереди |

Порядок исполнения берётся из скомпилированного графа: `frame_pass_order()` задаёт последовательность,
`run_frame_pass` в `frame.rs` запускает метод на каждый проход. Подготовка буферов, джиттер TAA и список
грязных страниц VSM выполняются до проходов (`begin_frame_state`), отправка очереди — после (`finish_frame`).

### Граф кадра: что реализовано

| Что | Статус |
|---|---|
| Типы доступа | `Access` (цель рендера, глубина, чтение шейдером, storage, копирование); `read_as`/`write_as` |
| Буферы | `create_buffer`/`import_buffer`, `read_buf`/`write_buf`; зависимости и время жизни те же, что у текстур |
| Флаги использования | `compile()` сверяет `TextureUsages`/`BufferUsages` с объявленным доступом (`MissingUsage`, `MissingBufferUsage`) |
| Чтение и запись одного ресурса в проходе | ошибка `SelfDependency`, если не указан `read_write` |
| План барьеров | `CompiledGraph::barrier_plan` (информационно; барьеры ставит wgpu) |
| Длина критического пути | `critical_path_len` |
| Отчёт | `CompiledGraph::report()`, `frame_graph_report(w, h)`, `Renderer::frame_graph_report()` |
| Слот-план и переиспользование | `TransientPool` распределяет транзиенты по слотам с учётом времён жизни и форматов; измеренная экономия алиасинга на 1920×1080 — 0 байт (RND-09 в [`BENCHMARKS.md`](BENCHMARKS.md)): у транзиентов разные форматы или пересекающиеся времена жизни |
| Проверка объявления против работы | `UsageLog` записывается из `renderer/frame*.rs` в debug-сборках (`FrameState.usage`); runtime-верификация (`verify_usage`) в release-кадр не подключена |
| Граф в CI | тесты `frame_graph` (порядок, валидность слот-плана, DOT-экспорт) идут в обычном прогоне |

Не завершено: проходы по-прежнему владеют значительной частью текстур напрямую (импорты графа —
персистентные цели рендерера, а не пул графа); крупные проходы (`taa_tonemap_bloom_smaa`) не разбиты
на условные с замером экономии от отключения. Ограничение wgpu: нет placed resources и ручных барьеров,
поэтому «алиасинг» — один физический `wgpu::Texture` на несколько логических с совместимым описанием
и непересекающимися временами жизни.

## Что работает и как проверено

| Область | Статус | Проверка |
|---|---|---|
| Кадр целиком | рисуется на RTX 4060 Ti (Vulkan) | `demo_skinned --golden`: 3 эталонных кадра, ошибка 0.00 при повторе |
| Тени | только VSM | golden-кадры, юнит-тесты `vsm_clipmap`, гейт dirty-страниц в BENCHMARKS |
| Кэш пайплайнов | Vulkan: дисковый кэш; на DX12/Metal `get_data()` всегда `None` (RND-12 в [`KNOWN_LIMITS.md`](KNOWN_LIMITS.md)) | холодный старт на Vulkan |
| ECS | тесты, property-тесты, Miri (подмножество) | штатный `cargo test` |
| Ассеты | GUID, `.pak` (версия 3; LZ4 по умолчанию, zstd codec 2 opt-in — ADR 0015), счётчики ссылок, зависимости, KTX2 (Basis/Zstd, кубы, массивы), стриминг mip | `crates/redox_asset/tests/` |
| Ввод | контексты, геймпады (gilrs), текст/IME | юнит-тесты; живое железо — на владельце (см. KNOWN_LIMITS) |
| Анимационный граф | параметры, state machine, blend tree 1D, слои с маской, additive-слой, root motion, foot IK, события; клипы `.rclip` v1 | `redox_anim` тесты; `demo_game` процедурный риг |
| Игровой UI | раскладка, масштаб, локализация RU/EN (fallback-цепочка и plurals), фокус, стек экранов, текстовые поля с IME | `redox_ui::game` тесты; `demo_game` |
| Стриминг текстур | `TextureStreamer`: нижние mip сразу, mip по размеру на экране, бюджет памяти | GPU-тесты стриминга |
| Ресайз окна | пересоздаёт текстуры; привязки тонмаппинга перепривязаны к новому bloom | `resize_bloom` (3 режима AA) |
| Редактор `--play` | настоящий headless play-host на RenderHost (`run_play_host`), `--run-sample` рендерит реальные кадры | тесты редактора, ручной smoke |

## Известные ограничения

Полный реестр открытых ограничений с числами и обходными путями — [`KNOWN_LIMITS.md`](KNOWN_LIMITS.md). Коротко по рендеру:

- GI-пробы трассируются на GPU по глобальному SDF (без аппаратного RT; CPU готовит параметры проб и точки света). SDF запекается офлайн (`bake-sdf` в cook; большие меши тайлятся в кирпичи).
- Скиннинг: режим `Auto` — CPU для мелких мешей, GPU-compute (батч, один submit на кадр) для крупных/множественных; порог `GPU_SKIN_MIN_VERTICES = 1024` измерен (ANM-04 в BENCHMARKS).
- Объекты кадра сортируются по (меш, материал) и рисуются instanced draw'ами (CPU-инстансинг).
- Физика: шарниры (fixed, hinge, slider, ball, spring, rope) с лимитами, моторами и разрывом по силе; ragdoll строится из bind-позы произвольного скелета (`humanoid()` выводит offset, ось капсулы и hinge axis из фреймов).
- Порядок проходов задаёт граф, но зависимости текстур объявлены вручную и не выводятся из кода проходов.
- Горячая перезагрузка шейдеров (`ShaderHotReload`, feature `shader-hot-reload`) пересобирает зарегистрированные `ReloadablePass`-группы; часть compute-проходов VG и IBL требует перезапуска.
- CI: 9 job в `.github/workflows/ci.yml` (см. [`../CONTRIBUTING.md`](../CONTRIBUTING.md)).
