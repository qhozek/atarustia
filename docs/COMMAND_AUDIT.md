# Проверка команд Ataraxia

Эталон [Ataraxia 49cfc85](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2).
Сравнение с Rust по исходникам. Ссылки на командах ведут к обработчикам оригинала.
В [карточках сценариев](../contracts/command-behavior.json) перечислены ожидаемые ошибки,
ответы, подтверждения и изменения состояния для каждой команды.

**Отличие** означает, что при чтении кода найдено расхождение.
**Проверить** означает, что для вывода нужны дополнительные прогоны.
Ни одна отметка не подтверждает полное совпадение в Telegram.

Для каждого прогона сравниваем одинаковые входные данные на двух версиях.
Проверяем успешный вызов и ошибку, ответ на сообщение, права владельца и другого пользователя,
тексты RU/EN, сущности, кнопки, отмену и итоговое состояние после перезапуска.
Опасные для данных действия проверяем на одноразовых тестовых данных.

## Executor

| Команда | Аргументы оригинала | Rust | Статус | Наблюдение и проверка |
|---|---|---|---|---|
| [`.e`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/executor.py#L361) | `<Python code> or code from reply` | [commands](../src/commands.rs) | Отличие | [CPython](PYTHON.md) с meval 2.5, await, reply и отдельным print. Только исходящие сообщения самого владельца. Через ataraxia-tl доступны сообщения, файлы, получение пользователей и 82 TL-запроса. |
| [`.ec`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/executor.py#L583) | `<C code>` | [commands](../src/commands.rs) | Отличие | Нужен --allow-shell. Сборка и запуск возвращают текст процесса. Сверить сообщения компилятора и оформление ошибки. |
| [`.ecpp`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/executor.py#L524) | `<C++ code>` | [commands](../src/commands.rs) | Отличие | Нужен --allow-shell. Сверить предупреждения C++, ошибку сборки и таймаут. |
| [`.enode`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/executor.py#L587) | `<JavaScript code>` | [commands](../src/commands.rs) | Отличие | Нужен --allow-shell. Проверить отсутствие Node, stderr и разметку результата. |
| [`.terminal`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/executor.py#L607) | `<shell command>` | [commands](../src/commands.rs) | Отличие | Вывод после завершения. Потоки объединены, stdin закрыт. Отдельно проверить отмену, grep и длинный вывод. |
| [`.terminate`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/executor.py#L657) | `reply to running command [-f]` | [commands](../src/commands.rs) | Отличие | Отмена по ID сообщения из ответа. Нет различия между обычной остановкой и -f. |

## InlineStuff

| Команда | Аргументы оригинала | Rust | Статус | Наблюдение и проверка |
|---|---|---|---|---|
| [`.ch_ataraxia_bot`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/inline_stuff.py#L38) | `[bot username]` | [commands](../src/commands.rs) | Отличие | Только Избранное. Создаёт бота или запрашивает токен. Нет отдельной обработки дополнительных имён Premium. |
| [`.ch_bot_token`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/inline_stuff.py#L87) | `<bot token>` | [commands](../src/commands.rs) | Отличие | Только Избранное. Сохраняет токен и перезапускает процесс. Сверить удаление сообщения и ошибки валидации. |

## Loader

| Команда | Аргументы оригинала | Rust | Статус | Наблюдение и проверка |
|---|---|---|---|---|
| [`.clearmodules`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/loader.py#L1087) | `no arguments; inline confirmation` | [control_ui](../src/control_ui.rs) | Отличие | Подтверждение выгрузки пакетов. Автоперезапуск оригинала пока не воспроизводится. |
| [`.dlm`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/loader.py#L212) | `<URL> [URL ...]` | [commands](../src/commands.rs) | Отличие | Один JSON-пакет или несколько прямых HTTPS-ссылок на .py с проверкой зависимостей и сводкой ошибок. Нет проверки обновлений Python по URL. |
| [`.lm`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/loader.py#L298) | `file on command message or reply to source file` | [commands](../src/commands.rs) | Отличие | Файл или ответ на файл. JSON до 512 КиБ, [Python](PYTHON.md) до 5 МиБ с расширением .py. Недостающие wheel-пакеты из `# requires:` устанавливаются в venv. Системные пакеты не устанавливаются. |
| [`.ml`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/loader.py#L1332) | `<module query>` | [commands](../src/commands.rs) | Отличие | Отправляет JSON или исходник .py по имени модуля. Для Python принимает также имя класса. Нет поиска ближайшего имени. |
| [`.ulm`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/loader.py#L948) | `<module> [additional selection/flags as handler permits]` | [commands](../src/commands.rs) | Отличие | Выбор через запятую и перенос строки, отказ для ядра, сводка результатов. Нет очистки данных по -f. |

## Quickstart

Нет публичных команд. Проверить приветствие, выбор языка и создание служебного форума.

## Settings

| Команда | Аргументы оригинала | Rust | Статус | Наблюдение и проверка |
|---|---|---|---|---|
| [`.addalias`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/settings.py#L184) | `<alias> <command> [fixed arguments]` | [commands](../src/commands.rs) | Отличие | Сохраняет регистр аргументов, нормализует имя. Ошибки неизвестной цели и совпадения имени идут через общий обработчик. |
| [`.aliases`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/settings.py#L166) | `no arguments` | [commands](../src/commands.rs) | Проверить | Список из Settings. Сравнить пустой список и оформление длинного списка. |
| [`.ataraxia`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/settings.py#L39) | `no arguments` | [original](../src/original.rs) | Проверить | Карточка версии. Сравнить ссылки и оформление для обоих типов аккаунтов. |
| [`.cleardb`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/settings.py#L245) | `no arguments; inline confirmation` | [control_ui](../src/control_ui.rs) | Отличие | Кнопки отмены и очистки. В порте требуется Избранное, перед сбросом сохраняется локальная копия. |
| [`.clearmodule`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/settings.py#L267) | `<module or DB section>; inline confirmation` | [control_ui](../src/control_ui.rs) | Отличие | Подтверждение удаления раздела. Проверить соответствие имён разделов классам Python. |
| [`.delalias`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/settings.py#L221) | `<alias>` | [commands](../src/commands.rs) | Отличие | Удаляет без учёта регистра ASCII. Отсутствующий алиас даёт общую ошибку alias not found. |
| [`.nonickchat`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/settings.py#L451) | `no arguments in current group/chat` | [preferences](../src/preferences.rs) | Проверить | Переключает текущий чат, отказывает в личке. Сравнить ответ и запись в БД. |
| [`.nonickchats`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/settings.py#L572) | `no arguments` | [preferences](../src/preferences.rs) | Проверить | Формирует ссылки чатов. Проверить пустой список и недоступные чаты. |
| [`.nonickcmd`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/settings.py#L482) | `<command>` | [preferences](../src/preferences.rs) | Отличие | Проверяет команду и меняет список. Неизвестная команда даёт общую ошибку. |
| [`.nonickcmds`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/settings.py#L517) | `no arguments` | [preferences](../src/preferences.rs) | Проверить | Формирует список с префиксом. Сравнить пустой список и смену префикса. |
| [`.nonickuser`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/settings.py#L429) | `reply to user message` | [preferences](../src/preferences.rs) | Отличие | Помимо ответа принимает явную цель. Сверить отсутствие ответа и неизвестного пользователя. |
| [`.nonickusers`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/settings.py#L535) | `no arguments` | [preferences](../src/preferences.rs) | Проверить | Создаёт ссылки пользователей. Проверить пустой список и недоступные аккаунты. |
| [`.setprefix`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/settings.py#L76) | `<prefix> [user]` | [commands](../src/commands.rs) | Проверить | Валидирует префикс, поддерживает персональный. Проверить запрет s, группу и временные права. |
| [`.settings`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/settings.py#L778) | `no arguments` | [config_ui](../src/config_ui.rs) | Проверить | Переключатели и подтверждение перезапуска. Проверить все переходы и сохранение после перезапуска. |
| [`.watcher`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/settings.py#L379) | `<watcher name> [-c\|-p] [-o\|-i]` | [preferences](../src/preferences.rs) | Отличие | Берёт первое слово с учётом регистра. Конфликтующие флаги отклоняет вместо выбора по приоритету. |
| [`.watcherbl`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/settings.py#L329) | `<watcher name>` | [preferences](../src/preferences.rs) | Отличие | Изменяет список чатов. Имя ищется по первому слову с учётом регистра. |
| [`.watchers`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/settings.py#L316) | `no arguments` | [preferences](../src/preferences.rs) | Отличие | Перечисляет наблюдателей пакетов. Не охватывает Python и все настройки фильтров. |

## Tester

| Команда | Аргументы оригинала | Rust | Статус | Наблюдение и проверка |
|---|---|---|---|---|
| [`.clearlogs`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/test.py#L146) | `no arguments` | [commands](../src/commands.rs) | Проверить | Очищает буфер. Сравнить ответ для пустого и заполненного журнала. |
| [`.logs`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/test.py#L155) | `[numeric or named level] [force_insecure]` | [control_ui](../src/control_ui.rs) | Отличие | Выбор уровня, предупреждение и возврат. Выдача ограничена Избранным, фильтрация по уровням Rust, буфер общий. |
| [`.ping`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/test.py#L353) | `no arguments` | [presentation](../src/presentation.rs) | Проверить | MTProto RTT и шаблон. Сравнить неизвестную задержку, баннер и отказ Rich. |

## Translations

| Команда | Аргументы оригинала | Rust | Статус | Наблюдение и проверка |
|---|---|---|---|---|
| [`.dllangpack`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/translations.py#L100) | `<langpack URL>` | [i18n](../src/i18n.rs) | Отличие | Загружает один HTTPS-пакет для текущего языка. Не вся цепочка переводов использует его. |
| [`.setlang`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/translations.py#L59) | `[language codes and/or langpack URLs ...]` | [control_ui](../src/control_ui.rs) | Отличие | Меню EN/RU и выбор без учёта регистра. Цепочка языков и URL пока не поддерживается. |

## Updater

| Команда | Аргументы оригинала | Rust | Статус | Наблюдение и проверка |
|---|---|---|---|---|
| [`.restart`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/updater.py#L265) | `[-f]` | [update_flow](../src/update_flow.rs) | Проверить | Проверить подтверждение, -f, недоступного бота и редактирование результата после запуска. |
| [`.source`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/updater.py#L601) | `no arguments` | [commands](../src/commands.rs) | Проверить | Использует строку оригинала и ссылку Ataraxia. Сверить отображение и предпросмотр ссылки. |
| [`.update`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/updater.py#L358) | `[-f]` | [update_flow](../src/update_flow.rs) | Проверить | Проверить карточку, отказ, повтор сборки, расхождение истории и итог в том же сообщении. |

## ataraxiaAccounts

| Команда | Аргументы оригинала | Rust | Статус | Наблюдение и проверка |
|---|---|---|---|---|
| [`.addacc`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/ataraxia_accounts.py#L41) | `[user ID\|username] [force_insecure], or reply` | [accounts](../src/accounts.rs) | Проверить | ID, имя или ответ открывают форму входа. Проверить отмену, истечение срока и перезапуск после сохранения. |

## ataraxiaBackup

| Команда | Аргументы оригинала | Rust | Статус | Наблюдение и проверка |
|---|---|---|---|---|
| [`.backupall`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/ataraxia_backup.py#L576) | `no arguments` | [commands](../src/commands.rs) | Отличие | Создаёт локальную и отправляемую копии в формате Rust. Нет полного архива Python. |
| [`.backupdb`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/ataraxia_backup.py#L543) | `no arguments` | [commands](../src/commands.rs) | Отличие | Выгружает базу в формате Rust. Сверить получателя при недоступности темы. |
| [`.backupmods`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/ataraxia_backup.py#L558) | `no arguments` | [commands](../src/commands.rs) | Отличие | Сохраняет пакеты Rhai. Нет исходных Python-модулей и их структуры в ZIP. |
| [`.restoreall`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/ataraxia_backup.py#L589) | `reply to backup file` | [commands](../src/commands.rs) | Отличие | Ответ на файл в Избранном. Сначала восстанавливает БД, модули только подготавливает. Нужна проверка частичного сбоя. |
| [`.restoredb`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/ataraxia_backup.py#L554) | `reply to DB or full backup file` | [commands](../src/commands.rs) | Отличие | Принимает родной формат порта. На ZIP выдаёт подсказку вместо восстановления. Проверить сохранность токена. |
| [`.restoremods`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/ataraxia_backup.py#L572) | `reply to module or full backup file` | [commands](../src/commands.rs) | Отличие | Подготавливает пакеты для отдельного подтверждения. Не устанавливает Python из архива или списка URL. |
| [`.set_backup_period`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/ataraxia_backup.py#L329) | `<integer hours 0..199>` | [control_ui](../src/control_ui.rs) | Проверить | Проверить диапазон 0–199 часов, отключение и префикс в ответе. |

## ataraxiaConfig

| Команда | Аргументы оригинала | Rust | Статус | Наблюдение и проверка |
|---|---|---|---|---|
| [`.config`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/ataraxia_config.py#L891) | `[module] [parameter]` | [config_ui](../src/config_ui.rs) | Отличие | Все 24 встроенных параметра и библиотеки Python есть в меню. Остались отличия в обновлении вывода терминала, фильтрации логов и валидации. |
| [`.fconfig`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/ataraxia_config.py#L909) | `<module> <parameter> <value> [&& <parameter> <value> ...], value may come from reply` | [config_ui](../src/config_ui.rs) | Отличие | Последовательная запись и ввод из ответа. Ограниченный разбор значений и набор валидаторов. |

## ataraxiaInfo

| Команда | Аргументы оригинала | Rust | Статус | Наблюдение и проверка |
|---|---|---|---|---|
| [`.help`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/ataraxia_info.py#L786) | `[module\|command\|alias] [-f\|-c\|-l]` | [help](../src/help.rs) | Проверить | Каталог, фильтры, алиасы, страницы и кнопки. Проверить права в группе, Premium, возврат из карточки и отказ Rich. |
| [`.helphide`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/ataraxia_info.py#L199) | `<module ...>` | [preferences](../src/preferences.rs) | Проверить | Переключает видимость выбранных модулей. Сравнить счётчики и неизвестные имена. |
| [`.info`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/ataraxia_info.py#L154) | `no arguments` | [info](../src/info.rs) | Проверить | Шаблоны и баннер. Проверить фото, предпросмотр, пустой URL и переход на обычное сообщение. |

## ataraxiaSecurity

| Команда | Аргументы оригинала | Rust | Статус | Наблюдение и проверка |
|---|---|---|---|---|
| [`.delsgroup`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/ataraxia_security.py#L320) | `<name>` | [security_ui](../src/security_ui.rs) | Проверить | Проверить удаление и повторный запрос отсутствующей группы. |
| [`.inlinesec`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/ataraxia_security.py#L454) | `[inline command]` | [control_ui](../src/control_ui.rs) | Отличие | Переключатель для всех и для обработчика. Каталог ограничен обработчиками Rust и пакетов. |
| [`.newsgroup`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/ataraxia_security.py#L223) | `<name>` | [security_ui](../src/security_ui.rs) | Отличие | Исходные ответы для пустого, некорректного и занятого имени. В порте действует лимит длины. |
| [`.owneradd`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/ataraxia_security.py#L606) | `<user ID\|username> or reply` | [control_ui](../src/control_ui.rs) | Проверить | Вызов по ID, имени или ответу. Проверить отмену, подтверждение и предложение NoNick. |
| [`.ownerlist`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/ataraxia_security.py#L627) | `no arguments` | [control_ui](../src/control_ui.rs) | Проверить | Проверить ссылки, персональный префикс и недоступного пользователя. |
| [`.ownerrm`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/ataraxia_security.py#L610) | `<user ID\|username> or reply` | [control_ui](../src/control_ui.rs) | Проверить | Проверить удаление по имени, ID и ответу, а также запрет удаления основного владельца. |
| [`.querysec`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/ataraxia_security.py#L479) | `no arguments` | [control_ui](../src/control_ui.rs) | Проверить | Переключатель внешних запросов и уведомление о сохранении. Проверить повторное открытие и отказ постороннему. |
| [`.security`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/ataraxia_security.py#L430) | `[command]` | [control_ui](../src/control_ui.rs) | Отличие | Глобальная маска и 11 переключателей команды. Критичные команды остаются доступны только владельцам. |
| [`.sgroup`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/ataraxia_security.py#L262) | `<name>` | [security_ui](../src/security_ui.rs) | Отличие | Карточка с участниками и правилами. Даты показываются в UTC. |
| [`.sgroupadd`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/ataraxia_security.py#L372) | `<group> [user], or reply` | [security_ui](../src/security_ui.rs) | Проверить | Проверить ID, имя, ответ и повторное добавление. |
| [`.sgroupdel`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/ataraxia_security.py#L401) | `<group> [user], or reply` | [security_ui](../src/security_ui.rs) | Проверить | Проверить удаление ответом и отсутствие пользователя в группе. |
| [`.sgroups`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/ataraxia_security.py#L247) | `no arguments` | [security_ui](../src/security_ui.rs) | Проверить | Список групп с числом участников и действующих разрешений. Проверить пустое состояние. |
| [`.tsec`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/ataraxia_security.py#L1120) | `<user\|chat\|sgroup> [target] [command\|module\|inline rule] [duration]` | [security_ui](../src/security_ui.rs) | Отличие | Список и подтверждение, сроки s/m/h/d. Остались выбор неоднозначных правил, отображение чатов и часть синтаксиса. |
| [`.tsecclr`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/ataraxia_security.py#L1041) | `<user\|chat\|sgroup> [target]` | [security_ui](../src/security_ui.rs) | Отличие | Удаление для пользователя, чата или группы. Проверить отсутствующие правила и разрешение имени чата. |
| [`.tsecrm`](https://git.break.wtf/xenside/ataraxia/src/commit/49cfc85d92269a391c5cb988d8ad6bd908201ab2/ataraxia/modules/ataraxia_security.py#L957) | `<user\|chat\|sgroup> [target] <rule>` | [security_ui](../src/security_ui.rs) | Отличие | Явная или неявная цель. Проверить выбор между командой и модулем и ответ при отсутствии совпадений. |
