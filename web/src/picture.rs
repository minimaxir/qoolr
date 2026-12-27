//! Image files.

use qoolr::image::{
    ExtendedColorType, ImageEncoder, ImageResult, RgbImage, RgbaImage,
    buffer::ConvertBuffer,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};

/// Saves `image` as PNG, without the opacity if there is nothing to see through.
///
/// # Errors
///
/// Fails if the encoder refuses the dimensions.
pub(crate) fn png(image: &RgbaImage, filter: FilterType) -> ImageResult<Vec<u8>> {
    let (width, height) = image.dimensions();
    let is_opaque = image.pixels().all(|pixel| pixel.0[3] == u8::MAX);
    // Smooth transitions of the opacity are harder to compress.
    let level = CompressionType::Level(if is_opaque { 6 } else { 7 });
    let mut file = Vec::new();
    let encoder = PngEncoder::new_with_quality(&mut file, level, filter);
    if is_opaque {
        let image: RgbImage = image.convert();
        encoder.write_image(&image, width, height, ExtendedColorType::Rgb8)?;
    } else {
        encoder.write_image(image, width, height, ExtendedColorType::Rgba8)?;
    }
    Ok(file)
}
