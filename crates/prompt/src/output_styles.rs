//! Gaya jawaban yang dapat dipilih untuk system prompt.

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
                Some("Jawab langsung dan ringkas. Utamakan hasil dan langkah penting.")
            }
            Self::Detailed => {
                Some("Jelaskan alasan, perubahan, dan hasil verifikasi dengan cukup terperinci.")
            }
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
