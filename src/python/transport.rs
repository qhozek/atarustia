use super::{Bridge, PyRuntimeError, UserData};
use grammers_client::{InvocationError, media::Downloadable, tl};
use grammers_session::types::PeerId;
use pyo3::{
    exceptions::{PyNotImplementedError, PyValueError},
    prelude::*,
};
use tl::{Deserializable, Identifiable, Serializable};

// Keep TL bytes intact. The concrete Python request knows how to decode its
// result (including vectors and bare primitives), unlike a generic TLObject.
struct Packet(Vec<u8>);
impl Serializable for Packet {
    fn serialize(&self, out: &mut impl Extend<u8>) {
        out.extend(self.0.iter().copied());
    }
}
impl Deserializable for Packet {
    fn deserialize(input: &mut tl::Cursor<'_>) -> Result<Self, tl::deserialize::Error> {
        let mut bytes = vec![];
        input.read_to_end(&mut bytes)?;
        Ok(Self(bytes))
    }
}
impl tl::RemoteCall for Packet {
    type Return = Packet;
}

fn supported(id: u32) -> bool {
    use tl::functions::{channels, contacts, folders, messages, photos, updates, upload, users};
    matches!(
        id,
        tl::functions::Ping::CONSTRUCTOR_ID
            | channels::ToggleForum::CONSTRUCTOR_ID
            | channels::JoinChannel::CONSTRUCTOR_ID
            | users::GetUsers::CONSTRUCTOR_ID
            | users::GetFullUser::CONSTRUCTOR_ID
            | updates::GetState::CONSTRUCTOR_ID
            | contacts::ResolveUsername::CONSTRUCTOR_ID
            | channels::GetChannels::CONSTRUCTOR_ID
            | channels::GetMessages::CONSTRUCTOR_ID
            | messages::GetChats::CONSTRUCTOR_ID
            | messages::GetMessages::CONSTRUCTOR_ID
            | messages::GetHistory::CONSTRUCTOR_ID
            | messages::GetReplies::CONSTRUCTOR_ID
            | messages::SendMessage::CONSTRUCTOR_ID
            | messages::EditMessage::CONSTRUCTOR_ID
            | messages::SendMedia::CONSTRUCTOR_ID
            | messages::UploadMedia::CONSTRUCTOR_ID
            | messages::SendMultiMedia::CONSTRUCTOR_ID
            | channels::GetFullChannel::CONSTRUCTOR_ID
            | channels::GetParticipant::CONSTRUCTOR_ID
            | channels::GetParticipants::CONSTRUCTOR_ID
            | channels::DeleteMessages::CONSTRUCTOR_ID
            | channels::ReadHistory::CONSTRUCTOR_ID
            | messages::GetFullChat::CONSTRUCTOR_ID
            | messages::GetDialogs::CONSTRUCTOR_ID
            | messages::GetDiscussionMessage::CONSTRUCTOR_ID
            | messages::Search::CONSTRUCTOR_ID
            | messages::SearchGlobal::CONSTRUCTOR_ID
            | messages::GetScheduledHistory::CONSTRUCTOR_ID
            | messages::ForwardMessages::CONSTRUCTOR_ID
            | messages::DeleteMessages::CONSTRUCTOR_ID
            | messages::ReadMentions::CONSTRUCTOR_ID
            | messages::ReadReactions::CONSTRUCTOR_ID
            | messages::ReadHistory::CONSTRUCTOR_ID
            | messages::UnpinAllMessages::CONSTRUCTOR_ID
            | messages::UpdatePinnedMessage::CONSTRUCTOR_ID
            | messages::SendReaction::CONSTRUCTOR_ID
            | messages::GetMessageReactionsList::CONSTRUCTOR_ID
            | messages::GetAvailableReactions::CONSTRUCTOR_ID
            | messages::GetMessagesReactions::CONSTRUCTOR_ID
            | messages::GetBotCallbackAnswer::CONSTRUCTOR_ID
            | messages::SetTyping::CONSTRUCTOR_ID
            | messages::GetCustomEmojiDocuments::CONSTRUCTOR_ID
            | messages::GetStickerSet::CONSTRUCTOR_ID
            | messages::GetPollResults::CONSTRUCTOR_ID
            | messages::SendVote::CONSTRUCTOR_ID
            | photos::GetUserPhotos::CONSTRUCTOR_ID
            | channels::ExportMessageLink::CONSTRUCTOR_ID
            | upload::SaveFilePart::CONSTRUCTOR_ID
            | upload::SaveBigFilePart::CONSTRUCTOR_ID
            | messages::GetAllDrafts::CONSTRUCTOR_ID
            | messages::GetPeerDialogs::CONSTRUCTOR_ID
            | messages::SaveDraft::CONSTRUCTOR_ID
            | folders::EditPeerFolders::CONSTRUCTOR_ID
            | channels::GetAdminLog::CONSTRUCTOR_ID
            | messages::GetInlineBotResults::CONSTRUCTOR_ID
            | messages::SendInlineBotResult::CONSTRUCTOR_ID
            | messages::SetDefaultReaction::CONSTRUCTOR_ID
            | messages::GetDialogFilters::CONSTRUCTOR_ID
            | messages::GetCommonChats::CONSTRUCTOR_ID
            | messages::GetPinnedDialogs::CONSTRUCTOR_ID
            | messages::GetMessageReadParticipants::CONSTRUCTOR_ID
            | messages::GetMessagesViews::CONSTRUCTOR_ID
            | messages::GetSearchCounters::CONSTRUCTOR_ID
            | messages::GetRecentStickers::CONSTRUCTOR_ID
            | messages::GetAllStickers::CONSTRUCTOR_ID
            | messages::GetEmojiStickers::CONSTRUCTOR_ID
            | messages::GetFeaturedStickers::CONSTRUCTOR_ID
            | messages::GetWebPagePreview::CONSTRUCTOR_ID
            | messages::GetWebPage::CONSTRUCTOR_ID
            | messages::GetPollVotes::CONSTRUCTOR_ID
            | messages::CheckChatInvite::CONSTRUCTOR_ID
            | messages::TranslateText::CONSTRUCTOR_ID
            | messages::GetSavedGifs::CONSTRUCTOR_ID
            | messages::GetScheduledMessages::CONSTRUCTOR_ID
            | messages::SendScheduledMessages::CONSTRUCTOR_ID
            | messages::DeleteScheduledMessages::CONSTRUCTOR_ID
            | messages::GetAttachMenuBots::CONSTRUCTOR_ID
            | messages::GetQuickReplies::CONSTRUCTOR_ID
            | messages::GetQuickReplyMessages::CONSTRUCTOR_ID
            | messages::GetForumTopics::CONSTRUCTOR_ID
            | messages::GetForumTopicsById::CONSTRUCTOR_ID
    )
}

impl Bridge {
    fn wait<T: Send>(
        &self,
        py: Python<'_>,
        job: impl Future<Output = PyResult<T>> + Send,
    ) -> PyResult<T> {
        let future = async {
            tokio::select! {
                biased;
                _ = self.cancel.cancelled() => Err(PyRuntimeError::new_err("expired invocation")),
                result = job => result,
            }
        };
        py.detach(|| self.runtime.block_on(future))
    }
}

// Python retains only a plugin's schemas, never the invocation or Telegram client.
#[pyclass(frozen)]
struct LibraryCatalog(super::plugins::LibraryConfigs);

#[pymethods]
impl LibraryCatalog {
    fn register(&self, metadata: &str) -> PyResult<()> {
        let manifest: crate::modules::Manifest = serde_json::from_str(metadata)
            .map_err(|_| PyValueError::new_err("invalid library configuration"))?;
        if !manifest.name.ends_with("Lib")
            || manifest.name.len() > 128
            || !manifest.config.is_object()
        {
            return Err(PyValueError::new_err("invalid library registration"));
        }
        self.0
            .lock()
            .unwrap()
            .insert(manifest.name.clone(), manifest);
        Ok(())
    }
}

#[pymethods]
impl Bridge {
    #[getter]
    fn too_long(&self) -> String {
        crate::original::text(self.language.starts_with("en"), "translations", "too_long")
    }

    fn inline_form(&self, py: Python<'_>, payload: String) -> PyResult<String> {
        let forms = self
            .forms
            .as_ref()
            .ok_or_else(|| PyRuntimeError::new_err("forms require a command message"))?;
        self.wait(py, async {
            let (tx, rx) = tokio::sync::oneshot::channel();
            forms
                .send((payload, tx))
                .await
                .map_err(|_| PyRuntimeError::new_err("expired form"))?;
            rx.await
                .map_err(|_| PyRuntimeError::new_err("expired form"))?
                .map_err(|e| PyRuntimeError::new_err(e.to_string()))
        })
    }

    fn mark_invoked(&self, chat: i64, id: i32) -> PyResult<()> {
        if self.cancelled() {
            return Err(PyRuntimeError::new_err("expired invocation"));
        }
        self.seen.lock().unwrap().insert(chat, id);
        Ok(())
    }

    #[getter]
    fn library_configs(&self) -> LibraryCatalog {
        LibraryCatalog(self.library_configs.clone())
    }

    fn library_source(&self, py: Python<'_>, url: &str) -> PyResult<String> {
        let path = self
            .libraries
            .join(format!("{}.py", crate::modules::digest(url.as_bytes())));
        self.wait(py, async {
            if path.exists() {
                let bytes = crate::storage::read_bounded(&path, super::plugins::LIMIT as u64)
                    .map_err(|_| PyValueError::new_err("invalid cached library"))?;
                return String::from_utf8(bytes)
                    .map_err(|_| PyValueError::new_err("invalid library encoding"));
            }
            if !self.allow_library_fetch {
                return Err(PyValueError::new_err(
                    "uncached library, reinstall module via .lm",
                ));
            }
            let bytes = crate::modules::fetch_source(url, super::plugins::LIMIT)
                .await
                .map_err(|_| PyValueError::new_err("could not load library over HTTPS"))?;
            String::from_utf8(bytes).map_err(|_| PyValueError::new_err("invalid library encoding"))
        })
    }

    fn save_library(&self, py: Python<'_>, url: &str, source: &str) -> PyResult<()> {
        if self.cancelled() || !self.allow_library_fetch || source.len() > super::plugins::LIMIT {
            return Err(PyValueError::new_err("library cache unavailable"));
        }
        let path = self
            .libraries
            .join(format!("{}.py", crate::modules::digest(url.as_bytes())));
        py.detach(|| crate::storage::atomic_write(&path, source.as_bytes()))
            .map_err(|_| PyRuntimeError::new_err("failed to cache library"))
    }

    #[getter]
    fn installing(&self) -> bool {
        self.allow_library_fetch
    }

    fn loop_bridge(&self) -> PyResult<Self> {
        let cancel = self
            .background
            .clone()
            .ok_or_else(|| PyRuntimeError::new_err("loop activation required"))?;
        Ok(Self {
            cancel,
            background: None,
            forms: None,
            allow_library_fetch: false,
            ..self.clone()
        })
    }
    fn cancel_background(&self) {
        self.cancel.cancel();
    }
    fn cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    fn read(&self, py: Python<'_>, namespace: &str, key: &str) -> PyResult<Option<String>> {
        if self.cancelled() {
            return Err(PyRuntimeError::new_err("expired invocation"));
        }
        let value = py.detach(|| self.db.get(namespace, key));
        Ok((!value.is_null()).then(|| value.to_string()))
    }

    fn validator_docs(&self, spec: &str) -> PyResult<String> {
        let validator: crate::validators::Validator =
            serde_json::from_str(spec).map_err(|e| PyValueError::new_err(e.to_string()))?;
        let doc = |english| {
            crate::config_ui::validator_doc(
                crate::config_ui::Ui {
                    english,
                    premium: false,
                },
                &validator,
            )
        };
        Ok(serde_json::json!({"en": doc(true), "ru": doc(false)}).to_string())
    }

    fn validate_config(&self, spec: &str, value: &str) -> PyResult<String> {
        let validator: crate::validators::Validator =
            serde_json::from_str(spec).map_err(|e| PyValueError::new_err(e.to_string()))?;
        let value =
            serde_json::from_str(value).map_err(|e| PyValueError::new_err(e.to_string()))?;
        validator
            .validate(value)
            .map(|v| v.to_string())
            .map_err(|e| PyValueError::new_err(e.to_string()))
    }

    fn write(&self, py: Python<'_>, namespace: &str, key: &str, value: &str) -> PyResult<()> {
        if self.cancelled() {
            return Err(PyRuntimeError::new_err("expired invocation"));
        }
        let value: serde_json::Value = serde_json::from_str(value)
            .map_err(|_| PyValueError::new_err("expected a JSON value"))?;
        py.detach(|| self.db.set(namespace, key, value))
            .map_err(|_| PyRuntimeError::new_err("module storage write failed"))
    }

    fn get_me(&self, py: Python<'_>) -> PyResult<UserData> {
        self.wait(py, async {
            let user = self
                .client
                .get_me()
                .await
                .map_err(|_| PyRuntimeError::new_err("Telegram get_me failed"))?;
            let u = crate::botapi::User::from_tl(&user.raw)
                .ok_or_else(|| PyRuntimeError::new_err("Telegram returned no user"))?;
            Ok((
                u.id,
                u.first_name,
                u.last_name,
                u.username,
                u.is_premium.unwrap_or(false),
            ))
        })
    }

    fn invoke(&self, py: Python<'_>, data: Vec<u8>) -> PyResult<(Vec<u8>, i32, String)> {
        if data.len() < 4 || data.len() > 2 * 1024 * 1024 || !data.len().is_multiple_of(4) {
            return Err(PyValueError::new_err("invalid TL request length"));
        }
        let id = u32::from_le_bytes(data[..4].try_into().unwrap());
        if !supported(id) {
            return Err(PyNotImplementedError::new_err(format!(
                "unsupported TL request 0x{id:08x}"
            )));
        }
        self.wait(py, async {
            match self.client.invoke(&Packet(data)).await {
                Ok(result) => Ok((result.0, 0, String::new())),
                Err(InvocationError::Rpc(error)) => {
                    let name = match error.value {
                        Some(n) => format!("{}_{n}", error.name),
                        None => error.name,
                    };
                    Ok((vec![], error.code, name))
                }
                Err(_) => Err(PyRuntimeError::new_err("Telegram transport failed")),
            }
        })
    }

    fn input_peer(&self, py: Python<'_>, target: String) -> PyResult<Vec<u8>> {
        self.wait(py, async {
            let peer = if target == "me" || target == "self" || target == self.owner.to_string() {
                PeerId::self_user().to_ambient_ref()
            } else {
                let actor = crate::native_bot::NativeBot {
                    client: self.client.clone(),
                    id: self.owner,
                    username: String::new(),
                    session: Some(self.peer_cache.clone()),
                };
                actor
                    .resolve_chat(&target)
                    .await
                    .map_err(|e| PyValueError::new_err(e.to_string()))?
            };
            Ok(tl::enums::InputPeer::from(peer).to_bytes())
        })
    }

    #[pyo3(signature = (source, part, dc_id=None))]
    fn download_part(
        &self,
        py: Python<'_>,
        source: Vec<u8>,
        part: i32,
        dc_id: Option<i32>,
    ) -> PyResult<Vec<u8>> {
        if part < 0 {
            return Err(PyValueError::new_err("negative download offset"));
        }
        let location = tl::enums::InputFileLocation::from_bytes(&source)
            .map_err(|_| PyValueError::new_err("invalid InputFileLocation"))?;
        self.wait(py, async {
            let mut download = self
                .client
                .iter_download(&Location(location, dc_id))
                .chunk_size(512 * 1024)
                .skip_chunks(part);
            download
                .next()
                .await
                .map(Option::unwrap_or_default)
                .map_err(|_| PyRuntimeError::new_err("Telegram download failed"))
        })
    }
}

struct Location(tl::enums::InputFileLocation, Option<i32>);
impl Downloadable for Location {
    fn to_raw_input_location(&self) -> Option<tl::enums::InputFileLocation> {
        Some(self.0.clone())
    }
    fn dc_id(&self) -> Option<i32> {
        self.1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn python_tl_preserves_constructor_and_result_bytes() {
        let request = tl::functions::updates::GetState {};
        assert!(supported(tl::functions::updates::GetState::CONSTRUCTOR_ID));
        assert!(supported(
            tl::functions::messages::SendMessage::CONSTRUCTOR_ID
        ));
        assert!(!supported(tl::functions::help::GetConfig::CONSTRUCTOR_ID));
        let buffer = request.to_bytes();
        assert_eq!(Packet::from_bytes(&buffer).unwrap().to_bytes(), buffer);
        let wire = [0x15, 0xc4, 0xb5, 0x1c, 0, 0, 0, 0];
        assert_eq!(Packet::from_bytes(&wire).unwrap().0, wire);
    }
}
