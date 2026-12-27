//! Finds a code by the grid of its squares when hardly any anchor is intact.
//!
//! Colors change between squares and never inside of them, so the strength of these changes
//! repeats with every square, whatever the squares show. This holds for squares with wrong
//! colors too. A Fourier transform of small windows reveals direction, width and phase of the
//! grid, and windows that continue each other show how the surface bends, far more precisely
//! than single anchors do. What remains are whole numbers of squares, which all anchors and
//! pilots decide together.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};
use std::f32::consts::{PI, TAU};
use std::ops::Range;

use crate::parallel::prelude::*;
use image::RgbImage;

use crate::detect::{Lattice, bounds, node, nodes_around};
use crate::geometry::{Homography, Point, Steps};
use crate::layout::{ANCHOR, Pitch, TILE};
use crate::linear::{Color, round};
use crate::locate::anchor_nats;
use crate::sample::interpolate;

/// Side of a window in pixels.
const WINDOW: usize = 64;
/// Middle of a window.
const HALF: usize = WINDOW / 2;
/// Pixels between neighboring windows.
const HOP: usize = 20;
/// Neighboring windows on each side whose spectra are averaged to find a first direction.
const COMPANY: usize = 2;
/// Frequencies of grids to look for, in squares per pixel.
const FREQUENCIES: Range<f32> = 0.235..0.492;
/// Power of a wave, relative to noise, from which on a window continues its neighbor's grid.
const MIN_POWER: f32 = 5.0;
/// The same for windows whose grid is predicted by all others.
const MIN_FILL_POWER: f32 = 2.5;
/// The same for the averaged spectra of the first window.
const MIN_SEED_POWER: f32 = 3.0;
/// Fewest windows of a grid.
const MIN_WINDOWS: usize = 3;
/// Farthest a window may stray from its prediction, in squares.
const MAX_STRAY: f32 = 0.2;
/// Most squares along each axis that are looked at.
const MAX_SQUARES: usize = 700;

type Complex = [f32; 2];

fn times(a: Complex, b: Complex) -> Complex {
    [a[0] * b[0] - a[1] * b[1], a[0] * b[1] + a[1] * b[0]]
}

fn turn(cycles: f32) -> Complex {
    let (sin, cos) = (TAU * cycles).sin_cos();
    [cos, sin]
}

fn power([real, imaginary]: Complex) -> f32 {
    real * real + imaginary * imaginary
}

/// Strength of the color changes at every pixel.
struct Edges {
    width: usize,
    values: Vec<f32>,
}

impl Edges {
    fn new(image: &RgbImage) -> Self {
        let width = image.width() as usize;
        let colors = image
            .pixels()
            .map(|pixel| pixel.0.map(f32::from))
            .collect::<Vec<_>>();
        // The difference of two blurred copies keeps waves about two squares long, whose
        // squared value repeats with every square.
        let smooth = blurred(&colors, width);
        let smoother = blurred(&smooth, width);
        let mut values = smooth
            .iter()
            .zip(&smoother)
            .map(|(a, b)| {
                let [r, g, b]: Color = std::array::from_fn(|channel| a[channel] - b[channel]);
                (r * r + g * g + b * b).sqrt()
            })
            .collect::<Vec<_>>();
        remove_blocks(&mut values, width);
        Self { width, values }
    }

    fn height(&self) -> usize {
        self.values.len() / self.width.max(1)
    }

    /// Distance from where a surface puts a `node` to where the square grid around it does, or
    /// `None` if that is unclear. Only squares between `low` and `high` count.
    fn stray(
        &self,
        (surface, pitch): (&Lattice, f32),
        node: Point,
        (low, high): (Point, Point),
    ) -> Option<Stray> {
        /// Half the side of the window that is looked at, in squares.
        const REACH: f32 = 6.0;
        /// Weakest wave, relative to noise.
        const MIN_POWER: f32 = 2.5;
        let pixel = surface.visible_pixel(node)?;
        let side = |offset: Point| {
            let offset = offset.scaled(0.5 / pitch);
            let end = surface.visible_pixel(node.plus(offset))?;
            Some(end.minus(surface.visible_pixel(node.minus(offset))?))
        };
        let (right, down) = (side(Point::new(1.0, 0.0))?, side(Point::new(0.0, 1.0))?);
        let slopes = [Point::new(down.y, -down.x), Point::new(-right.y, right.x)]
            .map(|slope| slope.scaled(1.0 / right.cross(down)));
        let is_visible = |slope: &Point| FREQUENCIES.contains(&slope.length());
        if !slopes.iter().all(is_visible) {
            return None;
        }
        let reach = REACH * right.length().max(down.length());
        let range = |middle: f32, limit: usize| {
            (middle - reach).max(0.0) as usize..((middle + reach).max(0.0) as usize + 1).min(limit)
        };
        let columns = range(pixel.x, self.width);
        let square = node.scaled(pitch);
        let mut sums = PhaseSums::default();
        for y in range(pixel.y, self.height()) {
            for x in columns.clone() {
                let offset = Point::new(x as f32 + 0.5, y as f32 + 0.5).minus(pixel);
                let place = Point::new(slopes[0].dot(offset), slopes[1].dot(offset));
                let at = square.plus(place);
                let is_inside = place.x.abs().max(place.y.abs()) < REACH
                    && (low.x..=high.x).contains(&at.x)
                    && (low.y..=high.y).contains(&at.y);
                if is_inside {
                    let fade = |place: f32| (0.5 * PI * place / REACH).cos().powi(2);
                    let weight = fade(place.x) * fade(place.y);
                    sums.add(at, self.values[y * self.width + x], weight);
                }
            }
        }
        let [(across, first), (along, second)] = sums.phases()?;
        let power = first.min(second);
        // The grid is ahead of the surface by the phase.
        (power >= MIN_POWER).then(|| Stray {
            squares: Point::new(round(across) - across, round(along) - along),
            frame: (right, down),
            power,
        })
    }
}

/// Weighted sums over pixels that tell how the square grid lies.
#[derive(Default)]
struct PhaseSums {
    /// Waves along both axes, of the values and of the weights alone.
    waves: [(Complex, Complex); 2],
    values: f32,
    weights: f32,
    /// Squares of the weighted values, and of the weights.
    squared: (f32, f32),
}

impl PhaseSums {
    /// Adds a pixel at square coordinates `at`.
    fn add(&mut self, at: Point, value: f32, weight: f32) {
        self.values += weight * value;
        self.weights += weight;
        self.squared.0 += (weight * value).powi(2);
        self.squared.1 += weight * weight;
        for ((wave, total), place) in self.waves.iter_mut().zip([at.x, at.y]) {
            let [real, imaginary] = turn(-place).map(|part| weight * part);
            *wave = [wave[0] + value * real, wave[1] + value * imaginary];
            *total = [total[0] + real, total[1] + imaginary];
        }
    }

    /// Phase of the grid along each axis, which is whole where squares meet, and the power of its
    /// wave relative to noise.
    fn phases(self) -> Option<[(f32, f32); 2]> {
        let mean = self.values / self.weights;
        let noise = self.squared.0 - mean * mean * self.squared.1;
        (self.weights >= 1.0 && noise > 0.0).then(|| {
            self.waves.map(|(wave, total)| {
                let wave = [wave[0] - mean * total[0], wave[1] - mean * total[1]];
                (wave[1].atan2(wave[0]) / TAU + 0.5, power(wave) / noise)
            })
        })
    }
}

/// How far the square grid lies from where it was expected.
#[derive(Debug, Clone, Copy)]
struct Stray {
    /// Along both axes. Whole squares cannot be told.
    squares: Point,
    /// Pixels to the next square along both axes.
    frame: (Point, Point),
    /// Power of the weaker wave relative to noise.
    power: f32,
}

/// Adds whole squares to the `strays` of a grid of places, so that neighbors differ little.
///
/// The clearest ones go first. Each connected area keeps its typical value.
fn unwrap(strays: &mut [Option<Stray>], columns: usize, known: &[bool]) {
    let rows = strays.len() / columns;
    let clearness = |stray: &Option<Stray>| stray.map_or(0.0, |stray| stray.power);
    let mut order = (0..strays.len())
        .filter(|&index| strays[index].is_some())
        .collect::<Vec<_>>();
    order.sort_by(|&a, &b| {
        known[b]
            .cmp(&known[a])
            .then(clearness(&strays[b]).total_cmp(&clearness(&strays[a])))
    });
    let mut is_done = vec![false; strays.len()];
    let step = |strays: &[Option<Stray>], index: usize| Step {
        power: clearness(&strays[index]),
        from: (index % columns, index / columns),
    };
    let mut steps = order
        .iter()
        .filter(|&&index| known[index])
        .map(|&index| step(strays, index))
        .collect::<BinaryHeap<_>>();
    for step in &steps {
        is_done[step.from.1 * columns + step.from.0] = true;
    }
    for start in order {
        if !is_done[start] {
            is_done[start] = true;
            steps.push(step(strays, start));
        }
        while let Some(Step {
            from: (column, row),
            ..
        }) = steps.pop()
        {
            let Some(own) = strays[row * columns + column].map(|stray| stray.squares) else {
                continue;
            };
            let next = [(1, 0), (-1, 0), (0, 1), (0, -1)]
                .into_iter()
                .filter_map(|(dx, dy)| {
                    Some((column.checked_add_signed(dx)?, row.checked_add_signed(dy)?))
                });
            for (column, row) in next.filter(|&(column, row)| column < columns && row < rows) {
                let index = row * columns + column;
                if let Some(stray) = &mut strays[index]
                    && !is_done[index]
                {
                    is_done[index] = true;
                    let change = stray.squares.minus(own);
                    stray.squares = stray
                        .squares
                        .minus(Point::new(round(change.x), round(change.y)));
                    steps.push(Step {
                        power: stray.power,
                        from: (column, row),
                    });
                }
            }
        }
    }
}

/// Copy of an image with the given width, blurred by 0.7 pixels. The edges are continued.
fn blurred(colors: &[Color], width: usize) -> Vec<Color> {
    const KERNEL: [f32; 5] = [0.00962, 0.20542, 0.56992, 0.20542, 0.00962];
    const REACH: usize = KERNEL.len() / 2;
    let blend = |colors: [Color; KERNEL.len()]| {
        let terms = KERNEL.iter().zip(colors);
        terms.fold([0.0; 3], |sum: Color, (weight, color)| {
            std::array::from_fn(|channel| sum[channel] + weight * color[channel])
        })
    };
    // The place at an `offset` of a kernel around `middle`.
    let near = |middle: usize, offset: usize, limit: usize| {
        (middle + offset).saturating_sub(REACH).min(limit - 1)
    };
    let mut across = vec![[0.0; 3]; colors.len()];
    let lines = across.par_chunks_exact_mut(width);
    lines
        .zip(colors.par_chunks_exact(width))
        .for_each(|(line, colors)| {
            for (x, color) in line.iter_mut().enumerate() {
                *color = blend(std::array::from_fn(|offset| colors[near(x, offset, width)]));
            }
        });
    let height = colors.len() / width;
    let mut blurred = vec![[0.0; 3]; colors.len()];
    let lines = blurred.par_chunks_exact_mut(width);
    lines.enumerate().for_each(|(y, line)| {
        let rows: [&[Color]; KERNEL.len()] =
            std::array::from_fn(|offset| &across[near(y, offset, height) * width..][..width]);
        for (x, color) in line.iter_mut().enumerate() {
            *color = blend(rows.map(|row| row[x]));
        }
    });
    blurred
}

/// Removes everything that repeats in blocks of 16 pixels, which JPEG compression causes.
fn remove_blocks(values: &mut [f32], width: usize) {
    const BLOCK: usize = 16;
    let place = |index: usize| index / width % BLOCK * BLOCK + index % width % BLOCK;
    let mut sums = [(0.0_f32, 0.0_f32); BLOCK * BLOCK];
    for (index, value) in values.iter().enumerate() {
        let sum = &mut sums[place(index)];
        *sum = (sum.0 + value, sum.1 + 1.0);
    }
    for (index, value) in values.iter_mut().enumerate() {
        let (sum, count) = sums[place(index)];
        *value -= sum / count;
    }
}

/// Weight of every row and column of a window.
fn taper() -> [f32; WINDOW] {
    std::array::from_fn(|index| (PI * (index as f32 + 0.5) / WINDOW as f32).sin().powi(2))
}

/// Edges around a point of the photo, fading out towards the sides.
struct Window {
    values: Vec<f32>,
    /// Sum of the squares, which is the expected power of any wave in noise.
    total: f32,
}

impl Window {
    /// Returns `None` if there is nothing to see.
    fn new(edges: &Edges, taper: &[f32; WINDOW], (x, y): (usize, usize)) -> Option<Self> {
        // Places in the window that lie in the photo, and the pixel of the first one.
        let clip = |middle: usize, limit: usize| {
            let places =
                HALF.saturating_sub(middle)..WINDOW.min((limit + HALF).saturating_sub(middle));
            let first = (middle + places.start) - HALF;
            (places, first)
        };
        let (rows, top) = clip(y, edges.height());
        let (columns, left) = clip(x, edges.width);
        let line = |row: usize| {
            &edges.values[(top + row - rows.start) * edges.width + left..][..columns.len()]
        };
        let (mut sum, mut weights) = (0.0, 0.0);
        for row in rows.clone() {
            for (value, weight) in line(row).iter().zip(&taper[columns.clone()]) {
                sum += taper[row] * weight * value;
                weights += taper[row] * weight;
            }
        }
        let mean = sum / weights;
        let mut values = vec![0.0; WINDOW * WINDOW];
        for row in rows.clone() {
            let target = &mut values[row * WINDOW + columns.start..];
            let source = line(row).iter().zip(&taper[columns.clone()]);
            for (target, (value, weight)) in target.iter_mut().zip(source) {
                *target = taper[row] * weight * (value - mean);
            }
        }
        let total = values.iter().map(|value| value * value).sum::<f32>();
        (total > 1.0).then_some(Self { values, total })
    }

    /// Fourier coefficient at `frequency`, relative to the middle of the window.
    fn wave(&self, frequency: Point) -> Complex {
        let first = 0.5 - HALF as f32;
        let mut across = [[0.0; 2]; WINDOW];
        let step = turn(-frequency.x);
        let mut phase = turn(-frequency.x * first);
        for place in &mut across {
            *place = phase;
            phase = times(phase, step);
        }
        let mut sum = [0.0; 2];
        for (row, line) in self.values.as_chunks::<WINDOW>().0.iter().enumerate() {
            let mut part = [[0.0_f32; 2]; 8];
            for (values, waves) in line
                .as_chunks::<8>()
                .0
                .iter()
                .zip(across.as_chunks::<8>().0)
            {
                for ((part, value), wave) in part.iter_mut().zip(values).zip(waves) {
                    *part = [part[0] + value * wave[0], part[1] + value * wave[1]];
                }
            }
            let part = part
                .iter()
                .fold([0.0; 2], |sum, part| [sum[0] + part[0], sum[1] + part[1]]);
            let part = times(part, turn(-frequency.y * (row as f32 + first)));
            sum = [sum[0] + part[0], sum[1] + part[1]];
        }
        sum
    }

    /// Power of every wave relative to noise, by row and column of the transform.
    fn spectrum(&self, waves: &[Complex; HALF]) -> Vec<f32> {
        let mut lines = vec![[[0.0; 2]; WINDOW]; WINDOW];
        for (line, values) in lines.iter_mut().zip(self.values.as_chunks::<WINDOW>().0) {
            for (place, value) in line.iter_mut().zip(values) {
                place[0] = *value;
            }
            transform(line, waves);
        }
        let mut powers = vec![0.0; WINDOW * WINDOW];
        for column in 0..WINDOW {
            let mut line = std::array::from_fn(|row| lines[row][column]);
            transform(&mut line, waves);
            for (row, value) in line.into_iter().enumerate() {
                powers[row * WINDOW + column] = power(value) / self.total;
            }
        }
        powers
    }

    /// The strongest wave next to `frequency`.
    fn peak(&self, mut frequency: Point) -> Wave {
        let mut step = 0.35 / WINDOW as f32;
        for _ in 0..3 {
            let at = |dx: f32, dy: f32| {
                power(self.wave(frequency.plus(Point::new(dx * step, dy * step)))).sqrt()
            };
            let middle = at(0.0, 0.0);
            let shift = |before: f32, after: f32| {
                let curvature = before - 2.0 * middle + after;
                if curvature < 0.0 {
                    (0.5 * (before - after) / curvature).clamp(-1.5, 1.5)
                } else {
                    (after - before).signum()
                }
            };
            let across = shift(at(-1.0, 0.0), at(1.0, 0.0));
            let down = shift(at(0.0, -1.0), at(0.0, 1.0));
            frequency = frequency.plus(Point::new(across * step, down * step));
            step *= 0.6;
        }
        let value = self.wave(frequency);
        Wave {
            slope: frequency,
            // The changes are weakest where squares meet, because the difference of two
            // blurred edges is zero there.
            position: value[1].atan2(value[0]) / TAU + 0.5,
            power: power(value) / self.total,
        }
    }
}

/// One coordinate of the square grid in the middle of a window.
#[derive(Debug, Clone, Copy)]
struct Wave {
    /// Change of the coordinate per pixel.
    slope: Point,
    /// The coordinate itself, up to a whole number.
    position: f32,
    power: f32,
}

/// Fourier transform of a line in place. `waves` are the powers of its first root.
fn transform(line: &mut [Complex; WINDOW], waves: &[Complex; HALF]) {
    for index in 0..WINDOW {
        let other = index.reverse_bits() >> (usize::BITS - WINDOW.trailing_zeros());
        if other > index {
            line.swap(index, other);
        }
    }
    let mut half = 1;
    while half < WINDOW {
        for block in line.chunks_exact_mut(2 * half) {
            let (left, right) = block.split_at_mut(half);
            for ((a, b), wave) in left
                .iter_mut()
                .zip(right)
                .zip(waves.iter().step_by(HALF / half))
            {
                let turned = times(*b, *wave);
                (*a, *b) = (
                    [a[0] + turned[0], a[1] + turned[1]],
                    [a[0] - turned[0], a[1] - turned[1]],
                );
            }
        }
        half *= 2;
    }
}

/// Two waves across each other that may be a square grid, and their strength.
#[derive(Debug, Clone, Copy)]
struct Seed {
    strength: f32,
    slopes: [Point; 2],
}

/// The strongest pair of waves in a `spectrum` that crosses at a plausible angle.
fn strongest_pair(spectrum: &[f32]) -> Option<Seed> {
    /// Waves that are combined.
    const CHOICES: usize = 8;
    /// Least sine of the angle between the axes and largest ratio of the square's sides.
    const SHAPE: (f32, f32) = (0.7, 2.0);
    let at = |x: i32, y: i32| {
        let wrap = |value: i32| value.rem_euclid(WINDOW as i32) as usize;
        spectrum[wrap(y) * WINDOW + wrap(x)]
    };
    const REACH: i32 = HALF as i32 - 1;
    let mut peaks = Vec::new();
    // The other half of the plane is the same.
    for (x, y) in (0..=REACH).flat_map(|y| (-REACH..=REACH).map(move |x| (x, y))) {
        let frequency = Point::new(x as f32, y as f32).scaled(1.0 / WINDOW as f32);
        if (y == 0 && x < 0) || !FREQUENCIES.contains(&frequency.length()) {
            continue;
        }
        let value = at(x, y);
        let is_peak = (-1..=1).all(|dy| (-1..=1).all(|dx| at(x + dx, y + dy) <= value));
        if is_peak && value > 1.0 {
            peaks.push((value, frequency));
        }
    }
    peaks.sort_by(|a, b| b.0.total_cmp(&a.0));
    peaks.truncate(CHOICES);
    let pairs = peaks.iter().enumerate().flat_map(|(index, first)| {
        peaks[index + 1..].iter().filter_map(move |second| {
            let (a, b) = (first.1.length(), second.1.length());
            let sine = first.1.cross(second.1) / (a * b);
            (sine.abs() > SHAPE.0 && a.max(b) < SHAPE.1 * a.min(b)).then(|| Seed {
                strength: (first.0 * second.0).sqrt(),
                // Clockwise, like the axes of the photo.
                slopes: if sine > 0.0 {
                    [first.1, second.1]
                } else {
                    [second.1, first.1]
                },
            })
        })
    });
    pairs.max_by(|a, b| a.strength.total_cmp(&b.strength))
}

/// Column and row of a window.
type Key = (usize, usize);

/// All windows of a photo with something to see.
pub(crate) struct Windows {
    edges: Edges,
    columns: usize,
    rows: usize,
    windows: Vec<Option<Window>>,
}

impl Windows {
    pub(crate) fn new(image: &RgbImage) -> Self {
        let edges = Edges::new(image);
        let (columns, rows) = (edges.width / HOP + 1, edges.height() / HOP + 1);
        let taper = taper();
        let windows = (0..columns * rows)
            .into_par_iter()
            .map(|index| {
                Window::new(
                    &edges,
                    &taper,
                    (index % columns * HOP, index / columns * HOP),
                )
            })
            .collect();
        Self {
            edges,
            columns,
            rows,
            windows,
        }
    }

    fn get(&self, (column, row): Key) -> Option<&Window> {
        self.windows[row * self.columns + column].as_ref()
    }

    fn center((column, row): Key) -> Point {
        Point::new((column * HOP) as f32, (row * HOP) as f32)
    }

    /// Windows around `key`, up to `reach` steps away.
    fn around(&self, (column, row): Key, reach: usize) -> impl Iterator<Item = Key> {
        let near = |place: usize, limit: usize| {
            place.saturating_sub(reach)..(place + reach + 1).min(limit)
        };
        let columns = near(column, self.columns);
        near(row, self.rows).flat_map(move |row| columns.clone().map(move |column| (column, row)))
    }

    fn keys(&self) -> impl Iterator<Item = Key> {
        let columns = self.columns;
        (0..self.windows.len()).map(move |index| (index % columns, index / columns))
    }

    /// Lattices of anchors on the clearest square grids of `image` that extend over at least
    /// `least` windows.
    pub(crate) fn anchorages(&self, least: usize, image: &RgbImage) -> Vec<Anchorage> {
        let grids = self.grids(least.max(MIN_WINDOWS));
        grids
            .into_iter()
            .flat_map(|grid| grid.lattices(image))
            .collect()
    }

    /// Finds the clearest square grids that extend over at least `least` windows.
    fn grids(&self, least: usize) -> Vec<Grid> {
        /// Most grids, and most windows to start from.
        const LIMITS: (usize, usize) = (3, 6);
        let mut grids: Vec<Grid> = Vec::new();
        let mut seen = BTreeSet::new();
        let mut starts = 0;
        for (key, Seed { slopes, .. }) in self.seeds() {
            if grids.len() == LIMITS.0 || starts == LIMITS.1 {
                break;
            }
            let Some(window) = self.get(key).filter(|_| !seen.contains(&key)) else {
                continue;
            };
            starts += 1;
            let start = BTreeMap::from([(key, slopes.map(|slope| window.peak(slope)))]);
            let mut grid = Grid {
                pitch: Pitch::REGULAR,
                windows: self.track(start),
                anchors: Vec::new(),
            };
            let count = grid.windows.len();
            let is_known = grids.iter().any(|other| {
                let windows = grid.windows.keys();
                let common = windows.filter(|key| other.windows.contains_key(key));
                2 * common.count() > count
            });
            let is_new = count >= least && !is_known;
            if is_new {
                self.fill(&mut grid);
            }
            seen.extend(grid.windows.keys().copied());
            if is_new {
                grids.push(grid);
            }
        }
        grids
    }

    /// Windows with a grid, strongest first.
    fn seeds(&self) -> Vec<(Key, Seed)> {
        /// Only every second window in each direction is looked at, because they overlap.
        const STRIDE: usize = 2;
        let waves = std::array::from_fn(|index| turn(-(index as f32) / WINDOW as f32));
        let is_used = |(column, row): Key| column % STRIDE == 0 && row % STRIDE == 0;
        let spectra = self
            .windows
            .par_iter()
            .enumerate()
            .map(|(index, window)| {
                let window = window
                    .as_ref()
                    .filter(|_| is_used((index % self.columns, index / self.columns)))?;
                Some(window.spectrum(&waves))
            })
            .collect::<Vec<_>>();
        let keys = self
            .keys()
            .filter(|&key| is_used(key) && self.get(key).is_some())
            .collect::<Vec<_>>();
        let mut seeds = keys
            .into_par_iter()
            .filter_map(|key| {
                let mut sum = vec![0.0; WINDOW * WINDOW];
                let mut count = 0.0;
                for (column, row) in self.around(key, COMPANY) {
                    let Some(spectrum) = &spectra[row * self.columns + column] else {
                        continue;
                    };
                    count += 1.0;
                    for (sum, value) in sum.iter_mut().zip(spectrum) {
                        *sum += value;
                    }
                }
                for sum in &mut sum {
                    *sum /= count;
                }
                let seed = strongest_pair(&sum)?;
                (seed.strength > MIN_SEED_POWER).then_some((key, seed))
            })
            .collect::<Vec<_>>();
        seeds.sort_by(|a, b| b.1.strength.total_cmp(&a.1.strength));
        seeds
    }

    /// Both waves of the window at `key` next to the predicted ones, if the grid continues there.
    fn waves(&self, key: Key, predicted: &[Wave; 2], min_power: f32) -> Option<[Wave; 2]> {
        /// Largest relative change of a slope.
        const MAX_CHANGE: f32 = 0.12;
        let window = self.get(key)?;
        let mut waves = *predicted;
        let is_empty =
            |wave: &Wave| power(window.wave(wave.slope)) < 0.25 * min_power * window.total;
        if predicted.iter().any(is_empty) {
            return None;
        }
        for (wave, predicted) in waves.iter_mut().zip(predicted) {
            *wave = window.peak(predicted.slope);
            let stray = wave.position - predicted.position;
            let stray = stray - round(stray);
            wave.position = predicted.position + stray;
            let change = wave.slope.minus(predicted.slope).length();
            if wave.power < min_power
                || stray.abs() > MAX_STRAY
                || change > MAX_CHANGE * predicted.slope.length()
            {
                return None;
            }
        }
        Some(waves)
    }

    /// Follows a grid from window to window, starting at a known one.
    fn track(&self, starts: BTreeMap<Key, [Wave; 2]>) -> BTreeMap<Key, [Wave; 2]> {
        let mut windows = starts;
        let clearness = |waves: &[Wave; 2]| waves[0].power.min(waves[1].power);
        let steps = windows.iter().map(|(&from, waves)| Step {
            power: clearness(waves),
            from,
        });
        let mut steps = steps.collect::<BinaryHeap<_>>();
        while let Some(Step { from, .. }) = steps.pop() {
            let own: [Wave; 2] = windows[&from];
            for key in self.around(from, 1) {
                if windows.contains_key(&key) {
                    continue;
                }
                let offset = Self::center(key).minus(Self::center(from));
                let predicted = own.map(|wave| Wave {
                    position: wave.position + wave.slope.dot(offset),
                    ..wave
                });
                if let Some(waves) = self.waves(key, &predicted, MIN_POWER) {
                    windows.insert(key, waves);
                    steps.push(Step {
                        power: clearness(&waves),
                        from: key,
                    });
                }
            }
        }
        windows
    }

    /// Adds windows that agree with the surface through all others.
    fn fill(&self, grid: &mut Grid) {
        /// Rounds of adding windows and fitting the surface.
        const ROUNDS: usize = 2;
        for _ in 0..ROUNDS {
            let missing = self.keys().filter(|key| !grid.windows.contains_key(key));
            if self
                .extend(grid, missing.collect())
                .is_none_or(|count| count == 0)
            {
                return;
            }
        }
    }

    /// Surface through some anchors, given by lattice node and pixel, and all windows around
    /// them that continue the same grid, if anchors have this `pitch`.
    pub(crate) fn surface_from(
        &self,
        anchors: Vec<(Point, Point)>,
        pitch: Pitch,
    ) -> Option<Lattice> {
        /// Rounds of adding windows and fitting the surface.
        const ROUNDS: usize = 8;
        /// Farthest an anchor may lie from the surface, in squares.
        const MAX_ERROR: f32 = 0.35;
        let near = |pixel: f32, limit: usize| {
            ((pixel / HOP as f32).round().max(0.0) as usize).min(limit - 1)
        };
        let starts = anchors
            .iter()
            .map(|(_, pixel)| (near(pixel.x, self.columns), near(pixel.y, self.rows)))
            .collect::<Vec<_>>();
        let mut grid = Grid {
            pitch,
            windows: BTreeMap::new(),
            anchors,
        };
        self.extend(&mut grid, starts.clone())?;
        grid.windows
            .retain(|_, waves| waves.iter().all(|wave| wave.power > MIN_POWER));
        grid.windows = self.track(grid.windows);
        for _ in 0..ROUNDS {
            let known = starts.iter().chain(grid.windows.keys());
            let next = known
                .flat_map(|&key| self.around(key, 1))
                .filter(|key| !grid.windows.contains_key(key))
                .collect::<BTreeSet<_>>();
            if self.extend(&mut grid, next.into_iter().collect())? == 0 {
                break;
            }
        }
        let surface = grid.surface()?;
        if grid.windows.len() < MIN_WINDOWS {
            return Some(surface);
        }
        grid.anchors.retain(|&(node, pixel)| {
            let step = surface
                .pixel(node.plus(Point::new(0.5, 0.0)))
                .minus(surface.pixel(node.minus(Point::new(0.5, 0.0))));
            surface.pixel(node).minus(pixel).length()
                < MAX_ERROR * step.length() / pitch.squares() as f32
        });
        grid.surface()
    }

    /// A copy of the surface of `anchorage` that follows the square grid more closely around a
    /// square grid of lattice `nodes`, or `None` if that grid is mostly unclear.
    pub(crate) fn polished(
        &self,
        anchorage: &Anchorage,
        nodes: &[Point],
        known: &[bool],
    ) -> Option<Lattice> {
        /// Rounds of measuring and fitting.
        const ROUNDS: usize = 6;
        /// Smallest share of nodes with a clear grid.
        const MIN_SHARE: f32 = 0.125;
        /// Squares between the outermost nodes and the area that is looked at, which leaves out
        /// the border of the code.
        const MARGIN: f32 = 1.5;
        let (Some(first), Some(last)) = (nodes.first(), nodes.last()) else {
            return None;
        };
        let pitch = anchorage.pitch.squares() as f32;
        let margin = Point::new(MARGIN, MARGIN);
        let low = Point::new(first.x.min(last.x), first.y.min(last.y)).scaled(pitch);
        let high = Point::new(first.x.max(last.x), first.y.max(last.y)).scaled(pitch);
        let inside = (low.minus(margin), high.plus(margin));
        let mut polished = None;
        for _ in 0..ROUNDS {
            let surface = polished.as_ref().unwrap_or(&anchorage.surface);
            let mut strays = nodes
                .par_iter()
                .map(|&node| self.edges.stray((surface, pitch), node, inside))
                .collect::<Vec<_>>();
            let count = strays.iter().flatten().count();
            if (count as f32) < MIN_SHARE * nodes.len() as f32 {
                break;
            }
            unwrap(&mut strays, nodes.len().isqrt(), known);
            let pairs = nodes.iter().zip(strays).filter_map(|(&node, stray)| {
                let Stray {
                    squares,
                    frame: (right, down),
                    ..
                } = stray?;
                let shift = right.scaled(squares.x).plus(down.scaled(squares.y));
                Some((node, surface.pixel(node).plus(shift)))
            });
            polished = Some(surface.bent_through(&pairs.collect::<Vec<_>>()));
        }
        polished
    }

    /// Adds those of some windows that agree with the surface through all others, and returns
    /// their number, or `None` if there is no such surface.
    fn extend(&self, grid: &mut Grid, keys: Vec<Key>) -> Option<usize> {
        let surface = grid.surface()?;
        let plane = surface.plane.inverse()?;
        let pitch = grid.pitch.squares() as f32;
        let found = keys
            .into_par_iter()
            .filter_map(|key| {
                let predicted = predict((&surface, pitch), &plane, Self::center(key))?;
                Some((key, self.waves(key, &predicted, MIN_FILL_POWER)?))
            })
            .collect::<Vec<_>>();
        let count = found.len();
        grid.windows.extend(found);
        Some(count)
    }
}

/// Square coordinates of a surface, whose anchors are `pitch` squares apart, at a pixel. `plane`
/// is the inverse of its plane.
fn predict(
    (surface, pitch): (&Lattice, f32),
    plane: &Homography,
    pixel: Point,
) -> Option<[Wave; 2]> {
    /// Newton steps from the flat estimate.
    const STEPS: usize = 3;
    let mut node = plane.apply_visible(pixel)?;
    for _ in 0..STEPS {
        let error = surface.visible_pixel(node)?.minus(pixel);
        node = plane.apply_visible(surface.plane.apply(node).minus(error))?;
    }
    let beside = |dx: f32, dy: f32| {
        let at = surface.plane.apply(node).plus(Point::new(dx, dy));
        plane.apply(at).minus(node).scaled(pitch)
    };
    let (across, down) = (beside(1.0, 0.0), beside(0.0, 1.0));
    let square = node.scaled(pitch);
    let wave = |position: f32, slope: Point| Wave {
        slope,
        position,
        power: 0.0,
    };
    let waves = [
        wave(square.x, Point::new(across.x, down.x)),
        wave(square.y, Point::new(across.y, down.y)),
    ];
    waves
        .iter()
        .all(|wave| FREQUENCIES.contains(&wave.slope.length()))
        .then_some(waves)
}

/// A window whose neighbors are to be looked at. The clearest one comes first.
#[derive(Debug, Clone, Copy)]
struct Step {
    power: f32,
    from: Key,
}

impl PartialEq for Step {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Step {}

impl PartialOrd for Step {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Step {
    fn cmp(&self, other: &Self) -> Ordering {
        self.power
            .total_cmp(&other.power)
            .then(self.from.cmp(&other.from))
    }
}

/// A part of the photo in which squares are counted from a common, arbitrary origin.
struct Grid {
    /// Assumed distance between anchors.
    pitch: Pitch,
    windows: BTreeMap<Key, [Wave; 2]>,
    /// Lattice nodes and pixels of known anchors.
    anchors: Vec<(Point, Point)>,
}

impl Grid {
    /// Smooth surface through all windows, whose lattice nodes are one tile apart.
    fn surface(&self) -> Option<Lattice> {
        let tile = self.pitch.squares() as f32;
        let pairs = self.windows.iter().map(|(&key, [column, row])| {
            let node = Point::new(column.position / tile, row.position / tile);
            (node, Windows::center(key))
        });
        Lattice::through(
            &pairs
                .chain(self.anchors.iter().copied())
                .collect::<Vec<_>>(),
        )
    }

    /// Smallest rectangle of squares, by first column, first row and size, around all windows.
    fn bounds(&self) -> ((i32, i32), (usize, usize)) {
        /// Pixels around the middle of a window that count.
        const REACH: f32 = 0.6 * HALF as f32;
        let along = |axis: usize| {
            let ends = self.windows.values().map(|waves| {
                let reach = REACH * waves[axis].slope.length();
                (waves[axis].position - reach, waves[axis].position + reach)
            });
            let (low, high) = ends.fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), ends| {
                (low.min(ends.0), high.max(ends.1))
            });
            let first = low.floor() as i32;
            (
                first,
                ((high.ceil() as i32 - first) as usize).min(MAX_SQUARES),
            )
        };
        let (columns, rows) = (along(0), along(1));
        ((columns.0, rows.0), (columns.1, rows.1))
    }

    /// The most plausible lattices of anchors on this grid, best first.
    fn lattices(mut self, image: &RgbImage) -> Vec<Anchorage> {
        /// Most lattices of each pitch, and the least score of the others relative to the best.
        const CHOICES: (usize, f32) = (3, 0.6);
        let Some(surface) = self.surface() else {
            return Vec::new();
        };
        let (first, size) = self.bounds();
        let squares = Brightness::new(image, (&surface, self.pitch), first, size);
        // Wherever anchors stand, the grid of the squares is the same.
        let combs = Pitch::ALL.map(|pitch| {
            let side = pitch.squares();
            let mut combs = (0..side * side)
                .map(|index| (index % side, index / side))
                .map(|start| (squares.comb(start, pitch), start))
                .collect::<Vec<_>>();
            combs.sort_by(|a, b| b.0.total_cmp(&a.0));
            combs.truncate(CHOICES.0);
            combs
        });
        let best = combs.iter().map(|combs| combs[0].0).fold(0.0, f32::max);
        let mut lattices = Vec::new();
        for (pitch, mut combs) in Pitch::ALL.into_iter().zip(combs) {
            combs.retain(|comb| comb.0 > 0.0 && comb.0 >= CHOICES.1 * best);
            if combs.is_empty() {
                continue;
            }
            self.pitch = pitch;
            let Some(surface) = self.surface() else {
                continue;
            };
            lattices.extend(combs.into_iter().filter_map(|(_, start)| {
                let node = |first: i32, start: usize| {
                    (first + start as i32 + (ANCHOR / 2) as i32) as f32 / pitch.squares() as f32
                };
                let origin = Point::new(node(first.0, start.0), node(first.1, start.1));
                Some(Anchorage {
                    surface: surface.moved(origin)?,
                    pitch,
                    columns: (size.0 - start.0).div_ceil(pitch.squares()),
                    agreements: squares.agreements(start, pitch).collect(),
                    doubt: 0.0,
                })
            }));
        }
        lattices
    }
}

/// A lattice whose geometry is known, while its anchors may be damaged.
#[derive(Debug, Clone)]
pub(crate) struct Anchorage {
    pub(crate) surface: Lattice,
    /// Distance between its anchors.
    pub(crate) pitch: Pitch,
    /// Nodes per row, from the origin of the lattice on.
    pub(crate) columns: usize,
    /// How well each node agrees with an anchor, from -1 to 1. The sign tells the direction of
    /// the bright quadrants. `None` outside of the photo.
    pub(crate) agreements: Vec<Option<f32>>,
    /// Evidence, in nats, that codes need in addition, because many lattices were tried.
    pub(crate) doubt: f32,
}

impl Anchorage {
    /// Largest evidence, in nats, that the anchors of any code can give.
    pub(crate) fn evidence(&self) -> f32 {
        let agreements = self.agreements.iter().flatten();
        let nats = agreements.map(|&agreement| {
            let [positive, negative] = anchor_nats(agreement);
            positive.max(negative).max(0.0)
        });
        nats.sum()
    }

    /// Looks for anchors of some pitch on a surface, at some `nodes` of its lattice and around
    /// them.
    pub(crate) fn around<'a>(
        (surface, pitch): (&Lattice, Pitch),
        nodes: impl Iterator<Item = &'a (i32, i32)>,
        image: &RgbImage,
    ) -> Option<Self> {
        /// Lattice steps beyond the outermost nodes.
        const REACH: i32 = 2;
        /// Any few crossings form a lattice.
        const DOUBT: f32 = 12.0;
        let (left, top, right, bottom) = bounds(nodes);
        let count = |low: i32, high: i32| (high - low + 2 * REACH + 1) as usize;
        let columns = count(left, right);
        let start = |low: i32| (low - REACH) * pitch.squares() as i32 - (ANCHOR / 2) as i32;
        let side = |count: usize| (count - 1) * pitch.squares() + ANCHOR;
        let size = (side(columns), side(count(top, bottom)));
        let squares = Brightness::new(image, (surface, pitch), (start(left), start(top)), size);
        Some(Self {
            surface: surface.moved(node((left - REACH, top - REACH)))?,
            pitch,
            columns,
            agreements: squares.agreements((0, 0), pitch).collect(),
            doubt: DOUBT,
        })
    }

    /// Whether the code seems to be uncovered around a node.
    pub(crate) fn is_open(&self, node: (i32, i32)) -> bool {
        /// Agreement that shows an anchor.
        const FOUND: f32 = 0.4;
        /// Anchors, out of nine, that show that the middle one is only damaged.
        const NEAR: usize = 4;
        let rows = (self.agreements.len() / self.columns) as i32;
        let is_found = |&(column, row): &(i32, i32)| {
            let columns = self.columns as i32;
            (0..columns).contains(&column)
                && (0..rows).contains(&row)
                && self.agreements[(row * columns + column) as usize]
                    .is_some_and(|agreement| agreement.abs() > FOUND)
        };
        is_found(&node) || nodes_around(node, 1).filter(is_found).count() >= NEAR
    }
}

/// How well the photo agrees with an anchor at `node` of a lattice with the regular pitch, from -1
/// to 1. The middle of an anchor with a smaller pitch looks the same.
pub(crate) fn anchor_agreement(
    image: &RgbImage,
    pixel: impl Fn(Point) -> Option<Point>,
    node: Point,
) -> Option<f32> {
    /// Variance that is added, so that noise in plain areas does not count.
    const FLOOR: f32 = 0.02;
    let mut values = [[0.0; ANCHOR]; ANCHOR];
    for (row, line) in values.iter_mut().enumerate() {
        for (column, value) in line.iter_mut().enumerate() {
            let offset = |index: usize| (index as f32 - 1.5) / TILE as f32;
            let at = pixel(node.plus(Point::new(offset(column), offset(row))))?;
            *value = brightness_at(image, at)?;
        }
    }
    Some(correlation(&values, FLOOR))
}

/// Luma of the photo at a point, times four, or `None` outside of it.
fn brightness_at(image: &RgbImage, at: Point) -> Option<f32> {
    let limits = (image.width() as f32 - 1.0, image.height() as f32 - 1.0);
    let at = at.minus(Point::new(0.5, 0.5));
    let is_inside = (0.0..=limits.0).contains(&at.x) && (0.0..=limits.1).contains(&at.y);
    is_inside.then(|| {
        let [r, g, b] = interpolate(image, at);
        r + 2.0 * g + b
    })
}

/// Normalized correlation of `values` with an anchor whose first square is bright.
fn correlation<'a>(values: impl IntoIterator<Item = &'a [f32; ANCHOR]>, floor: f32) -> f32 {
    const COUNT: f32 = (ANCHOR * ANCHOR) as f32;
    let (mut sum, mut squared, mut contrast) = (0.0, 0.0, 0.0);
    for (down, line) in values.into_iter().enumerate() {
        for (across, value) in line.iter().enumerate() {
            let is_first = (down < ANCHOR / 2) == (across < ANCHOR / 2);
            sum += value;
            squared += value * value;
            contrast += if is_first { *value } else { -value };
        }
    }
    let variance = squared / COUNT - (sum / COUNT).powi(2) + floor;
    contrast / COUNT / variance.max(1e-9).sqrt()
}

/// Luma of a rectangle of squares, or not a number outside of the photo.
struct Brightness {
    columns: usize,
    rows: usize,
    values: Vec<f32>,
    variance: f32,
}

impl Brightness {
    fn new(
        image: &RgbImage,
        (surface, pitch): (&Lattice, Pitch),
        first: (i32, i32),
        (columns, rows): (usize, usize),
    ) -> Self {
        let steps = |first: i32, count: usize| Steps {
            first: (first as f32 + 0.5) / pitch.squares() as f32,
            step: 1.0 / pitch.squares() as f32,
            count,
        };
        let raster = surface.raster((steps(first.0, columns), steps(first.1, rows)), 1.0);
        let values = (0..rows)
            .flat_map(|row| raster.row(row))
            .map(|at| brightness_at(image, at).unwrap_or(f32::NAN))
            .collect::<Vec<_>>();
        let (mut sum, mut squared, mut count) = (0.0, 0.0, 1e-6);
        for value in values.iter().filter(|value| !value.is_nan()) {
            sum += value;
            squared += value * value;
            count += 1.0;
        }
        let mean: f32 = sum / count;
        Self {
            columns,
            rows,
            values,
            variance: squared / count - mean * mean,
        }
    }

    /// Normalized correlation of the squares from `(column, row)` on with an anchor whose first
    /// square is bright.
    fn agreement(&self, (column, row): (usize, usize)) -> Option<f32> {
        /// Share of the photo's variance that is added, so that noise in plain areas does not
        /// count.
        const FLOOR: f32 = 0.05;
        if column + ANCHOR > self.columns || row + ANCHOR > self.rows {
            return None;
        }
        let lines = self.values[row * self.columns + column..].chunks(self.columns);
        let lines = lines.take(ANCHOR).filter_map(|line| line.first_chunk());
        let agreement = correlation(lines, FLOOR * self.variance);
        (!agreement.is_nan()).then_some(agreement)
    }

    /// Agreements at all nodes of the lattice whose first anchor starts at `start`.
    fn agreements(&self, start: (usize, usize), pitch: Pitch) -> impl Iterator<Item = Option<f32>> {
        let rows = (start.1..self.rows).step_by(pitch.squares());
        let columns = (start.0..self.columns).step_by(pitch.squares());
        rows.flat_map(move |row| columns.clone().map(move |column| (column, row)))
            .map(|place| self.agreement(place))
    }

    /// Evidence that there are anchors at the nodes of a lattice.
    fn comb(&self, start: (usize, usize), pitch: Pitch) -> f32 {
        /// Mean square of the correlation with random squares.
        const CHANCE: f32 = 1.0 / (ANCHOR * ANCHOR) as f32;
        let (mut sum, mut count) = (0.0, 0.0);
        for agreement in self.agreements(start, pitch).flatten() {
            sum += agreement * agreement - CHANCE;
            count += 1.0;
        }
        sum / f32::max(count, 1.0).sqrt()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::mix;

    /// Pixels per square.
    const SQUARE: f32 = 2.7;

    /// Square coordinates of a pixel in [`photo`], whose grid is turned and gently bent.
    fn square(at: Point) -> Point {
        let (sin, cos) = 0.3_f32.sin_cos();
        let bend = 0.6 * (at.x / 60.0).sin();
        Point::new(
            (cos * at.x + sin * at.y) / SQUARE + 20.0,
            (cos * at.y - sin * at.x) / SQUARE + 80.0 + bend,
        )
    }

    /// Random squares, among which anchors stand at whole tiles.
    fn photo() -> RgbImage {
        let color = |place: Point| {
            let (column, row) = (place.x.floor() as i64, place.y.floor() as i64);
            let (x, y) = (column.rem_euclid(TILE as i64), row.rem_euclid(TILE as i64));
            if x < 4 && y < 4 {
                return [if (x < 2) == (y < 2) { 250.0 } else { 10.0 }; 3];
            }
            let bits = mix(&[column as u64, row as u64]);
            [0, 1, 2].map(|channel| {
                if bits >> channel & 1 == 1 {
                    250.0
                } else {
                    10.0
                }
            })
        };
        RgbImage::from_fn(300, 260, |x, y| {
            let samples = (0..16).map(|index| {
                let offset = |place: u32| (place as f32 + 0.5) / 4.0;
                let at = Point::new(x as f32 + offset(index % 4), y as f32 + offset(index / 4));
                color(square(at))
            });
            let sum = samples.fold([0.0; 3], |sum: Color, color| {
                [0, 1, 2].map(|channel| sum[channel] + color[channel])
            });
            image::Rgb(sum.map(|value| (value / 16.0) as u8))
        })
    }

    /// Distance, in squares, from the nearest place where the grid lines up with `lattice`.
    fn error(lattice: &Lattice, node: Point) -> f32 {
        let place = square(lattice.pixel(node)).minus(node.scaled(TILE as f32));
        Point::new(place.x - place.x.round(), place.y - place.y.round()).length()
    }

    #[test]
    fn transforms_find_waves() {
        let waves = std::array::from_fn(|index| turn(-(index as f32) / WINDOW as f32));
        let mut line = std::array::from_fn(|index| turn(5.0 * index as f32 / WINDOW as f32));
        transform(&mut line, &waves);
        for (index, value) in line.into_iter().enumerate() {
            let expected = if index == 5 { WINDOW as f32 } else { 0.0 };
            assert!((power(value).sqrt() - expected).abs() < 1e-3, "{index}");
        }
    }

    #[test]
    fn blocks_are_removed() {
        let mut values = (0..48 * 32)
            .map(|index| ((index / 48 % 16) * (index % 48 % 16)) as f32)
            .collect::<Vec<_>>();
        remove_blocks(&mut values, 48);
        assert!(values.iter().all(|value| value.abs() < 1e-3));
    }

    #[test]
    fn unwrapping_removes_whole_squares() {
        let stray = |x: f32, power: f32| {
            Some(Stray {
                squares: Point::new(x, 0.0),
                frame: (Point::default(), Point::default()),
                power,
            })
        };
        // The shift grows steadily, but only its fraction was seen.
        let mut strays = [0.1, 0.4, -0.3, 0.0, 0.3, -0.4].map(|x| stray(x, 1.0 - x.abs()));
        let is_known = [true, false, false, false, false, false];
        unwrap(&mut strays, 6, &is_known);
        for (stray, expected) in strays.iter().zip([0.1, 0.4, 0.7, 1.0, 1.3, 1.6]) {
            let found = stray.expect("none was removed").squares.x;
            assert!((found - expected).abs() < 1e-5, "{found} {expected}");
        }
    }

    #[test]
    fn grids_and_their_anchors_are_found() {
        let image = photo();
        let anchorages = Windows::new(&image).anchorages(1, &image);
        let best = anchorages.first().expect("a grid");
        assert!(best.evidence() > 30.0, "{}", best.evidence());
        for row in 1..4 {
            for column in 1..4 {
                // The middle of an anchor lies two squares after its start.
                let node = Point::new(column as f32, row as f32);
                let pixel = best.surface.pixel(node);
                let place = square(pixel)
                    .minus(Point::new(2.0, 2.0))
                    .scaled(1.0 / TILE as f32);
                let error = Point::new(place.x - place.x.round(), place.y - place.y.round());
                assert!(error.length() * (TILE as f32) < 0.35, "{node:?} {error:?}");
            }
        }
    }

    #[test]
    fn plain_photos_have_no_grid() {
        let image = RgbImage::from_fn(300, 260, |x, y| image::Rgb([(x / 3 + y / 4) as u8; 3]));
        assert!(Windows::new(&image).anchorages(1, &image).is_empty());
    }

    #[test]
    fn polishing_follows_the_grid() {
        let windows = Windows::new(&photo());
        let nodes = (0..49)
            .map(|index| Point::new((index % 7) as f32, (index / 7) as f32))
            .map(|node| node.scaled(1.0 / 3.0).plus(Point::new(2.0, 4.0)))
            .collect::<Vec<_>>();
        // A plane that ignores the bend.
        let flat = Homography::fit(
            &[(0.0, 0.0), (300.0, 0.0), (300.0, 260.0), (0.0, 260.0)].map(|(x, y)| {
                let pixel = Point::new(x, y);
                let place = square(Point::new(0.0, y).plus(Point::new(x, 0.0)));
                let bend = Point::new(0.0, 0.6 * (x / 60.0).sin());
                (place.minus(bend).scaled(1.0 / TILE as f32), pixel)
            }),
        )
        .expect("four corners");
        let pairs = nodes.iter().map(|&node| (node, flat.apply(node)));
        let start = Lattice::through(&pairs.collect::<Vec<_>>()).expect("a plane");
        let anchorage = Anchorage {
            surface: start,
            pitch: Pitch::REGULAR,
            columns: 1,
            agreements: Vec::new(),
            doubt: 0.0,
        };
        let polished = windows
            .polished(&anchorage, &nodes, &[false; 49])
            .expect("a clear grid");
        let typical = |lattice: &Lattice| {
            nodes.iter().map(|&node| error(lattice, node)).sum::<f32>() / nodes.len() as f32
        };
        assert!(typical(&polished) < 0.1, "{}", typical(&polished));
        assert!(typical(&polished) < 0.5 * typical(&anchorage.surface));
    }

    #[test]
    fn anchors_agree_with_the_lattice_in_place() {
        let image = photo();
        let flat = |node: Point| {
            // Newton steps invert the map from pixels to squares.
            let target = node.scaled(TILE as f32).plus(Point::new(2.0, 2.0));
            let mut pixel = Point::new(150.0, 130.0);
            for _ in 0..8 {
                let error = target.minus(square(pixel)).scaled(SQUARE);
                let (sin, cos) = 0.3_f32.sin_cos();
                let step = Point::new(cos * error.x - sin * error.y, sin * error.x + cos * error.y);
                pixel = pixel.plus(step);
            }
            Some(pixel)
        };
        let agreement = |x: f32| anchor_agreement(&image, flat, Point::new(x, 5.0));
        assert!(agreement(4.0).is_some_and(|agreement| agreement > 0.8));
        assert!(agreement(4.5).is_some_and(|agreement| agreement < 0.6));
        assert_eq!(agreement(40.0), None);
    }
}
