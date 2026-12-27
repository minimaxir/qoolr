//! Statistical proof that a pattern of modules is a symbol.
//!
//! The pilots' labels are known in advance but not their colors. If equal labels share a
//! color more than chance allows, the assumed position is right. The strength of that
//! proof is the logarithm of its probability by chance, so it can be weighed against the
//! number of positions that were tried.

use image::RgbImage;

use crate::geometry::{Point, Raster};
use crate::layout::{MAX_BITS, MAX_COLORS};
use crate::linear::{larger, ln};
use crate::sample::interpolate;

/// Modules on each side that define the local brightness and contrast.
const SURROUNDINGS: usize = 6;
/// Fewest pilots that prove anything.
const MIN_PILOTS: f32 = 24.0;
/// Share of every direct neighbor subtracted from a module to undo blur.
const SHARPENING: f32 = 0.1;

/// Colors of a grid of modules, with uneven lighting and some blur removed.
#[derive(Debug, Clone, Default)]
pub(crate) struct Mosaic {
    pub(crate) columns: usize,
    /// Row-major red, green, blue and one; all zero outside the photo. One more zero stands
    /// for everything beyond.
    colors: Vec<[f32; 4]>,
    /// Number of independent color channels.
    channels: f32,
}

impl Mosaic {
    /// Reads `columns` by `rows` modules, whose centers are the points of `raster`, except
    /// those for which `is_open(column, row)` is false.
    pub(crate) fn new(
        image: &RgbImage,
        (columns, rows): (usize, usize),
        raster: &Raster,
        is_open: impl Fn(usize, usize) -> bool,
    ) -> Self {
        let limits = (image.width() as f32 - 1.0, image.height() as f32 - 1.0);
        let mut colors = Vec::with_capacity(columns * rows + 1);
        for row in 0..rows {
            colors.extend(
                raster
                    .row(row)
                    .into_iter()
                    .enumerate()
                    .map(|(column, center)| {
                        let pixel = center.minus(Point::new(0.5, 0.5));
                        let is_inside = (0.0..=limits.0).contains(&pixel.x)
                            && (0.0..=limits.1).contains(&pixel.y);
                        if is_inside && is_open(column, row) {
                            let [r, g, b] = interpolate(image, pixel);
                            [r, g, b, 1.0]
                        } else {
                            [0.0; 4]
                        }
                    }),
            );
        }
        let mut mosaic = Self {
            columns,
            colors,
            channels: 1.0,
        };
        mosaic.sharpen();
        mosaic.level();
        mosaic.channels = mosaic.independent_channels();
        mosaic.colors.push([0.0; 4]);
        mosaic
    }

    /// Row-major red, green, blue and one; all zero outside the photo.
    pub(crate) fn colors(&self) -> &[[f32; 4]] {
        &self.colors[..self.colors.len() - 1]
    }

    /// Subtracts what the direct neighbors spill into each module.
    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    fn sharpen(&mut self) {
        let columns = self.columns;
        let outside = vec![[0.0; 4]; columns];
        // Lines before they were sharpened.
        let (mut above, mut own) = (outside.clone(), outside.clone());
        let mut rest = &mut self.colors[..];
        while let Some((line, others)) = rest.split_at_mut_checked(columns) {
            own.copy_from_slice(line);
            let below = others.get(..columns).unwrap_or(&outside);
            for (column, color) in line.iter_mut().enumerate() {
                let left = own[column.saturating_sub(1)];
                let right = own[(column + 1).min(columns - 1)];
                // Modules outside the photo are all zero, so they do not count.
                let near: [f32; 4] = std::array::from_fn(|channel| {
                    left[channel] + right[channel] + above[column][channel] + below[column][channel]
                });
                let share = SHARPENING * color[3];
                *color = std::array::from_fn(|channel| {
                    color[channel] + share * (near[3] * color[channel] - near[channel])
                });
            }
            std::mem::swap(&mut above, &mut own);
            rest = others;
        }
    }

    /// Expresses every color relative to the mean and spread of its surroundings.
    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    fn level(&mut self) {
        /// Lines that still count after they were leveled.
        const KEPT: usize = SURROUNDINGS + 1;
        let columns = self.columns;
        let rows = self.colors.len() / columns;
        // Sums over the surrounding rows of every column.
        let mut sums = vec![[0.0; MOMENTS]; columns];
        let mut kept = vec![[0.0; 4]; KEPT * columns];
        for row in 0..rows {
            let place = row % KEPT * columns;
            for (line, sign) in slide(row, rows) {
                let line = if line < row {
                    &kept[place..][..columns]
                } else {
                    &self.colors[line * columns..][..columns]
                };
                for (sum, color) in sums.iter_mut().zip(line) {
                    add_moments(sum, &moments(color), sign);
                }
            }
            let line = &mut self.colors[row * columns..][..columns];
            kept[place..][..columns].copy_from_slice(line);
            let mut area = [0.0; MOMENTS];
            for (column, color) in line.iter_mut().enumerate() {
                for (column, sign) in slide(column, columns) {
                    add_moments(&mut area, &sums[column], sign);
                }
                if color[3] > 0.0 {
                    *color = relative(color, &area);
                }
            }
        }
    }

    /// Between one, if all channels change together, and three.
    fn independent_channels(&self) -> f32 {
        let mut covariance = [[0.0_f32; 3]; 3];
        for color in &self.colors {
            for (line, value) in covariance.iter_mut().zip(color) {
                for (cell, other) in line.iter_mut().zip(color) {
                    *cell += value * other;
                }
            }
        }
        let trace = covariance[0][0] + covariance[1][1] + covariance[2][2];
        let squares = covariance
            .iter()
            .flatten()
            .map(|cell| cell * cell)
            .sum::<f32>();
        if squares > 0.0 {
            trace * trace / squares
        } else {
            1.0
        }
    }

    /// Adds the color of module `index`, where a pilot with a `label` below [`MAX_COLORS`]
    /// should be, to `tally`. Adds nothing if there is no such module.
    pub(crate) fn count(&self, label: usize, index: usize, tally: &mut Tally) {
        // Clamping avoids a jump that is hard to predict.
        let index = index.min(self.colors.len() - 1);
        tally.add(label, &self.colors[index]);
    }

    /// Does the same for all of the `pilots`, given by label and index.
    pub(crate) fn tally(&self, pilots: impl Iterator<Item = (usize, usize)>) -> Tally {
        let mut tally = Tally::default();
        let colors = &self.colors[..];
        pilots.for_each(|(label, index)| tally.add(label, &colors[index.min(colors.len() - 1)]));
        tally
    }
}

/// Sum of the squared channels.
fn power(color: &[f32; 4]) -> f32 {
    color[0] * color[0] + color[1] * color[1] + color[2] * color[2]
}

/// Channel sums, count and total power of some colors, and a zero.
const MOMENTS: usize = 6;

fn moments(color: &[f32; 4]) -> [f64; MOMENTS] {
    let [r, g, b, one] = color.map(f64::from);
    [r, g, b, one, r * r + g * g + b * b, 0.0]
}

fn add_moments(sum: &mut [f64; MOMENTS], other: &[f64; MOMENTS], sign: f64) {
    for (sum, other) in sum.iter_mut().zip(other) {
        *sum += sign * other;
    }
}

/// `color` relative to the mean and spread of an area with the given moments.
fn relative(color: &[f32; 4], area: &[f64; MOMENTS]) -> [f32; 4] {
    let mean = [0, 1, 2].map(|channel| area[channel] / area[3]);
    let power = area[4] / area[3] - mean.iter().map(|value| value * value).sum::<f64>();
    let scale = 1.0 / power.max(1e-6).sqrt();
    let level = |channel: usize| ((f64::from(color[channel]) - mean[channel]) * scale) as f32;
    [level(0), level(1), level(2), color[3]]
}

/// Lines, out of `count`, that enter (1) or leave (-1) the surroundings of a place when it
/// moves on to `place`.
fn slide(place: usize, count: usize) -> impl Iterator<Item = (usize, f64)> {
    let first = if place == 0 { 0 } else { place + SURROUNDINGS };
    let entering = first..(place + SURROUNDINGS + 1).min(count);
    let leaving = place.checked_sub(SURROUNDINGS + 1);
    entering
        .map(|line| (line, 1.0))
        .chain(leaving.map(|line| (line, -1.0)))
}

/// Colors seen for every pilot label.
#[derive(Debug, Clone, Default)]
pub(crate) struct Tally {
    /// Sum of the channels and number of pilots.
    sums: [[f32; 4]; MAX_COLORS],
    /// Sums of the squared channels.
    squares: [f32; 4],
}

/// Labels that are handled together.
const LANES: usize = 4;

/// Parts of the number of labels that occur, and of the power of their mean colors times how
/// often they do.
///
/// Afterwards labels that differ only in the highest bit are one. `lines` holds the sums of every
/// channel for `LABELS` labels, and zeros for all others.
// Inlined into its caller, this would not be vectorized.
#[inline(never)]
#[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
fn split_powers<const LABELS: usize>(lines: &mut [[f32; MAX_COLORS]; 4]) -> [[f32; LANES]; 2] {
    let (mut used, mut powers) = ([0.0; LANES], [0.0; LANES]);
    let [r, g, b, counts] = lines.each_ref().map(|line| line.as_chunks::<LANES>().0);
    for group in 0..LABELS.div_ceil(LANES) {
        let [r, g, b, count] = [r, g, b, counts].map(|line| &line[group]);
        let power: [f32; LANES] = std::array::from_fn(|n| r[n] * r[n] + g[n] * g[n] + b[n] * b[n]);
        let share: [f32; LANES] = std::array::from_fn(|n| power[n] / larger(count[n], 1.0));
        powers = std::array::from_fn(|n| powers[n] + share[n]);
        used = std::array::from_fn(|n| used[n] + if count[n] > 0.0 { 1.0 } else { 0.0 });
    }
    for line in lines {
        let (kept, merged) = line[..LABELS].split_at_mut(LABELS / 2);
        for (sum, other) in kept.iter_mut().zip(merged) {
            *sum += std::mem::take(other);
        }
    }
    [used, powers]
}

impl Tally {
    /// Adds everything in `other`.
    pub(crate) fn include(&mut self, other: &Self) {
        for (sum, other) in self.sums.iter_mut().zip(&other.sums) {
            accumulate(sum, other);
        }
        accumulate(&mut self.squares, &other.squares);
    }

    fn add(&mut self, label: usize, color: &[f32; 4]) {
        accumulate(&mut self.sums[label % MAX_COLORS], color);
        accumulate(&mut self.squares, &color.map(|value| value * value));
    }

    /// Bounds on the improbability, in nats, that labels with 0 to [`MAX_BITS`] bits
    /// separate the colors in `mosaic` this well by chance.
    ///
    /// Under the null hypothesis the share of variance that the labels explain follows a
    /// beta distribution; a Chernoff bound on its tail needs no special functions.
    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    pub(crate) fn nats(&self, mosaic: &Mosaic) -> [f32; MAX_BITS + 1] {
        let mut nats = [0.0; MAX_BITS + 1];
        let mut total = [0.0; 4];
        for sum in &self.sums {
            accumulate(&mut total, sum);
        }
        let count = total[3];
        let mean_power = power(&total) / count.max(1.0);
        let [r, g, b, _] = self.squares;
        let scatter = r + g + b - mean_power;
        if scatter <= 1e-6 || count < MIN_PILOTS {
            return nats;
        }
        // One line for each channel suits vector registers.
        let mut lines =
            std::array::from_fn(|channel| std::array::from_fn(|label| self.sums[label][channel]));
        let mut levels = [
            split_powers::<{ MAX_COLORS }>(&mut lines),
            split_powers::<{ MAX_COLORS / 2 }>(&mut lines),
            split_powers::<{ MAX_COLORS / 4 }>(&mut lines),
            split_powers::<{ MAX_COLORS / 8 }>(&mut lines),
        ];
        levels.reverse();
        let [used, power] = [0, 1].map(|part| levels.map(|level| level[part].iter().sum::<f32>()));
        // Share of the variance that chance and that the labels explain.
        let expected = used.map(|used| (used - 1.0) / (count - 1.0));
        let explained = power.map(|power| ((power - mean_power) / scatter).min(0.999));
        let scale = 0.5 * mosaic.channels * (count - 1.0);
        for (level, nats) in nats[1..].iter_mut().enumerate() {
            let (used, expected, explained) = (used[level], expected[level], explained[level]);
            let surprise = expected * ln(expected / explained)
                + (1.0 - expected) * ln((1.0 - expected) / (1.0 - explained));
            let is_meaningful = (used >= 2.0) & (count >= used + 2.0) & (explained > expected);
            *nats = if is_meaningful { scale * surprise } else { 0.0 };
        }
        nats
    }
}

fn accumulate(sum: &mut [f32; 4], other: &[f32; 4]) {
    // Reading everything before writing lets the compiler use a vector register.
    *sum = std::array::from_fn(|channel| sum[channel] + other[channel]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::{Sheet, Steps};

    /// Evidence for every number of bits when 16 labels take turns.
    fn nats(count: usize, color: impl Fn(usize, u64) -> [f32; 3]) -> [f32; MAX_BITS + 1] {
        let colors = (0..count)
            .map(|index| {
                let noise = crate::hash::mix(&[index as u64, count as u64]);
                let [r, g, b] = color(index % MAX_COLORS, noise);
                [r, g, b, 1.0]
            })
            .chain([[0.0; 4]])
            .collect::<Vec<_>>();
        let mosaic = Mosaic {
            columns: count,
            colors,
            channels: 1.0,
        };
        // One beyond the last module counts for nothing.
        let pilots = (0..=count).map(|index| (index % MAX_COLORS, index));
        mosaic.tally(pilots).nats(&mosaic)
    }

    #[test]
    fn unrelated_colors_prove_nothing() {
        for count in [30, 100, 400, 2000] {
            let nats = nats(count, |_, noise| [(noise % 256) as f32 / 256.0; 3]);
            assert!(nats.iter().all(|&nats| nats < 8.0), "{count}: {nats:?}");
        }
    }

    #[test]
    fn noisy_but_related_colors_are_convincing() {
        let noisy = nats(100, |label, noise| {
            let level = (label % 4) as f32 + (noise % 128) as f32 / 80.0;
            [level, level, 1.0]
        });
        assert!(noisy[2] > 30.0 && noisy[2] > noisy[4], "{noisy:?}");
        assert_eq!(nats(100, |_, _| [0.5; 3]), [0.0; MAX_BITS + 1]);
    }

    #[test]
    fn labels_merge_by_their_highest_bit() {
        let mut lines = [
            [1.0; MAX_COLORS],
            [0.0; MAX_COLORS],
            [2.0; MAX_COLORS],
            [2.0; MAX_COLORS],
        ];
        lines.iter_mut().for_each(|line| line[5] = 0.0);
        let sum = |[used, powers]: [[f32; LANES]; 2]| {
            (used.iter().sum::<f32>(), powers.iter().sum::<f32>())
        };
        assert_eq!(sum(split_powers::<16>(&mut lines)), (15.0, 37.5));
        assert_eq!(lines[3][..8], [4.0, 4.0, 4.0, 4.0, 4.0, 2.0, 4.0, 4.0]);
        assert_eq!(lines[3][8..], [0.0; 8]);
        assert_eq!(sum(split_powers::<8>(&mut lines)), (8.0, 37.5));
        split_powers::<4>(&mut lines);
        assert_eq!(sum(split_powers::<2>(&mut lines)), (2.0, 37.5));
        assert_eq!(lines[3][0], 30.0);
    }

    #[test]
    fn leveling_removes_shadows_and_missing_modules_stay_empty() {
        let image = RgbImage::from_fn(60, 40, |x, y| {
            let light = if x < 30 { 1 } else { 4 };
            image::Rgb([((x / 2 + y / 2) % 2 * 40 + 20) as u8 * light; 3])
        });
        let sheet = Sheet {
            columns: 4,
            rows: 4,
            density: 1.0,
        };
        let steps = |count: usize| Steps {
            first: 0.0,
            step: 1.0,
            count,
        };
        let raster = Raster::new(
            &[[2.0, 0.0, 1.0], [0.0, 2.0, 1.0], [0.0, 0.0, 1.0]],
            sheet,
            vec![Point::default(); 16],
            (steps(30), steps(22)),
        );
        let mosaic = Mosaic::new(&image, (30, 22), &raster, |column, _| column != 29);
        assert!((mosaic.channels - 1.0).abs() < 1e-3);
        let spread = |column: usize| {
            (mosaic.colors[10 * 30 + column][0] - mosaic.colors[10 * 30 + column + 1][0]).abs()
        };
        assert!((spread(4) - spread(24)).abs() < 0.1 * spread(4));
        assert_eq!(mosaic.colors[21 * 30 + 3], [0.0; 4]);
        assert_eq!(mosaic.colors[10 * 30 + 29], [0.0; 4]);
    }
}
