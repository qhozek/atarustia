//! Expiring inline units. Callback data is opaque and never contains code, secrets or permissions.
use anyhow::{Context, Result, ensure};
use grammers_client::message::{Button, InputMessage, ReplyMarkup};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    #[serde(skip)]
    Control(crate::control_ui::Control),
    #[cfg(feature = "python")]
    #[serde(skip)]
    Python {
        token: u64,
        handle: u64,
        access: PythonAccess,
    },
    #[cfg(feature = "python")]
    #[serde(skip)]
    PythonInput {
        token: u64,
        handle: u64,
        access: PythonAccess,
        prompt: String,
    },
    Account {
        ticket: String,
        operation: crate::accounts::Operation,
    },
    Configure {
        state: crate::config_ui::State,
        operation: crate::config_ui::Operation,
    },
    Settings {
        key: Option<String>,
        value: bool,
    },
    SettingsMaintenance {
        restart: bool,
        confirmed: bool,
    },
    Page {
        page: usize,
    },
    Close,
    Copy {
        text: String,
    },
    SwitchInline {
        query: String,
        #[serde(default)]
        same_chat: bool,
    },
    Disabled,
    Module {
        module: String,
        function: String,
        #[serde(default)]
        args: serde_json::Value,
    },
    ConfigToggle {
        module: String,
        key: String,
    },
    ConfigStep {
        module: String,
        key: String,
        step: i64,
    },
    ConfigReset {
        module: String,
        key: String,
    },
    ConfigOpen {
        module: String,
    },
    ConfigSet {
        module: String,
        key: String,
        value: serde_json::Value,
    },
    ConfigInput {
        module: String,
        key: String,
    },
    Help {
        module: Option<String>,
    },
    HelpNavigate {
        state: crate::help::State,
    },
    HelpToggle {
        module: String,
        state: crate::help::State,
    },
    HelpUnhideAll {
        state: crate::help::State,
    },
    HelpSettings {
        module: String,
        state: crate::help::State,
    },
    Update {
        current: String,
        incoming: String,
        #[serde(default)]
        retry: bool,
    },
    Restart,
    UpdateDismiss,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Key {
    pub text: String,
    #[serde(default)]
    pub action: Option<Action>,
    #[serde(default)]
    pub url: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Screen {
    #[cfg(feature = "python")]
    #[serde(skip)]
    pub python_access: Option<PythonAccess>,
    #[cfg(feature = "python")]
    #[serde(skip)]
    pub python_revision: Option<u64>,
    pub text: String,
    pub pages: Vec<String>,
    #[serde(skip)]
    pub output_format: Option<crate::executor_output::PageFormat>,
    pub buttons: Vec<Vec<Key>>,
    pub html: bool,
    pub rich_html: Option<String>,
    #[serde(skip)]
    pub markdown: bool,
    pub ttl_seconds: u64,
    pub media: Option<crate::media::Media>,
    pub gallery: Vec<crate::media::Media>,
    pub rich_buttons: Vec<Key>,
    pub button_appearance: Vec<Vec<crate::markup::Appearance>>,
    pub rich_button_appearance: Vec<crate::markup::Appearance>,
    pub close_button: bool,
    pub link_preview: bool,
    #[serde(skip)]
    pub help_state: Option<crate::help::State>,
    #[serde(skip)]
    pub config_reply: Option<crate::config_ui::State>,
    #[serde(skip)]
    pub config_fallback: Option<Vec<Vec<Key>>>,
}
impl Default for Screen {
    fn default() -> Self {
        Self {
            #[cfg(feature = "python")]
            python_access: None,
            #[cfg(feature = "python")]
            python_revision: None,
            text: String::new(),
            pages: vec![],
            output_format: None,
            buttons: vec![],
            html: false,
            rich_html: None,
            markdown: false,
            ttl_seconds: 86400,
            media: None,
            gallery: vec![],
            rich_buttons: vec![],
            button_appearance: vec![],
            rich_button_appearance: vec![],
            close_button: true,
            link_preview: true,
            help_state: None,
            config_reply: None,
            config_fallback: None,
        }
    }
}
#[derive(Clone)]
struct Unit {
    screen: Screen,
    owner: i64,
    allow: Vec<i64>,
    expires: Instant,
    tokens: Vec<String>,
    gate: Option<Gate>,
    page: usize,
    rich_render: Option<String>,
    rich_failed: bool,
    simple_rich: bool,
    help_return: Option<crate::help::State>,
    module: Option<String>,
    inline_command: Option<String>,
    inline_id: Option<String>,
    destination: Option<(i64, i32)>,
    callback_lock: std::sync::Arc<tokio::sync::Mutex<()>>,
    editing_tokens: Option<Vec<String>>,
    delivery_error: Option<crate::botapi::ApiError>,
    // A repeated Telegram inline query is a read, not a new keyboard revision.
    inline_snapshot: Option<grammers_client::tl::enums::InputBotInlineResult>,
}
#[derive(Clone)]
pub struct Gate {
    pub message: grammers_client::message::Message,
    pub command: String,
    pub module: Option<String>,
    pub permission: crate::security::Permission,
}
#[cfg(feature = "python")]
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PythonAccess {
    pub always_allow: Vec<i64>,
    pub disable_security: bool,
    pub manual_security: bool,
    pub force_me: bool,
}
#[cfg(feature = "python")]
impl PythonAccess {
    fn grants(&self, user: i64) -> bool {
        self.disable_security || self.always_allow.contains(&user)
    }
}
#[derive(Clone)]
pub struct Click {
    #[cfg(feature = "python")]
    pub(crate) python_override: Option<bool>,
    pub unit: String,
    pub action: Action,
    pub owner: i64,
}
#[derive(Default)]
pub struct Forms {
    units: HashMap<String, Unit>,
    #[cfg(feature = "python")]
    pub(crate) python_hooks: HashMap<String, u64>,
    callbacks: HashMap<String, (String, Action)>,
    inputs: HashMap<(i64, i32), Prompt>,
}
/// Restore the displayed keyboard if its replacement did not reach Telegram.
/// Callers serialize edits for a unit with `callback_lock` before taking this guard.
pub(crate) struct Edit<'a> {
    forms: &'a std::sync::Mutex<Forms>,
    id: String,
    before: Option<Unit>,
    callbacks: Vec<(String, Action)>,
}
impl<'a> Edit<'a> {
    pub(crate) fn begin(forms: &'a std::sync::Mutex<Forms>, id: &str) -> Result<Self> {
        let mut state = forms.lock().unwrap();
        let before = state.units.get(id).cloned().context("form expired")?;
        ensure!(
            before.editing_tokens.is_none(),
            "form edit already in progress"
        );
        let callbacks = before
            .tokens
            .iter()
            .filter_map(|token| {
                state
                    .callbacks
                    .get(token)
                    .map(|(_, action)| (token.clone(), action.clone()))
            })
            .collect();
        state.units.get_mut(id).unwrap().editing_tokens = Some(before.tokens.clone());
        Ok(Self {
            forms,
            id: id.into(),
            before: Some(before),
            callbacks,
        })
    }
    pub(crate) fn commit(mut self) {
        let mut state = self.forms.lock().unwrap();
        if let Some(unit) = state.units.get_mut(&self.id) {
            let live = unit.tokens.clone();
            unit.editing_tokens = None;
            for (token, _) in &self.callbacks {
                if !live.contains(token) {
                    state.callbacks.remove(token);
                }
            }
        }
        self.before = None;
    }
}
impl Drop for Edit<'_> {
    fn drop(&mut self) {
        let Some(before) = self.before.take() else {
            return;
        };
        let mut state = self.forms.lock().unwrap();
        // Explicit closure/unload/expiry must never resurrect an old form.
        if before.expires <= Instant::now() {
            state.remove(&self.id);
            return;
        }
        if !state.units.contains_key(&self.id) {
            return;
        }
        if let Some(current) = state.units.remove(&self.id) {
            for token in current.tokens {
                state.callbacks.remove(&token);
            }
        }
        state.units.insert(self.id.clone(), before);
        for (token, action) in self.callbacks.drain(..) {
            state.callbacks.insert(token, (self.id.clone(), action));
        }
    }
}
#[derive(Clone)]
pub struct Prompt {
    pub unit: String,
    pub user: i64,
    pub module: String,
    pub key: String,
    pub expires: Instant,
}
impl Screen {
    pub fn restrict_module(&self, module: &str) -> Result<()> {
        for key in self
            .buttons
            .iter()
            .flatten()
            .chain(self.rich_buttons.iter())
        {
            if let Some(action) = &key.action {
                ensure!(
                    match action {
                        Action::Page { .. }
                        | Action::Close
                        | Action::Copy { .. }
                        | Action::SwitchInline { .. }
                        | Action::Disabled => true,
                        Action::Module { module: m, .. } => m == module,
                        _ => false,
                    },
                    "module form may only call its own handlers"
                );
            }
        }
        Ok(())
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.button_appearance.is_empty()
                || (self.button_appearance.len() == self.buttons.len()
                    && self
                        .button_appearance
                        .iter()
                        .zip(&self.buttons)
                        .all(|(a, b)| a.len() == b.len())),
            "button appearance must match keyboard shape"
        );
        ensure!(
            self.rich_button_appearance.is_empty()
                || self.rich_button_appearance.len() == self.rich_buttons.len(),
            "rich button appearance must match buttons"
        );
        for appearance in self
            .button_appearance
            .iter()
            .flatten()
            .chain(self.rich_button_appearance.iter())
        {
            appearance.validate()?;
        }
        if let Some(source) = &self.rich_html {
            for i in 0..self.rich_buttons.len() {
                ensure!(
                    source.contains(&crate::rich::marker(i)),
                    "rich button has no source marker"
                );
            }
            let mut rest = source.as_str();
            while let Some(start) = rest.find("{{atarustia:tap:") {
                rest = &rest[start + "{{atarustia:tap:".len()..];
                let end = rest.find("}}").context("unclosed rich button marker")?;
                let index = rest[..end]
                    .parse::<usize>()
                    .context("invalid rich button marker")?;
                ensure!(
                    index < self.rich_buttons.len(),
                    "rich button marker outside button list"
                );
                rest = &rest[end + 2..];
            }
        }
        ensure!(
            self.rich_buttons.is_empty() || self.rich_html.is_some(),
            "rich buttons need rich HTML"
        );
        ensure!(
            self.media.is_none() || self.gallery.is_empty(),
            "choose media or gallery, not both"
        );
        ensure!(self.gallery.len() <= 50, "gallery exceeds 50 items");
        ensure!(
            !self.markdown || self.rich_html.is_none(),
            "cannot mix Markdown and rich HTML"
        );
        let media_items: Vec<_> = self.media.iter().chain(self.gallery.iter()).collect();
        for media in &media_items {
            media.validate()?;
            ensure!(
                !matches!(media.source, crate::media::Source::Bytes { .. }),
                "form media requires HTTPS URL or cached file_id"
            );
        }
        if !media_items.is_empty() {
            ensure!(
                self.rich_html.is_none() && !self.markdown,
                "rich content cannot be combined with media"
            );
            ensure!(
                self.text.encode_utf16().count() <= 1024
                    && self.pages.iter().all(|p| p.encode_utf16().count() <= 1024),
                "media captions exceed 1024 UTF-16 units"
            );
        }
        if !self.gallery.is_empty() {
            ensure!(
                self.pages.is_empty() || self.pages.len() == self.gallery.len(),
                "gallery captions must have one page per item"
            );
        }
        ensure!(
            self.rich_html
                .as_ref()
                .is_none_or(|s| s.len() <= 128 * 1024),
            "rich screen too large"
        );
        ensure!(
            (1..=86400).contains(&self.ttl_seconds),
            "form TTL must be 1–86400 seconds"
        );
        ensure!(
            self.pages.len() <= 50 && self.buttons.len() <= 100,
            "form limit exceeded"
        );
        ensure!(
            self.text.len() <= 128 * 1024
                && self.pages.iter().all(|s| {
                    if self.output_format == Some(crate::executor_output::PageFormat::Rich) {
                        s.encode_utf16().count() <= 32768
                    } else if self.html {
                        let value = crate::bot_requests::Text {
                            text: s.clone(),
                            parse_mode: crate::bot_requests::ParseMode::Html,
                            entities: None,
                        };
                        std::panic::catch_unwind(|| {
                            value.parse(crate::output::MESSAGE_LIMIT, false)
                        })
                        .is_ok_and(|result| result.is_ok())
                    } else {
                        s.encode_utf16().count() <= crate::output::MESSAGE_LIMIT
                    }
                }),
            "form text too large"
        );
        ensure!(
            self.buttons.iter().all(|r| r.len() <= 8)
                && self.buttons.iter().map(Vec::len).sum::<usize>() + self.rich_buttons.len() <= 90,
            "keyboard exceeds 90 buttons or 8 per row"
        );
        for key in self
            .buttons
            .iter()
            .flatten()
            .chain(self.rich_buttons.iter())
        {
            ensure!(
                !key.text.is_empty() && key.text.chars().count() <= 64,
                "button label too long"
            );
            ensure!(
                key.action.is_some() ^ key.url.is_some(),
                "button needs exactly one action or URL"
            );
            match &key.action {
                Some(Action::Copy { text }) => ensure!(
                    !text.is_empty() && text.chars().count() <= 256,
                    "copy text must contain 1–256 characters"
                ),
                Some(Action::SwitchInline { query, .. }) => {
                    ensure!(query.len() <= 1024, "inline query too long")
                }
                _ => {}
            }
            if let Some(url) = &key.url {
                let url = reqwest::Url::parse(url)?;
                ensure!(
                    matches!(url.scheme(), "https" | "tg"),
                    "button URL must be HTTPS or tg"
                );
            }
        }
        Ok(())
    }
}
impl Forms {
    pub(crate) fn callback_lock(&self, id: &str) -> Result<std::sync::Arc<tokio::sync::Mutex<()>>> {
        Ok(self
            .units
            .get(id)
            .context("form expired")?
            .callback_lock
            .clone())
    }
    #[cfg(feature = "python")]
    pub(crate) fn python_handles(&self, revision: u64) -> Vec<u64> {
        self.callbacks
            .values()
            .filter_map(|(_, action)| match action {
                Action::Python { token, handle, .. }
                | Action::PythonInput { token, handle, .. }
                    if *token == revision =>
                {
                    Some(*handle)
                }
                _ => None,
            })
            .collect()
    }
    pub fn clear(&mut self) {
        #[cfg(feature = "python")]
        let hooks = std::mem::take(&mut self.python_hooks);
        *self = Self::default();
        #[cfg(feature = "python")]
        {
            self.python_hooks = hooks;
        }
    }
    #[cfg(feature = "python")]
    pub(crate) fn expired_hooks(&mut self) -> Vec<(String, u64)> {
        if self.python_hooks.is_empty() {
            return vec![];
        }
        self.clean();
        self.python_hooks
            .iter()
            .filter(|(id, _)| !self.units.contains_key(*id))
            .map(|(id, token)| (id.clone(), *token))
            .collect()
    }
    pub fn clean(&mut self) {
        let now = Instant::now();
        self.units.retain(|_, unit| {
            if unit.expires > now {
                return true;
            }
            for token in unit
                .tokens
                .iter()
                .chain(unit.editing_tokens.iter().flatten())
            {
                self.callbacks.remove(token);
            }
            false
        });
        self.inputs
            .retain(|_, p| p.expires > now && self.units.contains_key(&p.unit));
        // Reclaim large tables after bursts without resizing on normal menu navigation.
        fn compact<K: Eq + std::hash::Hash, V>(map: &mut HashMap<K, V>, floor: usize) {
            if map.capacity() > floor && map.len() < map.capacity() / 4 {
                map.shrink_to(map.len() * 2);
            }
        }
        compact(&mut self.units, 64);
        compact(&mut self.callbacks, 512);
        compact(&mut self.inputs, 64);
    }
    pub fn create(
        &mut self,
        screen: Screen,
        owner: i64,
        allow: Vec<i64>,
    ) -> Result<(String, InputMessage)> {
        screen.validate()?;
        self.clean();
        ensure!(self.units.len() < 512, "too many active forms");
        let id = crate::web::random_token()[..24].to_owned();
        self.units.insert(
            id.clone(),
            Unit {
                expires: Instant::now() + Duration::from_secs(screen.ttl_seconds),
                screen,
                owner,
                allow,
                tokens: vec![],
                gate: None,
                page: 0,
                rich_render: None,
                rich_failed: false,
                simple_rich: false,
                help_return: None,
                module: None,
                inline_command: None,
                inline_id: None,
                destination: None,
                callback_lock: Default::default(),
                editing_tokens: None,
                delivery_error: None,
                inline_snapshot: None,
            },
        );
        let message = match self.render(&id, 0) {
            Ok(message) => message,
            Err(error) => {
                self.remove(&id);
                return Err(error);
            }
        };
        Ok((id, message))
    }
    pub fn set_gate(&mut self, id: &str, gate: Gate) -> Result<()> {
        self.units.get_mut(id).context("form expired")?.gate = Some(gate);
        Ok(())
    }
    pub fn gate(&self, id: &str) -> Option<Gate> {
        self.units.get(id).and_then(|u| u.gate.clone())
    }
    pub(crate) fn allow_user(&mut self, id: &str, user: i64) -> Result<()> {
        let unit = self.units.get_mut(id).context("form expired")?;
        if !unit.allow.contains(&user) {
            unit.allow.push(user);
        }
        Ok(())
    }
    #[cfg(feature = "python")]
    pub(crate) fn python_form(&self, id: &str, token: u64) -> bool {
        self.units
            .get(id)
            .is_some_and(|u| u.expires > Instant::now() && u.screen.python_revision == Some(token))
    }
    pub fn bind_message(&mut self, id: &str, chat: i64, message: i32) {
        if let Some(unit) = self.units.get_mut(id) {
            unit.destination = Some((chat, message));
        }
    }
    #[cfg(feature = "python")]
    pub(crate) fn bind_chosen(&mut self, id: &str, user: i64, command: &str, inline_id: String) {
        if let Some(unit) = self.units.get_mut(id)
            && unit.owner == user
            && unit.inline_command.as_deref() == Some(command)
            && unit.inline_id.is_none()
        {
            unit.inline_id = Some(inline_id);
        }
    }
    pub fn bind_inline(&mut self, id: &str, inline_id: String) {
        if let Some(unit) = self.units.get_mut(id) {
            unit.inline_id = Some(inline_id);
        }
    }
    pub fn inline_id(&self, id: &str) -> Option<String> {
        self.units.get(id).and_then(|u| u.inline_id.clone())
    }
    pub fn destination(&self, id: &str) -> Option<(i64, i32)> {
        self.units.get(id).and_then(|u| u.destination)
    }
    pub fn configuration(&self, id: &str) -> bool {
        self.units.get(id).is_some_and(|u| {
            u.screen.help_state.is_some()
                || u.screen.config_fallback.is_some()
                || u.screen.buttons.iter().flatten().any(|k| {
                    matches!(
                        k.action,
                        Some(
                            Action::Control(_)
                                | Action::Settings { .. }
                                | Action::SettingsMaintenance { .. }
                        )
                    )
                })
        })
    }
    pub fn config_reply(
        &mut self,
        chat: i64,
        message: i32,
    ) -> Option<(String, crate::config_ui::State)> {
        self.clean();
        self.units.iter().find_map(|(id, unit)| {
            (unit.destination == Some((chat, message)))
                .then(|| unit.screen.config_reply.clone().map(|s| (id.clone(), s)))
                .flatten()
        })
    }
    pub fn config_input(
        &mut self,
        query: &str,
    ) -> Option<(
        String,
        crate::config_ui::State,
        crate::config_ui::Input,
        String,
    )> {
        self.clean();
        let (token, value) = query.split_once(' ').unwrap_or((query, ""));
        let (id, action) = self.callbacks.get(token)?;
        if let Action::Configure {
            state,
            operation: crate::config_ui::Operation::Input { mode },
        } = action
        {
            Some((id.clone(), state.clone(), *mode, value.trim().into()))
        } else {
            None
        }
    }
    pub fn bind_module(&mut self, id: &str, module: &str) -> Result<()> {
        self.units.get_mut(id).context("form expired")?.module = Some(module.into());
        Ok(())
    }
    pub fn bind_inline_command(&mut self, id: &str, command: &str) -> Result<()> {
        self.units
            .get_mut(id)
            .context("form expired")?
            .inline_command = Some(command.into());
        Ok(())
    }
    pub fn inline_command(&self, id: &str) -> Option<String> {
        self.units.get(id).and_then(|u| u.inline_command.clone())
    }
    pub fn help_return(&self, id: &str) -> Option<crate::help::State> {
        self.units.get(id).and_then(|u| u.help_return.clone())
    }
    pub fn help_state(&self, id: &str) -> Option<crate::help::State> {
        self.units.get(id).and_then(|u| u.screen.help_state.clone())
    }
    pub fn set_help_return(&mut self, id: &str, state: Option<crate::help::State>) -> Result<()> {
        self.units.get_mut(id).context("form expired")?.help_return = state;
        Ok(())
    }
    pub fn remove(&mut self, id: &str) -> bool {
        self.inputs.retain(|_, p| p.unit != id);
        if let Some(unit) = self.units.remove(id) {
            for token in unit
                .tokens
                .into_iter()
                .chain(unit.editing_tokens.into_iter().flatten())
            {
                self.callbacks.remove(&token);
            }
            true
        } else {
            false
        }
    }
    pub fn input(&mut self, chat: i64, message: i32, prompt: Prompt) -> Result<()> {
        self.clean();
        ensure!(self.units.contains_key(&prompt.unit), "form expired");
        self.inputs.insert((chat, message), prompt);
        Ok(())
    }
    pub fn take_input(&mut self, chat: i64, reply: i32, user: i64) -> Option<Prompt> {
        self.clean();
        if self
            .inputs
            .get(&(chat, reply))
            .is_some_and(|p| p.user == user)
        {
            self.inputs.remove(&(chat, reply))
        } else {
            None
        }
    }
    pub fn click(&mut self, data: &str, user: i64) -> Result<Click> {
        self.clean();
        let (id, action) = self
            .callbacks
            .get(data)
            .cloned()
            .context("form expired or button replaced")?;
        let unit = self.units.get(&id).context("form expired")?;
        #[cfg(feature = "python")]
        let python_override = unit.screen.python_access.as_ref().and_then(|form| {
            let button = match &action {
                Action::Python { access, .. } | Action::PythonInput { access, .. } => Some(access),
                Action::Page { .. } | Action::Close => None,
                _ => return None,
            };
            if form.grants(user) || button.is_some_and(|b| b.grants(user)) {
                Some(true)
            } else if form.force_me || form.manual_security || button.is_some_and(|b| b.force_me) {
                Some(false)
            } else {
                None
            }
        });
        #[cfg(feature = "python")]
        let granted = python_override == Some(true);
        #[cfg(not(feature = "python"))]
        let granted = false;
        ensure!(
            granted
                || user == unit.owner
                || (!matches!(action, Action::Control(_)) && unit.allow.contains(&user)),
            "button is not authorized for this user"
        );
        Ok(Click {
            #[cfg(feature = "python")]
            python_override,
            unit: id,
            action,
            owner: unit.owner,
        })
    }
    pub fn replace(&mut self, id: &str, screen: Screen) -> Result<InputMessage> {
        screen.validate()?;
        let unit = self.units.get_mut(id).context("form expired")?;
        unit.screen = screen;
        unit.rich_render = None;
        self.render(id, 0)
    }
    pub(crate) fn rich_content(&self, id: &str) -> Option<crate::bot_edits::RichText> {
        let unit = self.units.get(id)?;
        if unit.screen.markdown && !unit.rich_failed {
            let source = unit
                .screen
                .pages
                .get(unit.page)
                .unwrap_or(&unit.screen.text)
                .clone();
            return Some(crate::bot_edits::RichText::Markdown { source });
        }
        self.rich_source(id)
            .map(|source| crate::bot_edits::RichText::Html { source })
    }
    pub fn rich_source(&self, id: &str) -> Option<String> {
        self.units
            .get(id)
            .filter(|u| !u.rich_failed)
            .and_then(|u| u.rich_render.clone().or_else(|| u.screen.rich_html.clone()))
    }
    pub fn media(&self, id: &str) -> Option<crate::media::Media> {
        self.units.get(id).and_then(|u| {
            u.screen
                .media
                .clone()
                .or_else(|| u.screen.gallery.get(u.page).cloned())
        })
    }
    pub fn inline_result(
        &mut self,
        id: &str,
    ) -> Result<grammers_client::tl::enums::InputBotInlineResult> {
        self.clean();
        let unit = self.units.get(id).context("form expired")?;
        if let Some(result) = &unit.inline_snapshot {
            return Ok(result.clone());
        }
        let body = self.render(id, 0)?;
        let mut result = crate::media::inline_result(
            id,
            "ataraxia",
            body,
            self.media(id).as_ref(),
            self.rich_source(id).as_deref(),
        )?;
        if self.units.get(id).is_some_and(|u| u.screen.markdown)
            && let Some(markdown) = self.rich_content(id)
            && let grammers_client::tl::enums::InputBotInlineResult::Result(item) = &mut result
            && let grammers_client::tl::enums::InputBotInlineMessage::Text(text) =
                &item.send_message
        {
            item.send_message = grammers_client::tl::types::InputBotInlineMessageRichMessage {
                rich_message: markdown.to_tl()?,
                reply_markup: crate::bot_edits::inline_markup(text.reply_markup.clone()),
            }
            .into();
        }
        self.units
            .get_mut(id)
            .context("form expired")?
            .inline_snapshot = Some(result.clone());
        Ok(result)
    }
    pub(crate) fn record_delivery_error(&mut self, id: &str, error: crate::botapi::ApiError) {
        if let Some(unit) = self.units.get_mut(id) {
            unit.delivery_error = Some(error);
        }
    }
    pub(crate) fn cache_prepared_result(
        &mut self,
        id: &str,
        before: &grammers_client::tl::enums::InputBotInlineResult,
        after: grammers_client::tl::enums::InputBotInlineResult,
    ) {
        if let Some(unit) = self.units.get_mut(id)
            && unit.inline_snapshot.as_ref() == Some(before)
        {
            unit.inline_snapshot = Some(after);
        }
    }
    pub(crate) fn take_delivery_error(&mut self, id: &str) -> Option<crate::botapi::ApiError> {
        self.units
            .get_mut(id)
            .and_then(|unit| unit.delivery_error.take())
    }
    // Retry once without optional decoration before leaving the rich transport.
    // Keep callbacks and their permission gates bound to the same unit.
    pub fn retry_screen(&mut self, id: &str) -> bool {
        if let Some(unit) = self.units.get_mut(id)
            && !unit.rich_failed
            && !unit.simple_rich
            && let Some(source) = unit.rich_render.as_deref()
            && let Some(simpler) = crate::rich_media::simplify(source)
        {
            tracing::warn!("retrying Rich HTML without banner or custom emoji");
            unit.simple_rich = true;
            unit.rich_render = Some(simpler);
            unit.inline_snapshot = None;
            return true;
        }
        let plain = self.plain_fallback(id);
        if plain {
            tracing::warn!("rich form unavailable, switching to structured text");
        }
        plain
    }

    pub fn plain_fallback(&mut self, id: &str) -> bool {
        if let Some(unit) = self.units.get_mut(id) {
            if (unit.screen.rich_html.is_some() || unit.screen.markdown) && !unit.rich_failed {
                unit.rich_failed = true;
                unit.inline_snapshot = None;
                true
            } else {
                false
            }
        } else {
            false
        }
    }
    pub fn restrict_module(&self, id: &str, module: &str) -> Result<()> {
        let unit = self.units.get(id).context("form expired")?;
        unit.screen.restrict_module(module)
    }
    pub fn invalidate_module(&mut self, module: &str) {
        let ids: Vec<_> = self
            .units
            .iter()
            .filter(|(_, u)| {
                u.module.as_deref() == Some(module)
                    || u.gate.as_ref().and_then(|g| g.module.as_deref()) == Some(module)
                    || u.screen.buttons.iter().flatten().chain(u.screen.rich_buttons.iter()).any(
                        |key| matches!(&key.action,Some(Action::Module{module:m,..}) if m==module),
                    )
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            self.remove(&id);
        }
    }
    pub fn render(&mut self, id: &str, page: usize) -> Result<InputMessage> {
        self.clean();
        let unit = self.units.get_mut(id).context("form expired")?;
        unit.inline_snapshot = None;
        for token in unit.tokens.drain(..) {
            if !unit
                .editing_tokens
                .as_ref()
                .is_some_and(|tokens| tokens.contains(&token))
            {
                self.callbacks.remove(&token);
            }
        }
        let fallback = unit
            .rich_failed
            .then(|| {
                unit.screen.rich_html.as_ref().map(|source| {
                    crate::rich_html::fallback(
                        source,
                        &unit.screen.rich_buttons,
                        &unit.screen.rich_button_appearance,
                    )
                })
            })
            .flatten();
        let fallback_pages = fallback
            .as_ref()
            .map(|fallback| crate::rich_html::plain_pages(&fallback.text))
            .transpose()?;
        let pages = if let Some(pages) = &fallback_pages {
            vec![String::new(); pages.len()]
        } else if !unit.rich_failed && unit.screen.rich_html.is_some() {
            // Plain fallback pagination must not add a pager to a single rich article.
            vec![String::new()]
        } else if !unit.screen.gallery.is_empty() && unit.screen.pages.is_empty() {
            vec![unit.screen.text.clone(); unit.screen.gallery.len()]
        } else if unit.screen.markdown && !unit.rich_failed && unit.screen.pages.is_empty() {
            vec![unit.screen.text.clone()]
        } else if unit.screen.pages.is_empty() {
            crate::output::pages(&unit.screen.text)
        } else {
            unit.screen.pages.clone()
        };
        let page = page.min(pages.len().saturating_sub(1));
        unit.page = page;
        let mut rows = unit.screen.buttons.clone();
        let mut appearances = if unit.screen.button_appearance.is_empty() {
            unit.screen
                .buttons
                .iter()
                .map(|r| vec![crate::markup::Appearance::default(); r.len()])
                .collect::<Vec<_>>()
        } else {
            unit.screen.button_appearance.clone()
        };
        if unit.rich_failed {
            if let Some(fallback) = &fallback {
                let fallback_styles: Vec<_> = fallback
                    .rows
                    .iter()
                    .map(|row| row.iter().map(|key| key.appearance.clone()).collect())
                    .collect();
                rows = fallback.keys().into_iter().chain(rows).collect();
                appearances = fallback_styles.into_iter().chain(appearances).collect();
            } else {
                rows.extend(unit.screen.rich_buttons.chunks(2).map(|r| r.to_vec()));
                let rich_styles = if unit.screen.rich_button_appearance.is_empty() {
                    vec![crate::markup::Appearance::default(); unit.screen.rich_buttons.len()]
                } else {
                    unit.screen.rich_button_appearance.clone()
                };
                appearances.extend(rich_styles.chunks(2).map(|r| r.to_vec()));
            }
            unit.rich_render = None;
        } else if unit.screen.output_format == Some(crate::executor_output::PageFormat::Rich) {
            unit.rich_render = Some(pages[page].clone());
        } else if let Some(source) = &unit.screen.rich_html {
            let mut rich = source.clone();
            for (index, key) in unit.screen.rich_buttons.iter().enumerate() {
                let token = if let Some(action) = &key.action {
                    if !matches!(
                        action,
                        Action::Copy { .. } | Action::SwitchInline { .. } | Action::Disabled
                    ) {
                        let token = format!("f:{}", &crate::web::random_token()[..32]);
                        self.callbacks
                            .insert(token.clone(), (id.into(), action.clone()));
                        unit.tokens.push(token.clone());
                        Some(token)
                    } else {
                        None
                    }
                } else {
                    None
                };
                rich = rich.replace(
                    &crate::rich::marker(index),
                    &crate::rich::styled_button_html(
                        &key.text,
                        token.as_deref(),
                        key.url.as_deref(),
                        key.action.as_ref(),
                        unit.screen.rich_button_appearance.get(index),
                    ),
                );
            }
            let rich = crate::rich_html::to_rich(&rich);
            unit.rich_render = Some(if unit.simple_rich {
                crate::rich_media::simplify(&rich).unwrap_or(rich)
            } else {
                rich
            });
        }
        // Reserve room for the bottom keyboard and navigation, as upstream fit_keyboard does.
        let reserved = rows.iter().map(Vec::len).sum::<usize>()
            + usize::from(unit.screen.close_button)
            + if pages.len() > 1 {
                1 + usize::from(page > 0) + usize::from(page + 1 < pages.len())
            } else {
                0
            };
        if let Some(fallback) = &fallback {
            // Only extracted rows may be dropped; bottom controls must remain usable.
            let mut room = crate::rich_html::KEYBOARD_LIMIT.saturating_sub(
                reserved.saturating_sub(fallback.rows.iter().map(Vec::len).sum::<usize>()),
            );
            for row in rows.iter_mut().take(fallback.rows.len()) {
                row.truncate(room);
                room = room.saturating_sub(row.len());
            }
        }
        if pages.len() > 1 {
            let mut nav = vec![];
            let output = unit.screen.output_format.is_some();
            let disabled = || Key {
                text: "·".into(),
                action: Some(Action::Disabled),
                url: None,
            };
            if output && page == 0 {
                nav.push(disabled());
            }
            if page > 0 {
                nav.push(Key {
                    text: "‹".into(),
                    action: Some(Action::Page { page: page - 1 }),
                    url: None,
                });
            }
            nav.push(Key {
                text: format!("{} / {}", page + 1, pages.len()),
                action: Some(if output {
                    Action::Disabled
                } else {
                    Action::Page { page }
                }),
                url: None,
            });
            if page + 1 < pages.len() {
                nav.push(Key {
                    text: "›".into(),
                    action: Some(Action::Page { page: page + 1 }),
                    url: None,
                });
            }
            if output && page + 1 == pages.len() {
                nav.push(disabled());
            }
            rows.push(nav);
        }
        if unit.screen.close_button {
            rows.push(vec![Key {
                text: "✕".into(),
                action: Some(Action::Close),
                url: None,
            }]);
        }
        let mut keyboard = vec![];
        for (row_index, row) in rows.into_iter().enumerate() {
            let mut buttons = vec![];
            for key in row {
                if let Some(url) = key.url {
                    buttons.push(Button::url(key.text, url));
                } else if let Some(action) = key.action {
                    match action {
                        Action::Copy { text } => {
                            buttons.push(Button {
                                raw: grammers_client::tl::types::KeyboardInlineButton {
                                    text: key.text,
                                    r#type: grammers_client::tl::types::InlineButtonTypeCopy {
                                        copy_text: text,
                                    }
                                    .into(),
                                    style: None,
                                }
                                .into(),
                            });
                            continue;
                        }
                        Action::SwitchInline { query, same_chat } => {
                            buttons.push(if same_chat {
                                Button::switch(key.text, query)
                            } else {
                                Button::switch_elsewhere(key.text, query)
                            });
                            continue;
                        }
                        Action::Disabled => {
                            buttons.push(Button {
                                raw: grammers_client::tl::types::KeyboardInlineButton {
                                    text: key.text,
                                    r#type: grammers_client::tl::types::InlineButtonTypeCallback {
                                        data: vec![0],
                                        requires_password: false,
                                    }
                                    .into(),
                                    style: None,
                                }
                                .into(),
                            });
                            continue;
                        }
                        #[cfg(feature = "python")]
                        Action::PythonInput { .. } => {
                            let token = format!("pyi:{}", &crate::web::random_token()[..24]);
                            self.callbacks.insert(token.clone(), (id.into(), action));
                            unit.tokens.push(token.clone());
                            buttons.push(Button::switch(key.text, format!("{token} ")));
                            continue;
                        }
                        Action::Configure { ref operation, .. }
                            if matches!(operation, crate::config_ui::Operation::Input { .. }) =>
                        {
                            let token = format!("ci:{}", &crate::web::random_token()[..24]);
                            self.callbacks.insert(token.clone(), (id.into(), action));
                            unit.tokens.push(token.clone());
                            buttons.push(Button::switch(key.text, format!("{token} ")));
                            continue;
                        }
                        _ => {}
                    }
                    let token = format!("f:{}", &crate::web::random_token()[..32]);
                    self.callbacks
                        .insert(token.clone(), (id.to_owned(), action));
                    unit.tokens.push(token.clone());
                    buttons.push(Button::data(key.text, token.into_bytes()));
                }
            }
            if buttons.is_empty() {
                continue;
            }
            keyboard.push(buttons);
            if let Some(styles) = appearances.get(row_index) {
                for (button, style) in keyboard.last_mut().unwrap().iter_mut().zip(styles) {
                    style.apply(button)?;
                }
            }
        }
        let body = pages.get(page).cloned().unwrap_or_default();
        let body = if body.is_empty() {
            "\u{2060}".into()
        } else {
            body
        };
        let message = if let Some(pages) = fallback_pages {
            pages[page].clone()
        } else if let Some(rich) = unit.rich_render.as_ref().filter(|_| !unit.rich_failed) {
            InputMessage::new().rich_message(grammers_client::message::InputRichMessage::html(
                rich.clone(),
            ))
        } else if unit.screen.html {
            crate::emoji::input(&body)
        } else {
            InputMessage::new().text(body)
        };
        let message = message.link_preview(unit.screen.link_preview);
        Ok(if keyboard.is_empty() {
            message
        } else {
            message.reply_markup(ReplyMarkup::from_buttons(&keyboard))
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(feature = "python")]
    fn scoped_access_and_unload_hooks_follow_form_lifetime() {
        let mut forms = Forms::default();
        let create = |allow: Vec<i64>| Screen {
            text: "Click".into(),
            python_revision: Some(7),
            python_access: Some(PythonAccess {
                force_me: true,
                always_allow: allow,
                ..Default::default()
            }),
            buttons: vec![vec![
                Key {
                    text: "A".into(),
                    url: None,
                    action: Some(Action::Python {
                        token: 7,
                        handle: 1,
                        access: PythonAccess {
                            always_allow: vec![30],
                            ..Default::default()
                        },
                    }),
                },
                Key {
                    text: "B".into(),
                    url: None,
                    action: Some(Action::Python {
                        token: 7,
                        handle: 2,
                        access: Default::default(),
                    }),
                },
            ]],
            ..Default::default()
        };
        let (id, _) = forms.create(create(vec![20]), 10, vec![]).unwrap();
        forms.python_hooks.insert(id.clone(), 7);
        let tokens = forms.units[&id].tokens.clone();
        assert_eq!(
            forms.click(&tokens[0], 10).unwrap().python_override,
            Some(false)
        );
        assert_eq!(
            forms.click(&tokens[0], 30).unwrap().python_override,
            Some(true)
        );
        assert!(forms.click(&tokens[1], 30).is_err());
        assert_eq!(
            forms.click(&tokens[1], 20).unwrap().python_override,
            Some(true)
        );
        assert!(forms.click(&tokens[0], 50).is_err());
        forms.replace(&id, create(vec![])).unwrap();
        assert!(forms.click(&tokens[0], 20).is_err());
        let next = forms.units[&id].tokens[0].clone();
        assert!(forms.click(&next, 20).is_err());
        assert!(forms.expired_hooks().is_empty());
        forms.units.get_mut(&id).unwrap().expires = Instant::now();
        assert_eq!(forms.expired_hooks(), vec![(id, 7)]);
    }

    #[test]
    #[cfg(feature = "python")]
    fn python_input_checks_sender_and_expires_on_keyboard_change() {
        let mut forms = Forms::default();
        let screen = Screen {
            text: "Input".into(),
            close_button: false,
            buttons: vec![vec![Key {
                text: "Name".into(),
                url: None,
                action: Some(Action::PythonInput {
                    token: 1,
                    handle: 2,
                    access: Default::default(),
                    prompt: "Enter name".into(),
                }),
            }]],
            ..Default::default()
        };
        let (unit, _) = forms.create(screen, 42, vec![]).unwrap();
        forms.bind_inline_command(&unit, "sample").unwrap();
        forms.bind_chosen(&unit, 44, "sample", "other".into());
        forms.bind_chosen(&unit, 42, "wrong", "other".into());
        assert!(forms.inline_id(&unit).is_none());
        forms.bind_chosen(&unit, 42, "sample", "right".into());
        assert_eq!(forms.inline_id(&unit).as_deref(), Some("right"));
        let key = forms.units[&unit].tokens[0].clone();
        assert!(key.starts_with("pyi:"));
        assert!(forms.click(&key, 44).is_err());
        assert!(matches!(
            forms.click(&key, 42).unwrap().action,
            Action::PythonInput { handle: 2, .. }
        ));
        forms
            .replace(
                &unit,
                Screen {
                    text: "Done".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(forms.click(&key, 42).is_err());
    }
    #[test]
    fn markdown_form_uses_native_rich_transport_and_tracks_pages() {
        use grammers_client::tl::enums::{
            InputBotInlineMessage, InputBotInlineResult, InputRichMessage,
        };
        let mut forms = Forms::default();
        let (id, _) = forms
            .create(
                Screen {
                    markdown: true,
                    pages: vec!["**one**".into(), "# two".into()],
                    ..Default::default()
                },
                1,
                vec![],
            )
            .unwrap();
        let InputBotInlineResult::Result(item) = forms.inline_result(&id).unwrap() else {
            panic!()
        };
        let InputBotInlineMessage::RichMessage(msg) = item.send_message else {
            panic!()
        };
        assert!(matches!(msg.rich_message, InputRichMessage::Markdown(_)));
        assert!(msg.reply_markup.is_some());
        forms.render(&id, 1).unwrap();
        assert!(
            matches!(forms.rich_content(&id),Some(crate::bot_edits::RichText::Markdown{source}) if source=="# two")
        );
        assert!(forms.plain_fallback(&id));
        assert!(forms.rich_content(&id).is_none());
    }
    #[test]
    fn prepared_inline_snapshot_keeps_callbacks_and_cannot_replace_new_revision() {
        let (forms, id, token) = updater_fixture();
        let mut forms = forms.lock().unwrap();
        let before = forms.inline_result(&id).unwrap();
        let mut prepared = before.clone();
        let grammers_client::tl::enums::InputBotInlineResult::Result(article) = &mut prepared
        else {
            panic!()
        };
        article.title = Some("prepared media".into());
        forms.cache_prepared_result(&id, &before, prepared.clone());
        assert_eq!(forms.inline_result(&id).unwrap(), prepared);
        assert!(forms.click(&token, 1).is_ok());
        forms
            .replace(
                &id,
                Screen {
                    text: "new revision".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        let next = forms.inline_result(&id).unwrap();
        forms.cache_prepared_result(&id, &before, prepared);
        assert_eq!(forms.inline_result(&id).unwrap(), next);
        assert!(forms.click(&token, 1).is_err());
    }
    #[test]
    fn delivery_errors_preserve_server_rejection_and_are_consumed_once() {
        let (forms, id, _) = updater_fixture();
        let mut forms = forms.lock().unwrap();
        forms.record_delivery_error(
            &id,
            crate::botapi::ApiError {
                method: "answerInlineQuery".into(),
                kind: crate::botapi::ErrorKind::BadRequest,
                description: "RICH_MESSAGE_INVALID".into(),
                retry_after: None,
            },
        );
        assert!(crate::rich_html::rejected_api(
            &forms.take_delivery_error(&id).unwrap()
        ));
        assert!(forms.take_delivery_error(&id).is_none());
    }
    fn updater_fixture() -> (std::sync::Mutex<Forms>, String, String) {
        let mut forms = Forms::default();
        let (id, _) = forms
            .create(
                Screen {
                    text: "Update?".into(),
                    buttons: vec![vec![Key {
                        text: "Update".into(),
                        url: None,
                        action: Some(Action::Update {
                            current: "a".repeat(40),
                            incoming: "b".repeat(40),
                            retry: false,
                        }),
                    }]],
                    close_button: false,
                    ..Default::default()
                },
                1,
                vec![],
            )
            .unwrap();
        forms.inline_result(&id).unwrap();
        let token = forms.units[&id].tokens[0].clone();
        (std::sync::Mutex::new(forms), id, token)
    }
    #[test]
    fn failed_updater_edit_restores_displayed_action_tokens_and_inline_snapshot() {
        let (forms, id, shown) = updater_fixture();
        let snapshot = forms.lock().unwrap().inline_result(&id).unwrap();
        let edit = Edit::begin(&forms, &id).unwrap();
        forms
            .lock()
            .unwrap()
            .replace(
                &id,
                Screen {
                    text: "downloading".into(),
                    close_button: false,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(
            forms.lock().unwrap().click(&shown, 1).is_ok(),
            "visible tokens live until delivery"
        );
        assert!(forms.lock().unwrap().click(&shown, 2).is_err());
        // Simulated RPC rejection/timeout: return without committing the staged replacement.
        drop(edit);
        let mut forms = forms.lock().unwrap();
        assert!(matches!(
            forms.click(&shown, 1).unwrap().action,
            Action::Update { retry: false, .. }
        ));
        assert_eq!(forms.inline_result(&id).unwrap(), snapshot);
    }
    #[test]
    fn expired_menus_release_capacity_and_keep_live_callbacks() {
        let mut forms = Forms::default();
        let screen = Screen {
            text: "test".into(),
            buttons: vec![
                vec![
                    Key {
                        text: "More".into(),
                        url: None,
                        action: Some(Action::Restart)
                    };
                    8
                ];
                4
            ],
            close_button: false,
            ..Default::default()
        };
        let (live, _) = forms.create(screen.clone(), 1, vec![]).unwrap();
        let token = forms.units[&live].tokens[0].clone();
        for _ in 0..128 {
            forms.create(screen.clone(), 1, vec![]).unwrap();
        }
        let peak = forms.callbacks.capacity();
        assert_eq!(forms.callbacks.len(), 129 * 32);
        for (id, unit) in &mut forms.units {
            if id != &live {
                unit.expires = Instant::now();
            }
        }
        forms.clean();
        assert_eq!(forms.callbacks.len(), 32);
        assert!(forms.callbacks.capacity() < peak / 4);
        assert!(forms.units.capacity() < 64);
        assert!(matches!(
            forms.click(&token, 1).unwrap().action,
            Action::Restart
        ));
        forms.clear();
        assert_eq!((forms.units.capacity(), forms.callbacks.capacity()), (0, 0));
    }
    #[test]
    fn delivered_updater_edit_retires_only_the_previous_keyboard() {
        let (forms, id, shown) = updater_fixture();
        let edit = Edit::begin(&forms, &id).unwrap();
        forms
            .lock()
            .unwrap()
            .replace(
                &id,
                Screen {
                    text: "retry".into(),
                    buttons: vec![vec![Key {
                        text: "Retry".into(),
                        url: None,
                        action: Some(Action::Restart),
                    }]],
                    close_button: false,
                    ..Default::default()
                },
            )
            .unwrap();
        let next = forms.lock().unwrap().units[&id].tokens[0].clone();
        edit.commit();
        let mut forms = forms.lock().unwrap();
        assert!(forms.click(&shown, 1).is_err());
        assert!(matches!(
            forms.click(&next, 1).unwrap().action,
            Action::Restart
        ));
        assert_eq!(forms.callbacks.len(), 1);
    }
    #[test]
    fn aborted_or_closed_form_edits_never_resurrect_a_form() {
        let (forms, id, shown) = updater_fixture();
        let edit = Edit::begin(&forms, &id).unwrap();
        forms.lock().unwrap().render(&id, 0).unwrap();
        forms.lock().unwrap().remove(&id);
        drop(edit);
        let mut forms = forms.lock().unwrap();
        assert!(forms.click(&shown, 1).is_err());
        assert!(forms.callbacks.is_empty());
        assert!(forms.units.is_empty());
    }
    #[test]
    fn later_failed_progress_edit_cannot_restore_the_update_confirmation() {
        let (forms, id, shown) = updater_fixture();
        let edit = Edit::begin(&forms, &id).unwrap();
        forms
            .lock()
            .unwrap()
            .replace(&id, crate::update_ui::Ui { english: true }.progress(&[], 0))
            .unwrap();
        edit.commit();
        let progress = forms.lock().unwrap().units[&id].screen.text.clone();
        let edit = Edit::begin(&forms, &id).unwrap();
        forms
            .lock()
            .unwrap()
            .replace(
                &id,
                crate::update_ui::Ui { english: true }
                    .failed("build failed", Some((&"a".repeat(40), &"b".repeat(40)))),
            )
            .unwrap();
        let retry = forms.lock().unwrap().units[&id].tokens[0].clone();
        drop(edit);
        let mut forms = forms.lock().unwrap();
        assert_eq!(forms.units[&id].screen.text, progress);
        assert!(forms.click(&shown, 1).is_err());
        assert!(forms.click(&retry, 1).is_err());
        assert!(forms.callbacks.is_empty());
    }
    #[tokio::test]
    async fn cancelled_edit_restores_tokens_and_per_unit_lane_rejects_double_clicks() {
        let (forms, id, shown) = updater_fixture();
        let lock = forms.lock().unwrap().callback_lock(&id).unwrap();
        let lane = lock.try_lock().unwrap();
        assert!(lock.try_lock().is_err());
        let task = async {
            let _edit = Edit::begin(&forms, &id).unwrap();
            forms
                .lock()
                .unwrap()
                .replace(
                    &id,
                    Screen {
                        text: "pending".into(),
                        ..Default::default()
                    },
                )
                .unwrap();
            std::future::pending::<()>().await;
        };
        assert!(
            tokio::time::timeout(Duration::from_millis(1), task)
                .await
                .is_err()
        );
        assert!(forms.lock().unwrap().click(&shown, 1).is_ok());
        drop(lane);
        assert!(lock.try_lock().is_ok());
    }
    #[test]
    fn duplicate_inline_reads_preserve_rich_tokens_but_fallback_and_expiry_invalidate_them() {
        let mut builder = crate::rich::RichScreen::new();
        let tap = builder
            .tap(Key {
                text: "Go".into(),
                action: Some(Action::Close),
                url: None,
            })
            .unwrap();
        builder.html(&tap, "Go");
        let mut forms = Forms::default();
        let (id, _) = forms.create(builder.finish(), 1, vec![2]).unwrap();
        forms.inline_result(&id).unwrap();
        let tokens = forms.units[&id].tokens.clone();
        let rich = forms.rich_source(&id).unwrap();
        for _ in 0..3 {
            forms.inline_result(&id).unwrap();
        }
        assert_eq!(forms.units[&id].tokens, tokens);
        assert_eq!(forms.rich_source(&id).unwrap(), rich);
        assert!(forms.click(&tokens[0], 1).is_ok());
        assert!(forms.click(&tokens[0], 2).is_ok());
        assert!(forms.click(&tokens[0], 3).is_err());
        assert!(forms.plain_fallback(&id));
        forms.inline_result(&id).unwrap();
        assert!(forms.rich_source(&id).is_none());
        assert!(forms.click(&tokens[0], 1).is_err());
        let fallback_tokens = forms.units[&id].tokens.clone();
        forms.inline_result(&id).unwrap();
        assert_eq!(forms.units[&id].tokens, fallback_tokens);
        forms.units.get_mut(&id).unwrap().expires = Instant::now() - Duration::from_secs(1);
        assert!(
            forms.inline_result(&id).is_err(),
            "cached form must not outlive its TTL"
        );
        assert!(forms.click(&fallback_tokens[0], 1).is_err());
    }

    #[test]
    fn explicitly_removed_inline_form_is_not_returned_from_snapshot() {
        let mut forms = Forms::default();
        let (id, _) = forms
            .create(
                Screen {
                    text: "hi".into(),
                    ..Default::default()
                },
                1,
                vec![],
            )
            .unwrap();
        forms.inline_result(&id).unwrap();
        let token = forms.units[&id].tokens[0].clone();
        forms.remove(&id);
        assert!(forms.inline_result(&id).is_err());
        assert!(forms.click(&token, 1).is_err());
    }
    #[test]
    fn rich_taps_are_bound_and_plain_fallback_preserves_action() {
        let mut builder = crate::rich::RichScreen::new();
        let tap = builder
            .tap(Key {
                text: "Go".into(),
                action: Some(Action::Close),
                url: None,
            })
            .unwrap();
        builder.html(&tap, "Go");
        let mut forms = Forms::default();
        let (id, _) = forms.create(builder.finish(), 1, vec![]).unwrap();
        let rich = forms.rich_source(&id).unwrap();
        assert!(!rich.contains("{{atarustia:"));
        let token = forms.units[&id].tokens[0].clone();
        assert!(rich.contains(&token));
        assert!(forms.click(&token, 1).is_ok());
        assert!(forms.plain_fallback(&id));
        forms.render(&id, 0).unwrap();
        assert!(forms.rich_source(&id).is_none());
        assert!(forms.click(&token, 1).is_err());
        assert!(forms.units[&id].tokens.len() >= 2);
    }
    #[test]
    fn gallery_uses_media_results_and_limits() {
        let mut forms = Forms::default();
        let screen = Screen {
            text: "caption".into(),
            gallery: vec![
                crate::media::Media::from_url(
                    crate::file_id::FileKind::Photo,
                    "https://example.com/1.jpg",
                ),
                crate::media::Media::from_url(
                    crate::file_id::FileKind::Video,
                    "https://example.com/2.mp4",
                ),
            ],
            ..Default::default()
        };
        let (id, _) = forms.create(screen, 1, vec![]).unwrap();
        let result = forms.inline_result(&id).unwrap();
        assert!(
            matches!(result,grammers_client::tl::enums::InputBotInlineResult::Result(r) if r.r#type=="photo")
        );
        forms.render(&id, 1).unwrap();
        assert_eq!(
            forms.media(&id).unwrap().kind,
            crate::file_id::FileKind::Video
        );
        let invalid = Screen {
            gallery: vec![crate::media::Media::from_url(
                crate::file_id::FileKind::Photo,
                "https://example.com/a.jpg",
            )],
            rich_html: Some("<h1>rich</h1>".into()),
            ..Default::default()
        };
        assert!(invalid.validate().is_err());
    }
    #[test]
    fn closed_module_forms_and_privileged_actions() {
        let mut forms = Forms::default();
        let screen = Screen {
            text: "counter".into(),
            buttons: vec![vec![Key {
                text: "click".into(),
                action: Some(Action::Module {
                    module: "counter".into(),
                    function: "increment".into(),
                    args: serde_json::Value::Null,
                }),
                url: None,
            }]],
            ..Default::default()
        };
        screen.restrict_module("counter").unwrap();
        assert!(screen.restrict_module("other").is_err());
        let (id, _) = forms.create(screen, 1, vec![]).unwrap();
        forms.invalidate_module("counter");
        assert!(!forms.units.contains_key(&id));
        let privileged = Screen {
            buttons: vec![vec![Key {
                text: "change".into(),
                action: Some(Action::ConfigOpen {
                    module: "counter".into(),
                }),
                url: None,
            }]],
            ..Default::default()
        };
        assert!(privileged.restrict_module("counter").is_err());
    }
    #[test]
    fn ownership_expiry_and_replacement() {
        let mut f = Forms::default();
        let (id, _) = f
            .create(
                Screen {
                    text: "hi".into(),
                    ..Default::default()
                },
                1,
                vec![2],
            )
            .unwrap();
        let token = f.units[&id].tokens[0].clone();
        assert!(f.click(&token, 3).is_err());
        assert!(f.click(&token, 2).is_ok());
        f.render(&id, 0).unwrap();
        assert!(f.click(&token, 1).is_err());
        let token = f.units[&id].tokens[0].clone();
        f.units.get_mut(&id).unwrap().expires = Instant::now() - Duration::from_secs(1);
        assert!(f.click(&token, 1).is_err());
        assert!(f.callbacks.is_empty());
    }
    #[test]
    fn invalid_url_and_keyboard() {
        assert!(
            Screen {
                buttons: vec![vec![Key {
                    text: "bad".into(),
                    url: Some("javascript:alert(1)".into()),
                    action: None
                }]],
                ..Default::default()
            }
            .validate()
            .is_err()
        );
    }
    #[test]
    fn reply_inputs_are_scoped_to_user_and_chat() {
        let mut forms = Forms::default();
        let (id, _) = forms
            .create(
                Screen {
                    text: "settings".into(),
                    ..Default::default()
                },
                1,
                vec![],
            )
            .unwrap();
        forms
            .input(
                1,
                10,
                Prompt {
                    unit: id.clone(),
                    user: 1,
                    module: "hello".into(),
                    key: "greeting".into(),
                    expires: Instant::now() + Duration::from_secs(10),
                },
            )
            .unwrap();
        assert!(forms.take_input(2, 10, 1).is_none());
        assert!(forms.take_input(1, 10, 2).is_none());
        assert!(forms.take_input(1, 10, 1).is_some());
        assert!(forms.take_input(1, 10, 1).is_none());
        forms.remove(&id);
        assert!(forms.inputs.is_empty());
    }
}

#[test]
fn owner_confirmation_tokens_are_private_and_expire_on_cancel() {
    let mut forms = Forms::default();
    let screen = Screen {
        text: "Confirm".into(),
        buttons: vec![vec![Key {
            text: "Confirm".into(),
            url: None,
            action: Some(Action::Control(crate::control_ui::Control::ClearDb)),
        }]],
        close_button: false,
        ..Default::default()
    };
    let (id, _) = forms.create(screen, 1, vec![2]).unwrap();
    let token = forms.units[&id].tokens[0].clone();
    assert!(forms.click(&token, 2).is_err());
    assert!(forms.click(&token, 1).is_ok());
    forms.remove(&id);
    assert!(forms.click(&token, 1).is_err());
    assert!(serde_json::from_str::<Action>(r#"{"type":"control","value":"clear_db"}"#).is_err());
}
