//! List workspace sessions or resume one in the REPL.
use nonius_core::{Core, CoreSession};
use nonius_protocol::Result;

pub async fn select(
    core: &Core,
    session_id: Option<&str>,
    search: Option<&str>,
) -> Result<Option<CoreSession>> {
    if let Some(id) = session_id {
        let resumed = core.resume_session(id).await?;
        println!("Resuming session {id} with model {}.", resumed.model);
        return Ok(Some(resumed.session));
    }
    let sessions = match search {
        Some(query) => core.search_sessions(query).await?,
        None => core.list_sessions().await?,
    };
    if sessions.is_empty() {
        println!("No matching sessions in this workspace.");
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
