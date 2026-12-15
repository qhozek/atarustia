//! User-facing Ataraxia cards. Transport/build identity is deliberately kept separate.
use crate::{
    commands::Context,
    markup::{Key, Kind, Style},
};
use anyhow::Result;
use grammers_client::message::{InputMessage, Message};
use serde::{Deserialize, Serialize};

pub const PING_TEMPLATE: &str = "<blockquote><emoji document_id=5920515922505765329>⚡</emoji> <b>Ping:</b> {ping}</blockquote>\n<blockquote><emoji document_id=5900104897885376843>🕓</emoji> <b>Uptime:</b> {uptime}</blockquote>";
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PingConfig {
    pub force_send_all: bool,
    pub tglog_level: String,
    pub ignore_common: bool,
    pub disable_internet_warn: bool,
    pub custom_message: String,
    pub rich_mode: bool,
    pub hint: Option<String>,
    pub ping_emoji: String,
    pub banner_url: Option<String>,
    pub quote_media: bool,
    pub invert_media: bool,
}
impl Default for PingConfig {
    fn default() -> Self {
        Self {
            force_send_all: false,
            tglog_level: "ERROR".into(),
            ignore_common: true,
            disable_internet_warn: false,
            custom_message: PING_TEMPLATE.into(),
            rich_mode: false,
            hint: None,
            ping_emoji: "⛈️".into(),
            banner_url: None,
            quote_media: false,
            invert_media: false,
        }
    }
}
impl PingConfig {
    pub fn load(db: &crate::database::Database) -> Result<Self> {
        let saved = db.get("Tester", "__config__");
        let config = if saved.is_null() {
            Self::default()
        } else {
            serde_json::from_value(crate::screens::select_banners(saved, false)?)?
        };
        Ok(config)
    }
    pub fn validate(&self) -> Result<()> {
        anyhow::ensure!(
            self.custom_message.len() <= 16384 && self.ping_emoji.len() <= 256,
            "ping template too large"
        );
        if let Some(url) = self.banner_url.as_ref().filter(|s| !s.is_empty()) {
            let url = reqwest::Url::parse(url)?;
            anyhow::ensure!(
                matches!(url.scheme(), "https" | "http"),
                "banner must be HTTP(S)"
            );
        }
        Ok(())
    }
}
pub fn ping_text(config: &PingConfig, ping: f64, uptime: u64, rich: bool, hint: bool) -> String {
    ping_render(config, ping, uptime, rich, hint, &[])
}
pub fn ping_render(
    config: &PingConfig,
    ping: f64,
    uptime: u64,
    rich: bool,
    hint: bool,
    extra: &[(&str, String)],
) -> String {
    let mut values = std::collections::BTreeMap::from([
        (
            "ping",
            if ping.is_finite() {
                ping.to_string()
            } else {
                "?".into()
            },
        ),
        ("uptime", crate::info::uptime(uptime)),
        (
            "ping_hint",
            if hint {
                config.hint.clone().unwrap_or_default()
            } else {
                String::new()
            },
        ),
    ]);
    for (k, v) in extra {
        values.insert(*k, v.clone());
    }
    let source = crate::info::substitute(&config.custom_message, &values)
        .unwrap_or_else(|_| "<tg-emoji emoji-id=5210952531676504517>🚫</tg-emoji>".into());
    crate::original::emoji_html(&source, rich)
}
pub async fn ping(ctx: &Context, message: &Message) -> Result<()> {
    let config = PingConfig::load(&ctx.db)?;
    config.validate()?;
    let shown = if message.outgoing() {
        message.edit(&config.ping_emoji).await?;
        message.clone()
    } else {
        message.reply(&config.ping_emoji).await?
    };
    let start = std::time::Instant::now();
    let elapsed = match ctx
        .client
        .invoke(&grammers_client::tl::functions::Ping {
            ping_id: rand::random::<i64>() & i64::MAX,
        })
        .await
    {
        Ok(_) => (start.elapsed().as_secs_f64() * 1e6).round() / 1000.,
        Err(_) => f64::NAN,
    };
    let premium = ctx
        .db
        .get("RustRuntime", "premium")
        .as_bool()
        .unwrap_or(false);
    let mut extra = vec![];
    if [
        "hostname",
        "user",
        "me",
        "prefix",
        "codename",
        "kernel",
        "platform",
        "cpu_usage",
        "ram_usage",
        "branch",
        "commit",
        "upd",
    ]
    .iter()
    .any(|key| config.custom_message.contains(&format!("{{{key}}}")))
    {
        // These are real account/host values, never invented to make a template look complete.
        let (snapshot, _) = crate::info::snapshot(ctx).await?;
        extra = vec![
            ("hostname", sysinfo::System::host_name().unwrap_or_default()),
            (
                "user",
                std::env::var("USER")
                    .or_else(|_| std::env::var("USERNAME"))
                    .unwrap_or_default(),
            ),
            (
                "me",
                format!(
                    "<b><a href=\"tg://user?id={}\">{}</a></b>",
                    ctx.owner,
                    crate::output::escape(&snapshot.name)
                ),
            ),
            (
                "prefix",
                format!("«<code>{}</code>»", crate::output::escape(&ctx.db.prefix())),
            ),
            ("codename", crate::original::CODENAME.into()),
            (
                "cpu_usage",
                snapshot
                    .cpu
                    .map(|n| format!("{n:.2}"))
                    .unwrap_or_else(|| "—".into()),
            ),
            (
                "ram_usage",
                snapshot
                    .memory
                    .map(|n| format!("{:.1} MB", n as f64 / 1048576.))
                    .unwrap_or_else(|| "—".into()),
            ),
            ("branch", snapshot.branch),
            (
                "commit",
                snapshot
                    .commit
                    .map(|sha| {
                        format!(
                            "<a href=\"https://github.com/qhozek/atarustia/commit/{sha}\">#{}</a>",
                            &sha[..7]
                        )
                    })
                    .unwrap_or_else(|| "—".into()),
            ),
            (
                "upd",
                match snapshot.up_to_date {
                    Some(true) => ctx.original("ataraxia_info", "up-to-date", &[]),
                    Some(false) => crate::original::message(
                        ctx.db.language().starts_with("en"),
                        "ataraxia_info",
                        "update_required",
                        &[],
                        &[("prefix", crate::output::escape(&ctx.db.prefix()))],
                    ),
                    None => String::new(),
                },
            ),
            (
                "kernel",
                sysinfo::System::kernel_version().unwrap_or_default(),
            ),
            (
                "platform",
                sysinfo::System::long_os_version().unwrap_or_default(),
            ),
        ];
    }
    let source = ping_render(
        &config,
        elapsed,
        ctx.start.elapsed().as_secs(),
        true,
        rand::random::<u8>().is_multiple_of(3),
        &extra,
    );
    if config.rich_mode && premium {
        let html = if let Some(url) = config.banner_url.as_ref().filter(|s| !s.is_empty()) {
            format!("<img src=\"{}\"/>\n{source}", crate::output::escape(url))
        } else {
            source.clone()
        };
        if crate::rich_media::card(
            &ctx.client,
            crate::telegram::peer(&shown).await?,
            Some(shown.id()),
            None,
            html,
        )
        .await?
        {
            return Ok(());
        }
    }
    let body = crate::update_ui::user_body(
        &crate::forms::Screen {
            text: source,
            ..Default::default()
        },
        premium,
    )?
    .invert_media(config.invert_media);
    let body = if let Some(url) = config.banner_url.as_ref().filter(|s| !s.is_empty()) {
        if config.quote_media {
            body.media(grammers_client::tl::types::InputMediaWebPage {
                url: url.into(),
                force_large_media: false,
                force_small_media: false,
                optional: true,
            })
        } else {
            body.photo_url(url)
        }
    } else {
        body
    };
    shown.edit(body).await?;
    Ok(())
}
fn url(english: bool, module: &str, label: &str, target: &str, emoji: i64, style: Style) -> Key {
    Key {
        text: crate::original::text(english, module, label),
        kind: Kind::Url { url: target.into() },
        style,
        emoji_id: Some(emoji),
    }
}
pub fn community(english: bool, module: &str) -> Vec<Key> {
    vec![
        url(
            english,
            module,
            "btn_channel",
            "https://t.me/ataraxia_ub",
            6021418126061605425,
            Style::Primary,
        ),
        url(
            english,
            module,
            "btn_chat",
            "https://t.me/ataraxia_talks",
            6032609071373226027,
            Style::Primary,
        ),
    ]
}
pub fn start_card(english: bool) -> Result<InputMessage> {
    let text = crate::original::message(
        english,
        "inline_stuff",
        "this_is_ataraxia",
        &["⛈️".into(), crate::update_ui::PREMIUM_LOGO.into()],
        &[],
    );
    let rows = vec![
        community(english, "inline_stuff"),
        vec![url(
            english,
            "inline_stuff",
            "btn_source",
            "https://git.break.wtf/xenside/ataraxia",
            6039630677182254664,
            Style::Default,
        )],
    ];
    Ok(crate::emoji::input(&text)
        .link_preview(false)
        .reply_markup(crate::markup::keyboard(&rows)?))
}
pub fn quickstart(english: bool, premium: bool) -> Result<InputMessage> {
    let text = crate::original::message(
        english,
        "quickstart",
        "base",
        &[if premium {
            crate::update_ui::PREMIUM_LOGO.into()
        } else {
            "ataraxia".into()
        }],
        &[],
    );
    let languages = vec![
        Key {
            text: crate::original::text(true, "quickstart", "language"),
            kind: Kind::Callback {
                data: "ataraxia/lang/en".into(),
            },
            style: Style::Default,
            emoji_id: None,
        },
        Key {
            text: crate::original::text(false, "quickstart", "language"),
            kind: Kind::Callback {
                data: "ataraxia/lang/ru".into(),
            },
            style: Style::Default,
            emoji_id: None,
        },
    ];
    Ok(
        crate::emoji::input(&crate::original::emoji_html(&text, premium))
            .link_preview(false)
            .reply_markup(crate::markup::keyboard(&[
                languages,
                community(english, "quickstart"),
            ])?),
    )
}
pub(crate) const BACKUP_CALLBACK: &str = "atarustia/backup/";
const PERIODS: [u64; 10] = [1, 2, 4, 6, 8, 12, 24, 48, 168, 0];

pub(crate) fn backup_hours(value: &str) -> Option<u64> {
    PERIODS.into_iter().find(|hours| hours.to_string() == value)
}

fn backup_card(english: bool) -> Result<InputMessage> {
    let rows = PERIODS
        .chunks(3)
        .map(|row| {
            row.iter()
                .map(|&hours| Key {
                    text: if hours == 0 {
                        "🚫 Never".into()
                    } else {
                        format!("🕰 {hours} h")
                    },
                    kind: Kind::Callback {
                        data: format!("{BACKUP_CALLBACK}{hours}"),
                    },
                    style: Style::Default,
                    emoji_id: None,
                })
                .collect()
        })
        .collect::<Vec<_>>();
    Ok(
        crate::emoji::input(&crate::original::text(english, "ataraxia_backup", "period"))
            .reply_markup(crate::markup::keyboard(&rows)?),
    )
}

pub(crate) async fn offer_backups(ctx: &Context, bot: &crate::bot::Bot) -> Result<()> {
    if !ctx.db.get("RustBackup", "hours").is_null()
        || ctx.db.get("RustBackup", "prompt")["bot"].as_i64() == Some(bot.id)
    {
        return Ok(());
    }
    let peer = grammers_session::types::PeerId::user(ctx.owner)
        .unwrap()
        .to_ambient_ref();
    let english = ctx.db.language().starts_with("en");
    let banner = crate::media::Media {
        kind: crate::file_id::FileKind::Photo,
        source: crate::media::Source::Bytes {
            name: "atarustia_backup.png".into(),
            data: include_bytes!("../assets/atarustia_backup.png").to_vec(),
        },
        ..Default::default()
    };
    let sent = match bot.send_media(peer, &banner, backup_card(english)?).await {
        Ok(sent) => sent,
        Err(_) => bot.send_message(peer, backup_card(english)?).await?,
    };
    ctx.db.set(
        "RustBackup",
        "prompt",
        serde_json::json!({"bot":bot.id,"message":sent.message_id}),
    )?;
    Ok(())
}

pub async fn greet(ctx: &Context, bot: &crate::bot::Bot) -> Result<()> {
    if ctx
        .db
        .get("Quickstart", "no_msg")
        .as_bool()
        .unwrap_or(false)
    {
        return Ok(());
    }
    let english = ctx.db.language().starts_with("en");
    let premium = ctx
        .db
        .get("RustRuntime", "premium")
        .as_bool()
        .unwrap_or(false);
    bot.send_message(
        grammers_session::types::PeerId::user(ctx.owner)
            .unwrap()
            .to_ambient_ref(),
        quickstart(english, premium)?,
    )
    .await?;
    ctx.db.set("Quickstart", "no_msg", true)?;
    Ok(())
}
pub fn no_inline_commands(english: bool) -> grammers_client::update::Article {
    use grammers_client::update::Article;
    Article::new(
        crate::original::text(english, "$inline", "show_inline_cmds"),
        crate::emoji::input(&crate::original::text(
            english,
            "$inline",
            "no_inline_cmds_msg",
        ))
        .link_preview(false),
    )
    .description(crate::original::text(english, "$inline", "no_inline_cmds"))
}
pub async fn inline_catalog(
    ctx: &Context,
    user: i64,
) -> Result<Vec<grammers_client::update::Article>> {
    use grammers_client::{
        message::{Button, ReplyMarkup},
        update::Article,
    };
    let english = ctx.db.language().starts_with("en");
    let packages = ctx.modules.lock().unwrap().list();
    let mut commands = vec![];
    for module in packages {
        for c in module.commands {
            if c.inline
                && crate::security_commands::inline_allowed(&ctx.db, ctx.owner, user, &c.name)
            {
                commands.push((c.name, c.description));
            }
        }
    }
    #[cfg(feature = "python")]
    {
        let registry = ctx.modules.lock().unwrap();
        for module in registry.python.values() {
            for (name, doc) in &module.inline_handlers {
                if crate::security_commands::inline_allowed(&ctx.db, ctx.owner, user, name) {
                    commands.push((name.clone(), doc.clone()));
                }
            }
        }
    }
    if commands.is_empty() {
        return Ok(vec![no_inline_commands(english)]);
    }
    let bot = ctx
        .bot
        .read()
        .await
        .as_ref()
        .map(|b| b.bot.username.clone())
        .unwrap_or_default();
    let mut results = vec![];
    let mut lines = vec![];
    for (name, description) in commands.into_iter().take(49) {
        let body = crate::original::message(
            english,
            "$inline",
            "command_msg",
            &[
                crate::output::escape(&name),
                crate::output::escape(&description),
            ],
            &[],
        );
        let input =
            crate::emoji::input(&body)
                .link_preview(false)
                .reply_markup(ReplyMarkup::from_buttons(&[vec![Button::switch(
                    crate::original::text(english, "$inline", "run_command"),
                    format!("{} ", name),
                )]]));
        results.push(
            Article::new(
                crate::original::message(
                    english,
                    "$inline",
                    "command",
                    std::slice::from_ref(&name),
                    &[],
                ),
                input,
            )
            .description(&description),
        );
        lines.push(format!(
            "🎹 <code>@{bot} {}</code> - {}\n",
            crate::output::escape(&name),
            crate::output::escape(&description)
        ));
    }
    let summary = Article::new(
        crate::original::text(english, "$inline", "show_inline_cmds"),
        crate::emoji::input(&crate::original::message(
            english,
            "$inline",
            "inline_cmds_msg",
            &[lines.join("\n")],
            &[],
        ))
        .link_preview(false),
    )
    .description(crate::original::message(
        english,
        "$inline",
        "inline_cmds",
        &[results.len().to_string()],
        &[],
    ));
    results.insert(0, summary);
    Ok(results)
}

#[test]
fn backup_card_has_all_periods_and_never_in_both_languages() {
    use grammers_client::{tl::enums as tl, update::Article};
    for english in [true, false] {
        let article = Article::new("backup", backup_card(english).unwrap());
        let tl::InputBotInlineMessage::Text(body) = article.raw.send_message else {
            panic!()
        };
        assert!(body.message.contains("ataraxiaBackup"));
        let Some(tl::ReplyMarkup::ReplyInlineMarkup(markup)) = body.reply_markup else {
            panic!()
        };
        assert_eq!(markup.rows.len(), 4);
        let mut choices = Vec::new();
        for row in markup.rows {
            let tl::KeyboardInlineButtonRow::Row(row) = row;
            for button in row.buttons {
                let tl::KeyboardInlineButton::Button(button) = button;
                let tl::InlineButtonType::Callback(cb) = button.r#type else {
                    panic!()
                };
                let value = std::str::from_utf8(&cb.data)
                    .unwrap()
                    .strip_prefix(BACKUP_CALLBACK)
                    .unwrap();
                choices.push(backup_hours(value).unwrap());
            }
        }
        assert_eq!(choices, [1, 2, 4, 6, 8, 12, 24, 48, 168, 0]);
    }
    assert_eq!(backup_hours("3"), None);
}
