//! Image files to pixels.

use std::io::Cursor;

use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageReader, ImageResult, Limits};

/// Opens a PNG, JPEG or WebP file and turns photos upright.
///
/// Phones store photos as the sensor saw them and note in the file how to turn them.
///
/// # Arguments
///
/// * `file` - Content of the file.
///
/// # Returns
///
/// The image as other programs show it.
///
/// # Errors
///
/// Fails if the file is of another kind, damaged, or would take more than 512 MiB of memory.
///
/// # Examples
///
/// ```
/// use std::io::Cursor;
///
/// use qoolr::image::{DynamicImage, ImageFormat};
/// use qoolr::open_image;
///
/// let mut file = Cursor::new(Vec::new());
/// DynamicImage::new_rgb8(40, 30).write_to(&mut file, ImageFormat::Png)?;
/// assert_eq!(open_image(file.get_ref())?.width(), 40);
/// # Ok::<(), qoolr::image::ImageError>(())
/// ```
pub fn open_image(file: &[u8]) -> ImageResult<DynamicImage> {
    let mut decoder = ImageReader::new(Cursor::new(file))
        .with_guessed_format()?
        .into_decoder()?;
    let mut limits = Limits::default();
    limits.reserve(decoder.total_bytes())?;
    decoder.set_limits(limits)?;
    // Damaged metadata is no reason to refuse the pixels.
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut photo = DynamicImage::from_decoder(decoder)?;
    photo.apply_orientation(orientation);
    Ok(photo)
}

#[cfg(test)]
pub(crate) mod tests {
    use image::codecs::jpeg::JpegEncoder;
    use image::{GenericImageView, ImageEncoder, ImageError, Rgb, RgbImage};

    use super::*;

    /// A JPEG file of `photo` with an EXIF block that says how to turn it.
    pub(crate) fn tagged(photo: &RgbImage, orientation: u8) -> Vec<u8> {
        let mut exif = b"MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".to_vec();
        exif.extend([orientation, 0, 0, 0, 0, 0, 0]);
        let mut file = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut file, 95);
        encoder.set_exif_metadata(exif).expect("supported by JPEG");
        encoder.encode_image(photo).expect("a small image");
        file
    }

    #[test]
    fn photos_are_turned_upright() {
        // Yellow on the left, which is the top once the photo is turned clockwise.
        let photo = RgbImage::from_fn(64, 32, |x, _| {
            Rgb(if x < 32 {
                [250, 210, 40]
            } else {
                [20, 50, 160]
            })
        });
        for (orientation, size, yellow) in [
            (1, (64, 32), (8, 16)),
            (3, (64, 32), (56, 16)),
            (6, (32, 64), (16, 8)),
            (8, (32, 64), (16, 56)),
            // There is no such orientation.
            (77, (64, 32), (8, 16)),
        ] {
            let image = open_image(&tagged(&photo, orientation)).expect("a valid file");
            assert_eq!(image.dimensions(), size, "{orientation}");
            let red = image.get_pixel(yellow.0, yellow.1).0[0];
            assert!(red > 200, "{orientation}: {red}");
        }
    }

    #[test]
    fn huge_images_are_refused_before_they_take_memory() {
        // Only the header of a PNG file, which claims 60,000 by 60,000 pixels.
        let mut header = b"IHDR\0\0\xea\x60\0\0\xea\x60\x08\x06\0\0\0".to_vec();
        let checksum = crc32fast::hash(&header).to_be_bytes();
        header.extend(checksum);
        let file = [
            b"\x89PNG\r\n\x1a\n\0\0\0\r",
            &header[..],
            b"\0\0\0\0IDAT\x35\xaf\x06\x1e",
        ];
        let error = open_image(&file.concat()).expect_err("too large");
        assert!(matches!(error, ImageError::Limits(_)), "{error}");
    }
}
