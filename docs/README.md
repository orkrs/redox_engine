# Documentation index

Основная документация движка. Планы, спеки задач, бэклоги и отчёты о проделанной работе здесь не хранятся — история в [`CHANGELOG.md`](../CHANGELOG.md) и git.

| Документ | Что это |
|---|---|
| [`ARCHITECTURE.md`](ARCHITECTURE.md) | Архитектура as-built: слои, порядок проходов кадра, граф зависимостей ресурсов |
| [`CRATES.md`](CRATES.md) | Сгенерированный список workspace-крейтов (CI проверяет актуальность) |
| [`BENCHMARKS.md`](BENCHMARKS.md) | Датированные замеры производительности (CPU criterion + GPU-проходы) |
| [`PROFILING.md`](PROFILING.md) | Tracy (CPU+GPU зоны) и RenderDoc (захват кадра по F9) |
| [`KNOWN_LIMITS.md`](KNOWN_LIMITS.md) | Открытые ограничения с числами и обходными путями |
| [`NETWORKING.md`](NETWORKING.md) | Транспорт, HELLO v2, репликация, предсказание, голос |
| [`ASSETS.md`](ASSETS.md) | Пайплайн ассетов: cook, `.pak`, KTX2/Basis, стриминг |
| [`SCRIPTING_GUIDE.md`](SCRIPTING_GUIDE.md) | WASM-скрипты: гость, хост-API, горячая перезагрузка |
| [`AUDIO_AUTHORING.md`](AUDIO_AUTHORING.md) | Аудио: стемы, cue, пространственный звук, окклюзия |
| [`EDITOR_PLUGINS.md`](EDITOR_PLUGINS.md) | Плагины редактора (built-in; нативные cdylib не поддерживаются) |
| [`adr/`](adr/) | Architecture Decision Records — принятые и отклонённые решения с обоснованиями |
| [`reference/shaders/`](reference/shaders/) | Справка по шейдерам |

Корень репозитория: [`README.md`](../README.md) (статус и быстрый старт), [`PROJECT_MAP.md`](../PROJECT_MAP.md) (карта файлов), [`CONTRIBUTING.md`](../CONTRIBUTING.md) (правила сборки/тестов/релиза), [`CHANGELOG.md`](../CHANGELOG.md) (история релизов).
