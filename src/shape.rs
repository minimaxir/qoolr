//! Outlines that give codes a shape other than a square.
//!
//! Squares outside the outline are not drawn. To the reader they look like a covered part of
//! the code, and the encoder makes up for them with error correction, so a shaped code
//! needs no mark that says so.

use std::collections::HashMap;
use std::fmt::{self, Write};
use std::sync::Arc;

use crate::parallel::prelude::*;
#[cfg(feature = "icons")]
use icon_to_image::{Color, IconRenderer, RenderConfig};
use image::{GrayImage, Luma, RgbImage, RgbaImage, imageops};

use crate::constellation::Srgb;
use crate::error::{QoolrError, QoolrResult};
use crate::geometry::Point;
use crate::layout::{ANCHOR, Size};
use crate::overlay::STRINGS_GROW;
use crate::palette::blend;
use crate::sample::surrounding;

/// Scan lines per pixel; coverage along each of them is exact.
const SCANS: usize = 8;
/// Longest side of the picture that an outline is traced from.
const TRACED_PIXELS: u32 = 320;
/// Nominal size of the icon that is traced. Wide ones exceed it.
#[cfg(feature = "icons")]
const ICON_PIXELS: u32 = 240;
/// Share of a square that must be visible to count on it.
const MIN_COVERAGE: f32 = 0.9;
/// Fewest anchors that find a code reliably.
const MIN_ANCHORS: usize = 13;

/// A shape that codes are cut into.
///
/// The code keeps its grid, and the outline of the shape cuts it off. Squares that are cut off
/// reduce the capacity like any other damage would, only that the encoder accounts for them.
///
/// # Examples
///
/// ```
/// # #[cfg(feature = "icons")] {
/// use qoolr::{Shape, QoolrConfig, decode_image, encode_bytes};
///
/// let code = encode_bytes("love", &QoolrConfig::new().with_shape(Shape::from_icon("heart")?))?;
/// let image = code.drawing().to_image()?;
/// assert_eq!(decode_image(&image.into())?.message(), b"love");
/// # }
/// # Ok::<(), qoolr::QoolrError>(())
/// ```
#[derive(Clone, PartialEq)]
pub struct Shape {
    /// Closed curves within the unit square. The inside is where they wind around a point.
    curves: Arc<[Vec<Point>]>,
}

impl fmt::Debug for Shape {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Shape({} curves)", self.curves.len())
    }
}

impl Shape {
    /// Takes the shape of a [Font Awesome](https://fontawesome.com/search?ic=free) icon.
    ///
    /// Compact icons such as `heart`, `cat`, `cloud` or `github` keep the code small. Thin
    /// ones need a larger code, because little of it is visible.
    ///
    /// # Arguments
    ///
    /// * `name` - Name of the icon, with or without the prefix `fa-`.
    ///
    /// # Errors
    ///
    /// Returns [`QoolrError::UnknownIcon`] if there is no such icon, and
    /// [`QoolrError::EmptyShape`] if it shows nothing.
    #[cfg(feature = "icons")]
    pub fn from_icon(name: &str) -> QoolrResult<Self> {
        let config = RenderConfig::new()
            .canvas_size(TRACED_PIXELS, TRACED_PIXELS)
            .icon_size(ICON_PIXELS)
            .background_color(Color::transparent());
        let unknown = || QoolrError::UnknownIcon { name: name.into() };
        let (width, height, pixels) = icons().render(name, &config).map_err(|_| unknown())?;
        let picture = RgbaImage::from_raw(width, height, pixels).ok_or_else(unknown)?;
        Self::from_picture(&picture)
    }

    /// Names of all icons for [`Shape::from_icon`], in alphabetical order.
    #[cfg(feature = "icons")]
    #[must_use]
    pub fn icon_names() -> Vec<String> {
        let icons = icons();
        let mut names = icons.list_icons();
        names.sort_unstable();
        names.into_iter().map(str::to_owned).collect()
    }

    /// Traces the silhouette in `picture`.
    ///
    /// The silhouette is what is not transparent or, in a picture without transparency, what
    /// is darker than medium gray. It is scaled to fill the code.
    ///
    /// # Errors
    ///
    /// Returns [`QoolrError::EmptyShape`] if there is nothing to trace.
    pub fn from_picture(picture: &RgbaImage) -> QoolrResult<Self> {
        Self::new(trace(&silhouette(picture))).ok_or(QoolrError::EmptyShape)
    }

    /// Centers `curves` in the unit square, or returns `None` if they have no area.
    fn new(mut curves: Vec<Vec<Point>>) -> Option<Self> {
        let points = || curves.iter().flatten();
        let range = |axis: fn(&Point) -> f32| {
            points()
                .map(axis)
                .fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), value| {
                    (low.min(value), high.max(value))
                })
        };
        let (horizontal, vertical) = (range(|point| point.x), range(|point| point.y));
        let size = (horizontal.1 - horizontal.0).max(vertical.1 - vertical.0);
        if !(size > 0.0 && size.is_finite()) {
            return None;
        }
        let center = Point::new(
            (horizontal.0 + horizontal.1) / 2.0,
            (vertical.0 + vertical.1) / 2.0,
        );
        for point in curves.iter_mut().flatten() {
            *point = point
                .minus(center)
                .scaled(1.0 / size)
                .plus(Point::new(0.5, 0.5));
        }
        Some(Self {
            curves: curves.into(),
        })
    }

    /// Visible share of every pixel when the shape fills `size` by `size` pixels, row-major.
    pub(crate) fn coverage(&self, size: usize) -> Vec<f32> {
        let crossings = self.crossings(size);
        let mut coverage = vec![0.0; size * size];
        coverage
            .par_chunks_exact_mut(size)
            .zip(crossings.par_chunks_exact(SCANS))
            .for_each(|(line, scans)| {
                for crossings in scans {
                    let (mut winding, mut start) = (0, 0.0);
                    for &(x, turn) in crossings {
                        if winding == 0 {
                            start = x;
                        }
                        winding += turn;
                        if winding == 0 {
                            add_span(line, start * size as f32, x * size as f32);
                        }
                    }
                }
            });
        coverage
    }

    /// Where the outline crosses each of the [`SCANS`] scan lines of `size` rows, from left to
    /// right, and whether it goes down (1) or up (-1) there.
    fn crossings(&self, size: usize) -> Vec<Vec<(f32, i32)>> {
        let scans = SCANS * size;
        let height = |scan: usize| {
            let (row, scan) = ((scan / SCANS) as f32, (scan % SCANS) as f32);
            (row + (scan + 0.5) / SCANS as f32) / size as f32
        };
        let mut crossings = vec![Vec::new(); scans];
        for (from, to) in self.curves.iter().flat_map(|curve| edges(curve)) {
            // One more on either side makes up for rounding.
            let first = ((from.y.min(to.y) * scans as f32) as usize).saturating_sub(1);
            let end = (from.y.max(to.y) * scans as f32) as usize + 2;
            for (scan, line) in crossings.iter_mut().enumerate().take(end).skip(first) {
                let y = height(scan);
                if (from.y <= y) != (to.y <= y) {
                    let x = from.x + (y - from.y) / (to.y - from.y) * (to.x - from.x);
                    line.push((x, if to.y > from.y { 1 } else { -1 }));
                }
            }
        }
        for line in &mut crossings {
            line.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        }
        crossings
    }

    /// Opacity, for `size` by `size` pixels inside a border of `border` pixels, of a line of
    /// the given width in pixels along the outline. Thinner lines than a pixel are fainter.
    pub(crate) fn stroke(&self, size: usize, border: usize, width: f32) -> Vec<f32> {
        let side = size + 2 * border;
        let reach = width / 2.0 + 0.5;
        let to_pixels = |point: Point| {
            point
                .scaled(size as f32)
                .plus(Point::new(border as f32, border as f32))
        };
        let mut opacity = vec![0.0_f32; side * side];
        for (from, to) in self.curves.iter().flat_map(|curve| edges(curve)) {
            let (from, to) = (to_pixels(from), to_pixels(to));
            let range = |a: f32, b: f32| {
                let last = (a.max(b) + reach).ceil().clamp(0.0, side as f32);
                (a.min(b) - reach).floor().clamp(0.0, last) as usize..last as usize
            };
            for y in range(from.y, to.y) {
                for x in range(from.x, to.x) {
                    let pixel = Point::new(x as f32 + 0.5, y as f32 + 0.5);
                    let share = (reach - distance(pixel, (from, to))).clamp(0.0, width.min(1.0));
                    let value = &mut opacity[y * side + x];
                    *value = value.max(share);
                }
            }
        }
        opacity
    }

    /// The outline as SVG path data for a shape of `size` by `size` units at `(left, top)`.
    pub(crate) fn write_path(&self, svg: &mut String, size: usize, (left, top): (usize, usize)) {
        for curve in self.curves.iter() {
            for (index, point) in curve.iter().enumerate() {
                let command = if index == 0 { 'M' } else { 'L' };
                let x = left as f32 + point.x * size as f32;
                let y = top as f32 + point.y * size as f32;
                write!(svg, "{command}{x:.2} {y:.2}").expect(STRINGS_GROW);
            }
            svg.push('Z');
        }
    }

    /// Share of the squares that can be read in a code of some `size`, or `None` if too
    /// few anchors are visible.
    ///
    /// Squares at the outline are too mixed with it to count.
    pub(crate) fn visible_share(&self, size: Size) -> Option<f32> {
        let (side, tiles, pitch) = (size.side(), size.tiles, size.pitch.squares());
        let coverage = self.coverage(side);
        let is_visible = |row: usize, column: usize| coverage[row * side + column] >= MIN_COVERAGE;
        let anchors = (0..=tiles)
            .flat_map(|row| (0..=tiles).map(move |column| (row * pitch, column * pitch)))
            .filter(|&(row, column)| {
                let last = ANCHOR - 1;
                [(0, 0), (0, last), (last, 0), (last, last)]
                    .iter()
                    .all(|(down, right)| is_visible(row + down, column + right))
            });
        if anchors.count() < MIN_ANCHORS {
            return None;
        }
        let readable = (0..side * side).filter(|square| {
            surrounding((square / side, square % side), side)
                .all(|(row, column)| is_visible(row, column))
        });
        Some(readable.count() as f32 / coverage.len() as f32)
    }
}

/// A line around the visible part of a code.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Outline {
    pub(crate) color: Srgb,
    /// Width in squares.
    pub(crate) width: f32,
}

/// A shape that is about to be drawn.
pub(crate) struct ShapeLayer<'a> {
    shape: &'a Shape,
    /// Squares per side of the code.
    side: usize,
    /// Visible share of each square.
    coverage: Vec<f32>,
    /// Least visible share of the squares that are drawn.
    threshold: f32,
}

impl<'a> ShapeLayer<'a> {
    /// Prepares `shape` for a code with `side` squares per side. Squares are either cut along the
    /// outline or, if they are `separate`, left out unless they fit in.
    pub(crate) fn new(shape: &'a Shape, side: usize, separate: bool) -> Self {
        Self {
            shape,
            side,
            coverage: shape.coverage(side),
            threshold: if separate {
                MIN_COVERAGE
            } else {
                f32::MIN_POSITIVE
            },
        }
    }

    /// True if any of the square at `(row, column)` is drawn.
    pub(crate) fn shows(&self, row: usize, column: usize) -> bool {
        row < self.side
            && column < self.side
            && self.coverage[row * self.side + column] >= self.threshold
    }

    /// Cuts a drawing along the outline, draws the line around it and returns the opacity
    /// of every pixel.
    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    pub(crate) fn paint(
        &self,
        image: &mut RgbImage,
        (pixels, margin): (usize, usize),
        background: Srgb,
        outline: Outline,
    ) -> Vec<f32> {
        let size = self.side * pixels;
        let border = (outline.width * pixels as f32).ceil() as usize;
        let inside = self.shape.coverage(size);
        let line = self
            .shape
            .stroke(size, border, 2.0 * outline.width * pixels as f32);
        let width = image.width() as usize;
        let mut opacity = vec![0.0; width * image.height() as usize];
        let stride = size + 2 * border;
        let start = margin * pixels;
        for (index, &line) in line.iter().enumerate() {
            let (x, y) = (start + index % stride, start + index / stride);
            let (Some(x), Some(y)) = (x.checked_sub(border), y.checked_sub(border)) else {
                continue;
            };
            let Some(pixel) = image.get_pixel_mut_checked(x as u32, y as u32) else {
                continue;
            };
            let (column, row) = (x.wrapping_sub(start), y.wrapping_sub(start));
            let inside = if column < size && row < size {
                inside[row * size + column]
            } else {
                0.0
            };
            if inside < 1.0 {
                let below = blend(background, outline.color, line);
                pixel.0 = blend(below, pixel.0, inside);
            }
            opacity[y * width + x] = line + inside - line * inside;
        }
        opacity
    }

    /// Outline of the code as SVG path data.
    pub(crate) fn path(&self, margin: usize) -> String {
        let mut path = String::new();
        self.shape
            .write_path(&mut path, self.side, (margin, margin));
        path
    }
}

/// Opens the icon font.
#[cfg(feature = "icons")]
fn icons() -> IconRenderer {
    IconRenderer::new().expect("the embedded font is intact")
}

/// Edges of a closed curve.
fn edges(curve: &[Point]) -> impl Iterator<Item = (Point, Point)> {
    curve
        .iter()
        .copied()
        .zip(curve.iter().copied().cycle().skip(1))
}

/// Adds one scan line's part from `start` to `end` to the pixels of `line`.
fn add_span(line: &mut [f32], start: f32, end: f32) {
    let (start, end) = (start.max(0.0), end.min(line.len() as f32));
    for (index, value) in line
        .iter_mut()
        .enumerate()
        .take(end.ceil() as usize)
        .skip(start as usize)
    {
        let covered = end.min(index as f32 + 1.0) - start.max(index as f32);
        *value += covered.max(0.0) / SCANS as f32;
    }
}

/// Distance of `point` from the edge between two points.
fn distance(point: Point, (from, to): (Point, Point)) -> f32 {
    let edge = to.minus(from);
    let along = point.minus(from).dot(edge) / edge.dot(edge).max(f32::MIN_POSITIVE);
    let nearest = from.plus(edge.scaled(along.clamp(0.0, 1.0)));
    point.minus(nearest).length()
}

/// The silhouette in `picture` as white on black, with a black border.
fn silhouette(picture: &RgbaImage) -> GrayImage {
    let is_opaque = picture.pixels().all(|pixel| pixel.0[3] == u8::MAX);
    let mut gray = GrayImage::new(picture.width(), picture.height());
    for (target, pixel) in gray.pixels_mut().zip(picture.pixels()) {
        let [r, g, b, alpha] = pixel.0.map(u32::from);
        let luma = (2 * r + 5 * g + b) / 8;
        *target = Luma([if is_opaque { 255 - luma } else { alpha } as u8]);
    }
    let longest = gray.width().max(gray.height());
    if longest > TRACED_PIXELS {
        let scaled = |length: u32| {
            let scaled = u64::from(length) * u64::from(TRACED_PIXELS) / u64::from(longest);
            (scaled as u32).max(1)
        };
        gray = imageops::thumbnail(&gray, scaled(gray.width()), scaled(gray.height()));
    }
    let mut framed = GrayImage::new(gray.width() + 2, gray.height() + 2);
    imageops::replace(&mut framed, &gray, 1, 1);
    framed
}

/// Curves between the dark and bright parts of `image`, whose border is dark, with the bright
/// part on their right.
fn trace(image: &GrayImage) -> Vec<Vec<Point>> {
    const LEVEL: f32 = 127.5;
    let (columns, rows) = image.dimensions();
    let value = |x: u32, y: u32| f32::from(image.get_pixel(x, y).0[0]);
    // Curves run from side to side of the squares between four pixels. A side is named by
    // its first pixel and its direction.
    let mut next = HashMap::new();
    for y in 0..rows - 1 {
        for x in 0..columns - 1 {
            let corners = [(x, y), (x + 1, y), (x + 1, y + 1), (x, y + 1)];
            let sides = [
                (x, y, false),
                (x + 1, y, true),
                (x, y + 1, false),
                (x, y, true),
            ];
            let is_bright = corners.map(|(x, y)| value(x, y) > LEVEL);
            let enters = |side: usize| is_bright[(side + 1) % 4] && !is_bright[side];
            let leaves = |side: usize| is_bright[side] && !is_bright[(side + 1) % 4];
            for from in (0..4).filter(|&side| leaves(side)) {
                // Two bright corners that only touch belong to separate curves.
                let to = (1..4)
                    .map(|step| (from + 4 - step) % 4)
                    .find(|&side| enters(side));
                if let Some(to) = to {
                    next.insert(sides[from], sides[to]);
                }
            }
        }
    }
    let place = |(x, y, is_down): (u32, u32, bool)| {
        let other = if is_down { (x, y + 1) } else { (x + 1, y) };
        let (first, last) = (value(x, y), value(other.0, other.1));
        let share = (LEVEL - first) / (last - first);
        let start = Point::new(x as f32, y as f32);
        start.plus(if is_down {
            Point::new(0.0, share)
        } else {
            Point::new(share, 0.0)
        })
    };
    let mut starts = next.keys().copied().collect::<Vec<_>>();
    starts.sort_unstable();
    let mut curves = Vec::new();
    for start in starts {
        let mut curve = Vec::new();
        let mut side = start;
        while let Some(following) = next.remove(&side) {
            curve.push(place(side));
            side = following;
        }
        if curve.len() > 2 {
            curves.push(curve);
        }
    }
    curves
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;

    use image::Rgba;

    use super::*;

    fn area(shape: &Shape) -> f32 {
        shape.coverage(100).iter().sum::<f32>() / 10_000.0
    }

    fn disc() -> Shape {
        let point = |index: u8| {
            let (sin, cos) = (TAU * f32::from(index) / 200.0).sin_cos();
            Point::new(cos, sin)
        };
        Shape::new(vec![(0..200).map(point).collect()]).expect("a disc has an area")
    }

    #[test]
    fn coverage_adds_up_to_the_area() {
        let corners = [(0.0, 1.0), (1.0, 0.0), (2.0, 1.0), (1.0, 2.0)];
        let diamond = Shape::new(vec![corners.map(|(x, y)| Point::new(x, y)).to_vec()]);
        assert!((area(&diamond.expect("it has an area")) - 0.5).abs() < 1e-4);
        assert!((area(&disc()) - TAU / 8.0).abs() < 2e-4);
    }

    #[test]
    fn crossings_match_a_full_search() {
        const SIZE: usize = 37;
        let shape = disc();
        let edges = edges(&shape.curves[0]).collect::<Vec<_>>();
        for (scan, crossings) in shape.crossings(SIZE).into_iter().enumerate() {
            let y = (scan as f32 + 0.5) / (SCANS * SIZE) as f32;
            let turns = edges.iter().filter_map(|(from, to)| {
                let is_crossed = (from.y <= y) != (to.y <= y);
                is_crossed.then_some(if to.y > from.y { 1 } else { -1 })
            });
            assert_eq!(crossings.len(), turns.clone().count(), "line {scan}");
            assert_eq!(turns.sum::<i32>(), 0);
            assert!(crossings.is_sorted_by(|a, b| a.0 <= b.0));
        }
    }

    #[test]
    fn lines_fade_away_with_their_width() {
        let strongest = |width| {
            let opacity = disc().stroke(100, 2, width);
            opacity.into_iter().fold(0.0, f32::max)
        };
        assert_eq!(strongest(0.0), 0.0);
        assert!((0.1..=0.3).contains(&strongest(0.3)));
        assert_eq!(strongest(4.0), 1.0);
    }

    #[test]
    fn very_long_pictures_keep_their_proportions() {
        let line = RgbaImage::from_pixel(14_000_000, 1, Rgba([0, 0, 0, 255]));
        assert_eq!(silhouette(&line).dimensions(), (TRACED_PIXELS + 2, 3));
    }

    #[test]
    fn traced_shapes_match_their_picture() {
        // A black disc with a white hole, twice as large as the traced size.
        let size = 2 * TRACED_PIXELS;
        let center = size as f32 / 2.0;
        let picture = RgbaImage::from_fn(size, size, |x, y| {
            let distance = (x as f32 + 0.5 - center).hypot(y as f32 + 0.5 - center) / center;
            let level = if (0.4..1.0).contains(&distance) {
                0
            } else {
                255
            };
            Rgba([level, level, level, 255])
        });
        let shape = Shape::from_picture(&picture).expect("there is a silhouette");
        assert_eq!(shape.curves.len(), 2);
        assert!((area(&shape) - TAU / 8.0 * (1.0 - 0.16)).abs() < 0.005);
    }

    #[test]
    fn touching_corners_close_all_curves() {
        let picture = RgbaImage::from_fn(6, 6, |x, y| {
            Rgba([0, 0, 0, if (x / 3 + y / 3) % 2 == 0 { 255 } else { 0 }])
        });
        let shape = Shape::from_picture(&picture).expect("there is a silhouette");
        assert_eq!(shape.curves.len(), 2);
        assert!((area(&shape) - 0.5).abs() < 0.03);
    }

    #[test]
    fn strokes_follow_the_outline() {
        let shape = disc();
        let (size, border, width) = (60, 5, 4.0);
        let side = size + 2 * border;
        let stroke = shape.stroke(size, border, width);
        let expected = TAU * 30.0 * width;
        assert!((stroke.iter().sum::<f32>() - expected).abs() < 0.03 * expected);
        assert_eq!(stroke[side / 2 * side + side / 2], 0.0);
        assert_eq!(stroke[side / 2 * side + border], 1.0);
    }

    #[test]
    fn visible_shares_need_enough_anchors() {
        let shape = disc();
        assert_eq!(shape.visible_share(Size::regular(3)), None);
        let share = shape
            .visible_share(Size::regular(8))
            .expect("most anchors are visible");
        assert!((0.72..0.785).contains(&share), "{share}");
    }

    #[cfg(feature = "icons")]
    #[test]
    fn icons_are_found_by_name() {
        let heart = Shape::from_icon("heart").expect("a known icon");
        assert_eq!(Shape::from_icon("fa-Heart"), Ok(heart.clone()));
        assert!((0.55..0.85).contains(&area(&heart)));
        assert!(Shape::from_icon("circle-notch").is_ok_and(|shape| area(&shape) < 0.5));
        let name = "no such icon".to_owned();
        assert_eq!(
            Shape::from_icon(&name),
            Err(QoolrError::UnknownIcon { name })
        );
        assert!(
            Shape::icon_names()
                .binary_search(&"heart".to_owned())
                .is_ok()
        );
    }
}
