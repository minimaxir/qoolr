//! Python values that functions accept.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::{fs, io};

use image::{DynamicImage, GrayImage, RgbImage, RgbaImage};
use pyo3::buffer::PyBuffer;
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::pybacked::{PyBackedBytes, PyBackedStr};
use pyo3::types::PyBytes;

use super::encode;
use super::error::image_error;
use crate::{LogoPosition, ModuleShape, Redundancy, open_image, parse_color};

/// Makes an enum readable from the names of its variants.
macro_rules! named {
    ($type:ty { $first:literal => $default:ident $(, $name:literal => $variant:ident)* $(,)? }) => {
        impl<'a, 'py> FromPyObject<'a, 'py> for $type {
            type Error = PyErr;

            fn extract(value: Borrowed<'a, 'py, PyAny>) -> PyResult<Self> {
                match value.extract::<&str>()? {
                    $first => Ok(Self::$default),
                    $($name => Ok(Self::$variant),)*
                    other => Err(PyValueError::new_err(format!(
                        concat!("expected ", $first, $(", ", $name,)* ", not {:?}"),
                        other
                    ))),
                }
            }
        }
    };
}

named!(Redundancy {
    "low" => Low,
    "medium" => Medium,
    "high" => High,
    "extreme" => Extreme,
});
named!(ModuleShape {
    "square" => Square,
    "fluid" => Fluid,
    "dots" => Dots,
    "tiles" => Tiles,
    "diamonds" => Diamonds,
});
named!(LogoPosition {
    "center" => Center,
    "top-left" => TopLeft,
    "top-right" => TopRight,
    "bottom-left" => BottomLeft,
    "bottom-right" => BottomRight,
});

/// Text or bytes to encode, borrowed from Python.
#[derive(FromPyObject)]
pub(super) enum Content {
    #[pyo3(transparent, annotation = "str")]
    Text(PyBackedStr),
    #[pyo3(transparent, annotation = "bytes")]
    Bytes(PyBackedBytes),
}

impl AsRef<[u8]> for Content {
    fn as_ref(&self) -> &[u8] {
        match self {
            Self::Text(text) => text.as_bytes(),
            Self::Bytes(bytes) => bytes,
        }
    }
}

/// Color in CSS notation or as red, green and blue.
pub(super) struct Color(pub(super) [u8; 3]);

impl<'a, 'py> FromPyObject<'a, 'py> for Color {
    type Error = PyErr;

    fn extract(value: Borrowed<'a, 'py, PyAny>) -> PyResult<Self> {
        if let Ok(text) = value.extract::<&str>() {
            return parse_color(text).map(Self).ok_or_else(|| {
                PyValueError::new_err(format!("colors are written like #14183c, not {text:?}"))
            });
        }
        let (red, green, blue) = value.extract()?;
        Ok(Self([red, green, blue]))
    }
}

/// A palette or its name.
pub(super) struct PaletteChoice(pub(super) crate::Palette);

impl<'a, 'py> FromPyObject<'a, 'py> for PaletteChoice {
    type Error = PyErr;

    fn extract(value: Borrowed<'a, 'py, PyAny>) -> PyResult<Self> {
        match value.cast::<encode::Palette>() {
            Ok(palette) => Ok(Self(palette.get().0)),
            Err(_) => Ok(Self(value.extract::<&str>()?.parse()?)),
        }
    }
}

/// A mask or the name of an icon.
pub(super) struct MaskChoice(pub(super) crate::Mask);

impl<'a, 'py> FromPyObject<'a, 'py> for MaskChoice {
    type Error = PyErr;

    fn extract(value: Borrowed<'a, 'py, PyAny>) -> PyResult<Self> {
        match value.cast::<encode::Mask>() {
            Ok(mask) => Ok(Self(mask.get().0.clone())),
            Err(_) => encode::Mask::from_icon(value.py(), value.extract()?, 0.0, None)
                .map(|mask| Self(mask.0)),
        }
    }
}

/// Content of a file, or where to find it.
#[derive(FromPyObject)]
pub(super) enum FileSource {
    #[pyo3(transparent, annotation = "bytes")]
    Content(PyBackedBytes),
    #[pyo3(transparent, annotation = "path")]
    Path(PathBuf),
}

impl FileSource {
    /// Returns the content of the file.
    pub(super) fn read(&self) -> PyResult<Cow<'_, [u8]>> {
        match self {
            Self::Content(content) => Ok(Cow::Borrowed(content)),
            Self::Path(path) => Ok(Cow::Owned(with_path(fs::read(path), path)?)),
        }
    }
}

/// Adds the path to the error of a file operation.
pub(super) fn with_path<T>(outcome: io::Result<T>, path: &Path) -> PyResult<T> {
    outcome.map_err(|error| {
        io::Error::new(error.kind(), format!("{}: {error}", path.display())).into()
    })
}

/// Anything that Python programs keep images in. Files are opened later, without the
/// interpreter lock, and turned upright. Pixels stay as the program knows them.
pub(super) enum ImageSource {
    File(FileSource),
    Pixels(DynamicImage),
}

impl ImageSource {
    /// Returns the pixels.
    pub(super) fn open(self) -> PyResult<DynamicImage> {
        match self {
            Self::File(file) => open_image(&file.read()?).map_err(image_error),
            Self::Pixels(image) => Ok(image),
        }
    }
}

impl<'a, 'py> FromPyObject<'a, 'py> for ImageSource {
    type Error = PyErr;

    fn extract(value: Borrowed<'a, 'py, PyAny>) -> PyResult<Self> {
        if let Ok(file) = value.extract() {
            return Ok(Self::File(file));
        }
        if let Ok(buffer) = value.extract::<PyBuffer<u8>>() {
            let pixels = buffer.to_vec(value.py())?;
            return from_pixels(buffer.shape(), pixels).map(Self::Pixels);
        }
        if value.hasattr("mode")? && value.hasattr("tobytes")? {
            return from_pillow(&value).map(Self::Pixels);
        }
        Err(PyTypeError::new_err(format!(
            "expected a path, the bytes of an image file, an array of 8-bit pixels or a Pillow \
             image, not {}",
            value.get_type().name()?
        )))
    }
}

/// Copies the pixels of a Pillow image.
fn from_pillow(image: &Bound<'_, PyAny>) -> PyResult<DynamicImage> {
    let mode = image.getattr("mode")?;
    let (image, channels) = match mode.extract()? {
        "L" => (image.clone(), 1),
        "RGB" => (image.clone(), 3),
        "RGBA" => (image.clone(), 4),
        _ if image.getattr("has_transparency_data")?.is_truthy()? => {
            (image.call_method1("convert", ("RGBA",))?, 4)
        }
        _ => (image.call_method1("convert", ("RGB",))?, 3),
    };
    let (width, height) = image.getattr("size")?.extract()?;
    let pixels = image.call_method0("tobytes")?;
    let pixels = pixels.cast::<PyBytes>()?.as_bytes().to_vec();
    from_pixels(&[height, width, channels], pixels)
}

/// Interprets rows of pixels with one, three or four channels.
fn from_pixels(shape: &[usize], pixels: Vec<u8>) -> PyResult<DynamicImage> {
    let (height, width, channels) = match *shape {
        [height, width] => (height, width, 1),
        [height, width, channels] => (height, width, channels),
        _ => (0, 0, 0),
    };
    let image = match (u32::try_from(width), u32::try_from(height), channels) {
        (Ok(width), Ok(height), 1) => GrayImage::from_raw(width, height, pixels).map(Into::into),
        (Ok(width), Ok(height), 3) => RgbImage::from_raw(width, height, pixels).map(Into::into),
        (Ok(width), Ok(height), 4) => RgbaImage::from_raw(width, height, pixels).map(Into::into),
        _ => None,
    };
    image.ok_or_else(|| {
        PyValueError::new_err(format!(
            "expected pixels of shape (height, width), (height, width, 3) or (height, width, 4), \
             not {shape:?}"
        ))
    })
}
