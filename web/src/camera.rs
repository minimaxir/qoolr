//! The lens, the sensor and the software of a phone, which turn a scene into a file.

use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
use qoolr::image::{Rgb, RgbImage};

use crate::scene::{Color, Random, Shot, add};

/// Average brightness that the exposure of a phone aims for.
const EXPOSURE: f32 = 0.4;
/// Side of the squares in which stray light is computed, in pixels.
const BLOOM_CELL: usize = 16;
/// Photos with fewer light particles per photosite are denoised.
const NOISY: f32 = 400.0;

/// Saves `photo` as phones do, with colors at half the resolution.
pub(crate) fn jpeg(photo: &RgbImage, quality: u8) -> Vec<u8> {
    let mut file = Vec::new();
    let mut encoder = Encoder::new(&mut file, quality);
    encoder.set_sampling_factor(SamplingFactor::F_2_2);
    let [width, height] = [photo.width(), photo.height()].map(|side| side as u16);
    encoder
        .encode(photo, width, height, ColorType::Rgb)
        .expect("photos are small enough for a JPEG");
    file
}

/// Takes a photo of `scene`.
///
/// # Arguments
///
/// * `scene` - Light that reaches each pixel, in rows of `side`.
/// * `side` - Side of the photo in pixels, a multiple of 16.
/// * `shot` - The circumstances.
/// * `blur` - Radius in pixels of the disc that a point becomes, by row of the photo.
pub(crate) fn develop(
    mut scene: Vec<Color>,
    side: usize,
    shot: &Shot,
    blur: impl Fn(usize) -> f32,
) -> RgbImage {
    expose(&mut scene, side, shot.share);
    scene = refract(&scene, side);
    soften(&mut scene, side);
    scene = defocus(scene, side, blur);
    if shot.shake > 0.0 {
        scene = shake(&scene, side, shot.shake * side as f32);
    }
    bloom(&mut scene, side);
    let mut colors = demosaic(&sense(&scene, side, shot), side, shot.light);
    if shot.photons < NOISY {
        colors = denoise(&colors, side, shot.photons);
    }
    finish(&colors, side)
}

/// Sets the exposure by the middle of the photo.
fn expose(scene: &mut [Color], side: usize, share: f32) {
    let start = ((1.0 - share.max(0.3)) / 2.0 * side as f32) as usize;
    let rows = scene.chunks_exact(side).skip(start).take(side - 2 * start);
    let middle = rows.flat_map(|row| &row[start..side - start]);
    // Reflections are brighter than the rest, but do not darken the photo without limit.
    let (sum, count) = middle.fold((0.0, 0.0), |(sum, count), [red, green, blue]| {
        (sum + red.max(*green).max(*blue).min(1.0), count + 1.0)
    });
    let gain = EXPOSURE * count / f32::max(sum, 1e-3);
    for color in scene {
        *color = color.map(|value| value * gain);
    }
}

/// Blurs a little, like any lens.
fn soften(scene: &mut [Color], side: usize) {
    let mix = |before: Color, here: Color, after: Color| {
        std::array::from_fn(|channel| {
            0.25 * (before[channel] + after[channel]) + 0.5 * here[channel]
        })
    };
    for row in scene.chunks_exact_mut(side) {
        let mut before = row[0];
        for column in 0..side {
            let here = row[column];
            row[column] = mix(before, here, row[(column + 1).min(side - 1)]);
            before = here;
        }
    }
    let mut above = scene[..side].to_vec();
    for row in 0..side {
        let next = (row + 1).min(side - 1) * side;
        for column in 0..side {
            let here = scene[row * side + column];
            scene[row * side + column] = mix(above[column], here, scene[next + column]);
            above[column] = here;
        }
    }
}

/// Darkens the corners, and bends red and blue light by slightly different amounts.
fn refract(scene: &[Color], side: usize) -> Vec<Color> {
    const FRINGE: f32 = 0.0009;
    const VIGNETTE: f32 = 0.3;
    let middle = (side - 1) as f32 / 2.0;
    // The place and the share of the next pixel for red and blue.
    let places = (0..side)
        .map(|index| {
            [-FRINGE, FRINGE].map(|fringe| {
                let place = index as f32 + (index as f32 - middle) * fringe;
                let place = place.clamp(0.0, (side - 1) as f32 - 0.001);
                (place as usize, place.fract())
            })
        })
        .collect::<Vec<_>>();
    let sample = |channel: usize, (x, right): (usize, f32), (y, low): (usize, f32)| {
        let at = |index: usize| scene[index][channel];
        let start = y * side + x;
        let upper = at(start) + (at(start + 1) - at(start)) * right;
        let start = start + side;
        let lower = at(start) + (at(start + 1) - at(start)) * right;
        upper + (lower - upper) * low
    };
    let mut bent = Vec::with_capacity(scene.len());
    for (row, down) in places.iter().enumerate() {
        for (column, across) in places.iter().enumerate() {
            let [x, y] = [column, row].map(|index| index as f32 / middle - 1.0);
            let light = 1.0 - VIGNETTE * (x * x + y * y) / 2.0;
            bent.push([
                light * sample(0, across[0], down[0]),
                light * scene[row * side + column][1],
                light * sample(2, across[1], down[1]),
            ]);
        }
    }
    bent
}

/// Spreads every point over a disc whose radius in pixels depends on the row.
fn defocus(scene: Vec<Color>, side: usize, blur: impl Fn(usize) -> f32) -> Vec<Color> {
    /// Radius that cannot be told from the blur of a sharp lens.
    const SHARP: f32 = 0.4;
    let radii = (0..side).map(blur).collect::<Vec<_>>();
    if radii.iter().all(|&radius| radius <= SHARP) {
        return scene;
    }
    // Sums along the rows make the cost of a disc proportional to its height.
    let mut sums = Vec::with_capacity(side * (side + 1));
    for row in scene.chunks_exact(side) {
        let mut sum = [0.0; 3];
        sums.push(sum);
        sums.extend(row.iter().map(|&color| {
            add(&mut sum, color, 1.0);
            sum
        }));
    }
    let mut blurred = scene;
    for (row, line) in blurred.chunks_exact_mut(side).enumerate() {
        let radius = radii[row] - SHARP;
        if radius <= 0.0 {
            continue;
        }
        let reach = (radius + 0.5) as isize;
        line.fill([0.0; 3]);
        let mut total = 0.0;
        for offset in -reach..=reach {
            let distance = offset.unsigned_abs() as f32;
            // Rows and ends that are covered in part keep small discs round.
            let share = (radius + 0.5 - distance).min(1.0);
            let half = (radius * radius - distance * distance).max(0.0).sqrt();
            let (whole, part) = (half as usize, half.fract());
            let from = (row as isize + offset).clamp(0, side as isize - 1) as usize;
            let sums = &sums[from * (side + 1)..][..=side];
            total += share * (2.0 * half + 1.0);
            for (column, pixel) in line.iter_mut().enumerate() {
                for (extra, weight) in [(0, share * (1.0 - part)), (1, share * part)] {
                    let start = column.saturating_sub(whole + extra);
                    let end = (column + whole + extra + 1).min(side);
                    // At the edge of the photo the disc is cut off.
                    let missing = (2 * (whole + extra) + 1) as f32 / (end - start) as f32;
                    add(pixel, sums[end], weight * missing);
                    add(pixel, sums[start], -weight * missing);
                }
            }
        }
        for pixel in line {
            *pixel = pixel.map(|value| value / total);
        }
    }
    blurred
}

/// Smears the scene along the curved path of a hand.
fn shake(scene: &[Color], side: usize, length: f32) -> Vec<Color> {
    const STEPS: usize = 24;
    let steps = (length.ceil() as usize).clamp(2, STEPS);
    let last = side as isize - 1;
    let weight = 1.0 / steps as f32;
    let mut smeared = vec![[0.0; 3]; scene.len()];
    for step in 0..steps {
        let along = step as f32 / (steps - 1) as f32 - 0.5;
        let (right, down) = (
            0.9 * along + 0.5 * along * along,
            0.45 * along - along * along,
        );
        let [right, down] = [right, down].map(|share| (share * length).round() as isize);
        for (row, line) in smeared.chunks_exact_mut(side).enumerate() {
            let from = &scene[(row as isize + down).clamp(0, last) as usize * side..][..side];
            for (column, pixel) in line.iter_mut().enumerate() {
                let from = from[(column as isize + right).clamp(0, last) as usize];
                add(pixel, from, weight);
            }
        }
    }
    smeared
}

/// Light scatters in the lens, so that bright areas glow and shadows turn a little gray.
fn bloom(scene: &mut [Color], side: usize) {
    const STRAY: f32 = 0.06;
    let cells = side / BLOOM_CELL;
    let mut glow = vec![[0.0; 3]; cells * cells];
    let weight = 1.0 / (BLOOM_CELL * BLOOM_CELL) as f32;
    for (index, &color) in scene.iter().enumerate() {
        let (row, column) = (index / side / BLOOM_CELL, index % side / BLOOM_CELL);
        add(&mut glow[row * cells + column], color, weight);
    }
    // Repeated averages of neighbors come close to a bell curve.
    for _ in 0..6 {
        soften(&mut glow, cells);
    }
    let place = |index: usize| {
        let place = (index as f32 + 0.5) / BLOOM_CELL as f32 - 0.5;
        let place = place.clamp(0.0, (cells - 1) as f32 - 0.001);
        (place as usize, place.fract())
    };
    let places = (0..side).map(place).collect::<Vec<_>>();
    for (line, &(y, low)) in scene.chunks_exact_mut(side).zip(&places) {
        for (pixel, &(x, right)) in line.iter_mut().zip(&places) {
            let start = y * cells + x;
            *pixel = pixel.map(|value| (1.0 - STRAY) * value);
            add(pixel, glow[start], STRAY * (1.0 - right) * (1.0 - low));
            add(pixel, glow[start + 1], STRAY * right * (1.0 - low));
            add(pixel, glow[start + cells], STRAY * (1.0 - right) * low);
            add(pixel, glow[start + cells + 1], STRAY * right * low);
        }
    }
}

/// Records one color per photosite, in rows of red and green and of green and blue, with noise.
fn sense(scene: &[Color], side: usize, shot: &Shot) -> Vec<f32> {
    let mut random = Random::new(shot.seed);
    let sites = scene.iter().enumerate().map(|(index, color)| {
        let signal = color[(index % side) % 2 + (index / side) % 2].min(1.0);
        let deviation = (signal / shot.photons + 1.0 / (8.0 * shot.photons).powi(2) + 4e-6).sqrt();
        (signal + deviation * random.normal()).clamp(0.0, 1.0)
    });
    sites.collect()
}

/// Fills in the colors between the photosites and corrects most of the tint of the light.
fn demosaic(sites: &[f32], side: usize, light: Color) -> Vec<Color> {
    let gains = light.map(|share| (light[1] / share).powf(0.7));
    // Mirroring at the edge keeps the order of the colors.
    let near = |index: usize| {
        let before = if index == 0 { 1 } else { index - 1 };
        let after = if index + 1 == side {
            side - 2
        } else {
            index + 1
        };
        [before, after]
    };
    let mut colors = Vec::with_capacity(sites.len());
    for (y, line) in sites.chunks_exact(side).enumerate() {
        let [above, below] = near(y).map(|row| &sites[row * side..][..side]);
        for (x, &own) in line.iter().enumerate() {
            let [left, right] = near(x);
            let level = (line[left] + line[right]) / 2.0;
            let upright = (above[x] + below[x]) / 2.0;
            let diagonal = (above[left] + above[right] + below[left] + below[right]) / 4.0;
            let color = match (x & 1, y & 1) {
                (0, 0) => [own, (level + upright) / 2.0, diagonal],
                (1, 1) => [diagonal, (level + upright) / 2.0, own],
                (1, _) => [level, own, upright],
                _ => [upright, own, level],
            };
            colors.push(std::array::from_fn(|channel| {
                (color[channel] * gains[channel]).min(1.0)
            }));
        }
    }
    colors
}

/// Averages neighbors that differ by no more than noise does. What is left looks like smeared
/// paint, as in most phone photos from dark rooms.
fn denoise(colors: &[Color], side: usize, photons: f32) -> Vec<Color> {
    const REACH: usize = 2;
    let last = side - 1;
    // Comparing averages keeps single specks from being taken for detail.
    let mut guide = colors.to_vec();
    soften(&mut guide, side);
    let mut calm = Vec::with_capacity(colors.len());
    for (index, &own) in guide.iter().enumerate() {
        let (row, column) = (index / side, index % side);
        let tolerance = 1.6 * (luma(own) + 0.02) / photons;
        let (mut sum, mut total) = ([0.0; 3], 0.0);
        for y in row.saturating_sub(REACH)..=(row + REACH).min(last) {
            let from = column.saturating_sub(REACH);
            let to = (column + REACH).min(last);
            for place in y * side + from..=y * side + to {
                let other = guide[place];
                let difference = (0..3)
                    .map(|channel| (other[channel] - own[channel]).powi(2))
                    .sum::<f32>();
                let weight = tolerance / (tolerance + difference);
                add(&mut sum, colors[place], weight * weight);
                total += weight * weight;
            }
        }
        calm.push(sum.map(|value| value / total));
    }
    calm
}

/// Adds the contrast, the strong colors and the crisp edges that phones are set to.
fn finish(colors: &[Color], side: usize) -> RgbImage {
    const LEVELS: usize = 4096;
    const CONTRAST: f32 = 0.3;
    const SATURATION: f32 = 1.12;
    const SHARPNESS: f32 = 0.55;
    let tones = (0..LEVELS)
        .map(|level| {
            let value = level as f32 / (LEVELS - 1) as f32;
            let encoded = if value <= 0.003_130_8 {
                12.92 * value
            } else {
                1.055 * value.powf(1.0 / 2.4) - 0.055
            };
            let curved = encoded * encoded * (3.0 - 2.0 * encoded);
            255.0 * (encoded + CONTRAST * (curved - encoded))
        })
        .collect::<Vec<_>>();
    let toned = colors
        .iter()
        .map(|&color| {
            let gray = luma(color);
            color.map(|value| {
                let vivid = (gray + SATURATION * (value - gray)).clamp(0.0, 1.0);
                tones[(vivid * (LEVELS - 1) as f32) as usize]
            })
        })
        .collect::<Vec<Color>>();
    let grays = toned.iter().map(|&color| luma(color)).collect::<Vec<_>>();
    let last = side - 1;
    RgbImage::from_fn(side as u32, side as u32, |x, y| {
        let (x, y) = (x as usize, y as usize);
        let around = [1, 2].map(|step| {
            grays[y * side + x.saturating_sub(step)]
                + grays[y * side + (x + step).min(last)]
                + grays[y.saturating_sub(step) * side + x]
                + grays[(y + step).min(last) * side + x]
        });
        let index = y * side + x;
        let detail = SHARPNESS * (grays[index] - (around[0] + around[1]) / 8.0);
        Rgb(toned[index].map(|value| (value + detail + 0.5) as u8))
    })
}

fn luma([red, green, blue]: Color) -> f32 {
    0.3 * red + 0.59 * green + 0.11 * blue
}

#[cfg(test)]
mod tests {
    use super::{Color, bloom, defocus};

    const SIDE: usize = 32;

    fn brightness(scene: &[Color]) -> f32 {
        scene.iter().map(|color| color[0]).sum()
    }

    #[test]
    fn blur_spreads_points_only_in_rows_out_of_focus() {
        let mut scene = vec![[0.0; 3]; SIDE * SIDE];
        let (sharp, blurred) = (4 * SIDE + 16, 20 * SIDE + 16);
        scene[sharp] = [1.0; 3];
        scene[blurred] = [1.0; 3];

        let photo = defocus(scene, SIDE, |row| if row < 10 { 0.0 } else { 3.0 });

        assert_eq!(photo[sharp], [1.0; 3]);
        assert!(photo[blurred][0] < 0.1);
        assert!((photo[blurred + 2][0] - photo[blurred][0]).abs() < 1e-3);
        assert_eq!(photo[blurred + 5][0], 0.0);
        assert!((brightness(&photo) - 2.0).abs() < 1e-2);
    }

    #[test]
    fn even_light_stays_even() {
        let mut scene = defocus(vec![[0.5; 3]; SIDE * SIDE], SIDE, |row| row as f32 / 5.0);
        bloom(&mut scene, SIDE);
        assert!(
            scene
                .iter()
                .flatten()
                .all(|value| (value - 0.5).abs() < 1e-3)
        );
    }
}
