# Проверки

Локальная среда: Windows x86_64, Rust 1.99.1 GNU. Проверки выполняются без Telegram credentials.

P0.1 v2: `work_queue` tests проверяют burst >32 без потерь при доступном consumer,
bounded concurrency/backpressure, отмену полного backlog, periodic coalescing/panic и reserved
delivery при занятых regular workers. Inline routing отдельно проверяется на исключение
account/config inputs из reserved lane. Vendor sender backlog test — bounded overflow error.
Это не доказательство durable exactly-once или live Telegram recovery; [границы](EVENT_QUEUES.md).

Cargo startup regression: проверены поиск executable через existing fallback, явный ошибочный
`CARGO`, отсутствие программы/checkout/Cargo.toml и actionable errors. Служба пользователя
и её реальный PATH/права требуют проверки на целевой машине; это не ошибка dependency resolver.

P0.2: policy/manifest tests фиксируют два принятых решения (CPython bridge и двусторонние данные),
проверяют ссылку на ADR и неполный implementation status. Это проверка целостности решения,
не тест отсутствующего Python runtime, обратных codecs или ускорения.

Updater button regression: повторные inline queries одной unit возвращают тот же snapshot,
а не инвалидируют токены уже показанной клавиатуры. Проверены Update action с pinned SHA,
отказ постороннему, replacement, rich/plain fallback, TTL и удаление формы. Live self-update
этими offline-тестами не подтверждается.

P0.1: `tests/upstream_manifest.rs` сверяет pin/policy, command ownership/aliases, все langpack
values и assets с generated inventory. `scripts/test_upstream_contract.py` отдельно проверяет
static extraction без исполнения, строгие YAML failures, Git blobs вместо dirty checkout,
drift/review guards и сохранение error-report. Online `verify` воспроизводит pinned manifest;
online `drift` сверяет remote main. Это структурные проверки, не behavioral/live parity.

Этап current-main (2026-11-07): добавлены проверки каталога 66 команд / 13 модулей,
SHA-256 текущих RU/EN langpacks и terminal artwork, terminal/custom login defaults,
case-insensitive legacy aliases, unknown RTT и чередования update build-каталогов.
Отдельный synthetic Cargo project проверяет ошибку линковки до shutdown (не только type-check).
Вход, визуальное совпадение Telegram и реальный self-update этим не подтверждаются.

Accounts (2026-11-07): offline tests проверяют labels RU/EN и native-only actions,
target/TTL/token rotation, replaced attempts/shutdown, обработку synthetic chosen-result
с неверным target и replay, in-memory sessions, encrypted export без перезаписи,
публикацию config/session и cleanup при failed config write. Вход phone/code/2FA с реальным
Telegram, успешная доставка chosen-result и перезапуск после него ещё не проверены.

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --all-targets
cargo test --locked -p grammers-mtsender --features proxy --lib mtproxy::tests
cargo test --locked --doc
```

Набор покрывает dispatcher/security, encrypted sessions/storage, web access/login states, модули/формы,
media/file IDs, Bot requests/responses/objects, migration, `.info` layout/config/host metrics,
updater UI/local Git/Cargo failure/restart references, help catalogue/cards/security/pagination и MTProxy. Python fixtures содержат только
синтетические данные. Тесты TCP/TLS прокси работают на loopback, без внешнего Telegram.

CI повторяет проверки на Linux и Windows. Живые login/BotFather/business/media/DC сценарии в этот набор не входят.
Host API тестируется без Telegram: последовательный HTTP → Telegram через mock transport,
проверки capability grants/preview/cancellation/budget, реальные response bodies и loopback HTTP
redirect test. Это не подтверждение живых Telegram host операций или внешних HTTPS сервисов.
Lifecycle/Effect: hooks установки/старта/замены/выгрузки/shutdown/config, persistent suspension,
ошибки watchers, изоляция повреждённых пакетов, ревизии loops, validation и preview без state/control
side effects. Реальная доставка новых background screens/media и callback animations требует Telegram.
Release-бинарники не собираются и не поставляются.
Original parity: SHA-256 оригинальных frontend assets, точный каталог 70 команд, исходные строки,
legacy API state/app/cancel, поля code view и rounded QR SVG. Первый app screen проверен в браузере
на Rust HTTP-сервере без ввода Telegram credentials. Остальной живой login flow не проверен.

Config/Settings: `tests/config_ui.rs` проверяет исходные строки и структуру меню,
переходы home/module/parameter/folder, Boolean/Choice/MultiChoice/Series/Hidden,
Integer/Float и отключённые границы, reset confirmation, rich/plain fallback,
Premium-иконки, switch-inline input tokens и ограниченный разбор литералов.
`tests/native.rs` дополнительно проверяет `.fconfig` с reply/`&&`, сохранение первых
изменений при ошибке последующих, возврат в help, запись/сброс конфигурации,
привязку reply к чату/сообщению и ревизию config metadata.
Проверки без Telegram. Доставка chosen-inline-result, ввод и редактирование одной
живой формы, удаление, групповые/Premium особенности ещё не подтверждены.

Presentation: `tests/presentation.rs` закрепляет SHA-256 трёх исходных PNG, имена бота/форума,
схему username, структуру и стили quickstart/start, исходный шаблон ping, безопасную подстановку
значений и строки help/updater. `tests/native.rs` закрепляет 14 имён встроенных модулей,
распределение всех 66 команд, отсутствие выдуманной версии, полный список команд Settings
и чтение старых hidden-module имён. Это не живая проверка Telegram RPC или screenshot parity.

## Производительность диспетчера

Для локальной проверки без аккаунта запусти `cargo run --release --locked --example dispatch_perf`.
В каждом сценарии пример обрабатывает 10 000 разных ID, повторно проверяет каждый ID
и обращается к ограничителю частоты. Заполнение таблицы лимитов выполняется до старта таймера.

Медианы трёх запусков в WSL x86_64 с Rust 1.100.1. Для сравнения один и тот же пример
собран с `dispatcher.rs` из `becffc2` и с обновлённым кодом через rustc с уровнем оптимизации 3.

| Чатов | До | После |
| ---: | ---: | ---: |
| 1 | 294,18 мс | 1,91 мс |
| 128 | 299,64 мс | 1,81 мс |
| 4096 | 465,46 мс | 2,04 мс |

Тест охватывает только проверку повторов и частоты. Очередь хранит порядок последних
4096 ID, поэтому для удаления старой записи не требуется полный обход таблицы.

Перед вводом данных Telegram на пустом каталоге медиана VmRSS по трём запускам
составила 24,1 МиБ в dev и 12,4 МиБ в release. У обеих сборок отключены отладочные символы.
Значения зависят от загрузки файловых страниц. Для сравнения при активном аккаунте
нужны одинаковые модули, объём переписки и время после запуска. Память процесса
можно измерять по `VmRSS` и `RssAnon` в `/proc/<pid>/status` отдельно от Cargo и rustc.

## Фоновые задачи и журнал

Офлайн-проверка запускается отдельно от обычных тестов.

```sh
cargo test --release --locked --lib background_perf -- --ignored --nocapture
```

В тесте установлен один Rhai-модуль с комментарием размером 128 КиБ, одним таймером
и фильтром `^item-[0-9]{1,6}$`. Таймер ещё не сработал, сообщения не проходят фильтр.
Время установки модуля и выполнения обработчиков в замер не входит.

Медианы девяти замеров в WSL x86_64, Rust 1.100.1, по три замера за запуск.
До изменений использован код `ead9094` с той же нагрузкой через прежние методы
планировщика и фильтров. Сборка во время замеров не запускалась.

| Нагрузка | До | После |
| --- | ---: | ---: |
| 100 проверок расписания | 9,568 мс | 0,033 мс |
| 1 000 проверок фильтра | 40,607 мс | 0,042 мс |
| Запись 8 МиБ в кольцевой буфер блоками по 4 КиБ | 21,027 мс | 0,148 мс |
| 100 полных копий журнала по 256 КиБ | 0,474 мс | 0,510 мс |

При отправке логов в Telegram каждый аккаунт отслеживает изменения журнала отдельно.
Если ничего не менялось, бот пропускает копирование, скрытие секретов и поиск ошибок.
Повторное использование скомпилированного фильтра требует памяти. Для больших выражений
действует прежний путь без кэширования. При замене или удалении модуля его старые
фильтры освобождаются после окончания текущих обработчиков.

Эти цифры относятся к отдельным операциям. Для оценки ОЗУ и CPU подключённого бота
нужно повторить замеры с активным аккаунтом.

## Память при сохранении сессии

[session_perf](../examples/session_perf.rs) создаёт временную сессию со 100 000 вымышленных
пользователей. При каждом сохранении меняется состояние обновлений. После открытия файла
тест проверяет наличие всех пользователей и последнее значение счётчика. Подключение
к Telegram и данные существующих аккаунтов не требуются.

```sh
cargo build --release --locked --example session_perf
TMPDIR=/dev/shm /usr/bin/time -v target/release/examples/session_perf
TMPDIR=/dev/shm /usr/bin/time -v target/release/examples/session_perf 500
```

Медианы трёх запусков в WSL x86_64 с временной папкой на tmpfs. Базовая версия
`9cef61f` запускалась с той же нагрузкой. Пиковый RSS измерен для всего процесса
примера, включая подготовку данных и повторное чтение. Время измерено только для записи.

| Показатель | До | После |
| --- | ---: | ---: |
| Пиковый RSS | 31 452 КиБ | 14 312 КиБ |
| 20 сохранений | 600,2 мс | 268,8 мс |

При 500 сохранениях подряд RssAnon на 10-й записи составил 11 504 КиБ, на каждой
сотой записи с 100-й по 500-ю — 11 508 КиБ. Размер файла после 20 записей в обеих
версиях составил 6 189 481 байт. Тест совместимости проверяет чтение формата в обе
стороны. Скорость записи на диске и память авторизованного бота нужно измерять отдельно.
