//! Long results from the built-in executors. Inputs must already be redacted.
use crate::{commands::Context, forms::Screen, original::text, rich_html::to_rich};
use grammers_client::message::Message;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageFormat {
    Rich,
    Plain,
}
use PageFormat::{Plain, Rich};

fn escaped(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn units(s: &str) -> usize {
    s.encode_utf16().count()
}

fn block(title: &str, icon: &str, lang: &str, value: &str) -> String {
    format!(
        "{icon} <b>{title}</b>\n<pre><code class=\"language-{lang}\">{}</code></pre>",
        escaped(value)
    )
}

fn duration(elapsed: Duration, english: bool) -> String {
    let ms = elapsed.as_secs_f64() * 1000.;
    let (key, value) = if ms < 10. {
        ("ms", format!("{ms:.1}"))
    } else if ms < 999.5 {
        ("ms", format!("{ms:.0}"))
    } else {
        let s = format!("{:.2}", elapsed.as_secs_f64());
        ("sec", s.strip_suffix('0').unwrap_or(&s).to_string())
    };
    crate::original::message(english, "executor", key, &[value], &[])
}

struct Output {
    head_title: String,
    footer: String,
    lang: &'static str,
    header: String,
    title: String,
    icon: String,
    head_units: usize,
}

impl Output {
    fn new(command: &str, source: &str, english: bool, premium: bool, elapsed: Duration) -> Self {
        let lang = match command {
            "terminal" => "shell",
            "enode" => "javascript",
            "ecpp" => "cpp",
            "ec" => "c",
            _ => "rhai",
        };
        let label = |key| text(english, "executor", key);
        let head = label(if command == "terminal" {
            "r_command"
        } else {
            "r_code"
        });
        let title = label(if command == "e" {
            "r_result"
        } else {
            "r_output"
        });
        let emoji = |id: &str, alt: &str| {
            if premium {
                format!("<tg-emoji emoji-id=\"{id}\">{alt}</tg-emoji>")
            } else {
                alt.to_owned()
            }
        };
        let mut chars = source.chars();
        let mut short: String = chars.by_ref().take(1500).collect();
        if chars.next().is_some() {
            short.push('…');
        }
        let id = match command {
            "ec" => "4986046904228905931",
            "ecpp" => "4985844035743646190",
            "enode" => "4985643941807260310",
            _ => "6021607757457660145",
        };
        let header = block(&head, &emoji(id, "🖥"), lang, &short);
        let footer = if matches!(command, "e" | "terminal") {
            format!(
                "\n{} <b>{}:</b> <code>{}</code>",
                emoji("5807427071370075099", "⏱"),
                label("r_time"),
                duration(elapsed, english)
            )
        } else {
            String::new()
        };
        let head_units = units(&short)
            + units(&head)
            + units(&title)
            + 12
            + units(&crate::emoji::parse(&footer).0);
        Self {
            lang,
            head_title: head,
            footer,
            header,
            title,
            icon: emoji("6021773809483258483", "📤"),
            head_units,
        }
    }

    fn render(&self, body: &str, format: PageFormat) -> String {
        let html = format!(
            "{}\n{}{}",
            self.header,
            block(
                &self.title,
                &self.icon,
                self.lang,
                body.trim_end_matches('\n')
            ),
            self.footer
        );
        if format == Rich { to_rich(&html) } else { html }
    }

    fn screen(&self, body: &str, format: PageFormat) -> Option<Screen> {
        let room = match format {
            Rich => 32000usize.checked_sub(units(&self.render("", Rich)))?,
            Plain => 3900usize.checked_sub(self.head_units)?,
        };
        if room < 6 {
            return None;
        }
        let pages = split(body, room, format)?
            .into_iter()
            .map(|s| self.render(s, format))
            .collect();
        Some(Screen {
            pages,
            html: format == Plain,
            output_format: Some(format),
            ..Default::default()
        })
    }
}

// Keep complete lines when possible. Split oversized lines only at scalar boundaries,
// before HTML escaping, so an entity or a surrogate pair never straddles two pages.
fn split(body: &str, room: usize, format: PageFormat) -> Option<Vec<&str>> {
    let mut pages = Vec::new();
    let (mut start, mut used, mut line, mut cost) = (0, 0, 0, 0);
    for (i, c) in body.char_indices() {
        let weight = match (format, c) {
            (Rich, '&') => 5,
            (Rich, '<' | '>') => 4,
            _ => c.len_utf16(),
        };
        if weight > room {
            return None;
        }
        if cost + weight > room {
            if used > 0 {
                pages.push(&body[start..line]);
            }
            pages.push(&body[line..i]);
            start = i;
            line = i;
            used = 0;
            cost = 0;
        }
        cost += weight;
        if used + cost > room {
            pages.push(&body[start..line]);
            start = line;
            used = 0;
        }
        if pages.len() >= 50 {
            return None;
        }
        if c == '\n' {
            used += cost;
            cost = 0;
            line = i + 1;
        }
    }
    pages.push(&body[start..]);
    Some(pages)
}

pub async fn deliver(
    ctx: &Context,
    message: &Message,
    command: &str,
    source: &str,
    body: String,
    elapsed: Duration,
) -> anyhow::Result<()> {
    if units(&body) + units(source) < 4096 {
        if message.outgoing() {
            message.edit(body).await?;
        } else {
            message.reply(body).await?;
        }
        return Ok(());
    }
    let output = Output::new(
        command,
        source,
        ctx.db.language().starts_with("en"),
        ctx.db
            .get("RustRuntime", "premium")
            .as_bool()
            .unwrap_or(false),
        elapsed,
    );
    let bot = ctx.bot.read().await.clone();
    if let Some(bot) = bot {
        for format in [Rich, Plain] {
            if let Some(screen) = output.screen(&body, format) {
                match bot.form(ctx, message, screen).await {
                    Ok(()) => {
                        if message.outgoing() {
                            let _ = message.delete().await;
                        }
                        return Ok(());
                    }
                    Err(_) => tracing::debug!(?format, "executor pages unavailable"),
                }
            }
        }
    }
    let caption = format!("{}{}", output.header, output.footer);
    let (caption, data) = if units(&crate::emoji::parse(&caption).0) < 1024 {
        (crate::emoji::input(&caption), body)
    } else {
        let caption = ctx.original("translations", "too_long", &[]);
        let data = format!(
            "── {} ──\n{source}\n\n── {} ──\n{body}",
            output.head_title, output.title
        );
        (
            crate::emoji::input(&crate::original::emoji_html(
                &caption,
                ctx.db
                    .get("RustRuntime", "premium")
                    .as_bool()
                    .unwrap_or(false),
            )),
            data,
        )
    };
    let file = ctx
        .client
        .upload_stream(
            &mut data.as_bytes(),
            data.len(),
            "command_result.txt".into(),
        )
        .await?;
    let reply = if message.outgoing() {
        message.reply_to_message_id()
    } else {
        Some(message.id())
    };
    ctx.client
        .send_message(
            crate::telegram::peer(message).await?,
            caption.document(file).reply_to(reply),
        )
        .await?;
    if message.outgoing() {
        let _ = message.delete().await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_duration_and_large_header() {
        for (us, expected) in [
            (4200, "4.2 мс"),
            (37000, "37 мс"),
            (999600, "1.0 с"),
            (1424900, "1.42 с"),
        ] {
            assert_eq!(duration(Duration::from_micros(us), false), expected);
        }
        let out = Output::new(
            "e",
            &"<".repeat(5000),
            true,
            true,
            Duration::from_millis(500),
        );
        let screen = out.screen(&"<&>😀".repeat(20000), Rich).unwrap();
        assert!(screen.pages.len() > 5);
        for (i, p) in screen.pages.iter().enumerate() {
            assert!(units(p) <= 32000);
            if i + 1 < screen.pages.len() {
                assert!(units(p) > 30000);
            }
            assert!(p.contains("…</code></pre>") && p.contains("500 ms"));
        }
    }

    #[test]
    fn exact_boundaries_and_lines() {
        assert_eq!(
            split("abc\n12345\n😀", 6, Rich).unwrap(),
            ["abc\n", "12345\n", "😀"]
        );
        assert_eq!(split("a&<😀", 6, Rich).unwrap(), ["a&", "<😀"]);
        assert_eq!(split(&"x".repeat(300), 6, Plain).unwrap().len(), 50);
        assert!(split(&"x".repeat(301), 6, Plain).is_none());
    }
    #[test]
    fn output_navigation_and_fallback() {
        let out = Output::new("e", "<tag>&", true, true, Duration::from_millis(37));
        let body = "😀&<>\n".repeat(3000);
        let mut forms = crate::forms::Forms::default();
        for format in [Rich, Plain] {
            let screen = out.screen(&body, format).unwrap();
            let pages = screen.pages.clone();
            assert!(pages.len() > 1);
            let (id, _) = forms.create(screen, 1, vec![]).unwrap();
            use grammers_client::tl::enums::{InputBotInlineMessage, InputBotInlineResult};
            let InputBotInlineResult::Result(article) = forms.inline_result(&id).unwrap() else {
                panic!("expected article")
            };
            assert_eq!(
                matches!(article.send_message, InputBotInlineMessage::RichMessage(_)),
                format == Rich
            );
            for (i, page) in pages.iter().enumerate() {
                assert!(page.contains("&lt;tag&gt;&amp;") && page.contains("Result"));
                assert!(units(page) <= 32000);
                forms.render(&id, i).unwrap();
                assert_eq!(
                    forms.rich_source(&id).as_ref(),
                    (format == Rich).then_some(page)
                );
            }
        }
    }
}
