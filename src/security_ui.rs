//! Render security groups and targeted access with the upstream language packs.
use crate::{
    commands::Context,
    control_ui::{Control, button, display_name, done, key, screen},
    forms::{Action, Screen},
    output::escape,
    security::{self, Rule, RuleKind, SecurityGroup, TargetRule},
    security_commands::resolve_user,
};
use anyhow::Result;
use grammers_client::message::Message;

fn tr(ctx: &Context, key: &str, args: &[String]) -> String {
    ctx.original("ataraxia_security", key, args)
}
fn kind(rule: &Rule) -> &'static str {
    match rule.kind {
        RuleKind::Command => "command",
        RuleKind::Module => "module",
        RuleKind::Inline => "inline",
    }
}
fn line(ctx: &Context, rule: &Rule) -> String {
    let end = if rule.expires == 0 {
        tr(ctx, "forever", &[])
    } else {
        let date = chrono::DateTime::from_timestamp(rule.expires as i64, 0)
            .map(|d| d.format("%Y-%m-%d %H:%M:%S UTC").to_string())
            .unwrap_or_default();
        format!("{} {date}", tr(ctx, "until", &[]))
    };
    format!(
        "<tg-emoji emoji-id=\"4974307891025543730\">▫️</tg-emoji> <b>{}</b> <code>{}</code> <b>{end}</b>",
        tr(ctx, kind(rule), &[]),
        escape(&rule.name)
    )
}

pub async fn group(ctx: &Context, m: &Message, cmd: &str, args: &str) -> Result<Screen> {
    let t = |k, a: &[String]| tr(ctx, k, a);
    let mut groups = security::groups(&ctx.db);
    for group in groups.values_mut() {
        group.permissions.retain(Rule::active);
    }
    if cmd == "sgroups" {
        let list = groups
            .values()
            .map(|g| {
                t(
                    "sgroup_li",
                    &[
                        escape(&g.name),
                        g.users.len().to_string(),
                        g.permissions.len().to_string(),
                    ],
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        return Ok(done(t("sgroups_list", &[list])));
    }
    let mut parts = args.split_whitespace();
    let Some(name) = parts.next() else {
        return Ok(done(t("no_args", &[])));
    };
    let label = escape(name);
    let response = |k| done(t(k, std::slice::from_ref(&label)));
    if cmd == "newsgroup" {
        if !security::group_name(args) || !args.chars().all(char::is_alphanumeric) {
            return Ok(done(t("invalid_name", &[])));
        }
        if groups.contains_key(name) {
            return Ok(response("sgroup_already_exists"));
        }
        groups.insert(
            name.into(),
            SecurityGroup {
                name: name.into(),
                users: vec![],
                permissions: vec![],
            },
        );
        ctx.db.set(
            "atarustia.security",
            "sgroups",
            serde_json::to_value(groups)?,
        )?;
        return Ok(response("created_sgroup"));
    }
    if matches!(cmd, "delsgroup" | "sgroup") && name != args {
        return Ok(done(t("sgroup_not_found", &[escape(args)])));
    }
    let Some(g) = groups.get_mut(name) else {
        return Ok(response("sgroup_not_found"));
    };
    match cmd {
        "sgroup" => {
            let mut users = Vec::new();
            for id in &g.users {
                users.push(t("li", &[id.to_string(), display_name(ctx, *id).await]));
            }
            let users = if users.is_empty() {
                t("no_users", &[])
            } else {
                t("users_list", &[users.join("\n")])
            };
            let rights = if g.permissions.is_empty() {
                t("no_permissions", &[])
            } else {
                t(
                    "permissions_list",
                    &[g.permissions
                        .iter()
                        .map(|r| line(ctx, r))
                        .collect::<Vec<_>>()
                        .join("\n")],
                )
            };
            Ok(done(t("sgroup_info", &[label, users, rights])))
        }
        "delsgroup" => {
            groups.remove(name);
            ctx.db.set(
                "atarustia.security",
                "sgroups",
                serde_json::to_value(groups)?,
            )?;
            Ok(response("deleted_sgroup"))
        }
        "sgroupadd" | "sgroupdel" => {
            let value = parts.next();
            if parts.next().is_some() {
                return Ok(done(t("no_user", &[])));
            }
            let Ok(id) = resolve_user(ctx, m, value).await else {
                return Ok(done(t("no_user", &[])));
            };
            let user = display_name(ctx, id).await;
            // Resolve network identities before modifying the current saved group.
            let mut groups = security::groups(&ctx.db);
            let Some(group) = groups.get_mut(name) else {
                return Ok(response("sgroup_not_found"));
            };
            let result = match (cmd == "sgroupadd", group.users.contains(&id)) {
                (true, true) => "user_already_in_sgroup",
                (false, false) => "user_not_in_sgroup",
                (true, false) => {
                    group.users.push(id);
                    "user_added_to_sgroup"
                }
                (false, true) => {
                    group.users.retain(|v| *v != id);
                    "user_removed_from_sgroup"
                }
            };
            ctx.db.set(
                "atarustia.security",
                "sgroups",
                serde_json::to_value(groups)?,
            )?;
            Ok(done(t(result, &[user, label])))
        }
        _ => unreachable!(),
    }
}

fn duration(s: &str) -> Option<u64> {
    if let Ok(n) = s.parse() {
        return Some(n);
    }
    let multiplier = match s.as_bytes().last()? {
        b'd' => 86400,
        b'h' => 3600,
        b'm' => 60,
        b's' => 1,
        _ => return None,
    };
    s[..s.len() - 1]
        .parse::<u64>()
        .ok()?
        .checked_mul(multiplier)
}
fn duration_text(ctx: &Context, seconds: u64) -> String {
    if seconds == 0 {
        return tr(ctx, "forever", &[]);
    }
    let (unit, size) = [
        ("day", 86400),
        ("hour", 3600),
        ("minute", 60),
        ("second", 1),
    ]
    .into_iter()
    .find(|(_, s)| *s <= seconds)
    .unwrap();
    let n = seconds / size;
    format!(
        "{} {n} {}",
        tr(ctx, "for", &[]),
        tr(ctx, &format!("{unit}{}", if n > 1 { "s" } else { "" }), &[])
    )
}

pub async fn target(ctx: &Context, m: &Message, cmd: &str, args: &str) -> Result<Screen> {
    let t = |k, a: &[String]| tr(ctx, k, a);
    let fail = |k| Ok(done(t(k, &[])));
    if args.is_empty() && cmd == "tsec" {
        let rules: Vec<TargetRule> =
            serde_json::from_value(ctx.db.get("atarustia.security", "targeted"))
                .unwrap_or_default();
        let mut lines: Vec<_> = rules
            .iter()
            .filter(|v| v.rule.active())
            .map(|r| format!("<code>{}</code> {}", r.target, line(ctx, &r.rule)))
            .collect();
        for group in security::groups(&ctx.db).values() {
            for rule in group.permissions.iter().filter(|r| r.active()) {
                lines.push(format!(
                    "<code>{}</code> {}",
                    escape(&group.name),
                    line(ctx, rule)
                ));
            }
        }
        let legacy: Vec<security::Grant> =
            serde_json::from_value(ctx.db.get("atarustia.security", "grants")).unwrap_or_default();
        for grant in legacy
            .into_iter()
            .filter(|g| g.expires == 0 || g.expires > security::now())
        {
            if let Some(id) = grant.user.or(grant.chat) {
                lines.push(format!(
                    "<code>{id}</code> {}",
                    line(
                        ctx,
                        &Rule {
                            kind: RuleKind::Command,
                            name: grant.command,
                            expires: grant.expires
                        }
                    )
                ));
            }
        }
        return Ok(done(t("rules", &[lines.join("\n")])));
    }
    let mut words: Vec<_> = args.split_whitespace().collect();
    if words.is_empty() {
        return fail("no_target");
    }
    let role = match words[0] {
        "user" | "chat" => words.remove(0),
        "group" | "sgroup" => {
            words.remove(0);
            "group"
        }
        _ if words[0].parse::<i64>().is_ok() && words.len() == 3 && cmd == "tsec" => "user",
        _ => return fail("no_target"),
    };
    let seconds = if cmd == "tsec"
        && words.len() > 1
        && let Some(n) = duration(words.last().unwrap())
    {
        words.pop();
        n
    } else {
        0
    };
    let raw = if cmd == "tsecclr" {
        ""
    } else if let Some(rule) = words.pop() {
        rule
    } else {
        return fail("no_rule");
    };
    if words.len() > 1 {
        return fail("no_rule");
    }
    let (target, url, label) = match role {
        "group" => {
            let Some(name) = words.first() else {
                return fail("no_target");
            };
            if !security::groups(&ctx.db).contains_key(*name) {
                return Ok(done(t("sgroup_not_found", &[escape(name)])));
            }
            (name.to_string(), String::new(), escape(name))
        }
        "chat" => {
            let id = match words.first() {
                None => m.peer_id().bot_api_dialog_id_unchecked(),
                Some(s) => s.parse::<i64>().unwrap_or_default(),
            };
            if id >= 0 {
                return fail("no_target");
            }
            (
                id.to_string(),
                format!(
                    "https://t.me/c/{}",
                    id.to_string()
                        .trim_start_matches("-100")
                        .trim_start_matches('-')
                ),
                id.to_string(),
            )
        }
        _ => {
            let Ok(id) = resolve_user(ctx, m, words.first().copied()).await else {
                return fail("no_user");
            };
            if cmd == "tsec" && security::owners(&ctx.db, ctx.owner).contains(&id) {
                return fail("owner_target");
            }
            (
                id.to_string(),
                format!("tg://user?id={id}"),
                display_name(ctx, id).await,
            )
        }
    };
    let raw = raw.trim_start_matches(&ctx.db.prefix());
    if cmd != "tsec" {
        let args = format!("{role} {target} {raw}");
        crate::security_commands::execute(ctx, m, cmd, args.trim()).await?;
        return Ok(done(if cmd == "tsecclr" {
            t("rules_removed", &[url, label])
        } else {
            t("rule_removed", &[url, label, escape(raw)])
        }));
    }
    let raw = if let Some(inline) = raw.strip_prefix('@') {
        format!("inline/{inline}")
    } else if ctx
        .modules
        .lock()
        .unwrap()
        .list()
        .iter()
        .any(|entry| entry.name == raw)
    {
        format!("module/{raw}")
    } else {
        raw.to_owned()
    };
    let Ok(rule) = security::parse_rule(&raw, seconds) else {
        return fail("no_rule");
    };
    if crate::security_commands::check_rule(ctx, &rule).is_err() {
        return fail("no_rule");
    }
    if role == "chat" && rule.kind == RuleKind::Inline {
        return fail("chat_inline");
    }
    let description = vec![
        t(if role == "group" { "sgroup" } else { role }, &[]),
        url,
        label,
        t(kind(&rule), &[]),
        escape(&rule.name),
        duration_text(ctx, seconds),
    ];
    let action = Control::Grant(
        format!("{role} {target} {raw} {seconds}"),
        description.clone(),
    );
    Ok(screen(
        t("confirm_rule", &description),
        vec![vec![
            button(t("confirm_btn", &[]), action),
            key(t("cancel_btn", &[]), Action::Close),
        ]],
    ))
}

#[test]
fn duration_suffixes_are_strict() {
    assert_eq!(duration("1d"), Some(86400));
    assert_eq!(duration("30m"), Some(1800));
    assert_eq!(duration("5h"), Some(18000));
    assert_eq!(duration("1x"), None);
    assert_eq!(duration("18446744073709551615d"), None);
}
