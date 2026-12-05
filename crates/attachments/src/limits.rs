//! Conservative bounds for local attachment processing.

use crate::{AttachmentError, Result};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AttachmentLimits {
    pub max_file_bytes: u64,
    pub max_image_bytes: usize,
    pub max_image_dimension: u32,
    pub max_image_pixels: u64,
    pub max_text_chars: usize,
    pub max_office_cells: usize,
}

impl Default for AttachmentLimits {
    fn default() -> Self {
        Self {
            max_file_bytes: 10 * 1024 * 1024,
            max_image_bytes: 5 * 1024 * 1024,
            max_image_dimension: 2048,
            max_image_pixels: 40_000_000,
            max_text_chars: 200_000,
            max_office_cells: 20_000,
        }
    }
}

impl AttachmentLimits {
    pub fn validate_file_size(&self, size: u64) -> Result<()> {
        if size > self.max_file_bytes {
            return Err(AttachmentError::TooLarge {
                size,
                limit: self.max_file_bytes,
            });
        }
        Ok(())
    }

    pub fn validate_output_size(&self, size: usize) -> Result<()> {
        if size > self.max_image_bytes {
            return Err(AttachmentError::TooLarge {
                size: size as u64,
                limit: self.max_image_bytes as u64,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_inputs_and_outputs_above_configured_limits() {
        let limits = AttachmentLimits {
            max_file_bytes: 4,
            max_image_bytes: 4,
            ..AttachmentLimits::default()
        };
        assert!(limits.validate_file_size(5).is_err());
        assert!(limits.validate_output_size(5).is_err());
        assert!(limits.validate_file_size(4).is_ok());
    }
}
