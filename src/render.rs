//! Codes as pixels, vector graphics or terminal text.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::f32::consts::FRAC_1_SQRT_2;
use std::fmt::{self, Write};

use crate::parallel::prelude::*;
use image::{DynamicImage, RgbImage, Rgba, RgbaImage};
use itoa::Integer;

use crate::constellation::Srgb;
use crate::constellation::luma;
use crate::decode::{DecodedCode, decode_image, read_drawing};
use crate::encode::Code;
use crate::error::{QoolrError, QoolrResult};
use crate::linear::round;
use crate::overlay::{Logo, LogoLayer, STRINGS_GROW, Watermark};
use crate::palette::blend;
use crate::shape::{Outline, ShapeLayer};

/// Most pixels in one image; their bytes still fit the address space of a 32-bit system.
const MAX_PIXELS: u64 = 1 << 29;
/// Bytes of plain squares painted by one task. Smaller ones cost more to hand out than they save.
const BAND_BYTES: usize = 1 << 23;
/// The same for other shapes, whose outlines are mixed pixel by pixel.
const SHAPED_BAND_BYTES: usize = 1 << 19;
/// Square size unless configured otherwise.
const DEFAULT_SQUARE_PIXELS: u32 = 32;
/// Longest side of images with the default square size, which every common format and viewer
/// supports.
const DEFAULT_MAX_PIXELS: usize = 4096;
/// Margin unless configured otherwise.
pub(crate) const DEFAULT_MARGIN_SQUARES: u32 = 1;
/// Width of the line around a shaped code if only its color is configured.
const DEFAULT_OUTLINE_SQUARES: f32 = 1.0;
/// Widest line around a shaped code.
pub(crate) const MAX_OUTLINE_SQUARES: f32 = 8.0;

/// Square size and blur in pixels of the copy that shows whether pictures leave enough.
const PROOF_SQUARE_PIXELS: u32 = 3;
const PROOF_BLUR: f32 = 1.0;

/// What is drawn on top of the squares.
#[derive(Default)]
struct Layers<'a> {
    logo: Option<LogoLayer<'a>>,
    shape: Option<ShapeLayer<'a>>,
}

/// How each square is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "cli", derive(clap::ValueEnum))]
pub enum SquareStyle {
    /// Plain squares, the most robust choice.
    #[default]
    Solid,
    /// Neighbors of the same color flow into each other in smooth curves.
    Fluid,
    /// Separate dots on the background.
    Dots,
    /// Separate squares with rounded corners on the background, like a mosaic.
    Rounded,
    /// Separate diamonds on the background.
    ///
    /// Those of the anchors, by which readers find the code, are joined into blocks. Otherwise the
    /// points where other diamonds touch would look more like anchors than the anchors do.
    Diamonds,
}

/// Distance between a rounded square and the edge of its place, in squares.
const ROUNDED_INSET: f32 = 0.04;
/// Corner radius of a rounded square, in squares.
const ROUNDED_RADIUS: f32 = 0.25;

impl SquareStyle {
    /// True if squares do not touch their neighbors.
    pub(crate) fn is_separate(self) -> bool {
        match self {
            Self::Solid | Self::Fluid => false,
            Self::Dots | Self::Rounded | Self::Diamonds => true,
        }
    }

    /// Distance in squares from the edge of what is drawn to the point `x` and `y` squares
    /// away from its center, negative inside.
    fn distance(self, x: f32, y: f32) -> f32 {
        match self {
            Self::Solid => x.max(y) - 0.5,
            Self::Fluid | Self::Dots => x.hypot(y) - 0.5,
            Self::Rounded => {
                let [x, y] =
                    [x, y].map(|value| (value + ROUNDED_INSET + ROUNDED_RADIUS - 0.5).max(0.0));
                x.hypot(y) - ROUNDED_RADIUS
            }
            Self::Diamonds => (x + y - 0.5) * FRAC_1_SQRT_2,
        }
    }

    /// Attributes, starting point and outline of separate squares in an SVG path, and the
    /// attributes and starting point of rows of squares otherwise.
    fn svg_style(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Solid | Self::Fluid => ("shape-rendering=\"crispEdges\" stroke", "M0 .5", ""),
            // A round cap turns a stroke without length into a dot.
            Self::Dots => ("stroke-linecap=\"round\" stroke", "M.5 .5", "h0"),
            // A thick outline with round joins rounds the corners.
            Self::Rounded => (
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
    /// [`DEFAULT_SQUARE_PIXELS`], or fewer in images longer than [`DEFAULT_MAX_PIXELS`].
    Default,
    Square(u32),
    Image(u32),
}

/// A code about to be drawn, made by [`Code::drawing`](crate::Code::drawing).
///
/// # Examples
///
/// ```
/// use qoolr::{SquareStyle, QoolrConfig, encode_bytes};
///
/// let code = encode_bytes("hello", &QoolrConfig::new())?;
/// let drawing = code.drawing().with_square_style(SquareStyle::Fluid);
/// let image = drawing.with_max_pixels(1000).to_image()?;
/// assert!((900..=1000).contains(&image.width()));
/// assert!(drawing.to_svg(false)?.starts_with("<svg"));
/// # Ok::<(), qoolr::QoolrError>(())
/// ```
#[derive(Clone, Copy)]
#[must_use]
pub struct Drawing<'a> {
    code: &'a Code,
    scale: Scale,
    margin: u32,
    background: Srgb,
    pub(crate) square_style: SquareStyle,
    logo: Option<Logo<'a>>,
    watermark: Option<Watermark<'a>>,
    outline_color: Option<Srgb>,
    /// In squares.
    outline_width: Option<f32>,
}

impl fmt::Debug for Drawing<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Drawing")
            .field("side", &self.code.side())
            .field("scale", &self.scale)
            .field("margin", &self.margin)
            .field("background", &self.background)
            .field("square_style", &self.square_style)
            .field("logo", &self.logo)
            .field("outline", &self.outline())
            .field(
                "watermark",
                &self.watermark.map(|watermark| watermark.opacity),
            )
            .finish()
    }
}

impl<'a> Drawing<'a> {
    pub(crate) fn new(code: &'a Code) -> Self {
        Self {
            code,
            scale: Scale::Default,
            margin: DEFAULT_MARGIN_SQUARES,
            background: code.light(),
            square_style: SquareStyle::default(),
            logo: None,
            watermark: None,
            outline_color: None,
            outline_width: None,
        }
    }

    /// Sets the size of one square in pixels (at least 1). The default is 32, or fewer if the
    /// sides of the image would be longer than 4096 pixels.
    pub fn with_square_pixels(mut self, pixels: u32) -> Self {
        self.scale = Scale::Square(pixels.max(1));
        self
    }

    /// Uses the largest whole number of pixels per square that keeps the sides of the
    /// image, margin included, within `pixels`.
    pub fn with_max_pixels(mut self, pixels: u32) -> Self {
        self.scale = Scale::Image(pixels);
        self
    }

    /// Sets the border in squares (by default 1). The decoder does not need one.
    pub fn with_margin(mut self, squares: u32) -> Self {
        self.margin = squares;
        self
    }

    /// Sets the color of the margin and of everything behind the squares. The default is
    /// the lightest color of the palette.
    pub fn with_background(mut self, color: [u8; 3]) -> Self {
        self.background = color;
        self
    }

    /// Sets how each square is drawn.
    pub fn with_square_style(mut self, style: SquareStyle) -> Self {
        self.square_style = style;
        self
    }

    /// Draws a line in this color around a code that has a [`Shape`](crate::Shape), one square
    /// wide unless [`with_outline_width`](Self::with_outline_width) sets another width.
    pub fn with_outline_color(mut self, color: [u8; 3]) -> Self {
        self.outline_color = Some(color);
        self
    }

    /// Draws a line of this width in squares, at most 8, around a code that has a
    /// [`Shape`](crate::Shape). The margin must have room for it.
    ///
    /// Unless [`with_outline_color`](Self::with_outline_color) sets another color, it has the
    /// darkest or the lightest one of the palette, whichever is less like the background.
    pub fn with_outline_width(mut self, squares: f32) -> Self {
        self.outline_width = Some(if squares.is_finite() {
            squares.clamp(0.0, MAX_OUTLINE_SQUARES)
        } else {
            0.0
        });
        self
    }

    /// Puts a logo on top. The error correction fills in what it hides.
    pub fn with_logo(mut self, logo: Logo<'a>) -> Self {
        self.logo = Some(logo);
        self
    }

    /// Lets `picture` shine through the whole drawing without hiding any square, so that it
    /// becomes visible from a distance. It is cut to the proportions of the drawing.
    ///
    /// With [`Palette::rgb8`](crate::Palette::rgb8), an `opacity` up to 0.25 does not reduce
    /// what ordinary photos can hold. In poor photos and with gradients it costs up to a
    /// quarter of the capacity, and 0.15 less than a tenth.
    pub fn with_watermark(mut self, picture: &'a RgbaImage, opacity: f32) -> Self {
        self.watermark = Some(Watermark {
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
    /// square, [`QoolrError::LogoTooSmall`] if the logo has no room, and
    /// [`QoolrError::LogoTooLarge`] or [`QoolrError::UnreadableDrawing`] if the message would
    /// not survive the logo, watermark, shape or picture. A shape is also tested at the size of the
    /// image.
    pub fn to_image(&self) -> QoolrResult<RgbImage> {
        let layers = self.checked_layers()?;
        let (image, _) = self.paint(&layers)?;
        Ok(Self::checked_image(&layers, image.into())?.into_rgb8())
    }

    /// Draws the image with a transparent background around the code.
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
        let pixels = self.square_pixels()?;
        let margin = pixels * self.margin;
        let inside = margin..image.width() - margin;
        let image = RgbaImage::from_fn(image.width(), image.height(), |x, y| {
            let opacity = match &opacity {
                Some(opacity) => opacity[y as usize * image.width() as usize + x as usize],
                None => f32::from(inside.contains(&x) && inside.contains(&y)),
            };
            // Pixels at the outline were mixed with the background.
            let share = opacity.max(f32::MIN_POSITIVE).recip();
            let [r, g, b] = blend(self.background, image.get_pixel(x, y).0, share);
            Rgba([r, g, b, round(255.0 * opacity) as u8])
        });
        Ok(Self::checked_image(&layers, image.into())?.into_rgba8())
    }

    /// Returns `image` if it is readable or has no shape. Few anchors remain in thin shapes, and
    /// whether they are found depends on the scale. It also depends on what else a reader looks for,
    /// so this searches the image like any other.
    fn checked_image(layers: &Layers, image: DynamicImage) -> QoolrResult<DynamicImage> {
        if layers.shape.is_some() {
            decode_image(&image).map_err(|_| QoolrError::UnreadableDrawing)?;
        }
        Ok(image)
    }

    /// Draws all layers. Also returns the opacity of every pixel if there is a shape.
    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    fn paint(&self, layers: &Layers) -> QoolrResult<(RgbImage, Option<Vec<f32>>)> {
        let pixels = self.square_pixels()?;
        let side = self.image_side(pixels)?;
        let stride = side as usize * 3;
        let size = pixels as usize;
        let corners = CornerMask::new(size, self.square_style);
        let paint_line = |row: usize, line: &mut [u8]| {
            for (column, cell) in line.chunks_exact_mut(3 * size).enumerate() {
                cell.as_chunks_mut()
                    .0
                    .fill(self.color_at(layers, row, column));
            }
        };
        let cut_corners = |row: usize, band: &mut [u8]| {
            if self.square_style != SquareStyle::Solid {
                for column in 0..stride / (3 * size) {
                    for cut in self.cuts(layers, row, column) {
                        corners.paint(band, stride, column, cut);
                    }
                }
            }
        };
        let band_bytes = match self.square_style {
            SquareStyle::Solid => BAND_BYTES,
            SquareStyle::Fluid
            | SquareStyle::Dots
            | SquareStyle::Rounded
            | SquareStyle::Diamonds => SHAPED_BAND_BYTES,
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
        if let Some(watermark) = self.watermark {
            watermark.paint(&mut image);
        }
        let opacity = layers.shape.as_ref().map(|shape| {
            let margin = self.margin as usize;
            shape.paint(&mut image, (size, margin), self.background, self.outline())
        });
        if let Some(logo) = &layers.logo {
            logo.paint(&mut image, pixels, self.margin);
        }
        Ok((image, opacity))
    }

    /// Draws a compact vector graphic with one unit per square.
    ///
    /// # Arguments
    ///
    /// * `is_transparent` - Whether to leave the background around the code transparent.
    ///
    /// # Returns
    ///
    /// The SVG document.
    ///
    /// # Errors
    ///
    /// Fails under the same conditions as [`to_image`](Self::to_image).
    pub fn to_svg(&self, is_transparent: bool) -> QoolrResult<String> {
        let layers = &self.checked_layers()?;
        let pixels = self.square_pixels()?;
        let size = self.image_side(pixels)?;
        let side = size / pixels;
        let squares = side as usize;
        let is_separate = self.square_style.is_separate();
        let mut paths = Paths::default();
        for row in 0..squares {
            let colors = (0..squares)
                .map(|column| self.color_at(layers, row, column))
                .collect::<Vec<_>>();
            let mut start = 0;
            for run in colors.chunk_by(|a, b| a == b && !is_separate) {
                if run[0] != self.background {
                    let length = if is_separate { 0 } else { run.len() };
                    paths.add_run(
                        run[0],
                        (start, row),
                        length,
                        &self.square_outline(row, start),
                    );
                }
                start += run.len();
            }
            if !is_separate {
                for column in 0..squares {
                    for (corner, color) in self.cuts(layers, row, column) {
                        paths.add_corner(color, (column, row), corner);
                    }
                }
            }
        }
        let mut svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{size}\" height=\"{size}\" \
             viewBox=\"0 0 {side} {side}\">"
        );
        let margin = self.margin;
        let inside = side - 2 * margin;
        // The background of a shaped code is part of its shape.
        let ground = match (is_transparent, &layers.shape) {
            (false, _) => Some((0, side)),
            (true, None) => Some((margin, inside)),
            (true, Some(_)) => None,
        };
        if let Some((start, length)) = ground {
            write!(
                svg,
                "<path fill=\"{}\" d=\"M{start} {start}h{length}v{length}h-{length}z\"/>",
                Hex(self.background)
            )
            .expect(STRINGS_GROW);
        }
        if let Some(shape) = &layers.shape {
            let path = shape.path(self.margin as usize);
            // Several drawings may share one web page.
            let id = crc32fast::hash(path.as_bytes());
            let outline = self.outline();
            write!(
                svg,
                "<clipPath id=\"qoolr{id:08x}\"><path d=\"{path}\"/></clipPath>\
                 <path fill=\"{}\" stroke=\"{}\" stroke-width=\"{}\" stroke-linejoin=\"round\" \
                 d=\"{path}\"/><g clip-path=\"url(#qoolr{id:08x})\"><path fill=\"{}\" \
                 d=\"M0 0h{side}v{side}H0z\"/>",
                Hex(self.background),
                Hex(outline.color),
                2.0 * outline.width,
                Hex(self.background)
            )
            .expect(STRINGS_GROW);
        }
        paths.write_to(&mut svg, self.square_style);
        if let Some(watermark) = self.watermark {
            // An inner document cuts off what lies outside of it.
            write!(
                svg,
                "<svg x=\"{start}\" y=\"{start}\" width=\"{length}\" height=\"{length}\" \
                 viewBox=\"{start} {start} {length} {length}\">",
                start = if is_transparent { margin } else { 0 },
                length = if is_transparent { inside } else { side },
            )
            .expect(STRINGS_GROW);
            watermark.write_svg(&mut svg, side);
            svg.push_str("</svg>");
        }
        if layers.shape.is_some() {
            svg.push_str("</g>");
        }
        if let Some(logo) = &layers.logo {
            logo.write_svg(&mut svg, self.margin);
        }
        svg.push_str("</svg>");
        Ok(svg)
    }

    /// Draws two rows of squares per line of text, for terminals with 24-bit color.
    ///
    /// Every square is one character wide. Only the margin settings apply.
    ///
    /// # Errors
    ///
    /// Returns [`QoolrError::ImageTooLarge`] if the margin is unreasonably wide.
    pub fn to_terminal(&self) -> QoolrResult<String> {
        let side = self.image_side(1)? as usize;
        let layers = Layers {
            logo: None,
            shape: self.shape_layer(),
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

    /// Prepares the shape. Separate squares are never cut.
    fn shape_layer(&self) -> Option<ShapeLayer<'a>> {
        let side = self.code.side();
        let shape = self.code.shape()?;
        Some(ShapeLayer::new(
            shape,
            side,
            self.square_style.is_separate(),
        ))
    }

    /// The line around a shaped code, of no width unless it was asked for.
    fn outline(&self) -> Outline {
        let contrast = |color: &Srgb| luma(*color).abs_diff(luma(self.background));
        let ends = [self.code.light(), self.code.dark()];
        let color = self.outline_color.or(ends.into_iter().max_by_key(contrast));
        let default_width = if self.outline_color.is_some() {
            DEFAULT_OUTLINE_SQUARES
        } else {
            0.0
        };
        Outline {
            color: color.expect("there are two colors to choose from"),
            width: self.outline_width.unwrap_or(default_width),
        }
    }

    /// Places everything on top of the squares and makes sure that a slightly blurred copy can
    /// still be read.
    fn checked_layers(&self) -> QoolrResult<Layers<'a>> {
        let parity = self.code.parity_squares();
        let logo = self
            .logo
            .map(|logo| logo.place(self.code.side(), parity))
            .transpose()?;
        let layers = Layers {
            logo,
            shape: self.shape_layer(),
        };
        let is_plain = layers.logo.is_none()
            && layers.shape.is_none()
            && self.watermark.is_none()
            && !self.code.is_tinted();
        if is_plain {
            return Ok(layers);
        }
        let proof = self
            .with_square_pixels(PROOF_SQUARE_PIXELS)
            .with_margin(self.margin.min(1));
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
    /// [`QoolrError::ImageTooSmall`] if the pixel limit leaves less than one pixel per square.
    pub fn read_back(&self, image: &DynamicImage) -> QoolrResult<Vec<u8>> {
        let pixels = self.square_pixels()?;
        read_drawing(image, pixels, self.margin, self.code.size()).map(DecodedCode::into_message)
    }

    /// Squares per side, margin included.
    fn squares(&self) -> usize {
        let margin = (self.margin as usize).saturating_mul(2);
        self.code.side().saturating_add(margin)
    }

    /// Pixels per side of a square.
    pub(crate) fn square_pixels(&self) -> QoolrResult<u32> {
        let needed = self.squares();
        let limit = match self.scale {
            Scale::Default => {
                let most = (DEFAULT_MAX_PIXELS / needed) as u32;
                return Ok(most.clamp(1, DEFAULT_SQUARE_PIXELS));
            }
            Scale::Square(pixels) => return Ok(pixels),
            Scale::Image(limit) => limit,
        };
        match limit as usize / needed {
            0 => Err(QoolrError::ImageTooSmall { limit, needed }),
            pixels => Ok(pixels as u32),
        }
    }

    /// Pixels per side of the image.
    fn image_side(&self, square_pixels: u32) -> QoolrResult<u32> {
        let side = (self.squares() as u64).saturating_mul(u64::from(square_pixels));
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
        let margin = self.margin as usize;
        let position = (row.checked_sub(margin), column.checked_sub(margin));
        let (Some(row), Some(column)) = position else {
            return self.background;
        };
        let is_cleared = layers
            .logo
            .as_ref()
            .is_some_and(|logo| logo.clears(row, column));
        let is_cut = layers
            .shape
            .as_ref()
            .is_some_and(|shape| !shape.shows(row, column));
        if is_cleared || is_cut {
            return self.background;
        }
        self.code
            .square_color(row, column)
            .unwrap_or(self.background)
    }

    /// True if a corner of a separate square is filled, so that it joins its neighbors.
    fn is_joined(&self, row: usize, column: usize, corner: Corner) -> bool {
        let margin = self.margin as usize;
        let place = row.checked_sub(margin).zip(column.checked_sub(margin));
        self.square_style == SquareStyle::Diamonds
            && place.is_some_and(|place| {
                let pitch = self.code.size().pitch;
                pitch.is_joined(place, (corner.is_bottom, corner.is_right))
            })
    }

    /// Outline of a separate square in an SVG path.
    fn square_outline(&self, row: usize, column: usize) -> Cow<'static, str> {
        /// Path along each of the [`CORNERS`], clockwise from the middle of the top, if it is
        /// filled and if not.
        const CLOCKWISE: [(usize, &str, &str); 4] = [
            (1, "h.5v.5", "l.5.5"),
            (3, "v.5h-.5", "l-.5.5"),
            (2, "h-.5v-.5", "l-.5-.5"),
            (0, "v-.5z", "z"),
        ];
        let joined = CORNERS.map(|corner| self.is_joined(row, column, corner));
        if joined == [false; 4] {
            return self.square_style.svg_style().2.into();
        }
        let sides =
            CLOCKWISE.map(|(corner, filled, cut)| if joined[corner] { filled } else { cut });
        sides.concat().into()
    }

    /// Corners of a square that show another color, and that color.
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
                place.map_or(self.background, |(row, column)| {
                    self.color_at(layers, row, column)
                })
            };
            let (next_row, next_column) =
                (next(row, corner.is_bottom), next(column, corner.is_right));
            let color = match self.square_style {
                SquareStyle::Solid => own,
                SquareStyle::Diamonds if self.is_joined(row, column, corner) => own,
                SquareStyle::Dots | SquareStyle::Rounded | SquareStyle::Diamonds => self.background,
                SquareStyle::Fluid => {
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

/// Share of each pixel in the top-left quarter of a square that its style leaves empty.
struct CornerMask {
    size: usize,
    half: usize,
    outside: Vec<f32>,
}

impl CornerMask {
    fn new(size: usize, style: SquareStyle) -> Self {
        let half = size.div_ceil(2);
        let scale = size as f32;
        let outside = (0..half * half)
            .map(|index| {
                let [x, y] = [index % half, index / half].map(|p| 0.5 - (p as f32 + 0.5) / scale);
                (style.distance(x, y) * scale + 0.5).clamp(0.0, 1.0)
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

/// Adds an SVG path command with two coordinates. Large codes have many of them, and `write!`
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

    /// Adds a stroke of `length` units, or a separate square if it is zero. Runs must come row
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

    /// Fills the part of a square's corner that lies outside the inscribed circle.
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

    fn write_to(&self, svg: &mut String, shape: SquareStyle) {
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

    const SQUARE_STYLES: [SquareStyle; 5] = [
        SquareStyle::Solid,
        SquareStyle::Fluid,
        SquareStyle::Dots,
        SquareStyle::Rounded,
        SquareStyle::Diamonds,
    ];

    fn code() -> Code {
        encode_bytes("drawing", &QoolrConfig::new().with_side(58)).expect("the message fits")
    }

    #[test]
    fn corners_have_less_outside_on_the_way_to_the_middle() {
        for (style, size) in SQUARE_STYLES
            .into_iter()
            .flat_map(|style| (1..30).map(move |n| (style, n)))
        {
            let mask = CornerMask::new(size, style);
            for line in mask.outside.chunks_exact(mask.half) {
                assert!(line.is_sorted_by(|a, b| a >= b), "{style:?}, {size} pixels");
            }
        }
    }

    /// Colors of all squares, read back from the strokes of an SVG.
    fn trace(svg: &str, side: usize) -> Vec<Option<String>> {
        let mut squares = vec![None; side * side];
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
                    squares[y as usize * side + x as usize] = Some(color.to_owned());
                    x += 1;
                }
            }
        }
        squares
    }

    #[test]
    fn diamonds_are_joined_in_anchors_only() {
        const PIXELS: u32 = 8;
        let code = code();
        let drawing = code
            .drawing()
            .with_square_style(SquareStyle::Diamonds)
            .with_square_pixels(PIXELS)
            .with_background([10, 10, 30])
            .with_margin(0);
        assert_eq!(drawing.square_outline(0, 0), "h.5v.5v.5h-.5h-.5v-.5z");
        assert_eq!(
            drawing.square_outline(10, 10),
            SquareStyle::Diamonds.svg_style().2
        );
        let image = drawing.to_image().expect("drawable");
        let own = code.square_color(0, 0).expect("a square");
        let corner = |x: u32, y: u32| image.get_pixel(x, y).0;
        assert_ne!(corner(0, 0), own);
        for (x, y) in [(PIXELS - 1, 0), (0, PIXELS - 1), (PIXELS - 1, PIXELS - 1)] {
            assert_eq!(corner(x, y), own, "{x}, {y}");
        }
    }

    #[test]
    fn vector_graphics_match_the_squares() {
        let code = code();
        let side = code.side();
        let svg = code
            .drawing()
            .with_margin(0)
            .to_svg(false)
            .expect("drawable");
        let squares = trace(&svg, side);
        for (index, color) in squares.iter().enumerate() {
            let expected = code
                .square_color(index / side, index % side)
                .expect("inside the code");
            let is_background = expected == code.light();
            assert_eq!(color.is_none(), is_background);
            assert!(is_background || *color == Some(Hex(expected).to_string()));
        }
    }

    #[test]
    fn terminal_text_has_two_rows_per_line() {
        let code = code();
        let side = code.side();
        for (margin, lines) in [(0, side / 2), (1, side / 2 + 1)] {
            let drawing = code.drawing().with_margin(margin);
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
    fn transparent_vector_graphics_fill_only_the_code() {
        let code = code();
        let side = code.side();
        let picture = RgbaImage::from_pixel(4, 4, Rgba([200, 30, 60, 255]));
        let drawing = code.drawing().with_margin(3);
        let drawing = drawing.with_watermark(&picture, 0.1);
        let svg = |is_transparent| drawing.to_svg(is_transparent).expect("drawable");
        let ground =
            |start, length| format!("d=\"M{start} {start}h{length}v{length}h-{length}z\"/>");
        assert!(svg(false).contains(&ground(0, side + 6)));
        assert!(svg(true).contains(&ground(3, side)));
        assert!(!svg(true).contains(&ground(0, side + 6)));
        // The watermark ends where the code does.
        assert!(svg(true).contains(&format!("viewBox=\"3 3 {side} {side}\"")));
    }

    #[test]
    fn impossible_sizes_are_errors() {
        let code = code();
        let drawing = code.drawing();
        for huge in [
            drawing.with_square_pixels(u32::MAX),
            drawing.with_margin(u32::MAX),
            drawing.with_square_pixels(20_000),
        ] {
            let error = huge.to_image().expect_err("too large");
            assert!(matches!(error, QoolrError::ImageTooLarge { .. }));
            assert_eq!(huge.to_svg(false), Err(error));
        }
        assert!(drawing.with_margin(u32::MAX).to_terminal().is_err());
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
        let code = code();
        for (limit, width) in [(60, 60), (119, 60), (120, 120), (1000, 960)] {
            let image = code.drawing().with_max_pixels(limit).to_image();
            assert_eq!(image.map(|image| image.width()), Ok(width));
        }
    }

    #[test]
    fn squares_have_32_pixels_unless_the_image_gets_too_large() {
        for (side, pixels) in [(22, 32), (112, 32), (148, 27), (580, 7)] {
            let config = QoolrConfig::new().with_side(side);
            let code = encode_bytes("size", &config).expect("fits");
            assert_eq!(code.drawing().square_pixels(), Ok(pixels), "{side}");
            let exact = code.drawing().with_square_pixels(40);
            assert_eq!(exact.square_pixels(), Ok(40), "{side}");
        }
    }

    #[test]
    fn large_drawings_are_painted_like_small_ones() {
        let code = code();
        for shape in SQUARE_STYLES {
            let [small, large] = [1, 170].map(|margin| {
                let drawing = code
                    .drawing()
                    .with_square_style(shape)
                    .with_square_pixels(6);
                let drawing = drawing.with_margin(margin);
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
    fn curves_leave_the_middle_of_squares_alone() {
        let code = code();
        for shape in SQUARE_STYLES {
            let image = code
                .drawing()
                .with_square_style(shape)
                .with_square_pixels(9)
                .with_margin(0)
                .to_image()
                .expect("drawable");
            for row in 0..code.side() {
                for column in 0..code.side() {
                    let center = image.get_pixel(column as u32 * 9 + 4, row as u32 * 9 + 4);
                    assert_eq!(Some(center.0), code.square_color(row, column));
                }
            }
        }
    }
}
