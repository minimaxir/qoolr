//! Reads a located symbol into lighting-corrected samples on its own grid.

use std::collections::HashSet;
use std::ops::Range;
use std::sync::LazyLock;

use crate::parallel::prelude::*;
use image::RgbImage;

use crate::geometry::{Point, Steps, median};
use crate::layout::{ANCHOR, Format};
use crate::linear::{AreaSums, to_light};
use crate::locate::Placement;

/// Samples per module along each axis.
const DENSITY: usize = 2;
/// Extra samples kept on every side of the symbol for the equalizer's window.
pub(crate) const PADDING: usize = 2;
/// Contrast of an anchor, relative to the typical one, below which it is ignored.
const MIN_GAIN: f32 = 0.35;
/// Contrast of a channel, relative to the strongest one, below which it cannot show how
/// bright the light is.
const MIN_CHANNEL_CONTRAST: f32 = 0.5;

/// Modules per side of the smallest area that can be told to be plain.
const BLANK_SIDE: usize = 4;
/// Largest variance of the colors in a plain area, relative to the whole symbol.
const MAX_BLANK_VARIANCE: f64 = 0.02;
/// Largest squared distance to the color of a plain area at which a module next to it
/// belongs to it, relative to the same variance.
const MAX_BLANK_DISTANCE: f64 = 0.1;

/// Hidden neighbors, out of 8, of a module that stands alone in a plain area.
const MIN_HIDDEN_NEIGHBORS: usize = 6;
/// Fewest modules of a plain area for each one that stands alone in it. In a flat part of a
/// picture there are more, because pilots and random bits interrupt it.
const MODULES_PER_ISLAND: usize = 80;

/// Light in the scale the filter works in, for each 8-bit value. Blur can only be undone
/// exactly in linear light, but noise is more even in its square root. This is in between.
static BRIGHTNESS: LazyLock<[f32; 256]> =
    LazyLock::new(|| std::array::from_fn(|value| to_light(value as f32).powf(0.75)));

/// Half-module samples of a symbol with uneven lighting removed.
#[derive(Debug, Clone)]
pub(crate) struct Field {
    stride: usize,
    samples: Vec<[f32; 3]>,
    /// Modules inside the photo that show more than a plain area, row-major.
    pub(crate) visible: Vec<bool>,
}

impl Field {
    /// Samples the symbol at `placement` from `image`.
    pub(crate) fn new(image: &RgbImage, placement: &Placement, side: usize) -> Self {
        let stride = DENSITY * side + 2 * PADDING;
        let limits = (image.width() as f32 - 1.0, image.height() as f32 - 1.0);
        let raster = placement.raster(Steps {
            first: (0.5 - PADDING as f32) / DENSITY as f32,
            step: 1.0 / DENSITY as f32,
            count: stride,
        });
        let mut samples = vec![[0.0_f32; 3]; stride * stride];
        let mut inside = vec![false; stride * stride];
        samples
            .par_chunks_exact_mut(stride)
            .zip(inside.par_chunks_exact_mut(stride))
            .enumerate()
            .for_each(|(row, (line, inside))| {
                let points = raster.row(row).into_iter();
                for ((sample, inside), point) in line.iter_mut().zip(inside).zip(points) {
                    let pixel = point.minus(Point::new(0.5, 0.5));
                    *inside = pixel.x >= 0.0
                        && pixel.y >= 0.0
                        && pixel.x <= limits.0
                        && pixel.y <= limits.1;
                    // Nothing can be seen beyond the horizon.
                    if !pixel.x.is_nan() {
                        *sample = interpolate(image, pixel);
                    }
                }
            });
        let visible = (0..side * side)
            .map(|index| {
                let corner =
                    (index / side * DENSITY + PADDING) * stride + index % side * DENSITY + PADDING;
                inside[corner] && inside[corner + stride + 1]
            })
            .collect();
        let mut field = Self {
            stride,
            samples,
            visible,
        };
        field.hide_blanks(side);
        field.correct_lighting(placement.format);
        field
    }

    fn hide_blanks(&mut self, side: usize) {
        let mut visible = std::mem::take(&mut self.visible);
        hide_plain_areas(&mut visible, side, |row, column| {
            self.module_color(row, column)
        });
        self.visible = visible;
    }

    /// Copies the `window x window` samples around module `(row, column)` into `output`.
    pub(crate) fn window(&self, row: usize, column: usize, output: &mut [[f32; 3]]) {
        const WINDOW: usize = Field::WINDOW;
        for (offset, line) in output.as_chunks_mut::<WINDOW>().0.iter_mut().enumerate() {
            let start = (row * DENSITY + offset) * self.stride + column * DENSITY;
            line.copy_from_slice(&self.samples[start..start + WINDOW]);
        }
    }

    /// Samples per axis seen by the equalizer: the module plus one more on each side.
    pub(crate) const WINDOW: usize = DENSITY + 2 * PADDING;

    /// Mean of the four middle samples of a module.
    pub(crate) fn module_color(&self, row: usize, column: usize) -> [f32; 3] {
        let corner = (row * DENSITY + PADDING) * self.stride + column * DENSITY + PADDING;
        self.square_mean(corner)
    }

    /// Mean of the 2x2 samples whose first one is at `corner`.
    fn square_mean(&self, corner: usize) -> [f32; 3] {
        let cells = [
            corner,
            corner + 1,
            corner + self.stride,
            corner + self.stride + 1,
        ];
        std::array::from_fn(|channel| {
            cells
                .iter()
                .map(|&cell| self.samples[cell][channel])
                .sum::<f32>()
                / 4.0
        })
    }

    /// Divides out lighting using the dark and light quadrants of every anchor.
    ///
    /// Works for any two anchor colors, because only changes relative to the typical
    /// anchor matter.
    fn correct_lighting(&mut self, format: Format) {
        let (tiles, pitch) = (format.size.tiles, format.size.pitch.modules());
        let per_side = tiles + 1;
        let anchors = (0..per_side * per_side)
            .map(|index| self.anchor_colors(format, index / per_side, index % per_side))
            .collect::<Vec<_>>();
        let side = format.size.side();
        let is_shown = (0..per_side * per_side)
            .map(|index| {
                let corner = (index / per_side * side + index % per_side) * pitch;
                let mut lines =
                    (0..ANCHOR).map(|row| &self.visible[corner + row * side..][..ANCHOR]);
                lines.all(|line| !line.contains(&false))
            })
            .collect::<Vec<_>>();
        let is_any_shown = is_shown.contains(&true);
        let typical: [f32; 3] = std::array::from_fn(|channel| {
            let mut spans = anchors
                .iter()
                .zip(&is_shown)
                .filter(|(_, is_shown)| **is_shown || !is_any_shown)
                .map(|((_, span), _)| span[channel])
                .collect::<Vec<_>>();
            spans.sort_unstable_by(f32::total_cmp);
            // Covered anchors have small spans; negatives have negative ones.
            let (low, high) = (spans[spans.len() / 4], spans[spans.len() * 3 / 4]);
            if low.abs() > high.abs() { low } else { high }
        });
        let strongest = typical.iter().map(|span| span.abs()).fold(1e-3, f32::max);
        let is_dependable = typical.map(|span| span.abs() >= MIN_CHANNEL_CONTRAST * strongest);
        let mut usable = Vec::with_capacity(anchors.len());
        let mut lights = Vec::with_capacity(anchors.len());
        for (&(dark, span), is_shown) in anchors.iter().zip(is_shown) {
            let mut gain = [f32::NAN; 3];
            let (mut sum, mut count, mut smallest) = (0.0, 0.0, f32::INFINITY);
            for channel in (0..3).filter(|&channel| is_dependable[channel]) {
                gain[channel] = span[channel] / typical[channel];
                sum += gain[channel];
                count += 1.0;
                smallest = smallest.min(gain[channel]);
            }
            let gain = gain.map(|gain| if gain.is_nan() { sum / count } else { gain });
            usable.push(is_shown && smallest > MIN_GAIN && smallest.is_finite());
            lights.push(Light { dark, gain });
        }
        spread_to_unusable(&mut lights, &mut usable, per_side);
        let lights = smoothed(&lights, per_side);

        let stride = self.stride;
        let place = |index: usize| {
            let module = (index as f32 - PADDING as f32 + 0.5) / DENSITY as f32;
            let lattice = ((module - ANCHOR as f32 / 2.0) / pitch as f32).clamp(0.0, tiles as f32);
            let cell = (lattice as usize).min(tiles - 1);
            (cell, lattice - cell as f32)
        };
        self.samples
            .par_chunks_exact_mut(stride)
            .enumerate()
            .for_each(|(row, line)| {
                let (cell_row, down) = place(row);
                for (column, sample) in line.iter_mut().enumerate() {
                    let (cell_column, across) = place(column);
                    let corner = cell_row * per_side + cell_column;
                    let upper = lights[corner].blend(&lights[corner + 1], across);
                    let lower =
                        lights[corner + per_side].blend(&lights[corner + per_side + 1], across);
                    let light = upper.blend(&lower, down);
                    for channel in 0..3 {
                        let gain = light.gain[channel].max(0.05) * strongest;
                        sample[channel] = (sample[channel] - light.dark[channel]) / gain;
                    }
                }
            });
    }

    /// Dark color of one anchor, and the difference from its dark to its light color.
    fn anchor_colors(&self, format: Format, row: usize, column: usize) -> ([f32; 3], [f32; 3]) {
        let tile = format.size.pitch.modules() * DENSITY;
        let origin = (row * tile + PADDING) * self.stride + column * tile + PADDING;
        let diagonal = |first: (usize, usize), second: (usize, usize)| -> [f32; 3] {
            let [a, b] = [first, second].map(|(down, across)| {
                let half = ANCHOR / 2 * DENSITY;
                self.square_mean(origin + (down * half + 1) * self.stride + across * half + 1)
            });
            std::array::from_fn(|channel| (a[channel] + b[channel]) / 2.0)
        };
        let main = diagonal((0, 0), (1, 1));
        let anti = diagonal((0, 1), (1, 0));
        let (dark, light) = if format.anchor_sign(row, column) {
            (main, anti)
        } else {
            (anti, main)
        };
        (dark, std::array::from_fn(|c| light[c] - dark[c]))
    }
}

/// Marks plain areas and the modules at their edges as invisible.
///
/// The scrambler leaves no such areas in a symbol, so they cover it or lie outside of
/// its outline, and their known modules would teach a filter wrong colors.
///
/// # Arguments
///
/// * `visible` - Whether each module can be seen, row by row, changed in place.
/// * `side` - Modules per side.
/// * `color` - Color of the module in a row and column.
pub(crate) fn hide_plain_areas(
    visible: &mut [bool],
    side: usize,
    color: impl Fn(usize, usize) -> [f32; 3],
) {
    let sums = AreaSums::new((side, side), |column, row| {
        let [r, g, b] = color(row, column).map(f64::from);
        [r, g, b, r * r + g * g + b * b, 1.0]
    });
    let statistics = |columns: Range<usize>, rows: Range<usize>| {
        let [r, g, b, squares, count] = sums.within(columns, rows);
        let mean = [r, g, b].map(|sum| sum / count);
        let power = mean.iter().map(|value| value * value).sum::<f64>();
        (mean, squares / count - power)
    };
    let (_, typical) = statistics(0..side, 0..side);
    // Hidden modules whose neighbors are still to be looked at, with the area's color.
    let mut edge = Vec::new();
    for row in 0..=side - BLANK_SIDE {
        for column in 0..=side - BLANK_SIDE {
            let (rows, columns) = (row..row + BLANK_SIDE, column..column + BLANK_SIDE);
            let (mean, variance) = statistics(columns.clone(), rows.clone());
            if variance < MAX_BLANK_VARIANCE * typical {
                let modules = rows.flat_map(|row| columns.clone().map(move |column| (row, column)));
                edge.extend(
                    modules
                        .filter(|(row, column)| std::mem::take(&mut visible[row * side + column]))
                        .map(|module| (module, mean)),
                );
            }
        }
    }
    let mut hidden = Vec::new();
    // Squares do not fill rounded areas, but leave less than their own width.
    for _ in 1..BLANK_SIDE {
        for (module, mean) in std::mem::take(&mut edge) {
            hidden.push(module.0 * side + module.1);
            for (row, column) in surrounding(module, side) {
                let color = color(row, column).map(f64::from);
                let offsets = color.iter().zip(mean).map(|(value, mean)| value - mean);
                let distance = offsets.map(|offset| offset * offset).sum::<f64>();
                let is_adjacent = row == module.0 || column == module.1;
                if is_adjacent
                    && distance < MAX_BLANK_DISTANCE * typical
                    && std::mem::take(&mut visible[row * side + column])
                {
                    edge.push(((row, column), mean));
                }
            }
        }
    }
    hidden.extend(edge.iter().map(|((row, column), _)| row * side + column));
    reveal_pictures(visible, side, hidden);
    // What is left between an area and the data is an outline or a cut module.
    let hidden = (0..side * side)
        .filter(|&module| !visible[module])
        .collect::<Vec<_>>();
    for module in hidden {
        for (row, column) in surrounding((module / side, module % side), side) {
            visible[row * side + column] = false;
        }
    }
}

/// Makes those areas of the `hidden` modules visible again that are flat parts of a picture.
fn reveal_pictures(visible: &mut [bool], side: usize, hidden: Vec<usize>) {
    if hidden.is_empty() {
        return;
    }
    let mut is_new = vec![false; visible.len()];
    for &module in &hidden {
        is_new[module] = true;
    }
    let mut revealed = Vec::new();
    for start in hidden {
        if !std::mem::take(&mut is_new[start]) {
            continue;
        }
        let mut area = vec![start];
        let mut islands = HashSet::new();
        let mut index = 0;
        while let Some(&module) = area.get(index) {
            index += 1;
            for (row, column) in surrounding((module / side, module % side), side) {
                let other = row * side + column;
                if std::mem::take(&mut is_new[other]) {
                    area.push(other);
                } else if visible[other] {
                    let neighbors = surrounding((row, column), side);
                    let count = neighbors.filter(|(row, column)| !visible[row * side + column]);
                    if count.count() >= MIN_HIDDEN_NEIGHBORS {
                        islands.insert(other);
                    }
                }
            }
        }
        if islands.len() * MODULES_PER_ISLAND > area.len() {
            revealed.extend(area);
        }
    }
    for module in revealed {
        visible[module] = true;
    }
}

/// The module at `(row, column)` and its up to eight neighbors.
pub(crate) fn surrounding(
    (row, column): (usize, usize),
    side: usize,
) -> impl Iterator<Item = (usize, usize)> {
    let near = move |position: usize| position.saturating_sub(1)..(position + 2).min(side);
    near(row).flat_map(move |row| near(column).map(move |column| (row, column)))
}

/// Lighting at one anchor.
#[derive(Debug, Clone, Copy)]
struct Light {
    /// What the dark color looks like here.
    dark: [f32; 3],
    /// Contrast relative to the typical anchor.
    gain: [f32; 3],
}

impl Light {
    fn blend(&self, other: &Self, share: f32) -> Self {
        let mix = |a: [f32; 3], b: [f32; 3]| {
            std::array::from_fn(|channel| a[channel] + share * (b[channel] - a[channel]))
        };
        Self {
            dark: mix(self.dark, other.dark),
            gain: mix(self.gain, other.gain),
        }
    }
}

/// Fills covered anchors from their nearest usable neighbors, one ring at a time.
fn spread_to_unusable(lights: &mut [Light], usable: &mut [bool], per_side: usize) {
    while usable.contains(&false) && usable.contains(&true) {
        let ready = usable.to_vec();
        for index in (0..lights.len()).filter(|&index| !ready[index]) {
            let (row, column) = (index / per_side, index % per_side);
            let near = [
                (row > 0).then(|| index - per_side),
                (row + 1 < per_side).then(|| index + per_side),
                (column > 0).then(|| index - 1),
                (column + 1 < per_side).then(|| index + 1),
            ];
            let others = near.into_iter().flatten().filter(|&other| ready[other]);
            let mean = others.fold(None, |mean: Option<(Light, f32)>, other| {
                Some(mean.map_or((lights[other], 1.0), |(light, count)| {
                    let share = 1.0 / (count + 1.0);
                    (light.blend(&lights[other], share), count + 1.0)
                }))
            });
            if let Some((light, _)) = mean {
                lights[index] = light;
                usable[index] = true;
            }
        }
    }
}

/// Replaces every light by the median of those around it, because single anchors may be dirty.
fn smoothed(lights: &[Light], per_side: usize) -> Vec<Light> {
    (0..lights.len())
        .map(|index| {
            let around = surrounding((index / per_side, index % per_side), per_side)
                .map(|(row, column)| lights[row * per_side + column])
                .collect::<Vec<_>>();
            let middle = |value: fn(&Light) -> [f32; 3]| {
                [0, 1, 2].map(|channel| {
                    median(around.iter().map(|light| value(light)[channel]).collect())
                })
            };
            Light {
                dark: middle(|light| light.dark),
                gain: middle(|light| light.gain),
            }
        })
        .collect()
}

/// Catmull-Rom sample at `pixel` (pixel centers at integers), clamped to the image.
pub(crate) fn interpolate(image: &RgbImage, pixel: Point) -> [f32; 3] {
    let weights = |position: f32| {
        let t = position - position.floor();
        [
            ((2.0 - t) * t - 1.0) * t / 2.0,
            ((3.0 * t - 5.0) * t * t + 2.0) / 2.0,
            ((4.0 - 3.0 * t) * t + 1.0) * t / 2.0,
            (t - 1.0) * t * t / 2.0,
        ]
    };
    let (across, down) = (weights(pixel.x), weights(pixel.y));
    let (width, height) = (image.width() as usize, image.height() as usize);
    let (left, top) = (pixel.x.floor() as isize - 1, pixel.y.floor() as isize - 1);
    let clamp = |first: isize, offset: usize, size: usize| {
        first
            .saturating_add_unsigned(offset)
            .clamp(0, size as isize - 1) as usize
    };
    let light = &*BRIGHTNESS;
    let mut sum = [0.0; 4];
    let is_inside = left >= 0 && left as usize + 4 <= width;
    for (row, down) in down.iter().enumerate() {
        let line = &image.as_raw()[clamp(top, row, height) * width * 3..][..width * 3];
        let mut blend = |column: usize, texel: &[u8; 3]| {
            let weight = down * across[column];
            let [r, g, b] = texel.map(|value| light[usize::from(value)]);
            for (sum, value) in sum.iter_mut().zip([r, g, b, 0.0]) {
                *sum += weight * value;
            }
        };
        let texels = line.as_chunks::<3>().0;
        if is_inside {
            let near = texels[left as usize..][..4].iter().enumerate();
            near.for_each(|(column, texel)| blend(column, texel));
        } else {
            (0..4).for_each(|column| blend(column, &texels[clamp(left, column, width)]));
        }
    }
    let [r, g, b, _] = sum;
    [r, g, b]
}

#[cfg(test)]
pub(crate) mod tests {
    use image::Rgb;

    use super::*;
    use crate::hash::mix;

    /// A perfect view of a symbol with `side` modules per side.
    pub(crate) fn clear_field(side: usize, color: impl Fn(usize, usize) -> [f32; 3]) -> Field {
        let stride = DENSITY * side + 2 * PADDING;
        let module = |sample: usize| (sample.saturating_sub(PADDING) / DENSITY).min(side - 1);
        Field {
            stride,
            samples: (0..stride * stride)
                .map(|index| color(module(index / stride), module(index % stride)))
                .collect(),
            visible: vec![true; side * side],
        }
    }

    #[test]
    fn flat_parts_of_pictures_stay_visible() {
        let side = 40;
        let mut field = clear_field(side, |row, column| {
            if row < 20 && (row % 6, column % 6) != (3, 3) {
                [0.7; 3]
            } else {
                [0, 1, 2].map(|channel| (mix(&[row as u64, column as u64, channel]) % 2) as f32)
            }
        });
        field.hide_blanks(side);
        assert!(field.visible.iter().all(|visible| *visible));
    }

    #[test]
    fn plain_areas_are_hidden_with_their_edges() {
        let side = 60;
        let distance =
            |row: usize, column: usize| (row.abs_diff(30) as f32).hypot(column.abs_diff(30) as f32);
        let mut field = clear_field(side, |row, column| {
            if distance(row, column) > 20.0 {
                [0.7; 3]
            } else {
                [0, 1, 2].map(|channel| (mix(&[row as u64, column as u64, channel]) % 2) as f32)
            }
        });
        field.hide_blanks(side);
        for (module, visible) in field.visible.iter().enumerate() {
            let distance = distance(module / side, module % side);
            if distance > 20.0 {
                assert!(!visible, "{module} is outside");
            } else if distance < 17.0 {
                assert!(visible, "{module} is inside");
            }
        }
    }

    #[test]
    fn windows_surround_their_module() {
        let field = clear_field(9, |row, column| [row as f32, column as f32, 0.0]);
        assert_eq!(field.module_color(4, 7), [4.0, 7.0, 0.0]);
        let mut window = [[0.0; 3]; Field::WINDOW * Field::WINDOW];
        field.window(4, 7, &mut window);
        assert_eq!(window[0], [3.0, 6.0, 0.0]);
        assert_eq!(window[window.len() - 1], [5.0, 8.0, 0.0]);
    }

    #[test]
    fn a_dirty_anchor_does_not_change_the_light() {
        let light = |gain| Light {
            dark: [0.1 * gain; 3],
            gain: [gain; 3],
        };
        let mut lights = [1.0, 1.1, 1.2, 1.1, 1.2, 1.3, 1.2, 1.3, 1.4].map(light);
        lights[4] = light(9.0);
        assert_eq!(smoothed(&lights, 3)[4].gain, [1.2; 3]);
    }

    #[test]
    fn covered_anchors_take_the_light_of_their_neighbors() {
        let light = |gain| Light {
            dark: [0.0; 3],
            gain: [gain; 3],
        };
        let mut lights = [1.0, 3.0, 9.0, 9.0].map(light);
        let mut usable = [true, true, false, false];
        spread_to_unusable(&mut lights, &mut usable, 2);
        assert_eq!(lights.map(|light| light.gain[0]), [1.0, 3.0, 1.0, 3.0]);
        assert_eq!(usable, [true; 4]);
    }

    #[test]
    fn interpolation_keeps_even_areas_and_pixel_centers() {
        let mut image = RgbImage::from_pixel(8, 8, Rgb([90; 3]));
        let even = interpolate(&image, Point::new(3.3, -0.7));
        assert!(
            even.iter()
                .all(|value| (value - BRIGHTNESS[90]).abs() < 1e-6)
        );
        image.put_pixel(4, 5, Rgb([200, 10, 90]));
        let center = interpolate(&image, Point::new(4.0, 5.0));
        assert_eq!(center, [200, 10, 90].map(|value| BRIGHTNESS[value]));
    }
}
