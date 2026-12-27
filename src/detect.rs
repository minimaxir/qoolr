//! Finds anchor crossings and assembles them into a lattice.
//!
//! Each anchor is a place where two black and two white quadrants meet. A ring of 16
//! samples around such a point goes bright, dark, bright, dark, which no edge, line or
//! blob does, so crossings can be recognized at any rotation without knowing the
//! code's size. Crossings that sit at regular steps along each other's edges are
//! then grown into a lattice, so detection survives losing any part of the code.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::f32::consts::PI;
use std::ops::Range;

use crate::parallel::prelude::*;

use crate::geometry::{Homography, Point, Quad, Raster, Sheet, Steps, median, vertex};
use crate::layout::{ANCHOR, MAX_TILES, Pitch, SHEET_GAP, Size};

/// Ring of 16 samples; entry `n + 8` is opposite entry `n`.
type Ring = [(isize, isize); 16];

const SMALL_RING: Ring = ring([(3, 0), (3, 1), (2, 2), (1, 3)]);
const LARGE_RING: Ring = ring([(4, 0), (4, 2), (3, 3), (2, 4)]);

/// Completes a quarter turn of ring offsets by rotating it three times.
const fn ring(quarter: [(isize, isize); 4]) -> Ring {
    let mut offsets = [(0, 0); 16];
    let mut index = 0;
    while index < 16 {
        let (x, y) = if index < 4 {
            quarter[index]
        } else {
            let (x, y): (isize, isize) = offsets[index - 4];
            (-y, x)
        };
        offsets[index] = (x, y);
        index += 1;
    }
    offsets
}

/// Detector scale: a sample ring and the square sizes, in pixels, it is tuned for.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Scale {
    ring: &'static Ring,
    pub(crate) square_range: (f32, f32),
}

impl Scale {
    /// Distances between neighboring anchors, in pixels, for codes with the regular pitch and
    /// for those with a smaller one.
    pub(crate) fn step_ranges(self) -> [(f32, f32); 2] {
        // Steps along the longer side of stretched squares exceed those along the shorter one.
        let range = |smallest: Pitch, largest: Pitch| {
            (
                0.75 * self.square_range.0 * smallest.squares() as f32,
                1.35 * self.square_range.1 * largest.squares() as f32,
            )
        };
        let [smallest, _, largest, regular] = Pitch::ALL;
        [range(regular, regular), range(smallest, largest)]
    }
}

/// Both ring sizes; together they cover one octave of square sizes.
pub(crate) const SCALES: [Scale; 2] = [
    Scale {
        ring: &LARGE_RING,
        square_range: (1.9, 3.7),
    },
    Scale {
        ring: &SMALL_RING,
        square_range: (1.3, 2.6),
    },
];

/// Pixels added around the image, as many as a ring reaches, so that anchors at its very edge
/// are found.
const PADDING: usize = 4;
/// Pixels handled by one task in simple loops. Smaller ones cost more to hand out than they
/// save, because sleeping threads have to wake up first.
pub(crate) const GRAIN: usize = 1 << 20;
/// The same for the search for crossings.
const SEARCH_GRAIN: usize = 1 << 18;
/// Crossings examined by one task.
const CROSSING_GRAIN: usize = 4096;
/// Seeds handled by one task.
const SEED_GRAIN: usize = 16;
/// Fewest rows examined together. Every group needs a few more around it.
const MIN_BAND: usize = 32;
/// Distance from a crossing within which nothing may respond more strongly.
const PEAK_REACH: usize = 2;
/// Neighboring pixels that are dismissed together if none of them responds.
const PEAK_BLOCK: usize = 32;
/// Response below which a crossing is indistinguishable from noise.
const MIN_RESPONSE: i16 = 40;
/// The image is split into square regions of this many of the shortest lattice steps, each with
/// its own quota. Regions smaller than any code keep busy backgrounds and larger codes from
/// crowding out a small one, however large the image is.
const REGION_STEPS: f32 = 2.0;
/// Strongest crossings kept per region.
const CROSSINGS_PER_REGION: usize = 100;
/// Lattices returned per image, unless more codes are wanted.
const MIN_LATTICE_LIMIT: usize = 256;
/// Duplicates are dropped when there are this many times more lattices than returned.
const CROWD: usize = 4;
/// Anchors placed per image and scale before giving up. A dozen megapixels of noise take a
/// sixth of this; it bounds the time for endlessly repetitive images.
const MAX_EFFORT: usize = 1_000_000;
/// Farthest lattice coordinate from a seed: the largest code, wherever the seed is.
pub(crate) const MAX_COORDINATE: i32 = MAX_TILES as i32 + 1;
/// Range of lattice step lengths, relative to the seed's, that perspective can cause.
const STEP_RATIO: std::ops::Range<f32> = 0.4..2.5;
/// Strongest crossings around a seed that may be its neighbors.
const NEIGHBOR_CHOICES: usize = 16;
/// Pairs of neighbors tried per seed.
const GROWTHS_PER_SEED: usize = 16;
/// Sine of the sharpest angle at which the lattice axes may appear to meet.
const MIN_EDGE_SINE: f32 = 0.6;
/// Seeds grown at the same time, for the first and for the later batches. In a clear photo,
/// the first one finds everything.
const FIRST_BATCH: usize = 1;
const LAST_BATCH: usize = 64;
/// Fewest anchors that make a credible lattice.
const MIN_ANCHORS: usize = 7;
/// The same for the first attempt to bridge gaps between anchors.
const MIN_BRIDGED: usize = 5;
/// Steps from a lattice node to its neighbors, two along each axis.
const NEXT_NODES: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];
/// Steps between anchors that are bridged.
const BRIDGE_REACH: i32 = 2;
/// Fewest anchors whose fit to a single plane is unlikely to be chance.
const MIN_PLANAR_ANCHORS: usize = 16;
/// Largest typical irregularity of a lattice, as a share of its step. Most chance
/// alignments exceed it.
const MAX_IRREGULARITY: f32 = 0.06;
/// Improbability, in nats, that makes a lattice worth reading in a second search.
const MIN_SURPRISE: f32 = 16.0;
/// Rounds of adding and dropping anchors.
const REFINEMENTS: usize = 4;
/// Resistance of the lattice surface to bending.
const LATTICE_STIFFNESS: f32 = 0.1;
/// Weakest crossing, relative to its seed, from which a lattice may grow. Anchors have
/// full black-and-white contrast, so look-alikes among the data are mostly weaker.
const GROWTH_STRENGTH: f32 = 0.4;
/// Weakest crossing accepted once the lattice predicts its position.
const FILL_STRENGTH: f32 = 0.25;
/// Allowed distance from the predicted position, as a share of the lattice step.
const POSITION_TOLERANCE: f32 = 0.12;
/// The same for the first few anchors after a corner.
const CONTINUATION_TOLERANCE: f32 = 0.06;
/// Least distance to the edge of the photo, as a share of the lattice step. Closer
/// anchors would be cut off, and what looks like one is an artifact of the edge.
const MIN_MARGIN: f32 = 0.08;
/// Least [agreement](agreement) between a crossing's edges and the lattice axes, which may
/// differ by 0.35 radians.
const MIN_AGREEMENT: f32 = 0.17;
/// The same for the first two neighbors of a seed and half the angle.
const MIN_CORNER_AGREEMENT: f32 = 0.765;

/// How a lattice continues from one anchor to the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Growth {
    /// Step by step, along curved surfaces too.
    Steady,
    /// The same, but from more seeds and with less regard to their strength.
    Thorough,
    /// The same, but without lattices that may be chance.
    Strict,
    /// Across gaps, also without lattices that may be chance. Takes several times as long.
    Bridging,
}

/// How much evidence a lattice needs to grow.
struct Limits {
    /// Seeds per region of the photo.
    seeds: usize,
    /// Anchors placed per image and scale before giving up.
    effort: usize,
    /// Weakest crossing, relative to its seed, from which a lattice may grow.
    strength: f32,
    /// Allowed distance of the first few anchors after a corner from where they are predicted, as
    /// a share of the lattice step.
    continuation: f32,
    /// The same for the anchors after them.
    position: f32,
    /// Largest typical irregularity, as a share of the lattice step.
    irregularity: f32,
    /// Fewest anchors that may be judged by their fit to a plane.
    planar_anchors: usize,
}

/// Limits that rule out nearly all chance finds early.
const STRICT_LIMITS: Limits = Limits {
    seeds: 1,
    effort: MAX_EFFORT,
    strength: GROWTH_STRENGTH,
    continuation: CONTINUATION_TOLERANCE,
    position: POSITION_TOLERANCE,
    irregularity: MAX_IRREGULARITY,
    planar_anchors: MIN_PLANAR_ANCHORS,
};

/// Limits that also let through the few, imprecise anchors of a tiny code, seen from a steep
/// angle and among touching tiles that look much like anchors and may be stronger. Images that need
/// more effort than this are repetitive and hardly ever show another code.
const LOOSE_LIMITS: Limits = Limits {
    seeds: 8,
    effort: 10_000,
    strength: FILL_STRENGTH,
    continuation: 0.2,
    position: 0.2,
    irregularity: 0.12,
    planar_anchors: 8,
};

impl Growth {
    fn limits(self) -> &'static Limits {
        match self {
            Self::Thorough => &LOOSE_LIMITS,
            Self::Steady | Self::Strict | Self::Bridging => &STRICT_LIMITS,
        }
    }

    /// True if small codes among dense clutter are wanted, although they look like chance.
    fn keeps_chance(self) -> bool {
        matches!(self, Self::Steady | Self::Thorough)
    }
}

/// Grayscale image as rows of 8-bit luma. Continues the outermost pixels by [`PADDING`]
/// pixels on every side.
#[derive(Debug, Clone)]
pub(crate) struct Gray {
    /// Size without padding.
    pub(crate) width: usize,
    pub(crate) height: usize,
    padded: Vec<u8>,
}

impl Gray {
    /// Lets `fill(y, line)` write every line.
    pub(crate) fn new(
        (width, height): (usize, usize),
        fill: impl Fn(usize, &mut [u8]) + Sync,
    ) -> Self {
        if width == 0 || height == 0 {
            return Self {
                width,
                height,
                padded: Vec::new(),
            };
        }
        let stride = width + 2 * PADDING;
        let mut padded = vec![0; stride * (height + 2 * PADDING)];
        padded
            .par_chunks_exact_mut(stride)
            .enumerate()
            .with_min_len(GRAIN.div_ceil(stride))
            .for_each(|(y, line)| {
                let y = y.saturating_sub(PADDING).min(height - 1);
                fill(y, &mut line[PADDING..][..width]);
                let ends = (line[PADDING], line[PADDING + width - 1]);
                line[..PADDING].fill(ends.0);
                line[PADDING + width..].fill(ends.1);
            });
        Self {
            width,
            height,
            padded,
        }
    }

    fn stride(&self) -> usize {
        self.width + 2 * PADDING
    }

    /// The line `offset` below line `y`, with one more pixel at either end.
    pub(crate) fn around(&self, y: usize, offset: isize) -> &[u8] {
        let line = (y + PADDING).saturating_add_signed(offset) * self.stride();
        &self.padded[line + PADDING - 1..][..self.width + 2]
    }

    /// Number of pixels without padding.
    pub(crate) fn area(&self) -> usize {
        self.width * self.height
    }
}

/// A point where four alternating quadrants meet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Crossing {
    pub(crate) position: Point,
    /// Direction through the bright quadrants, in `[0, PI)`.
    pub(crate) bright_axis: f32,
    /// Unit vector at four times that angle, the same for all four quadrants.
    pub(crate) turn: Point,
    strength: f32,
    /// Distance to the nearest edge of the photo.
    margin: f32,
    /// True for the strongest crossings of each image region.
    is_seed: bool,
}

impl Crossing {
    /// An isolated crossing in an endless photo.
    pub(crate) fn new(position: Point, bright_axis: f32, strength: f32) -> Self {
        let (sin, cos) = (4.0 * bright_axis).sin_cos();
        Self {
            position,
            bright_axis,
            turn: Point::new(cos, sin),
            strength,
            margin: f32::INFINITY,
            is_seed: true,
        }
    }
}

/// Anchors with integer lattice coordinates, in an arbitrary orientation and origin.
#[derive(Debug, Clone)]
pub(crate) struct Lattice {
    pub(crate) anchors: BTreeMap<(i32, i32), Crossing>,
    /// Lattice coordinates to pixels for the best-fitting plane.
    pub(crate) plane: Homography,
    /// Departure of the real surface from the plane, from the point `first` on.
    shifts: Vec<Point>,
    sheet: Sheet,
    first: Point,
}

/// Finds all crossings outside the `finished` areas, strongest first.
pub(crate) fn find_crossings(gray: &Gray, scale: Scale, finished: &[Quad]) -> Vec<Crossing> {
    if gray.width <= 2 || gray.height <= 2 {
        return Vec::new();
    }
    let rows = gray.height - 2;
    let band = SEARCH_GRAIN.div_ceil(gray.width).max(MIN_BAND);
    let mut crossings = (0..rows.div_ceil(band))
        .into_par_iter()
        .flat_map_iter(|index| {
            let first = 1 + index * band;
            let rows = first..(first + band).min(rows + 1);
            crossings_in(gray, scale.ring, rows, finished)
        })
        .collect::<Vec<_>>();
    crossings.sort_by(|a, b| b.strength.total_cmp(&a.strength));
    crossings
}

/// Keeps the strongest of the `crossings` in every region of a photo with the given size, and
/// marks as many of each as `growth` needs as seeds. `least_step` is the shortest distance between
/// anchors, in pixels.
///
/// `crossings` must be sorted by strength.
pub(crate) fn select_crossings(
    crossings: &[Crossing],
    least_step: f32,
    (width, height): (usize, usize),
    growth: Growth,
) -> Vec<Crossing> {
    let (width, height) = (width as f32, height as f32);
    let region = REGION_STEPS * least_step;
    let regions = |length: f32| (length / region) as usize + 1;
    let columns = regions(width);
    let mut counts = vec![0; columns * regions(height)];
    crossings
        .iter()
        .filter_map(|crossing| {
            let column = (crossing.position.x.clamp(0.0, width) / region) as usize;
            let row = (crossing.position.y.clamp(0.0, height) / region) as usize;
            let count = &mut counts[row * columns + column];
            *count += 1;
            (*count <= CROSSINGS_PER_REGION).then_some(Crossing {
                is_seed: *count <= growth.limits().seeds,
                ..*crossing
            })
        })
        .collect()
}

/// Finds the crossings in some `rows`, without the `finished` areas.
#[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
fn crossings_in(gray: &Gray, ring: &Ring, rows: Range<usize>, finished: &[Quad]) -> Vec<Crossing> {
    let width = gray.width;
    // Peaks are compared with the rows around them.
    let first = rows.start as isize - PEAK_REACH as isize;
    let mut response = Response {
        stride: width + 2 * PEAK_REACH,
        first,
        values: vec![0; (width + 2 * PEAK_REACH) * (rows.len() + 2 * PEAK_REACH)],
    };
    let spans = |y: isize| open_spans(finished, y as f32 + 0.5, width);
    for y in first.max(0)..(rows.end + PEAK_REACH).min(gray.height) as isize {
        for span in spans(y) {
            let start = response.index(span.start as isize, y);
            ring_response(
                gray,
                ring,
                (span.start, y),
                &mut response.values[start..][..span.len()],
            );
        }
    }
    let mut crossings = Vec::new();
    for y in rows {
        for span in spans(y as isize) {
            for start in span.clone().step_by(PEAK_BLOCK) {
                let block = start..(start + PEAK_BLOCK).min(span.end);
                let from = response.index(start as isize, y as isize);
                let values = &response.values[from..][..block.len()];
                if values.iter().fold(0, |peak, &value| peak.max(value)) < MIN_RESPONSE {
                    continue;
                }
                crossings.extend(
                    block
                        .filter(|x| (1..width - 1).contains(x))
                        .filter_map(|x| {
                            let place = (x as isize, y as isize);
                            if !response.is_peak(place) {
                                return None;
                            }
                            let crossing = crossing_at(gray, &response, ring, place);
                            let is_finished = |area: &Quad| area.contains(crossing.position);
                            (!finished.iter().any(is_finished)).then_some(crossing)
                        }),
                );
            }
        }
    }
    crossings
}

/// Parts of a line at height `y` whose crossings may lie outside all `finished` areas.
fn open_spans(finished: &[Quad], y: f32, width: usize) -> Vec<Range<usize>> {
    /// Pixels around an area that decide about the peaks at its edge.
    const MARGIN: f32 = PEAK_REACH as f32 + 1.0;
    let mut hidden = finished
        .iter()
        .filter_map(|area| {
            let spans = [y - MARGIN, y + MARGIN].map(|y| area.span(y));
            let (left, right) = (spans[0]?.0.max(spans[1]?.0), spans[0]?.1.min(spans[1]?.1));
            let hidden = (left + MARGIN).max(0.0) as usize..(right - MARGIN).max(0.0) as usize;
            (!hidden.is_empty()).then_some(hidden)
        })
        .collect::<Vec<_>>();
    hidden.sort_unstable_by_key(|span| span.start);
    let mut open = Vec::with_capacity(hidden.len() + 1);
    let mut start = 0;
    for span in hidden {
        open.push(start..span.start.min(width));
        start = start.max(span.end);
    }
    open.push(start..width);
    open.retain(|span| !span.is_empty());
    open
}

/// Ring responses of a band of rows, with a border of zeros.
struct Response {
    stride: usize,
    /// Number of the first row.
    first: isize,
    values: Vec<i16>,
}

impl Response {
    fn index(&self, x: isize, y: isize) -> usize {
        ((y - self.first) * self.stride as isize + x + PEAK_REACH as isize) as usize
    }

    fn is_peak(&self, (x, y): (isize, isize)) -> bool {
        const REACH: isize = PEAK_REACH as isize;
        let value = self.values[self.index(x, y)];
        value >= MIN_RESPONSE
            && (y - REACH..=y + REACH).all(|row| {
                let line = &self.values[self.index(x - REACH, row)..][..2 * PEAK_REACH + 1];
                (x - REACH..).zip(line).all(|(column, &other)| {
                    // Ties go to the first pixel in reading order.
                    other < value || (other == value && (row, column) >= (y, x))
                })
            })
    }
}

/// Scores the pixels from `(x, y)` on: quadrant alternation minus edge-like and blob-like
/// evidence.
fn ring_response(gray: &Gray, ring: &Ring, (x, y): (usize, isize), output: &mut [i16]) {
    let count = output.len();
    let line = |(dx, dy): (isize, isize)| {
        let row = (y + dy + PADDING as isize) * gray.stride() as isize;
        &gray.padded[(row + x as isize + dx + PADDING as isize) as usize..][..count]
    };
    let samples: [&[u8]; 16] = std::array::from_fn(|index| line(ring[index]));
    let near = [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)].map(line);
    for (x, output) in output.iter_mut().enumerate() {
        let opposite: [u16; 8] =
            std::array::from_fn(|n| u16::from(samples[n][x]) + u16::from(samples[n + 8][x]));
        let edge = (0..8)
            .map(|n| u16::from(samples[n][x].abs_diff(samples[n + 8][x])))
            .sum::<u16>();
        let alternation = (0..4)
            .map(|n| opposite[n].abs_diff(opposite[n + 4]))
            .sum::<u16>();
        let total = opposite.iter().sum::<u16>();
        let center = near.iter().map(|line| u16::from(line[x])).sum::<u16>();
        // 16/5 of the five center samples should match the ring total.
        let blob = total.abs_diff((center * 13) >> 2);
        *output = alternation as i16 - edge as i16 - blob as i16;
    }
}

/// Measures a peak's subpixel position and orientation.
fn crossing_at(gray: &Gray, response: &Response, ring: &Ring, (x, y): (isize, isize)) -> Crossing {
    let at = |dx: isize, dy: isize| f32::from(response.values[response.index(x + dx, y + dy)]);
    let position = Point::new(
        x as f32 + 0.5 + vertex(at(-1, 0), at(0, 0), at(1, 0)),
        y as f32 + 0.5 + vertex(at(0, -1), at(0, 0), at(0, 1)),
    );
    // The second angular harmonic of the ring points through the bright quadrants.
    let (sin, cos) = ring.iter().fold((0.0, 0.0), |(sin, cos), &(dx, dy)| {
        let row = (y + dy + PADDING as isize) * gray.stride() as isize;
        let value = f32::from(gray.padded[(row + x + dx + PADDING as isize) as usize]);
        // Sine and cosine of twice the sample's angle.
        let (dx, dy) = (dx as f32, dy as f32);
        let scale = value / (dx * dx + dy * dy);
        (
            sin + scale * 2.0 * dx * dy,
            cos + scale * (dx * dx - dy * dy),
        )
    });
    let Point { x: left, y: above } = position;
    let (right, below) = (gray.width as f32 - left, gray.height as f32 - above);
    Crossing {
        margin: left.min(right).min(above).min(below),
        is_seed: false,
        ..Crossing::new(position, (0.5 * sin.atan2(cos)).rem_euclid(PI), at(0, 0))
    }
}

/// Cosine of four times the angle between two directions that look the same after a quarter
/// turn, given their unit vectors at four times the angle.
pub(crate) fn agreement(left: Point, right: Point) -> f32 {
    left.dot(right)
}

/// Crossings, strongest first, sorted into square cells for constant-time neighborhood queries.
pub(crate) struct Neighborhood<'a> {
    pub(crate) crossings: &'a [Crossing],
    cell: f32,
    columns: usize,
    /// Where the members of each cell start, row by row, and where the last ones end.
    starts: Vec<u32>,
    /// Position and index of each crossing.
    members: Vec<(Point, u32)>,
}

impl<'a> Neighborhood<'a> {
    pub(crate) fn new(crossings: &'a [Crossing], cell: f32) -> Self {
        let (right, bottom) = crossings
            .iter()
            .fold((0.0_f32, 0.0_f32), |(x, y), crossing| {
                (x.max(crossing.position.x), y.max(crossing.position.y))
            });
        let columns = (right / cell) as usize + 1;
        let rows = (bottom / cell) as usize + 1;
        // Negative coordinates saturate at zero.
        let key = |crossing: &Crossing| {
            (crossing.position.y / cell) as usize * columns + (crossing.position.x / cell) as usize
        };
        let mut starts = vec![0; columns * rows + 1];
        for crossing in crossings {
            starts[key(crossing)] += 1;
        }
        let mut end = 0;
        for start in &mut starts {
            end += *start;
            *start = end;
        }
        // From the last one on, every cell fills up from its end to its start.
        let mut members = vec![(Point::default(), 0); crossings.len()];
        for (index, crossing) in crossings.iter().enumerate().rev() {
            let start = &mut starts[key(crossing)];
            *start -= 1;
            members[*start as usize] = (crossing.position, index as u32);
        }
        Self {
            crossings,
            cell,
            columns,
            starts,
            members,
        }
    }

    /// Offsets and indices of crossings within `radius` of `center`.
    pub(crate) fn within(
        &self,
        center: Point,
        radius: f32,
    ) -> impl Iterator<Item = (Point, usize)> + '_ {
        let rows = (self.starts.len() - 1) / self.columns;
        // One past the last cell that `end` reaches.
        let past = |end: f32, limit: usize| {
            if end < 0.0 {
                0
            } else {
                ((end / self.cell) as usize).saturating_add(1).min(limit)
            }
        };
        let left = ((center.x - radius) / self.cell) as usize;
        let right = past(center.x + radius, self.columns);
        let top = ((center.y - radius) / self.cell) as usize;
        (top..past(center.y + radius, rows))
            .filter(move |_| left < right)
            .flat_map(move |row| {
                let line = row * self.columns;
                let [start, end] = [left, right].map(|column| self.starts[line + column] as usize);
                &self.members[start..end]
            })
            .map(move |&(position, index)| (position.minus(center), index as usize))
            .filter(move |(offset, _)| offset.dot(*offset) <= radius * radius)
    }

    /// Whether the crossings nearest to crossing `index` lie opposite each other in pairs, as
    /// in a checkerboard. The data around an anchor is hardly ever that regular.
    fn is_checkered(&self, index: usize, radius: f32) -> bool {
        /// Deviation from the opposite position, as a share of the distance.
        const TOLERANCE: f32 = 0.2;
        // Most crossings have enough others close by.
        let nearest = [0.5 * radius, radius]
            .iter()
            .find_map(|&radius| self.nearest(index, radius));
        nearest.is_some_and(|nearest| {
            nearest.iter().all(|(square, offset)| {
                nearest.iter().any(|(_, other)| {
                    let sum = offset.plus(*other);
                    sum.dot(sum) < TOLERANCE * TOLERANCE * square
                })
            })
        })
    }

    /// Squared distances and offsets of the four crossings nearest to crossing `index`, or
    /// `None` if there are fewer within `radius`.
    fn nearest(&self, index: usize, radius: f32) -> Option<[(f32, Point); 4]> {
        let mut nearest = [(f32::INFINITY, Point::default()); 4];
        for (offset, other) in self.within(self.crossings[index].position, radius) {
            let square = offset.dot(offset);
            if other != index && square < nearest[3].0 {
                nearest[3] = (square, offset);
                for place in (0..3).rev() {
                    if nearest[place + 1].0 < nearest[place].0 {
                        nearest.swap(place, place + 1);
                    }
                }
            }
        }
        nearest[3].0.is_finite().then_some(nearest)
    }

    /// Number of crossings at least `share` as strong as crossing `index`.
    fn at_least(&self, share: f32, index: usize) -> usize {
        let floor = share * self.crossings[index].strength;
        self.crossings
            .partition_point(|crossing| crossing.strength >= floor)
    }

    /// Most convincing crossing near `predicted` whose edges follow the lattice axes, among
    /// the `eligible` strongest overall. `tolerance` is the farthest it may lie from there,
    /// as a share of the step.
    pub(crate) fn anchor_near(
        &self,
        predicted: Point,
        axes: (Point, Point),
        tolerance: f32,
        eligible: usize,
    ) -> Option<usize> {
        let lengths = (axes.0.length(), axes.1.length());
        let step = lengths.0.min(lengths.1);
        // Steps may seem endless beyond a plane's horizon.
        let radius = (tolerance * step).min(2.0 * self.cell);
        let diagonal = diagonal_turn((
            axes.0.scaled(1.0 / lengths.0),
            axes.1.scaled(1.0 / lengths.1),
        ));
        self.within(predicted, radius)
            .filter(|&(_, index)| {
                index < eligible
                    && self.crossings[index].margin >= MIN_MARGIN * step
                    && agreement(self.crossings[index].turn, diagonal) > MIN_AGREEMENT
            })
            .map(|(offset, index)| {
                let square = offset.dot(offset) / (radius * radius);
                (self.crossings[index].strength * (1.0 - 0.5 * square), index)
            })
            .max_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)))
            .map(|(_, index)| index)
    }
}

/// Unit vector at four times the angle of the direction halfway between two axes with unit
/// length, where bright or dark quadrants lie.
pub(crate) fn diagonal_turn((u, v): (Point, Point)) -> Point {
    let double = |Point { x, y }: Point| Point::new(x * x - y * y, 2.0 * x * y);
    let sum = u.plus(v);
    double(double(sum).scaled(1.0 / sum.dot(sum).max(f32::MIN_POSITIVE)))
}

pub(crate) fn unit(vector: Point) -> Point {
    vector.scaled(1.0 / vector.length())
}

/// Grows lattices from the seeds among `crossings`, best supported first.
///
/// `look` takes a first look at every new lattice. If it reads a code, that area is not
/// searched any further, and the places of its neighbors on a sheet are tried next.
///
/// # Arguments
///
/// * `crossings` - Crossings of the photo, strongest first.
/// * `step_range` - Shortest and longest distance between neighboring anchors, in pixels.
/// * `max_codes` - Number of codes the caller is interested in.
/// * `growth` - How to get from one anchor to the next.
/// * `look` - Reads the code on a lattice, if that is easy.
///
/// # Returns
///
/// The lattices outside the areas that were read, each with the hint that `look` gave if it saw
/// the same lattice, and the results of `look`.
pub(crate) fn find_lattices<T: Send, H: Send + Sync>(
    crossings: &[Crossing],
    step_range: (f32, f32),
    max_codes: usize,
    growth: Growth,
    look: impl Fn(&Lattice) -> Look<T, H> + Sync,
) -> (Vec<(Lattice, Option<H>)>, Vec<T>) {
    let cell = step_range.0 * 0.5;
    let crossings = &{
        // Most of these queries reach less far.
        let all = Neighborhood::new(crossings, 0.5 * cell);
        (0..crossings.len())
            .into_par_iter()
            .with_min_len(CROSSING_GRAIN)
            .filter(|&index| !all.is_checkered(index, step_range.0))
            .map(|index| crossings[index])
            .collect::<Vec<_>>()
    };
    let neighborhood = Neighborhood::new(crossings, cell);
    let mut seeds = (0..crossings.len()).filter(|&index| crossings[index].is_seed);
    let mut hunt = Hunt::new(&neighborhood);
    let limit = max_codes.max(MIN_LATTICE_LIMIT);
    let mut results = Vec::new();
    let mut effort = 0;
    let mut batch_size = FIRST_BATCH;
    while effort < growth.limits().effort && results.len() < max_codes {
        let mut new = std::mem::take(&mut hunt.predicted);
        if new.is_empty() {
            // Batches grow at a fixed pace, so the result does not depend on the thread count.
            let batch = seeds
                .by_ref()
                .filter(|&seed| !hunt.covered[seed])
                .take(batch_size)
                .collect::<Vec<_>>();
            if batch.is_empty() {
                break;
            }
            batch_size = (2 * batch_size).min(LAST_BATCH);
            let (spent, candidates) = grow_batch(&neighborhood, batch, step_range, growth);
            effort += spent;
            new = hunt.sift(candidates);
        }
        let looks = new.par_iter().map(|candidate| look(&candidate.lattice));
        let looks = looks.collect::<Vec<_>>();
        let known = hunt.areas.len();
        for (candidate, look) in new.into_iter().zip(looks) {
            let hint = match look {
                Look::Read { area, size, result } => {
                    hunt.areas.push((area, size));
                    results.push(result);
                    None
                }
                Look::Unread(hint) => {
                    candidate.cover(&mut hunt.covered);
                    Some(hint)
                }
                Look::Nothing => None,
            };
            hunt.grown.push((candidate, hint));
        }
        if results.len() < max_codes {
            hunt.follow_up(known);
        }
        if hunt.grown.len() > limit.saturating_mul(CROWD) {
            keep_best(&mut hunt.grown, crossings.len(), limit);
        }
    }
    (hunt.into_rest(limit), results)
}

/// What a search for lattices has come across so far.
struct Hunt<'a, H> {
    neighborhood: &'a Neighborhood<'a>,
    /// Lattices and the hints from a first look at them.
    grown: Vec<(Candidate, Option<H>)>,
    /// Crossings that belong to a lattice or lie inside a code that was read.
    covered: Vec<bool>,
    /// Areas of the codes that were read, and their sizes.
    areas: Vec<(Quad, Size)>,
    /// Lattices expected next to these, which are looked at before any others.
    predicted: Vec<Candidate>,
    /// Crossings that lie inside a code that was read or were part of a prediction.
    tried: Vec<bool>,
}

impl<'a, H> Hunt<'a, H> {
    fn new(neighborhood: &'a Neighborhood<'a>) -> Self {
        let count = neighborhood.crossings.len();
        Self {
            neighborhood,
            grown: Vec::new(),
            covered: vec![false; count],
            areas: Vec::new(),
            predicted: Vec::new(),
            tried: vec![false; count],
        }
    }

    /// Returns the `candidates` that are worth a look and puts the others aside.
    fn sift(&mut self, candidates: Vec<Candidate>) -> Vec<Candidate> {
        let mut new = Vec::new();
        for candidate in candidates {
            let is_new = candidate.is_new(&self.covered);
            candidate.cover(&mut self.covered);
            if is_new {
                new.push(candidate);
            } else {
                self.grown.push((candidate, None));
            }
        }
        new
    }

    /// Covers the codes in all areas from the one with index `first` on, and predicts their
    /// neighbors.
    fn follow_up(&mut self, first: usize) {
        for (area, _) in &self.areas[first..] {
            for (index, crossing) in self.neighborhood.crossings.iter().enumerate() {
                let is_inside = area.contains(crossing.position);
                self.covered[index] |= is_inside;
                self.tried[index] |= is_inside;
            }
        }
        for (area, size) in &self.areas[first..] {
            for candidate in beside(self.neighborhood, area, *size) {
                // Lattices that mix up two codes cover both, but do not count here.
                if candidate.is_new(&self.tried) {
                    candidate.cover(&mut self.tried);
                    self.predicted.push(candidate);
                }
            }
        }
    }

    /// The best lattices outside the areas that were read, with the hints about those that are
    /// still complete.
    fn into_rest(mut self, limit: usize) -> Vec<(Lattice, Option<H>)> {
        keep_best(&mut self.grown, self.covered.len(), limit);
        let areas = self.areas.iter().map(|(area, _)| *area).collect::<Vec<_>>();
        let rest = self.grown.into_iter().filter_map(|(candidate, hint)| {
            let mut lattice = candidate.lattice;
            let is_intact = lattice.remove_inside(&areas) == 0;
            let hint = hint.filter(|_| is_intact);
            lattice.is_credible().then_some((lattice, hint))
        });
        rest.collect()
    }
}

/// Grows lattices from all seeds in `batch`.
///
/// Returns the number of anchors placed on the way, and the different lattices.
fn grow_batch(
    neighborhood: &Neighborhood,
    batch: Vec<usize>,
    step_range: (f32, f32),
    growth: Growth,
) -> (usize, Vec<Candidate>) {
    let (spent, found): (Vec<_>, Vec<_>) = batch
        .into_par_iter()
        .with_min_len(SEED_GRAIN)
        .map(|seed| grow_from(neighborhood, seed, step_range, growth))
        .unzip();
    // Several seeds of one code lead to the same lattice.
    let mut different: Vec<Seedling> = Vec::new();
    for seedling in found.into_iter().flatten() {
        if !different.iter().any(|other| other.contains(&seedling)) {
            different.push(seedling);
        }
    }
    let candidates = different
        .into_par_iter()
        .filter_map(|Seedling { placed, eligible }| refine(neighborhood, placed, eligible, growth));
    (spent.iter().sum(), candidates.collect())
}

/// What a first look at a lattice brought.
pub(crate) enum Look<T, H> {
    /// The area of a code, its size and what it says.
    Read { area: Quad, size: Size, result: T },
    /// There is a code, but it takes more than a look to read it. The hint helps with that.
    Unread(H),
    /// No code that is easy to find.
    Nothing,
}

/// A lattice that may belong to a code.
struct Candidate {
    lattice: Lattice,
    members: Placed,
    score: f32,
}

impl Candidate {
    fn new(
        neighborhood: &Neighborhood,
        lattice: Lattice,
        members: Placed,
        regularity: f32,
    ) -> Self {
        Self {
            lattice,
            score: support(neighborhood.crossings, &members) * regularity,
            members,
        }
    }

    /// True unless most members are `covered`.
    fn is_new(&self, covered: &[bool]) -> bool {
        let members = self.members.values();
        let known = members.filter(|&&member| covered[member]).count();
        2 * known < self.members.len()
    }

    fn cover(&self, covered: &mut [bool]) {
        for &member in self.members.values() {
            covered[member] = true;
        }
    }
}

/// Sorts `candidates`, best first, and keeps up to `limit` that do not repeat a better one.
/// Those with a hint very likely show a code, so they go before all others.
///
/// Several seeds of one code lead to the same lattice. `crossings` is their number.
fn keep_best<H>(candidates: &mut Vec<(Candidate, Option<H>)>, crossings: usize, limit: usize) {
    candidates.sort_by(|(a, a_hint), (b, b_hint)| {
        let by_hint = b_hint.is_some().cmp(&a_hint.is_some());
        by_hint.then(b.score.total_cmp(&a.score))
    });
    let mut covered = vec![false; crossings];
    candidates.retain(|(candidate, _)| {
        let is_new = candidate.is_new(&covered);
        if is_new {
            candidate.cover(&mut covered);
        }
        is_new
    });
    candidates.truncate(limit);
}

impl Lattice {
    /// A smooth surface without anchors through scattered `pairs` of lattice coordinates and
    /// pixels, or `None` if they are too few or lie on a line.
    pub(crate) fn through(pairs: &[(Point, Point)]) -> Option<Self> {
        /// Nodes of the sheet per lattice step, and its resistance to bending.
        const SHEET: (f32, f32) = (3.0, 1.0);
        let plane = Homography::fit_damped(pairs)?;
        let range = |axis: fn(&Point) -> f32| {
            let places = pairs.iter().map(|(node, _)| axis(node));
            let (low, high) = places
                .fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), place| {
                    (low.min(place), high.max(place))
                });
            (low.floor() - 1.0, high.ceil() + 1.0)
        };
        let (columns, rows) = (range(|node| node.x), range(|node| node.y));
        let first = Point::new(columns.0, rows.0);
        let count = |(low, high): (f32, f32)| ((high - low) * SHEET.0) as usize + 1;
        let sheet = Sheet {
            columns: count(columns),
            rows: count(rows),
            density: SHEET.0,
        };
        let flat = Self {
            anchors: BTreeMap::new(),
            plane,
            shifts: Vec::new(),
            sheet,
            first,
        };
        Some(flat.bent(pairs, SHEET.1))
    }

    /// The same surface with the origin at `node`, or `None` if it cannot be seen there.
    pub(crate) fn moved(&self, node: Point) -> Option<Self> {
        Some(Self {
            plane: self.plane.moved(node)?,
            first: self.first.minus(node),
            ..self.clone()
        })
    }

    /// The parts that could each be a compact code, if this lattice runs through several. One of
    /// their nine anchors may be missing.
    pub(crate) fn compact_parts(&self) -> impl Iterator<Item = Self> {
        /// Lattice steps across a compact code.
        const TILES: i32 = 2;
        const LEAST: usize = 8;
        let (left, top, right, bottom) = self.bounds();
        let places = (left..=right - TILES)
            .flat_map(move |column| (top..=bottom - TILES).map(move |row| (column, row)));
        let is_larger = (right - left).max(bottom - top) > TILES;
        let places = places.filter(move |_| is_larger);
        places.filter_map(|(column, row)| {
            let anchors = self
                .anchors
                .range((column, i32::MIN)..=(column + TILES, i32::MAX))
                .filter(|((_, y), _)| (row..=row + TILES).contains(y))
                .map(|(&place, &anchor)| (place, anchor))
                .collect::<BTreeMap<_, _>>();
            (anchors.len() >= LEAST).then(|| Self {
                anchors,
                ..self.clone()
            })
        })
    }

    /// Lattice coordinate bounds as `(min column, min row, max column, max row)`.
    pub(crate) fn bounds(&self) -> (i32, i32, i32, i32) {
        bounds(self.anchors.keys())
    }

    /// Forgets the anchors inside any of the `areas`, and returns their number.
    pub(crate) fn remove_inside(&mut self, areas: &[Quad]) -> usize {
        let before = self.anchors.len();
        self.anchors
            .retain(|_, anchor| !areas.iter().any(|area| area.contains(anchor.position)));
        before - self.anchors.len()
    }

    /// True if there are enough anchors for a code.
    pub(crate) fn is_credible(&self) -> bool {
        self.anchors.len() >= MIN_ANCHORS
    }

    /// Pixel of a point in lattice coordinates.
    pub(crate) fn pixel(&self, point: Point) -> Point {
        self.plane.apply(point).plus(self.departure(point))
    }

    /// Offsets in pixels to the next column and row, in the middle of the anchors.
    pub(crate) fn steps(&self) -> [Point; 2] {
        let (left, top, right, bottom) = self.bounds();
        let middle = Point::new((left + right) as f32, (top + bottom) as f32).scaled(0.5);
        let pixel = self.plane.apply(middle);
        [Point::new(1.0, 0.0), Point::new(0.0, 1.0)]
            .map(|step| self.plane.apply(middle.plus(step)).minus(pixel))
    }

    /// Pixel of a point in lattice coordinates, or `None` beyond the plane's horizon.
    pub(crate) fn visible_pixel(&self, point: Point) -> Option<Point> {
        let flat = self.plane.apply_visible(point)?;
        Some(flat.plus(self.departure(point)))
    }

    /// Pixels of a grid of points at `columns` and `rows` in lattice coordinates, in an image
    /// `zoom` times as large as the one the lattice was found in.
    pub(crate) fn raster(&self, (columns, rows): (Steps, Steps), zoom: f32) -> Raster {
        let within = |steps: Steps, first: f32| Steps {
            first: steps.first - first,
            ..steps
        };
        let origin = [self.first.x, self.first.y].map(f64::from);
        let plane = self.plane.after(
            [[1.0, 0.0, origin[0]], [0.0, 1.0, origin[1]]],
            f64::from(zoom),
        );
        let shifts = self.shifts.iter().map(|shift| shift.scaled(zoom)).collect();
        let nodes = (within(columns, self.first.x), within(rows, self.first.y));
        Raster::new(&plane, self.sheet, shifts, nodes)
    }

    /// The surface through `pairs` of lattice coordinates and pixels that departs least from
    /// this one's plane.
    pub(crate) fn bent_through(&self, pairs: &[(Point, Point)]) -> Self {
        /// Resistance to bending. The `pairs` are precise.
        const STIFFNESS: f32 = 0.05;
        self.clone().bent(pairs, STIFFNESS)
    }

    /// Replaces the departure from the plane by one that leads through `pairs`.
    fn bent(self, pairs: &[(Point, Point)], stiffness: f32) -> Self {
        let shifts = pairs
            .iter()
            .map(|&(node, pixel)| (node.minus(self.first), pixel.minus(self.plane.apply(node))))
            .collect::<Vec<_>>();
        Self {
            shifts: self.sheet.fit(&shifts, stiffness),
            ..self
        }
    }

    /// Nodes per lattice step that describe the surface.
    pub(crate) fn density(&self) -> f32 {
        self.sheet.density
    }

    /// How far the surface departs from the plane at `point`.
    pub(crate) fn departure(&self, point: Point) -> Point {
        self.sheet
            .interpolate(&self.shifts, point.minus(self.first))
    }
}

/// Crossings by lattice coordinates.
pub(crate) type Placed = BTreeMap<(i32, i32), usize>;

/// A lattice before its refinement.
struct Seedling {
    placed: Placed,
    /// Number of the strongest crossings that may join it.
    eligible: usize,
}

impl Seedling {
    /// Whether all crossings of `other` are in this lattice too and at the same places, up to
    /// a move, a turn or a reflection.
    fn contains(&self, other: &Self) -> bool {
        let find = |key: (i32, i32)| {
            let index = other.placed.get(&key)?;
            let mut own = self.placed.iter();
            own.find_map(|(&(column, row), own)| (own == index).then_some((column, row)))
        };
        // A lattice always has the corner that it grew from.
        let (Some(origin), Some(right), Some(below)) = (find((0, 0)), find((1, 0)), find((0, 1)))
        else {
            return false;
        };
        let step = |to: (i32, i32)| (to.0 - origin.0, to.1 - origin.1);
        let (across, down) = (step(right), step(below));
        is_corner(across, down)
            && other.placed.iter().all(|(&(column, row), index)| {
                let place = (
                    origin.0 + column * across.0 + row * down.0,
                    origin.1 + column * across.1 + row * down.1,
                );
                self.placed.get(&place) == Some(index)
            })
    }
}

/// Lattices where the eight neighbors of a code with this `area` would be on a sheet, if most
/// of their anchors are there.
fn beside(neighborhood: &Neighborhood, area: &Quad, size: Size) -> Vec<Candidate> {
    let tiles = size.tiles;
    let corners = corners(size);
    let pairs = corners.into_iter().zip(area.0).collect::<Vec<_>>();
    let Some(plane) = Homography::fit(&pairs) else {
        return Vec::new();
    };
    let pitch = (size.side() + SHEET_GAP) as f32 / size.pitch.squares() as f32;
    let eligible = neighborhood.crossings.len();
    let last = tiles as i32;
    let lattices = nodes_around((0, 0), 1)
        .filter(|&step| step != (0, 0))
        .filter_map(|step| plane.moved(node(step).scaled(pitch)))
        .map(|plane| {
            let nodes = (0..=last).flat_map(|row| (0..=last).map(move |column| (column, row)));
            let anchors = nodes.filter_map(|key| {
                let (predicted, axes) = axes_at(key, |point| plane.apply(point));
                let anchor =
                    neighborhood.anchor_near(predicted, axes, POSITION_TOLERANCE, eligible);
                Some((key, anchor?))
            });
            anchors.collect::<Placed>()
        });
    lattices
        .filter(|placed| 2 * placed.len() > (tiles + 1).pow(2))
        .filter_map(|placed| {
            let regularity = regularity(neighborhood, &placed, &STRICT_LIMITS)?;
            let surface = fit_surface(neighborhood, &placed)?;
            Some(Candidate::new(neighborhood, surface, placed, regularity))
        })
        .collect()
}

/// Corners of a code in lattice coordinates, clockwise from the top left.
fn corners(size: Size) -> [Point; 4] {
    // Distance of the outermost anchors from the edge.
    let margin = 0.5 * ANCHOR as f32 / size.pitch.squares() as f32;
    let (start, end) = (-margin, size.tiles as f32 + margin);
    [(start, start), (end, start), (end, end), (start, end)].map(|(x, y)| Point::new(x, y))
}

/// Whether two steps lead to neighboring nodes along different axes.
fn is_corner(first: (i32, i32), second: (i32, i32)) -> bool {
    first.0 * second.0 + first.1 * second.1 == 0
        && [first, second].iter().all(|step| NEXT_NODES.contains(step))
}

/// Tries the seed's most promising neighbors along both edges and keeps the best lattice.
///
/// Returns the number of anchors placed on the way, and the best lattice.
fn grow_from(
    neighborhood: &Neighborhood,
    seed: usize,
    step_range: (f32, f32),
    growth: Growth,
) -> (usize, Option<Seedling>) {
    let crossings = neighborhood.crossings;
    let origin = &crossings[seed];
    let eligible = neighborhood.at_least(growth.limits().strength, seed);
    let mut near = neighborhood
        .within(origin.position, step_range.1)
        .filter(|&(offset, index)| {
            index < eligible
                && offset.dot(offset) >= step_range.0 * step_range.0
                && agreement(crossings[index].turn, origin.turn) > MIN_AGREEMENT
        })
        .collect::<Vec<_>>();
    // Indices are ordered by strength.
    near.sort_unstable_by_key(|&(_, index)| index);
    near.truncate(NEIGHBOR_CHOICES);
    let near = near
        .into_iter()
        .map(|(offset, index)| (index, unit(offset), offset.length()))
        .collect::<Vec<_>>();
    // The bright axis halves the angle between the edges, however skewed they look.
    let mut corners = near
        .iter()
        .flat_map(|u| near.iter().map(move |v| (u, v)))
        .filter(|((_, u, u_length), (_, v, v_length))| {
            u.cross(*v) > MIN_EDGE_SINE
                && STEP_RATIO.contains(&(u_length / v_length))
                && agreement(diagonal_turn((*u, *v)), origin.turn) > MIN_CORNER_AGREEMENT
        })
        .map(|(u, v)| (u.0, v.0))
        .collect::<Vec<_>>();
    corners.sort_by_key(|&(u, v)| (u.max(v), u.min(v)));
    corners.truncate(GROWTHS_PER_SEED);
    if growth != Growth::Bridging {
        corners
            .retain(|&corner| continues(neighborhood, seed, corner, (eligible, growth.limits())));
    }
    let mut effort = 0;
    let mut lattices: Vec<Placed> = Vec::new();
    for (u, v) in corners {
        let is_known = lattices.iter().any(|placed| {
            let step = |index: usize| {
                let mut steps = NEXT_NODES.into_iter();
                steps.find(|step| placed.get(step) == Some(&index))
            };
            matches!((step(u), step(v)), (Some(u), Some(v)) if is_corner(u, v))
        });
        if is_known {
            continue;
        }
        let placed = match growth {
            Growth::Steady | Growth::Thorough | Growth::Strict => {
                grow(neighborhood, [seed, u, v], (eligible, growth.limits()))
            }
            Growth::Bridging => bridge(neighborhood, [seed, u, v], eligible),
        };
        effort += placed.len();
        lattices.push(placed);
    }
    let best = lattices
        .into_iter()
        .filter(|placed| match growth {
            Growth::Steady | Growth::Thorough | Growth::Strict => {
                placed.len() >= MIN_ANCHORS
                    && irregularity(neighborhood, placed, growth.limits())
                        < growth.limits().irregularity
            }
            Growth::Bridging => placed.len() >= MIN_BRIDGED,
        })
        .max_by(|a, b| support(crossings, a).total_cmp(&support(crossings, b)));
    let eligible = neighborhood.at_least(FILL_STRENGTH, seed);
    (effort, best.map(|placed| Seedling { placed, eligible }))
}

/// Whether more anchors follow where a lattice with this corner would have them. Rejects most
/// chance corners long before a lattice is grown.
fn continues(
    neighborhood: &Neighborhood,
    seed: usize,
    (right, below): (usize, usize),
    (eligible, limits): (usize, &Limits),
) -> bool {
    /// Nodes looked at, by column and row.
    const NODES: [(f32, f32); 6] = [
        (1.0, 1.0),
        (-1.0, 0.0),
        (0.0, -1.0),
        (2.0, 0.0),
        (0.0, 2.0),
        (-1.0, 1.0),
    ];
    /// Fewest that must be anchors.
    const FOUND: usize = 3;
    let position = |index: usize| neighborhood.crossings[index].position;
    let origin = position(seed);
    let axes = (position(right).minus(origin), position(below).minus(origin));
    let is_anchor = |&(column, row): &(f32, f32)| {
        let offset = axes.0.scaled(column).plus(axes.1.scaled(row));
        neighborhood
            .anchor_near(origin.plus(offset), axes, limits.continuation, eligible)
            .is_some()
    };
    let found = NODES.iter().filter(|node| is_anchor(node));
    found.take(FOUND).count() == FOUND
        || surrounds(neighborhood, axes, (right, below), (eligible, limits))
}

/// Whether a corner with these `axes` belongs to the ring of a compact code whose middle anchor
/// is hidden by a logo.
///
/// Follows the ring from `right` and from `below`, anchor by anchor to allow for perspective. Both
/// ways must lead to the opposite corner.
fn surrounds(
    neighborhood: &Neighborhood,
    axes: (Point, Point),
    (right, below): (usize, usize),
    (eligible, limits): (usize, &Limits),
) -> bool {
    let position = |index: usize| neighborhood.crossings[index].position;
    let anchor_after = |from: usize, step: Point| {
        let predicted = position(from).plus(step);
        neighborhood.anchor_near(predicted, axes, limits.position, eligible)
    };
    let opposite = |first: usize, ahead: Point, aside: Point| {
        let corner = anchor_after(first, ahead)?;
        let middle = anchor_after(corner, aside)?;
        anchor_after(middle, position(middle).minus(position(corner)))
    };
    let end = opposite(right, axes.0, axes.1);
    end.is_some() && end == opposite(below, axes.1, axes.0)
}

/// Strength of the `placed` crossings, less where they do not point along the lattice.
///
/// An edge and a diagonal of a skewed lattice reach the same anchors as its two edges, and
/// only their directions tell which axes are right.
fn support(crossings: &[Crossing], placed: &Placed) -> f32 {
    let weights = placed.iter().filter_map(|(&(column, row), &index)| {
        let origin = &crossings[index];
        let axis = |key: (i32, i32)| {
            Some(
                crossings[*placed.get(&key)?]
                    .position
                    .minus(origin.position),
            )
        };
        let axes = (axis((column + 1, row))?, axis((column, row + 1))?);
        let diagonal = diagonal_turn((unit(axes.0), unit(axes.1)));
        let turn = agreement(diagonal, origin.turn).clamp(-1.0, 1.0).acos() / 4.0;
        Some(origin.strength * (1.0 - turn))
    });
    weights.sum()
}

/// Extends a corner of three crossings anchor by anchor.
#[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
fn grow(
    neighborhood: &Neighborhood,
    [seed, right, below]: [usize; 3],
    (eligible, limits): (usize, &Limits),
) -> Placed {
    let position = |index: usize| neighborhood.crossings[index].position;
    let seed_axes = (
        position(right).minus(position(seed)),
        position(below).minus(position(seed)),
    );
    let mut placed = Placed::from([((0, 0), seed), ((1, 0), right), ((0, 1), below)]);
    let mut used = BTreeSet::from([seed, right, below]);
    let mut frontier = VecDeque::from([(0_i32, 0_i32), (1, 0), (0, 1)]);
    let mut checkpoint = MIN_PLANAR_ANCHORS;
    while let Some(key) = frontier.pop_front() {
        // Dense backgrounds would otherwise grow huge lattices of no use.
        if placed.len() >= checkpoint {
            if irregularity(neighborhood, &placed, limits) >= MAX_IRREGULARITY {
                break;
            }
            checkpoint *= 2;
        }
        for (dx, dy) in NEXT_NODES {
            let target = (key.0 + dx, key.1 + dy);
            let is_far = target.0.abs() > MAX_COORDINATE || target.1.abs() > MAX_COORDINATE;
            if is_far || placed.contains_key(&target) {
                continue;
            }
            let at = |along: i32, across: i32| {
                let node = (
                    target.0 + along * dx + across * dy,
                    target.1 + along * dy + across * dx,
                );
                placed.get(&node).map(|&index| position(index))
            };
            let from = position(placed[&key]);
            // The fourth corner of a parallelogram follows any bend along either axis.
            let mut corners = [1, -1]
                .into_iter()
                .filter_map(|side| Some(at(0, side)?.minus(at(-1, side)?)));
            let step = match (corners.next(), corners.next()) {
                (Some(a), Some(b)) => a.plus(b).scaled(0.5),
                (Some(step), None) => step,
                _ => match (at(-2, 0), at(-3, 0)) {
                    // Steps shrink or widen steadily on tilted and curved surfaces.
                    (Some(second), Some(third)) => {
                        let last = from.minus(second);
                        last.scaled(2.0).minus(second.minus(third))
                    }
                    (Some(second), None) => from.minus(second),
                    _ => seed_axes
                        .0
                        .scaled(dx as f32)
                        .plus(seed_axes.1.scaled(dy as f32)),
                },
            };
            let forward = (dx + dy) as f32;
            let ahead = step.scaled(forward);
            let sideways = [1, -1]
                .into_iter()
                .find_map(|side| Some(at(-1, side)?.minus(from).scaled(side as f32 * forward)));
            let axes = if dx != 0 {
                (ahead, sideways.unwrap_or(seed_axes.1))
            } else {
                (sideways.unwrap_or(seed_axes.0), ahead)
            };
            let is_steady = STEP_RATIO.contains(&(axes.0.length() / seed_axes.0.length()))
                && STEP_RATIO.contains(&(axes.1.length() / seed_axes.1.length()));
            if is_steady
                && let Some(found) =
                    neighborhood.anchor_near(from.plus(step), axes, limits.position, eligible)
                && used.insert(found)
            {
                placed.insert(target, found);
                frontier.push_back(target);
            }
        }
    }
    placed
}

/// Extends a corner of three crossings across gaps, as if the surface were almost flat.
///
/// The few anchors between stickers or strokes hardly touch, so each one is predicted from all
/// others together. Such predictions are precise enough to rule out most chance finds.
fn bridge(
    neighborhood: &Neighborhood,
    [seed, right, below]: [usize; 3],
    eligible: usize,
) -> Placed {
    /// Allowed distance from the predicted position, as a share of the lattice step.
    const TOLERANCE: f32 = 0.06;
    /// Most rounds of adding and dropping anchors.
    const MAX_ROUNDS: usize = 8;
    let mut placed = Placed::from([((0, 0), seed), ((1, 0), right), ((0, 1), below)]);
    for _ in 0..MAX_ROUNDS {
        let Some(plane) = Homography::fit_steadily(&placed_pairs(neighborhood, &placed)) else {
            return Placed::new();
        };
        let nodes = placed
            .keys()
            .flat_map(|&key| nodes_around(key, BRIDGE_REACH))
            .filter(|(column, row)| column.abs().max(row.abs()) <= MAX_COORDINATE)
            .collect::<BTreeSet<_>>();
        let mut used = BTreeSet::new();
        let next = nodes
            .into_iter()
            .filter_map(|key| {
                let (predicted, axes) = axes_at(key, |point| plane.apply(point));
                let index = neighborhood.anchor_near(predicted, axes, TOLERANCE, eligible)?;
                used.insert(index).then_some((key, index))
            })
            .collect::<Placed>();
        if next.len() < MIN_BRIDGED || next == placed {
            return next;
        }
        placed = next;
    }
    placed
}

/// Lattice nodes and pixel positions of the `placed` crossings.
pub(crate) fn placed_pairs(neighborhood: &Neighborhood, placed: &Placed) -> Vec<(Point, Point)> {
    placed
        .iter()
        .map(|(&key, &index)| (node(key), neighborhood.crossings[index].position))
        .collect()
}

/// The square of nodes up to `reach` steps around `(column, row)`.
pub(crate) fn nodes_around(
    (column, row): (i32, i32),
    reach: i32,
) -> impl Iterator<Item = (i32, i32)> {
    (row - reach..=row + reach)
        .flat_map(move |row| (column - reach..=column + reach).map(move |column| (column, row)))
}

/// A lattice node as a point.
pub(crate) fn node((column, row): (i32, i32)) -> Point {
    Point::new(column as f32, row as f32)
}

/// Pixel position of the node at `key` and the two lattice steps around it.
pub(crate) fn axes_at(key: (i32, i32), pixel: impl Fn(Point) -> Point) -> (Point, (Point, Point)) {
    let at = |dx: f32, dy: f32| pixel(node(key).plus(Point::new(dx, dy)));
    let right = at(0.5, 0.0).minus(at(-0.5, 0.0));
    (at(0.0, 0.0), (right, at(0.0, 0.5).minus(at(0.0, -0.5))))
}

/// Alternates fitting a flexible surface with adding and dropping anchors.
///
/// Returns `None` if no regular lattice is left.
fn refine(
    neighborhood: &Neighborhood,
    mut placed: Placed,
    eligible: usize,
    growth: Growth,
) -> Option<Candidate> {
    let position = |index: usize| neighborhood.crossings[index].position;
    let mut surface = fit_surface(neighborhood, &placed)?;
    for _ in 0..REFINEMENTS {
        let before = placed.len();
        let axes_at = |key: (i32, i32)| axes_at(key, |point| surface.pixel(point));
        drop_strays(&mut placed, growth, |key, index| {
            position(index).minus(axes_at(key).0).length()
        });
        if placed.len() < MIN_BRIDGED {
            return None;
        }
        let mut used = placed.values().copied().collect::<BTreeSet<_>>();
        let mut added = false;
        for index in 0..surface.shifts.len() {
            let key = (
                surface.first.x as i32 + (index % surface.sheet.columns) as i32,
                surface.first.y as i32 + (index / surface.sheet.columns) as i32,
            );
            if placed.contains_key(&key) {
                continue;
            }
            let (predicted, axes) = axes_at(key);
            if let Some(found) =
                neighborhood.anchor_near(predicted, axes, POSITION_TOLERANCE, eligible)
                && used.insert(found)
            {
                placed.insert(key, found);
                added = true;
            }
        }
        if added || placed.len() < before {
            surface = fit_surface(neighborhood, &placed)?;
        }
        if !added {
            break;
        }
    }
    let before = placed.len();
    drop_strays(&mut placed, growth, |key, index| {
        position(index).minus(surface.pixel(node(key))).length()
    });
    if placed.len() < MIN_ANCHORS {
        return None;
    }
    // Chance lattices are larger than small codes, but less regular.
    let regularity = regularity(neighborhood, &placed, growth.limits())?;
    if placed.len() < before {
        surface = fit_surface(neighborhood, &placed)?;
    }
    if !growth.keeps_chance()
        && surprise(neighborhood, &placed, &surface.plane, eligible) < MIN_SURPRISE
    {
        return None;
    }
    Some(Candidate::new(neighborhood, surface, placed, regularity))
}

/// Improbability, in nats, that unrelated crossings lie on a lattice as the `placed` ones do.
///
/// Compares the share of nodes with a crossing to the share that chance would give, which
/// depends on the density of crossings and on how precisely their `plane` predicts them.
fn surprise(
    neighborhood: &Neighborhood,
    placed: &Placed,
    plane: &Homography,
    eligible: usize,
) -> f32 {
    /// Anchors that any lattice has, because it was built from them.
    const GIVEN: usize = 3;
    /// Smallest distance from the prediction, in pixels, that means anything.
    const PRECISION: f32 = 0.3;
    let errors = placed.iter().map(|(&key, &index)| {
        let position = neighborhood.crossings[index].position;
        position.minus(plane.apply(node(key))).length()
    });
    // The fit hides a part of the errors.
    let hidden = (1.0 - GIVEN as f32 / placed.len() as f32).max(0.1).sqrt();
    let radius = 2.0 * (median(errors.collect()) / hidden).max(PRECISION);
    let chance = chance_share(neighborhood, placed, radius, eligible);
    let nodes = placed.keys().flat_map(|&key| nodes_around(key, 1));
    let tried = (nodes.collect::<BTreeSet<_>>().len() - GIVEN) as f32;
    let share = ((placed.len() - GIVEN) as f32 / tried).min(0.999);
    if share <= chance {
        return 0.0;
    }
    let miss = (1.0 - share) * ((1.0 - share) / (1.0 - chance)).ln();
    tried * (share * (share / chance).ln() + miss)
}

/// Share of nodes that have a suitable crossing within `radius` pixels by chance.
fn chance_share(neighborhood: &Neighborhood, placed: &Placed, radius: f32, eligible: usize) -> f32 {
    /// Share of random directions that reach [`MIN_AGREEMENT`].
    const DIRECTIONS: f32 = 0.45;
    let positions = placed
        .values()
        .map(|&index| neighborhood.crossings[index].position);
    let sum = positions.clone().fold(Point::default(), Point::plus);
    let middle = sum.scaled(1.0 / placed.len() as f32);
    let reach = positions
        .map(|position| position.minus(middle).length())
        .fold(0.0, f32::max);
    let near = neighborhood
        .within(middle, reach)
        .filter(|&(_, index)| index < eligible)
        .count();
    (near as f32 * (radius / reach).powi(2) * DIRECTIONS).clamp(1e-6, 0.99)
}

/// How regular a lattice is, up to one, or `None` if it must be a coincidence.
fn regularity(neighborhood: &Neighborhood, placed: &Placed, limits: &Limits) -> Option<f32> {
    let regularity = 1.0 - irregularity(neighborhood, placed, limits) / limits.irregularity;
    (regularity > 0.0).then_some(regularity)
}

/// Plane through the `placed` crossings plus a smooth departure from it.
///
/// Extends two steps beyond the crossings, so the lattice can continue past a covered row.
fn fit_surface(neighborhood: &Neighborhood, placed: &Placed) -> Option<Lattice> {
    const REACH: i32 = 2;
    let anchors = placed
        .iter()
        .map(|(&key, &index)| (key, neighborhood.crossings[index]))
        .collect::<BTreeMap<_, _>>();
    let plane = Homography::fit_steadily(&placed_pairs(neighborhood, placed))?;
    let (left, top, right, bottom) = bounds(anchors.keys());
    let first = (left - REACH, top - REACH);
    let sheet = Sheet {
        columns: (right - left + 2 * REACH + 1) as usize,
        rows: (bottom - top + 2 * REACH + 1) as usize,
        density: 1.0,
    };
    let mut measured = vec![None; sheet.columns * sheet.rows];
    for (&key, crossing) in &anchors {
        let index = (key.1 - first.1) as usize * sheet.columns + (key.0 - first.0) as usize;
        measured[index] = Some(crossing.position.minus(plane.apply_visible(node(key))?));
    }
    Some(Lattice {
        shifts: sheet.relax(&measured, LATTICE_STIFFNESS),
        anchors,
        plane,
        first: node(first),
        sheet,
    })
}

/// Removes anchors that fit much worse than the rest or are out of reach of any other.
///
/// Chance alignments beyond the code's edge would otherwise make it look larger.
fn drop_strays(placed: &mut Placed, growth: Growth, error: impl Fn((i32, i32), usize) -> f32) {
    let errors = placed.iter().map(|(&key, &index)| error(key, index));
    let typical = median(errors.collect());
    placed.retain(|&key, &mut index| error(key, index) <= 4.0 * typical + 0.5);
    let is_connected = |key: (i32, i32)| match growth {
        Growth::Steady | Growth::Thorough | Growth::Strict => {
            let (column, row) = key;
            NEXT_NODES
                .iter()
                .any(|(dx, dy)| placed.contains_key(&(column + dx, row + dy)))
        }
        Growth::Bridging => {
            nodes_around(key, BRIDGE_REACH).any(|near| near != key && placed.contains_key(&near))
        }
    };
    let connected = placed
        .keys()
        .filter(|&&key| is_connected(key))
        .copied()
        .collect::<BTreeSet<_>>();
    placed.retain(|key, _| connected.contains(key));
}

/// Smallest column and row, then largest column and row, of `keys`.
pub(crate) fn bounds<'a>(keys: impl Iterator<Item = &'a (i32, i32)>) -> (i32, i32, i32, i32) {
    keys.fold(
        (i32::MAX, i32::MAX, i32::MIN, i32::MIN),
        |(left, top, right, bottom), &(column, row)| {
            (
                left.min(column),
                top.min(row),
                right.max(column),
                bottom.max(row),
            )
        },
    )
}

/// Typical error of the `placed` crossings, as a share of the lattice step.
///
/// Steps on opposite sides of a cell agree on any smoothly bent surface. A lattice may
/// instead fit a plane, which tells more if its crossings are imprecise.
fn irregularity(neighborhood: &Neighborhood, placed: &Placed, limits: &Limits) -> f32 {
    let at = |column: i32, row: i32| {
        let index = *placed.get(&(column, row))?;
        Some(neighborhood.crossings[index].position)
    };
    let mut steps = Vec::with_capacity(placed.len());
    let mut twists = Vec::with_capacity(placed.len());
    for &(column, row) in placed.keys() {
        let (Some(corner), Some(right)) = (at(column, row), at(column + 1, row)) else {
            continue;
        };
        let step = right.minus(corner);
        steps.push(step.length());
        if let (Some(below), Some(across)) = (at(column, row + 1), at(column + 1, row + 1)) {
            let shorter = step.length().min(below.minus(corner).length());
            twists.push(across.minus(below).minus(step).length() / shorter);
        }
    }
    // An L-shaped lattice has no complete cells.
    let has_cells = !twists.is_empty();
    let twist = median(twists);
    if has_cells && (twist < MAX_IRREGULARITY || placed.len() < limits.planar_anchors) {
        return twist;
    }
    let pairs = placed_pairs(neighborhood, placed);
    Homography::fit_steadily(&pairs).map_or(f32::INFINITY, |plane| {
        let errors = pairs
            .iter()
            .map(|&(node, position)| plane.apply(node).minus(position).length());
        median(errors.collect()) / median(steps)
    })
}

/// All lattices of a photo with one code.
#[cfg(test)]
pub(crate) fn lattices_in(gray: &Gray, scale: Scale) -> Vec<Lattice> {
    let crossings = find_crossings(gray, scale, &[]);
    let [steps, _] = scale.step_ranges();
    let crossings = select_crossings(
        &crossings,
        steps.0,
        (gray.width, gray.height),
        Growth::Steady,
    );
    let nothing = |_: &Lattice| Look::<(), ()>::Nothing;
    let (lattices, _) = find_lattices(&crossings, steps, 1, Growth::Steady, nothing);
    lattices.into_iter().map(|(lattice, _)| lattice).collect()
}

#[cfg(test)]
mod tests {
    use std::f32::consts::FRAC_PI_2;

    use super::*;

    /// Distances between anchors in the scenes below.
    const STEPS: (f32, f32) = (25.0, 90.0);

    /// Direction halfway between two axes.
    fn diagonal_angle((u, v): (Point, Point)) -> f32 {
        let sum = unit(u).plus(unit(v));
        sum.y.atan2(sum.x)
    }

    /// Crossings where `locate` puts the nodes of a square lattice, among random ones.
    fn scene(per_side: usize, locate: impl Fn(f32, f32) -> Point) -> Vec<Crossing> {
        let crossing = |position: Point, bright_axis: f32, strength: f32| Crossing {
            is_seed: strength > 900.0,
            ..Crossing::new(position, bright_axis, strength)
        };
        let anchors = (0..per_side * per_side).map(|index| {
            let (x, y) = ((index % per_side) as f32, (index / per_side) as f32);
            let center = locate(x, y);
            let axes = (
                locate(x + 0.1, y).minus(center),
                locate(x, y + 0.1).minus(center),
            );
            let turn = if index % 3 == 0 { FRAC_PI_2 } else { 0.0 };
            crossing(center, (diagonal_angle(axes) + turn).rem_euclid(PI), 1000.0)
        });
        let clutter = (0..300).map(|index| {
            let random = |salt: u64| (crate::hash::mix(&[index, salt]) % 4096) as f32 / 4096.0;
            let position = Point::new(random(1) * 500.0, random(2) * 500.0);
            crossing(position, random(3) * PI, 600.0)
        });
        anchors.chain(clutter).collect()
    }

    #[test]
    fn lattices_follow_skew_and_curvature() {
        let skewed = |x: f32, y: f32| Point::new(60.0 + 50.0 * x + 22.0 * y, 70.0 + 44.0 * y);
        let curved =
            |x: f32, y: f32| Point::new(250.0 + 200.0 * (0.27 * (x - 3.0)).sin(), 60.0 + 55.0 * y);
        let surfaces: [&dyn Fn(f32, f32) -> Point; 2] = [&skewed, &curved];
        for locate in surfaces {
            let crossings = scene(7, locate);
            let (lattices, _) = find_lattices(&crossings, STEPS, 1, Growth::Steady, |_| {
                Look::<(), ()>::Nothing
            });
            let (largest, _) = lattices.first().expect("a lattice");
            assert!(largest.anchors.len() >= 45, "{}", largest.anchors.len());
            let is_close = largest.anchors.iter().all(|(&(column, row), anchor)| {
                let node = Point::new(column as f32, row as f32);
                largest.pixel(node).minus(anchor.position).length() < 6.0
            });
            assert!(is_close);
        }
    }

    #[test]
    fn lattices_grow_around_a_hidden_middle() {
        const MIDDLE: usize = 4;
        let mut crossings = scene(3, |x, y| Point::new(200.0 + 50.0 * x, 200.0 + 50.0 * y));
        crossings.remove(MIDDLE);
        let (lattices, _) = find_lattices(&crossings, STEPS, 1, Growth::Steady, |_| {
            Look::<(), ()>::Nothing
        });
        let is_ring = |(lattice, _): &(Lattice, _)| {
            let positions = lattice.anchors.values().map(|anchor| anchor.position);
            let ring = crossings[..8].iter().map(|crossing| crossing.position);
            let found = positions.collect::<Vec<_>>();
            found.len() == 8 && ring.into_iter().all(|position| found.contains(&position))
        };
        assert!(lattices.iter().any(is_ring));
    }

    #[test]
    fn bridging_finds_scattered_anchors() {
        let locate = |x: f32, y: f32| Point::new(60.0 + 50.0 * x + 9.0 * y, 70.0 + 44.0 * y);
        let visible = [1, 4, 10, 16, 17, 23, 26, 33, 37, 39, 43, 47];
        let crossings = scene(7, locate)
            .into_iter()
            .enumerate()
            .filter(|(index, _)| *index >= 49 || visible.contains(index))
            .map(|(_, crossing)| crossing)
            .collect::<Vec<_>>();
        let largest = |growth: Growth| {
            let (lattices, _) =
                find_lattices(&crossings, STEPS, 1, growth, |_| Look::<(), ()>::Nothing);
            lattices
                .first()
                .map_or(0, |(lattice, _)| lattice.anchors.len())
        };
        assert!(largest(Growth::Steady) < visible.len());
        assert!(largest(Growth::Bridging) >= visible.len());
    }

    #[test]
    fn surprise_tells_anchors_from_clutter() {
        let crossings = scene(5, |x, y| Point::new(40.0 + 50.0 * x, 40.0 + 50.0 * y));
        let neighborhood = Neighborhood::new(&crossings, 13.0);
        let surprise = |first: usize| {
            let placed = (0..25).map(|index| (index % 5, index / 5));
            let placed = placed.zip(first..).collect::<Placed>();
            let plane = Homography::fit_steadily(&placed_pairs(&neighborhood, &placed));
            let plane = plane.expect("not on a line");
            surprise(&neighborhood, &placed, &plane, crossings.len())
        };
        assert!(surprise(0) > MIN_SURPRISE);
        assert!(surprise(25) < MIN_SURPRISE);
    }

    /// Crossings at `positions`, all alike.
    fn plain(positions: impl IntoIterator<Item = (f32, f32)>) -> Vec<Crossing> {
        positions
            .into_iter()
            .map(|(x, y)| Crossing::new(Point::new(x, y), 0.8, 100.0))
            .collect()
    }

    #[test]
    fn neighborhoods_match_a_full_search() {
        let random = |index: u64, salt: u64, size: f32| {
            (crate::hash::mix(&[index, salt]) % 4096) as f32 / 4096.0 * size - 1.0
        };
        for (count, width, height) in [
            (0, 1.0, 1.0),
            (3, 5.0, 90.0),
            (3, 90.0, 5.0),
            (300, 200.0, 90.0),
        ] {
            let crossings =
                plain((0..count).map(|index| (random(index, 1, width), random(index, 2, height))));
            let neighborhood = Neighborhood::new(&crossings, 13.0);
            for query in 0..60 {
                let center = Point::new(
                    random(query, 3, 300.0) - 50.0,
                    random(query, 4, 200.0) - 50.0,
                );
                let radius = random(query, 5, 40.0) + 1.0;
                let found = neighborhood.within(center, radius).map(|(_, index)| index);
                let mut found = found.collect::<Vec<_>>();
                found.sort_unstable();
                let expected = (0..crossings.len())
                    .filter(|&index| crossings[index].position.minus(center).length() <= radius);
                assert_eq!(found, expected.collect::<Vec<_>>());
            }
        }
    }

    #[test]
    fn checkerboards_are_told_from_anchors() {
        let checkers = plain((0..49).map(|index| ((index % 7 * 9) as f32, (index / 7 * 9) as f32)));
        let neighborhood = Neighborhood::new(&checkers, 13.0);
        assert!(neighborhood.is_checkered(24, 26.0));
        assert!(!neighborhood.is_checkered(0, 26.0));
        let data = plain([
            (50.0, 50.0),
            (57.0, 51.0),
            (44.0, 57.0),
            (52.0, 41.0),
            (60.0, 60.0),
        ]);
        assert!(!Neighborhood::new(&data, 13.0).is_checkered(0, 26.0));
    }

    #[test]
    fn crossings_are_found_at_the_very_edge() {
        let gray = Gray::new((40, 40), |y, line| {
            for (x, value) in line.iter_mut().enumerate() {
                *value = u8::from((x < 4) == (y < 20)) * 200;
            }
        });
        let crossings = find_crossings(&gray, SCALES[1], &[]);
        let strongest = crossings.first().expect("a crossing");
        let offset = strongest.position.minus(Point::new(4.0, 20.0));
        assert!(offset.length() < 0.6, "{offset:?}");
    }

    #[test]
    fn repeated_lattices_are_dropped() {
        let candidate = |members: std::ops::Range<usize>, score: f32| Candidate {
            lattice: Lattice {
                anchors: BTreeMap::new(),
                plane: Homography::fit(
                    &[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]
                        .map(|(x, y)| (Point::new(x, y), Point::new(x, y))),
                )
                .expect("a plane"),
                shifts: Vec::new(),
                sheet: Sheet {
                    columns: 0,
                    rows: 0,
                    density: 1.0,
                },
                first: Point::default(),
            },
            members: members.map(|index| ((index as i32, 0), index)).collect(),
            score,
        };
        let mut candidates = vec![
            (candidate(0..10, 1.0), None),
            (candidate(4..14, 3.0), None),
            (candidate(20..30, 2.0), None),
            (candidate(22..32, 1.5), Some(())),
            (candidate(32..40, 0.5), None),
        ];
        keep_best(&mut candidates, 40, 2);
        let scores = candidates.iter().map(|(candidate, _)| candidate.score);
        assert_eq!(scores.collect::<Vec<_>>(), [1.5, 3.0]);
    }

    #[test]
    fn turned_lattices_repeat_but_coarser_ones_do_not() {
        let seedling = |place: fn(i32, i32) -> (i32, i32), size: i32| Seedling {
            placed: (0..size * size)
                .map(|index| (index % size, index / size))
                .filter_map(|key| {
                    let (column, row) = place(key.0, key.1);
                    let is_inside = (0..9).contains(&column) && (0..9).contains(&row);
                    is_inside.then_some((key, (9 * row + column) as usize))
                })
                .collect(),
            eligible: 81,
        };
        let whole = seedling(|column, row| (column, row), 9);

        assert!(whole.contains(&seedling(|column, row| (7 - row, column + 1), 6)));
        assert!(whole.contains(&seedling(|column, row| (row, column), 9)));
        // Every second node, a diagonal as an axis, and a lattice that goes on elsewhere.
        assert!(!whole.contains(&seedling(|column, row| (2 * column, 2 * row), 4)));
        assert!(!whole.contains(&seedling(|column, row| (column + row, row), 4)));
        assert!(!seedling(|column, row| (column, row), 5).contains(&whole));
    }

    #[test]
    fn areas_that_were_read_are_not_searched() {
        let square = |x: f32, y: f32| Point::new(100.0 + 50.0 * x, 100.0 + 50.0 * y);
        let area =
            Quad([(-1.0, -1.0), (7.0, -1.0), (7.0, 7.0), (-1.0, 7.0)].map(|(x, y)| square(x, y)));
        let (lattices, results) =
            find_lattices(&scene(7, square), STEPS, 5, Growth::Steady, |_| Look::<
                _,
                (),
            >::Read {
                area,
                size: Size::regular(6),
                result: (),
            });
        assert_eq!(results.len(), 1);
        let mut anchors = lattices
            .iter()
            .flat_map(|(lattice, _)| lattice.anchors.values());
        assert!(anchors.all(|anchor| !area.contains(anchor.position)));
    }

    /// Lattice step on the sheets below.
    const STEP: f32 = 45.0;

    /// The anchors of a code whose top left anchor lies at `first` on a slightly turned sheet,
    /// and its area.
    fn part(tiles: usize, first: Point) -> (Vec<Crossing>, Quad) {
        let turned = |x: f32, y: f32| {
            let (sin, cos) = 0.2_f32.sin_cos();
            Point::new(200.0 + cos * x - sin * y, 40.0 + sin * x + cos * y)
        };
        let place = |x: f32, y: f32| turned(first.x + STEP * x, first.y + STEP * y);
        let anchors = scene(tiles + 1, place).into_iter();
        let margin = 0.5 * ANCHOR as f32 / Pitch::REGULAR.squares() as f32;
        let (start, end) = (-margin, tiles as f32 + margin);
        let corners = [(start, start), (end, start), (end, end), (start, end)];
        (
            anchors.take((tiles + 1).pow(2)).collect(),
            Quad(corners.map(|(x, y)| place(x, y))),
        )
    }

    /// Distance between the first anchors of neighboring codes with that many `tiles`.
    fn pitch(tiles: usize) -> f32 {
        (Size::regular(tiles).side() + SHEET_GAP) as f32 / Pitch::REGULAR.squares() as f32 * STEP
    }

    fn holds(area: &Quad, lattice: &Lattice) -> bool {
        let mut anchors = lattice.anchors.values();
        anchors.all(|anchor| area.contains(anchor.position))
    }

    #[test]
    fn neighbors_on_a_sheet_are_predicted() {
        let tiles = 4;
        // The first part has all the seeds.
        let nodes = [4, 0, 1, 2, 3, 5, 6, 7, 8].map(|index| (index % 3, index / 3));
        let parts = nodes.map(|(column, row)| {
            let first = Point::new(column as f32, row as f32).scaled(pitch(tiles));
            let (anchors, Quad([a, b, c, d])) = part(tiles, first);
            let is_mirrored = (column + row) % 2 == 1;
            let area = Quad(if is_mirrored {
                [a, d, c, b]
            } else {
                [a, b, c, d]
            });
            (anchors, area)
        });
        let mut crossings = parts
            .iter()
            .flat_map(|(anchors, _)| anchors.iter().copied())
            .collect::<Vec<_>>();
        for crossing in &mut crossings[parts[0].0.len()..] {
            crossing.is_seed = false;
        }
        let search = |max_codes: usize| {
            let (_, mut results) =
                find_lattices(&crossings, STEPS, max_codes, Growth::Steady, |lattice| {
                    let index = parts.iter().position(|(_, area)| holds(area, lattice));
                    index.map_or(Look::<_, ()>::Nothing, |index| Look::Read {
                        area: parts[index].1,
                        size: Size::regular(tiles),
                        result: index,
                    })
                });
            results.sort_unstable();
            results
        };
        assert_eq!(search(20), (0..9).collect::<Vec<_>>());
        assert_eq!(search(1), [0]);
    }

    #[test]
    fn wrong_predictions_do_not_hide_larger_codes() {
        let (small, area) = part(4, Point::default());
        let (large, _) = part(6, Point::new(pitch(4), 0.0));
        let count = large.len();
        let crossings = small.into_iter().chain(large).collect::<Vec<_>>();
        let sizes = std::sync::Mutex::new(Vec::new());
        find_lattices(&crossings, STEPS, 5, Growth::Steady, |lattice| {
            if holds(&area, lattice) {
                return Look::<_, ()>::Read {
                    area,
                    size: Size::regular(4),
                    result: (),
                };
            }
            let mut sizes = sizes.lock().expect("no look panics");
            sizes.push(lattice.anchors.len());
            Look::Nothing
        });
        let sizes = sizes.into_inner().expect("no look panics");
        assert!(sizes.contains(&25), "{sizes:?}");
        assert!(sizes.contains(&count), "{sizes:?}");
    }

    #[test]
    fn unread_neighbors_are_looked_at_once() {
        let (near, area) = part(4, Point::default());
        let (far, _) = part(4, Point::new(pitch(4), 0.0));
        let crossings = near.into_iter().chain(far).collect::<Vec<_>>();
        let looks = std::sync::atomic::AtomicUsize::new(0);
        let (lattices, results) = find_lattices(&crossings, STEPS, 5, Growth::Steady, |lattice| {
            if holds(&area, lattice) {
                return Look::Read {
                    area,
                    size: Size::regular(4),
                    result: (),
                };
            }
            looks.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Look::Unread(())
        });
        assert_eq!((lattices.len(), results.len()), (1, 1));
        assert_eq!(looks.into_inner(), 1);
    }

    #[test]
    fn hints_only_stay_with_complete_lattices() {
        let (near, area) = part(4, Point::default());
        let (far, _) = part(4, Point::new(1.5 * pitch(4), 0.0));
        let last = far.last().expect("there are anchors").position;
        let crossings = near.into_iter().chain(far).collect::<Vec<_>>();
        let hints = |finished: Quad| {
            let (lattices, _) = find_lattices(&crossings, STEPS, 5, Growth::Steady, |lattice| {
                if holds(&area, lattice) {
                    Look::Read {
                        area: finished,
                        size: Size::regular(4),
                        result: (),
                    }
                } else {
                    Look::Unread(lattice.anchors.len())
                }
            });
            let found = lattices.iter();
            found
                .map(|(lattice, hint)| (lattice.anchors.len(), *hint))
                .collect::<Vec<_>>()
        };
        assert_eq!(hints(area), [(25, Some(25))]);
        // Reaches the last anchor of the other lattice.
        let Quad([a, b, _, d]) = area;
        let beyond = last.plus(last.minus(a).scaled(0.01));
        let remaining = hints(Quad([a, b, beyond, d]));
        assert!(
            remaining
                .iter()
                .all(|&(count, hint)| count < 25 && hint.is_none())
        );
        assert!(!remaining.is_empty());
    }

    #[test]
    fn finished_areas_are_skipped() {
        let area = Quad(
            [(10.0, 10.0), (90.0, 10.0), (90.0, 90.0), (10.0, 90.0)].map(|(x, y)| Point::new(x, y)),
        );
        assert_eq!(open_spans(&[area], 5.0, 100).first(), Some(&(0..100)));
        assert_eq!(open_spans(&[area], 50.0, 100), [0..13, 87..100]);
        assert_eq!(open_spans(&[area, area], 50.0, 60).last(), Some(&(0..13)));
    }

    #[test]
    fn regions_keep_their_strongest_crossings() {
        let crowd = plain((0..2000).map(|index| (index as f32 * 0.01, 5.0)));
        for (growth, seeds) in [(Growth::Steady, 1), (Growth::Thorough, 8)] {
            let kept = select_crossings(&crowd, STEPS.0, (20, 20), growth);
            assert_eq!(kept.len(), CROSSINGS_PER_REGION.min(2000));
            assert!(kept[..seeds].iter().all(|crossing| crossing.is_seed));
            assert!(!kept[seeds..].iter().any(|crossing| crossing.is_seed));
        }
    }

    #[test]
    fn surfaces_pass_through_scattered_pairs() {
        let bent = |node: Point| {
            Point::new(
                40.0 * node.x + 5.0 * node.y,
                40.0 * node.y + 6.0 * (node.x / 2.0).sin(),
            )
        };
        let nodes = (0..40).map(|i| Point::new((i * 11 % 40) as f32 / 8.0, i as f32 / 10.0));
        let pairs = nodes.map(|node| (node, bent(node))).collect::<Vec<_>>();

        let surface = Lattice::through(&pairs).expect("enough pairs");
        let origin = Point::new(2.0, 1.0);
        let moved = surface.moved(origin).expect("in sight");
        let polished = surface.bent_through(&pairs);

        let typical = |surface: &Lattice| {
            let errors = pairs
                .iter()
                .map(|&(node, pixel)| surface.pixel(node).minus(pixel));
            errors.map(Point::length).sum::<f32>() / pairs.len() as f32
        };
        assert!(typical(&surface) < 1.5, "{}", typical(&surface));
        assert!(typical(&polished) < 0.2, "{}", typical(&polished));
        let at = Point::new(1.3, 0.7);
        let difference = moved.pixel(at).minus(surface.pixel(at.plus(origin)));
        assert!(difference.length() < 0.01, "{difference:?}");
        assert!(Lattice::through(&pairs[..1]).is_none());
    }
}
