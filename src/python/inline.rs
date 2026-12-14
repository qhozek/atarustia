//! Only typed Python UI operations cross the worker boundary. No arbitrary Rust actions.
use crate::{
    commands::Context,
    forms::{Action, Key, Screen},
};
use anyhow::{Context as _, Result, ensure};
use grammers_client::{
    message::{InputMessage, Message},
    tl,
    update::{Article, CallbackQuery, InlineQuery, Update},
};
use serde::Deserialize;
use tokio::sync::oneshot;

pub(super) type Request = (String, oneshot::Sender<Result<String>>);

#[derive(Deserialize)]
struct Button {
    text: String,
    #[serde(default)]
    access: crate::forms::PythonAccess,
    #[serde(default)]
    appearance: crate::markup::Appearance,
    #[serde(flatten)]
    target: Target,
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Target {
    Url {
        url: String,
    },
    Callback {
        handle: u64,
        #[serde(default)]
        force_me: bool,
    },
    Input {
        handle: u64,
        force_me: bool,
        prompt: String,
    },
    Copy {
        value: String,
    },
    Switch {
        query: String,
        same_chat: bool,
    },
    Disabled,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Panel {
    text: String,
    rich_html: Option<String>,
    #[serde(default)]
    markdown: bool,
    #[serde(default)]
    access: crate::forms::PythonAccess,
    #[serde(default)]
    on_unload: bool,
    pages: Vec<String>,
    buttons: Vec<Vec<Button>>,
    #[serde(default)]
    taps: Vec<Button>,
    ttl_seconds: u64,
    close_button: bool,
    media: Option<crate::media::Media>,
    gallery: Vec<crate::media::Media>,
}

impl Panel {
    fn screen(self, token: u64) -> Result<Screen> {
        let mut screen = Screen {
            text: self.text,
            rich_html: self.rich_html,
            pages: self.pages,
            html: !self.markdown,
            markdown: self.markdown,
            python_access: Some(self.access),
            python_revision: Some(token),
            ttl_seconds: self.ttl_seconds,
            close_button: self.close_button,
            media: self.media,
            gallery: self.gallery,
            ..Default::default()
        };
        let rows = self
            .buttons
            .into_iter()
            .map(|row| (false, row))
            .chain(std::iter::once((true, self.taps)));
        for (rich, row) in rows {
            let mut keys = Vec::new();
            let mut styles = Vec::new();
            for button in row {
                styles.push(button.appearance);
                let mut url = None;
                let action = match button.target {
                    Target::Url { url: link } => {
                        url = Some(link);
                        None
                    }
                    Target::Callback { handle, force_me } => Some(Action::Python {
                        token,
                        handle,
                        access: crate::forms::PythonAccess {
                            force_me,
                            ..button.access
                        },
                    }),
                    Target::Input {
                        handle,
                        force_me,
                        prompt,
                    } => {
                        ensure!(
                            !rich && !prompt.is_empty(),
                            "input requires a keyboard and a prompt"
                        );
                        Some(Action::PythonInput {
                            token,
                            handle,
                            access: crate::forms::PythonAccess {
                                force_me,
                                ..button.access
                            },
                            prompt,
                        })
                    }
                    Target::Copy { value } => Some(Action::Copy { text: value }),
                    Target::Switch { query, same_chat } => {
                        Some(Action::SwitchInline { query, same_chat })
                    }
                    Target::Disabled => Some(Action::Disabled),
                };
                keys.push(Key {
                    text: button.text,
                    action,
                    url,
                });
            }
            if rich {
                screen.rich_buttons = keys;
                screen.rich_button_appearance = styles;
            } else {
                screen.buttons.push(keys);
                screen.button_appearance.push(styles);
            }
        }
        screen.validate()?;
        Ok(screen)
    }
}

pub(super) async fn deliver(
    ctx: &Context,
    m: &Message,
    token: u64,
    payload: &str,
) -> Result<String> {
    let name = ctx
        .modules
        .lock()
        .unwrap()
        .python
        .values()
        .find(|p| p.token == token)
        .context("module unloaded")?
        .manifest
        .name
        .clone();
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Operation {
        Change {
            operation: String,
            unit: String,
            panel: Option<Panel>,
        },
        Open(Panel),
    }
    let panel = match serde_json::from_str(payload)? {
        Operation::Open(panel) => panel,
        Operation::Change {
            operation,
            unit,
            panel,
        } => {
            let lane = {
                let forms = ctx.forms.lock().unwrap();
                ensure!(
                    forms.python_form(&unit, token),
                    "form expired or belongs to another module"
                );
                forms.callback_lock(&unit)?
            };
            // Commands already hold the module lock. Never block a callback holding the lane.
            let _guard = lane.try_lock().context("form is being edited")?;
            match operation.as_str() {
                "edit" => {
                    let screen = panel.context("missing panel")?.screen(token)?;
                    if ctx.forms.lock().unwrap().inline_id(&unit).is_none() {
                        crate::config_ui::wait_inline_id(ctx, &unit).await?;
                    }
                    crate::config_ui::edit_unit_locked(ctx, &unit, screen).await?;
                }
                "delete" | "unload" => {
                    if operation == "delete" {
                        let (chat, id) = ctx
                            .forms
                            .lock()
                            .unwrap()
                            .destination(&unit)
                            .context("form message unavailable")?;
                        let peer = grammers_session::types::PeerId::from_bot_api_dialog_id(chat)
                            .context("invalid chat")?;
                        ctx.client
                            .delete_messages(peer.to_ambient_ref(), &[id])
                            .await?;
                    }
                    ctx.forms.lock().unwrap().remove(&unit);
                }
                _ => anyhow::bail!("unknown form operation"),
            }
            return Ok(unit);
        }
    };
    let hook = panel.on_unload;
    let screen = panel.screen(token)?;
    let bot = ctx
        .bot
        .read()
        .await
        .clone()
        .context("inline bot disconnected")?;
    let id = bot.form_with_allow(ctx, m, screen, vec![]).await?;
    let mut forms = ctx.forms.lock().unwrap();
    forms.bind_module(&id, &name)?;
    if hook {
        forms.python_hooks.insert(id.clone(), token);
    }
    Ok(id)
}

pub(crate) async fn cleanup(ctx: &Context) {
    let _guard = ctx.events.lock().await;
    let expired = ctx.forms.lock().unwrap().expired_hooks();
    for (unit, token) in expired {
        if ctx
            .modules
            .lock()
            .unwrap()
            .python
            .values()
            .any(|p| p.token == token)
            && let Err(error) = super::plugins::call(ctx, "inline_unload", token, &unit, None).await
        {
            tracing::warn!(%error,"Python form cleanup failed");
        }
        ctx.forms.lock().unwrap().python_hooks.remove(&unit);
    }
}

#[derive(Deserialize)]
struct Outcome {
    edit: Option<Panel>,
    answer: Option<crate::bot_requests::CallbackAnswer>,
    close: Option<String>,
}

pub(crate) enum Effect {
    Edit(Box<Screen>),
    Close,
    Done,
}

pub(crate) async fn callback(
    ctx: &Context,
    q: &CallbackQuery,
    unit: &str,
    token: u64,
    handle: u64,
) -> Result<Effect> {
    ensure!(
        ctx.modules
            .lock()
            .unwrap()
            .python
            .values()
            .any(|p| p.token == token),
        "module unloaded"
    );
    let query = crate::botapi::callback_from_native(q)?;
    let query_id = query.id.parse()?;
    let payload = serde_json::to_string(&(unit, handle, query))?;
    let output = super::plugins::call(ctx, "callback", token, &payload, None).await?;
    let result: Outcome = serde_json::from_str(&output)?;
    let effect = match result.close.as_deref() {
        Some("delete") => return Ok(Effect::Close),
        Some("unload") => {
            ctx.forms.lock().unwrap().remove(unit);
            Effect::Done
        }
        _ => match result.edit {
            Some(panel) => Effect::Edit(Box::new(panel.screen(token)?)),
            None => Effect::Done,
        },
    };
    if let Some(answer) = result.answer {
        let bot = ctx
            .bot
            .read()
            .await
            .clone()
            .context("inline bot disconnected")?;
        bot.bot
            .answer_callback_query_with_options(query_id, &answer)
            .await?;
    } else {
        q.answer().send().await?;
    }
    Ok(effect)
}

#[derive(Deserialize)]
struct Answer {
    id: Option<String>,
    title: String,
    description: Option<String>,
    thumb: Option<String>,
    panel: Panel,
}

fn render_answer(
    ctx: &Context,
    token: u64,
    module: &str,
    cmd: &str,
    user: i64,
    answer: Answer,
    units: &mut Vec<String>,
) -> Result<tl::enums::InputBotInlineResult> {
    let screen = answer.panel.screen(token)?;
    let mut result = if screen.buttons.is_empty() && screen.rich_buttons.is_empty() {
        let result_id = answer
            .id
            .unwrap_or_else(|| crate::web::random_token()[..24].to_owned());
        crate::media::inline_result(
            &result_id,
            &answer.title,
            crate::emoji::input(&screen.text).link_preview(false),
            screen.media.as_ref(),
            screen.rich_html.as_deref(),
        )?
    } else {
        let mut forms = ctx.forms.lock().unwrap();
        let (id, _) = forms.create(screen, user, crate::security::owners(&ctx.db, ctx.owner))?;
        units.push(id.clone());
        forms.bind_module(&id, module)?;
        forms.bind_inline_command(&id, cmd)?;
        forms.inline_result(&id)?
    };
    match &mut result {
        tl::enums::InputBotInlineResult::Result(item) => {
            item.title = Some(answer.title);
            item.description = answer.description;
            if let Some(url) = answer.thumb {
                ensure!(
                    reqwest::Url::parse(&url)?.scheme() == "https",
                    "thumbnail requires HTTPS"
                );
                item.thumb = Some(
                    tl::types::InputWebDocument {
                        url,
                        size: 0,
                        mime_type: "image/jpeg".into(),
                        attributes: vec![],
                    }
                    .into(),
                );
            }
        }
        tl::enums::InputBotInlineResult::Document(item) => {
            item.title = Some(answer.title);
            item.description = answer.description;
        }
        _ => {}
    }
    Ok(result)
}

pub(crate) async fn query(ctx: &Context, q: &InlineQuery, cmd: &str) -> Result<bool> {
    let handler = || {
        ctx.modules
            .lock()
            .unwrap()
            .python
            .values()
            .find(|p| p.inline_handlers.contains_key(cmd))
            .map(|p| (p.token, p.manifest.name.clone()))
    };
    let Some((token, name)) = handler() else {
        return Ok(false);
    };
    let _guard = ctx.events.lock().await;
    ensure!(
        handler().is_some_and(|p| p.0 == token),
        "inline handler replaced"
    );
    let tl::enums::Update::BotInlineQuery(raw) = &q.raw else {
        anyhow::bail!("invalid inline query")
    };
    let user = q
        .sender()
        .and_then(|u| crate::botapi::User::from_tl(&u.raw))
        .unwrap_or_else(|| crate::botapi::User {
            id: raw.user_id,
            ..Default::default()
        });
    let data = crate::botapi::InlineQuery::from_tl(raw, user)?;
    let payload = serde_json::to_string(&(cmd, data))?;
    let output = super::plugins::call(ctx, "inline_query", token, &payload, None).await?;
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Response {
        Simple(Vec<Answer>),
        Configured {
            results: Vec<Answer>,
            options: crate::bot_requests::InlineAnswer,
        },
    }
    let (results, mut options) = match serde_json::from_str(&output)? {
        Response::Simple(items) => (
            items,
            crate::bot_requests::InlineAnswer {
                cache_time: 0,
                is_personal: true,
                ..Default::default()
            },
        ),
        Response::Configured { results, options } => (results, options),
    };
    ensure!(results.len() <= 50, "too many inline results");
    let mut ids = std::collections::HashSet::new();
    for answer in &results {
        if let Some(id) = &answer.id {
            ensure!(ids.insert(id), "duplicate inline result ID");
        }
    }
    let mut units = vec![];
    let result = async {
        let items = results
            .into_iter()
            .map(|item| render_answer(ctx, token, &name, cmd, raw.user_id, item, &mut units))
            .collect::<Result<Vec<_>>>()?;
        // An interactive result points at state belonging to this user and module revision.
        if !units.is_empty() {
            options.is_personal = true;
            options.cache_time = 0;
        }
        let request = options.request_with_items(raw.query_id, items)?;
        let bot = ctx
            .bot
            .read()
            .await
            .clone()
            .context("inline bot disconnected")?;
        bot.bot.client.invoke(&request).await?;
        Ok::<_, anyhow::Error>(())
    }
    .await;
    if let Err(err) = result {
        let mut forms = ctx.forms.lock().unwrap();
        for unit in units {
            forms.remove(&unit);
        }
        return Err(err);
    }
    Ok(true)
}

// Consume opaque input queries before forwarding bot updates to external modules.
pub(crate) async fn input(ctx: &Context, update: &Update) -> Result<bool> {
    let (query, user, chosen) = match update.raw() {
        tl::enums::Update::BotInlineQuery(q) => (q.query.as_str(), q.user_id, None),
        tl::enums::Update::BotInlineSend(s) => (s.query.as_str(), s.user_id, Some(s)),
        _ => return Ok(false),
    };
    if !query.starts_with("pyi:") {
        if let Some(sent) = chosen
            && let Some(id) = &sent.msg_id
            && let Some(cmd) = query.split_whitespace().next()
        {
            ctx.forms.lock().unwrap().bind_chosen(
                &sent.id,
                user,
                &cmd.to_lowercase(),
                crate::file_id::encode_inline_id(id),
            );
        }
        return Ok(false);
    }
    let (key, value) = query.split_once(' ').unwrap_or((query, ""));
    let click = ctx.forms.lock().unwrap().click(key, user);
    let value = value.trim_start();
    let allowed = if let Ok(ref c) = click {
        matches!(c.action, Action::PythonInput { .. })
            && crate::inline::check_click(ctx, c, user).await.is_ok()
    } else {
        false
    };
    if let Update::InlineQuery(q) = update {
        let mut items = vec![];
        if allowed
            && let Ok(crate::forms::Click {
                action: Action::PythonInput { prompt, .. },
                ..
            }) = click
        {
            let body = if user == ctx.owner {
                "🔄 <b>Transferring value to userbot...</b>\n<i>This message will be deleted automatically</i>"
            } else {
                "🔄 <b>Transferring value to userbot...</b>"
            };
            items.push(
                Article::new(prompt, InputMessage::new().html(body).link_preview(false)).id(key),
            );
        }
        q.answer(items).private().cache_time(0).send().await?;
        return Ok(true);
    }
    let Some(sent) = chosen.filter(|s| allowed && s.id == key) else {
        return Ok(true);
    };
    let unit = click?.unit;
    let lane = ctx.forms.lock().unwrap().callback_lock(&unit)?;
    let _lane = lane.lock().await;
    let _guard = ctx.events.lock().await;
    let click = ctx.forms.lock().unwrap().click(key, user)?;
    let Action::PythonInput { token, handle, .. } = click.action else {
        return Ok(true);
    };
    ensure!(
        ctx.modules
            .lock()
            .unwrap()
            .python
            .values()
            .any(|p| p.token == token),
        "module unloaded"
    );
    let inline_id = ctx
        .forms
        .lock()
        .unwrap()
        .inline_id(&unit)
        .context("form has no inline id")?;
    let data = serde_json::json!({"id":sent.id,"from_user":{"id":user},"value":value,"inline_message_id":inline_id});
    let payload = serde_json::to_string(&(&unit, handle, data))?;
    let output = super::plugins::call(ctx, "callback", token, &payload, None).await?;
    let outcome: Outcome = serde_json::from_str(&output)?;
    if let Some(close) = outcome.close {
        if close == "delete" {
            let bot = ctx
                .bot
                .read()
                .await
                .clone()
                .context("inline bot disconnected")?;
            bot.bot
                .edit_inline_message(
                    &inline_id,
                    InputMessage::new()
                        .text("✕")
                        .reply_markup(grammers_client::message::ReplyMarkup::from_buttons(&[])),
                    None,
                    None,
                )
                .await?;
        }
        ctx.forms.lock().unwrap().remove(&unit);
    } else if let Some(panel) = outcome.edit {
        crate::config_ui::edit_unit_locked(ctx, &unit, panel.screen(token)?).await?;
    }
    Ok(true)
}

#[cfg(test)]
pub(super) async fn test_inline(ctx: &Context, token: u64) -> Result<()> {
    use serde_json::json;
    let payload =
        json!(["greet",{"id":"7","from_user":{"id":ctx.owner},"query":"greet Hello","offset":""}]);
    let raw = super::plugins::call(ctx, "inline_query", token, &payload.to_string(), None).await?;
    let mut answers: Vec<Answer> = serde_json::from_str(&raw)?;
    let mut units = vec![];
    let result = render_answer(
        ctx,
        token,
        "Sample",
        "greet",
        ctx.owner,
        answers.pop().unwrap(),
        &mut units,
    )?;
    let tl::enums::InputBotInlineResult::Result(item) = result else {
        anyhow::bail!("missing article")
    };
    assert_eq!(item.title.as_deref(), Some("Greet"));
    let unit = &units[0];
    let handle = ctx.forms.lock().unwrap().python_handles(token)[0];
    let payload = json!([unit,handle,{"id":"8","from_user":{"id":ctx.owner},"data":"f:opaque"}]);
    let raw = super::plugins::call(ctx, "callback", token, &payload.to_string(), None).await?;
    let effect: Outcome = serde_json::from_str(&raw)?;
    let screen = effect.edit.unwrap().screen(token)?;
    let Some(Action::PythonInput { handle, .. }) = screen.buttons[0][0].action else {
        anyhow::bail!("missing input")
    };
    {
        let mut forms = ctx.forms.lock().unwrap();
        forms.replace(unit, screen)?;
        assert!(forms.rich_source(unit).unwrap().contains("f:"));
        assert!(forms.plain_fallback(unit));
        forms.render(unit, 0)?;
        assert_eq!(forms.python_handles(token).len(), 2);
    }
    let payload = json!([unit,handle,{"id":"9","from_user":{"id":ctx.owner},"value":"42"}]);
    let raw = super::plugins::call(ctx, "callback", token, &payload.to_string(), None).await?;
    let effect: Outcome = serde_json::from_str(&raw)?;
    assert_eq!(effect.edit.unwrap().screen(token)?.text, "Got 42");
    ctx.forms.lock().unwrap().remove(unit);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn screen_routes_only_revision_bound_handlers() -> Result<()> {
        let mut data = json!({
            "text":"Counter", "pages":[], "ttl_seconds":90, "gallery":[], "close_button":false,
            "buttons":[[{"text":"+","kind":"callback","handle":45,"force_me":true,
                "appearance":{"style":"primary","emoji_id":null}}]]
        });
        let screen = serde_json::from_value::<Panel>(data.clone())?.screen(17)?;
        let mut forms = crate::forms::Forms::default();
        let (id, _) = forms.create(screen, 1, vec![])?;
        forms.bind_module(&id, "Counter")?;
        forms.inline_result(&id)?;
        assert_eq!(forms.python_handles(17), [45]);
        assert!(forms.python_handles(18).is_empty());
        forms.invalidate_module("Counter");
        assert!(forms.python_handles(17).is_empty());
        data["buttons"][0][0]["kind"] = json!("restart");
        assert!(serde_json::from_value::<Panel>(data).is_err());
        assert!(
            serde_json::from_value::<Action>(json!({"type":"python","token":17,"handle":45}))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn gallery_preserves_caption_pages() -> Result<()> {
        let data = json!({"text":"first", "pages":["first","second"], "ttl_seconds":90,
            "gallery":[{"kind":"photo","source":{"type":"url","url":"https://example.org/a.jpg"}},
                       {"kind":"photo","source":{"type":"url","url":"https://example.org/b.jpg"}}],
            "close_button":true,"buttons":[]});
        let screen = serde_json::from_value::<Panel>(data)?.screen(1)?;
        let mut forms = crate::forms::Forms::default();
        let (id, _) = forms.create(screen, 1, vec![])?;
        forms.render(&id, 1)?;
        let media = forms.media(&id).unwrap();
        assert!(matches!(media.source,crate::media::Source::Url{url} if url.ends_with("/b.jpg")));
        Ok(())
    }
}
