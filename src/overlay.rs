//! Pictures on top of a symbol: logos that replace modules, and faint backdrops.

use std::fmt::{self, Write};
use std::io::Cursor;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use image::imageops::{self, FilterType};
use image::{GrayImage, ImageFormat, Luma, RgbImage, RgbaImage};

use crate::error::{QoolrError, QoolrResult};

/// Average opacity from which a module counts as covered.
const MIN_ALPHA: u8 = 16;
/// Shares of the parity that a logo uses by default and at most. The rest stays available
/// for the photo.
const DEFAULT_PARITY: f32 = 0.1;
const MAX_PARITY: f32 = 0.4;

/// Where a logo sits on a symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "cli", derive(clap::ValueEnum))]
pub enum LogoPosition {
    /// In the middle.
    #[default]
    Center,
    /// In the top left corner.
    TopLeft,
    /// In the top right corner.
    TopRight,
    /// In the bottom left corner.
    BottomLeft,
    /// In the bottom right corner.
    BottomRight,
}

/// A picture to put on top of a symbol.
///
/// The modules under its opaque parts and one module around them give way to the margin
/// color, so logos of any outline stand out. By default the logo is scaled to a size that
/// leaves most of the parity to the photo. More redundancy allows larger logos.
#[derive(Clone, Copy)]
#[must_use]
pub struct Logo<'a> {
    picture: &'a RgbaImage,
    position: LogoPosition,
    share: Option<f32>,
}

impl fmt::Debug for Logo<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Logo")
            .field("size", &self.picture.dimensions())
            .field("position", &self.position)
            .field("share", &self.share)
            .finish()
    }
}

impl<'a> Logo<'a> {
    /// Uses `picture` in the center, at a size that hardly makes photos harder to read.
    pub fn new(picture: &'a RgbaImage) -> Self {
        Self {
            picture,
            position: LogoPosition::default(),
            share: None,
        }
    }

    /// Moves the logo.
    pub fn with_position(mut self, position: LogoPosition) -> Self {
        self.position = position;
        self
    }

    /// Sets the share of the modules that the logo may replace, from 0 to 1, instead of
    /// adapting it to the redundancy. Large logos need close and sharp photos.
    pub fn with_share(mut self, share: f32) -> Self {
        self.share = Some(share);
        self
    }

    /// Fits the logo into a symbol with `side` modules per side whose error correction can
    /// replace `parity` modules.
    pub(crate) fn place(&self, side: usize, parity: f32) -> QoolrResult<LogoLayer<'a>> {
        let area = side * side;
        let limit = (parity * MAX_PARITY) as usize;
        let budget =
            self.share
                .map_or(parity * DEFAULT_PARITY, |share| share * area as f32) as usize;
        let percent = |modules: usize| (modules * 100 / area) as u8;
        let (width, height) = self.picture.dimensions();
        if budget > limit {
            return Err(QoolrError::LogoTooLarge {
                percent: percent(budget.min(area)),
                limit: percent(limit),
            });
        }
        let too_small = QoolrError::LogoTooSmall {
            percent: percent(budget),
        };
        if width == 0 || height == 0 {
            return Err(too_small);
        }
        let alpha = GrayImage::from_fn(width, height, |x, y| {
            Luma([self.picture.get_pixel(x, y).0[3]])
        });
        // `None` if the logo does not fit at this width.
        let clearing = |modules: u32| {
            let height = (f64::from(modules) * f64::from(height) / f64::from(width)).ceil();
            let height = height.max(1.0) as usize;
            (modules as usize + 2 <= side && height + 2 <= side)
                .then(|| Clearing::new(&alpha, modules, height as u32))
                .filter(|clearing| clearing.count <= budget)
        };
        let mut best = None;
        let (mut low, mut high) = (0, side as u32);
        while low < high {
            let middle = (low + high).div_ceil(2);
            if let Some(clearing) = clearing(middle) {
                best = Some(clearing);
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        let clearing = best.ok_or(too_small)?;
        let (right, bottom) = (side - clearing.width, side - clearing.height);
        let (left, top) = match self.position {
            LogoPosition::Center => (right / 2, bottom / 2),
            LogoPosition::TopLeft => (0, 0),
            LogoPosition::TopRight => (right, 0),
            LogoPosition::BottomLeft => (0, bottom),
            LogoPosition::BottomRight => (right, bottom),
        };
        Ok(LogoLayer {
            picture: self.picture,
            clearing,
            left,
            top,
        })
    }
}

/// Modules that give way to a logo, with one module of halo on each side.
struct Clearing {
    width: usize,
    height: usize,
    is_clear: Vec<bool>,
    count: usize,
}

impl Clearing {
    fn new(alpha: &GrayImage, columns: u32, rows: u32) -> Self {
        let coverage = imageops::thumbnail(alpha, columns, rows);
        let (width, height) = (columns as usize + 2, rows as usize + 2);
        let mut is_clear = vec![false; width * height];
        for (x, y, _) in coverage
            .enumerate_pixels()
            .filter(|(_, _, alpha)| alpha.0[0] >= MIN_ALPHA)
        {
            for row in 0..3 {
                let start = (y as usize + row) * width + x as usize;
                is_clear[start..start + 3].fill(true);
            }
        }
        Self {
            width,
            height,
            count: is_clear.iter().filter(|&&is_clear| is_clear).count(),
            is_clear,
        }
    }
}

/// A logo that was given a place.
pub(crate) struct LogoLayer<'a> {
    picture: &'a RgbaImage,
    clearing: Clearing,
    left: usize,
    top: usize,
}

impl LogoLayer<'_> {
    /// True if the logo needs the module at `(row, column)`.
    pub(crate) fn clears(&self, row: usize, column: usize) -> bool {
        let Clearing { width, height, .. } = self.clearing;
        let (row, column) = (row.wrapping_sub(self.top), column.wrapping_sub(self.left));
        row < height && column < width && self.clearing.is_clear[row * width + column]
    }

    /// Left, top, width and height of the picture inside its halo, in modules.
    fn frame(&self, margin: u32) -> [f64; 4] {
        let margin = f64::from(margin) + 1.0;
        let (width, height) = self.picture.dimensions();
        let columns = (self.clearing.width - 2) as f64;
        let rows = columns * f64::from(height) / f64::from(width);
        let slack = (self.clearing.height - 2) as f64 - rows;
        [
            self.left as f64 + margin,
            self.top as f64 + margin + slack / 2.0,
            columns,
            rows,
        ]
    }

    /// Blends the logo into a drawing of the symbol.
    pub(crate) fn paint(&self, image: &mut RgbImage, module_pixels: u32, margin: u32) {
        let [left, top, width, height] = self
            .frame(margin)
            .map(|modules| (modules * f64::from(module_pixels)).round() as u32);
        let size = (width.max(1), height.max(1));
        let picture = imageops::resize(self.picture, size.0, size.1, FilterType::CatmullRom);
        blend(image, &picture, (left, top), 1.0);
    }

    /// Embeds the logo in a vector graphic.
    pub(crate) fn write_svg(&self, svg: &mut String, margin: u32) {
        embed(svg, self.picture, self.frame(margin), 1.0);
    }
}

/// Why writing formatted text to a `String` always succeeds.
pub(crate) const STRINGS_GROW: &str = "strings accept any text";

/// A picture that shines through the whole symbol.
#[derive(Clone, Copy)]
pub(crate) struct Backdrop<'a> {
    pub(crate) picture: &'a RgbaImage,
    /// From 0 (invisible) to 1.
    pub(crate) opacity: f32,
}

impl Backdrop<'_> {
    /// Blends the picture over a whole drawing, cut to the same proportions.
    pub(crate) fn paint(&self, image: &mut RgbImage) {
        let (width, height) = image.dimensions();
        if self.picture.is_empty() {
            return;
        }
        let (columns, rows) = self.picture.dimensions();
        let scale = f64::min(
            f64::from(columns) / f64::from(width),
            f64::from(rows) / f64::from(height),
        );
        let [kept_columns, kept_rows] =
            [width, height].map(|length| ((f64::from(length) * scale) as u32).max(1));
        let (left, top) = ((columns - kept_columns) / 2, (rows - kept_rows) / 2);
        let part = imageops::crop_imm(self.picture, left, top, kept_columns, kept_rows);
        let picture = imageops::resize(&*part, width, height, FilterType::Triangle);
        blend(image, &picture, (0, 0), self.opacity);
    }

    /// Embeds the picture in a vector graphic with sides of the given length.
    pub(crate) fn write_svg(&self, svg: &mut String, side: u32) {
        let frame = [0.0, 0.0, f64::from(side), f64::from(side)];
        embed(svg, self.picture, frame, self.opacity);
    }
}

/// Mixes `picture` into `image` with its top left corner at `(left, top)`.
fn blend(image: &mut RgbImage, picture: &RgbaImage, (left, top): (u32, u32), opacity: f32) {
    let opacity = (opacity * 256.0) as u32;
    for (x, y, pixel) in picture.enumerate_pixels() {
        let Some(below) = image.get_pixel_mut_checked(left + x, top + y) else {
            continue;
        };
        let [r, g, b, alpha] = pixel.0;
        let weight = u32::from(alpha) * opacity;
        let full = u32::from(u8::MAX) * 256;
        for (value, color) in below.0.iter_mut().zip([r, g, b]) {
            let mixed = u32::from(color) * weight + u32::from(*value) * (full - weight);
            *value = (mixed / full) as u8;
        }
    }
}

/// Adds `picture` to a vector graphic at the given left, top, width and height.
fn embed(svg: &mut String, picture: &RgbaImage, frame: [f64; 4], opacity: f32) {
    let mut png = Cursor::new(Vec::new());
    if picture.write_to(&mut png, ImageFormat::Png).is_err() {
        // Only pictures without pixels cannot be written.
        return;
    }
    let [left, top, width, height] = frame;
    let data = BASE64_STANDARD.encode(png.into_inner());
    write!(
        svg,
        "<image x=\"{left}\" y=\"{top}\" width=\"{width}\" height=\"{height}\" \
         opacity=\"{opacity}\" preserveAspectRatio=\"xMidYMid slice\" \
         href=\"data:image/png;base64,{data}\"/>"
    )
    .expect(STRINGS_GROW);
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    const SIDE: usize = 100;
    const PARITY: f32 = 5000.0;

    /// An opaque square in the left half of a transparent picture.
    fn half() -> RgbaImage {
        RgbaImage::from_fn(200, 100, |x, _| {
            Rgba([200, 0, 0, if x < 100 { 255 } else { 0 }])
        })
    }

    #[test]
    fn logos_use_their_budget() {
        let picture = half();
        for share in [0.02, 0.1, 0.2] {
            let layer = Logo::new(&picture)
                .with_share(share)
                .place(SIDE, PARITY)
                .unwrap_or_else(|error| panic!("{share}: {error}"));
            let used = layer.clearing.count as f32 / 10_000.0;
            assert!(used <= share && used > 0.8 * share, "{used} of {share}");
        }
    }

    #[test]
    fn transparent_parts_keep_their_modules() {
        let picture = half();
        let layer = Logo::new(&picture)
            .with_position(LogoPosition::BottomRight)
            .place(SIDE, PARITY)
            .expect("affordable");
        assert!(layer.clears(99, 100 - layer.clearing.width));
        assert!(!layer.clears(99, 99));
        assert!(!layer.clears(0, 0));
    }

    #[test]
    fn oversized_and_empty_logos_are_errors() {
        let picture = half();
        let place = |share| Logo::new(&picture).with_share(share).place(SIDE, PARITY);
        for share in [0.5, 7.0, f32::INFINITY] {
            let error = place(share).err();
            assert!(
                matches!(error, Some(QoolrError::LogoTooLarge { limit: 20, .. })),
                "{share}: {error:?}"
            );
        }
        for share in [0.0, -1.0, f32::NAN] {
            let error = place(share).err();
            assert!(
                matches!(error, Some(QoolrError::LogoTooSmall { .. })),
                "{share}: {error:?}"
            );
        }
        let empty = RgbaImage::new(0, 5);
        assert!(Logo::new(&empty).place(SIDE, PARITY).is_err());
    }
}
