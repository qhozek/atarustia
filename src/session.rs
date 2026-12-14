//! Rust session format is deliberately distinct from Python's ATBINC1 container.
//! Authentication data never goes through a plaintext temporary file.
use crate::storage::atomic_write;
use aes_gcm::{Aes256Gcm, KeyInit, Nonce, aead::AeadInPlace};
use anyhow::{Context, Result, bail, ensure};
use grammers_session::{
    BoxFuture, Session, SessionData,
    types::{ChannelState, DcOption, PeerId, PeerInfo, UpdateState, UpdatesState},
};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::{
    fs::OpenOptions,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};
use zeroize::Zeroizing;

const MAGIC: &[u8; 8] = b"ATRUST1\0";
const HEADER: usize = MAGIC.len() + 12;
const TAG: usize = 16;
const MAX_SESSION: u64 = 32 * 1024 * 1024;
pub struct MasterKey(Zeroizing<[u8; 32]>);
impl MasterKey {
    pub fn load(root: &Path) -> Result<Self> {
        let path = root.join("atarustia.key");
        if path.exists() {
            let data = Zeroizing::new(std::fs::read_to_string(path)?);
            let bytes = Zeroizing::new(hex::decode(data.trim()).context("invalid session key")?);
            ensure!(bytes.len() == 32, "session key must contain 32 bytes");
            let mut key = Zeroizing::new([0; 32]);
            key.copy_from_slice(&bytes);
            return Ok(Self(key));
        }
        // Never silently generate a replacement key for existing encrypted sessions.
        for entry in std::fs::read_dir(root)? {
            if entry?.path().extension().is_some_and(|x| x == "atsession") {
                bail!("session key missing; restore atarustia.key before starting");
            }
        }
        let mut key = Zeroizing::new([0; 32]);
        rand::rngs::OsRng.fill_bytes(key.as_mut());
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(path)?;
        let encoded = Zeroizing::new(hex::encode(key.as_ref()));
        file.write_all(encoded.as_bytes())?;
        file.sync_all()?;
        Ok(Self(key))
    }
    pub fn seal(&self, bytes: &[u8]) -> Result<Vec<u8>> {
        self.seal_with(bytes.len(), |out| {
            out.extend_from_slice(bytes);
            Ok(())
        })
    }

    fn seal_with(
        &self,
        estimate: usize,
        write: impl FnOnce(&mut Vec<u8>) -> Result<()>,
    ) -> Result<Vec<u8>> {
        let cipher = Aes256Gcm::new_from_slice(self.0.as_ref()).expect("32-byte key");
        let mut nonce = [0; 12];
        rand::rngs::OsRng.fill_bytes(&mut nonce);
        // Keep the existing MAGIC | nonce | ciphertext | tag layout. Protect
        // the staging buffer on every error path until encryption succeeds.
        let mut buf = Zeroizing::new(Vec::with_capacity(estimate + HEADER + TAG));
        buf.extend_from_slice(MAGIC);
        buf.extend_from_slice(&nonce);
        write(&mut buf)?;
        let tag = cipher
            .encrypt_in_place_detached(Nonce::from_slice(&nonce), MAGIC, &mut buf[HEADER..])
            .map_err(|_| anyhow::anyhow!("session encryption failed"))?;
        buf.extend_from_slice(&tag);
        Ok(std::mem::take(&mut *buf))
    }

    fn seal_session(&self, data: &SessionData) -> Result<Vec<u8>> {
        let estimate = (4096 + data.peer_infos.len() * 96 + data.updates_state.channels.len() * 48)
            .min(MAX_SESSION as usize);
        self.seal_with(estimate, |buf| {
            serde_json::to_writer(buf, &SnapshotRef(data))?;
            Ok(())
        })
    }

    pub fn open(&self, bytes: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        let mut buf = Zeroizing::new(bytes.to_vec());
        self.decrypt(&mut buf)?;
        let end = buf.len() - TAG;
        buf.truncate(end);
        buf.drain(..HEADER);
        Ok(buf)
    }

    fn decrypt<'a>(&self, bytes: &'a mut [u8]) -> Result<&'a [u8]> {
        ensure!(
            bytes.len() >= HEADER + TAG && bytes.starts_with(MAGIC),
            "not a Rust atarustia session (Python sessions require a new login)"
        );
        let cipher = Aes256Gcm::new_from_slice(self.0.as_ref()).expect("32-byte key");
        let (header, body) = bytes.split_at_mut(HEADER);
        let (data, tag) = body.split_at_mut(body.len() - TAG);
        cipher
            .decrypt_in_place_detached(
                Nonce::from_slice(&header[MAGIC.len()..]),
                MAGIC,
                data,
                aes_gcm::Tag::from_slice(tag),
            )
            .map_err(|_| {
                anyhow::anyhow!("session authentication failed: wrong key or damaged file")
            })?;
        Ok(data)
    }
}

// Stream map values as arrays without duplicating all peers and updates.
struct SnapshotRef<'a>(&'a SessionData);
impl Serialize for SnapshotRef<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        struct Values<I>(I);
        impl<I: Iterator + Clone> Serialize for Values<I>
        where
            I::Item: Serialize,
        {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_seq(self.0.clone())
            }
        }
        let mut out = serializer.serialize_struct("Snapshot", 5)?;
        out.serialize_field("version", &1u32)?;
        out.serialize_field("home_dc", &self.0.home_dc)?;
        out.serialize_field("dcs", &Values(self.0.dc_options.values()))?;
        out.serialize_field("peers", &Values(self.0.peer_infos.values()))?;
        out.serialize_field("updates", &self.0.updates_state)?;
        out.end()
    }
}

#[derive(Serialize, Deserialize)]
struct Snapshot {
    version: u32,
    home_dc: i32,
    dcs: Vec<DcOption>,
    peers: Vec<PeerInfo>,
    updates: UpdatesState,
}
impl Snapshot {
    #[cfg(test)]
    fn from_data(d: &SessionData) -> Self {
        Self {
            version: 1,
            home_dc: d.home_dc,
            dcs: d.dc_options.values().cloned().collect(),
            peers: d.peer_infos.values().cloned().collect(),
            updates: d.updates_state.clone(),
        }
    }
    fn into_data(self) -> Result<SessionData> {
        ensure!(self.version == 1, "unsupported session version");
        Ok(SessionData {
            home_dc: self.home_dc,
            dc_options: self.dcs.into_iter().map(|v| (v.id, v)).collect(),
            peer_infos: self.peers.into_iter().map(|v| (v.id(), v)).collect(),
            updates_state: self.updates,
        })
    }
}
struct State {
    data: SessionData,
    dirty: bool,
}
pub struct EncryptedSession {
    path: PathBuf,
    persistent: bool,
    key: std::sync::Arc<MasterKey>,
    state: Mutex<State>,
}
impl EncryptedSession {
    /// Login attempts must not leave even encrypted authorization files behind.
    pub fn temporary(key: std::sync::Arc<MasterKey>) -> Self {
        Self {
            path: PathBuf::new(),
            persistent: false,
            key,
            state: Mutex::new(State {
                data: SessionData::default(),
                dirty: false,
            }),
        }
    }
    /// Copy the authorized in-memory state directly into an encrypted final session.
    /// create_new publication prevents replacing any pre-existing account file.
    pub fn export(&self, path: &std::path::Path) -> Result<()> {
        let state = self
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("session lock poisoned"))?;
        let encrypted = self.key.seal_session(&state.data)?;
        drop(state);
        let parent = path.parent().context("session directory missing")?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        file.write_all(&encrypted)?;
        file.as_file().sync_all()?;
        file.persist_noclobber(path).map_err(|error| error.error)?;
        Ok(())
    }
    pub fn import(path: PathBuf, key: std::sync::Arc<MasterKey>, data: SessionData) -> Result<()> {
        ensure!(!path.exists(), "destination session already exists");
        let session = Self {
            path,
            persistent: true,
            key,
            state: Mutex::new(State { data, dirty: true }),
        };
        session.flush()
    }
    pub fn load(path: PathBuf, key: std::sync::Arc<MasterKey>) -> Result<Self> {
        let data = if path.exists() {
            ensure!(
                std::fs::metadata(&path)?.len() <= MAX_SESSION,
                "session too large"
            );
            let mut buf = Zeroizing::new(std::fs::read(&path)?);
            let snapshot = serde_json::from_slice::<Snapshot>(key.decrypt(&mut buf)?)?;
            drop(buf);
            snapshot.into_data()?
        } else {
            SessionData::default()
        };
        Ok(Self {
            path,
            persistent: true,
            key,
            state: Mutex::new(State { data, dirty: false }),
        })
    }
    pub fn flush(&self) -> Result<()> {
        if !self.persistent {
            return Ok(());
        }
        let mut state = self
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("session lock poisoned"))?;
        if !state.dirty {
            return Ok(());
        }
        atomic_write(&self.path, &self.key.seal_session(&state.data)?)?;
        state.dirty = false;
        Ok(())
    }
    fn mutate(&self, f: impl FnOnce(&mut SessionData)) -> io::Result<()> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| io::Error::other("session lock poisoned"))?;
        f(&mut state.data);
        state.dirty = true;
        Ok(())
    }
}
impl Session for EncryptedSession {
    type Error = io::Error;
    fn home_dc_id(&self) -> io::Result<i32> {
        Ok(self
            .state
            .lock()
            .map_err(|_| io::Error::other("session poisoned"))?
            .data
            .home_dc)
    }
    fn set_home_dc_id(&self, id: i32) -> BoxFuture<'_, io::Result<()>> {
        Box::pin(async move {
            self.mutate(|d| d.home_dc = id)?;
            self.flush().map_err(io::Error::other)
        })
    }
    fn dc_option(&self, id: i32) -> io::Result<Option<DcOption>> {
        Ok(self
            .state
            .lock()
            .map_err(|_| io::Error::other("session poisoned"))?
            .data
            .dc_options
            .get(&id)
            .cloned())
    }
    fn set_dc_option(&self, dc: &DcOption) -> BoxFuture<'_, io::Result<()>> {
        let dc = dc.clone();
        Box::pin(async move {
            self.mutate(|d| {
                d.dc_options.insert(dc.id, dc);
            })?;
            self.flush().map_err(io::Error::other)
        })
    }
    fn peer(&self, id: PeerId) -> BoxFuture<'_, io::Result<Option<PeerInfo>>> {
        Box::pin(async move {
            Ok(self
                .state
                .lock()
                .map_err(|_| io::Error::other("session poisoned"))?
                .data
                .peer_infos
                .get(&id)
                .cloned())
        })
    }
    fn cache_peer(&self, peer: PeerInfo) -> BoxFuture<'_, io::Result<()>> {
        Box::pin(async move {
            use std::collections::hash_map::Entry;
            let mut state = self
                .state
                .lock()
                .map_err(|_| io::Error::other("session poisoned"))?;
            let changed = match state.data.peer_infos.entry(peer.id()) {
                Entry::Vacant(slot) => {
                    slot.insert(peer);
                    true
                }
                Entry::Occupied(mut slot) => {
                    let before = slot.get().clone();
                    slot.get_mut().extend_info(&peer);
                    slot.get() != &before
                }
            };
            state.dirty |= changed;
            Ok(())
        })
    }
    fn updates_state(&self) -> BoxFuture<'_, io::Result<UpdatesState>> {
        Box::pin(async move {
            Ok(self
                .state
                .lock()
                .map_err(|_| io::Error::other("session poisoned"))?
                .data
                .updates_state
                .clone())
        })
    }
    fn set_update_state(&self, update: UpdateState) -> BoxFuture<'_, io::Result<()>> {
        Box::pin(async move {
            self.mutate(|d| match update {
                UpdateState::All(s) => d.updates_state = s,
                UpdateState::Primary { pts, date, seq } => {
                    d.updates_state.pts = pts;
                    d.updates_state.date = date;
                    d.updates_state.seq = seq;
                }
                UpdateState::Secondary { qts } => d.updates_state.qts = qts,
                UpdateState::Channel { id, pts } => {
                    d.updates_state.channels.retain(|s| s.id != id);
                    d.updates_state.channels.push(ChannelState { id, pts });
                }
            })
        })
    }
}
impl Drop for EncryptedSession {
    fn drop(&mut self) {
        if let Err(e) = self.flush() {
            tracing::error!(error=%e,"unable to flush session");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn authenticated_encryption() {
        let dir = tempfile::tempdir().unwrap();
        let key = MasterKey::load(dir.path()).unwrap();
        let sealed = key.seal(b"auth key").unwrap();
        assert!(!sealed.windows(8).any(|w| w == b"auth key"));
        assert_eq!(&*key.open(&sealed).unwrap(), b"auth key");
        let mut tampered = sealed.clone();
        tampered[21] ^= 1;
        assert!(key.open(&tampered).is_err());
        let other = MasterKey(Zeroizing::new([5; 32]));
        assert!(other.open(&sealed).is_err());
        assert_ne!(key.seal(b"auth key").unwrap(), sealed);
    }
    #[test]
    fn session_bytes_are_compatible_with_the_original_codec() {
        use aes_gcm::aead::{Aead, Payload};
        let key = MasterKey(Zeroizing::new([7; 32]));
        let mut data = SessionData::default();
        for id in 1..=16 {
            let user = PeerInfo::User {
                id,
                auth: None,
                bot: Some(false),
                is_self: Some(id == 1),
            };
            data.peer_infos.insert(user.id(), user);
        }
        data.updates_state
            .channels
            .push(ChannelState { id: 42, pts: 11 });
        let old_json = serde_json::to_vec(&Snapshot::from_data(&data)).unwrap();
        assert_eq!(serde_json::to_vec(&SnapshotRef(&data)).unwrap(), old_json);
        let cipher = Aes256Gcm::new_from_slice(key.0.as_ref()).unwrap();
        let blob = key.seal_session(&data).unwrap();
        let old_read = cipher
            .decrypt(
                Nonce::from_slice(&blob[8..20]),
                Payload {
                    msg: &blob[20..],
                    aad: MAGIC,
                },
            )
            .unwrap();
        assert_eq!(old_read, old_json);
        let nonce = [1u8; 12];
        let old_body = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &old_json,
                    aad: MAGIC,
                },
            )
            .unwrap();
        let mut legacy = [MAGIC.as_slice(), &nonce, &old_body].concat();
        assert_eq!(key.decrypt(&mut legacy).unwrap(), old_json);
        for size in 0..HEADER + TAG {
            assert!(key.open(&blob[..size]).is_err());
        }
    }

    #[tokio::test]
    async fn repeated_peer_updates_skip_io_but_keep_pending_changes() {
        let dir = tempfile::tempdir().unwrap();
        let key = std::sync::Arc::new(MasterKey::load(dir.path()).unwrap());
        let path = dir.path().join("offline.atsession");
        let s = EncryptedSession::load(path.clone(), key.clone()).unwrap();
        let user = |bot| PeerInfo::User {
            id: 17,
            auth: None,
            bot,
            is_self: None,
        };
        s.cache_peer(user(Some(false))).await.unwrap();
        s.flush().unwrap();
        let bytes = std::fs::read(&path).unwrap();
        s.cache_peer(user(None)).await.unwrap();
        s.cache_peer(user(Some(false))).await.unwrap();
        s.flush().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        s.cache_peer(user(Some(true))).await.unwrap();
        s.cache_peer(user(None)).await.unwrap();
        s.flush().unwrap();
        let reloaded = EncryptedSession::load(path, key).unwrap();
        assert_eq!(
            reloaded.peer(PeerId::user(17).unwrap()).await.unwrap(),
            Some(user(Some(true)))
        );
    }

    #[test]
    fn missing_key_does_not_destroy_sessions() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.atsession"), b"encrypted").unwrap();
        assert!(MasterKey::load(dir.path()).is_err());
        assert!(!dir.path().join("atarustia.key").exists());
    }
    #[tokio::test]
    async fn account_export_is_encrypted_and_never_overwrites_an_existing_session() {
        let dir = tempfile::tempdir().unwrap();
        let key = std::sync::Arc::new(MasterKey::load(dir.path()).unwrap());
        let session =
            EncryptedSession::load(dir.path().join("temporary.atsession"), key.clone()).unwrap();
        session.set_home_dc_id(4).await.unwrap();
        let final_path = dir.path().join("account.atsession");
        session.export(&final_path).unwrap();
        let original = std::fs::read(&final_path).unwrap();
        assert!(original.starts_with(MAGIC));
        assert_eq!(
            EncryptedSession::load(final_path.clone(), key)
                .unwrap()
                .home_dc_id()
                .unwrap(),
            4
        );
        assert!(session.export(&final_path).is_err());
        assert_eq!(std::fs::read(final_path).unwrap(), original);
    }
    #[tokio::test]
    async fn temporary_login_never_persists_before_explicit_export() {
        let dir = tempfile::tempdir().unwrap();
        let key = std::sync::Arc::new(MasterKey::load(dir.path()).unwrap());
        let session = EncryptedSession::temporary(key);
        session.set_home_dc_id(4).await.unwrap();
        session.flush().unwrap();
        drop(session);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        assert!(dir.path().join("atarustia.key").is_file());
    }
    #[tokio::test]
    async fn persistence() {
        let dir = tempfile::tempdir().unwrap();
        let key = std::sync::Arc::new(MasterKey::load(dir.path()).unwrap());
        let p = dir.path().join("a.atsession");
        let s = EncryptedSession::load(p.clone(), key.clone()).unwrap();
        s.set_home_dc_id(4).await.unwrap();
        s.cache_peer(PeerInfo::User {
            id: 123,
            auth: None,
            bot: Some(false),
            is_self: Some(true),
        })
        .await
        .unwrap();
        s.flush().unwrap();
        let restored = EncryptedSession::load(p, key).unwrap();
        assert_eq!(restored.home_dc_id().unwrap(), 4);
        assert!(
            restored
                .peer(PeerId::user(123).unwrap())
                .await
                .unwrap()
                .is_some()
        );
    }
    #[test]
    fn corrupt_session_is_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let key = std::sync::Arc::new(MasterKey::load(dir.path()).unwrap());
        let path = dir.path().join("a.atsession");
        let bytes = b"ATBINC1\0not a Rust session";
        std::fs::write(&path, bytes).unwrap();
        assert!(EncryptedSession::load(path.clone(), key).is_err());
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }
}
