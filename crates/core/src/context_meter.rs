//! Estimate draft context without opening attachment contents.

use super::{session_error, Core, CoreSession};
use nonius_models::{estimate_prompt_tokens, estimate_tokens};
use nonius_protocol::{NoniusError, Result};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ContextMeter {
    pub capacity: u32,
    pub history: u32,
    pub draft: u32,
    pub skills: u32,
    pub files: u32,
    pub external_files: usize,
}

impl ContextMeter {
    pub fn remaining(self) -> u32 {
        self.capacity.saturating_sub(
            self.history
                .saturating_add(self.draft)
                .saturating_add(self.skills)
                .saturating_add(self.files),
        )
    }

    pub fn summary(self) -> String {
        let external = if self.external_files == 0 {
            String::new()
        } else {
            format!(" · {} external pending", self.external_files)
        };
        format!(
            "≈ {} / {} left · history {} · draft {} · skills {} · files {}{external}",
            self.remaining(),
            self.capacity,
            self.history,
            self.draft,
            self.skills,
            self.files
        )
    }
}

impl Core {
    pub async fn context_history(&self, session: &CoreSession) -> Result<u32> {
        let id = session.session_id().to_owned();
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || {
            let stored = store
                .lock()
                .map_err(|_| NoniusError::Internal("session store lock is poisoned".into()))?
                .messages(&id)
                .map_err(session_error)?;
            let messages = stored
                .into_iter()
                .map(|message| message.message)
                .collect::<Vec<_>>();
            Ok(estimate_prompt_tokens("", &[], &messages))
        })
        .await
        .map_err(|error| NoniusError::Internal(format!("context estimate failed: {error}")))?
    }

    pub fn context_meter(
        &self,
        session: &CoreSession,
        draft: &str,
        images: usize,
        pasted_files: &[std::path::PathBuf],
        history: u32,
    ) -> ContextMeter {
        let expanded = self.expand_skill_mentions(draft);
        let draft_tokens = estimate_tokens(draft);
        let mut meter = ContextMeter {
            capacity: session.route.model.usable_context(),
            history,
            draft: draft_tokens,
            skills: expanded
                .as_ref()
                .ok()
                .map_or(0, |text| estimate_tokens(text).saturating_sub(draft_tokens)),
            files: (images.min(u32::MAX as usize) as u32).saturating_mul(1024),
            external_files: 0,
        };
        for path in self.draft_file_mentions(expanded.as_deref().unwrap_or(draft)) {
            if !path.starts_with(&self.workspace_root) {
                meter.external_files += 1;
            } else if let Ok(metadata) = path.metadata() {
                use nonius_attachments::detect::{detect, AttachmentKind};
                let kind = detect(&path);
                let estimate = match kind {
                    AttachmentKind::Image { .. } => {
                        if session.model_supports_images() {
                            1024
                        } else {
                            0
                        }
                    }
                    _ if super::should_prepare_attachment(&path)
                        || pasted_files.contains(&path) =>
                    {
                        u32::try_from(metadata.len().div_ceil(4)).unwrap_or(u32::MAX)
                    }
                    _ => 0,
                };
                meter.files = meter.files.saturating_add(estimate);
            }
        }
        meter
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remaining_saturates_and_labels_pending_external_files() {
        let mut meter = ContextMeter {
            capacity: 20,
            history: 7,
            draft: 4,
            skills: 2,
            files: 1,
            external_files: 1,
        };
        assert_eq!(meter.remaining(), 6);
        assert!(meter.summary().contains("1 external pending"));
        meter.files = u32::MAX;
        assert_eq!(meter.remaining(), 0);
    }
}
