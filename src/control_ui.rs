//! Owner forms. Only opaque, short-lived callback tokens leave the process.
use crate::{
    commands::Context,
    database::Database,
    forms::{Action, Key, Screen},
    original,
    output::escape,
    security::{self, Permission},
};
use anyhow::{Context as _, Result, ensure};
use grammers_client::message::Message;
use serde_json::json;

const SEC: &str = "atarustia.security";
const LANG: &str = "atarustia.translations";
const LABELS: &str = "ataraxia_security";

#[derive(Clone, Debug)]
pub enum Control {
    Access {
        inline: bool,
        name: String,
        bit: u32,
        on: bool,
    },
    Grant(String, Vec<String>),
    Queries(bool),
    Language(bool),
    Logs(Option<i32>, bool),
    ClearDb,
    ClearModules,
    ClearModule(String),
    AddOwner(i64, String),
    NoNick(i64, String),
}
pub(crate) fn key(text: impl Into<String>, action: Action) -> Key {
    Key {
        text: text.into(),
        action: Some(action),
        url: None,
    }
}
pub(crate) fn button(text: impl Into<String>, action: Control) -> Key {
    key(text, Action::Control(action))
}
pub(crate) fn screen(text: String, buttons: Vec<Vec<Key>>) -> Screen {
    Screen {
        text,
        buttons,
        ttl_seconds: 300,
        html: true,
        link_preview: false,
        close_button: false,
        ..Default::default()
    }
}
pub(crate) fn done(text: String) -> Screen {
    screen(text, vec![])
}
fn strings(db: &Database, module: &str, k: &str, args: &[String]) -> String {
    original::message(db.language().starts_with("en"), module, k, args, &[])
}

const PERMS: [(&str, Permission); 11] = [
    ("group_owner", Permission::GroupOwner),
    ("group_admin_add_admins", Permission::GroupAdminAddAdmins),
    ("group_admin_change_info", Permission::GroupAdminChangeInfo),
    ("group_admin_ban_users", Permission::GroupAdminBanUsers),
    (
        "group_admin_delete_messages",
        Permission::GroupAdminDeleteMessages,
    ),
    (
        "group_admin_pin_messages",
        Permission::GroupAdminPinMessages,
    ),
    (
        "group_admin_invite_users",
        Permission::GroupAdminInviteUsers,
    ),
    ("group_admin", Permission::GroupAdmin),
    ("group_member", Permission::GroupMember),
    ("pm", Permission::Private),
    ("everyone", Permission::Everyone),
];
fn backup_period(db: &Database, args: &str) -> Result<Screen> {
    let Some(hours) = args
        .parse::<u64>()
        .ok()
        .filter(|n| *n < 200 && args.bytes().all(|c| c.is_ascii_digit()))
    else {
        return Ok(done(strings(db, "ataraxia_backup", "invalid_args", &[])));
    };
    save_backup_period(db, hours, None)?;
    let text = original::message(
        db.language().starts_with("en"),
        "ataraxia_backup",
        if hours == 0 { "never" } else { "saved" },
        &[],
        &[("prefix", escape(&db.prefix()))],
    );
    Ok(done(format!("<b>{text}</b>")))
}
pub(crate) fn save_backup_period(
    db: &Database,
    hours: u64,
    prompt_id: Option<i32>,
) -> Result<bool> {
    db.transaction(|data| {
        let config = data
            .entry("RustBackup")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .context("invalid backup config")?;
        if let Some(id) = prompt_id
            && (config.get("hours").is_some_and(|v| !v.is_null())
                || config.get("prompt").and_then(|v| v["message"].as_i64()) != Some(i64::from(id)))
        {
            return Ok(false);
        }
        config.remove("prompt");
        config.insert("hours".into(), json!(hours));
        if hours > 0 {
            config.insert("last".into(), json!(security::now()));
        }
        Ok(true)
    })
}
fn bounds(db: &Database) -> u32 {
    db.get(SEC, "bounding_mask")
        .as_u64()
        .map_or(Permission::OWNER, |n| n as u32 & Permission::VALID)
}
fn mask(db: &Database, inline: bool, name: &str, default: Permission) -> u32 {
    if name.is_empty() {
        return bounds(db);
    }
    let field = if inline { "inline_masks" } else { "masks" };
    db.get(SEC, field)
        .get(name)
        .cloned()
        .map(Permission::from_value)
        .transpose()
        .unwrap_or(Some(Permission::Owner))
        .unwrap_or(default)
        .bits()
}
fn access(db: &Database, inline: bool, name: &str, prefix: &str, default: Permission) -> Screen {
    let t = |k| strings(db, LABELS, k, &[]);
    let value = mask(db, inline, name, default);
    let mut keys = vec![];
    for (label, perm) in PERMS {
        if inline && perm != Permission::Everyone {
            continue;
        }
        let bit = perm.bits();
        let on = value & bit != 0;
        keys.push(button(
            format!("{} {}", if on { "✅" } else { "🚫" }, t(label)),
            Control::Access {
                inline,
                name: name.into(),
                bit,
                on: !on,
            },
        ));
    }
    let mut rows: Vec<_> = keys.chunks(2).map(|p| p.to_vec()).collect();
    rows.push(vec![key(t("close_menu"), Action::Close)]);
    screen(
        if name.is_empty() {
            t("global")
        } else {
            strings(db, LABELS, "permissions", &[escape(prefix), escape(name)])
        },
        rows,
    )
}

fn query(db: &Database) -> Screen {
    let enabled = db.get(SEC, "allow_inline_query").as_bool().unwrap_or(false);
    screen(
        strings(db, LABELS, "querysec_info", &[]),
        vec![vec![button(
            if enabled { "✅" } else { "❌" },
            Control::Queries(!enabled),
        )]],
    )
}
fn language(db: &Database) -> Screen {
    screen(
        strings(db, "translations", "choose_language", &[]),
        vec![vec![
            button("🇬🇧 English", Control::Language(true)),
            button("🇷🇺 Русский", Control::Language(false)),
        ]],
    )
}
fn change_language(db: &Database, en: bool) -> Result<Screen> {
    db.set(LANG, "lang", if en { "en" } else { "ru" })?;
    let flag = if en {
        r#"<tg-emoji emoji-id="6323589145717376403">🇬🇧</tg-emoji>"#
    } else {
        r#"<tg-emoji emoji-id="6323139226418284334">🇷🇺</tg-emoji>"#
    };
    Ok(done(strings(
        db,
        "translations",
        "lang_saved",
        &[flag.into()],
    )))
}

fn confirmation(db: &Database, op: Control) -> Screen {
    let (module, prompt, label, args) = match &op {
        Control::ClearDb => ("settings", "confirm_cleardb", "cleardb_confirm", vec![]),
        Control::ClearModules => ("loader", "confirm_clearmodules", "clearmodules", vec![]),
        Control::ClearModule(name) => (
            "settings",
            "confirm_clearmodule",
            "clearmodule_confirm",
            vec![escape(name)],
        ),
        _ => unreachable!(),
    };
    screen(
        strings(db, module, prompt, &args),
        vec![vec![
            button(strings(db, module, label, &[]), op),
            key(strings(db, module, "cancel", &[]), Action::Close),
        ]],
    )
}
pub(crate) async fn display_name(ctx: &Context, id: i64) -> String {
    if let Some(peer) = grammers_session::types::PeerId::from_bot_api_dialog_id(id)
        && let Ok(user) = ctx.client.resolve_peer(peer.to_ambient_ref()).await
        && let Some(name) = user.name()
    {
        return escape(name);
    }
    id.to_string()
}

async fn owners(ctx: &Context, m: &Message, cmd: &str, args: &str) -> Result<Screen> {
    let t = |k, a: &[String]| ctx.original(LABELS, k, a);
    let mut ids = security::owners(&ctx.db, ctx.owner);
    if cmd == "ownerlist" {
        let prefixes = ctx.db.get("atarustia.main", "command_prefixes");
        let mut lines = vec![];
        for id in ids {
            let mut line = t("li", &[id.to_string(), display_name(ctx, id).await]);
            if let Some(prefix) = prefixes.get(id.to_string()).and_then(|v| v.as_str()) {
                line.push_str(&format!(" ({})", escape(prefix)));
            }
            lines.push(line);
        }
        return Ok(done(t("owner_list", &[lines.join("\n")])));
    }
    let Ok(id) =
        crate::security_commands::resolve_user(ctx, m, (!args.is_empty()).then_some(args)).await
    else {
        return Ok(done(t("no_user", &[])));
    };
    if id == ctx.owner {
        return Ok(done(t("self", &[])));
    }
    let label = display_name(ctx, id).await;
    if cmd == "ownerrm" {
        ids.retain(|v| *v != id);
        ctx.db.set(SEC, "owner", json!(ids))?;
        return Ok(done(t("owner_removed", &[id.to_string(), label])));
    }
    let mut view = screen(
        t("warning", &[id.to_string(), label.clone(), "owner".into()]),
        vec![vec![
            key(t("cancel", &[]), Action::Close),
            button(t("confirm", &[]), Control::AddOwner(id, label)),
        ]],
    );
    view.ttl_seconds = 600;
    Ok(view)
}

fn default_permission(ctx: &Context, inline: bool, name: &str) -> Option<Permission> {
    if name.is_empty()
        || (inline && matches!(name, "help" | "ping"))
        || (!inline && crate::commands::is_builtin(name))
    {
        return Some(Permission::Owner);
    }
    if let Some((_, c)) = ctx.modules.lock().unwrap().command(name) {
        return if inline {
            c.inline.then_some(Permission::Owner)
        } else {
            Some(c.permission)
        };
    }
    if inline {
        None
    } else {
        ctx.native.command(name).map(|(_, c)| c.permission)
    }
}
fn save_permission(
    db: &Database,
    inline: bool,
    name: &str,
    default: Permission,
    bit: u32,
    on: bool,
) -> Result<()> {
    ensure!(
        PERMS.iter().any(|(_, p)| p.bits() == bit) && (!inline || bit == Permission::EVERYONE),
        "invalid permission"
    );
    let old = mask(db, inline, name, default);
    let next = if on { old | bit } else { old & !bit };
    if name.is_empty() {
        return db.set(SEC, "bounding_mask", json!(next));
    }
    ensure!(inline || !security::owner_only(name), "owner only");
    let field = if inline { "inline_masks" } else { "masks" };
    let mut masks = db.get(SEC, field).as_object().cloned().unwrap_or_default();
    masks.insert(
        name.into(),
        if inline {
            json!(if on { "everyone" } else { "owner" })
        } else {
            json!(next)
        },
    );
    db.transaction(|data| {
        let config = data
            .entry(SEC)
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .context("invalid permissions")?;
        config
            .entry("bounding_mask")
            .or_insert(json!(Permission::OWNER));
        config.insert(field.into(), json!(masks));
        Ok(())
    })
}

pub(crate) fn unavailable(db: &Database) -> String {
    let template = original::message(
        db.language().starts_with("en"),
        "$inline",
        "no_query_results",
        &[],
        &[("prefix", escape(&db.prefix()))],
    );
    template
        .replace("<@botname>", "&lt;@botname&gt;")
        .replace("<@имя_бота>", "&lt;@имя_бота&gt;")
}

pub async fn open(ctx: &Context, m: &Message, cmd: &str, args: &str) -> Result<bool> {
    let args = args.trim();
    let db = &ctx.db;
    let bot = ctx.bot.read().await.clone();
    let view = match cmd {
        "security" | "inlinesec" => {
            let inline = cmd == "inlinesec";
            let name = args.to_lowercase();
            let prefix = if inline {
                format!(
                    "@{} ",
                    bot.as_ref()
                        .map(|b| b.bot.username.as_str())
                        .unwrap_or("bot")
                )
            } else {
                db.prefix()
            };
            if let Some(default) = default_permission(ctx, inline, &name) {
                access(db, inline, &name, &prefix, default)
            } else {
                done(ctx.original(LABELS, "no_command", &[escape(&name)]))
            }
        }
        "querysec" => query(db),
        "set_backup_period" => backup_period(db, args)?,
        "sgroup" | "sgroups" | "newsgroup" | "delsgroup" | "sgroupadd" | "sgroupdel" => {
            crate::security_ui::group(ctx, m, cmd, args).await?
        }
        "tsec" | "tsecrm" | "tsecclr" => crate::security_ui::target(ctx, m, cmd, args).await?,
        "setlang" => match args.to_lowercase().as_str() {
            "" => language(db),
            "ru" => change_language(db, false)?,
            "en" => change_language(db, true)?,
            _ => done(ctx.original("translations", "incorrect_language", &[])),
        },
        "owneradd" | "ownerrm" | "ownerlist" => owners(ctx, m, cmd, args).await?,
        "cleardb" => {
            ensure!(
                m.peer_id().bot_api_dialog_id_unchecked() == ctx.owner,
                "Saved Messages only"
            );
            confirmation(db, Control::ClearDb)
        }
        "clearmodules" => confirmation(db, Control::ClearModules),
        "clearmodule" => {
            if let Some(name) = args.split_whitespace().next() {
                confirmation(db, Control::ClearModule(name.into()))
            } else {
                done(ctx.original("settings", "wrong_usage_cmc", &[]))
            }
        }
        "logs" => {
            ensure!(
                m.peer_id().bot_api_dialog_id_unchecked() == ctx.owner,
                "Saved Messages only"
            );
            let level = args.split_whitespace().next().and_then(level);
            let force = args
                .split_whitespace()
                .any(|a| a.eq_ignore_ascii_case("force_insecure"));
            if bot.is_none() && level.is_none() {
                done(ctx.original("test", "set_loglevel", &[]))
            } else if bot.is_none() && !force && level.is_some_and(|l| l < 30) {
                done(ctx.original("test", "confidential_text", &[level_name(level.unwrap())]))
            } else if let Some(view) = logs(ctx, m, level, force).await? {
                view
            } else {
                return Ok(true);
            }
        }
        _ => return Ok(false),
    };
    if view.buttons.is_empty() {
        ctx.answer_html(m, &view.text).await?;
    } else if let Some(bot) = bot {
        bot.form(ctx, m, view).await?;
    } else {
        ctx.answer_html(m, &unavailable(db)).await?;
    }
    Ok(true)
}

const LEVELS: [(&str, i32); 6] = [
    ("🚫 Critical", 60),
    ("🚫 Error", 40),
    ("⚠️ Warning", 30),
    ("ℹ️ Info", 20),
    ("⚠️ Debug", 10),
    ("🧑‍💻 All", 0),
];
pub(crate) fn level(s: &str) -> Option<i32> {
    match s.to_ascii_uppercase().as_str() {
        "CRITICAL" | "FATAL" => Some(50),
        "ERROR" => Some(40),
        "WARNING" | "WARN" => Some(30),
        "INFO" => Some(20),
        "DEBUG" => Some(10),
        "TRACE" => Some(5),
        "ALL" | "NOTSET" => Some(0),
        _ => s.parse().ok(),
    }
}
fn level_name(l: i32) -> String {
    match l {
        50 => "CRITICAL",
        40 => "ERROR",
        30 => "WARNING",
        20 => "INFO",
        10 => "DEBUG",
        0 => "NOTSET",
        _ => return l.to_string(),
    }
    .into()
}
fn log_menu(db: &Database, lvl: Option<i32>, force: bool) -> Option<Screen> {
    let t = |k, a: &[String]| strings(db, "test", k, a);
    let cancel = key(t("cancel", &[]), Action::Close);
    match lvl {
        None => {
            let mut rows: Vec<_> = LEVELS
                .chunks(2)
                .map(|p| {
                    p.iter()
                        .map(|(name, l)| button(*name, Control::Logs(Some(*l), false)))
                        .collect()
                })
                .collect();
            rows.push(vec![cancel]);
            Some(screen(t("choose_loglevel", &[]), rows))
        }
        Some(l) if l < 30 && !force => Some(screen(
            t("confidential", &[level_name(l)]),
            vec![vec![
                button(t("send_anyway", &[]), Control::Logs(Some(l), true)),
                cancel,
            ]],
        )),
        _ => None,
    }
}
fn filtered(log: &str, min: i32) -> String {
    let mut include = min <= 0;
    let mut text = String::new();
    for line in log.split_inclusive('\n') {
        let mut words = line.split_whitespace();
        if let (Some(stamp), Some(tag)) = (words.next(), words.next())
            && stamp.ends_with('Z')
            && stamp.contains('T')
            && let Some(lvl) = level(tag)
        {
            include = lvl >= min;
        }
        if include {
            text.push_str(line);
        }
    }
    text
}
async fn logs(ctx: &Context, m: &Message, lvl: Option<i32>, force: bool) -> Result<Option<Screen>> {
    ensure!(
        m.peer_id().bot_api_dialog_id_unchecked() == ctx.owner,
        "Saved Messages only"
    );
    if let Some(menu) = log_menu(&ctx.db, lvl, force) {
        return Ok(Some(menu));
    }
    let l = lvl.context("missing level")?;
    let data = filtered(&String::from_utf8_lossy(&ctx.logs.snapshot()), l);
    let name = level_name(l);
    if data.trim().is_empty() {
        return Ok(Some(screen(
            ctx.original("test", "no_logs", &[name]),
            vec![vec![button(
                ctx.original("test", "back", &[]),
                Control::Logs(None, false),
            )]],
        )));
    }
    let bytes = ctx
        .logs
        .redact(crate::output::censor(data, &ctx.secrets))
        .into_bytes();
    let file = ctx
        .client
        .upload_stream(
            &mut bytes.as_slice(),
            bytes.len(),
            "ataraxia-logs.txt".into(),
        )
        .await?;
    let caption = ctx.original("test", "logs_caption", &[name, original::CODENAME.into()]);
    let caption = original::emoji_html(
        &caption,
        ctx.db
            .get("RustRuntime", "premium")
            .as_bool()
            .unwrap_or(false),
    );
    ctx.client
        .send_message(
            crate::telegram::peer(m).await?,
            crate::emoji::input(&caption).document(file),
        )
        .await?;
    Ok(None)
}

pub async fn callback(
    ctx: &Context,
    unit: &str,
    op: Control,
) -> Result<(Screen, Option<(String, bool)>)> {
    let db = &ctx.db;
    let gate = ctx
        .forms
        .lock()
        .unwrap()
        .gate(unit)
        .context("missing command origin")?;
    let t = |key, args: &[String]| ctx.original(LABELS, key, args);
    let mut toast = None;
    let screen = match op {
        Control::Access {
            inline,
            name,
            bit,
            on,
        } => {
            let default =
                default_permission(ctx, inline, &name).context("command no longer loaded")?;
            if !inline && security::owner_only(&name) {
                toast = Some((crate::config_ui::ui(ctx).text("owner_only"), true));
            } else {
                let _lock = ctx.maintenance.lock().await;
                save_permission(db, inline, &name, default, bit, on)?;
                toast = Some(if name.is_empty() {
                    (t("bm_set", &[]), false)
                } else if on && bounds(db) & bit == 0 {
                    (
                        t(
                            "perm_not_applied",
                            &[if inline { "inlinesec" } else { "security" }.into()],
                        ),
                        true,
                    )
                } else {
                    (t("perm_set", &[]), false)
                });
            }
            let prefix = if inline {
                format!(
                    "@{} ",
                    ctx.bot
                        .read()
                        .await
                        .as_ref()
                        .context("bot unavailable")?
                        .bot
                        .username
                )
            } else {
                db.prefix()
            };
            access(db, inline, &name, &prefix, default)
        }
        Control::Grant(args, desc) => {
            ensure!(gate.command == "tsec", "wrong form");
            let _guard = ctx.maintenance.lock().await;
            crate::security_commands::execute(ctx, &gate.message, "tsec", &args).await?;
            done(t("rule_added", &desc))
        }
        Control::Queries(on) => {
            db.set(SEC, "allow_inline_query", on)?;
            toast = Some((t("query_perm_set", &[]), false));
            query(db)
        }
        Control::Language(en) => change_language(db, en)?,
        Control::Logs(lvl, force) => logs(ctx, &gate.message, lvl, force)
            .await?
            .unwrap_or_else(|| done("✅".into())),
        Control::ClearDb => {
            ensure!(
                gate.command == "cleardb"
                    && gate.message.peer_id().bot_api_dialog_id_unchecked() == ctx.owner,
                "Saved Messages only"
            );
            let _guard = ctx.maintenance.lock().await;
            let bytes = crate::backup::create(db, &ctx.modules.lock().unwrap(), ctx.owner)?;
            crate::backup::local(&ctx.root, &bytes, ctx.owner)?;
            db.restore(json!({}))?;
            done(ctx.original("settings", "db_cleared", &[]))
        }
        Control::ClearModules => {
            ensure!(gate.command == "clearmodules", "wrong form");
            crate::module_lifecycle::clear(ctx).await?;
            done(ctx.original("loader", "all_modules_deleted", &[]))
        }
        Control::ClearModule(name) => {
            ensure!(gate.command == "clearmodule", "wrong form");
            db.transaction(|data| {
                data.remove(&name);
                Ok(())
            })?;
            done(ctx.original("settings", "module_cleared", &[escape(&name)]))
        }
        Control::AddOwner(id, label) => {
            ensure!(
                gate.command == "owneradd" && id > 0 && id != ctx.owner,
                "invalid target"
            );
            let _guard = ctx.maintenance.lock().await;
            let mut owners = security::owners(db, ctx.owner);
            if !owners.contains(&id) {
                owners.push(id);
                db.set(SEC, "owner", json!(owners))?;
            }
            screen(
                format!(
                    "{}\n\n{}",
                    t("owner_added", &[id.to_string(), label.clone()]),
                    t("suggest_nonick", &[])
                ),
                vec![vec![
                    key(t("cancel", &[]), Action::Close),
                    button(t("enable_nonick_btn", &[]), Control::NoNick(id, label)),
                ]],
            )
        }
        Control::NoNick(id, label) => {
            ensure!(
                gate.command == "owneradd" && security::owners(db, ctx.owner).contains(&id),
                "owner removed"
            );
            let mut users = db
                .get("atarustia.main", "nonickusers")
                .as_array()
                .cloned()
                .unwrap_or_default();
            if !users.contains(&json!(id)) {
                users.push(json!(id));
                db.set("atarustia.main", "nonickusers", json!(users))?;
            }
            done(t("user_nn", &[id.to_string(), label]))
        }
    };
    Ok((screen, toast))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forms::Forms;
    #[test]
    fn permission_rows_and_saved_bounds() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(dir.path(), 1).unwrap();
        for lang in ["ru", "en"] {
            db.set(LANG, "lang", lang).unwrap();
            let global = access(&db, false, "", ".", Permission::Owner);
            assert_eq!(global.ttl_seconds, 300);
            assert_eq!(
                global.buttons.iter().map(Vec::len).collect::<Vec<_>>(),
                [2, 2, 2, 2, 2, 1, 1]
            );
            assert_eq!(
                global.buttons[0][0].text,
                format!("🚫 {}", strings(&db, LABELS, "group_owner", &[]))
            );
            assert!(matches!(global.buttons[6][0].action, Some(Action::Close)));
            let inline = access(&db, true, "help", "@example_bot ", Permission::Owner);
            assert_eq!(inline.buttons.len(), 2);
            assert!(inline.text.contains("@example_bot help"));
            global.validate().unwrap();
            inline.validate().unwrap();
        }
        let bit = Permission::EVERYONE;
        assert!(save_permission(&db, false, "terminal", Permission::Owner, bit, true).is_err());
        save_permission(&db, true, "help", Permission::Owner, bit, true).unwrap();
        db.set(SEC, "allow_inline_query", true).unwrap();
        assert!(!crate::security_commands::inline_allowed(&db, 1, 2, "help"));
        save_permission(&db, true, "", Permission::Owner, bit, true).unwrap();
        assert!(crate::security_commands::inline_allowed(&db, 1, 2, "help"));
        save_permission(&db, true, "help", Permission::Owner, bit, false).unwrap();
        assert!(!crate::security_commands::inline_allowed(&db, 1, 2, "help"));
        assert_eq!(query(&db).buttons[0][0].text, "✅");
    }
    #[test]
    fn logs_have_three_rows_warning_and_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(dir.path(), 1).unwrap();
        let menu = log_menu(&db, None, false).unwrap();
        assert_eq!(
            menu.buttons.iter().map(Vec::len).collect::<Vec<_>>(),
            [2, 2, 2, 1]
        );
        assert_eq!(menu.buttons[1][0].text, "⚠️ Warning");
        assert!(matches!(menu.buttons[3][0].action, Some(Action::Close)));
        let warning = log_menu(&db, level("info"), false).unwrap();
        assert!(warning.text.contains("INFO"));
        assert_eq!(warning.buttons[0].len(), 2);
        assert!(log_menu(&db, Some(20), true).is_none());
        assert!(log_menu(&db, Some(30), false).is_none());
        let data = "2026-01-01T10:00:00Z  INFO hidden\nmore hidden\n2026-01-01T10:00:01Z ERROR failure\nline2\n";
        assert_eq!(
            filtered(data, 30),
            "2026-01-01T10:00:01Z ERROR failure\nline2\n"
        );
    }
    #[test]
    fn confirmation_and_language_have_no_side_effects_until_chosen() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(dir.path(), 1).unwrap();
        let before = db.snapshot().unwrap();
        for op in [
            Control::ClearModules,
            Control::ClearModule("<x>".into()),
            Control::ClearDb,
        ] {
            let view = confirmation(&db, op);
            assert_eq!(view.buttons.len(), 1);
            assert_eq!(view.buttons[0].len(), 2);
            assert!(matches!(view.buttons[0][1].action, Some(Action::Close)));
            assert!(!view.text.contains("<x>") && !view.text.contains("{}"));
            view.validate().unwrap();
            let mut forms = Forms::default();
            let (id, _) = forms.create(view, 42, vec![77]).unwrap();
            assert!(forms.configuration(&id));
            forms.remove(&id);
        }
        assert_eq!(language(&db).buttons[0][0].text, "🇬🇧 English");
        assert_eq!(db.snapshot().unwrap(), before);
        assert!(change_language(&db, true).unwrap().text.contains("🇬🇧"));
        assert_eq!(db.language(), "en");
        assert!(change_language(&db, false).unwrap().text.contains("🇷🇺"));
        assert_eq!(db.language(), "ru");
    }
    #[test]
    fn missing_inline_bot_explains_how_to_restore_buttons() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(dir.path(), 1).unwrap();
        db.set("atarustia.main", "command_prefix", "!").unwrap();
        for lang in ["ru", "en"] {
            db.set(LANG, "lang", lang).unwrap();
            let text = unavailable(&db);
            assert!(
                text.contains("!restart")
                    && text.contains("!ch_ataraxia_bot")
                    && text.contains("@BotFather")
            );
            assert!(!text.contains("<@") && !text.contains("{prefix}"));
        }
    }

    #[test]
    fn backup_prompt_only_accepts_the_current_message_once() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(dir.path(), 1).unwrap();
        db.set("RustBackup", "prompt", json!({"bot":2,"message":42}))
            .unwrap();
        assert!(!save_backup_period(&db, 12, Some(41)).unwrap());
        assert!(save_backup_period(&db, 0, Some(42)).unwrap());
        assert!(!save_backup_period(&db, 24, Some(42)).unwrap());
        assert_eq!(db.get("RustBackup", "hours"), 0);
        backup_period(&db, "12").unwrap();
        assert_eq!(db.get("RustBackup", "hours"), 12);
    }

    #[test]
    fn backup_period_uses_upstream_range_and_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(dir.path(), 1).unwrap();
        db.set("atarustia.main", "command_prefix", "!").unwrap();
        for value in ["-1", "+1", "200", "invalid", ""] {
            assert_eq!(
                backup_period(&db, value).unwrap().text,
                strings(&db, "ataraxia_backup", "invalid_args", &[])
            );
            assert!(db.get("RustBackup", "hours").is_null());
        }
        for hours in [199, 0] {
            let saved = backup_period(&db, &hours.to_string()).unwrap();
            assert!(saved.text.contains("!set_backup_period"));
            assert_eq!(db.get("RustBackup", "hours"), hours);
        }
    }
}
