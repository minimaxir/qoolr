//! Reading symbols.

use image::DynamicImage;
use pyo3::PyClass;
use pyo3::prelude::*;

use super::convert::ImageSource;
use crate::{Corners, DecodeOptions};

/// Limits for reading images; those that are missing keep their defaults.
fn options(max_symbols: Option<usize>, max_message_bytes: Option<usize>) -> DecodeOptions {
    let mut options = DecodeOptions::new();
    if let Some(count) = max_symbols {
        options = options.with_max_symbols(count);
    }
    if let Some(bytes) = max_message_bytes {
        options = options.with_max_message_bytes(bytes);
    }
    options
}

/// Moves values to Python.
fn wrap<T, W>(py: Python<'_>, values: impl IntoIterator<Item = T>) -> PyResult<Vec<Py<W>>>
where
    W: PyClass + From<T> + Into<PyClassInitializer<W>>,
{
    values
        .into_iter()
        .map(|value| Py::new(py, W::from(value)))
        .collect()
}

fn open_all(images: Vec<ImageSource>) -> PyResult<Vec<DynamicImage>> {
    images.into_iter().map(ImageSource::open).collect()
}

/// A symbol recovered from a photo.
#[pyclass(frozen, eq, module = "qoolr")]
#[derive(PartialEq)]
pub(super) struct DecodedSymbol(crate::DecodedSymbol);

impl From<crate::DecodedSymbol> for DecodedSymbol {
    fn from(symbol: crate::DecodedSymbol) -> Self {
        Self(symbol)
    }
}

#[pymethods]
impl DecodedSymbol {
    /// The message.
    #[getter]
    fn message(&self) -> &[u8] {
        self.0.message()
    }

    /// The message as text, or None if it is not valid UTF-8. Treat it as untrusted input.
    #[getter]
    fn text(&self) -> Option<&str> {
        self.0.message_text()
    }

    /// Name of the file that the message holds, or None. It contains no folders, but anyone can
    /// choose it, so do not let it replace an existing file.
    #[getter]
    fn file_name(&self) -> Option<&str> {
        self.0.file_name()
    }

    /// What the maker says the message is, such as "application/json", or None.
    #[getter]
    fn media_type(&self) -> Option<&str> {
        self.0.media_type()
    }

    /// Zero-based number of the photo in which the symbol was found.
    #[getter]
    fn photo(&self) -> usize {
        self.0.photo()
    }

    /// Modules per side of the symbol, without margin.
    #[getter]
    fn side_modules(&self) -> usize {
        self.0.side_modules()
    }

    /// Bits stored in each module.
    #[getter]
    fn bits_per_module(&self) -> usize {
        self.0.bits_per_module()
    }

    /// Corners in photo pixels as (x, y), clockwise from the symbol's own top left.
    #[getter]
    fn corners(&self) -> Corners {
        self.0.corners()
    }

    /// True if the symbol was seen as its mirror image.
    #[getter]
    fn is_mirrored(&self) -> bool {
        self.0.is_mirrored()
    }

    /// True if dark and light were swapped.
    #[getter]
    fn is_negative(&self) -> bool {
        self.0.is_negative()
    }

    /// Share of bits that were misread before error correction, from 0 to 0.5.
    #[getter]
    fn misread_share(&self) -> f32 {
        self.0.misread_share()
    }

    /// Times the photo was read before the content came out intact.
    #[getter]
    fn rounds(&self) -> usize {
        self.0.rounds()
    }

    fn __repr__(&self) -> String {
        format!(
            "<DecodedSymbol with {} bytes, side_modules={}, misread_share={:.3}>",
            self.message().len(),
            self.side_modules(),
            self.misread_share()
        )
    }
}

/// A place where a symbol was located but could not be read.
#[pyclass(frozen, module = "qoolr")]
pub(super) struct UnreadableSymbol(crate::UnreadableSymbol);

impl From<crate::UnreadableSymbol> for UnreadableSymbol {
    fn from(symbol: crate::UnreadableSymbol) -> Self {
        Self(symbol)
    }
}

#[pymethods]
impl UnreadableSymbol {
    /// Zero-based number of the photo.
    #[getter]
    fn photo(&self) -> usize {
        self.0.photo()
    }

    /// Corners in photo pixels as (x, y).
    #[getter]
    fn corners(&self) -> Corners {
        self.0.corners()
    }

    /// The reason, as an exception that was not raised.
    #[getter]
    fn error<'py>(&self, py: Python<'py>) -> Bound<'py, PyAny> {
        PyErr::from(self.0.error().clone())
            .into_value(py)
            .into_bound(py)
            .into_any()
    }

    fn __repr__(&self) -> String {
        format!("<UnreadableSymbol: {}>", self.0.error())
    }
}

/// Everything found in one or more photos.
#[pyclass(frozen, get_all, module = "qoolr")]
pub(super) struct DecodedImage {
    /// All symbols that were read, in reading order.
    symbols: Vec<Py<DecodedSymbol>>,
    /// Places where a symbol was located but could not be read.
    unreadable: Vec<Py<UnreadableSymbol>>,
}

impl DecodedImage {
    fn new(py: Python<'_>, found: crate::DecodedImage) -> PyResult<Self> {
        Ok(Self {
            unreadable: wrap(py, found.unreadable().iter().cloned())?,
            symbols: wrap(py, found.into_symbols())?,
        })
    }
}

#[pymethods]
impl DecodedImage {
    fn __repr__(&self) -> String {
        format!(
            "<DecodedImage with {} symbols, {} unreadable>",
            self.symbols.len(),
            self.unreadable.len()
        )
    }
}

/// Reads one symbol. The first one found counts if there are several.
///
/// Args:
///     image: A path, the bytes of an image file, an array of 8-bit pixels with shape (height,
///         width) or (height, width, channels) in RGB or RGBA order, or a Pillow image. Files are
///         turned upright as their EXIF data says, and corners refer to the upright photo.
///     max_message_bytes: Refuse messages that decompress to more bytes, by default 64 MiB. Set
///         this to the longest message you expect if photos come from strangers.
///
/// Raises:
///     NotFoundError: The image shows no symbol.
///     UnreadableError: The symbol is too damaged.
///     QoolrError: The message is too long or its content invalid.
///     OSError: The file cannot be read.
///     ValueError: The file is not an image.
#[pyfunction]
#[pyo3(signature = (image, *, max_message_bytes = None))]
pub(super) fn decode(
    py: Python<'_>,
    image: ImageSource,
    max_message_bytes: Option<usize>,
) -> PyResult<DecodedSymbol> {
    py.detach(|| {
        let options = options(None, max_message_bytes);
        let symbol = crate::decode::decode_first(&image.open()?, options)?;
        Ok(symbol.into())
    })
}

/// Reads every symbol in a photo.
///
/// Args:
///     image: As for `decode`.
///     max_symbols: Stop once this many symbols were read, by default 256.
///     max_message_bytes: As for `decode`.
///
/// Raises:
///     OSError: The file cannot be read.
///     ValueError: The file is not an image.
#[pyfunction]
#[pyo3(signature = (image, *, max_symbols = None, max_message_bytes = None))]
pub(super) fn decode_all(
    py: Python<'_>,
    image: ImageSource,
    max_symbols: Option<usize>,
    max_message_bytes: Option<usize>,
) -> PyResult<DecodedImage> {
    let options = options(max_symbols, max_message_bytes);
    let found = py.detach(|| PyResult::Ok(crate::decode_all(&image.open()?, &options)))?;
    DecodedImage::new(py, found)
}

/// Reads every symbol in several photos of the same scene, also those that no single photo shows
/// well enough.
///
/// Args:
///     images: The photos, each as for `decode`.
///     max_symbols: As for `decode_all`.
///     max_message_bytes: As for `decode`.
///
/// Raises:
///     OSError: A file cannot be read.
///     ValueError: A file is not an image.
#[pyfunction]
#[pyo3(signature = (images, *, max_symbols = None, max_message_bytes = None))]
pub(super) fn decode_burst(
    py: Python<'_>,
    images: Vec<ImageSource>,
    max_symbols: Option<usize>,
    max_message_bytes: Option<usize>,
) -> PyResult<DecodedImage> {
    let options = options(max_symbols, max_message_bytes);
    let found = py.detach(|| PyResult::Ok(crate::decode_burst(&open_all(images)?, &options)))?;
    DecodedImage::new(py, found)
}
