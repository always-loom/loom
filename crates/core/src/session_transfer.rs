//! Fork and import conversation history into a new local session.

use super::{next_session_id, session_error, Core, ResumedCoreSession};
use nonius_protocol::{ContentBlock, NoniusError, Result, Role};
use nonius_session::{NewSession, Session, SessionExport, SessionStore};
use std::{fs::File, io::Read, path::Path};

const MAX_SESSION_IMPORT_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct ForkPoint {
    pub message_id: i64,
    pub label: String,
}

impl Core {
    pub async fn fork_points(&self, session_id: &str) -> Result<Vec<ForkPoint>> {
        let id = session_id.to_owned();
        self.with_history_store(move |store, workspace| {
            workspace_session(store, workspace, &id)?;
            Ok(store
                .messages(&id)
                .map_err(session_error)?
                .into_iter()
                .rev()
                .filter(|message| message.can_fork_after())
                .map(|stored| {
                    let role = if stored.message.role == Role::User {
                        "You"
                    } else {
                        "Nonius"
                    };
                    let snippet = stored
                        .message
                        .content
                        .iter()
                        .find_map(|block| match block {
                            ContentBlock::Text { text } if !text.trim().is_empty() => {
                                Some(text.split_whitespace().collect::<Vec<_>>().join(" "))
                            }
                            _ => None,
                        })
                        .unwrap_or_else(|| "[Attachment]".into());
                    let snippet: String = snippet
                        .chars()
                        .filter(|ch| !ch.is_control())
                        .take(100)
                        .collect();
                    ForkPoint {
                        message_id: stored.id,
                        label: format!("#{id} {role} · {snippet}", id = stored.id),
                    }
                })
                .collect())
        })
        .await
    }

    pub async fn fork_session(
        &self,
        session_id: &str,
        message_id: i64,
    ) -> Result<ResumedCoreSession> {
        let id = session_id.to_owned();
        let new_id = next_session_id()?;
        let record_id = new_id.clone();
        self.with_history_store(move |store, workspace| {
            let source = workspace_session(store, workspace, &id)?;
            let mut messages = store.messages(&id).map_err(session_error)?;
            let index = messages
                .iter()
                .position(|message| message.id == message_id && message.can_fork_after())
                .ok_or_else(|| {
                    NoniusError::Config("That message is no longer an available fork point.".into())
                })?;
            messages.truncate(index + 1);
            store
                .create_history_session(
                    NewSession {
                        id: record_id,
                        cwd: source.cwd,
                        model: source.model,
                        title: source.title.map(|title| format!("Fork of {title}")),
                    },
                    source.mode,
                    messages,
                )
                .map_err(session_error)
        })
        .await?;
        self.resume_session(&new_id).await
    }

    pub async fn import_session(&self, path: &Path) -> Result<ResumedCoreSession> {
        let path = self.workspace_root.join(path);
        let export = tokio::task::spawn_blocking(move || read_export(&path))
            .await
            .map_err(|error| {
                NoniusError::Internal(format!("session import thread failed: {error}"))
            })??;
        let model = export
            .session
            .model
            .filter(|model| self.router.route(model).is_ok())
            .unwrap_or_else(|| self.router.default_route().model.id.clone());
        let new_id = next_session_id()?;
        let record_id = new_id.clone();
        self.with_history_store(move |store, workspace| {
            store
                .create_history_session(
                    NewSession {
                        id: record_id,
                        cwd: workspace.to_string_lossy().into_owned(),
                        model: Some(model),
                        title: export.session.title,
                    },
                    export.session.mode,
                    export.messages,
                )
                .map_err(session_error)
        })
        .await?;
        self.resume_session(&new_id).await
    }

    async fn with_history_store<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut SessionStore, &Path) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let store = self.store.clone();
        let workspace = self.workspace_root.clone();
        tokio::task::spawn_blocking(move || {
            let mut store = store
                .lock()
                .map_err(|_| NoniusError::Internal("session store lock is poisoned".into()))?;
            f(&mut store, &workspace)
        })
        .await
        .map_err(|error| NoniusError::Internal(format!("session store thread failed: {error}")))?
    }
}

fn workspace_session(store: &SessionStore, workspace: &Path, id: &str) -> Result<Session> {
    store
        .get_session(id)
        .map_err(session_error)?
        .filter(|session| Path::new(&session.cwd) == workspace)
        .ok_or_else(|| {
            NoniusError::Config(format!("Session '{id}' was not found in this workspace."))
        })
}

fn read_export(path: &Path) -> Result<SessionExport> {
    let read_error =
        |error| NoniusError::Config(format!("Cannot read {}: {error}", path.display()));
    let metadata = std::fs::metadata(path).map_err(read_error)?;
    if !metadata.is_file() || metadata.len() > MAX_SESSION_IMPORT_BYTES {
        return Err(NoniusError::Config(
            "Session import requires a JSON file of at most 32 MiB.".into(),
        ));
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(read_error)?
        .take(MAX_SESSION_IMPORT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(read_error)?;
    if bytes.len() as u64 > MAX_SESSION_IMPORT_BYTES {
        return Err(NoniusError::Config("Session import exceeds 32 MiB.".into()));
    }
    SessionExport::from_json(&bytes).map_err(session_error)
}
