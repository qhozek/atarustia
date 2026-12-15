//! Shared screen/storage adapters. The configurator itself lives in config_ui.
use crate::{commands::Context, forms::Screen};
use anyhow::{Context as _, Result};
use serde_json::Value;
pub fn help(ctx: &Context, module: Option<&str>) -> Result<Screen> {
    crate::help::render(
        &crate::help::catalog(ctx),
        &crate::help::State::parse(module.unwrap_or(""))?,
        crate::help::Ui {
            english: ctx.db.language().starts_with("en"),
            premium: crate::config_ui::ui(ctx).premium,
        },
        &ctx.db.prefix(),
        ctx.username.as_deref().unwrap_or("bot"),
        true,
        false,
        &serde_json::from_value(ctx.db.get("Settings", "aliases")).unwrap_or_default(),
        &crate::info::Config::load(&ctx.db)?.help_banner_url,
    )
}
pub fn config(ctx: &Context, args: &str) -> Result<Screen> {
    let args = crate::config_ui::arguments(args);
    crate::config_ui::build(
        ctx,
        &crate::config_ui::State {
            module: args.first().cloned(),
            parameter: args.get(1).cloned(),
            ..Default::default()
        },
        None,
    )
}
pub fn config_for_unit(ctx: &Context, module: &str, unit: &str) -> Result<Screen> {
    crate::config_ui::build(
        ctx,
        &crate::config_ui::State {
            module: (!module.is_empty()).then(|| module.into()),
            ..Default::default()
        },
        Some(unit),
    )
}
fn config_namespace(ctx: &Context, module: &str) -> String {
    #[cfg(feature = "python")]
    if let Some(plugin) = ctx.modules.lock().unwrap().python.get(module) {
        return plugin.class_name.clone();
    }
    #[cfg(not(feature = "python"))]
    let _ = ctx;
    module.to_owned()
}

pub(crate) fn saved_config(ctx: &Context, module: &str) -> Value {
    let namespace = config_namespace(ctx, module);
    let value = ctx.db.get(&namespace, "__config__");
    // Early bridge builds stored Python options under the translated display name.
    if value.is_null() && namespace != module {
        ctx.db.get(module, "__config__")
    } else {
        value
    }
}

pub fn set_config(ctx: &Context, module: &str, key: &str, value: Value) -> Result<()> {
    let (mut config, defaults, validators) = config_data(ctx, module)?;
    let old = config.clone();
    let value = if module == crate::info::MODULE
        && matches!(key, "banner_url" | "help_banner_url")
        && value == ""
    {
        value
    } else if value.is_null() && defaults.get(key).is_some_and(Value::is_null) {
        Value::Null
    } else if let Some(v) = validators.get(key) {
        v.validate(crate::config_ui::config_value(value, Some(v)))?
    } else {
        value
    };
    let object = config
        .as_object_mut()
        .context("invalid module configuration")?;
    anyhow::ensure!(object.contains_key(key), "unknown config key");
    object.insert(key.into(), value);
    if module == crate::info::MODULE {
        serde_json::from_value::<crate::info::Config>(select_banners(config.clone(), true)?)?
            .validate()?;
    }
    if module == crate::update_ui::MODULE {
        let _: crate::update_ui::Config = serde_json::from_value(config.clone())?;
    }
    if module == "Tester" {
        serde_json::from_value::<crate::presentation::PingConfig>(select_banners(
            config.clone(),
            false,
        )?)?
        .validate()?;
    }
    let notify = old != config && ctx.modules.lock().unwrap().package(module).is_some();
    let namespace = config_namespace(ctx, module);
    ctx.db.transaction(|data| {
        data.entry(namespace)
            .or_insert_with(|| serde_json::json!({}))
            .as_object_mut()
            .context("invalid module namespace")?
            .insert("__config__".into(), config.clone());
        if notify {
            let changes = data
                .entry("RustModuleConfigChanges")
                .or_insert_with(|| serde_json::json!({}))
                .as_object_mut()
                .context("invalid config queue")?;
            let old = changes
                .get(module)
                .and_then(|v| v.get("old"))
                .cloned()
                .unwrap_or(old);
            changes.insert(module.into(), serde_json::json!({"old":old,"new":config}));
        }
        Ok(())
    })
}
pub fn apply_config(
    ctx: &Context,
    module: &str,
    key: &str,
    step: Option<i64>,
    reset: bool,
) -> Result<()> {
    let (config, defaults, _) = config_data(ctx, module)?;
    let value = config.get(key).context("option removed")?;
    let value = if reset {
        defaults.get(key).context("no default value")?.clone()
    } else if let Some(step) = step {
        serde_json::json!(
            value
                .as_i64()
                .context("option is not an integer")?
                .checked_add(step)
                .context("integer overflow")?
        )
    } else {
        Value::Bool(!value.as_bool().context("option is not a boolean")?)
    };
    set_config(ctx, module, key, value)
}
pub(crate) const COMMAND_EMOJI: &str = "<tg-emoji emoji-id=5197195523794157505>▫️</tg-emoji>";
type ConfigData = (
    Value,
    Value,
    std::collections::BTreeMap<String, crate::validators::Validator>,
);
fn links() -> crate::validators::Validator {
    use crate::validators::Validator;
    Validator::Series {
        item: Box::new(Validator::Link),
        min_len: Some(1),
        max_len: None,
    }
}

// Preserve lists in storage and the editor. Only a rendered card needs one URL.
pub(crate) fn select_banners(mut config: Value, info: bool) -> Result<Value> {
    use rand::seq::SliceRandom;
    for key in ["banner_url", "help_banner_url"] {
        if let Some(items) = config[key].as_array() {
            for item in items {
                let url = item.as_str().context("expected banner URL")?;
                if info {
                    crate::info::validate_banner(url)?;
                } else {
                    crate::validators::Validator::Link.validate(item.clone())?;
                }
            }
            config[key] = items
                .choose(&mut rand::thread_rng())
                .context("empty banner list")?
                .clone();
        }
    }
    Ok(config)
}

fn banner_values(saved: &Value, mut values: Value) -> Value {
    for key in ["banner_url", "help_banner_url"] {
        if saved[key].is_array() {
            values[key] = saved[key].clone();
        } else if values[key].as_str().is_some_and(|s| !s.is_empty()) {
            values[key] = serde_json::json!([values[key]]);
        }
    }
    values
}

pub fn config_data(ctx: &Context, module: &str) -> Result<ConfigData> {
    use crate::validators::Validator;
    if module == "Loader" || module == "Executor" {
        let (defaults, validators) = if module == "Loader" {
            (
                serde_json::json!({"share_link": false, "command_emoji": COMMAND_EMOJI}),
                std::collections::BTreeMap::from([("share_link".into(), Validator::Boolean)]),
            )
        } else {
            (
                serde_json::json!({"FLOOD_WAIT_PROTECT": 2, "hide_phone": true}),
                std::collections::BTreeMap::from([
                    (
                        "FLOOD_WAIT_PROTECT".into(),
                        Validator::Integer {
                            min: Some(0),
                            max: None,
                        },
                    ),
                    ("hide_phone".into(), Validator::Boolean),
                ]),
            )
        };
        let mut values = defaults.clone();
        let saved = saved_config(ctx, module);
        for (key, value) in values.as_object_mut().unwrap() {
            if let Some(old) = saved.get(key) {
                *value = old.clone();
            }
        }
        return Ok((values, defaults, validators));
    }
    if module == crate::update_ui::MODULE {
        return Ok((
            serde_json::to_value(crate::update_ui::Config::load(&ctx.db)?)?,
            serde_json::to_value(crate::update_ui::Config::default())?,
            std::collections::BTreeMap::from([("update_notifications".into(), Validator::Boolean)]),
        ));
    }
    if module == crate::info::MODULE {
        return Ok((
            banner_values(
                &saved_config(ctx, module),
                serde_json::to_value(crate::info::Config::load(&ctx.db)?)?,
            ),
            banner_values(
                &Value::Null,
                serde_json::to_value(crate::info::Config::default())?,
            ),
            std::collections::BTreeMap::from([
                ("banner_url".into(), links()),
                ("help_banner_url".into(), links()),
                ("rich_mode".into(), Validator::Boolean),
                ("quote_media".into(), Validator::Boolean),
                ("invert_media".into(), Validator::Boolean),
            ]),
        ));
    }
    if module == "Settings" {
        let defaults = serde_json::json!({"allow_nonstandart_prefixes":false,"alias_emoji":"<tg-emoji emoji-id=4974259868996207180>▪️</tg-emoji>"});
        let mut values = defaults.clone();
        if let Some(saved) = ctx.db.get("Settings", "__config__").as_object() {
            for (k, v) in saved {
                values[k] = v.clone();
            }
        }
        return Ok((
            values,
            defaults,
            std::collections::BTreeMap::from([(
                "allow_nonstandart_prefixes".into(),
                Validator::Boolean,
            )]),
        ));
    }
    if module == "Tester" {
        return Ok((
            banner_values(
                &saved_config(ctx, module),
                serde_json::to_value(crate::presentation::PingConfig::load(&ctx.db)?)?,
            ),
            serde_json::to_value(crate::presentation::PingConfig::default())?,
            std::collections::BTreeMap::from([
                ("banner_url".into(), links()),
                ("force_send_all".into(), Validator::Boolean),
                ("ignore_common".into(), Validator::Boolean),
                ("disable_internet_warn".into(), Validator::Boolean),
                (
                    "hint".into(),
                    Validator::String {
                        min_len: None,
                        max_len: None,
                    },
                ),
                (
                    "tglog_level".into(),
                    Validator::Choice {
                        values: [
                            "ALL", "DEBUG", "INFO", "WARNING", "ERROR", "CRITICAL", "DISABLE",
                        ]
                        .into_iter()
                        .map(Value::from)
                        .collect(),
                    },
                ),
                ("rich_mode".into(), Validator::Boolean),
                ("quote_media".into(), Validator::Boolean),
                ("invert_media".into(), Validator::Boolean),
                (
                    "custom_message".into(),
                    Validator::String {
                        min_len: None,
                        max_len: Some(16384),
                    },
                ),
                (
                    "ping_emoji".into(),
                    Validator::String {
                        min_len: None,
                        max_len: Some(64),
                    },
                ),
            ]),
        ));
    }
    let (kind, package) = ctx
        .modules
        .lock()
        .unwrap()
        .config_manifests()
        .into_iter()
        .find(|(_, p)| p.name == module)
        .context("unknown module")?;
    let values = configured_values(ctx, &package, kind);
    Ok((values, package.config, package.validators))
}

pub(crate) fn configured_values(
    ctx: &Context,
    package: &crate::modules::Manifest,
    kind: &str,
) -> Value {
    let mut values = package.config.clone();
    if let Some(saved) = saved_config(ctx, &package.name).as_object() {
        for (k, v) in saved {
            // An upgraded library may have removed a previously hidden option.
            if kind != "library" || values.get(k).is_some() {
                values[k] = v.clone();
            }
        }
    }
    values
}
