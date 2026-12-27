//! Settings and functions for encoding.

use image::RgbaImage;
use pyo3::prelude::*;
use pyo3::types::PyDict;

use super::convert::{Color, Content, ImageSource, MaskChoice, PaletteChoice};
use super::draw::Symbol;
use crate::{Payload, Redundancy};

/// Colors used to draw a symbol.
///
/// Args:
///     name: One of `Palette.names()`, optionally followed by the number of colors as in
///         "viridis4", or a list of colors such as "#14183c,#c8285a,#ff8c5a,#fff0dc".
///
/// Raises:
///     QoolrError: There is no such palette, or its colors are too similar.
#[pyclass(frozen, eq, module = "qoolr")]
#[derive(PartialEq)]
pub(super) struct Palette(pub(super) crate::Palette);

#[pymethods]
impl Palette {
    #[new]
    fn new(name: &str) -> PyResult<Self> {
        Ok(Self(name.parse()?))
    }

    /// Uses the given colors, or the most distinguishable 2, 4, 8 or 16 of them.
    ///
    /// Raises:
    ///     QoolrError: There are too few or too many colors, or they are too similar.
    #[staticmethod]
    fn from_colors(colors: Vec<Color>) -> PyResult<Self> {
        Ok(Self(crate::Palette::from_colors(&to_rgb(&colors))?))
    }

    /// Picks the most distinguishable `2 ** bits` colors of a gradient through `stops`.
    ///
    /// Raises:
    ///     QoolrError: `bits` is not between 1 and 4, or the stops are too few or too similar.
    #[staticmethod]
    #[pyo3(signature = (stops, bits = 3))]
    fn from_stops(stops: Vec<Color>, bits: usize) -> PyResult<Self> {
        Ok(Self(crate::Palette::from_stops(&to_rgb(&stops), bits)?))
    }

    /// Picks the most distinguishable `2 ** bits` colors of `image`, for symbols that show it.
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

    /// Bits stored in each module.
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

fn to_rgb(colors: &[Color]) -> Vec<[u8; 3]> {
    colors.iter().map(|color| color.0).collect()
}

/// Side of the picture that an icon is traced from, and the nominal size of the icon. Wide icons
/// exceed it by up to three quarters when they are rotated.
const TRACED_PIXELS: u32 = 512;
const ICON_PIXELS: u32 = 280;

/// A shape that symbols are cut into.
///
/// Args:
///     icon: Name of a Font Awesome Free icon, which the package `icon-to-image` draws. Compact
///         ones such as "heart", "cat", "cloud" or "github" keep the symbol small.
///     rotate: Clockwise rotation in degrees.
///     style: "solid", "regular" or "brands", by default the usual style of the icon.
///
/// Raises:
///     ValueError: There is no such icon.
#[pyclass(frozen, eq, module = "qoolr")]
#[derive(PartialEq)]
pub(super) struct Mask(pub(super) crate::Mask);

fn icon_renderer(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("icon_to_image")?.call_method0("IconRenderer")
}

#[pymethods]
impl Mask {
    #[new]
    #[pyo3(signature = (icon, *, rotate = 0.0, style = None))]
    pub(super) fn from_icon(
        py: Python<'_>,
        icon: &str,
        rotate: f32,
        style: Option<&str>,
    ) -> PyResult<Self> {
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
            Ok(Self(crate::Mask::from_picture(&picture)?))
        })
    }

    /// Names of all icons, in alphabetical order.
    #[staticmethod]
    fn icon_names(py: Python<'_>) -> PyResult<Vec<String>> {
        let mut names: Vec<String> = icon_renderer(py)?.call_method0("list_icons")?.extract()?;
        names.sort_unstable();
        Ok(names)
    }
}

/// An image that the modules of a symbol form.
///
/// Args:
///     image: What the symbol shows.
///     strength: How far colors may move toward the image, from 0 to 1. More makes the image
///         smoother and the symbol harder to read from afar.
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
            image: py.detach(|| image.open())?.into_rgba8(),
            strength,
        })
    }
}

/// Settings for creating a symbol.
///
/// Args:
///     side_modules: Modules per side: 22, 28, 34, 40, or 58 to 580 in steps of 18. By default the
///         smallest symbol that fits is chosen.
///     redundancy: Minimum share of error correction: "low", "medium", "high" or "extreme".
///     palette: A palette or its name.
///     mask: Shape that the symbol is cut into, or the name of an icon.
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
            side_modules = None,
            redundancy = Redundancy::High,
            palette = PaletteChoice(crate::Palette::rgb8()),
            mask = None,
            compression = true,
        ),
        text_signature = "(*, side_modules=None, redundancy='high', palette='rgb8', \
                          mask=None, compression=True)"
    )]
    fn new(
        side_modules: Option<usize>,
        redundancy: Redundancy,
        palette: PaletteChoice,
        mask: Option<MaskChoice>,
        compression: bool,
    ) -> Self {
        let mut config = crate::QoolrConfig::new()
            .with_redundancy(redundancy)
            .with_palette(palette.0)
            .with_compression(compression);
        if let Some(side) = side_modules {
            config = config.with_side_modules(side);
        }
        if let Some(mask) = mask {
            config = config.with_mask(mask.0);
        }
        Self(config)
    }
}

/// Encodes a message in a symbol.
///
/// Args:
///     payload: Any text or bytes.
///     config: Settings of the symbol.
///     file_name: Name that readers save the message under, for example "notes.txt".
///     media_type: Kind of content, for example "application/json".
///     picture: Image that the modules form. The shorter the message, the clearer it is.
///
/// Raises:
///     PayloadTooLargeError: The message does not fit.
///     QoolrError: The settings are not supported, or the name or type is not valid.
#[pyfunction]
#[pyo3(signature = (
    payload,
    config = None,
    *,
    file_name = None,
    media_type = None,
    picture = None
))]
pub(super) fn encode(
    py: Python<'_>,
    payload: Content,
    config: Option<Py<QoolrConfig>>,
    file_name: Option<&str>,
    media_type: Option<&str>,
    picture: Option<Py<Picture>>,
) -> PyResult<Py<Symbol>> {
    let mut payload = Payload::from(&payload);
    if let Some(name) = file_name {
        payload = payload.with_file_name(name)?;
    }
    if let Some(media_type) = media_type {
        payload = payload.with_media_type(media_type)?;
    }
    let symbol = py.detach(|| {
        let default = crate::QoolrConfig::new();
        let config = config.as_ref().map_or(&default, |config| &config.get().0);
        let picture = picture.as_ref().map(|picture| {
            let Picture { image, strength } = picture.get();
            crate::Picture::new(image).with_strength(*strength)
        });
        match picture {
            Some(picture) => crate::encode_picture(payload, config, &picture),
            None => crate::encode_bytes(payload, config),
        }
    })?;
    Py::new(py, Symbol::from(symbol))
}

/// Largest message of one symbol in bytes, after compression.
///
/// Args:
///     side_modules: Modules per side.
///     bits: Bits per module, for example 3 for a palette of 8 colors.
///     redundancy: Minimum share of error correction.
///
/// Returns:
///     The number of bytes, or zero for unsupported combinations.
#[pyfunction]
#[pyo3(
    signature = (side_modules, *, bits = 3, redundancy = Redundancy::High),
    text_signature = "(side_modules, *, bits=3, redundancy='high')"
)]
pub(super) fn capacity_bytes(side_modules: usize, bits: usize, redundancy: Redundancy) -> usize {
    crate::capacity_bytes(side_modules, bits, redundancy)
}

/// Modules per side of the largest symbol that is readable at `camera_pixels` pixels of the photo.
///
/// Args:
///     camera_pixels: Width of the symbol in the photo, without margin.
///     pixels_per_module: At least 2.05 for ordinary photos and 2.4 for poor ones.
///
/// Returns:
///     A number for `QoolrConfig`, or None if the footprint is too small for any symbol.
#[pyfunction]
#[pyo3(signature = (camera_pixels, *, pixels_per_module = 2.4))]
pub(super) fn side_for_footprint(camera_pixels: f32, pixels_per_module: f32) -> Option<usize> {
    crate::side_for_footprint(camera_pixels, pixels_per_module)
}
