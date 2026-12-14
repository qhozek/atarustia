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
    revision: Arc<AtomicU64>,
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
