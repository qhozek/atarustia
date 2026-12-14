//! Offline memory probe with synthetic peers. Does not connect to Telegram.
use atarustia::session::{EncryptedSession, MasterKey};
use grammers_session::{
    Session,
    types::{PeerId, PeerInfo, UpdateState},
};
use std::{sync::Arc, time::Instant};

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let count = 100_000;
    let rounds = std::env::args()
        .nth(1)
        .map(|s| s.parse::<i32>())
        .transpose()?
        .unwrap_or(20);
    anyhow::ensure!(rounds > 0, "expected a positive write count");
    let dir = tempfile::tempdir()?;
    let key = Arc::new(MasterKey::load(dir.path())?);
    let path = dir.path().join("synthetic.atsession");
    let session = EncryptedSession::load(path.clone(), key.clone())?;
    for id in 1..=count {
        session
            .cache_peer(PeerInfo::User {
                id,
                auth: None,
                bot: Some(false),
                is_self: Some(id == 1),
            })
            .await?;
    }
    let start = Instant::now();
    for qts in 1..=rounds {
        session
            .set_update_state(UpdateState::Secondary { qts })
            .await?;
        session.flush()?;
        #[cfg(target_os = "linux")]
        if rounds >= 100 && (qts == 10 || qts % 100 == 0) {
            let status = std::fs::read_to_string("/proc/self/status")?;
            for line in status.lines().filter(|s| s.starts_with("RssAnon:")) {
                println!("write {qts}: {line}");
            }
        }
    }
    println!(
        "{rounds} writes: {:?}, {} bytes",
        start.elapsed(),
        path.metadata()?.len()
    );
    drop(session);
    let restored = EncryptedSession::load(path, key)?;
    for id in 1..=count {
        assert!(restored.peer(PeerId::user(id).unwrap()).await?.is_some());
    }
    assert_eq!(restored.updates_state().await?.qts, rounds);
    Ok(())
}
