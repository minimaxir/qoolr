//! Photo to messages.

use qoolr::image::{DynamicImage, RgbaImage};
use qoolr::{Corners, DecodeOptions, decode_all, open_image};
use wasm_bindgen::JsError;
use wasm_bindgen::prelude::wasm_bindgen;

use crate::explain;

/// Longest message in bytes that is unpacked. Hostile codes could otherwise keep the page busy.
const MAX_MESSAGE_BYTES: usize = 4 << 20;

/// A code that was read.
#[wasm_bindgen]
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedCode(qoolr::DecodedCode);

#[wasm_bindgen]
impl DecodedCode {
    /// The message.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn message(&self) -> Vec<u8> {
        self.0.message().to_vec()
    }

    /// The message as text, unless it is not valid UTF-8.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn text(&self) -> Option<String> {
        self.0.message_text().map(str::to_owned)
    }

    /// Name of the file that the message holds.
    #[wasm_bindgen(getter, js_name = fileName)]
    #[must_use]
    pub fn file_name(&self) -> Option<String> {
        self.0.file_name().map(str::to_owned)
    }

    /// What the maker says the message is, such as `application/json`.
    #[wasm_bindgen(getter, js_name = mediaType)]
    #[must_use]
    pub fn media_type(&self) -> Option<String> {
        self.0.media_type().map(str::to_owned)
    }

    /// Four pairs of x and y, clockwise from the top left of the code itself.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn corners(&self) -> Vec<f32> {
        flat(self.0.corners()).collect()
    }
}

/// Everything found in one photo.
#[wasm_bindgen]
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedImage {
    width: u32,
    height: u32,
    codes: Vec<DecodedCode>,
    errors: Vec<String>,
    unreadable_corners: Vec<f32>,
}

#[wasm_bindgen]
impl DecodedImage {
    /// Width of the upright photo in pixels.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height of the upright photo in pixels.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Moves the codes that were read to JavaScript, in reading order.
    #[wasm_bindgen(js_name = takeCodes)]
    pub fn take_codes(&mut self) -> Vec<DecodedCode> {
        std::mem::take(&mut self.codes)
    }

    /// Why other codes could not be read. If the photo shows several codes, each error starts
    /// with a number that goes on after those that were read.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn errors(&self) -> Vec<String> {
        self.errors.clone()
    }

    /// Corners of the codes that were found but not read: four pairs of x and y for each.
    #[wasm_bindgen(getter, js_name = unreadableCorners)]
    #[must_use]
    pub fn unreadable_corners(&self) -> Vec<f32> {
        self.unreadable_corners.clone()
    }
}

impl DecodedImage {
    /// Reads every code in `photo`.
    fn of(photo: &DynamicImage, is_quick: Option<bool>) -> Self {
        let found = match is_quick {
            Some(true) => decode_all(photo, &options().with_quick_search()),
            Some(false) | None => find(photo),
        };
        let unreadable = found.unreadable();
        let is_only_code = found.codes().len() + unreadable.len() == 1;
        let first_unreadable = found.codes().len() + 1;
        let errors = unreadable
            .iter()
            .zip(first_unreadable..)
            .map(|(place, number)| {
                let error = explain::decoding(place.error());
                if is_only_code {
                    error
                } else {
                    format!("Code {number}: {error}")
                }
            });
        Self {
            width: photo.width(),
            height: photo.height(),
            errors: errors.collect(),
            unreadable_corners: unreadable
                .iter()
                .flat_map(|place| flat(place.corners()))
                .collect(),
            codes: found.into_codes().into_iter().map(DecodedCode).collect(),
        }
    }
}

pub(crate) fn flat(corners: Corners) -> impl Iterator<Item = f32> {
    corners.into_iter().flat_map(|(x, y)| [x, y])
}

/// Reads every code in an image file.
///
/// # Arguments
///
/// * `file` - PNG, JPEG or WebP.
/// * `is_quick` - Whether to skip the slow searches for tiny, blurred or mostly destroyed codes.
///
/// # Returns
///
/// The codes, and what is known about others that could not be read. Both are empty if the image
/// shows no code.
///
/// # Errors
///
/// Fails if the file is no image or too large for the memory.
#[wasm_bindgen]
pub fn decode(file: &[u8], is_quick: Option<bool>) -> Result<DecodedImage, JsError> {
    let photo = open_image(file).map_err(explain::thrown(explain::picture))?;
    Ok(DecodedImage::of(&photo, is_quick))
}

/// Reads every code in the pixels of a canvas, for instance a frame of a camera.
///
/// # Arguments
///
/// * `pixels` - Red, green, blue and opacity of every pixel, row by row.
/// * `width` - Pixels per row.
/// * `height` - Number of rows.
/// * `is_quick` - The same as for [`decode`].
///
/// # Returns
///
/// The same as [`decode`].
///
/// # Errors
///
/// Fails if the number of pixels does not match the size.
#[wasm_bindgen(js_name = decodePixels)]
pub fn decode_pixels(
    pixels: Vec<u8>,
    width: u32,
    height: u32,
    is_quick: Option<bool>,
) -> Result<DecodedImage, JsError> {
    let length = u64::from(width) * u64::from(height) * 4;
    let photo = (pixels.len() as u64 == length)
        .then(|| RgbaImage::from_raw(width, height, pixels))
        .flatten()
        .ok_or_else(|| JsError::new("The number of pixels does not match the size."))?;
    Ok(DecodedImage::of(&photo.into(), is_quick))
}

/// Every code in `photo`.
pub(crate) fn find(photo: &DynamicImage) -> qoolr::DecodedImage {
    decode_all(photo, &options())
}

fn options() -> DecodeOptions {
    DecodeOptions::new().with_max_message_bytes(MAX_MESSAGE_BYTES)
}
