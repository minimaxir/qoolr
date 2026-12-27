//! Codes, and how they are drawn.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use image::RgbaImage;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::PyBytes;

use super::convert::{Color, ImageSource, Named, with_path, within};
use super::encode::Palette;
use crate::render::MAX_OUTLINE_SQUARES;
use crate::{Drawing, LogoPosition, SquareStyle};

/// A picture to put on top of a code. The error correction fills in what it hides.
///
/// Args:
///     image: The picture. Its transparent parts hide nothing.
///     position: "center", "top-left", "top-right", "bottom-left" or "bottom-right".
///     share: Share of the squares that the logo may replace, from 0 to 1. By default it depends
///         on the error correction.
#[pyclass(frozen, eq, from_py_object, module = "qoolr")]
#[derive(Clone, PartialEq)]
pub(super) struct Logo {
    picture: Arc<RgbaImage>,
    position: LogoPosition,
    share: Option<f32>,
}

#[pymethods]
impl Logo {
    #[new]
    #[pyo3(
        signature = (image, *, position = LogoPosition::Center, share = None),
        text_signature = "(image, *, position='center', share=None)"
    )]
    fn new(
        py: Python<'_>,
        image: ImageSource,
        position: LogoPosition,
        share: Option<f32>,
    ) -> PyResult<Self> {
        let share = share.map(|share| within("share", share, 1.0)).transpose()?;
        Ok(Self {
            picture: Arc::new(py.detach(|| image.open())?.into_rgba8()),
            position,
            share,
        })
    }

    fn __repr__(&self) -> String {
        let (width, height) = self.picture.dimensions();
        let share = self
            .share
            .map_or_else(String::new, |share| format!(", share={share}"));
        let position = self.position.name();
        format!("<Logo of {width}x{height} pixels, position='{position}'{share}>")
    }
}

/// A picture that shines through the whole code without hiding any square.
///
/// Args:
///     image: The picture. It is cut to the proportions of the drawing.
///     opacity: From 0 (invisible) to 1. Up to 0.25 is harmless in ordinary photos.
#[pyclass(frozen, eq, from_py_object, module = "qoolr")]
#[derive(Clone, PartialEq)]
pub(super) struct Watermark {
    picture: Arc<RgbaImage>,
    opacity: f32,
}

#[pymethods]
impl Watermark {
    #[new]
    #[pyo3(signature = (image, *, opacity = 0.25))]
    fn new(py: Python<'_>, image: ImageSource, opacity: f32) -> PyResult<Self> {
        Ok(Self {
            opacity: within("opacity", opacity, 1.0)?,
            picture: Arc::new(py.detach(|| image.open())?.into_rgba8()),
        })
    }

    fn __repr__(&self) -> String {
        let (width, height) = self.picture.dimensions();
        format!(
            "<Watermark of {width}x{height} pixels, opacity={}>",
            self.opacity
        )
    }
}

/// Settings for drawing. Colors are text such as "#14183c" or tuples of red, green and blue.
///
/// Args:
///     square_style: How each square is drawn: "solid", "fluid", "dots", "rounded" or "diamonds".
///     square_pixels: Size of one square in pixels, by default 32, or fewer if the image
///         would be wider than 4096 pixels.
///     max_pixels: Largest side of the image in pixels, instead of `square_pixels`.
///     margin: Border in squares, by default 1. Without one, codes with 16 colors or
///         few pixels per square can become unreadable.
///     background: Color behind the squares, by default the lightest of the palette.
///     outline_color: Color of a line around a shaped code, by default the darkest or lightest
///         of the palette, whichever is less like the background.
///     outline_width: Width of that line in squares, at most 8. By default 1 if `outline_color` is
///         given, or else 0, which leaves it out.
///     logo: Picture on top of the code.
///     watermark: Picture that shines through the code.
///
/// Raises:
///     ValueError: A number is out of range, or both `square_pixels` and `max_pixels` are given.
#[pyclass(frozen, eq, module = "qoolr")]
#[derive(Default, PartialEq)]
pub(super) struct Style {
    square_style: SquareStyle,
    square_pixels: Option<u32>,
    max_pixels: Option<u32>,
    margin: Option<u32>,
    background: Option<[u8; 3]>,
    outline_color: Option<[u8; 3]>,
    outline_width: Option<f32>,
    logo: Option<Logo>,
    watermark: Option<Watermark>,
}

#[pymethods]
impl Style {
    #[new]
    #[pyo3(
        signature = (
            *,
            square_style = SquareStyle::Solid,
            square_pixels = None,
            max_pixels = None,
            margin = None,
            background = None,
            outline_color = None,
            outline_width = None,
            logo = None,
            watermark = None,
        ),
        text_signature = "(*, square_style='solid', square_pixels=None, max_pixels=None, \
                          margin=None, background=None, outline_color=None, \
                          outline_width=None, logo=None, watermark=None)"
    )]
    #[expect(
        clippy::too_many_arguments,
        reason = "Python passes the fields of this struct by keyword"
    )]
    fn new(
        square_style: SquareStyle,
        square_pixels: Option<u32>,
        max_pixels: Option<u32>,
        margin: Option<u32>,
        background: Option<Color>,
        outline_color: Option<Color>,
        outline_width: Option<f32>,
        logo: Option<Logo>,
        watermark: Option<Watermark>,
    ) -> PyResult<Self> {
        if square_pixels.is_some() && max_pixels.is_some() {
            return Err(PyValueError::new_err(
                "square_pixels and max_pixels exclude each other",
            ));
        }
        if square_pixels == Some(0) {
            return Err(PyValueError::new_err("square_pixels must be at least 1"));
        }
        let outline_width = outline_width
            .map(|width| within("outline_width", width, MAX_OUTLINE_SQUARES))
            .transpose()?;
        Ok(Self {
            square_style,
            square_pixels,
            max_pixels,
            margin,
            background: background.map(|color| color.0),
            outline_color: outline_color.map(|color| color.0),
            outline_width,
            logo,
            watermark,
        })
    }

    /// Lists what is not the default.
    fn __repr__(&self) -> String {
        fn number<T: ToString>(name: &str, value: Option<T>) -> Option<String> {
            value.map(|value| format!("{name}={}", value.to_string()))
        }
        let color = |name, color: Option<[u8; 3]>| {
            color.map(|[red, green, blue]| format!("{name}='#{red:02x}{green:02x}{blue:02x}'"))
        };
        let is_plain = self.square_style == SquareStyle::Solid;
        let fields = [
            (!is_plain).then(|| format!("square_style='{}'", self.square_style.name())),
            number("square_pixels", self.square_pixels),
            number("max_pixels", self.max_pixels),
            number("margin", self.margin),
            color("background", self.background),
            color("outline_color", self.outline_color),
            number("outline_width", self.outline_width),
            number("logo", self.logo.as_ref().map(Logo::__repr__)),
            number(
                "watermark",
                self.watermark.as_ref().map(Watermark::__repr__),
            ),
        ];
        let fields = fields.into_iter().flatten().collect::<Vec<_>>();
        format!("Style({})", fields.join(", "))
    }
}

impl Style {
    fn apply<'a>(&'a self, drawing: Drawing<'a>) -> Drawing<'a> {
        let mut drawing = drawing.with_square_style(self.square_style);
        if let Some(pixels) = self.square_pixels {
            drawing = drawing.with_square_pixels(pixels);
        }
        if let Some(pixels) = self.max_pixels {
            drawing = drawing.with_max_pixels(pixels);
        }
        if let Some(squares) = self.margin {
            drawing = drawing.with_margin(squares);
        }
        if let Some(color) = self.background {
            drawing = drawing.with_background(color);
        }
        if let Some(color) = self.outline_color {
            drawing = drawing.with_outline_color(color);
        }
        if let Some(width) = self.outline_width {
            drawing = drawing.with_outline_width(width);
        }
        if let Some(watermark) = &self.watermark {
            drawing = drawing.with_watermark(&watermark.picture, watermark.opacity);
        }
        if let Some(logo) = &self.logo {
            let Logo {
                picture,
                position,
                share,
            } = logo;
            let logo = crate::Logo::new(picture).with_position(*position);
            drawing = drawing.with_logo(match share {
                Some(share) => logo.with_share(*share),
                None => logo,
            });
        }
        drawing
    }
}

/// An encoded code, which can be drawn at any scale.
#[pyclass(frozen, module = "qoolr")]
pub(super) struct Code(crate::Code);

impl From<crate::Code> for Code {
    fn from(code: crate::Code) -> Self {
        Self(code)
    }
}

impl Code {
    /// Hands the drawing in the requested style to `render`, without the interpreter lock.
    fn render<T: Send>(
        &self,
        py: Python<'_>,
        style: Option<&Py<Style>>,
        render: impl Send + FnOnce(Drawing<'_>) -> PyResult<T>,
    ) -> PyResult<T> {
        py.detach(|| {
            let drawing = self.0.drawing();
            render(match style {
                Some(style) => style.get().apply(drawing),
                None => drawing,
            })
        })
    }
}

#[pymethods]
impl Code {
    /// Squares per side, without margin.
    #[getter]
    fn side(&self) -> usize {
        self.0.side()
    }

    /// Share of the code that is error correction, from 0 to 1.
    #[getter]
    fn error_correction_share(&self) -> f32 {
        self.0.error_correction_share()
    }

    /// Colors the code is drawn in.
    #[getter]
    fn palette(&self) -> Palette {
        Palette(*self.0.palette())
    }

    fn __repr__(&self) -> String {
        format!(
            "Code(side={}, error_correction_share={:.2})",
            self.side(),
            self.error_correction_share()
        )
    }

    /// Draws a Pillow image. This needs the package `pillow`.
    ///
    /// Args:
    ///     style: Settings for drawing.
    ///     transparent: Leave the background around the code transparent.
    ///
    /// Raises:
    ///     QoolrError: The image would be too large or too small, or the logo, watermark, shape or
    ///         picture would make the code unreadable.
    #[pyo3(signature = (style = None, *, transparent = false))]
    fn to_pil<'py>(
        &self,
        py: Python<'py>,
        style: Option<Py<Style>>,
        transparent: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let image = self.render(py, style.as_ref(), |drawing| {
            Ok(drawing.pixels(transparent)?)
        })?;
        let mode = if transparent { "RGBA" } else { "RGB" };
        let size = (image.width(), image.height());
        let pixels = PyBytes::new(py, image.as_bytes());
        py.import("PIL.Image")?
            .call_method1("frombuffer", (mode, size, pixels, "raw", mode, 0, 1))
    }

    /// Creates the content of a PNG file.
    ///
    /// Args:
    ///     style: Settings for drawing.
    ///     transparent: Leave the background around the code transparent.
    ///
    /// Raises:
    ///     QoolrError: As for `to_pil`.
    #[pyo3(signature = (style = None, *, transparent = false))]
    fn to_png<'py>(
        &self,
        py: Python<'py>,
        style: Option<Py<Style>>,
        transparent: bool,
    ) -> PyResult<Bound<'py, PyBytes>> {
        let file = self.render(py, style.as_ref(), |drawing| {
            Ok(drawing.to_png(transparent)?)
        })?;
        Ok(PyBytes::new(py, &file))
    }

    /// Creates a compact SVG document with one unit per square.
    ///
    /// Args:
    ///     style: Settings for drawing.
    ///     transparent: Leave the background around the code transparent.
    ///
    /// Raises:
    ///     QoolrError: As for `to_pil`.
    #[pyo3(signature = (style = None, *, transparent = false))]
    fn to_svg(
        &self,
        py: Python<'_>,
        style: Option<Py<Style>>,
        transparent: bool,
    ) -> PyResult<String> {
        self.render(py, style.as_ref(), |drawing| {
            Ok(drawing.to_svg(transparent)?)
        })
    }

    /// Creates text for terminals with 24-bit color. Only the margin of the style applies.
    ///
    /// Args:
    ///     style: Settings for drawing.
    ///
    /// Raises:
    ///     QoolrError: The margin is unreasonably wide.
    #[pyo3(signature = (style = None))]
    fn to_terminal(&self, py: Python<'_>, style: Option<Py<Style>>) -> PyResult<String> {
        self.render(py, style.as_ref(), |drawing| Ok(drawing.to_terminal()?))
    }

    /// Writes a PNG, WebP or SVG file, depending on the extension of `path`.
    ///
    /// Args:
    ///     path: File to create or replace.
    ///     style: Settings for drawing.
    ///     transparent: Leave the background around the code transparent.
    ///
    /// Raises:
    ///     ValueError: The extension is not supported.
    ///     OSError: The file cannot be written.
    ///     QoolrError: As for `to_pil`.
    #[pyo3(signature = (path, style = None, *, transparent = false))]
    fn save(
        &self,
        py: Python<'_>,
        path: PathBuf,
        style: Option<Py<Style>>,
        transparent: bool,
    ) -> PyResult<()> {
        let extension = path
            .extension()
            .map(|extension| extension.to_ascii_lowercase());
        let extension = extension
            .as_deref()
            .and_then(|extension| extension.to_str());
        self.render(py, style.as_ref(), |drawing| {
            let file = match extension {
                Some("png") => drawing.to_png(transparent)?,
                Some("webp") => drawing.to_webp(transparent)?,
                Some("svg") => drawing.to_svg(transparent)?.into_bytes(),
                _ => {
                    return Err(PyValueError::new_err(format!(
                        "cannot write {}; use .png, .webp or .svg",
                        path.display()
                    )));
                }
            };
            with_path(fs::write(&path, file), &path)
        })
    }

    /// Shows the drawing in notebooks.
    fn _repr_png_<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyBytes>> {
        self.to_png(py, None, false)
    }
}
