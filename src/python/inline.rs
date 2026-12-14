//! Only typed Python UI operations cross the worker boundary. No arbitrary Rust actions.
use crate::{
    commands::Context,
    forms::{Action, Key, Screen},
};
use anyhow::{Context as _, Result, ensure};
use grammers_client::{message::Message, update::CallbackQuery};
use serde::Deserialize;
use tokio::sync::oneshot;

pub(super) type Request = (String, oneshot::Sender<Result<String>>);

#[derive(Deserialize)]
struct Button {
    text: String,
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
    pages: Vec<String>,
    buttons: Vec<Vec<Button>>,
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
            html: true,
            ttl_seconds: self.ttl_seconds,
            close_button: self.close_button,
            media: self.media,
            gallery: self.gallery,
            ..Default::default()
        };
        for row in self.buttons {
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
                        force_me,
                    }),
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
            screen.buttons.push(keys);
            screen.button_appearance.push(styles);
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
    let screen = serde_json::from_str::<Panel>(payload)?.screen(token)?;
    let bot = ctx
        .bot
        .read()
        .await
        .clone()
        .context("inline bot disconnected")?;
    let id = bot.form_with_allow(ctx, m, screen, vec![]).await?;
    ctx.forms.lock().unwrap().bind_module(&id, &name)?;
    Ok(id)
}

#[derive(Deserialize)]
struct Outcome {
    edit: Option<Panel>,
    answer: Option<(String, bool)>,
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
    force_me: bool,
) -> Result<Effect> {
    ensure!(
        !force_me || q.sender_id().bare_id_unchecked() == ctx.owner,
        "owner only"
    );
    ensure!(
        ctx.modules
            .lock()
            .unwrap()
            .python
            .values()
            .any(|p| p.token == token),
        "module unloaded"
    );
    let payload = serde_json::to_string(&(unit, handle, crate::botapi::callback_from_native(q)?))?;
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
    match result.answer {
        Some((text, true)) => {
            q.answer().alert(text).send().await?;
        }
        Some((text, false)) if !text.is_empty() => {
            q.answer().text(text).send().await?;
        }
        _ => {
            q.answer().send().await?;
        }
    }
    Ok(effect)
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
