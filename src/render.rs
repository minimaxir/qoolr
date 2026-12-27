//! Symbols as pixels, vector graphics or terminal text.

use std::collections::BTreeMap;
use std::f32::consts::FRAC_1_SQRT_2;
use std::fmt::{self, Write};

use crate::parallel::prelude::*;
use image::{DynamicImage, RgbImage, Rgba, RgbaImage};
use itoa::Integer;

use crate::constellation::Srgb;
use crate::decode::{DecodedSymbol, read_drawing};
use crate::encode::Symbol;
use crate::error::{QoolrError, QoolrResult};
use crate::linear::round;
use crate::mask::{MaskLayer, Outline};
use crate::overlay::{Backdrop, Logo, LogoLayer, STRINGS_GROW};
use crate::palette::blend;

/// Most pixels in one image; their bytes still fit the address space of a 32-bit system.
const MAX_PIXELS: u64 = 1 << 29;
/// Bytes of plain squares painted by one task. Smaller ones cost more to hand out than they save.
const BAND_BYTES: usize = 1 << 23;
/// The same for other shapes, whose outlines are mixed pixel by pixel.
const SHAPED_BAND_BYTES: usize = 1 << 19;
/// Module size unless configured otherwise.
const DEFAULT_MODULE_PIXELS: u32 = 32;
/// Longest side of images with the default module size, which every common format and viewer
/// supports.
const DEFAULT_MAX_PIXELS: usize = 4096;
/// Margin unless configured otherwise.
pub(crate) const DEFAULT_MARGIN_MODULES: u32 = 1;
/// Width of the line around a shaped symbol unless configured otherwise.
const DEFAULT_OUTLINE_MODULES: f32 = 1.0;
/// Widest line around a shaped symbol.
const MAX_OUTLINE_MODULES: f32 = 8.0;

/// Module size and blur in pixels of the copy that shows whether pictures leave enough.
const PROOF_MODULE_PIXELS: u32 = 3;
const PROOF_BLUR: f32 = 1.0;

/// What is drawn on top of the modules.
#[derive(Default)]
struct Layers<'a> {
    logo: Option<LogoLayer<'a>>,
    mask: Option<MaskLayer<'a>>,
}

/// Outline of the modules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "cli", derive(clap::ValueEnum))]
pub enum ModuleShape {
    /// Plain squares, the most robust choice.
    #[default]
    Square,
    /// Neighbors of the same color flow into each other in smooth curves.
    Fluid,
    /// Separate dots on the margin color.
    Dots,
    /// Separate squares with soft corners on the margin color, like a mosaic.
    Tiles,
    /// Separate diamonds on the margin color.
    Diamonds,
}

/// Distance between a side of a module and its tile, in modules.
const TILE_INSET: f32 = 0.04;
/// Corner radius of a tile, in modules.
const TILE_RADIUS: f32 = 0.25;

impl ModuleShape {
    /// True if modules do not touch their neighbors.
    pub(crate) fn is_separate(self) -> bool {
        match self {
            Self::Square | Self::Fluid => false,
            Self::Dots | Self::Tiles | Self::Diamonds => true,
        }
    }

    /// Distance in modules from the outline of the shape to the point `x` and `y` modules
    /// away from its center, negative inside.
    fn distance(self, x: f32, y: f32) -> f32 {
        match self {
            Self::Square => x.max(y) - 0.5,
            Self::Fluid | Self::Dots => x.hypot(y) - 0.5,
            Self::Tiles => {
                let [x, y] = [x, y].map(|value| (value + TILE_INSET + TILE_RADIUS - 0.5).max(0.0));
                x.hypot(y) - TILE_RADIUS
            }
            Self::Diamonds => (x + y - 0.5) * FRAC_1_SQRT_2,
        }
    }

    /// Attributes, starting point and outline of separate modules in an SVG path, and the
    /// attributes and starting point of rows of modules otherwise.
    fn svg_style(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Square | Self::Fluid => ("shape-rendering=\"crispEdges\" stroke", "M0 .5", ""),
            // A round cap turns a stroke without length into a dot.
            Self::Dots => ("stroke-linecap=\"round\" stroke", "M.5 .5", "h0"),
            // A thick outline with round joins rounds the corners.
            Self::Tiles => (
                "stroke-width=\".5\" stroke-linejoin=\"round\" fill=\"currentColor\" \
                 stroke=\"currentColor\" color",
                "M.29 .29",
                "h.42v.42h-.42z",
            ),
            Self::Diamonds => ("fill", "M.5 0", "l.5.5-.5.5-.5-.5z"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scale {
    /// [`DEFAULT_MODULE_PIXELS`], or fewer in images longer than [`DEFAULT_MAX_PIXELS`].
    Default,
    Module(u32),
    Image(u32),
}

/// A symbol about to be drawn, made by [`Symbol::drawing`](crate::Symbol::drawing).
///
/// # Examples
///
/// ```
/// use qoolr::{ModuleShape, QoolrConfig, encode_bytes};
///
/// let symbol = encode_bytes("hello", &QoolrConfig::new())?;
/// let drawing = symbol.drawing().with_shape(ModuleShape::Fluid);
/// let image = drawing.with_max_pixels(1000).to_image()?;
/// assert!((900..=1000).contains(&image.width()));
/// assert!(drawing.to_svg()?.starts_with("<svg"));
/// # Ok::<(), qoolr::QoolrError>(())
/// ```
#[derive(Clone, Copy)]
#[must_use]
pub struct Drawing<'a> {
    symbol: &'a Symbol,
    scale: Scale,
    margin_modules: u32,
    margin_color: Srgb,
    pub(crate) shape: ModuleShape,
    logo: Option<Logo<'a>>,
    backdrop: Option<Backdrop<'a>>,
    outline: Outline,
}

impl fmt::Debug for Drawing<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Drawing")
            .field("modules", &self.symbol.side_modules())
            .field("scale", &self.scale)
            .field("margin_modules", &self.margin_modules)
            .field("margin_color", &self.margin_color)
            .field("shape", &self.shape)
            .field("logo", &self.logo)
            .field("outline", &self.outline)
            .field("backdrop", &self.backdrop.map(|backdrop| backdrop.opacity))
            .finish()
    }
}

impl<'a> Drawing<'a> {
    pub(crate) fn new(symbol: &'a Symbol) -> Self {
        Self {
            symbol,
            scale: Scale::Default,
            margin_modules: DEFAULT_MARGIN_MODULES,
            margin_color: symbol.light(),
            shape: ModuleShape::default(),
            logo: None,
            backdrop: None,
            outline: Outline {
                color: symbol.dark(),
                width: DEFAULT_OUTLINE_MODULES,
            },
        }
    }

    /// Sets the size of one module in pixels (at least 1). The default is 32, or fewer if the
    /// sides of the image would be longer than 4096 pixels.
    pub fn with_module_pixels(mut self, pixels: u32) -> Self {
        self.scale = Scale::Module(pixels.max(1));
        self
    }

    /// Uses the largest whole number of pixels per module that keeps the sides of the
    /// image, margin included, within `pixels`.
    pub fn with_max_pixels(mut self, pixels: u32) -> Self {
        self.scale = Scale::Image(pixels);
        self
    }

    /// Sets the border in modules (by default 1). The decoder does not need one.
    pub fn with_margin_modules(mut self, modules: u32) -> Self {
        self.margin_modules = modules;
        self
    }

    /// Sets the color of the margin and of everything behind the modules. The default is
    /// the lightest color of the palette.
    pub fn with_margin_color(mut self, color: [u8; 3]) -> Self {
        self.margin_color = color;
        self
    }

    /// Sets the outline of the modules.
    pub fn with_shape(mut self, shape: ModuleShape) -> Self {
        self.shape = shape;
        self
    }

    /// Sets the color of the line around a symbol that has a [`Mask`](crate::Mask). By default
    /// it is the darkest color of the palette.
    pub fn with_outline_color(mut self, color: [u8; 3]) -> Self {
        self.outline.color = color;
        self
    }

    /// Sets the width of the line around a symbol that has a [`Mask`](crate::Mask), by default
    /// one module and at most 8. The margin must have room for it.
    pub fn with_outline_width(mut self, modules: f32) -> Self {
        self.outline.width = if modules.is_finite() {
            modules.clamp(0.0, MAX_OUTLINE_MODULES)
        } else {
            0.0
        };
        self
    }

    /// Puts a logo on top. The error correction fills in what it hides.
    pub fn with_logo(mut self, logo: Logo<'a>) -> Self {
        self.logo = Some(logo);
        self
    }

    /// Lets `picture` shine through the whole drawing without hiding any module, so that it
    /// becomes visible from a distance. It is cut to the proportions of the drawing.
    ///
    /// With [`Palette::rgb8`](crate::Palette::rgb8), an `opacity` up to 0.25 does not reduce
    /// what ordinary photos can hold. In poor photos and with gradients it costs up to a
    /// quarter of the capacity, and 0.15 less than a tenth.
    pub fn with_backdrop(mut self, picture: &'a RgbaImage, opacity: f32) -> Self {
        self.backdrop = Some(Backdrop {
            picture,
            opacity: if opacity.is_nan() {
                0.0
            } else {
                opacity.clamp(0.0, 1.0)
            },
        });
        self
    }

    /// Draws the image.
    ///
    /// # Errors
    ///
    /// Returns [`QoolrError::ImageTooLarge`] beyond half a gigapixel, also of the enlarged copy
    /// on which the readability is tested,
    /// [`QoolrError::ImageTooSmall`] if the pixel limit leaves less than one pixel per
    /// module, [`QoolrError::LogoTooSmall`] if the logo has no room, and
    /// [`QoolrError::LogoTooLarge`] or [`QoolrError::UnreadableDrawing`] if the message would
    /// not survive the logo, backdrop, mask or picture. A mask is also tested at the size of the
    /// image.
    pub fn to_image(&self) -> QoolrResult<RgbImage> {
        let layers = self.checked_layers()?;
        let (image, _) = self.paint(&layers)?;
        Ok(self.checked_image(&layers, image.into())?.into_rgb8())
    }

    /// Draws the image with a transparent background around the symbol.
    ///
    /// # Returns
    ///
    /// The image, whose color values are not multiplied by the opacity.
    ///
    /// # Errors
    ///
    /// Fails under the same conditions as [`to_image`](Self::to_image).
    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    pub fn to_transparent_image(&self) -> QoolrResult<RgbaImage> {
        let layers = self.checked_layers()?;
        let (image, opacity) = self.paint(&layers)?;
        let pixels = self.module_pixels()?;
        let margin = pixels * self.margin_modules;
        let inside = margin..image.width() - margin;
        let image = RgbaImage::from_fn(image.width(), image.height(), |x, y| {
            let opacity = match &opacity {
                Some(opacity) => opacity[y as usize * image.width() as usize + x as usize],
                None => f32::from(inside.contains(&x) && inside.contains(&y)),
            };
            // Pixels at the outline were mixed with the margin color.
            let share = opacity.max(f32::MIN_POSITIVE).recip();
            let [r, g, b] = blend(self.margin_color, image.get_pixel(x, y).0, share);
            Rgba([r, g, b, round(255.0 * opacity) as u8])
        });
        Ok(self.checked_image(&layers, image.into())?.into_rgba8())
    }

    /// Returns `image` if it is readable or has no mask. Few anchors remain in thin shapes, and
    /// whether they are found depends on the scale.
    fn checked_image(&self, layers: &Layers, image: DynamicImage) -> QoolrResult<DynamicImage> {
        if layers.mask.is_some() {
            self.check_readable(&image)?;
        }
        Ok(image)
    }

    /// Draws all layers. Also returns the opacity of every pixel if there is a mask.
    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    fn paint(&self, layers: &Layers) -> QoolrResult<(RgbImage, Option<Vec<f32>>)> {
        let pixels = self.module_pixels()?;
        let side = self.image_side(pixels)?;
        let stride = side as usize * 3;
        let size = pixels as usize;
        let corners = CornerMask::new(size, self.shape);
        let paint_line = |row: usize, line: &mut [u8]| {
            for (column, cell) in line.chunks_exact_mut(3 * size).enumerate() {
                cell.as_chunks_mut()
                    .0
                    .fill(self.color_at(layers, row, column));
            }
        };
        let cut_corners = |row: usize, band: &mut [u8]| {
            if self.shape != ModuleShape::Square {
                for column in 0..stride / (3 * size) {
                    for cut in self.cuts(layers, row, column) {
                        corners.paint(band, stride, column, cut);
                    }
                }
            }
        };
        let band_bytes = match self.shape {
            ModuleShape::Square => BAND_BYTES,
            ModuleShape::Fluid | ModuleShape::Dots | ModuleShape::Tiles | ModuleShape::Diamonds => {
                SHAPED_BAND_BYTES
            }
        };
        let bytes = stride * side as usize;
        // Less than two bands would not be shared anyway.
        let painted = if bytes < 2 * band_bytes {
            let mut pixels = Vec::with_capacity(bytes);
            let mut line = vec![0; stride];
            for row in 0..side as usize / size {
                paint_line(row, &mut line);
                let start = pixels.len();
                (0..size).for_each(|_| pixels.extend_from_slice(&line));
                cut_corners(row, &mut pixels[start..]);
            }
            pixels
        } else {
            let mut pixels = vec![0; bytes];
            pixels
                .par_chunks_exact_mut(stride * size)
                .with_min_len(band_bytes.div_ceil(stride * size))
                .enumerate()
                .for_each(|(row, band)| {
                    let (first, others) = band.split_at_mut(stride);
                    paint_line(row, first);
                    for line in others.chunks_exact_mut(stride) {
                        line.copy_from_slice(first);
                    }
                    cut_corners(row, band);
                });
            pixels
        };
        let mut image =
            RgbImage::from_raw(side, side, painted).expect("the bands cover every pixel");
        if let Some(backdrop) = self.backdrop {
            backdrop.paint(&mut image);
        }
        let opacity = layers.mask.as_ref().map(|mask| {
            let margin = self.margin_modules as usize;
            mask.paint(&mut image, (size, margin), self.margin_color, self.outline)
        });
        if let Some(logo) = &layers.logo {
            logo.paint(&mut image, pixels, self.margin_modules);
        }
        Ok((image, opacity))
    }

    /// Draws a compact vector graphic with one unit per module.
    ///
    /// # Returns
    ///
    /// The SVG document.
    ///
    /// # Errors
    ///
    /// Fails under the same conditions as [`to_image`](Self::to_image).
    pub fn to_svg(&self) -> QoolrResult<String> {
        let layers = &self.checked_layers()?;
        let pixels = self.module_pixels()?;
        let size = self.image_side(pixels)?;
        let side = size / pixels;
        let modules = side as usize;
        let is_separate = self.shape.is_separate();
        let mut paths = Paths::default();
        for row in 0..modules {
            let colors = (0..modules)
                .map(|column| self.color_at(layers, row, column))
                .collect::<Vec<_>>();
            let mut start = 0;
            for run in colors.chunk_by(|a, b| a == b && !is_separate) {
                if run[0] != self.margin_color {
                    let length = if is_separate { 0 } else { run.len() };
                    paths.add_run(run[0], (start, row), length, self.shape.svg_style().2);
                }
                start += run.len();
            }
            if !is_separate {
                for column in 0..modules {
                    for (corner, color) in self.cuts(layers, row, column) {
                        paths.add_corner(color, (column, row), corner);
                    }
                }
            }
        }
        let mut svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{size}\" height=\"{size}\" \
             viewBox=\"0 0 {side} {side}\"><path fill=\"{}\" d=\"M0 0h{side}v{side}H0z\"/>",
            Hex(self.margin_color)
        );
        if let Some(mask) = &layers.mask {
            let path = mask.path(self.margin_modules as usize);
            // Several drawings may share one web page.
            let id = crc32fast::hash(path.as_bytes());
            write!(
                svg,
                "<clipPath id=\"qoolr{id:08x}\"><path d=\"{path}\"/></clipPath>\
                 <path fill=\"{}\" stroke=\"{}\" stroke-width=\"{}\" stroke-linejoin=\"round\" \
                 d=\"{path}\"/><g clip-path=\"url(#qoolr{id:08x})\"><path fill=\"{}\" \
                 d=\"M0 0h{side}v{side}H0z\"/>",
                Hex(self.margin_color),
                Hex(self.outline.color),
                2.0 * self.outline.width,
                Hex(self.margin_color)
            )
            .expect(STRINGS_GROW);
        }
        paths.write_to(&mut svg, self.shape);
        if let Some(backdrop) = self.backdrop {
            backdrop.write_svg(&mut svg, side);
        }
        if layers.mask.is_some() {
            svg.push_str("</g>");
        }
        if let Some(logo) = &layers.logo {
            logo.write_svg(&mut svg, self.margin_modules);
        }
        svg.push_str("</svg>");
        Ok(svg)
    }

    /// Draws two rows of modules per line of text, for terminals with 24-bit color.
    ///
    /// Every module is one character wide. Only the margin settings apply.
    ///
    /// # Errors
    ///
    /// Returns [`QoolrError::ImageTooLarge`] if the margin is unreasonably wide.
    pub fn to_terminal(&self) -> QoolrResult<String> {
        let side = self.image_side(1)? as usize;
        let layers = Layers {
            logo: None,
            mask: self.mask_layer(),
        };
        let mut text = String::new();
        for row in (0..side).step_by(2) {
            let mut last = None;
            for column in 0..side {
                let pair = [row, row + 1].map(|row| self.color_at(&layers, row, column));
                if last.replace(pair) != Some(pair) {
                    let [[r, g, b], [r2, g2, b2]] = pair;
                    write!(text, "\x1b[38;2;{r};{g};{b};48;2;{r2};{g2};{b2}m").expect(STRINGS_GROW);
                }
                text.push('\u{2580}');
            }
            text.push_str("\x1b[0m\n");
        }
        Ok(text)
    }

    /// Prepares the mask. Separate modules are never cut.
    fn mask_layer(&self) -> Option<MaskLayer<'a>> {
        let side = self.symbol.side_modules();
        let mask = self.symbol.mask()?;
        Some(MaskLayer::new(mask, side, self.shape.is_separate()))
    }

    /// Places everything on top of the modules and makes sure that a slightly blurred copy can
    /// still be read.
    fn checked_layers(&self) -> QoolrResult<Layers<'a>> {
        let parity = self.symbol.parity_modules();
        let logo = self
            .logo
            .map(|logo| logo.place(self.symbol.side_modules(), parity))
            .transpose()?;
        let layers = Layers {
            logo,
            mask: self.mask_layer(),
        };
        let is_plain = layers.logo.is_none()
            && layers.mask.is_none()
            && self.backdrop.is_none()
            && !self.symbol.is_tinted();
        if is_plain {
            return Ok(layers);
        }
        let proof = self
            .with_module_pixels(PROOF_MODULE_PIXELS)
            .with_margin_modules(self.margin_modules.min(1));
        let (image, _) = proof.paint(&layers)?;
        proof.check_readable(&DynamicImage::from(image).blur(PROOF_BLUR))?;
        Ok(layers)
    }

    /// Fails if `image`, which shows this drawing, does not reveal the message.
    fn check_readable(&self, image: &DynamicImage) -> QoolrResult<()> {
        self.read_back(image)
            .map(drop)
            .map_err(|_| QoolrError::UnreadableDrawing)
    }

    /// Reads the message back from `image`, which this drawing made, like from a photo.
    ///
    /// This is as strict as [`decode_image`](crate::decode_image) but takes much less time for
    /// large images and for those that cannot be read, because it only looks for what a drawing
    /// can show.
    ///
    /// # Arguments
    ///
    /// * `image` - The result of [`to_image`](Self::to_image) or
    ///   [`to_transparent_image`](Self::to_transparent_image).
    ///
    /// # Returns
    ///
    /// The message.
    ///
    /// # Errors
    ///
    /// Fails like [`decode_image`](crate::decode_image), and with
    /// [`QoolrError::ImageTooSmall`] if the pixel limit leaves less than one pixel per module.
    pub fn read_back(&self, image: &DynamicImage) -> QoolrResult<Vec<u8>> {
        let pixels = self.module_pixels()?;
        read_drawing(image, pixels, self.margin_modules, self.symbol.size())
            .map(DecodedSymbol::into_message)
    }

    /// Modules per side, margin included.
    fn modules(&self) -> usize {
        let margin = (self.margin_modules as usize).saturating_mul(2);
        self.symbol.side_modules().saturating_add(margin)
    }

    /// Pixels per side of a module.
    pub(crate) fn module_pixels(&self) -> QoolrResult<u32> {
        let needed = self.modules();
        let limit = match self.scale {
            Scale::Default => {
                let most = (DEFAULT_MAX_PIXELS / needed) as u32;
                return Ok(most.clamp(1, DEFAULT_MODULE_PIXELS));
            }
            Scale::Module(pixels) => return Ok(pixels),
            Scale::Image(limit) => limit,
        };
        match limit as usize / needed {
            0 => Err(QoolrError::ImageTooSmall { limit, needed }),
            pixels => Ok(pixels as u32),
        }
    }

    /// Pixels per side of the image.
    fn image_side(&self, module_pixels: u32) -> QoolrResult<u32> {
        let side = (self.modules() as u64).saturating_mul(u64::from(module_pixels));
        u32::try_from(side)
            .ok()
            .filter(|_| side * side <= MAX_PIXELS)
            .ok_or(QoolrError::ImageTooLarge {
                width: side,
                height: side,
            })
    }

    /// Color at a position that counts the margin.
    fn color_at(&self, layers: &Layers, row: usize, column: usize) -> Srgb {
        let margin = self.margin_modules as usize;
        let position = (row.checked_sub(margin), column.checked_sub(margin));
        let (Some(row), Some(column)) = position else {
            return self.margin_color;
        };
        let is_cleared = layers
            .logo
            .as_ref()
            .is_some_and(|logo| logo.clears(row, column));
        let is_cut = layers
            .mask
            .as_ref()
            .is_some_and(|mask| !mask.shows(row, column));
        if is_cleared || is_cut {
            return self.margin_color;
        }
        self.symbol
            .module_color(row, column)
            .unwrap_or(self.margin_color)
    }

    /// Corners of a module that show another color, and that color.
    fn cuts(
        &self,
        layers: &Layers,
        row: usize,
        column: usize,
    ) -> impl Iterator<Item = (Corner, Srgb)> {
        let own = self.color_at(layers, row, column);
        CORNERS.into_iter().filter_map(move |corner| {
            let next = |index: usize, is_far: bool| {
                if is_far {
                    Some(index + 1)
                } else {
                    index.checked_sub(1)
                }
            };
            let color_at = |row: Option<usize>, column: Option<usize>| {
                let place = row.zip(column);
                place.map_or(self.margin_color, |(row, column)| {
                    self.color_at(layers, row, column)
                })
            };
            let (next_row, next_column) =
                (next(row, corner.is_bottom), next(column, corner.is_right));
            let color = match self.shape {
                ModuleShape::Square => own,
                ModuleShape::Dots | ModuleShape::Tiles | ModuleShape::Diamonds => self.margin_color,
                ModuleShape::Fluid => {
                    let beside = color_at(Some(row), next_column);
                    let above = color_at(next_row, Some(column));
                    let diagonal = color_at(next_row, next_column);
                    if beside == above && diagonal != own {
                        beside
                    } else {
                        own
                    }
                }
            };
            (color != own).then_some((corner, color))
        })
    }
}

#[derive(Debug, Clone, Copy)]
struct Corner {
    is_bottom: bool,
    is_right: bool,
}

const CORNERS: [Corner; 4] = {
    const fn corner(is_bottom: bool, is_right: bool) -> Corner {
        Corner {
            is_bottom,
            is_right,
        }
    }
    [
        corner(false, false),
        corner(false, true),
        corner(true, false),
        corner(true, true),
    ]
};

/// Share of each pixel in the top-left quarter of a module that lies outside of its shape.
struct CornerMask {
    size: usize,
    half: usize,
    outside: Vec<f32>,
}

impl CornerMask {
    fn new(size: usize, shape: ModuleShape) -> Self {
        let half = size.div_ceil(2);
        let scale = size as f32;
        let outside = (0..half * half)
            .map(|index| {
                let [x, y] = [index % half, index / half].map(|p| 0.5 - (p as f32 + 0.5) / scale);
                (shape.distance(x, y) * scale + 0.5).clamp(0.0, 1.0)
            })
            .collect();
        Self {
            size,
            half,
            outside,
        }
    }

    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    fn paint(
        &self,
        band: &mut [u8],
        stride: usize,
        column: usize,
        (corner, color): (Corner, Srgb),
    ) {
        let place = |offset: usize, is_far: bool| {
            if is_far {
                self.size - 1 - offset
            } else {
                offset
            }
        };
        let (pixels, _) = band.as_chunks_mut();
        for (offset, shares) in self.outside.chunks_exact(self.half).enumerate() {
            let start = place(offset, corner.is_bottom) * (stride / 3) + column * self.size;
            let line = &mut pixels[start..][..self.size];
            // Less and less is outside on the way to the middle.
            let shares = shares.iter().take_while(|share| **share > 0.0);
            for (offset, &share) in shares.enumerate() {
                let pixel = &mut line[place(offset, corner.is_right)];
                *pixel = blend(*pixel, color, share);
            }
        }
    }
}

/// CSS notation of a color.
struct Hex(Srgb);

impl fmt::Display for Hex {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [r, g, b] = self.0;
        write!(formatter, "#{r:02x}{g:02x}{b:02x}")
    }
}

/// SVG path data by color, in order of first use.
#[derive(Default)]
struct Paths {
    paths: Vec<ColorPath>,
    /// Index in `paths` by color.
    indices: BTreeMap<Srgb, usize>,
}

struct ColorPath {
    color: Srgb,
    /// Horizontal strokes, one unit thick, in relative coordinates.
    runs: String,
    end: (usize, usize),
    corners: String,
}

/// Adds an SVG path command with two coordinates. Large symbols have many of them, and `write!`
/// takes longer.
fn push_numbers(path: &mut String, command: char, (x, y): (impl Integer, impl Integer)) {
    let mut digits = itoa::Buffer::new();
    path.push(command);
    path.push_str(digits.format(x));
    path.push(' ');
    path.push_str(digits.format(y));
}

impl Paths {
    fn entry(&mut self, color: Srgb) -> &mut ColorPath {
        let index = *self.indices.entry(color).or_insert_with(|| {
            self.paths.push(ColorPath {
                color,
                runs: String::new(),
                end: (0, 0),
                corners: String::new(),
            });
            self.paths.len() - 1
        });
        &mut self.paths[index]
    }

    /// Adds a stroke of `length` units, or a separate module if it is zero. Runs must come row
    /// by row.
    fn add_run(&mut self, color: Srgb, (x, y): (usize, usize), length: usize, outline: &str) {
        let path = self.entry(color);
        let (dx, dy) = (x as i64 - path.end.0 as i64, y - path.end.1);
        push_numbers(&mut path.runs, 'm', (dx, dy));
        if length > 0 {
            path.runs.push('h');
            path.runs.push_str(itoa::Buffer::new().format(length));
        } else {
            path.runs.push_str(outline);
        }
        path.end = (x + length, y);
    }

    /// Fills the part of a module's corner that lies outside the inscribed circle.
    fn add_corner(&mut self, color: Srgb, (x, y): (usize, usize), corner: Corner) {
        let shape = match (corner.is_bottom, corner.is_right) {
            (false, false) => "h.5a.5 .5 0 0 0 -.5 .5z",
            (false, true) => "h-.5a.5 .5 0 0 1 .5 .5z",
            (true, false) => "h.5a.5 .5 0 0 1 -.5 -.5z",
            (true, true) => "h-.5a.5 .5 0 0 0 .5 -.5z",
        };
        let place = (
            x + usize::from(corner.is_right),
            y + usize::from(corner.is_bottom),
        );
        let corners = &mut self.entry(color).corners;
        push_numbers(corners, 'M', place);
        corners.push_str(shape);
    }

    fn write_to(&self, svg: &mut String, shape: ModuleShape) {
        let (attributes, start, _) = shape.svg_style();
        for path in &self.paths {
            let color = Hex(path.color);
            if !path.runs.is_empty() {
                write!(
                    svg,
                    "<path {attributes}=\"{color}\" d=\"{start}{}\"/>",
                    path.runs
                )
                .expect(STRINGS_GROW);
            }
            if !path.corners.is_empty() {
                write!(svg, "<path fill=\"{color}\" d=\"{}\"/>", path.corners).expect(STRINGS_GROW);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{QoolrConfig, encode_bytes};

    const SHAPES: [ModuleShape; 5] = [
        ModuleShape::Square,
        ModuleShape::Fluid,
        ModuleShape::Dots,
        ModuleShape::Tiles,
        ModuleShape::Diamonds,
    ];

    fn symbol() -> Symbol {
        encode_bytes("drawing", &QoolrConfig::new().with_side_modules(58))
            .expect("the message fits")
    }

    #[test]
    fn corners_have_less_outside_on_the_way_to_the_middle() {
        for (shape, size) in SHAPES
            .into_iter()
            .flat_map(|shape| (1..30).map(move |n| (shape, n)))
        {
            let mask = CornerMask::new(size, shape);
            for line in mask.outside.chunks_exact(mask.half) {
                assert!(line.is_sorted_by(|a, b| a >= b), "{shape:?}, {size} pixels");
            }
        }
    }

    /// Colors of all modules, read back from the strokes of an SVG.
    fn trace(svg: &str, side: usize) -> Vec<Option<String>> {
        let mut modules = vec![None; side * side];
        for path in svg.split("stroke=\"").skip(1) {
            let (color, rest) = path.split_once('"').expect("a color ends");
            let (_, runs) = rest
                .split_once("M0 .5m")
                .expect("strokes start in the corner");
            let (runs, _) = runs.split_once('"').expect("path data ends");
            let (mut x, mut y) = (0_i64, 0);
            for run in runs.split('m') {
                let mut numbers = run
                    .split([' ', 'h'])
                    .map(|number| number.parse::<i64>().expect("path data holds integers"));
                let mut next = || numbers.next().expect("a run has three numbers");
                x += next();
                y += next();
                for _ in 0..next() {
                    modules[y as usize * side + x as usize] = Some(color.to_owned());
                    x += 1;
                }
            }
        }
        modules
    }

    #[test]
    fn vector_graphics_match_the_modules() {
        let symbol = symbol();
        let side = symbol.side_modules();
        let svg = symbol
            .drawing()
            .with_margin_modules(0)
            .to_svg()
            .expect("drawable");
        let modules = trace(&svg, side);
        for (index, color) in modules.iter().enumerate() {
            let expected = symbol
                .module_color(index / side, index % side)
                .expect("inside the symbol");
            let is_background = expected == symbol.light();
            assert_eq!(color.is_none(), is_background);
            assert!(is_background || *color == Some(Hex(expected).to_string()));
        }
    }

    #[test]
    fn terminal_text_has_two_rows_per_line() {
        let symbol = symbol();
        let side = symbol.side_modules();
        for (margin, lines) in [(0, side / 2), (1, side / 2 + 1)] {
            let drawing = symbol.drawing().with_margin_modules(margin);
            let text = drawing.to_terminal().expect("drawable");
            assert_eq!(text.lines().count(), lines);
            let is_full = |line: &str| {
                line.matches('\u{2580}').count() == side + 2 * margin as usize
                    && line.ends_with("\x1b[0m")
            };
            assert!(text.lines().all(is_full));
        }
    }

    #[test]
    fn impossible_sizes_are_errors() {
        let symbol = symbol();
        let drawing = symbol.drawing();
        for huge in [
            drawing.with_module_pixels(u32::MAX),
            drawing.with_margin_modules(u32::MAX),
            drawing.with_module_pixels(20_000),
        ] {
            let error = huge.to_image().expect_err("too large");
            assert!(matches!(error, QoolrError::ImageTooLarge { .. }));
            assert_eq!(huge.to_svg(), Err(error));
        }
        assert!(drawing.with_margin_modules(u32::MAX).to_terminal().is_err());
        assert_eq!(
            drawing.with_max_pixels(59).to_image(),
            Err(QoolrError::ImageTooSmall {
                limit: 59,
                needed: 60
            })
        );
    }

    #[test]
    fn pixel_limits_are_used_up() {
        let symbol = symbol();
        for (limit, width) in [(60, 60), (119, 60), (120, 120), (1000, 960)] {
            let image = symbol.drawing().with_max_pixels(limit).to_image();
            assert_eq!(image.map(|image| image.width()), Ok(width));
        }
    }

    #[test]
    fn modules_have_32_pixels_unless_the_image_gets_too_large() {
        for (side, pixels) in [(22, 32), (112, 32), (148, 27), (580, 7)] {
            let config = QoolrConfig::new().with_side_modules(side);
            let symbol = encode_bytes("size", &config).expect("fits");
            assert_eq!(symbol.drawing().module_pixels(), Ok(pixels), "{side}");
            let exact = symbol.drawing().with_module_pixels(40);
            assert_eq!(exact.module_pixels(), Ok(40), "{side}");
        }
    }

    #[test]
    fn large_drawings_are_painted_like_small_ones() {
        let symbol = symbol();
        for shape in SHAPES {
            let [small, large] = [1, 170].map(|margin| {
                let drawing = symbol.drawing().with_shape(shape).with_module_pixels(6);
                let drawing = drawing.with_margin_modules(margin);
                drawing.to_image().expect("drawable")
            });
            assert!(large.as_raw().len() >= 2 * BAND_BYTES);
            let start = 169 * 6;
            assert!(
                small
                    .enumerate_pixels()
                    .all(|(x, y, pixel)| large.get_pixel(start + x, start + y) == pixel)
            );
        }
    }

    #[test]
    fn curves_leave_the_middle_of_modules_alone() {
        let symbol = symbol();
        for shape in SHAPES {
            let image = symbol
                .drawing()
                .with_shape(shape)
                .with_module_pixels(9)
                .with_margin_modules(0)
                .to_image()
                .expect("drawable");
            for row in 0..symbol.side_modules() {
                for column in 0..symbol.side_modules() {
                    let center = image.get_pixel(column as u32 * 9 + 4, row as u32 * 9 + 4);
                    assert_eq!(Some(center.0), symbol.module_color(row, column));
                }
            }
        }
    }
}
