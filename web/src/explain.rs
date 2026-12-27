//! Errors as visitors read them: what happened, and what to do about it.

use qoolr::QoolrError;
use qoolr::image::ImageError;
use wasm_bindgen::JsError;

/// Message for a simulated photo in which no code was found.
#[cfg(feature = "stress")]
pub(crate) const NOT_FOUND: &str = "No code was found in this photo.";

/// Message for a simulated photo with a code that could not be read.
#[cfg(feature = "stress")]
pub(crate) const TOO_DAMAGED: &str = "Too much is damaged or blurred.";

/// Message for an image without codes to photograph again.
#[cfg(feature = "stress")]
pub(crate) const NOTHING_TO_TEST: &str =
    "No code could be read in this image, so there is nothing to test. Choose another one.";

/// Message for a code that could not be made.
pub(crate) fn encoding(error: &QoolrError) -> String {
    match error {
        QoolrError::UnsupportedSize { .. } => {
            "No code has this many squares on each side. Choose 22, 28, 34, 40, or 58 to 580 in steps \
             of 18."
                .into()
        }
        QoolrError::InvalidPalette { reason } => {
            format!("These colors cannot be used: {reason}. Choose others.")
        }
        QoolrError::ShapeTooNarrow => {
            "Too little of the code fits in this shape. Choose a wider shape or a larger code \
             size."
                .into()
        }
        QoolrError::EmptyShape => {
            "The image for the shape is empty. Choose one with a dark or cut-out silhouette.".into()
        }
        QoolrError::LogoTooSmall { .. } => {
            "There is no room for the logo. Choose a larger code size or more error \
             correction."
                .into()
        }
        QoolrError::ImageTooLarge { width, height } => {
            format!("The image would have {width} × {height} pixels. Make it smaller.")
        }
        other => format!("The code could not be made: {other}. Change the settings."),
    }
}

/// Message for a text or file that does not fit.
///
/// # Arguments
///
/// * `length` - Its bytes after compression.
/// * `capacity` - Bytes that fit.
/// * `changes` - Settings that make room.
pub(crate) fn too_long(length: usize, capacity: usize, changes: &[&str]) -> String {
    let advice = match changes {
        [] => String::new(),
        changes => format!(", or choose {}", any_of(changes)),
    };
    format!(
        "This is too long: it takes {length} bytes after compression, and {capacity} fit. Shorten \
         it{advice}."
    )
}

/// Lists alternatives, of which there is at least one.
fn any_of(options: &[&str]) -> String {
    match options {
        [others @ .., last] if !others.is_empty() => format!("{} or {last}", others.join(", ")),
        options => options.concat(),
    }
}

/// Message for an image that was made but cannot be read.
///
/// # Arguments
///
/// * `flaw` - What is wrong with it.
/// * `remedies` - Settings that help, best first.
pub(crate) fn invalid(flaw: &str, remedies: &[&str]) -> String {
    let advice = match remedies {
        [] => "a shorter text".into(),
        remedies => any_of(remedies),
    };
    format!("This image is not a valid code: {flaw}. Try {advice}.")
}

/// Message for a code that was found but not read.
pub(crate) fn decoding(error: &QoolrError) -> String {
    match error {
        QoolrError::Unreadable => {
            "Too much of this code is damaged or blurred. Take a closer, sharper photo.".into()
        }
        QoolrError::UnsupportedContent { .. } => {
            "This code is from a newer version of qoolr, which is needed to read it.".into()
        }
        QoolrError::LimitExceeded { limit } => format!(
            "This code holds more than {} MB. Read it with the qoolr command line.",
            limit >> 20
        ),
        other => format!("This code was found, but not read: {other}. Try another photo."),
    }
}

/// Message for a file that is not a usable picture.
pub(crate) fn picture(error: &ImageError) -> String {
    match error {
        ImageError::Limits(_) => "The image has too many pixels. Choose a smaller one.".into(),
        ImageError::Unsupported(_) => {
            "This file is not a PNG, JPEG or WebP image. Choose one of these.".into()
        }
        _ => "The image file is damaged or incomplete. Save it again, or choose another.".into(),
    }
}

/// Message for an image that could not be turned into a file.
pub(crate) fn saving(_: &ImageError) -> String {
    "The image is too large for this format. Choose SVG or make it smaller.".into()
}

/// Passes a message on to JavaScript.
pub(crate) fn thrown<E>(explain: impl Fn(&E) -> String) -> impl Fn(E) -> JsError {
    move |error| JsError::new(&explain(&error))
}
