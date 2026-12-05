//! Selectable response styles for the system prompt.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OutputStyle {
    #[default]
    Default,
    Concise,
    Detailed,
}

impl OutputStyle {
    pub(crate) fn instructions(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::Concise => {
                Some("Answer directly and concisely. Prioritize results and important steps.")
            }
            Self::Detailed => Some(
                "Explain the reasoning, changes, and verification results in sufficient detail.",
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_style_adds_no_extra_instruction() {
        assert_eq!(OutputStyle::default().instructions(), None);
        assert!(OutputStyle::Detailed.instructions().is_some());
    }
}
