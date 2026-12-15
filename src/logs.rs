//! A bounded in-memory tracing writer. No log-file dependency or unbounded queue.
use std::{
    collections::VecDeque,
    io::{self, Write},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use tracing_subscriber::fmt::MakeWriter;

const CAPACITY: usize = 256 * 1024;
#[derive(Clone, Default)]
pub struct LogBuffer {
    ring: Arc<Mutex<VecDeque<u8>>>,
    secrets: Arc<Mutex<Vec<String>>>,
    phones: Arc<Mutex<Vec<regex::Regex>>>,
    revision: Arc<AtomicU64>,
}
/// Filter only automatic Telegram delivery. The local ring and manual logs stay intact.
pub(crate) fn telegram_lines(
    text: &str,
    config: &crate::presentation::PingConfig,
    owner: i64,
    account: &str,
) -> String {
    let Some(min) = crate::control_ui::level(&config.tglog_level) else {
        return String::new();
    };
    let owner = owner.to_string();
    text.lines()
        .filter(|line| {
            let mut words = line.split_whitespace();
            let Some(stamp) = words.next() else {
                return false;
            };
            if !stamp.ends_with('Z')
                || !stamp.contains('T')
                || !words
                    .next()
                    .and_then(crate::control_ui::level)
                    .is_some_and(|level| level >= min)
            {
                return false;
            }
            if !config.force_send_all
                && words.any(|word| {
                    word.strip_prefix("owner=").is_some_and(|id| id != owner)
                        || word
                            .strip_prefix("account=")
                            .is_some_and(|name| name.trim_matches('"') != account)
                })
            {
                return false;
            }
            if config.ignore_common
                && (line.contains("InputPeerEmpty() does not have any entity type")
                    || line.contains("https://docs.telethon.dev/en/stable/concepts/entities.html"))
            {
                return false;
            }
            if !config.disable_internet_warn {
                return true;
            }
            let lower = line.to_ascii_lowercase();
            ![
                "connection refused",
                "connection reset",
                "network is unreachable",
                "timed out",
                "dns error",
                "connection closed",
                "broken pipe",
            ]
            .iter()
            .any(|pattern| lower.contains(pattern))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

impl LogBuffer {
    pub fn snapshot(&self) -> Vec<u8> {
        let ring = self.ring.lock().expect("log lock");
        let (head, tail) = ring.as_slices();
        let mut bytes = Vec::with_capacity(ring.len());
        bytes.extend_from_slice(head);
        bytes.extend_from_slice(tail);
        bytes
    }
    pub(crate) fn changed_snapshot(&self, cursor: &mut u64) -> Option<Vec<u8>> {
        let revision = self.revision.load(Ordering::Acquire);
        if revision == *cursor {
            return None;
        }
        *cursor = revision;
        Some(self.snapshot())
    }
    pub fn clear(&self) {
        self.ring.lock().expect("log lock").clear();
        self.revision.fetch_add(1, Ordering::Release);
    }
    pub fn add_secret(&self, secret: String) {
        if secret.len() >= 6 {
            let mut secrets = self.secrets.lock().unwrap();
            if !secrets.contains(&secret) {
                secrets.push(secret);
                self.revision.fetch_add(1, Ordering::Release);
            }
        }
    }
    pub(crate) fn add_phone(&self, phone: &str) {
        let digits = phone
            .chars()
            .filter(char::is_ascii_digit)
            .map(|c| c.to_string())
            .collect::<Vec<_>>();
        if !(6..=15).contains(&digits.len()) {
            return;
        }
        let pattern = format!(r"\+?{}", digits.join(r"[ ()\-\.]*"));
        let mut phones = self.phones.lock().unwrap();
        if !phones.iter().any(|re| re.as_str() == pattern)
            && let Ok(re) = regex::Regex::new(&pattern)
        {
            phones.push(re);
        }
    }

    pub(crate) fn executor_text(&self, mut text: String, hide_phone: bool) -> String {
        if hide_phone {
            for re in self.phones.lock().unwrap().iter() {
                if let std::borrow::Cow::Owned(masked) = re.replace_all(&text, "<phone>") {
                    text = masked;
                }
            }
        }
        self.redact(text)
    }

    pub fn redact(&self, text: String) -> String {
        crate::output::censor(text, &self.secrets.lock().unwrap())
    }
}
impl Write for LogBuffer {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut ring = self
            .ring
            .lock()
            .map_err(|_| io::Error::other("log lock poisoned"))?;
        if buf.is_empty() {
            return Ok(0);
        }
        let bytes = &buf[buf.len().saturating_sub(CAPACITY)..];
        let discard = (ring.len() + bytes.len()).saturating_sub(CAPACITY);
        ring.drain(..discard);
        ring.extend(bytes);
        self.revision.fetch_add(1, Ordering::Release);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl<'a> MakeWriter<'a> for LogBuffer {
    type Writer = Self;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn telegram_settings_and_formatted_phones() {
        let mut cfg = crate::presentation::PingConfig::default();
        let log = "2026T00Z INFO hello\n2026T00Z ERROR fail owner=2\n2026T00Z ERROR connection reset\n2026T00Z ERROR InputPeerEmpty() does not have any entity type\n";
        assert_eq!(
            telegram_lines(log, &cfg, 1, "one"),
            "2026T00Z ERROR connection reset"
        );
        cfg.disable_internet_warn = true;
        assert!(telegram_lines(log, &cfg, 1, "one").is_empty());
        cfg.force_send_all = true;
        cfg.tglog_level = "INFO".into();
        assert_eq!(telegram_lines(log, &cfg, 1, "one").lines().count(), 2);
        cfg.tglog_level = "DISABLE".into();
        assert!(telegram_lines(log, &cfg, 1, "one").is_empty());
        let b = LogBuffer::default();
        b.add_phone("15550123456");
        b.add_secret("15550123456".into());
        assert_eq!(b.executor_text("+1 (555) 012-3456".into(), true), "<phone>");
        assert_eq!(b.executor_text("15550123456".into(), false), "<redacted>");
    }
    #[test]
    fn bounded_and_clear() {
        let mut b = LogBuffer::default();
        b.write_all(&vec![b'x'; CAPACITY + 50]).unwrap();
        assert_eq!(b.snapshot().len(), CAPACITY);
        b.clear();
        assert!(b.snapshot().is_empty());
    }
    #[test]
    fn wraparound_and_independent_log_cursors() {
        let mut log = LogBuffer::default();
        let (mut a, mut b) = (0, 0);
        assert!(log.changed_snapshot(&mut a).is_none());
        let data: Vec<_> = (0..CAPACITY + 43).map(|i| (i % 251) as u8).collect();
        log.write_all(&data).unwrap();
        assert_eq!(log.changed_snapshot(&mut a).unwrap(), &data[43..]);
        log.write_all(b"end").unwrap();
        let mut expected = data[46..].to_vec();
        expected.extend_from_slice(b"end");
        assert_eq!(log.changed_snapshot(&mut b).unwrap(), expected);
        assert_eq!(log.changed_snapshot(&mut a).unwrap(), expected);
        assert!(log.changed_snapshot(&mut a).is_none());
        log.add_secret("newsecret".into());
        assert!(log.changed_snapshot(&mut a).is_some());
        log.clear();
        assert!(log.changed_snapshot(&mut a).unwrap().is_empty());
    }
    #[test]
    fn secrets_from_all_accounts_are_removed() {
        let b = LogBuffer::default();
        b.add_secret("account-one-secret".into());
        b.add_secret("account-two-secret".into());
        assert_eq!(
            b.redact("account-one-secret account-two-secret".into()),
            "<redacted> <redacted>"
        );
    }
}
