//! List workspace sessions or resume one in the REPL.
use loom_core::{Core, CoreSession};
use loom_protocol::Result;

pub async fn select(core: &Core, session_id: Option<&str>) -> Result<Option<CoreSession>> {
    match session_id {
        Some(id) => {
            let resumed = core.resume_session(id).await?;
            println!("Resuming session {id} with model {}.", resumed.model);
            Ok(Some(resumed.session))
        }
        None => {
            let sessions = core.list_sessions().await?;
            if sessions.is_empty() {
                println!("No saved sessions in this workspace.");
            }
            for session in sessions {
                let title = session
                    .title
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                let title = if title.is_empty() {
                    "Untitled session"
                } else {
                    &title
                };
                println!("{}\t{}", session.id, title);
            }
            Ok(None)
        }
    }
}
