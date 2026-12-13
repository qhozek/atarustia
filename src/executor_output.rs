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

#[derive(Clone)]
struct Output {
    print: Option<(String, String, String)>,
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
            _ => "python",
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
            print: None,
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

    fn room(&self, format: PageFormat) -> Option<usize> {
        let room = match format {
            Rich => 32000usize.checked_sub(units(&self.render("", Rich)))?,
            Plain => 3900usize.checked_sub(self.head_units)?,
        };
        (room >= 6).then_some(room)
    }

    fn screen(&self, body: &str, format: PageFormat) -> Option<Screen> {
        let chunks = split(body, self.room(format)?, format)?;
        let mut pages: Vec<_> = chunks.iter().map(|s| self.render(s, format)).collect();
        if let Some((title, icon, stdout)) = &self.print {
            let secondary = Output {
                print: None,
                title: title.clone(),
                icon: icon.clone(),
                ..self.clone()
            };
            let next = split(stdout, secondary.room(format)?, format)?;
            // Join raw blocks before converting to Rich HTML. Conversion rewrites
            // line breaks around <pre>, so rendered headers cannot be spliced.
            let combined = format!(
                "{}\n{}\n{}{}",
                self.header,
                block(
                    &self.title,
                    &self.icon,
                    self.lang,
                    chunks.last()?.trim_end_matches('\n')
                ),
                block(title, icon, self.lang, next.first()?.trim_end_matches('\n')),
                self.footer
            );
            let combined = if format == Rich {
                to_rich(&combined)
            } else {
                combined
            };
            let fits = match format {
                Rich => units(&combined) <= 32000,
                Plain => units(&crate::emoji::parse(&combined).0) <= 3900,
            };
            if fits {
                *pages.last_mut()? = combined;
            }
            pages.extend(
                next.into_iter()
                    .skip(usize::from(fits))
                    .map(|s| secondary.render(s, format)),
            );
            if pages.len() > 50 {
                return None;
            }
        }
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
    deliver_long(ctx, message, source, body, output).await
}

async fn deliver_long(
    ctx: &Context,
    message: &Message,
    source: &str,
    body: String,
    output: Output,
) -> anyhow::Result<()> {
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
    let labeled = |body: &str| {
        let mut data = format!("── {} ──\n{body}", output.title);
        if let Some((title, _, stdout)) = &output.print {
            data.push_str(&format!("\n\n── {title} ──\n{stdout}"));
        }
        data
    };
    let (caption, data) = if units(&crate::emoji::parse(&caption).0) < 1024 {
        let data = if output.print.is_some() {
            labeled(&body)
        } else {
            body
        };
        (crate::emoji::input(&caption), data)
    } else {
        let caption = ctx.original("translations", "too_long", &[]);
        let data = format!(
            "── {} ──\n{source}\n\n{}",
            output.head_title,
            labeled(&body)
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

#[cfg(feature = "python")]
fn python_html(eval: &crate::python::Evaluation, english: bool, elapsed: Duration) -> String {
    let label =
        |key, args: &[String]| crate::original::message(english, "executor", key, args, &[]);
    let mut args = vec![
        "6021607757457660145".into(),
        "python".into(),
        escaped(&eval.source),
    ];
    let mut html = if let Some(error) = &eval.error {
        args.extend(["error".into(), escaped(error)]);
        label("err", &args)
    } else {
        let mut html = label("eval_py", &args);
        if let Some(result) = &eval.result {
            html.push_str(&label("eval_result", &["python".into(), escaped(result)]));
        }
        html
    };
    if !eval.stdout.is_empty() {
        html.push_str(&label(
            "print_outp",
            &["python".into(), escaped(&eval.stdout)],
        ));
    }
    if eval.error.is_none() {
        html.push_str(&label("time_exec", &[duration(elapsed, english)]));
    }
    html
}

#[cfg(feature = "python")]
pub(crate) async fn python(
    ctx: &Context,
    message: &Message,
    eval: crate::python::Evaluation,
    elapsed: Duration,
) -> anyhow::Result<()> {
    let english = ctx.db.language().starts_with("en");
    let premium = ctx
        .db
        .get("RustRuntime", "premium")
        .as_bool()
        .unwrap_or(false);
    // Avoid parsing an unbounded result as one Telegram message.
    if [&eval.source, &eval.stdout]
        .into_iter()
        .chain(eval.result.iter())
        .chain(eval.error.iter())
        .all(|part| part.len() <= 4 * 4096)
    {
        let html = python_html(&eval, english, elapsed);
        let normalized = crate::original::emoji_html(&html, premium);
        if units(&crate::emoji::parse(&normalized).0) <= 4096 {
            message
                .edit(crate::emoji::input(&normalized).link_preview(false))
                .await?;
            return Ok(());
        }
    }
    let (output, body) = python_pages(&eval, english, premium, elapsed);
    deliver_long(ctx, message, &eval.source, body, output).await
}

#[cfg(feature = "python")]
fn python_pages(
    eval: &crate::python::Evaluation,
    english: bool,
    premium: bool,
    elapsed: Duration,
) -> (Output, String) {
    let mut output = Output::new("e", &eval.source, english, premium, elapsed);
    let icon = |id: &str, alt: &str| {
        if premium {
            format!("<tg-emoji emoji-id=\"{id}\">{alt}</tg-emoji>")
        } else {
            alt.into()
        }
    };
    let print = text(english, "executor", "r_print");
    let print_icon = icon("6026306644953012956", "🔣");
    if eval.error.is_some() {
        output.title = text(english, "executor", "r_error");
        output.icon = icon("6028583295447472629", "🛑");
        output.footer.clear();
    }
    let body = if let Some(value) = eval.error.as_ref().or(eval.result.as_ref()) {
        if !eval.stdout.is_empty() {
            output.print = Some((print, print_icon, eval.stdout.clone()));
        }
        value.clone()
    } else {
        output.title = print;
        output.icon = print_icon;
        eval.stdout.clone()
    };
    (output, body)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "python")]
    #[test]
    fn python_blocks_escape_code_and_keep_print_separate() {
        let mut eval = crate::python::Evaluation {
            source: "print('<&>')\n42".into(),
            result: Some("42".into()),
            stdout: "<&>\n".into(),
            error: None,
        };
        let time = Duration::from_millis(37);
        let html = python_html(&eval, false, time);
        assert!(html.contains("Результат") && html.contains("Print") && html.contains("37 мс"));
        assert_eq!(html.matches("&lt;&amp;&gt;").count(), 2);
        for premium in [true, false] {
            for format in [Rich, Plain] {
                let (out, body) = python_pages(&eval, true, premium, time);
                let screen = out.screen(&body, format).unwrap();
                assert_eq!(screen.pages.len(), 1);
                let page = &screen.pages[0];
                assert_eq!(page.matches("language-python").count(), 3);
                assert_eq!(page.matches("37 ms").count(), 1);
                assert_eq!(page.contains("<tg-emoji"), premium);
            }
        }
        eval.result = None;
        assert!(!python_html(&eval, false, time).contains("Результат"));
        eval.error = Some("ValueError: <test>".to_string());
        eval.stdout = "😀abc\n".repeat(8000);
        let html = python_html(&eval, false, time);
        assert!(html.contains("ValueError: &lt;test&gt;") && !html.contains("37 мс"));
        for format in [Rich, Plain] {
            let (out, body) = python_pages(&eval, true, false, time);
            let screen = out.screen(&body, format).unwrap();
            assert!(screen.pages.len() > 1);
            assert_eq!(screen.pages.join("").matches("😀abc").count(), 8000);
        }
    }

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
