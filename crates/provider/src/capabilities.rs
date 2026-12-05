//! Kapabilitas yang dapat dipakai adapter dan pemilih model.

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProviderCapabilities {
    pub streaming: bool,
    pub tools: bool,
    pub images: bool,
    pub pdf: bool,
}

impl ProviderCapabilities {
    pub const fn text_streaming() -> Self {
        Self {
            streaming: true,
            tools: false,
            images: false,
            pdf: false,
        }
    }
}
