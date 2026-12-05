//! Clipboard image encoding and size normalization.

use crate::backend::ClipboardImage;
use image::{DynamicImage, ImageFormat, RgbaImage};
use std::io::Cursor;

const MAX_PNG_BYTES: usize = 5 * 1024 * 1024;

pub fn encode_resized_png(image: ClipboardImage, max_dimension: u32) -> Result<Vec<u8>, String> {
    if image.width == 0 || image.height == 0 || max_dimension == 0 {
        return Err("image dimensions must be greater than zero".into());
    }
    let rgba = RgbaImage::from_raw(image.width, image.height, image.rgba)
        .ok_or_else(|| "clipboard image data does not match its dimensions".to_owned())?;
    let mut image = DynamicImage::ImageRgba8(rgba);
    if image.width() > max_dimension || image.height() > max_dimension {
        image = image.thumbnail(max_dimension, max_dimension);
    }

    loop {
        let mut png = Cursor::new(Vec::new());
        image
            .write_to(&mut png, ImageFormat::Png)
            .map_err(|error| format!("could not encode clipboard image: {error}"))?;
        let bytes = png.into_inner();
        if bytes.len() <= MAX_PNG_BYTES {
            return Ok(bytes);
        }
        if image.width() == 1 && image.height() == 1 {
            return Err("clipboard image exceeds the 5 MiB size limit".into());
        }
        image = image.thumbnail((image.width() / 2).max(1), (image.height() / 2).max(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_rgba_clipboard_data_as_png() {
        let png = encode_resized_png(
            ClipboardImage {
                width: 2,
                height: 1,
                rgba: vec![255, 0, 0, 255, 0, 255, 0, 255],
            },
            1,
        )
        .unwrap();
        let decoded = image::load_from_memory_with_format(&png, ImageFormat::Png).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (1, 1));
    }

    #[test]
    fn rejects_invalid_rgba_buffer() {
        assert!(encode_resized_png(
            ClipboardImage {
                width: 2,
                height: 2,
                rgba: vec![0; 3],
            },
            10,
        )
        .is_err());
    }
}
