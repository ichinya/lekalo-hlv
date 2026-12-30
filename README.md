# lekalo-hlv

Bridge между [Lekalo](https://github.com/ichinya/lekalo) и [HLV](https://github.com/lee-to/hlv): сопоставление требований, trace и фактических результатов исполнения с контрактами HLV external execution evidence.

- Языконезависимый: один bridge обслуживает PHP-, TypeScript- и Python-проекты.
- HLV остаётся необязательным для Lekalo; становится обязательным для проекта, если политика приёмки требует его gate.
- Задача сопоставления — [#1](https://github.com/ichinya/lekalo-hlv/issues/1); общий план отделения — [ichinya/lekalo#241](https://github.com/ichinya/lekalo/issues/241).

## Реализация

`src/lib.rs` владеет HLV-политикой однозначного сопоставления test/gate с внешней ревизией. Отсутствие, несколько соответствий и устаревшая ревизия возвращаются отдельно. Общий граф, проверка trace manifest и коды диагностики принадлежат ядру.

Проверить сервис и команду запуска можно через `cargo test --workspace --locked` на Rust 1.89 или новее. Тесты с настоящим HLV запускаются отдельно.

GitHub Actions запускает [проверки пакета](.github/workflows/ci.yml) для pull request и изменений в `main`.

## Процессный сервис

```sh
cargo install --locked --path . --root /your/tools
```

Добавьте `/your/tools/bin` в PATH, укажите `services.trace` (`command: ["lekalo-hlv"]` в JSON или блочной последовательностью YAML) в `lekalo.yaml` и выполните `lekalo runtime lock`. Процесс реализует `describe` и `trace.mappings` в оболочке `lekalo/runtime/v1`. Ядро не компилирует этот пакет и не содержит его копии. [Схемы и ограничения](https://github.com/ichinya/lekalo/blob/main/docs/external-services.md). Сборка использует `debug=0`, `incremental=false`.

После установки бинарника в PATH можно указать `gh/ichinya/lekalo-hlv` в services. При lock ядро сверяет идентичность и версию исполняемого сервиса с Git-манифестом.

### Исполнение с HLV evidence v1

Команда `lekalo-hlv-run` собирается отдельно от сервиса `lekalo-hlv`.
Для установки выполните в корне репозитория

```sh
cargo install --locked --path runner
```

Если раньше команда устанавливалась через pipx, после перехода проверьте,
что в PATH первой идёт версия из Cargo. Требуется `hlv` с командами
`evidence snapshot` и `check --strict --structural-only`. Путь к исполняемому
файлу можно передать через `--hlv`.
В `project.yaml` или `.hlv/project.yaml` настройте `execution_evidence` и области входов.
В проверенном файле плана каждому binding ID соответствует массив аргументов
реального теста, например `{"api-contract": ["lekalo", "validate", "--strict"]}`.
Значение `null` явно пропускает проверку. Каждый идентификатор должен
встречаться в плане один раз. При повторе запуск завершается с кодом 2
до вызова HLV и тестовых команд.

```sh
lekalo-hlv-run --root . --plan ci/hlv-runners.json --revision "$GIT_COMMIT" --run-id "$CI_RUN_ID"
```

Команда вызывает строгую структурную проверку, снимает HLV snapshots до и
после каждого процесса, сохраняет его вывод в `.lekalo/hlv-runs` и атомарно
публикует HLV run manifest по пути из `project.yaml`. Изменение входов даёт
`incomplete`, ненулевой код теста даёт `failed`. После публикации команда
выполняет полный `hlv check --strict --json` с настроенными gates и сверяет
run ID и редакцию. Простое подключение `services.trace` выполняет только mapping.

Запускайте только проверенные планы. Команды получают права пользователя
и выполняются в корне проекта. Оболочка автоматически не вызывается.
Если программа недоступна, проверка получает статус `incomplete`.

| Код возврата | Результат |
|---|---|
| 0 | Все проверки прошли, HLV подтвердил результаты для этого запуска и ревизии |
| 1 | Результат хотя бы одной проверки не подтверждён |
| 2 | Ошибка аргументов, плана, структурной проверки, доступа к файлам или протокола HLV |

Для интеграционного теста на Linux задайте `HLV_BIN` и `HLV_FIXTURE`
абсолютными путями к HLV 1.1.0 и его каталогу
`tests/fixtures/execution-evidence-project`. Точная ревизия проекта и SHA-256
бинарника указаны в [CI](.github/workflows/ci.yml).

```sh
cargo test --locked -p lekalo-hlv-run --test execution -- --ignored
```
