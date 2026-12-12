//! Bounded, serialized BotFather conversation using MTProto messages (no HTTP Bot API).
use anyhow::{Context, Result, ensure};
use grammers_client::{Client, message::Message};
use grammers_session::types::PeerRef;
use std::time::Duration;

fn delay(settle: bool) -> Duration {
    use rand::Rng;
    let bounds = if settle {
        10_000..=20_000
    } else {
        2_000..=5_000
    };
    Duration::from_millis(rand::thread_rng().gen_range(bounds))
}

pub fn extract_token(text: &str) -> Option<String> {
    text.split_whitespace().find_map(|part| {
        let part = part
            .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != ':' && c != '_' && c != '-');
        crate::config::validate_bot_token(part)
            .ok()
            .map(|_| part.into())
    })
}
pub struct Conversation {
    client: Client,
    peer: PeerRef,
    trash: Vec<i32>,
}
impl Conversation {
    pub async fn new(client: &Client) -> Result<Self> {
        let peer = client
            .resolve_username("BotFather")
            .await?
            .context("BotFather not found")?
            .to_ref()
            .await
            .map_err(anyhow::Error::from_boxed)?
            .context("BotFather peer missing")?;
        Ok(Self {
            client: client.clone(),
            peer,
            trash: vec![],
        })
    }
    pub async fn ask(&mut self, text: &str) -> Result<Message> {
        tokio::time::sleep(delay(false)).await;
        let sent = tokio::time::timeout(
            Duration::from_secs(20),
            self.client.send_message(self.peer, text),
        )
        .await??;
        self.trash.push(sent.id());
        let response = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let mut messages = self.client.iter_messages(self.peer).limit(8);
                while let Some(message) = messages.next().await? {
                    if message.id() > sent.id() && !message.outgoing() {
                        return Ok::<_, anyhow::Error>(message);
                    }
                }
                tokio::time::sleep(Duration::from_millis(600)).await;
            }
        })
        .await
        .context("BotFather did not reply in 20 seconds")??;
        self.trash.push(response.id());
        Ok(response)
    }
    pub async fn cleanup(&self) {
        let _ = tokio::time::timeout(
            Duration::from_secs(10),
            self.client.delete_messages(self.peer, &self.trash),
        )
        .await;
    }
}
#[cfg(test)]
#[test]
fn pacing_bounds() {
    for _ in 0..100 {
        assert!((2000..=5000).contains(&delay(false).as_millis()));
        assert!((10000..=20000).contains(&delay(true).as_millis()));
    }
}

pub async fn settle() {
    tracing::info!("No inline token yet. BotFather setup may take a minute or two");
    tokio::time::sleep(delay(true)).await;
}

pub async fn provision(client: &Client, username: &str) -> Result<String> {
    ensure!(
        (5..=32).contains(&username.len())
            && username.to_lowercase().ends_with("bot")
            && username
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_'),
        "invalid bot username"
    );
    let mut conversation = Conversation::new(client).await?;
    let result = async {
        let reply = conversation.ask("/newbot").await?;
        ensure!(
            !reply.text().contains("Too many") && !reply.text().contains("That I cannot do"),
            "BotFather refused creation; check your bot limit"
        );
        conversation.ask(crate::original::BOT_NAME).await?;
        let reply = conversation.ask(username).await?;
        let token = extract_token(reply.text())
            .context("BotFather did not return a token; username may be occupied")?;
        let setup = async {
            conversation.ask("/setinline").await?;
            conversation.ask(&format!("@{username}")).await?;
            conversation
                .ask(crate::original::INLINE_PLACEHOLDER)
                .await?;
            conversation.ask("/setinlinefeedback").await?;
            conversation.ask(&format!("@{username}")).await?;
            conversation.ask("Enabled").await?;
            let avatar = async {
                conversation.ask("/setuserpic").await?;
                conversation.ask(&format!("@{username}")).await?;
                let bytes = include_bytes!("../assets/bot_pfp.png");
                let file = client
                    .upload_stream(&mut bytes.as_slice(), bytes.len(), "bot_pfp.png".into())
                    .await?;
                tokio::time::sleep(delay(false)).await;
                let message = client
                    .send_message(
                        conversation.peer,
                        grammers_client::message::InputMessage::new().photo(file),
                    )
                    .await?;
                conversation.trash.push(message.id());
                Ok::<_, anyhow::Error>(())
            }
            .await;
            if avatar.is_err() {
                tracing::warn!("could not set inline bot avatar");
            }
            Ok::<_, anyhow::Error>(())
        }
        .await;
        if setup.is_err() {
            tracing::warn!(
                "bot created but inline setup incomplete; enable /setinline in BotFather manually"
            );
        }
        Ok(token)
    }
    .await;
    if result.is_err() {
        let _ = conversation.ask("/cancel").await;
    }
    conversation.cleanup().await;
    result
}
pub async fn owned_token(client: &Client, username: &str) -> Result<String> {
    ensure!(!username.is_empty(), "bot username missing");
    let mut c = Conversation::new(client).await?;
    let result = async {
        c.ask("/token").await?;
        let r = c
            .ask(&format!("@{}", username.trim_start_matches('@')))
            .await?;
        extract_token(r.text()).context("BotFather did not provide a token for this bot")
    }
    .await;
    c.cleanup().await;
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn token_extraction() {
        let token = format!("123456789:{}", "a".repeat(35));
        assert_eq!(
            extract_token(&format!("Use this token:\n{token}\nKeep safe")),
            Some(token)
        );
        assert!(extract_token("Too many bots").is_none());
    }
}
