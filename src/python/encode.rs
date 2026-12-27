//! Settings and functions for encoding.

use std::ffi::CString;

use image::RgbaImage;
use pyo3::exceptions::{PyUserWarning, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyDict;

use super::convert::{Color, Content, ImageSource, Named, PaletteChoice, ShapeChoice, within};
use super::draw::Code;
use crate::{ErrorCorrection, Message};

/// Colors used to draw a code.
///
/// Args:
///     name: One of `Palette.names()`, optionally followed by the number of colors as in
///         "viridis4", or a list of colors such as "#14183c,#c8285a,#ff8c5a,#fff0dc", which is
///         treated as by `from_colors`.
///
/// Raises:
///     QoolrError: There is no such palette, or its colors are too similar.
#[pyclass(frozen, eq, module = "qoolr")]
#[derive(PartialEq)]
pub(super) struct Palette(pub(super) crate::Palette);

#[pymethods]
impl Palette {
    #[new]
    pub(super) fn new(py: Python<'_>, name: &str) -> PyResult<Self> {
        let palette = Self(name.parse()?);
        if name.contains(',') {
            let listed = name.split(',').filter_map(crate::parse_color);
            palette.warn_of_changes(py, &listed.collect::<Vec<_>>())?;
        }
        Ok(palette)
    }

    /// Uses the given colors in any order. Repeated ones count once.
    ///
    /// Of other numbers than 2, 4, 8 or 16 colors, the most distinguishable are used, and without
    /// enough contrast the darkest becomes darker and the lightest lighter. Either causes a
    /// `UserWarning` that lists the colors of the code.
    ///
    /// Raises:
    ///     QoolrError: There are too few or too many colors, or they are too similar.
    #[staticmethod]
    fn from_colors(py: Python<'_>, colors: Vec<Color>) -> PyResult<Self> {
        let colors = to_rgb(&colors);
        let palette = Self(crate::Palette::from_colors(&colors)?);
        palette.warn_of_changes(py, &colors)?;
        Ok(palette)
    }

    /// Picks the most distinguishable `2 ** bits` colors of a gradient through `stops`.
    ///
    /// Without enough contrast the darkest color becomes darker and the lightest lighter. `colors`
    /// has the result.
    ///
    /// Raises:
    ///     QoolrError: `bits` is not between 1 and 4, or the stops are too few or too similar.
    #[staticmethod]
    #[pyo3(signature = (stops, bits = 3))]
    fn from_stops(stops: Vec<Color>, bits: usize) -> PyResult<Self> {
        Ok(Self(crate::Palette::from_stops(&to_rgb(&stops), bits)?))
    }

    /// Picks the most distinguishable `2 ** bits` colors of `image`, for codes that show it.
    ///
    /// Raises:
    ///     QoolrError: `bits` is not between 1 and 4, or the image has too few colors.
    #[staticmethod]
    #[pyo3(signature = (image, bits = 3))]
    fn from_picture(py: Python<'_>, image: ImageSource, bits: usize) -> PyResult<Self> {
        py.detach(|| {
            let picture = image.open()?.into_rgba8();
            Ok(Self(crate::Palette::from_picture(&picture, bits)?))
        })
    }

    /// Names of all palettes.
    #[staticmethod]
    fn names() -> Vec<String> {
        crate::Palette::names().collect()
    }

    /// Bits stored in each square.
    #[getter]
    fn bits(&self) -> usize {
        self.0.bits()
    }

    /// Red, green and blue of every color.
    #[getter]
    fn colors(&self) -> Vec<(u8, u8, u8)> {
        self.0.colors().iter().map(|&color| color.into()).collect()
    }

    fn __repr__(&self) -> String {
        let colors = self.0.colors().iter();
        let colors = colors.map(|[red, green, blue]| format!("#{red:02x}{green:02x}{blue:02x}"));
        format!("Palette({:?})", colors.collect::<Vec<_>>().join(","))
    }
}

impl Palette {
    /// Warns if the colors are not exactly those that were `listed`.
    fn warn_of_changes(&self, py: Python<'_>, listed: &[[u8; 3]]) -> PyResult<()> {
        let Some(changes) = self.0.describe_changes(listed) else {
            return Ok(());
        };
        let category = py.get_type::<PyUserWarning>();
        PyErr::warn(py, &category, &CString::new(changes)?, 1)
    }
}

fn to_rgb(colors: &[Color]) -> Vec<[u8; 3]> {
    colors.iter().map(|color| color.0).collect()
}

/// Side of the picture that an icon is traced from, and the nominal size of the icon. Wide icons
/// exceed it by up to three quarters when they are rotated.
const TRACED_PIXELS: u32 = 512;
const ICON_PIXELS: u32 = 280;

/// A shape that codes are cut into.
///
/// Args:
///     icon: Name of a Font Awesome Free icon, which the package `icon-to-image` draws. Compact
///         ones such as "heart", "cat", "cloud" or "github" keep the code small.
///     rotate: Clockwise rotation in degrees.
///     style: "solid", "regular" or "brands", by default the usual style of the icon.
///
/// Raises:
///     ValueError: There is no such icon, or the rotation is not finite.
#[pyclass(frozen, eq, module = "qoolr")]
#[derive(PartialEq)]
pub(super) struct Shape(pub(super) crate::Shape);

fn icon_renderer(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("icon_to_image")?.call_method0("IconRenderer")
}

#[pymethods]
impl Shape {
    #[new]
    #[pyo3(signature = (icon, *, rotate = 0.0, style = None))]
    pub(super) fn from_icon(
        py: Python<'_>,
        icon: &str,
        rotate: f32,
        style: Option<&str>,
    ) -> PyResult<Self> {
        if !rotate.is_finite() {
            return Err(PyValueError::new_err("rotate must be a number of degrees"));
        }
        let options = PyDict::new(py);
        options.set_item("icon_size", ICON_PIXELS)?;
        options.set_item("background_color", py.None())?;
        options.set_item("rotate", rotate)?;
        options.set_item("output_format", "webp")?;
        options.set_item("style", style)?;
        let picture = icon_renderer(py)?.call_method(
            "render_icon_bytes",
            (icon, TRACED_PIXELS, TRACED_PIXELS),
            Some(&options),
        )?;
        Self::from_picture(py, picture.extract()?)
    }

    /// Traces a silhouette: what is not transparent or, without transparency, what is dark.
    ///
    /// Raises:
    ///     QoolrError: The image shows no silhouette.
    #[staticmethod]
    fn from_picture(py: Python<'_>, image: ImageSource) -> PyResult<Self> {
        py.detach(|| {
            let picture = image.open()?.into_rgba8();
            Ok(Self(crate::Shape::from_picture(&picture)?))
        })
    }

    /// Names of all icons, in alphabetical order.
    #[staticmethod]
    fn icon_names(py: Python<'_>) -> PyResult<Vec<String>> {
        let mut names: Vec<String> = icon_renderer(py)?.call_method0("list_icons")?.extract()?;
        names.sort_unstable();
        Ok(names)
    }

    fn __repr__(&self) -> String {
        /// Pixels per side that are enough for a percentage.
        const SIDE: usize = 64;
        let share = self.0.coverage(SIDE).iter().sum::<f32>() / (SIDE * SIDE) as f32;
        format!("<Shape that covers {:.0}% of its square>", 100.0 * share)
    }
}

/// An image that the squares of a code form.
///
/// Args:
///     image: What the code shows.
///     strength: How far colors may move toward the image, from 0 to 1. More makes the image
///         smoother and the code harder to read from afar.
#[pyclass(frozen, module = "qoolr")]
pub(super) struct Picture {
    image: RgbaImage,
    strength: f32,
}

#[pymethods]
impl Picture {
    #[new]
    #[pyo3(signature = (image, *, strength = 0.5))]
    fn new(py: Python<'_>, image: ImageSource, strength: f32) -> PyResult<Self> {
        Ok(Self {
            strength: within("strength", strength, 1.0)?,
            image: py.detach(|| image.open())?.into_rgba8(),
        })
    }

    fn __repr__(&self) -> String {
        let (width, height) = self.image.dimensions();
        format!(
            "<Picture of {width}x{height} pixels, strength={}>",
            self.strength
        )
    }
}

/// Settings for creating a code.
///
/// Args:
///     side: Squares per side: 22, 28, 34, 40, or 58 to 580 in steps of 18. By default the
///         smallest code that fits is chosen.
///     error_correction: Minimum share of error correction: "low", "medium", "high" or "extreme".
///     palette: A palette or its name.
///     shape: Shape that the code is cut into, or the name of an icon.
///     compression: Compress the message where that saves space.
#[pyclass(frozen, eq, module = "qoolr")]
#[derive(PartialEq)]
pub(super) struct QoolrConfig(crate::QoolrConfig);

#[pymethods]
impl QoolrConfig {
    #[new]
    #[pyo3(
        signature = (
            *,
            side = None,
            error_correction = ErrorCorrection::High,
            palette = PaletteChoice(crate::Palette::rgb8()),
            shape = None,
            compression = true,
        ),
        text_signature = "(*, side=None, error_correction='high', palette='rgb8', \
                          shape=None, compression=True)"
    )]
    fn new(
        side: Option<usize>,
        error_correction: ErrorCorrection,
        palette: PaletteChoice,
        shape: Option<ShapeChoice>,
        compression: bool,
    ) -> Self {
        let mut config = crate::QoolrConfig::new()
            .with_error_correction(error_correction)
            .with_palette(palette.0)
            .with_compression(compression);
        if let Some(side) = side {
            config = config.with_side(side);
        }
        if let Some(shape) = shape {
            config = config.with_shape(shape.0);
        }
        Self(config)
    }

    fn __repr__(&self) -> String {
        let config = &self.0;
        let side = config.side.map(|side| format!("side={side}"));
        let shape = config.shape.as_ref();
        let fields = [
            side,
            Some(format!(
                "error_correction='{}'",
                config.error_correction.name()
            )),
            Some(format!("palette={}", Palette(config.palette).__repr__())),
            shape.map(|shape| format!("shape={}", Shape(shape.clone()).__repr__())),
            (!config.compression).then(|| "compression=False".into()),
        ];
        let fields = fields.into_iter().flatten().collect::<Vec<_>>();
        format!("QoolrConfig({})", fields.join(", "))
    }
}

/// Encodes a message in a code.
///
/// Args:
///     message: Any text or bytes.
///     config: Settings of the code.
///     file_name: Name that readers save the message under, for example "notes.txt".
///     media_type: Kind of content, for example "application/json".
///     picture: Image that the squares form. The shorter the message, the clearer it is.
///
/// Raises:
///     MessageTooLongError: The message does not fit.
///     QoolrError: The settings are not supported, or the name or type is not valid.
#[pyfunction]
#[pyo3(signature = (
    message,
    config = None,
    *,
    file_name = None,
    media_type = None,
    picture = None
))]
pub(super) fn encode(
    py: Python<'_>,
    message: Content,
    config: Option<Py<QoolrConfig>>,
    file_name: Option<&str>,
    media_type: Option<&str>,
    picture: Option<Py<Picture>>,
) -> PyResult<Py<Code>> {
    let mut message = Message::from(&message);
    if let Some(name) = file_name {
        message = message.with_file_name(name)?;
    }
    if let Some(media_type) = media_type {
        message = message.with_media_type(media_type)?;
    }
    let code = py.detach(|| {
        let default = crate::QoolrConfig::new();
        let config = config.as_ref().map_or(&default, |config| &config.get().0);
        let picture = picture.as_ref().map(|picture| {
            let Picture { image, strength } = picture.get();
            crate::Picture::new(image).with_strength(*strength)
        });
        match picture {
            Some(picture) => crate::encode_picture(message, config, &picture),
            None => crate::encode_bytes(message, config),
        }
    })?;
    Py::new(py, Code::from(code))
}

/// Largest message of one code in bytes, after compression.
///
/// Args:
///     side: Squares per side.
///     bits: Bits per square, for example 3 for a palette of 8 colors.
///     error_correction: Minimum share of error correction.
///
/// Returns:
///     The number of bytes, or zero for unsupported combinations.
#[pyfunction]
#[pyo3(
    signature = (side, *, bits = 3, error_correction = ErrorCorrection::High),
    text_signature = "(side, *, bits=3, error_correction='high')"
)]
pub(super) fn capacity_bytes(side: usize, bits: usize, error_correction: ErrorCorrection) -> usize {
    crate::capacity_bytes(side, bits, error_correction)
}

/// Squares per side of the largest code that is readable at `camera_pixels` pixels of the photo.
///
/// Args:
///     camera_pixels: Width of the code in the photo, without margin.
///     pixels_per_square: At least 2.05 for ordinary photos and 2.4 for poor ones.
///
/// Returns:
///     A number for `QoolrConfig`, or None if the footprint is too small for any code.
#[pyfunction]
#[pyo3(signature = (camera_pixels, *, pixels_per_square = 2.4))]
pub(super) fn side_for_footprint(camera_pixels: f32, pixels_per_square: f32) -> Option<usize> {
    crate::side_for_footprint(camera_pixels, pixels_per_square)
}
