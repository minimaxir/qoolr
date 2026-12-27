//! Pages with several symbols, and bent paper.

use super::camera::Rng;
use image::{Rgb, RgbImage, imageops};

const DESK: Rgb<u8> = Rgb([160; 3]);

/// Pastes `source` onto `page` with its center at `(x, y)`, turned by `angle` degrees.
pub(crate) fn paste(page: &mut RgbImage, source: &RgbImage, (x, y): (f32, f32), angle: f32) {
    let (sin, cos) = angle.to_radians().sin_cos();
    let (width, height) = (source.width() as f32, source.height() as f32);
    for (column, row, pixel) in page.enumerate_pixels_mut() {
        let (across, down) = (column as f32 + 0.5 - x, row as f32 + 0.5 - y);
        let u = across * cos + down * sin + width / 2.0;
        let v = down * cos - across * sin + height / 2.0;
        if (0.0..width).contains(&u) && (0.0..height).contains(&v) {
            *pixel = *source.get_pixel(u as u32, v as u32);
        }
    }
}

/// Reshapes `source` as seen from above. `flatten` maps the view to the flat paper, both
/// with coordinates from -1 to 1.
pub(crate) fn bend(source: &RgbImage, flatten: impl Fn(f32, f32) -> (f32, f32)) -> RgbImage {
    let (width, height) = source.dimensions();
    let unit = |pixel: u32, size: u32| (pixel as f32 + 0.5) / size as f32 * 2.0 - 1.0;
    RgbImage::from_fn(width, height, |x, y| {
        let (u, v) = flatten(unit(x, width), unit(y, height));
        if u.abs() >= 1.0 || v.abs() >= 1.0 {
            return DESK;
        }
        let pixel = |position: f32, size: u32| {
            ((position + 1.0) / 2.0 * size as f32).min(size as f32 - 1.0) as u32
        };
        *source.get_pixel(pixel(u, width), pixel(v, height))
    })
}

/// Lays `symbols` of equal size out in rows, `gap` pixels apart.
pub(crate) fn sheet(symbols: &[RgbImage], columns: usize, gap: u32) -> RgbImage {
    let side = symbols[0].width();
    let rows = symbols.len().div_ceil(columns) as u32;
    let length = |count: u32| count * (side + gap) + gap;
    let mut page = RgbImage::from_pixel(length(columns as u32), length(rows), Rgb([235; 3]));
    for (index, symbol) in symbols.iter().enumerate() {
        let at = |position: usize| i64::from(gap + position as u32 * (side + gap));
        imageops::replace(&mut page, symbol, at(index % columns), at(index / columns));
    }
    page
}

/// A scene of squares with stripes, checkerboards, waves, speckle and shades, all of which
/// have more contrast than a photographed symbol.
pub(crate) fn busy_scene(width: u32, height: u32, seed: u64) -> RgbImage {
    const SQUARE: u32 = 160;
    let mut rng = Rng::new(seed);
    let (pitch, green, blue) = (
        rng.range(0.05, 0.35),
        rng.range(0.6, 1.0),
        rng.range(0.5, 1.0),
    );
    RgbImage::from_fn(width, height, |x, y| {
        let (across, down) = (x as f32, y as f32);
        let level = match (x / SQUARE + y / SQUARE * 7) % 5 {
            0 => 120.0 + 80.0 * (across * pitch).sin(),
            1 if (x / 9 + y / 9) % 2 == 0 => 40.0,
            1 => 210.0,
            2 => 130.0 + 60.0 * (across * 0.01).sin() * (down * 0.013).cos(),
            3 if rng.next_u64().is_multiple_of(4) => 30.0,
            3 => 235.0,
            _ => 100.0 + 0.05 * down,
        };
        let level = level + 3.0 * rng.normal();
        Rgb([level, level * green, level * blue].map(|value| value as u8))
    })
}
