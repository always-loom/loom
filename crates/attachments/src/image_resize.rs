//! Decode, resize, and re-encode common image attachments as bounded PNG data.

use std::io::Cursor;

use image::{imageops::FilterType, ImageFormat, ImageReader};

use crate::{limits::AttachmentLimits, AttachmentError, Result};

pub fn resize_image(
    data: &[u8],
    max_dimension: u32,
    max_pixels: u64,
    max_bytes: usize,
) -> Result<Vec<u8>> {
    if max_dimension == 0 || max_pixels == 0 || max_bytes == 0 {
        return Err(AttachmentError::Invalid(
            "image limits must be greater than zero".into(),
        ));
    }
    let reader = ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .map_err(|error| AttachmentError::Invalid(format!("could not identify image: {error}")))?;
    let (width, height) = reader
        .into_dimensions()
        .map_err(|error| AttachmentError::Invalid(format!("could not read image size: {error}")))?;
    if u64::from(width).saturating_mul(u64::from(height)) > max_pixels {
        return Err(AttachmentError::Invalid(format!(
            "image dimensions {width}x{height} exceed the pixel limit"
        )));
    }

    let image = image::load_from_memory(data)
        .map_err(|error| AttachmentError::Invalid(format!("could not decode image: {error}")))?;
    let resized = image.resize(max_dimension, max_dimension, FilterType::Lanczos3);
    let mut output = Cursor::new(Vec::new());
    resized
        .write_to(&mut output, ImageFormat::Png)
        .map_err(|error| AttachmentError::Invalid(format!("could not encode PNG: {error}")))?;
    let output = output.into_inner();
    AttachmentLimits {
        max_image_bytes: max_bytes,
        ..AttachmentLimits::default()
    }
    .validate_output_size(output.len())?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, ImageFormat, Rgba};

    fn png(width: u32, height: u32) -> Vec<u8> {
        let image = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            width,
            height,
            Rgba([255, 0, 0, 255]),
        ));
        let mut bytes = Cursor::new(Vec::new());
        image.write_to(&mut bytes, ImageFormat::Png).unwrap();
        bytes.into_inner()
    }

    #[test]
    fn resizes_common_images_to_bounded_png() {
        let result = resize_image(&png(4, 2), 2, 100, 1024).unwrap();
        let decoded = image::load_from_memory(&result).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (2, 1));
    }

    #[test]
    fn rejects_decompression_bombs_and_invalid_limits() {
        assert!(resize_image(&png(10, 10), 5, 50, 1024).is_err());
        assert!(resize_image(&png(1, 1), 0, 50, 1024).is_err());
    }
}
