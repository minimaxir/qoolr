//! Files that keep every pixel.

use image::DynamicImage;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
#[cfg(feature = "webp")]
use webp::{Encoder, PixelLayout, WebPConfig};

#[cfg(feature = "webp")]
use crate::error::QoolrError;
use crate::error::QoolrResult;
use crate::render::{Drawing, SquareStyle};

impl SquareStyle {
    /// The filter that makes PNG files of drawings with this shape small.
    ///
    /// Filters pay off where rows continue the ones above. Separate squares repeat as a whole
    /// instead, which filters hide, unless they are large and mostly have straight edges.
    ///
    /// # Arguments
    ///
    /// * `square_pixels` - Pixels per side of a square.
    #[must_use]
    pub fn png_filter(self, square_pixels: u32) -> FilterType {
        match self {
            Self::Dots | Self::Diamonds => FilterType::NoFilter,
            Self::Rounded if square_pixels < 32 => FilterType::NoFilter,
            Self::Solid | Self::Fluid | Self::Rounded => FilterType::Adaptive,
        }
    }
}

impl Drawing<'_> {
    /// Creates a PNG file.
    ///
    /// # Arguments
    ///
    /// * `is_transparent` - Whether to leave the background around the code transparent.
    ///
    /// # Returns
    ///
    /// The content of the file, with the pixels of [`to_image`](Self::to_image) or
    /// [`to_transparent_image`](Self::to_transparent_image).
    ///
    /// # Errors
    ///
    /// Fails under the same conditions as [`to_image`](Self::to_image).
    pub fn to_png(&self, is_transparent: bool) -> QoolrResult<Vec<u8>> {
        let image = self.pixels(is_transparent)?;
        let filter = self.square_style.png_filter(self.square_pixels()?);
        let mut file = Vec::new();
        image
            .write_with_encoder(PngEncoder::new_with_quality(
                &mut file,
                CompressionType::Default,
                filter,
            ))
            .expect("PNG stores images of any size");
        Ok(file)
    }

    /// The pixels of [`to_image`](Self::to_image) or
    /// [`to_transparent_image`](Self::to_transparent_image).
    pub(crate) fn pixels(&self, is_transparent: bool) -> QoolrResult<DynamicImage> {
        if is_transparent {
            self.to_transparent_image().map(Into::into)
        } else {
            self.to_image().map(Into::into)
        }
    }

    /// Creates a lossless WebP file.
    ///
    /// # Arguments
    ///
    /// * `is_transparent` - Whether to leave the background around the code transparent.
    ///
    /// # Returns
    ///
    /// The content of the file, with the pixels of [`to_image`](Self::to_image) or
    /// [`to_transparent_image`](Self::to_transparent_image).
    ///
    /// # Errors
    ///
    /// Fails under the same conditions as [`to_image`](Self::to_image), and with
    /// [`QoolrError::ImageTooLarge`] above 16,383 pixels per side, the limit of the format.
    #[cfg(feature = "webp")]
    pub fn to_webp(&self, is_transparent: bool) -> QoolrResult<Vec<u8>> {
        if is_transparent {
            let image = self.to_transparent_image()?;
            compress(&image, PixelLayout::Rgba, image.dimensions())
        } else {
            let image = self.to_image()?;
            compress(&image, PixelLayout::Rgb, image.dimensions())
        }
    }
}

#[cfg(feature = "webp")]
fn compress(
    pixels: &[u8],
    layout: PixelLayout,
    (width, height): (u32, u32),
) -> QoolrResult<Vec<u8>> {
    let mut config = WebPConfig::new().expect("the default settings are valid");
    config.lossless = 1;
    // Keeps the colors of transparent pixels.
    config.exact = 1;
    Encoder::new(pixels, layout, width, height)
        .encode_advanced(&config)
        .map(|file| file.to_vec())
        // Lossless files only fail on their dimensions or on lack of memory.
        .map_err(|_| QoolrError::ImageTooLarge {
            width: width.into(),
            height: height.into(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{QoolrConfig, encode_bytes};

    const SQUARE_STYLES: [SquareStyle; 5] = [
        SquareStyle::Solid,
        SquareStyle::Fluid,
        SquareStyle::Dots,
        SquareStyle::Rounded,
        SquareStyle::Diamonds,
    ];

    #[test]
    fn png_files_keep_every_pixel() {
        let code = encode_bytes("drawing", &QoolrConfig::new()).expect("the message fits");
        for shape in SQUARE_STYLES {
            let drawing = code.drawing().with_square_style(shape);
            for is_transparent in [false, true] {
                let image = drawing.pixels(is_transparent).expect("the image is small");
                let mut filtered = Vec::new();
                image
                    .write_with_encoder(PngEncoder::new_with_quality(
                        &mut filtered,
                        CompressionType::Default,
                        FilterType::Adaptive,
                    ))
                    .expect("PNG stores these pixels");

                let file = drawing.to_png(is_transparent).expect("the image is small");

                let decoded = image::load_from_memory(&file).expect("the file is valid");
                assert_eq!(decoded, image, "{shape:?}, transparent: {is_transparent}");
                assert!(file.len() <= filtered.len(), "{shape:?}");
            }
        }
    }

    #[cfg(feature = "webp")]
    #[test]
    fn webp_files_keep_every_pixel_and_are_smaller_than_png() {
        let code = encode_bytes("drawing", &QoolrConfig::new()).expect("the message fits");
        for shape in SQUARE_STYLES {
            let drawing = code.drawing().with_square_style(shape);
            for is_transparent in [false, true] {
                let image = drawing.pixels(is_transparent).expect("the image is small");
                let png = drawing.to_png(is_transparent).expect("the image is small");

                let file = drawing.to_webp(is_transparent).expect("the image is small");

                let decoded = image::load_from_memory(&file).expect("the file is valid");
                assert_eq!(decoded, image, "{shape:?}, transparent: {is_transparent}");
                assert!(file.len() < png.len(), "{shape:?}");
            }
        }
    }

    #[cfg(feature = "webp")]
    #[test]
    fn dimensions_beyond_the_format_are_refused() {
        let pixels = vec![0; 16_384 * 3];
        assert!(compress(&pixels[3..], PixelLayout::Rgb, (16_383, 1)).is_ok());
        assert_eq!(
            compress(&pixels, PixelLayout::Rgb, (16_384, 1)),
            Err(QoolrError::ImageTooLarge {
                width: 16_384,
                height: 1
            })
        );
    }
}
