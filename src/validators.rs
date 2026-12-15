use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Validator {
    Boolean,
    Integer {
        min: Option<i64>,
        max: Option<i64>,
    },
    Float {
        min: Option<f64>,
        max: Option<f64>,
    },
    String {
        min_len: Option<usize>,
        max_len: Option<usize>,
    },
    Choice {
        values: Vec<Value>,
    },
    MultiChoice {
        values: Vec<Value>,
    },
    Series {
        item: Box<Validator>,
        min_len: Option<usize>,
        max_len: Option<usize>,
    },
    Link,
    TelegramId,
    EntityLike,
    RegExp {
        regex: String,
        #[serde(default)]
        flags: u32,
        #[serde(default)]
        description: Value,
    },
    Emoji {
        min_len: Option<usize>,
        max_len: Option<usize>,
    },
    FixedInteger {
        digits: usize,
        min: Option<i64>,
        max: Option<i64>,
    },
    Hidden {
        inner: Box<Validator>,
    },
    Union {
        items: Vec<Validator>,
    },
    None,
}
fn scalar(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| value.to_string())
}

impl Validator {
    pub fn validate(&self, value: Value) -> Result<Value> {
        self.validate_inner(value, 0)
    }
    fn validate_inner(&self, value: Value, depth: usize) -> Result<Value> {
        ensure!(depth < 16, "validator nesting too deep");
        let value = match self {
            Self::Boolean => match value {
                Value::Bool(_) => value,
                Value::Number(ref n) if n.as_i64() == Some(1) => Value::Bool(true),
                Value::Number(ref n) if n.as_i64() == Some(0) => Value::Bool(false),
                Value::String(ref s)
                    if matches!(s.to_lowercase().as_str(), "true" | "yes" | "on" | "1" | "y") =>
                {
                    Value::Bool(true)
                }
                Value::String(ref s)
                    if matches!(
                        s.to_lowercase().as_str(),
                        "false" | "no" | "off" | "0" | "n"
                    ) =>
                {
                    Value::Bool(false)
                }
                _ => anyhow::bail!("expected boolean"),
            },
            Self::Integer { min, max } => {
                let n = value
                    .as_i64()
                    .or_else(|| value.as_str().and_then(|s| s.trim().parse().ok()))
                    .ok_or_else(|| anyhow::anyhow!("expected integer"))?;
                ensure!(
                    min.is_none_or(|m| n >= m) && max.is_none_or(|m| n <= m),
                    "integer outside bounds"
                );
                Value::from(n)
            }
            Self::Float { min, max } => {
                let n = value
                    .as_f64()
                    .or_else(|| {
                        value
                            .as_str()
                            .and_then(|s| s.replace(',', ".").parse().ok())
                    })
                    .ok_or_else(|| anyhow::anyhow!("expected finite number"))?;
                ensure!(
                    n.is_finite() && min.is_none_or(|m| n >= m) && max.is_none_or(|m| n <= m),
                    "number outside bounds"
                );
                serde_json::json!(n)
            }
            Self::String { min_len, max_len } => {
                let s = value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string());
                let n = s.chars().count();
                ensure!(
                    min_len.is_none_or(|m| n >= m) && max_len.is_none_or(|m| n <= m),
                    "string length outside bounds"
                );
                Value::String(s)
            }
            Self::Choice { values } => {
                ensure!(values.contains(&value), "unknown choice");
                value
            }
            Self::MultiChoice { values } => {
                let array = match value {
                    Value::Array(a) => a,
                    v => vec![v],
                };
                let mut out = vec![];
                for v in array {
                    ensure!(values.contains(&v), "unknown choice");
                    if !out.contains(&v) {
                        out.push(v);
                    }
                }
                Value::Array(out)
            }
            Self::Series {
                item,
                min_len,
                max_len,
            } => {
                let array = match value {
                    Value::Array(a) => a,
                    Value::String(s) => s
                        .split(',')
                        .map(|v| Value::String(v.trim().into()))
                        .collect(),
                    _ => anyhow::bail!("expected list"),
                };
                let array: Vec<_> = array
                    .into_iter()
                    .filter(|v| !v.is_null() && v.as_str() != Some(""))
                    .collect();
                ensure!(
                    min_len.is_none_or(|m| array.len() >= m)
                        && max_len.is_none_or(|m| array.len() <= m),
                    "list length outside bounds"
                );
                Value::Array(
                    array
                        .into_iter()
                        .map(|v| item.validate_inner(v, depth + 1))
                        .collect::<Result<_>>()?,
                )
            }
            Self::Link => {
                let raw = value
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("expected URL"))?;
                let url = reqwest::Url::parse(raw)?;
                ensure!(
                    matches!(url.scheme(), "https" | "http"),
                    "expected HTTP(S) URL"
                );
                value
            }
            Self::TelegramId => {
                let raw = scalar(&value);
                let text = raw.trim();
                let id = text
                    .strip_prefix("-100")
                    .filter(|s| !s.is_empty())
                    .unwrap_or(text);
                Value::from(
                    id.parse::<u64>()
                        .map_err(|_| anyhow::anyhow!("expected Telegram ID"))?,
                )
            }
            Self::FixedInteger { digits, min, max } => {
                let n = Self::Integer {
                    min: *min,
                    max: *max,
                }
                .validate(value)?;
                ensure!(n.to_string().len() == *digits, "invalid number of digits");
                n
            }
            Self::EntityLike => {
                static ENTITY: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
                    regex::Regex::new(r"^(?:@|(?:https?://)?t\.me/)?(?:[a-zA-Z0-9_]{5,32}|[a-zA-Z0-9_]{1,32}\?[a-zA-Z0-9_]{1,32})$").unwrap()
                });
                let raw = scalar(&value);
                let id = raw
                    .strip_prefix("-100")
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&raw);
                if let Ok(n) = id.parse::<i64>() {
                    Value::from(n)
                } else {
                    ensure!(
                        ENTITY.is_match(&raw),
                        "expected Telegram ID, username or link"
                    );
                    Value::from(format!(
                        "@{}",
                        raw.rsplit('/').next().unwrap().trim_start_matches('@')
                    ))
                }
            }
            Self::RegExp { regex, flags, .. } => {
                let text = scalar(&value);
                ensure!(
                    flags & !(2 | 8 | 16 | 32 | 64 | 256) == 0,
                    "unsupported regex flags"
                );
                let pattern = regex::RegexBuilder::new(regex)
                    .case_insensitive(flags & 2 != 0)
                    .multi_line(flags & 8 != 0)
                    .dot_matches_new_line(flags & 16 != 0)
                    .ignore_whitespace(flags & 64 != 0)
                    .unicode(flags & 256 == 0)
                    .build()?;
                ensure!(
                    pattern.find(&text).is_some_and(|m| m.start() == 0),
                    "pattern mismatch"
                );
                Value::from(text)
            }
            Self::Emoji { min_len, max_len } => {
                static EMOJI: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
                    regex::Regex::new(r"(?:\p{Regional_Indicator}{2}|[0-9#*]\u{FE0F}?\u{20E3}|\p{Extended_Pictographic}\u{FE0F}?\p{Emoji_Modifier}?(?:\u{200D}\p{Extended_Pictographic}\u{FE0F}?\p{Emoji_Modifier}?)*(?:[\u{E0020}-\u{E007E}]+\u{E007F})?)").unwrap()
                });
                let text = value
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("expected emoji"))?;
                let mut end = 0;
                let mut count = 0;
                for emoji in EMOJI.find_iter(text) {
                    ensure!(emoji.start() == end, "expected emoji");
                    end = emoji.end();
                    count += 1;
                }
                ensure!(
                    end == text.len()
                        && min_len.is_none_or(|m| count >= m)
                        && max_len.is_none_or(|m| count <= m),
                    "invalid emoji or count"
                );
                value
            }
            Self::Hidden { inner } => inner.validate_inner(value, depth + 1)?,
            Self::Union { items } => {
                let mut matched = None;
                for item in items {
                    if let Ok(v) = item.validate_inner(value.clone(), depth + 1) {
                        matched = Some(v);
                        break;
                    }
                }
                matched.ok_or_else(|| anyhow::anyhow!("no matching validator"))?
            }
            Self::None => {
                ensure!(
                    value.is_null() || value.as_str().is_some_and(|s| s.trim().is_empty()),
                    "expected null"
                );
                Value::Null
            }
        };
        Ok(value)
    }
    pub fn hidden(&self) -> bool {
        matches!(self, Self::Hidden { .. })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn python_validator_formats() {
        let v = Validator::Emoji {
            min_len: Some(1),
            max_len: Some(1),
        };
        for emoji in ["⛈️", "👩🏽‍💻", "🇬🇧", "1️⃣"] {
            assert!(v.validate(json!(emoji)).is_ok(), "{emoji}");
        }
        assert!(v.validate(json!("hello")).is_err());
        assert!(v.validate(json!("🙃🙃")).is_err());
        assert_eq!(
            Validator::EntityLike
                .validate(json!("https://t.me/hello"))
                .unwrap(),
            "@hello"
        );
        assert_eq!(
            Validator::TelegramId.validate(json!("-10012345")).unwrap(),
            12345
        );
        assert!(Validator::TelegramId.validate(json!(-1)).is_err());
        let pattern: Validator =
            serde_json::from_value(json!({"type":"reg_exp","regex":"ab", "flags":2})).unwrap();
        assert!(pattern.validate(json!("ABcd")).is_ok());
        assert!(pattern.validate(json!("zab")).is_err());
    }
    #[test]
    fn bounds_and_false_values() {
        assert_eq!(
            Validator::Integer {
                min: Some(0),
                max: Some(5)
            }
            .validate(json!("0"))
            .unwrap(),
            0
        );
        assert!(
            Validator::Integer {
                min: Some(0),
                max: None
            }
            .validate(json!(-1))
            .is_err()
        );
        assert_eq!(Validator::Boolean.validate(json!("false")).unwrap(), false);
        assert!(
            Validator::Float {
                min: None,
                max: None
            }
            .validate(json!("NaN"))
            .is_err()
        );
    }
    #[test]
    fn series_retains_zero_and_false() {
        let v = Validator::Series {
            item: Box::new(Validator::Boolean),
            min_len: None,
            max_len: Some(4),
        };
        assert_eq!(
            v.validate(json!([false, 0, true])).unwrap(),
            json!([false, false, true])
        );
    }
    #[test]
    fn choices_hidden_and_union() {
        assert!(
            Validator::Hidden {
                inner: Box::new(Validator::Boolean)
            }
            .hidden()
        );
        assert_eq!(
            Validator::MultiChoice {
                values: vec![json!(1), json!(2)]
            }
            .validate(json!([2, 1, 2]))
            .unwrap(),
            json!([2, 1])
        );
        assert!(
            Validator::Choice {
                values: vec![json!(1)]
            }
            .validate(json!(2))
            .is_err()
        );
    }
}
