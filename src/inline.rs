use crate::{commands::Context, security, telegram::Connection};
use anyhow::{Context as _, Result};
use grammers_client::{
    message::{InputMessage, ReplyMarkup},
    update::{Article, Update},
};
use std::{sync::Arc, time::Duration};
#[derive(Clone)]
pub struct BotHandle {
    pub bot: crate::bot::Bot,
}
impl BotHandle {
    pub async fn form(
        &self,
        context: &Context,
        message: &grammers_client::message::Message,
        screen: crate::forms::Screen,
    ) -> Result<()> {
        self.form_with_allow(context, message, screen, vec![])
            .await
            .map(|_| ())
    }
    pub(crate) async fn form_with_allow(
        &self,
        context: &Context,
        message: &grammers_client::message::Message,
        screen: crate::forms::Screen,
        extra_allow: Vec<i64>,
    ) -> Result<String> {
        let owner = message
            .sender_id()
            .map(|s| s.bare_id_unchecked())
            .unwrap_or(context.owner);
        let mut allow = security::owners(&context.db, context.owner);
        allow.extend(extra_allow);
        let (id, _body) = context.forms.lock().unwrap().create(screen, owner, allow)?;
        if let crate::dispatcher::Parsed::Command { name, args } = crate::dispatcher::parse(
            message.text(),
            &context.db.prefix_for(Some(owner), context.owner),
            context.username.as_deref(),
            message.outgoing(),
        ) {
            let aliases =
                serde_json::from_value(context.db.get("Settings", "aliases")).unwrap_or_default();
            if let Ok((name, _)) = crate::dispatcher::resolve(&name, &args, &aliases) {
                let module = context.modules.lock().unwrap().command(&name);
                let module_name = module.as_ref().map(|(p, _)| p.manifest.name.clone());
                let permission = module
                    .map(|(_, c)| c.permission)
                    .unwrap_or_else(|| context.permission(&name));
                #[cfg(feature = "python")]
                let (module_name, permission) = context
                    .modules
                    .lock()
                    .unwrap()
                    .python_module(&name)
                    .map(|(name, permission, _)| (Some(name), permission))
                    .unwrap_or((module_name, permission));
                context.forms.lock().unwrap().set_gate(
                    &id,
                    crate::forms::Gate {
                        message: message.clone(),
                        command: name,
                        module: module_name,
                        permission,
                    },
                )?;
            }
        }
        // Owner starts an inline query; its update must be handled concurrently by the bot loop.
        let bot = context
            .client
            .resolve_username(&self.bot.username)
            .await?
            .context("inline bot not found")?
            .to_ref()
            .await
            .map_err(anyhow::Error::from_boxed)?
            .context("bot peer missing")?;
        let result = async {
            loop {
                let outcome = async {
                    let peer = crate::telegram::peer(message).await?;
                    let results = context
                        .client
                        .invoke(
                            &grammers_client::tl::functions::messages::GetInlineBotResults {
                                bot: bot.into(),
                                peer: peer.into(),
                                geo_point: None,
                                query: format!("unit:{id}"),
                                offset: String::new(),
                            },
                        )
                        .await?;
                    let grammers_client::tl::enums::messages::BotResults::Results(results) =
                        results;
                    let result = results
                        .results
                        .first()
                        .context("inline form returned no result")?;
                    let result_id = match result {
                        grammers_client::tl::enums::BotInlineResult::Result(r) => r.id.clone(),
                        grammers_client::tl::enums::BotInlineResult::BotInlineMediaResult(r) => {
                            r.id.clone()
                        }
                    };
                    let random_id = rand::random();
                    let sent = context
                        .client
                        .invoke(
                            &grammers_client::tl::functions::messages::SendInlineBotResult {
                                silent: false,
                                background: false,
                                clear_draft: false,
                                hide_via: false,
                                peer: peer.into(),
                                reply_to: Some(
                                    grammers_client::tl::types::InputReplyToMessage {
                                        reply_to_msg_id: message.id(),
                                        top_msg_id: crate::telegram::topic(message),
                                        reply_to_peer_id: None,
                                        quote_text: None,
                                        quote_entities: None,
                                        quote_offset: None,
                                        monoforum_peer_id: None,
                                        todo_item_id: None,
                                        poll_option: None,
                                    }
                                    .into(),
                                ),
                                random_id,
                                query_id: results.query_id,
                                id: result_id,
                                schedule_date: None,
                                send_as: None,
                                quick_reply_shortcut: None,
                                allow_paid_stars: None,
                            },
                        )
                        .await?;
                    // Do not bind an unrelated message carried by the same Updates envelope.
                    if let Ok(sent) = crate::bot_response::sent(&sent, peer, random_id, "", None) {
                        context.forms.lock().unwrap().bind_message(
                            &id,
                            sent.chat_id,
                            sent.message_id,
                        );
                    }
                    Ok::<_, anyhow::Error>(())
                }
                .await;
                // The bot answers on another worker. Preserve its actual rich rejection
                // instead of reducing it to an empty-result error on the user account.
                let outcome =
                    if let Some(error) = context.forms.lock().unwrap().take_delivery_error(&id) {
                        Err(anyhow::Error::new(error))
                    } else {
                        outcome
                    };
                match outcome {
                    Ok(()) => break,
                    Err(ref e)
                        if crate::rich_html::rejected(e)
                            && context.forms.lock().unwrap().retry_screen(&id) =>
                    {
                        tracing::warn!(error=%crate::output::censor(e.to_string(), &context.secrets), "Telegram rejected rich form; retrying delivery");
                        continue;
                    }
                    Err(e) => return Err(e),
                }
            }
            Ok::<_, anyhow::Error>(())
        };
        match tokio::time::timeout(Duration::from_secs(15), result).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                context.forms.lock().unwrap().remove(&id);
                return Err(e);
            }
            Err(_) => {
                let mut forms = context.forms.lock().unwrap();
                let error = forms.take_delivery_error(&id);
                forms.remove(&id);
                if let Some(error) = error {
                    return Err(error.into());
                }
                anyhow::bail!("inline form timed out");
            }
        }
        if message.outgoing() && context.forms.lock().unwrap().configuration(&id) {
            // Config/settings replace the owner's command, as the original form does.
            let _ = message.delete().await;
        }
        Ok(id)
    }
}

async fn edit_menu(
    context: &Context,
    q: &grammers_client::update::CallbackQuery,
    screen: crate::forms::Screen,
) -> Result<()> {
    let bot = context
        .bot
        .read()
        .await
        .clone()
        .context("inline bot disconnected")?;
    let (unit, mut body) = context.forms.lock().unwrap().create(
        screen,
        q.sender_id().bare_id_unchecked(),
        vec![context.owner],
    )?;
    loop {
        let rich = context.forms.lock().unwrap().rich_source(&unit);
        let result = if rich.is_some() {
            bot.bot.edit_callback_rich(q, body, rich).await
        } else {
            bot.bot.edit_callback(q, body).await
        };
        match result {
            Ok(_) => return Ok(()),
            Err(error)
                if crate::rich_html::rejected_api(&error)
                    && context.forms.lock().unwrap().retry_screen(&unit) =>
            {
                body = context.forms.lock().unwrap().render(&unit, 0)?;
            }
            Err(error) => {
                context.forms.lock().unwrap().remove(&unit);
                return Err(error.into());
            }
        }
    }
}
pub async fn run(
    connection: Connection,
    context: Arc<Context>,
    token: String,
    hash: String,
) -> Result<()> {
    let result = run_inner(connection, context.clone(), token, hash).await;
    *context.bot.write().await = None;
    result
}
async fn run_inner(
    mut connection: Connection,
    context: Arc<Context>,
    token: String,
    hash: String,
) -> Result<()> {
    if !connection.client.is_authorized().await? {
        tokio::time::timeout(
            Duration::from_secs(30),
            connection.client.bot_sign_in(&token, &hash),
        )
        .await??;
    }
    let me = connection.client.get_me().await?;
    let expected = token
        .split(':')
        .next()
        .and_then(|s| s.parse::<i64>().ok())
        .context("invalid bot token")?;
    anyhow::ensure!(
        me.id().bare_id_unchecked() == expected,
        "bot session belongs to another bot; use a different account slot or remove its session after stopping"
    );
    connection.session.flush()?;
    *context.bot.write().await = Some(BotHandle {
        bot: crate::bot::Bot {
            client: connection.client.clone(),
            id: expected,
            username: me.username().context("bot username missing")?.into(),
            session: Some(connection.handle.session.clone()),
        },
    });
    tracing::info!(
        bot = me.username().unwrap_or("unknown"),
        "inline bot connected over MTProto"
    );
    if let Some(bot) = context.bot.read().await.clone() {
        let greet = async {
            let peer = context
                .client
                .resolve_username(&bot.bot.username)
                .await?
                .context("inline bot not found")?
                .to_ref()
                .await
                .map_err(anyhow::Error::from_boxed)?
                .context("bot peer missing")?;
            let init = context
                .client
                .send_message(peer, "/start ataraxia init")
                .await?;
            let _ = init.delete().await;
            crate::presentation::greet(&context, &bot.bot).await
        };
        if !matches!(
            tokio::time::timeout(Duration::from_secs(30), greet).await,
            Ok(Ok(()))
        ) {
            tracing::warn!("quickstart message deferred");
        }
        if !matches!(
            tokio::time::timeout(
                Duration::from_secs(30),
                crate::presentation::offer_backups(&context, &bot.bot)
            )
            .await,
            Ok(Ok(()))
        ) {
            tracing::warn!("backup frequency prompt deferred");
        }
    }
    if let Err(error) = crate::update_flow::complete_for(&context, true).await {
        tracing::warn!(error=%error,"restart report deferred");
    }
    let mut updates = connection
        .client
        .stream_updates(connection.updates.take().unwrap(), Default::default())
        .await
        .map_err(anyhow::Error::from_boxed)?;
    let mut flush = tokio::time::interval(Duration::from_secs(5));
    let mut handlers = crate::work_queue::WorkQueue::new("inline", 32, 256, &context.stop);
    let mut delivery = crate::work_queue::WorkQueue::new("inline-delivery", 4, 64, &context.stop);
    let run_result = async {
    loop {
        tokio::select! {
            _=context.stop.cancelled()=>break,
            _=flush.tick()=>{connection.session.flush()?;context.forms.lock().unwrap().clean();},
            update=updates.next()=>{
                let update=update?;
                let ctx=context.clone();
                if is_delivery_update(&update) {
                    delivery.try_submit(async move {if handle_delivery(&ctx,&update).await.is_err(){tracing::warn!("inline delivery failed");}})?;
                } else {
                    handlers.try_submit(async move {if let Err(e)=handle(&ctx,update).await {tracing::warn!(error=%crate::output::censor(e.to_string(),&ctx.secrets),"inline handler failed");}})?;
                }
            }
        }
    }
    Ok::<_,anyhow::Error>(())
    }.await;
    delivery.shutdown().await;
    handlers.shutdown().await;
    *context.bot.write().await = None;
    let sync_result = updates
        .sync_update_state()
        .await
        .map_err(anyhow::Error::from_boxed);
    drop(updates);
    let close_result = connection.close().await;
    run_result.and(sync_result).and(close_result)
}
fn is_delivery_update(update: &Update) -> bool {
    is_delivery_raw(update.raw())
}
fn is_delivery_raw(update: &grammers_client::tl::enums::Update) -> bool {
    use grammers_client::tl::enums::Update as Raw;
    match update {
        Raw::BotInlineQuery(query) => query.query.starts_with("unit:"),
        Raw::BotInlineSend(sent) => sent.query.starts_with("unit:"),
        _ => false,
    }
}
/// Only form transport, never callbacks/module hooks/config changes, can use
/// reserved workers. Every query still verifies the current owner allow-list.
async fn handle_delivery(context: &Context, update: &Update) -> Result<bool> {
    if let Update::InlineQuery(query) = update
        && let Some(unit) = query.text().strip_prefix("unit:")
    {
        let owners = security::owners(&context.db, context.owner);
        let authorized = owners.contains(&query.sender_id().bare_id_unchecked());
        let mut results = if authorized {
            let result = context.forms.lock().unwrap().inline_result(unit);
            match result {
                Ok(result) => vec![result],
                Err(error) => {
                    context.forms.lock().unwrap().record_delivery_error(
                        unit,
                        crate::botapi::ApiError::from_error("answerInlineQuery", error),
                    );
                    vec![]
                }
            }
        } else {
            vec![]
        };
        if authorized {
            let before = results.first().cloned();
            for result in &mut results {
                if let grammers_client::tl::enums::InputBotInlineResult::Result(article) = result
                    && let grammers_client::tl::enums::InputBotInlineMessage::RichMessage(message) =
                        &mut article.send_message
                {
                    let bot = context
                        .bot
                        .read()
                        .await
                        .clone()
                        .context("inline bot unavailable")?;
                    if let Err(error) = crate::rich_media::prepare_screen(
                        &bot.bot.client,
                        &mut message.rich_message,
                    )
                    .await
                    {
                        context.forms.lock().unwrap().record_delivery_error(
                            unit,
                            crate::botapi::ApiError::from_error("prepareRichMedia", error),
                        );
                        query
                            .answer(Vec::<grammers_client::tl::enums::InputBotInlineResult>::new())
                            .private()
                            .cache_time(0)
                            .send()
                            .await?;
                        return Ok(true);
                    }
                }
            }
            if let (Some(before), Some(after)) = (before, results.first()) {
                context
                    .forms
                    .lock()
                    .unwrap()
                    .cache_prepared_result(unit, &before, after.clone());
            }
        }
        loop {
            match query
                .answer(results.clone())
                .private()
                .cache_time(0)
                .send()
                .await
            {
                Ok(()) => break,
                Err(error) => {
                    let error = anyhow::Error::from(error);
                    if authorized
                        && crate::rich_html::rejected(&error)
                        && context.forms.lock().unwrap().retry_screen(unit)
                    {
                        tracing::warn!(error=%crate::output::censor(error.to_string(), &context.secrets),"Telegram rejected rich inline answer; retrying delivery");
                        results = vec![context.forms.lock().unwrap().inline_result(unit)?];
                        continue;
                    }
                    if authorized {
                        context.forms.lock().unwrap().record_delivery_error(
                            unit,
                            crate::botapi::ApiError::from_error("answerInlineQuery", error),
                        );
                    }
                    anyhow::bail!("inline answer failed; original error retained on form");
                }
            }
        }
        return Ok(true);
    }
    if matches!(update.raw(),grammers_client::tl::enums::Update::BotInlineSend(sent) if sent.query.starts_with("unit:"))
    {
        let _ = crate::config_ui::handle_bot_update(context, update).await?;
        // Forged/unrecognized unit acks must not reach module watchers either.
        return Ok(true);
    }
    Ok(false)
}
pub(crate) async fn check_click(
    context: &Context,
    click: &crate::forms::Click,
    user: i64,
) -> Result<()> {
    if !security::owners(&context.db, context.owner).contains(&user) {
        #[cfg(feature = "python")]
        if let Some(granted) = click.python_override {
            anyhow::ensure!(granted, "button is not authorized for this user");
            return Ok(());
        }
        let gate = context.forms.lock().unwrap().gate(&click.unit);
        let inline_command = context.forms.lock().unwrap().inline_command(&click.unit);
        anyhow::ensure!(
            gate.is_some()
                || inline_command.as_ref().is_some_and(|command| {
                    crate::security_commands::inline_allowed(
                        &context.db,
                        context.owner,
                        user,
                        command,
                    )
                })
                || inline_command.is_none()
                    && matches!(
                        &click.action,
                        crate::forms::Action::HelpNavigate { .. }
                            | crate::forms::Action::Help { .. }
                            | crate::forms::Action::Close
                            | crate::forms::Action::Page { .. }
                    )
                    && crate::security_commands::inline_allowed(
                        &context.db,
                        context.owner,
                        user,
                        "help"
                    ),
            "delegated form has no originating permission gate"
        );
        if let Some(gate) = gate {
            anyhow::ensure!(
                gate.message
                    .sender_id()
                    .is_some_and(|id| id.bare_id_unchecked() == user)
                    && context
                        .access
                        .check(
                            &context.client,
                            &context.db,
                            context.owner,
                            &gate.message,
                            &gate.command,
                            gate.module.as_deref(),
                            context.permission_with_default(&gate.command, gate.permission)
                        )
                        .await?,
                "form command access revoked"
            );
        }
    }
    Ok(())
}

async fn handle(context: &Context, update: Update) -> Result<()> {
    if handle_delivery(context, &update).await? {
        return Ok(());
    }
    // Consume login inputs before module/native watchers: never expose codes or passwords.
    if crate::accounts::handle_update(context, &update).await? {
        return Ok(());
    }
    #[cfg(feature = "python")]
    if crate::python::inline::input(context, &update).await? {
        return Ok(());
    }
    if crate::config_ui::handle_bot_update(context, &update).await? {
        return Ok(());
    }
    if let Update::CallbackQuery(query) = &update
        && let Some(value) = std::str::from_utf8(query.data())
            .ok()
            .and_then(|d| d.strip_prefix(crate::presentation::BACKUP_CALLBACK))
    {
        let english = context.db.language().starts_with("en");
        if let grammers_client::tl::enums::Update::BotCallbackQuery(raw) = &query.raw
            && query.sender_id().bare_id_unchecked() == context.owner
            && query.peer_id().bot_api_dialog_id_unchecked() == context.owner
            && let Some(hours) = crate::presentation::backup_hours(value)
            && crate::control_ui::save_backup_period(&context.db, hours, Some(raw.msg_id))?
        {
            let text = crate::original::message(
                english,
                "ataraxia_backup",
                if hours == 0 { "never_bot" } else { "saved_bot" },
                &[],
                &[("prefix", context.db.prefix())],
            );
            query.answer().alert(text).send().await?;
            if let Some(bot) = context.bot.read().await.clone() {
                bot.bot
                    .delete_message(query.peer_id().to_ambient_ref(), raw.msg_id)
                    .await?;
            }
        } else {
            query
                .answer()
                .alert(crate::original::text(english, "$inline", "button403"))
                .send()
                .await?;
        }
        return Ok(());
    }
    if let Update::CallbackQuery(query) = &update
        && let Some(lang) = std::str::from_utf8(query.data())
            .ok()
            .and_then(|d| d.strip_prefix("ataraxia/lang/"))
    {
        if security::owners(&context.db, context.owner)
            .contains(&query.sender_id().bare_id_unchecked())
            && matches!(lang, "en" | "ru")
        {
            context.db.set("atarustia.translations", "lang", lang)?;
            query
                .answer()
                .text(crate::original::text(
                    lang == "en",
                    "quickstart",
                    "language_saved",
                ))
                .send()
                .await?;
            let body = crate::presentation::quickstart(
                lang == "en",
                context
                    .db
                    .get("RustRuntime", "premium")
                    .as_bool()
                    .unwrap_or(false),
            )?;
            if let Some(bot) = context.bot.read().await.clone() {
                bot.bot.edit_callback(query, body).await?;
            }
        } else {
            query
                .answer()
                .alert(crate::original::text(
                    context.db.language().starts_with("en"),
                    "$inline",
                    "button403",
                ))
                .send()
                .await?;
        }
        return Ok(());
    }
    if let Update::CallbackQuery(query) = &update
        && let Some(token) = std::str::from_utf8(query.data())
            .ok()
            .and_then(|data| data.strip_prefix("authorize_web_"))
    {
        let owner = security::owners(&context.db, context.owner)
            .contains(&query.sender_id().bare_id_unchecked());
        if owner && let Some(web) = &context.web {
            web.confirm(token);
            query.answer().send().await?;
        } else {
            query.answer().alert("403").send().await?;
        }
        return Ok(());
    }
    for module in context.native.list() {
        if let Err(e) = module.update(&context.services(), &update).await {
            tracing::warn!(module=module.name(),error=%e,"native bot event failed");
        }
    }
    let owners = security::owners(&context.db, context.owner);
    let bot_id = context
        .bot
        .read()
        .await
        .as_ref()
        .map(|b| b.bot.id)
        .unwrap_or(0);
    if let Some(event) =
        crate::bot_events::from_update(&update, bot_id).filter(|event| event.name != "bot_message")
    {
        let data = event.data;
        let mut event = crate::modules::Event {
            text: data
                .get("text")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .into(),
            chat: event.chat.unwrap_or(context.owner),
            sender: event.sender,
            outgoing: false,
            command: false,
            edited: event.name.starts_with("edited_"),
            id: event.message_id.unwrap_or(0),
            kind: event.name,
            data,
            ..Default::default()
        };
        if let Ok(converted) = serde_json::from_value::<crate::botapi::Message>(event.data.clone())
        {
            event.enrich_from_botapi(&converted);
        }
        context.handle_event(event).await?;
    }
    if let Update::NewMessage(message) = &update {
        if let Some(reply) = message.reply_to_message_id() {
            let chat = message.peer_id().bot_api_dialog_id_unchecked();
            let user = message
                .sender_id()
                .map(|s| s.bare_id_unchecked())
                .unwrap_or(0);
            let prompt = context.forms.lock().unwrap().take_input(chat, reply, user);
            if let Some(prompt) = prompt {
                anyhow::ensure!(owners.contains(&user), "configuration permission revoked");
                if message.text() == "/cancel" {
                    message.reply("Cancelled").await?;
                    return Ok(());
                }
                let value = serde_json::from_str(message.text())
                    .unwrap_or_else(|_| serde_json::Value::String(message.text().into()));
                match crate::screens::set_config(context, &prompt.module, &prompt.key, value) {
                    Ok(()) => {
                        message.reply(context.tr("saved", &[])).await?;
                    }
                    Err(e) => {
                        message
                            .reply(format!(
                                "Invalid value: {}. Press the edit button again to retry.",
                                crate::output::error_message(&e.to_string(), &context.secrets)
                            ))
                            .await?;
                    }
                }
                crate::module_lifecycle::config_changes(context).await;
                if let Ok(screen) =
                    crate::screens::config_for_unit(context, &prompt.module, &prompt.unit)
                {
                    let body = context.forms.lock().unwrap().replace(&prompt.unit, screen);
                    if let Ok(body) = body {
                        message.respond(body).await?;
                    }
                }
                let _ = message.delete().await;
                return Ok(());
            }
        }
        let converted = crate::botapi::Message::from_native(message);
        let mut event = crate::modules::Event {
            text: message.text().into(),
            chat: message.peer_id().bot_api_dialog_id_unchecked(),
            sender: message
                .sender_id()
                .filter(|s| s.kind() == grammers_session::types::PeerKind::User)
                .map(|s| s.bare_id_unchecked()),
            outgoing: message.outgoing(),
            command: message.text().starts_with('/'),
            edited: false,
            id: message.id(),
            kind: "bot_message".into(),
            data: serde_json::to_value(&converted)?,
            ..Default::default()
        };
        event.enrich_from_botapi(&converted);
        if !matches!(
            message.peer(),
            Some(grammers_client::peer::Peer::Channel(_))
        ) && let Err(e) = context.handle_event(event).await
        {
            tracing::warn!(error=%e,"bot watcher failed");
        }
    }
    match update {
        Update::NewMessage(m) if !m.outgoing() => {
            if m.text() == "/start" {
                let bot = context
                    .bot
                    .read()
                    .await
                    .clone()
                    .context("inline bot unavailable")?;
                let bytes = include_bytes!("../assets/ataraxia.png").to_vec();
                let media = crate::media::Media {
                    kind: crate::file_id::FileKind::Photo,
                    source: crate::media::Source::Bytes {
                        name: "ataraxia.png".into(),
                        data: bytes,
                    },
                    ..Default::default()
                };
                bot.bot
                    .send_media(
                        crate::telegram::peer(&m).await?,
                        &media,
                        crate::presentation::start_card(context.db.language().starts_with("en"))?,
                    )
                    .await?;
            } else if m.text() == "/help"
                && owners.contains(&m.sender_id().map(|s| s.bare_id_unchecked()).unwrap_or(0))
            {
                let screen = crate::help::build(
                    context,
                    m.sender_id()
                        .map(|id| id.bare_id_unchecked())
                        .unwrap_or(context.owner),
                    None,
                    &Default::default(),
                )
                .await?;
                let (id, body) = context.forms.lock().unwrap().create(
                    screen,
                    m.sender_id()
                        .map(|s| s.bare_id_unchecked())
                        .unwrap_or(context.owner),
                    vec![context.owner],
                )?;
                let mut body = body;
                let bot = context
                    .bot
                    .read()
                    .await
                    .clone()
                    .context("inline bot unavailable")?;
                loop {
                    let source = context.forms.lock().unwrap().rich_source(&id);
                    if let Some(source) = source {
                        let mut rich = grammers_client::message::InputRichMessage::html(source).raw;
                        if let Err(error) =
                            crate::rich_media::prepare_screen(&bot.bot.client, &mut rich).await
                        {
                            context.forms.lock().unwrap().remove(&id);
                            return Err(error);
                        }
                        body = body
                            .rich_message(grammers_client::message::InputRichMessage { raw: rich });
                    }
                    match m.respond(body).await {
                        Ok(sent) => {
                            context.forms.lock().unwrap().bind_message(
                                &id,
                                sent.peer_id().bot_api_dialog_id_unchecked(),
                                sent.id(),
                            );
                            break;
                        }
                        Err(error) => {
                            let error = anyhow::Error::from(error);
                            let mut forms = context.forms.lock().unwrap();
                            if !crate::rich_html::rejected(&error) || !forms.retry_screen(&id) {
                                forms.remove(&id);
                                return Err(error);
                            }
                            body = forms.render(&id, 0)?;
                        }
                    }
                }
            }
        }
        Update::CallbackQuery(q) => {
            let data = std::str::from_utf8(q.data()).unwrap_or_default();
            if data.starts_with("f:") {
                let click = context
                    .forms
                    .lock()
                    .unwrap()
                    .click(data, q.sender_id().bare_id_unchecked());
                let click = match click {
                    Ok(c) => c,
                    Err(error) => {
                        let key = if error.to_string().contains("not authorized") {
                            "button403"
                        } else {
                            "stale_button"
                        };
                        q.answer()
                            .alert(context.original("$inline", key, &[]))
                            .send()
                            .await?;
                        return Ok(());
                    }
                };
                let callback_lock = context.forms.lock().unwrap().callback_lock(&click.unit)?;
                let Ok(_callback_guard) = callback_lock.try_lock() else {
                    q.answer().send().await?;
                    return Ok(());
                };
                // Recheck after acquiring the edit lane; another edit may have replaced the button.
                context
                    .forms
                    .lock()
                    .unwrap()
                    .click(data, q.sender_id().bare_id_unchecked())?;
                if let grammers_client::tl::enums::Update::InlineBotCallbackQuery(raw) = &q.raw {
                    context
                        .forms
                        .lock()
                        .unwrap()
                        .bind_inline(&click.unit, crate::file_id::encode_inline_id(&raw.msg_id));
                }
                use crate::forms::Action;
                if let Action::Account { ticket, operation } = &click.action {
                    return crate::accounts::callback(context, &q, &click.unit, ticket, *operation)
                        .await;
                }
                if matches!(
                    click.action,
                    Action::Control(_)
                        | Action::Configure { .. }
                        | Action::Settings { .. }
                        | Action::SettingsMaintenance { .. }
                ) && !owners.contains(&q.sender_id().bare_id_unchecked())
                {
                    q.answer()
                        .alert(crate::config_ui::ui(context).text("owner_only"))
                        .send()
                        .await?;
                    return Ok(());
                }
                check_click(context, &click, q.sender_id().bare_id_unchecked()).await?;
                // Updater commits each progress screen separately; do not roll back a
                // successfully delivered progress screen when a later build step fails.
                if matches!(
                    click.action,
                    Action::Update { .. } | Action::Restart | Action::UpdateDismiss
                ) {
                    return crate::update_flow::callback(context, &q, click.unit, click.action)
                        .await;
                }
                // Keep the new Python bindings alive until the keyboard is committed
                // or rolled back. Another command may prune bindings from its snapshot.
                #[cfg(feature = "python")]
                let _python_guard = if matches!(click.action, Action::Python { .. }) {
                    Some(context.events.lock().await)
                } else {
                    None
                };
                #[cfg(feature = "python")]
                let python_edit = if let Action::Python { token, handle, .. } = &click.action {
                    use crate::python::inline::{Effect, callback};
                    match callback(context, &q, &click.unit, *token, *handle).await {
                        Ok(Effect::Done) => return Ok(()),
                        Ok(Effect::Edit(screen)) => Some(screen),
                        Ok(Effect::Close) => None,
                        Err(err) => {
                            let _ = q
                                .answer()
                                .alert(
                                    crate::emoji::parse(&context.original(
                                        "$inline",
                                        "invoke_failed",
                                        &[],
                                    ))
                                    .0,
                                )
                                .send()
                                .await;
                            return Err(err);
                        }
                    }
                } else {
                    None
                };
                #[cfg(feature = "python")]
                let python_close =
                    matches!(click.action, Action::Python { .. }) && python_edit.is_none();
                #[cfg(not(feature = "python"))]
                let python_close = false;
                if python_close || matches!(click.action, Action::Close) {
                    let target = {
                        let forms = context.forms.lock().unwrap();
                        (python_close || forms.configuration(&click.unit))
                            .then(|| forms.destination(&click.unit))
                            .flatten()
                    };
                    if let Some((chat, id)) = target {
                        let peer = grammers_session::types::PeerId::from_bot_api_dialog_id(chat)
                            .context("invalid form chat")?;
                        context
                            .client
                            .delete_messages(peer.to_ambient_ref(), &[id])
                            .await?;
                    } else {
                        let bot = context
                            .bot
                            .read()
                            .await
                            .clone()
                            .context("inline bot disconnected")?;
                        bot.bot
                            .edit_callback(
                                &q,
                                InputMessage::new()
                                    .text("✕")
                                    .reply_markup(ReplyMarkup::from_buttons(&[])),
                            )
                            .await?;
                    }
                    context.forms.lock().unwrap().remove(&click.unit);
                    let _ = q.answer().send().await;
                    return Ok(());
                }
                if matches!(
                    click.action,
                    Action::SettingsMaintenance {
                        confirmed: true,
                        ..
                    }
                ) {
                    let Action::SettingsMaintenance { restart, .. } = click.action else {
                        unreachable!()
                    };
                    let action = if restart {
                        Action::Restart
                    } else {
                        let changes = crate::updater::check(crate::update_flow::root()).await?;
                        Action::Update {
                            current: changes.current,
                            incoming: changes.incoming,
                            retry: false,
                        }
                    };
                    return crate::update_flow::callback(context, &q, click.unit, action).await;
                }
                let mut consumed = false;
                let edit = crate::forms::Edit::begin(&context.forms, &click.unit)?;
                let result = async {
                let message = match click.action {
                    #[cfg(feature="python")]
                    Action::PythonInput {..} => anyhow::bail!("input requires a chosen result"),
                    #[cfg(feature="python")]
                    Action::Python {..} => context.forms.lock().unwrap().replace(&click.unit,*python_edit.context("missing callback edit")?)?,
                    Action::Account { .. } => {
                        unreachable!("account actions were handled before delegation")
                    }
                    Action::Control(op) => {
                        anyhow::ensure!(click.owner==q.sender_id().bare_id_unchecked(),"only the caller can confirm");
                        let once=matches!(op,crate::control_ui::Control::ClearDb|crate::control_ui::Control::ClearModules|crate::control_ui::Control::ClearModule(_)|crate::control_ui::Control::AddOwner(..)|crate::control_ui::Control::Grant(..));
                        let (screen,toast)=crate::control_ui::callback(context,&click.unit,op).await?;
                        consumed=once;
                        if let Some((text,alert))=toast {
                            if alert {let _=q.answer().alert(text).send().await;}
                            else {let _=q.answer().text(text).send().await;}
                        }
                        context.forms.lock().unwrap().replace(&click.unit,screen)?
                    }
                    Action::Configure { state, operation } => {
                        anyhow::ensure!(
                            owners.contains(&q.sender_id().bare_id_unchecked()),
                            "{}",
                            crate::config_ui::ui(context).text("owner_only")
                        );
                        let (screen, toast) =
                            if matches!(operation, crate::config_ui::Operation::Navigate) {
                                (
                                    crate::config_ui::build(context, &state, Some(&click.unit))?,
                                    None,
                                )
                            } else {
                                crate::config_ui::changed_screen(
                                    context,
                                    &state,
                                    &operation,
                                    None,
                                    &click.unit,
                                )?
                            };
                        crate::module_lifecycle::config_changes(context).await;
                        if let Some(toast) = toast {
                            q.answer().text(toast).send().await?;
                        } else {
                            q.answer().send().await?;
                        }
                        context.forms.lock().unwrap().replace(&click.unit, screen)?
                    }
                    Action::Settings { key, value } => {
                        anyhow::ensure!(
                            owners.contains(&q.sender_id().bare_id_unchecked()),
                            "owner only settings"
                        );
                        if let Some(key) = key {
                            anyhow::ensure!(
                                matches!(
                                    key.as_str(),
                                    "no_nickname" | "grep" | "inlinelogs" | "suggest_subscribe"
                                ),
                                "unknown setting"
                            );
                            context.db.set("atarustia.main", &key, value)?;
                            if key == "no_nickname" && value && context.db.prefix() == "." {
                                q.answer()
                                    .alert(crate::original::text(
                                        crate::config_ui::ui(context).english,
                                        "settings",
                                        "nonick_warning",
                                    ))
                                    .send()
                                    .await?;
                            } else {
                                q.answer().text(context.original("settings","setting_saved",&[])).send().await?;
                            }
                        }
                        context
                            .forms
                            .lock()
                            .unwrap()
                            .replace(&click.unit, crate::config_ui::settings(context))?
                    }
                    Action::SettingsMaintenance { restart, confirmed } => {
                        debug_assert!(!confirmed, "confirmed maintenance routed before edit guard");
                        q.answer().send().await?;
                        context.forms.lock().unwrap().replace(
                            &click.unit,
                            crate::config_ui::settings_confirmation(
                                crate::config_ui::ui(context).english,
                                restart,
                            ),
                        )?
                    }
                    Action::Update { .. } | Action::Restart | Action::UpdateDismiss | Action::Close => unreachable!("maintenance/close actions routed before edit guard"),
                    Action::Copy { .. } | Action::SwitchInline { .. } | Action::Disabled => {
                        q.answer().send().await?;
                        return Ok(());
                    }
                    Action::Page { page } => {
                        let state = context.forms.lock().unwrap().help_state(&click.unit);
                        if let Some(state) = state {
                            let gate = context.forms.lock().unwrap().gate(&click.unit);
                            let screen = crate::help::build(
                                context,
                                q.sender_id().bare_id_unchecked(),
                                gate.as_ref().map(|g| &g.message),
                                &state,
                            )
                            .await?;
                            context.forms.lock().unwrap().replace(&click.unit, screen)?;
                        }
                        context.forms.lock().unwrap().render(&click.unit, page)?
                    }
                    action @ (Action::Help { .. }
                    | Action::HelpNavigate { .. }
                    | Action::HelpToggle { .. }
                    | Action::HelpUnhideAll { .. }
                    | Action::HelpSettings { .. }) => {
                        crate::help::callback(context, &q, &click.unit, action).await?
                    }
                    Action::ConfigOpen { module } => {
                        anyhow::ensure!(
                            owners.contains(&q.sender_id().bare_id_unchecked()),
                            "owner only configuration"
                        );
                        let s = crate::screens::config_for_unit(context, &module, &click.unit)?;
                        context.forms.lock().unwrap().replace(&click.unit, s)?
                    }
                    Action::ConfigSet { module, key, value } => {
                        anyhow::ensure!(
                            owners.contains(&q.sender_id().bare_id_unchecked()),
                            "owner only configuration"
                        );
                        crate::screens::set_config(context, &module, &key, value)?;
                        crate::module_lifecycle::config_changes(context).await;
                        let screen =
                            crate::screens::config_for_unit(context, &module, &click.unit)?;
                        context.forms.lock().unwrap().replace(&click.unit, screen)?
                    }
                    Action::ConfigInput { module, key } => {
                        let user = q.sender_id().bare_id_unchecked();
                        anyhow::ensure!(owners.contains(&user), "owner only configuration");
                        let bot = context
                            .bot
                            .read()
                            .await
                            .clone()
                            .context("bot disconnected")?;
                        let prompt=bot.bot.client.send_message(q.sender_id().to_ambient_ref(),format!("Reply to this message with the JSON value for {module}.{key}. For text you may use a plain string. /cancel cancels. The input expires in 5 minutes.")).await?;
                        context.forms.lock().unwrap().input(
                            user,
                            prompt.id(),
                            crate::forms::Prompt {
                                unit: click.unit.clone(),
                                user,
                                module,
                                key,
                                expires: std::time::Instant::now() + Duration::from_secs(300),
                            },
                        )?;
                        q.answer()
                            .alert("Reply to the bot's private message")
                            .send()
                            .await?;
                        return Ok(());
                    }
                    Action::ConfigToggle { module, key }
                    | Action::ConfigReset { module, key }
                    | Action::ConfigStep { module, key, .. } => {
                        anyhow::ensure!(
                            owners.contains(&q.sender_id().bare_id_unchecked()),
                            "owner only configuration"
                        );
                        let action = context
                            .forms
                            .lock()
                            .unwrap()
                            .click(data, q.sender_id().bare_id_unchecked())?
                            .action;
                        let (step, reset) = match action {
                            Action::ConfigStep { step, .. } => (Some(step), false),
                            Action::ConfigReset { .. } => (None, true),
                            _ => (None, false),
                        };
                        crate::screens::apply_config(context, &module, &key, step, reset)?;
                        crate::module_lifecycle::config_changes(context).await;
                        let s = crate::screens::config_for_unit(context, &module, &click.unit)?;
                        context.forms.lock().unwrap().replace(&click.unit, s)?
                    }
                    Action::Module {
                        module,
                        function,
                        args,
                    } => {
                        // Delegated command forms cease to work when that user's rule is revoked.
                        let _lock = context.events.lock().await;
                        context
                            .forms
                            .lock()
                            .unwrap()
                            .click(data, q.sender_id().bare_id_unchecked())?;
                        if !owners.contains(&q.sender_id().bare_id_unchecked()) {
                            let command = context.forms.lock().unwrap().inline_command(&click.unit);
                            if let Some(command) = command {
                                anyhow::ensure!(
                                    crate::security_commands::inline_allowed(
                                        &context.db,
                                        context.owner,
                                        q.sender_id().bare_id_unchecked(),
                                        &command
                                    ),
                                    "inline command access revoked"
                                );
                            }
                        }
                        anyhow::ensure!(
                            crate::module_lifecycle::active(context, &module),
                            "module is suspended"
                        );
                        let p = context
                            .modules
                            .lock()
                            .unwrap()
                            .export()
                            .into_iter()
                            .find(|p| p.manifest.name == module)
                            .context("module unloaded")?;
                        let event = serde_json::json!({"kind":"callback","user":q.sender_id().bare_id_unchecked(),"args":args});
                        let chat = context
                            .forms
                            .lock()
                            .unwrap()
                            .gate(&click.unit)
                            .map(|gate| gate.message.peer_id().bot_api_dialog_id_unchecked());
                        let effect = crate::module_host::run_event(
                            context,
                            p,
                            function,
                            event,
                            crate::module_host::Mode {
                                chat,
                                message_id: None,
                                preview: false,
                            },
                        )
                        .await?;
                        let plan = crate::module_effects::Plan::new(&module, effect)?;
                        plan.require_callback_destination(chat.is_some())?;
                        let output = plan.commit(context, &module, false)?;
                        return crate::module_effects::callback(
                            context,
                            &module,
                            output,
                            &q,
                            &click.unit,
                        )
                        .await;
                    }
                };
                let bot = context.bot.read().await.clone().context("inline bot disconnected")?;
                {
                    let rich = context.forms.lock().unwrap().rich_content(&click.unit);
                    let media = context.forms.lock().unwrap().media(&click.unit);
                    if let Some(media) = media {
                        bot.bot.edit_callback_media(&q, message, &media).await?;
                    } else {
                        let mut rich=rich;
                        let mut message=message;
                        loop {
                            let Some(source)=rich else {
                                bot.bot.edit_callback(&q, message).await?;
                                break;
                            };
                            match bot.bot.edit_callback_form(&q,message,source).await {
                                Ok(_)=>break,
                                Err(e) if crate::rich_html::rejected_api(&e) => {
                                    tracing::warn!(kind=?e.kind,"Telegram rejected rich callback edit");
                                    let mut forms=context.forms.lock().unwrap();
                                    if !forms.retry_screen(&click.unit) {return Err(e.into());}
                                    message=forms.render(&click.unit,0)?;
                                    rich=forms.rich_content(&click.unit);
                                }
                                Err(e)=>return Err(e.into()),
                            }
                        }
                    }
                }
                Ok::<_, anyhow::Error>(())
                }.await;
                if result.is_ok() {
                    edit.commit();
                } else {
                    // A completed destructive action must never regain a live confirmation.
                    if consumed {
                        context.forms.lock().unwrap().remove(&click.unit);
                    }
                    // Roll back before notifying: the button still visible in Telegram must work.
                    drop(edit);
                    let _ = q
                        .answer()
                        .alert(
                            crate::emoji::parse(&context.original("$inline", "invoke_failed", &[]))
                                .0,
                        )
                        .send()
                        .await;
                }
                return result;
            }
            if !owners.contains(&q.sender_id().bare_id_unchecked()) {
                q.answer()
                    .alert(context.original("$inline", "button403", &[]))
                    .send()
                    .await?;
                return Ok(());
            }
            let data = std::str::from_utf8(q.data()).unwrap_or_default();
            if let Some(page) = data
                .strip_prefix("help:")
                .and_then(|s| s.parse::<usize>().ok())
            {
                let help = crate::help::build(
                    context,
                    q.sender_id().bare_id_unchecked(),
                    None,
                    &crate::help::State {
                        page,
                        ..Default::default()
                    },
                )
                .await?;
                edit_menu(context, &q, help).await?;
            } else if data == "config" {
                edit_menu(context, &q, crate::screens::config(context, "")?).await?;
            } else {
                q.answer().send().await?;
            }
        }
        Update::InlineQuery(q) => {
            let name = q
                .text()
                .split_whitespace()
                .next()
                .unwrap_or("help")
                .to_lowercase();
            let cmd = name.as_str();
            if !crate::security_commands::inline_allowed(
                &context.db,
                context.owner,
                q.sender_id().bare_id_unchecked(),
                cmd,
            ) {
                q.answer(Vec::<Article>::new()).private().send().await?;
                return Ok(());
            }
            #[cfg(feature = "python")]
            if !q.text().trim().is_empty() && crate::python::inline::query(context, &q, cmd).await?
            {
                return Ok(());
            }
            let command = context
                .modules
                .lock()
                .unwrap()
                .command(cmd)
                .filter(|(_, c)| c.inline);
            if let Some((package, _)) = command {
                let _serial = context.events.lock().await;
                anyhow::ensure!(
                    crate::module_lifecycle::active(context, &package.manifest.name),
                    "module is suspended"
                );
                anyhow::ensure!(
                    context
                        .modules
                        .lock()
                        .unwrap()
                        .package(&package.manifest.name)
                        .is_some_and(|p| p.revision() == package.revision()),
                    "module revision changed"
                );
                let args = q
                    .text()
                    .split_once(char::is_whitespace)
                    .map(|(_, a)| a)
                    .unwrap_or("")
                    .to_owned();
                let name = cmd.to_owned();
                let module = package.manifest.name.clone();
                let effect = crate::module_host::run_command(
                    context,
                    package,
                    name,
                    args,
                    crate::module_host::Mode {
                        chat: None,
                        message_id: None,
                        preview: true,
                    },
                )
                .await?;
                let plan = crate::module_effects::Plan::new(&module, effect)?;
                plan.require_single_result()?;
                let output = plan.commit(context, &module, true)?;
                let result = crate::module_effects::inline(
                    context,
                    &module,
                    cmd,
                    output,
                    q.sender_id().bare_id_unchecked(),
                )?;
                q.answer([result]).private().cache_time(0).send().await?;
                return Ok(());
            }
            q.answer(
                crate::presentation::inline_catalog(context, q.sender_id().bare_id_unchecked())
                    .await?,
            )
            .private()
            .cache_time(0)
            .send()
            .await?;
        }
        Update::GuestChatQuery(q) => {
            if !owners.contains(
                &q.message
                    .sender_id()
                    .map(|s| s.bare_id_unchecked())
                    .unwrap_or(0),
            ) {
                return Ok(());
            }
            let text = q
                .message
                .text()
                .split_whitespace()
                .skip_while(|s| s.starts_with('@'))
                .collect::<Vec<_>>()
                .join(" ");
            {
                let (name, args) = text.split_once(char::is_whitespace).unwrap_or((&text, ""));
                let package = context
                    .modules
                    .lock()
                    .unwrap()
                    .command(name)
                    .filter(|(_, c)| c.guest);
                if let Some((package, _)) = package {
                    let module = package.manifest.name.clone();
                    let name = name.to_owned();
                    let args = args.to_owned();
                    let _serial = context.events.lock().await;
                    anyhow::ensure!(
                        crate::module_lifecycle::active(context, &module),
                        "module is suspended"
                    );
                    anyhow::ensure!(
                        context
                            .modules
                            .lock()
                            .unwrap()
                            .package(&module)
                            .is_some_and(|p| p.revision() == package.revision()),
                        "module revision changed"
                    );
                    let effect = crate::module_host::run_command(
                        context,
                        package,
                        name,
                        args,
                        crate::module_host::Mode {
                            chat: Some(q.message.peer_id().bot_api_dialog_id_unchecked()),
                            message_id: Some(q.message.id()),
                            preview: false,
                        },
                    )
                    .await?;
                    let plan = crate::module_effects::Plan::new(&module, effect)?;
                    plan.require_single_result()?;
                    let output = plan.commit(context, &module, false)?;
                    let user = q
                        .message
                        .sender_id()
                        .map(|id| id.bare_id_unchecked())
                        .unwrap_or(context.owner);
                    let result = crate::module_effects::inline(
                        context,
                        &module,
                        text.split_whitespace().next().unwrap_or(""),
                        output,
                        user,
                    )?;
                    let bot = context
                        .bot
                        .read()
                        .await
                        .clone()
                        .context("inline bot disconnected")?;
                    let grammers_client::tl::enums::Update::BotGuestChatQuery(raw) = &q.raw else {
                        anyhow::bail!("not a guest query")
                    };
                    bot.bot
                        .client
                        .invoke(
                            &grammers_client::tl::functions::messages::SetBotGuestChatResult {
                                query_id: raw.query_id,
                                result,
                            },
                        )
                        .await?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod queue_routing_tests {
    use super::*;
    #[test]
    fn only_form_delivery_queries_and_acks_use_reserved_workers() {
        let query = |text: &str| {
            grammers_client::tl::types::UpdateBotInlineQuery {
                query_id: 1,
                user_id: 42,
                query: text.into(),
                geo: None,
                peer_type: None,
                offset: String::new(),
            }
            .into()
        };
        let chosen = |text: &str| {
            grammers_client::tl::types::UpdateBotInlineSend {
                user_id: 42,
                query: text.into(),
                geo: None,
                id: "result".into(),
                msg_id: None,
            }
            .into()
        };
        assert!(is_delivery_raw(&query("unit:opaque")));
        assert!(is_delivery_raw(&chosen("unit:opaque")));
        for text in [
            "help",
            "account-input:secret",
            "ci:config-value",
            "notunit:opaque",
        ] {
            assert!(!is_delivery_raw(&query(text)), "{text}");
            assert!(!is_delivery_raw(&chosen(text)), "{text}");
        }
    }
}
