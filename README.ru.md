<p align="center">
  <img src="assets/atarustia.png" width="720" alt="atarustia">
</p>

<h3 align="center"><a href="https://git.break.wtf/xenside/ataraxia">Ataraxia</a>, but in Rust.</h3>

<p align="center">
  <a href="README.md">English</a> · <strong>Русский</strong>
</p>

<p align="center">
  <a href="#запуск">Запуск</a> ·
  <a href="#модули">Модули</a> ·
  <a href="docs/ORIGINAL_PARITY.md">Статус порта</a> ·
  <a href="docs/SETUP.md">Установка</a>
</p>

Юзербот для Telegram. Отправляй команды со своего аккаунта в любом чате. За меню и кнопки отвечает inline-бот.

## Запуск

Нужны Git, Rust 1.89+ и компилятор C. [Установка на Linux и Windows, Docker и systemd](docs/SETUP.md).

```sh
git clone https://github.com/qhozek/atarustia.git
cd atarustia
cargo run --release --locked
```

При первом запуске введи в терминале `api_id` и `api_hash` с [my.telegram.org](https://my.telegram.org/apps).
Войди по QR-коду или номеру телефона. После входа atarustia настроит бота через BotFather и создаст служебный форум для логов, файлов и резервных копий.

Открой «Избранное» и отправь `.help`. По умолчанию префикс команд — точка.

| Команда | Действие |
| --- | --- |
| `.ping` | Задержка и время работы |
| `.config` | Настройки модулей |
| `.security` | Права доступа |
| `.update` | Обновление (без inline-бота — сразу, без подтверждения) |

## Модули

Отправь файл в «Избранное» и ответь на него командой `.loadmod`. Для установки по ссылке укажи после `.dlm` один или несколько прямых HTTPS-адресов файлов `.py`.

- **JSON** — попробуй [hello.module.json](examples/hello.module.json), затем отправь `.hello Rust`.
- **Python** — для файлов `.py` и команды `.e` нужна [сборка с Python](docs/PYTHON.md). Пример — [PyEcho.py](examples/PyEcho.py).

Проверяй исходники перед установкой. Python-модули и их зависимости получают права процесса юзербота.

## Данные

Не публикуй `data/`. В папке хранятся сессии, ключ шифрования и токены ботов.
При переезде останови юзербота и перенеси папку целиком. В резервных копиях из Telegram нет сессий и ключа.

[Импорт сессий Ataraxia](docs/SESSION_MIGRATION.md) · [Восстановление из ZIP и JSON](docs/LEGACY_BACKUPS.md)

---

[Разработка модулей](docs/MODULES.md) · [Обновление](docs/UPDATER.md) · [AGPL-3.0-only](LICENSE) · [Авторы](NOTICE)
