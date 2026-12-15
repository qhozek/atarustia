//! Trusted source modules share the executor worker and the account's Telegram session.
use super::{MessageData, snapshot, submit};
use crate::{commands::Context, modules::Manifest, storage};
use anyhow::{Context as _, Result, bail, ensure};
use grammers_client::message::Message;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

pub const LIMIT: usize = 5 * 1024 * 1024;

pub(crate) type LibraryConfigs =
    std::sync::Arc<std::sync::Mutex<std::collections::BTreeMap<String, Manifest>>>;

#[derive(Clone, serde::Deserialize)]
pub(crate) struct Plugin {
    pub manifest: Manifest,
    #[serde(skip)]
    pub(crate) libraries: LibraryConfigs,
    #[serde(default)]
    has_loops: bool,
    #[serde(default)]
    pub(crate) inline_handlers: std::collections::BTreeMap<String, String>,
    pub(crate) class_name: String,
    #[serde(skip)]
    pub(crate) token: u64,
    #[serde(skip)]
    suspended: Option<String>,
    #[serde(skip)]
    events: u8,
}

pub(super) fn directory(ctx: &Context) -> PathBuf {
    ctx.root
        .join("loaded_modules")
        .join(ctx.owner.to_string())
        .join("python")
}

impl Plugin {
    fn path(&self, ctx: &Context) -> PathBuf {
        directory(ctx).join(format!(
            "{}.py",
            crate::modules::digest(self.class_name.as_bytes())
        ))
    }

    fn validate(&self, ctx: &Context) -> Result<()> {
        let m = &self.manifest;
        ensure!(
            !m.name.trim().is_empty()
                && m.name.len() <= 128
                && !m.name.chars().any(char::is_control),
            "invalid module name"
        );
        for command in &m.commands {
            command.permission.validate()?;
        }
        if let Some(help) = &m.help {
            help.validate()?;
        }
        let catalog = crate::help::catalog(ctx);
        let registry = ctx.modules.lock().unwrap();
        let same = registry
            .python
            .get(&m.name)
            .is_some_and(|p| p.class_name == self.class_name);
        ensure!(
            same || !registry
                .python
                .values()
                .any(|p| p.class_name == self.class_name),
            "unload the old module before renaming it"
        );
        ensure!(
            !registry.python.values().any(|p| {
                !(same && p.manifest.name == m.name)
                    && (p.class_name.to_lowercase() == m.name.to_lowercase()
                        || p.manifest.name.to_lowercase() == self.class_name.to_lowercase()
                        || p.class_name.to_lowercase() == self.class_name.to_lowercase()
                        || p.manifest.name.to_lowercase() == m.name.to_lowercase())
            }),
            "Python module or class name already in use"
        );
        for name in self.inline_handlers.keys() {
            ensure!(
                crate::modules::valid_name(name)
                    && !registry
                        .python
                        .values()
                        .any(|p| p.manifest.name != m.name && p.inline_handlers.contains_key(name))
                    && !registry.command(name).is_some_and(|(_, cmd)| cmd.inline),
                "invalid or conflicting inline handler {name}"
            );
        }
        for existing in catalog.modules {
            if same && existing.name == m.name {
                continue;
            }
            ensure!(
                !existing.name.eq_ignore_ascii_case(&m.name),
                "module name already in use"
            );
            for cmd in &m.commands {
                ensure!(
                    crate::modules::valid_name(&cmd.name)
                        && !matches!(
                            cmd.name.as_str(),
                            "cfg" | "fcfg" | "eval" | "loadmod" | "unloadmod"
                        )
                        && !crate::commands::is_builtin(&cmd.name)
                        && !existing.commands.iter().any(|c| c.name == cmd.name),
                    "invalid or conflicting command {}",
                    cmd.name
                );
            }
        }
        Ok(())
    }
}

pub(super) async fn call(
    ctx: &Context,
    action: &'static str,
    token: u64,
    source: &str,
    msg: Option<MessageData>,
) -> Result<String> {
    Ok(call_with_events(ctx, action, token, source, msg, None)
        .await?
        .0)
}

async fn call_with_events(
    ctx: &Context,
    action: &'static str,
    token: u64,
    source: &str,
    msg: Option<MessageData>,
    origin: Option<&Message>,
) -> Result<(String, u8, LibraryConfigs)> {
    let (output, events, libraries) = submit(ctx, action, token, source, msg, None, origin).await?;
    if matches!(action, "watch" | "edited" | "command" | "callback")
        && let Some(p) = ctx
            .modules
            .lock()
            .unwrap()
            .python
            .values_mut()
            .find(|p| p.token == token)
    {
        p.events = events;
    }
    if let Some(error) = output.error {
        bail!(
            "{}",
            ctx.logs.redact(crate::output::censor(error, &ctx.secrets))
        );
    }
    Ok((output.result.unwrap_or_default(), events, libraries))
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Origin {
    url: String,
    digest: String,
}

fn saved_origin(path: &std::path::Path, source: &str) -> Option<String> {
    let path = path.with_extension("origin.json");
    let bytes = storage::read_bounded(&path, 32768).ok()?;
    let origin: Origin = serde_json::from_slice(&bytes).ok()?;
    (origin.digest == crate::modules::digest(source.as_bytes())).then_some(origin.url)
}

fn forget_origin(path: &std::path::Path) {
    if let Err(err) = std::fs::remove_file(path.with_extension("origin.json"))
        && err.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(%err, "could not remove Python module origin");
    }
}

async fn install(ctx: &Context, source: &str, restore: Option<PathBuf>) -> Result<String> {
    let url = restore
        .as_deref()
        .and_then(|path| saved_origin(path, source));
    install_source(ctx, source, restore, url.as_deref()).await
}

async fn install_source(
    ctx: &Context,
    source: &str,
    restore: Option<PathBuf>,
    origin: Option<&str>,
) -> Result<String> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    ensure!(source.len() <= LIMIT, "source too large");
    let _guard = ctx.events.lock().await;
    let token = NEXT.fetch_add(1, Ordering::Relaxed);
    let data = if let Some(url) = origin {
        let payload = serde_json::to_string(&(url, source))?;
        call(ctx, "prepare_url", token, &payload, None).await?
    } else {
        call(ctx, "prepare", token, source, None).await?
    };
    let result = async {
        let mut plugin: Plugin = serde_json::from_str(&data)?;
        plugin.token = token;
        plugin.validate(ctx)?;
        let path = plugin.path(ctx);
        let action = if let Some(saved) = restore {
            ensure!(path == saved, "saved module class mismatch");
            "restore"
        } else {
            "install"
        };
        let (status, events, libraries) =
            call_with_events(ctx, action, token, "", None, None).await?;
        plugin.libraries = libraries;
        plugin.events = events;
        if !status.is_empty() {
            plugin.suspended = Some(
                ctx.logs
                    .redact(crate::output::error_message(&status, &ctx.secrets)),
            );
            plugin.events = 0;
            plugin.manifest.commands.clear();
            plugin.inline_handlers.clear();
            plugin.manifest.watchers.clear();
        }
        if action == "install" {
            storage::atomic_write(&path, source.as_bytes())?;
            if let Some(url) = origin {
                let info = Origin {
                    url: url.into(),
                    digest: crate::modules::digest(source.as_bytes()),
                };
                if let Err(err) = storage::atomic_write(
                    &path.with_extension("origin.json"),
                    &serde_json::to_vec(&info)?,
                ) {
                    forget_origin(&path);
                    tracing::warn!(%err, "could not save Python module origin");
                }
            } else {
                forget_origin(&path);
            }
        }
        let name = plugin.manifest.name.clone();
        let activate = plugin.has_loops && plugin.suspended.is_none();
        let old = ctx
            .modules
            .lock()
            .unwrap()
            .python
            .insert(name.clone(), plugin);
        if let Some(old) = old {
            ctx.forms.lock().unwrap().invalidate_module(&name);
            release(ctx, old.token).await;
        }
        if activate && let Err(error) = call(ctx, "activate_loops", token, "", None).await {
            ctx.modules.lock().unwrap().python.remove(&name);
            return Err(error);
        }
        Ok(name)
    }
    .await;
    if result.is_err() {
        let _ = call(ctx, "discard", token, "", None).await;
    }
    result
}

async fn release(ctx: &Context, token: u64) {
    if let Err(error) = call(ctx, "unload", token, "", None).await {
        tracing::warn!(%error, "Python unload failed");
    }
}

pub async fn startup(ctx: &Context) {
    if !directory(ctx).exists() {
        return;
    }
    let Ok(files) = std::fs::read_dir(directory(ctx)) else {
        tracing::warn!("Python module directory unavailable");
        return;
    };
    let mut paths: Vec<_> = files.flatten().map(|f| f.path()).collect();
    paths.sort();
    // The bot signs in concurrently with plugin restoration. Share a single grace
    // period across scoped modules and never wait for ordinary modules.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
    for path in paths {
        let is_saved = path
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()));
        if !is_saved || path.extension().is_none_or(|e| e != "py") || path.is_symlink() {
            continue;
        }
        let result = async {
            let bytes = storage::read_bounded(&path, LIMIT as u64)?;
            let source = std::str::from_utf8(&bytes)?;
            if source.lines().any(|line| {
                line.trim()
                    .strip_prefix('#')
                    .and_then(|s| s.trim().strip_prefix("scope:"))
                    .is_some_and(|s| s.trim() == "inline")
            }) {
                while tokio::time::Instant::now() < deadline && ctx.bot.read().await.is_none() {
                    tokio::select! {
                        _ = ctx.stop.cancelled() => bail!("module startup cancelled"),
                        _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => {}
                    }
                }
            }
            install(ctx, source, Some(path)).await
        }
        .await;
        if let Err(error) = result {
            tracing::warn!(%error, "Python module failed to start");
        }
    }
}

fn lookup(ctx: &Context, name: &str) -> Option<Plugin> {
    ctx.modules
        .lock()
        .unwrap()
        .python
        .values()
        .find(|p| {
            p.manifest.name.eq_ignore_ascii_case(name) || p.class_name.eq_ignore_ascii_case(name)
        })
        .cloned()
}

pub fn source(ctx: &Context, name: &str) -> Result<Option<Vec<u8>>> {
    lookup(ctx, name)
        .map(|p| storage::read_bounded(&p.path(ctx), LIMIT as u64))
        .transpose()
}

pub async fn send_source(ctx: &Context, message: &Message, name: &str) -> Result<bool> {
    let Some(p) = lookup(ctx, name) else {
        return Ok(false);
    };
    let bytes = source(ctx, name)?.context("module unloaded")?;
    let filename = format!("{}.py", p.class_name);
    let caption = crate::original::message(
        ctx.db.language().starts_with("en"),
        "loader",
        "file",
        &[],
        &[
            ("class_name", crate::output::escape(&p.manifest.name)),
            ("prefix", crate::output::escape(&ctx.db.prefix())),
            ("not_exact", String::new()),
        ],
    );
    let upload = ctx
        .client
        .upload_stream(&mut bytes.as_slice(), bytes.len(), filename)
        .await?;
    let premium = ctx
        .db
        .get("RustRuntime", "premium")
        .as_bool()
        .unwrap_or(false);
    let file =
        crate::emoji::input(&crate::original::emoji_html(&caption, premium)).document(upload);
    ctx.client
        .send_message(crate::telegram::peer(message).await?, file)
        .await?;
    Ok(true)
}

pub async fn remove(ctx: &Context, name: &str) -> Result<Option<String>> {
    let _guard = ctx.events.lock().await;
    let Some(p) = lookup(ctx, name) else {
        return Ok(None);
    };
    std::fs::remove_file(p.path(ctx))?;
    forget_origin(&p.path(ctx));
    ctx.modules.lock().unwrap().python.remove(&p.manifest.name);
    ctx.forms
        .lock()
        .unwrap()
        .invalidate_module(&p.manifest.name);
    release(ctx, p.token).await;
    Ok(Some(p.manifest.name))
}

pub async fn clear_locked(ctx: &Context, delete: bool) -> Result<()> {
    let plugins: Vec<_> = ctx
        .modules
        .lock()
        .unwrap()
        .python
        .values()
        .cloned()
        .collect();
    for p in plugins {
        if delete {
            std::fs::remove_file(p.path(ctx))?;
            forget_origin(&p.path(ctx));
        }
        ctx.modules.lock().unwrap().python.remove(&p.manifest.name);
        ctx.forms
            .lock()
            .unwrap()
            .invalidate_module(&p.manifest.name);
        release(ctx, p.token).await;
    }
    Ok(())
}

pub async fn command(
    ctx: &Context,
    m: &Message,
    module: &str,
    name: &str,
    revision: u64,
) -> Result<Option<String>> {
    let _guard = ctx.events.lock().await;
    let p = lookup(ctx, module).context("module unloaded")?;
    ensure!(
        p.token == revision,
        "module changed during permission check"
    );
    let (config, _, _) =
        call_with_events(ctx, "command", p.token, name, Some(snapshot(m)), Some(m)).await?;
    drop(_guard);
    if !config.is_empty() {
        ensure!(
            m.outgoing()
                && m.sender_id()
                    .is_some_and(|id| id.bare_id_unchecked() == ctx.owner),
            "module configuration requires the account owner"
        );
        ctx.open_settings(m, "config", &config).await?;
    }
    Ok(None)
}

pub async fn watch(ctx: &Context, m: &Message, edited: bool) {
    if ctx.modules.lock().unwrap().python.is_empty() {
        return;
    }
    let (action, mask) = if edited { ("edited", 2) } else { ("watch", 1) };
    let _guard = ctx.events.lock().await;
    let chat = m.peer_id().bot_api_dialog_id_unchecked();
    let watchers: Vec<_> = ctx
        .modules
        .lock()
        .unwrap()
        .python
        .values()
        .filter(|p| {
            ((!edited && !p.manifest.watchers.is_empty()) || p.events & mask != 0)
                && crate::preferences::watcher_policy(&ctx.db, &p.manifest.name)
                    .accepts(chat, m.outgoing())
        })
        .map(|p| p.token)
        .collect();
    for token in watchers {
        if let Err(error) = call(ctx, action, token, "", Some(snapshot(m))).await {
            tracing::warn!(%error, "Python watcher failed");
        }
    }
}

fn command_emoji(ctx: &Context) -> String {
    let saved = crate::screens::saved_config(ctx, "Loader");
    let emoji = saved["command_emoji"]
        .as_str()
        .unwrap_or(crate::screens::COMMAND_EMOJI);
    crate::original::emoji_html(
        emoji,
        ctx.db
            .get("RustRuntime", "premium")
            .as_bool()
            .unwrap_or(false),
    )
}

fn loaded_card(
    ctx: &Context,
    mut card: crate::forms::Screen,
    origin: Option<&str>,
) -> crate::forms::Screen {
    use rand::seq::SliceRandom;
    let faces = ["ヽ(๑◠ܫ◠๑)ﾉ", "(◕ᴥ◕ʋ)", "(✿◠‿◠)", "(▰˘◡˘▰)"];
    let face = faces.choose(&mut rand::thread_rng()).unwrap();
    let top = ctx.original("loader", "loaded", &[face.to_string()]);
    if let Some(url) = origin.filter(|url| crate::commands::python_link(url))
        && crate::screens::saved_config(ctx, "Loader")["share_link"] == true
    {
        let link = ctx.original("loader", "modlink", &[crate::output::escape(url)]);
        card.text.push_str(&format!("\n\n{link}"));
        if let Some(last) = card.pages.last_mut() {
            if last.encode_utf16().count() + link.encode_utf16().count() + 2
                <= crate::output::MESSAGE_LIMIT
            {
                last.push_str(&format!("\n\n{link}"));
            } else {
                card.pages.push(link.clone());
            }
        }
        if let Some(body) = &mut card.rich_html {
            body.push_str(&format!("<br><br>{link}"));
        }
    }
    card.text = format!("{top}\n\n{}", card.text);
    if let Some(page) = card.pages.first_mut() {
        let combined = format!("{top}\n\n{page}");
        if combined.encode_utf16().count() > crate::output::MESSAGE_LIMIT {
            card.pages.insert(0, top.clone());
        } else {
            *page = combined;
        }
    }
    if let Some(body) = &mut card.rich_html {
        *body = format!("{top}<br><br>{body}");
    }
    card
}

#[derive(serde::Deserialize)]
struct DependencyPlan {
    executable: PathBuf,
    missing: Vec<String>,
    pins: Vec<String>,
}

impl DependencyPlan {
    fn pip(&self, constraints: &std::path::Path) -> tokio::process::Command {
        let mut cmd = tokio::process::Command::new(&self.executable);
        cmd.args([
            "-I",
            "-m",
            "pip",
            "--isolated",
            "--require-virtualenv",
            "--no-input",
            "--disable-pip-version-check",
            "install",
            "--no-user",
            "--only-binary=:all:",
            "--retries",
            "1",
            "--timeout",
            "15",
            "--constraint",
        ])
        .arg(constraints)
        .args(&self.missing)
        .env("PIP_CONFIG_FILE", "/dev/null")
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
        cmd
    }
}

async fn install_requirements(
    ctx: &Context,
    message: Option<&Message>,
    source: &str,
) -> Result<()> {
    // All accounts share the same interpreter. Recheck after the previous install finishes.
    static PIP: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = tokio::select! {
        _ = ctx.stop.cancelled() => bail!("module installation cancelled"),
        guard = PIP.lock() => guard,
    };
    let plan: DependencyPlan =
        serde_json::from_str(&call(ctx, "requirements", 0, source, None).await?)?;
    if plan.missing.is_empty() {
        return Ok(());
    }
    if let Some(message) = message {
        let emoji = command_emoji(ctx);
        let packages = plan
            .missing
            .iter()
            .map(|name| format!("{emoji} <code>{}</code>", crate::output::escape(name)))
            .collect::<Vec<_>>()
            .join("\n");
        ctx.answer_html(
            message,
            &ctx.original("loader", "requirements_installing", &[packages]),
        )
        .await?;
    }
    let temp = tempfile::tempdir()?;
    let constraints = temp.path().join("constraints.txt");
    std::fs::write(&constraints, plan.pins.join("\n"))?;
    let mut command = plan.pip(&constraints);
    let status = tokio::select! {
        _ = ctx.stop.cancelled() => bail!("module installation cancelled"),
        result = tokio::time::timeout(std::time::Duration::from_secs(120), command.status()) =>
            result.context("pip timed out")??,
    };
    ensure!(
        status.success(),
        "pip failed for {}. Check wheel availability and version conflicts in ATARUSTIA_PYTHON",
        plan.missing.join(", ")
    );
    Ok(())
}

fn check_source(bytes: &[u8]) -> Result<&str, &'static str> {
    let source = std::str::from_utf8(bytes).map_err(|_| "bad_unicode")?;
    let start = source.trim_start_matches('\u{feff}').trim_start();
    if ["<!doctype", "<html"].iter().any(|tag| {
        start
            .get(..tag.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(tag))
    }) {
        return Err("not_source");
    }
    Ok(source)
}

async fn fetch(ctx: &Context, url: &str) -> Result<Vec<u8>, String> {
    if !crate::commands::python_link(url) {
        return Err(ctx.original("loader", "no_link", &[]));
    }
    let bytes = crate::modules::fetch_source(url, LIMIT)
        .await
        .map_err(|err| {
            if let Some(status) = err
                .downcast_ref::<reqwest::Error>()
                .and_then(|e| e.status())
            {
                if status.as_u16() == 404 {
                    return ctx.original("loader", "no_module", &[]);
                }
                return ctx.original("loader", "http_error", &[status.as_u16().to_string()]);
            }
            if err.to_string() == "module too large" {
                return ctx.original("loader", "source_too_big", &[]);
            }
            let reason = match err.downcast::<reqwest::Error>() {
                Ok(e) => e.without_url().to_string(),
                Err(e) => e.to_string(),
            };
            ctx.original(
                "loader",
                "download_failed",
                &[crate::output::escape(&reason)],
            )
        })?;
    check_source(&bytes).map_err(|key| ctx.original("loader", key, &[]))?;
    Ok(bytes)
}

fn summary(ctx: &Context, total: usize, failed: &[&str]) -> String {
    let mut report = ctx.original(
        "loader",
        "modules_installed",
        &[(total - failed.len()).to_string(), total.to_string()],
    );
    if !failed.is_empty() {
        let mut lines = String::new();
        let emoji = command_emoji(ctx);
        for url in failed {
            let line = format!("{emoji} <code>{}</code>", crate::output::escape(url));
            if lines.encode_utf16().count() + line.encode_utf16().count()
                > crate::output::MESSAGE_LIMIT.saturating_sub(300)
            {
                lines.push('…');
                break;
            }
            lines.push_str(&line);
            lines.push('\n');
        }
        report.push_str("\n\n");
        report.push_str(&ctx.original(
            "loader",
            "modules_not_installed",
            &[lines.trim_end().into()],
        ));
    }
    report
}

pub async fn download(ctx: &Context, message: &Message, urls: &[&str]) -> Result<()> {
    if let [url] = urls {
        ctx.answer_html(
            message,
            &ctx.original("loader", "installing", &[crate::output::escape(url)]),
        )
        .await?;
        return match fetch(ctx, url).await {
            Ok(bytes) => load(ctx, message, &bytes, Some(url)).await,
            Err(report) => ctx.answer_html(message, &report).await,
        };
    }
    ctx.answer_html(
        message,
        &ctx.original("loader", "installing_many", &[urls.len().to_string()]),
    )
    .await?;
    let report = install_many(ctx, urls, fetch).await?;
    ctx.answer_html(message, &report).await
}

async fn install_many(
    ctx: &Context,
    urls: &[&str],
    fetch_one: impl AsyncFn(&Context, &str) -> Result<Vec<u8>, String>,
) -> Result<String> {
    let mut failed = Vec::new();
    for &url in urls {
        ensure!(!ctx.stop.is_cancelled(), "module installation cancelled");
        let ok = match fetch_one(ctx, url).await {
            Ok(bytes) => activate(ctx, None, std::str::from_utf8(&bytes)?, Some(url))
                .await
                .is_ok_and(|name| lookup(ctx, &name).is_some_and(|p| p.suspended.is_none())),
            Err(_) => false,
        };
        if !ok {
            failed.push(url);
        }
    }
    Ok(summary(ctx, urls.len(), &failed))
}

async fn activate(
    ctx: &Context,
    message: Option<&Message>,
    source: &str,
    origin: Option<&str>,
) -> Result<String> {
    if source.contains("requires:") {
        install_requirements(ctx, message, source).await?;
    }
    install_source(ctx, source, None, origin).await
}

pub async fn load(
    ctx: &Context,
    message: &Message,
    source: &[u8],
    origin: Option<&str>,
) -> Result<()> {
    let Ok(source) = std::str::from_utf8(source) else {
        return ctx
            .answer_html(message, &ctx.original("loader", "bad_unicode", &[]))
            .await;
    };
    let result = activate(ctx, Some(message), source, origin).await;
    let name = match result {
        Err(err) if err.to_string().starts_with("SelfUnload: ") => {
            let error = err.to_string();
            let reason = crate::output::error_message(
                error.trim_start_matches("SelfUnload: "),
                &ctx.secrets,
            );
            let text = format!(
                "<tg-emoji emoji-id=5454225457916420314>😖</tg-emoji> <b>{}</b>",
                crate::output::escape(&reason)
            );
            return ctx.answer_html(message, &text).await;
        }
        Err(err) if err.to_string() == "LoadError: ffmpeg_required" => {
            return ctx
                .answer_html(message, &ctx.original("loader", "ffmpeg_required", &[]))
                .await;
        }
        Err(err) => {
            let reason = ctx
                .logs
                .redact(crate::output::error_message(&err.to_string(), &ctx.secrets));
            let text = ctx.original("loader", "load_failed", &[crate::output::escape(&reason)]);
            return ctx.answer_html(message, &text).await;
        }
        Ok(name) => name,
    };
    if let Some(reason) = lookup(ctx, &name).and_then(|p| p.suspended) {
        let text = format!(
            "🥶 <b>Module suspended itself\nReason: {}</b>",
            crate::output::escape(&reason)
        );
        return ctx.answer_html(message, &text).await;
    }
    let state = crate::help::State {
        module: Some(name.clone()),
        ..Default::default()
    };
    let card = crate::help::build(ctx, ctx.owner, Some(message), &state).await?;
    if crate::help::deliver(ctx, message, loaded_card(ctx, card, origin))
        .await
        .is_err()
    {
        // A form can fail even though activation and persistence already succeeded.
        ctx.answer_html(
            message,
            &ctx.original("loader", "loaded", &[crate::output::escape(&name)]),
        )
        .await?;
    }
    Ok(())
}

#[cfg(test)]
pub(super) async fn test_lifecycle(ctx: &Context, msg: MessageData) {
    test_loops(ctx, msg.clone()).await.unwrap();
    let source = r#"# meta developer: @test
# requires: meval==2.5
__version__ = (1, 2, 3)
from .. import loader, utils
from ataraxiatl.tl.types import Message

@loader.tds
class SampleMod(loader.Module):
    """Sample plugin"""
    strings = {"name": "Sample", "ok": "done"}

    def __init__(self):
        self.config = loader.ModuleConfig(
            loader.ConfigValue("limit", 3, "Count", validator=loader.validators.Integer(minimum=1),
                               on_change=self.changed, folder="General"),
            loader.ConfigValue("code", "Ab", validator=loader.validators.RegExp("^[A-Z]")),
            loader.ConfigValue("badge", "👩🏽‍💻", validator=loader.validators.Emoji(length=1)),
            loader.ConfigValue("entity", "t.me/hello", validator=loader.validators.EntityLike()),
            loader.ConfigValue("media", ["https://example.org/a"], validator=loader.validators.RandomLink()),
            loader.ConfigValue("pin", 12, validator=loader.validators.Integer(digits=2)),
            loader.ConfigValue("pairs", ["a","b"], validator=loader.validators.Series(fixed_len=2)))

    async def changed(self):
        self.set("changed", self.config["limit"])

    async def client_ready(self, client, db):
        assert self.client is client and self.db is db
        assert self.config["entity"] == "@hello"
        validator = loader.validators.Integer(digits=2)
        assert validator.internal_id == "Integer" and validator.doc["ru"]
        assert validator.validate("33") == 33
        try:
            validator.validate("1")
        except loader.validators.ValidationError:
            pass
        else:
            raise AssertionError("digit limit ignored")
        assert str(self.config["media"]) == "https://example.org/a"
        self.set("origin", self.__origin__)
        self.saved_client, self.saved_db = client, db
        self.set("ready", self.get("ready", 0) + 1)

    @loader.inline_handler()
    async def greet(self, query):
        return {"title": "Greet", "message": query.args,
                "reply_markup": {"text":"Open","callback":self.open_panel}}

    async def open_panel(self, call):
        s = self.inline.screen()
        s.add("Panel", s.row(s.tap("Click", self.open_panel)))
        s.keyboard([s.input("Value", self.enter_value, "Enter value")])
        await self.inline.show(call, s)

    async def enter_value(self, call, value):
        await call.edit("Got " + value)

    @loader.command(alias="sam")
    async def sample(self, message: Message):
        """Show the limit"""
        assert isinstance(message, Message)
        assert self.saved_client is message.client
        assert self.saved_db is self.db and self.saved_db.get("SampleMod", "ready") == 1
        assert utils.get_args('!sample "two words"') == ["two words"]
        assert self.get("changed") == 9
        self.set("result", [message.id, self.config["limit"], self.strings("ok")])
        self.config["limit"] = "11"

    @loader.watcher("out")
    async def observe(self, message):
        self.set("watch", message.id)

    async def on_unload(self):
        self.set("closed", True)
"#;
    let read = |key| ctx.db.get("SampleMod", key);
    let plan: DependencyPlan = serde_json::from_str(
        &call(
            ctx,
            "requirements",
            0,
            "# requires: atarustia-fixture==1.0\nraise AssertionError()",
            None,
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(plan.missing, ["atarustia-fixture==1.0"]);
    assert!(plan.pins.iter().any(|p| p == "meval==2.5"));
    ctx.db
        .set("Sample", "__config__", serde_json::json!({"limit": 4}))
        .unwrap();
    let url = "https://example.org/sample.py";
    let report = summary(ctx, 3, &["<bad>", "other"]);
    assert!(report.contains("&lt;bad&gt;") && report.contains("<code>other</code>"));
    assert!(fetch(ctx, "http://example.org/foo.py").await.is_err());
    assert!(
        fetch(ctx, "https://user:password@example.org/foo.py")
            .await
            .is_err()
    );
    assert!(fetch(ctx, "https://example.org/foo.json").await.is_err());
    assert!(crate::commands::python_link(
        "https://example.org/test.PY?raw=true"
    ));
    assert!(!crate::commands::python_link(
        "https://example.org/test.json?q=.py"
    ));
    assert_eq!(check_source(b"  <!DOCTYPE html>"), Err("not_source"));
    assert_eq!(check_source(b"<HTML>"), Err("not_source"));
    assert_eq!(check_source(&[255]), Err("bad_unicode"));
    let missing = "https://example.org/missing.py";
    let broken = "https://example.org/broken.py";
    let report = install_many(ctx, &[missing, url, broken], async |_, link| {
        if link == missing {
            Err("not found".into())
        } else if link == broken {
            Ok(b"invalid syntax!".to_vec())
        } else {
            Ok(source.as_bytes().to_vec())
        }
    })
    .await
    .unwrap();
    assert_eq!(report, summary(ctx, 3, &[missing, broken]));
    assert_eq!(read("origin"), url);
    let path = lookup(ctx, "Sample").unwrap().path(ctx);
    assert_eq!(saved_origin(&path, "changed"), None);
    assert_eq!(
        crate::screens::config_data(ctx, "Sample").unwrap().0["limit"],
        4
    );
    assert_eq!(read("ready"), 1);
    assert!(
        crate::help::catalog(ctx)
            .modules
            .iter()
            .any(|m| m.name == "Sample" && m.configurable)
    );
    assert!(crate::screens::set_config(ctx, "Sample", "limit", 0.into()).is_err());
    crate::screens::set_config(ctx, "Sample", "limit", 9.into()).unwrap();
    assert!(ctx.modules.lock().unwrap().has_command("sam"));
    let token = lookup(ctx, "Sample").unwrap().token;
    super::inline::test_inline(ctx, token).await.unwrap();
    let sample = crate::config_ui::modules(ctx)
        .unwrap()
        .into_iter()
        .find(|m| m.name == "Sample")
        .unwrap();
    assert_eq!(sample.folders["limit"], "General");
    assert!(crate::screens::set_config(ctx, "Sample", "code", "abc".into()).is_err());
    assert!(crate::screens::set_config(ctx, "Sample", "pin", 1.into()).is_err());
    assert!(
        crate::screens::set_config(ctx, "Sample", "pairs", serde_json::json!(["one"])).is_err()
    );
    test_registry(ctx, msg.clone()).await;

    call(ctx, "command", token, "sample", Some(msg.clone()))
        .await
        .unwrap();
    assert_eq!(read("result"), serde_json::json!([7, 9, "done"]));
    call(ctx, "watch", token, "", Some(msg)).await.unwrap();
    assert_eq!(read("watch"), 7);
    assert_eq!(read("changed"), 11);
    assert_eq!(ctx.db.get("SampleMod", "__config__")["limit"], 11);
    assert_eq!(
        crate::screens::config_data(ctx, "Sample").unwrap().0["limit"],
        11
    );
    let state = crate::help::State {
        module: Some("Sample".into()),
        ..Default::default()
    };
    let card = loaded_card(
        ctx,
        crate::help::build(ctx, ctx.owner, None, &state)
            .await
            .unwrap(),
        None,
    );
    assert!(
        card.text.contains("@test") && card.text.contains("sample"),
        "{}",
        card.text
    );
    assert!(card.rich_html.unwrap().contains("v1.2.3"));
    let origin = "https://example.org/sample.py";
    let card = loaded_card(ctx, Default::default(), Some(origin));
    assert!(!card.text.contains(origin));
    crate::screens::set_config(ctx, "Loader", "share_link", true.into()).unwrap();
    assert!(
        loaded_card(ctx, Default::default(), Some(origin))
            .text
            .contains(origin)
    );
    assert!(
        install(ctx, "# requires: meval>9999\nraise Exception()", None)
            .await
            .unwrap_err()
            .to_string()
            .contains("dependency conflict")
    );
    for broken in [
        source.replace("def sample(", "def help("),
        source.replace(
            "assert self.client is client",
            "raise RuntimeError('failed') #",
        ),
        "not valid source".to_string(),
    ] {
        assert!(install(ctx, &broken, None).await.is_err());
        assert_eq!(lookup(ctx, "Sample").unwrap().token, token);
    }
    assert_eq!(
        self::source(ctx, "SampleMod").unwrap().unwrap(),
        source.as_bytes()
    );
    clear_locked(ctx, false).await.unwrap();
    assert_eq!(read("closed"), true);
    startup(ctx).await;
    assert_eq!(read("ready"), 2);
    assert_eq!(read("origin"), url);
    assert_eq!(
        ctx.modules
            .lock()
            .unwrap()
            .python_module("sample")
            .map(|entry| entry.0)
            .as_deref(),
        Some("Sample")
    );
    let report = crate::module_lifecycle::unload_command(ctx, "sample, Loader\n<unknown>")
        .await
        .unwrap();
    assert!(
        report.contains("sample")
            && report.contains("Loader")
            && report.contains("&lt;unknown&gt;")
            && !report.contains("{unloaded"),
        "{report}"
    );
    startup(ctx).await;
    assert!(lookup(ctx, "Sample").is_none());
    assert!(!path.with_extension("origin.json").exists());
}

#[cfg(test)]
#[tokio::test]
async fn python_dependency_install_uses_an_isolated_venv_offline() -> Result<()> {
    use std::io::Write;
    use tokio::process::Command;
    let Some(interpreter) = std::env::var_os("ATARUSTIA_PYTHON") else {
        return Ok(());
    };
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let env = root.join("venv");
    let status = Command::new(interpreter)
        .args(["-I", "-m", "venv"])
        .arg(&env)
        .status()
        .await?;
    ensure!(status.success(), "temporary test venv failed");
    let executable = env.join("bin/python");
    let file = std::fs::File::create(root.join("atarustia_fixture-1.0-py3-none-any.whl"))?;
    let mut archive = zip::ZipWriter::new(file);
    for (name, data) in [
        ("atarustia_fixture.py", "value = 42\n"),
        (
            "atarustia_fixture-1.0.dist-info/WHEEL",
            "Wheel-Version: 1.0\nRoot-Is-Purelib: true\nTag: py3-none-any\n",
        ),
        (
            "atarustia_fixture-1.0.dist-info/METADATA",
            "Metadata-Version: 2.1\nName: atarustia-fixture\nVersion: 1.0\n",
        ),
        (
            "atarustia_fixture-1.0.dist-info/RECORD",
            "atarustia_fixture.py,,\n",
        ),
    ] {
        archive.start_file(name, zip::write::SimpleFileOptions::default())?;
        archive.write_all(data.as_bytes())?;
    }
    drop(archive.finish()?);
    let plan = DependencyPlan {
        executable,
        missing: vec!["atarustia-fixture==1.0".into()],
        pins: Vec::new(),
    };
    let constraints = root.join("constraints.txt");
    std::fs::write(&constraints, "")?;
    let status = plan
        .pip(&constraints)
        .args(["--no-index", "--find-links"])
        .arg(root)
        .stderr(std::process::Stdio::inherit())
        .status()
        .await?;
    ensure!(status.success(), "offline fixture install failed");
    let status = Command::new(plan.executable)
        .args([
            "-I",
            "-c",
            "import atarustia_fixture as f; assert f.value == 42",
        ])
        .status()
        .await?;
    ensure!(status.success(), "fixture import failed");
    Ok(())
}

#[cfg(test)]
async fn test_registry(ctx: &Context, msg: MessageData) {
    let source = r#"from .. import loader
class SecondMod(loader.Module):
    strings = {"name":"Second"}
    async def client_ready(self):
        from ataraxiatl import events
        self.client.add_event_handler(self.observe_edit, events.MessageEdited(outgoing=True))
        first = self.lookup("samplemod")
        assert first is self.lookup("Sample")
        assert first in self.allmodules.modules and self.client.loader is self.allmodules
        assert first.get("ready") == 1
        assert self.allmodules.dispatch("sam")[1] == first.commands["sample"]
        assert self.lookup("missing") is False
        lib = await self.import_lib("https://example.invalid/lib.py")
        self.lib = lib
        assert self.lookup("DoubleLib") is lib and lib.double(3) == 6
        assert lib.config["factor"] == 2
        if not self.get("tried"):
            self.set("tried", True)
            raise loader.SelfSuspend("retry later")
        self.client._bridge.mark_invoked(23, 111)
    async def observe_edit(self, event):
        self.set("edited", event.id)
        self.client.remove_event_handler(self.observe_edit)

    @loader.pm
    @loader.group_admin
    async def secondcmd(self, msg):
        self.set("ran", self.lib.double(3))
        self.lib.config["factor"] = 5
"#;
    let digest = crate::modules::digest(b"https://example.invalid/lib.py");
    let path = directory(ctx)
        .join("libraries")
        .join(format!("{digest}.py"));
    let library = r#"from .. import loader
class DoubleLib(loader.Library):
    version = (1,)
    async def on_lib_update(self, new):
        self._lib_set("updated", new.version[0])
    async def init(self):
        self._lib_set("starts", self._lib_get("starts", 0) + 1)
        self.config = loader.LibraryConfig(
            loader.ConfigValue("factor", 2, "Multiplier", folder="Math",
                validator=loader.validators.Integer(minimum=1), on_change=self.changed))
    async def changed(self):
        self._lib_set("changed", self.config["factor"])
    def double(self, x):
        return self.config["factor"] * x
"#;
    storage::atomic_write(&path, library.as_bytes()).unwrap();
    let rejected = source.replace("SelfSuspend", "SelfUnload");
    assert!(
        install(ctx, &rejected, None)
            .await
            .unwrap_err()
            .to_string()
            .contains("SelfUnload")
    );
    assert!(lookup(ctx, "Second").is_none());
    ctx.db.set("SecondMod", "tried", false).unwrap();
    install(ctx, source, None).await.unwrap();
    let suspended = lookup(ctx, "Second").unwrap();
    assert_eq!(suspended.suspended.as_deref(), Some("retry later"));
    assert_eq!(suspended.events, 0);
    assert!(!ctx.modules.lock().unwrap().has_command("second"));
    let saved = suspended.path(ctx);
    install(ctx, source, Some(saved)).await.unwrap();
    assert!(ctx.modules.lock().unwrap().has_command("second"));
    assert!(!ctx.seen.lock().unwrap().insert(23, 111));
    let (_, permission, token) = ctx.modules.lock().unwrap().python_module("second").unwrap();
    assert_eq!(permission.bits(), 1 | (1 << 10) | (1 << 12));
    assert!(crate::security::allowed(
        &ctx.db,
        ctx.owner,
        Some(2),
        2,
        "second",
        permission
    ));
    assert!(!crate::security::allowed(
        &ctx.db,
        ctx.owner,
        Some(2),
        -9,
        "second",
        permission
    ));
    assert_eq!(lookup(ctx, "Second").unwrap().events, 2);
    call(ctx, "edited", token, "", Some(msg.clone()))
        .await
        .unwrap();
    assert_eq!(ctx.db.get("SecondMod", "edited"), 7);
    let list = crate::config_ui::modules(ctx).unwrap();
    let lib = list.iter().find(|m| m.name == "DoubleLib").unwrap();
    assert_eq!(lib.kind, "library");
    assert_eq!(lib.docs["factor"], "Multiplier");
    assert_eq!(lib.folders["factor"], "Math");
    assert_eq!(lib.defaults["factor"], 2);
    assert!(crate::screens::set_config(ctx, "DoubleLib", "factor", 0.into()).is_err());
    crate::config_ui::fast_config(ctx, "DoubleLib factor 4", None).unwrap();
    assert_eq!(ctx.db.get("DoubleLib", "__config__")["factor"], 4);
    assert_eq!(lookup(ctx, "Second").unwrap().events, 0);
    call(ctx, "command", token, "second", Some(msg.clone()))
        .await
        .unwrap();
    assert_eq!(ctx.db.get("SecondMod", "ran"), 12);
    assert_eq!(ctx.db.get("DoubleLib", "changed"), 5);
    assert_eq!(ctx.db.get("DoubleLib", "__config__")["factor"], 5);
    let consumer = r#"from .. import loader
class ConsumerMod(loader.Module):
    strings = {"name":"Consumer"}
    async def client_ready(self):
        self.lib = await self.import_lib("https://example.invalid/lib.py")
        assert self.lib.config["factor"] == 5
    async def productcmd(self, msg):
        self.set("answer", self.lib.double(3))
"#;
    let starts = ctx.db.get("DoubleLib", "starts");
    install(ctx, consumer, None).await.unwrap();
    assert_eq!(ctx.db.get("DoubleLib", "starts"), starts);
    assert_eq!(
        crate::config_ui::modules(ctx)
            .unwrap()
            .iter()
            .filter(|m| m.name == "DoubleLib")
            .count(),
        1
    );
    assert!(
        crate::screens::config(ctx, "")
            .unwrap()
            .text
            .contains("DoubleLib")
    );
    assert!(
        crate::screens::config(ctx, "DoubleLib factor")
            .unwrap()
            .text
            .contains("Multiplier")
    );
    // A newer revision updates existing users even after its importer unloads.
    let v2 = library
        .replace("version = (1,)", "version = (2,)")
        .replace("Multiplier", "New multiplier")
        .replace("return self.config", "return 1 + self.config");
    let digest = crate::modules::digest(b"https://example.invalid/v2.py");
    storage::atomic_write(&path.with_file_name(format!("{digest}.py")), v2.as_bytes()).unwrap();
    let upgrade = consumer
        .replace("Consumer", "Upgrade")
        .replace("lib.py", "v2.py")
        .replace("productcmd", "upgradeproductcmd");
    install(ctx, &upgrade, None).await.unwrap();
    assert_eq!(ctx.db.get("DoubleLib", "updated"), 2);
    remove(ctx, "Upgrade").await.unwrap();
    assert!(
        crate::screens::config(ctx, "DoubleLib factor")
            .unwrap()
            .text
            .contains("New multiplier")
    );
    let consumer_token = lookup(ctx, "Consumer").unwrap().token;
    call(ctx, "command", consumer_token, "product", Some(msg))
        .await
        .unwrap();
    assert_eq!(ctx.db.get("ConsumerMod", "answer"), 16);
    remove(ctx, "Second").await.unwrap();
    assert_eq!(
        crate::screens::config_data(ctx, "DoubleLib").unwrap().0["factor"],
        5
    );
    remove(ctx, "Consumer").await.unwrap();
    assert!(crate::screens::config_data(ctx, "DoubleLib").is_err());
    install(ctx, consumer, None).await.unwrap();
    assert_ne!(ctx.db.get("DoubleLib", "starts"), starts);
    assert_eq!(
        crate::screens::config_data(ctx, "DoubleLib").unwrap().0["factor"],
        5
    );
    crate::screens::apply_config(ctx, "DoubleLib", "factor", None, true).unwrap();
    assert_eq!(ctx.db.get("DoubleLib", "__config__")["factor"], 2);
    remove(ctx, "Consumer").await.unwrap();
    assert!(crate::screens::config_data(ctx, "DoubleLib").is_err());
}

#[cfg(test)]
async fn test_loops(ctx: &Context, msg: MessageData) -> Result<()> {
    let source = r#"from .. import loader
import asyncio
class PeriodicMod(loader.Module):
    strings = {"name":"Periodic"}

    async def client_ready(self):
        self.launch.start(12, label="started")

    @loader.loop(interval=0.01)
    async def launch(self, n, *, label):
        await asyncio.sleep(.01)
        self.set(label, n)
        raise loader.StopLoop

    @loader.loop(interval=.01,autostart=True,stop_clause="enabled")
    async def repeat(self):
        self.set("ticks", self.get("ticks",0)+1)

    @loader.loop(interval=1)
    async def slow(self):
        try:
            self.set("inside", True)
            await asyncio.sleep(60)
        finally:
            self.set("finished", True)

    @loader.command()
    async def cyclecheck(self, message):
        assert self.repeat.status
        self.slow.start()
        self.slow.start()
        await asyncio.sleep(.03)
        assert self.get("inside") and self.get("started")==12
        self.set("enabled",False)

    async def on_unload(self):
        assert not self.slow.status and not self.repeat.status
        self.set("unloaded",self.get("unloaded",0)+1)
"#;
    let read = |key| ctx.db.get("PeriodicMod", key);
    let wait = |key: &'static str, minimum: u64| async move {
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while read(key).as_u64().unwrap_or_default() < minimum {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
    };
    install(ctx, source, None).await?;
    wait("ticks", 2).await?;
    wait("started", 12).await?;
    let token = lookup(ctx, "Periodic").unwrap().token;
    call(ctx, "command", token, "cyclecheck", Some(msg)).await?;
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let ticks = read("ticks");
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(ticks, read("ticks"));
    assert!(
        install(
            ctx,
            &source.replace("self.launch.start", "raise RuntimeError('failed') #"),
            None
        )
        .await
        .is_err()
    );
    assert_eq!(lookup(ctx, "Periodic").unwrap().token, token);
    install(ctx, source, None).await?;
    assert_eq!(read("finished"), true);
    assert_eq!(read("unloaded"), 1);
    wait("ticks", ticks.as_u64().unwrap() + 2).await?;
    clear_locked(ctx, false).await?;
    let before = read("ticks").as_u64().unwrap();
    startup(ctx).await;
    wait("ticks", before + 2).await?;
    remove(ctx, "Periodic").await?;
    assert_eq!(read("unloaded"), 3);
    let after = read("ticks");
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(after, read("ticks"));
    Ok(())
}
