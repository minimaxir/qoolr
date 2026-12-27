//! Symbols, and how they are drawn.

use std::fs;
use std::path::PathBuf;

use image::RgbaImage;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::PyBytes;

use super::convert::{Color, ImageSource, with_path};
use super::encode::Palette;
use crate::{Drawing, LogoPosition, ModuleShape};

/// A picture to put on top of a symbol. The error correction fills in what it hides.
///
/// Args:
///     image: The picture. Its transparent parts hide nothing.
///     position: "center", "top-left", "top-right", "bottom-left" or "bottom-right".
///     share: Share of the modules that the logo may replace, from 0 to 1. By default it depends
///         on the redundancy.
#[pyclass(frozen, module = "qoolr")]
pub(super) struct Logo {
    picture: RgbaImage,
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
        Ok(Self {
            picture: py.detach(|| image.open())?.into_rgba8(),
            position,
            share,
        })
    }
}

/// A picture that shines through the whole symbol without hiding any module.
///
/// Args:
///     image: The picture. It is cut to the proportions of the drawing.
///     opacity: From 0 (invisible) to 1. Up to 0.25 is harmless in ordinary photos.
#[pyclass(frozen, module = "qoolr")]
pub(super) struct Backdrop {
    picture: RgbaImage,
    opacity: f32,
}

#[pymethods]
impl Backdrop {
    #[new]
    #[pyo3(signature = (image, *, opacity = 0.25))]
    fn new(py: Python<'_>, image: ImageSource, opacity: f32) -> PyResult<Self> {
        Ok(Self {
            picture: py.detach(|| image.open())?.into_rgba8(),
            opacity,
        })
    }
}

/// Settings for drawing. Colors are text such as "#14183c" or tuples of red, green and blue.
///
/// Args:
///     shape: Outline of the modules: "square", "fluid", "dots", "tiles" or "diamonds".
///     module_pixels: Size of one module in pixels, by default 32, or fewer if the image
///         would be wider than 4096 pixels.
///     max_pixels: Largest side of the image in pixels, instead of `module_pixels`.
///     margin_modules: Border in modules, by default 1. The decoder does not need one.
///     margin_color: Color behind the modules, by default the lightest of the palette.
///     outline_color: Color of the line around a masked symbol, by default the darkest.
///     outline_width: Width of that line in modules, by default 1 and at most 8.
///     logo: Picture on top of the symbol.
///     backdrop: Picture that shines through the symbol.
#[pyclass(frozen, module = "qoolr")]
#[derive(Default)]
pub(super) struct Style {
    shape: ModuleShape,
    module_pixels: Option<u32>,
    max_pixels: Option<u32>,
    margin_modules: Option<u32>,
    margin_color: Option<[u8; 3]>,
    outline_color: Option<[u8; 3]>,
    outline_width: Option<f32>,
    logo: Option<Py<Logo>>,
    backdrop: Option<Py<Backdrop>>,
}

#[pymethods]
impl Style {
    #[new]
    #[pyo3(
        signature = (
            *,
            shape = ModuleShape::Square,
            module_pixels = None,
            max_pixels = None,
            margin_modules = None,
            margin_color = None,
            outline_color = None,
            outline_width = None,
            logo = None,
            backdrop = None,
        ),
        text_signature = "(*, shape='square', module_pixels=None, max_pixels=None, \
                          margin_modules=None, margin_color=None, outline_color=None, \
                          outline_width=None, logo=None, backdrop=None)"
    )]
    #[expect(
        clippy::too_many_arguments,
        reason = "Python passes the fields of this struct by keyword"
    )]
    fn new(
        shape: ModuleShape,
        module_pixels: Option<u32>,
        max_pixels: Option<u32>,
        margin_modules: Option<u32>,
        margin_color: Option<Color>,
        outline_color: Option<Color>,
        outline_width: Option<f32>,
        logo: Option<Py<Logo>>,
        backdrop: Option<Py<Backdrop>>,
    ) -> PyResult<Self> {
        if module_pixels.is_some() && max_pixels.is_some() {
            return Err(PyValueError::new_err(
                "module_pixels and max_pixels exclude each other",
            ));
        }
        Ok(Self {
            shape,
            module_pixels,
            max_pixels,
            margin_modules,
            margin_color: margin_color.map(|color| color.0),
            outline_color: outline_color.map(|color| color.0),
            outline_width,
            logo,
            backdrop,
        })
    }
}

impl Style {
    fn apply<'a>(&'a self, drawing: Drawing<'a>) -> Drawing<'a> {
        let mut drawing = drawing.with_shape(self.shape);
        if let Some(pixels) = self.module_pixels {
            drawing = drawing.with_module_pixels(pixels);
        }
        if let Some(pixels) = self.max_pixels {
            drawing = drawing.with_max_pixels(pixels);
        }
        if let Some(modules) = self.margin_modules {
            drawing = drawing.with_margin_modules(modules);
        }
        if let Some(color) = self.margin_color {
            drawing = drawing.with_margin_color(color);
        }
        if let Some(color) = self.outline_color {
            drawing = drawing.with_outline_color(color);
        }
        if let Some(width) = self.outline_width {
            drawing = drawing.with_outline_width(width);
        }
        if let Some(backdrop) = &self.backdrop {
            let backdrop = backdrop.get();
            drawing = drawing.with_backdrop(&backdrop.picture, backdrop.opacity);
        }
        if let Some(logo) = &self.logo {
            let Logo {
                picture,
                position,
                share,
            } = logo.get();
            let logo = crate::Logo::new(picture).with_position(*position);
            drawing = drawing.with_logo(match share {
                Some(share) => logo.with_share(*share),
                None => logo,
            });
        }
        drawing
    }
}

/// An encoded symbol, which can be drawn at any scale.
#[pyclass(frozen, module = "qoolr")]
pub(super) struct Symbol(crate::Symbol);

impl From<crate::Symbol> for Symbol {
    fn from(symbol: crate::Symbol) -> Self {
        Self(symbol)
    }
}

impl Symbol {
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
impl Symbol {
    /// Modules per side, without margin.
    #[getter]
    fn side_modules(&self) -> usize {
        self.0.side_modules()
    }

    /// Share of the code that is parity, from 0 to 1.
    #[getter]
    fn parity_share(&self) -> f32 {
        self.0.parity_share()
    }

    /// Colors the symbol is drawn in.
    #[getter]
    fn palette(&self) -> Palette {
        Palette(*self.0.palette())
    }

    fn __repr__(&self) -> String {
        format!(
            "Symbol(side_modules={}, parity_share={:.2})",
            self.side_modules(),
            self.parity_share()
        )
    }

    /// Draws a Pillow image. This needs the package `pillow`.
    ///
    /// Args:
    ///     style: Settings for drawing.
    ///     transparent: Leave the background around the symbol transparent.
    ///
    /// Raises:
    ///     QoolrError: The image would be too large or too small, or the logo, backdrop, mask or
    ///         picture would make the symbol unreadable.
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
    ///     transparent: Leave the background around the symbol transparent.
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

    /// Creates a compact SVG document with one unit per module.
    ///
    /// Args:
    ///     style: Settings for drawing.
    ///
    /// Raises:
    ///     QoolrError: As for `to_pil`.
    #[pyo3(signature = (style = None))]
    fn to_svg(&self, py: Python<'_>, style: Option<Py<Style>>) -> PyResult<String> {
        self.render(py, style.as_ref(), |drawing| Ok(drawing.to_svg()?))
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
    ///     transparent: Leave the background around the symbol transparent. SVG files do not
    ///         support this.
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
        if extension == Some("svg") && transparent {
            return Err(PyValueError::new_err(
                "transparent backgrounds need a .png or .webp file",
            ));
        }
        self.render(py, style.as_ref(), |drawing| {
            let file = match extension {
                Some("png") => drawing.to_png(transparent)?,
                Some("webp") => drawing.to_webp(transparent)?,
                Some("svg") => drawing.to_svg()?.into_bytes(),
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
