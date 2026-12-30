//! Pictures on top of a code: logos that replace squares, and faint watermarks.

use std::fmt::{self, Write};
use std::io::Cursor;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use image::imageops::{self, FilterType};
use image::{GrayImage, ImageFormat, Luma, RgbImage, RgbaImage};

use crate::error::{QoolrError, QoolrResult};

/// Average opacity from which a square counts as covered.
const MIN_ALPHA: u8 = 16;
/// Shares of the parity that a logo uses by default and at most. The rest stays available
/// for the photo.
const DEFAULT_PARITY: f32 = 0.1;
const MAX_PARITY: f32 = 0.4;

/// Where a logo sits on a code.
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

/// A picture to put on top of a code.
///
/// The squares under its opaque parts and one square around them give way to the
/// background, so logos of any shape stand out. Holes in the logo are cleared as well, since
/// squares left there would look like a part of it. By default the logo is scaled to a size that
/// leaves most of the error correction to the photo. More of it allows larger logos.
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

    /// Sets the share of the squares that the logo may replace, from 0 to 1, instead of
    /// adapting it to the error correction. Large logos need close and sharp photos.
    pub fn with_share(mut self, share: f32) -> Self {
        self.share = Some(share);
        self
    }

    /// Fits the logo into a code with `side` squares per side whose error correction can
    /// replace `parity` squares.
    pub(crate) fn place(&self, side: usize, parity: f32) -> QoolrResult<LogoLayer<'a>> {
        let area = side * side;
        let limit = (parity * MAX_PARITY) as usize;
        let budget =
            self.share
                .map_or(parity * DEFAULT_PARITY, |share| share * area as f32) as usize;
        let percent = |squares: usize| (squares * 100 / area) as u8;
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
        let clearing = |squares: u32| {
            let height = (f64::from(squares) * f64::from(height) / f64::from(width)).ceil();
            let height = height.max(1.0) as usize;
            (squares as usize + 2 <= side && height + 2 <= side)
                .then(|| Clearing::new(&alpha, squares, height as u32))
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

/// Squares that give way to a logo, with one square of halo on each side.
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
        fill_holes(&mut is_clear, width);
        Self {
            width,
            height,
            count: is_clear.iter().filter(|&&is_clear| is_clear).count(),
            is_clear,
        }
    }
}

/// Clears the squares of a grid with rows of `width` that cleared ones cut off from its border.
fn fill_holes(is_clear: &mut [bool], width: usize) {
    let height = is_clear.len() / width;
    let is_border = |index: usize| {
        let (row, column) = (index / width, index % width);
        row == 0 || column == 0 || row + 1 == height || column + 1 == width
    };
    let mut is_hole: Vec<bool> = is_clear.iter().map(|&is_clear| !is_clear).collect();
    let mut open: Vec<usize> = (0..is_clear.len())
        .filter(|&index| is_border(index))
        .collect();
    while let Some(index) = open.pop() {
        if !std::mem::take(&mut is_hole[index]) {
            continue;
        }
        let (row, column) = (index / width, index % width);
        if row > 0 {
            open.push(index - width);
        }
        if row + 1 < height {
            open.push(index + width);
        }
        if column > 0 {
            open.push(index - 1);
        }
        if column + 1 < width {
            open.push(index + 1);
        }
    }
    for (is_clear, is_hole) in is_clear.iter_mut().zip(is_hole) {
        *is_clear |= is_hole;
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
    /// True if the logo needs the square at `(row, column)`.
    pub(crate) fn clears(&self, row: usize, column: usize) -> bool {
        let Clearing { width, height, .. } = self.clearing;
        let (row, column) = (row.wrapping_sub(self.top), column.wrapping_sub(self.left));
        row < height && column < width && self.clearing.is_clear[row * width + column]
    }

    /// Left, top, width and height of the picture inside its halo, in squares.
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

    /// Blends the logo into a drawing of the code.
    pub(crate) fn paint(&self, image: &mut RgbImage, square_pixels: u32, margin: u32) {
        let [left, top, width, height] = self
            .frame(margin)
            .map(|squares| (squares * f64::from(square_pixels)).round() as u32);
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

/// A picture that shines through the whole code.
#[derive(Clone, Copy)]
pub(crate) struct Watermark<'a> {
    pub(crate) picture: &'a RgbaImage,
    /// From 0 (invisible) to 1.
    pub(crate) opacity: f32,
}

impl Watermark<'_> {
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
    fn transparent_parts_keep_their_squares() {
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
    fn holes_in_a_logo_are_cleared_unless_they_are_open() {
        let ring = |is_open: bool| {
            RgbaImage::from_fn(100, 100, |x, y| {
                let (across, down) = (f64::from(x) - 49.5, f64::from(y) - 49.5);
                let is_gap = is_open && across > 0.0 && down.abs() < 20.0;
                let is_opaque = (30.0..50.0).contains(&across.hypot(down)) && !is_gap;
                Rgba([0, 0, 0, if is_opaque { 255 } else { 0 }])
            })
        };
        for is_open in [false, true] {
            let picture = ring(is_open);
            let layer = Logo::new(&picture).place(SIDE, PARITY).expect("affordable");
            assert_eq!(layer.clears(SIDE / 2, SIDE / 2), !is_open, "{is_open}");
            assert!(!layer.clears(layer.top, layer.left), "{is_open}");
        }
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
