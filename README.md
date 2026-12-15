<p align="center">
  <img src="assets/atarustia.png" width="720" alt="atarustia">
</p>

<h3 align="center"><a href="https://git.break.wtf/xenside/ataraxia">Ataraxia</a>, but in Rust.</h3>

<p align="center">
  <strong>English</strong> · <a href="README.ru.md">Русский</a>
</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#modules">Modules</a> ·
  <a href="docs/ORIGINAL_PARITY.md">Port status</a> ·
  <a href="docs/SETUP.md">Setup guide</a>
</p>

atarustia is a Telegram userbot. Send commands from your own account and use an inline bot for menus and buttons.

## Quick start

You'll need Linux, Git, Rust 1.89 or later, and a C compiler.

```sh
git clone https://github.com/qhozek/atarustia.git
cd atarustia
cargo run --release --locked
```

1. Get your `api_id` and `api_hash` from [my.telegram.org](https://my.telegram.org/apps) and enter them in the terminal.
2. Sign in with a QR code or your phone number. On first launch, atarustia sets up an inline bot through BotFather and creates a forum for logs, files, and backups.
3. Open **Saved Messages** and send `.help` to see your modules. The default prefix is `.`.

| Command | What it does |
| :--- | :--- |
| `.ping` | Check latency and uptime |
| `.config` | Configure modules |
| `.security` | Manage command permissions |
| `.update` | Update atarustia. Without an inline bot, the update starts immediately. |

## Modules

Send a module file to **Saved Messages**, reply to it with `.loadmod`, then try its command. For trusted Python modules, use `.dlm <raw.py URL>` with one or more direct HTTPS links.

| Example | Requires | Try it |
| :--- | :--- | :--- |
| [hello.module.json](examples/hello.module.json) | Default build | `.hello Rust` |
| [PyEcho.py](examples/PyEcho.py) | [Python support](docs/PYTHON.md) | `.pyecho Hello` |

> [!IMPORTANT]
> Only load code you trust. Python modules and their dependencies run with the same permissions as atarustia. The `.e` command also requires Python support.

## Moving to another machine

Stop atarustia and copy the entire `data/` directory. **Keep it private.** It contains your sessions, encryption key, and bot tokens. Telegram backups omit the sessions and key.

Migrating from Ataraxia? [Import a session](docs/SESSION_MIGRATION.md) or [restore a ZIP or JSON backup](docs/LEGACY_BACKUPS.md).

---

[Module SDK](docs/MODULES.md) · [Updates](docs/UPDATER.md) · [AGPL-3.0-only](LICENSE) · [Credits](NOTICE)
