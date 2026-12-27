//! Successively halved copies of a photo.

use std::borrow::Cow;

use crate::parallel::prelude::*;
use image::{DynamicImage, RgbImage};

use crate::detect::{GRAIN, Gray};

/// Copies narrower than this show even the smallest symbol with modules too small to find.
const MIN_SIDE: u32 = 40;

/// The photo at full, half, quarter, ... resolution.
pub(crate) fn halvings(photo: &DynamicImage) -> Vec<Cow<'_, RgbImage>> {
    let full = photo.as_rgb8().map(Cow::Borrowed);
    let mut levels = vec![full.unwrap_or_else(|| Cow::Owned(photo.to_rgb8()))];
    while let Some(last) = levels.last()
        && last.width().min(last.height()) / 2 >= MIN_SIDE
    {
        levels.push(Cow::Owned(halve(last)));
    }
    levels
}

/// Averages 2x2 pixel blocks; an odd last row or column is dropped.
#[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
fn halve(image: &RgbImage) -> RgbImage {
    let (width, height) = (image.width() / 2, image.height() / 2);
    let source_stride = image.width() as usize * 3;
    let stride = width as usize * 3;
    let source = image.as_raw();
    let mut pixels = vec![0_u8; stride * height as usize];
    pixels
        .par_chunks_exact_mut(stride)
        .enumerate()
        .with_min_len(GRAIN.div_ceil(stride))
        .for_each_init(
            || vec![0_u16; 2 * stride],
            |sums, (y, row)| {
                let upper = &source[2 * y * source_stride..][..2 * stride];
                let lower = &source[(2 * y + 1) * source_stride..][..2 * stride];
                for ((sum, a), b) in sums.iter_mut().zip(upper).zip(lower) {
                    *sum = u16::from(*a) + u16::from(*b);
                }
                let pairs = sums.as_chunks::<6>().0;
                for (pixel, pair) in row.as_chunks_mut::<3>().0.iter_mut().zip(pairs) {
                    *pixel = [0, 1, 2]
                        .map(|channel| ((pair[channel] + pair[channel + 3] + 2) >> 2) as u8);
                }
            },
        );
    RgbImage::from_raw(width, height, pixels).expect("the buffer matches the halved size")
}

/// Twice as large copy with linear interpolation, in which patterns become large enough for
/// the detector.
#[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
pub(crate) fn doubled(gray: &Gray) -> Gray {
    let (width, height) = (gray.width, gray.height);
    Gray::new((2 * width, 2 * height), |y, line| {
        // The nearer source row or column has three times the weight of the other one, and
        // the outermost pixels continue beyond the edges.
        let (near, far) = (
            gray.around(y / 2, 0),
            gray.around(y / 2, 2 * (y as isize % 2) - 1),
        );
        let blend = |near: u8, far: u8| 3 * u16::from(near) + u16::from(far);
        for (x, pair) in line.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let [left, middle, right] = [x, x + 1, x + 2].map(|x| blend(near[x], far[x]));
            *pair = [left, right].map(|other| ((3 * middle + other + 8) >> 4) as u8);
        }
    })
}

/// Slightly blurred copy, in which the gaps between separately drawn modules close.
#[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
pub(crate) fn smoothed(gray: &Gray) -> Gray {
    Gray::new((gray.width, gray.height), |y, line| {
        let [above, middle, below] = [-1, 0, 1].map(|offset| gray.around(y, offset));
        let column =
            |x: usize| u16::from(above[x]) + 2 * u16::from(middle[x]) + u16::from(below[x]);
        for (x, pixel) in line.iter_mut().enumerate() {
            *pixel = ((column(x) + 2 * column(x + 1) + column(x + 2) + 8) >> 4) as u8;
        }
    })
}

/// Luma with doubled green weight, matching the Bayer sensor's sampling density.
#[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
pub(crate) fn luma(image: &RgbImage) -> Gray {
    let (width, height) = (image.width() as usize, image.height() as usize);
    let pixels = image.as_raw().as_chunks::<3>().0;
    Gray::new((width, height), |y, line| {
        for (luma, &[r, g, b]) in line.iter_mut().zip(&pixels[y * width..]) {
            *luma = ((u16::from(r) + 2 * u16::from(g) + u16::from(b) + 2) >> 2) as u8;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    #[test]
    fn doubling_interpolates_and_keeps_the_edges() {
        let gray = Gray::new((2, 1), |_, line| line.copy_from_slice(&[0, 160]));
        let double = doubled(&gray);
        assert_eq!((double.width, double.height), (4, 2));
        for y in 0..2 {
            assert_eq!(double.around(y, 0), [0, 0, 40, 120, 160, 160]);
        }
    }

    #[test]
    fn smoothing_spreads_a_dot() {
        let gray = Gray::new((4, 3), |y, line| line[1] = if y == 1 { 160 } else { 0 });
        let smooth = smoothed(&gray);
        for (y, row) in [[10, 20, 10, 0], [20, 40, 20, 0], [10, 20, 10, 0]]
            .iter()
            .enumerate()
        {
            assert_eq!(smooth.around(y, 0)[1..5], *row);
        }
    }

    #[test]
    fn halving_averages_blocks() {
        let image = RgbImage::from_fn(130, 129, |x, y| {
            Rgb([(x % 2 * 100) as u8, (y % 2 * 40) as u8, 9])
        });
        let photo = image.into();
        let levels = halvings(&photo);
        assert!(matches!(levels[0], Cow::Borrowed(_)));
        assert_eq!(levels.len(), 2);
        assert_eq!(levels[1].dimensions(), (65, 64));
        assert_eq!(levels[1].get_pixel(10, 10).0, [50, 20, 9]);
    }
}
