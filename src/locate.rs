//! Works out which symbol a lattice belongs to and maps its modules to pixels.

use std::f32::consts::TAU;
use std::ops::{Add, Neg, Range, RangeInclusive, Sub};
use std::sync::LazyLock;

use image::RgbImage;

use crate::detect::{Crossing, Lattice, nodes_around};
use crate::evidence::{Mosaic, Tally};
use crate::geometry::{Homography, Point, Quad, Raster, Sheet, Steps, median, vertex};
use crate::grid::{Anchorage, Windows};
use crate::layout::{
    ANCHOR, Format, MAX_BITS, MAX_COLORS, MAX_PILOT_BLOCK, MAX_TILES, Pilot, Pitch, RATE_COUNT,
    Size, sample_pilots,
};
use crate::linear::AreaSums;

/// Evidence, in nats, that one in a hundred wrong orientations reaches by chance.
const CHANCE_TAIL: f32 = 4.6;
/// Orientations examined closely per lattice.
const PROMISING: usize = 32;
/// Readings of a lattice passed on for a closer look.
const MAX_READINGS: usize = 8;
/// Evidence, in nats, that makes a position worth comparing with the anchors. Curved
/// surfaces and lens distortion lower it until the refinement.
const MIN_FIRST_EVIDENCE: f32 = 8.0;
/// Evidence, in nats, from which on more pilots do not make a reading any likelier.
const SATURATION: f32 = 40.0;
/// Evidence, in nats, by which a reading may fall short of the best one.
const MAX_DEFICIT: f32 = 20.0;
/// Log-likelihood gained when an anchor's direction matches a reading.
const MATCH_GAIN: f32 = 0.65;
/// Log-likelihood lost when it does not, which takes a misread anchor.
const MISMATCH_LOSS: f32 = 2.5;
/// Log-likelihood lost per expected but absent anchor.
const ABSENCE_LOSS: f32 = 0.5;
/// Absent anchors beyond this many add nothing: one sticker hides many at once.
const MAX_ABSENCES: i32 = 10;
/// Log-likelihood lost per lattice anchor that lies outside the symbol. It may belong to
/// a neighboring symbol.
const OUTSIDE_LOSS: f32 = 0.5;
/// Outside anchors beyond this many add nothing.
const MAX_OUTSIDE: usize = 10;
/// Logarithm of the number of patterns, by code rate and polarity, that signs may match.
const SIGN_CHOICES: f32 = 3.5;
/// Log-likelihood lost by assuming a photo negative.
const NEGATIVE_LOSS: f32 = 3.0;
/// Log-likelihood that the anchors' signs may lack for each nat of evidence from the pilots.
const SIGN_SLACK: f32 = 0.125;
/// Resistance to bending of the surface through the detected crossings.
const CROSSING_STIFFNESS: f32 = 0.1;
/// Resistances to bending tried for the surface through the matched anchors. A stiffer one
/// averages out more of their errors.
const STIFFNESSES: [f32; 3] = [5.0, 0.2, 0.01];
/// Typical distance between anchors and a surface, in modules, that shows sharper bends.
const MAX_SURFACE_ERROR: f32 = 0.06;
/// The same in pixels. Finer measurements are not possible.
const MAX_PIXEL_ERROR: f32 = 0.15;
/// Most rounds of matching anchors.
const MAX_PASSES: usize = 4;
/// Farthest a matched anchor may stray from its neighbors' trend, in modules.
const MAX_ANCHOR_STRAY: f32 = 0.4;
/// Normalized correlation below which an anchor counts as covered.
const MIN_ANCHOR_MATCH: f32 = 0.6;

/// Log-likelihood from which on the anchors alone are trusted to tell a whole symbol. One of
/// sixteen anchors may be misread.
const MIN_WHOLE_SCORE: f32 = 7.0;
/// The same for symbols with nine anchors, of which one may be missing.
const MIN_COMPACT_SCORE: f32 = 4.8;

/// One of the eight ways a square lattice can lie in the image, plus an origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Orientation {
    transposed: bool,
    flip_column: bool,
    flip_row: bool,
    origin: (i32, i32),
}

impl Orientation {
    /// All eight orientations, with the lattice's own origin.
    fn all() -> impl Iterator<Item = Self> {
        (0..8).map(|variant| Self {
            transposed: variant & 1 != 0,
            flip_column: variant & 2 != 0,
            flip_row: variant & 4 != 0,
            origin: (0, 0),
        })
    }

    /// Detected lattice coordinates to symbol `(column, row)`.
    fn apply(self, (a, b): (i32, i32)) -> (i32, i32) {
        let (column, row) = if self.transposed { (b, a) } else { (a, b) };
        (
            flip(column, self.flip_column) + self.origin.0,
            flip(row, self.flip_row) + self.origin.1,
        )
    }

    /// True if this orientation swaps the two directions of a crossing.
    fn flips_signs(self) -> bool {
        self.flip_column != self.flip_row
    }

    /// Symbol `(column, row)` to detected lattice coordinates, at any position.
    fn invert(self, symbol: Point) -> Point {
        let column = flip(symbol.x - self.origin.0 as f32, self.flip_column);
        let row = flip(symbol.y - self.origin.1 as f32, self.flip_row);
        if self.transposed {
            Point::new(row, column)
        } else {
            Point::new(column, row)
        }
    }
}

fn flip<T: Neg<Output = T>>(value: T, is_flipped: bool) -> T {
    if is_flipped { -value } else { value }
}

/// A possible interpretation of a lattice.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Reading {
    pub(crate) format: Format,
    orientation: Orientation,
    /// True if dark and light are swapped.
    is_negative: bool,
    /// Factor by which repetition in the image exaggerates the evidence from pilots.
    inflation: f32,
    /// Evidence from the signs of the anchors, in nats.
    pub(crate) sign_nats: f32,
    /// Evidence from pilots and anchors together, in nats.
    score: f32,
}

impl Reading {
    /// True if `other` differs in nothing but its score.
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        self.format == other.format
            && self.orientation == other.orientation
            && self.is_negative == other.is_negative
    }

    pub(crate) fn score(&self) -> f32 {
        self.score
    }

    /// Sign that anchor `index`, counted row by row, should have in the image.
    fn expected_sign(&self, index: usize) -> bool {
        let per_side = self.format.size.tiles + 1;
        self.format.anchor_sign(index / per_side, index % per_side) != self.is_negative
    }
}

/// An orientation and symbol size that the pilots support.
struct Supported {
    orientation: Orientation,
    size: Size,
    bits: usize,
    /// Evidence from the pilots.
    nats: f32,
    /// See [`Reading::inflation`].
    inflation: f32,
}

/// The modules around a lattice if its anchors have some pitch, sampled once and compared with
/// many readings.
struct Surroundings {
    pitch: Pitch,
    mosaic: Mosaic,
    /// Lattice node whose anchor starts at the mosaic's first module.
    first: (i32, i32),
    /// Tiles per side of the largest symbol of which the photo can show enough.
    largest: usize,
}

/// Tiles per side of the largest symbol that could be read if it filled a photo with the given
/// width and height, in which `lattice` was found.
fn largest_symbol(lattice: &Lattice, (width, height): (f32, f32)) -> usize {
    /// Smallest share of a symbol worth looking for. Only the shortest messages need less.
    const MIN_SHARE: f32 = 1.0 / 16.0;
    let (left, top, right, bottom) = lattice.bounds();
    let reach = MAX_TILES as i32;
    let rows = top - reach..=bottom + reach;
    let nodes =
        rows.flat_map(|row| (left - reach..=right + reach).map(move |column| (column, row)));
    let shown = nodes.filter(|&(column, row)| {
        let point = Point::new(column as f32, row as f32);
        lattice.plane.apply_visible(point).is_some_and(|pixel| {
            (0.0..width).contains(&pixel.x) && (0.0..height).contains(&pixel.y)
        })
    });
    (shown.count() as f32 / MIN_SHARE).sqrt() as usize
}

/// Lattice nodes around which the symbol seems to be uncovered.
struct OpenNodes {
    columns: usize,
    is_open: Vec<bool>,
}

impl OpenNodes {
    /// Looks at the nodes from `first` to `last`.
    ///
    /// A blurry photo hides single anchors, and a sticker hides neighboring ones too.
    fn new(lattice: &Lattice, first: (i32, i32), last: (i32, i32)) -> Self {
        /// Anchors, out of nine, that show that the middle one was only missed.
        const NEAR: usize = 4;
        let columns = (last.0 - first.0 + 1) as usize;
        let is_open = (first.1..=last.1)
            .flat_map(|row| (first.0..=last.0).map(move |column| (column, row)))
            .map(|(column, row)| {
                let is_found = |key: &(i32, i32)| lattice.anchors.contains_key(key);
                let near = nodes_around((column, row), 1).filter(is_found);
                is_found(&(column, row)) || near.count() >= NEAR
            })
            .collect();
        Self { columns, is_open }
    }

    /// True if the node nearest to the module at `(column, row)` is open.
    fn shows(&self, pitch: Pitch, column: usize, row: usize) -> bool {
        self.is_open[nearest_node(pitch, row) * self.columns + nearest_node(pitch, column)]
    }
}

/// Index of the anchor nearest to the module at index `module`, along one axis.
fn nearest_node(pitch: Pitch, module: usize) -> usize {
    let pitch = pitch.modules();
    (module + pitch / 2).saturating_sub(ANCHOR / 2) / pitch
}

impl Surroundings {
    /// Samples `image`, which is `zoom` times as large as the one `lattice` was found in.
    ///
    /// Covers one tile beyond the lattice on every side.
    fn new(lattice: &Lattice, pitch: Pitch, (image, zoom): (&RgbImage, f32)) -> Self {
        let (left, top, right, bottom) = lattice.bounds();
        let open = OpenNodes::new(lattice, (left - 1, top - 1), (right + 1, bottom + 1));
        let size = (image.width() as f32 / zoom, image.height() as f32 / zoom);
        let sizes = pitch.tiles();
        let largest = largest_symbol(lattice, size).clamp(*sizes.start(), *sizes.end());
        Self::over(
            (lattice, pitch),
            (Bounds((left, top), (right, bottom)), open),
            (image, zoom),
            largest,
        )
    }

    /// Samples the area of a lattice within some bounds and one tile beyond on every side.
    fn over(
        (lattice, pitch): (&Lattice, Pitch),
        (Bounds((left, top), (right, bottom)), open): (Bounds, OpenNodes),
        (image, zoom): (&RgbImage, f32),
        largest: usize,
    ) -> Self {
        let first = (left - 1, top - 1);
        let modules = |low: i32, high: i32| {
            let tiles = (high - low + 2) as usize;
            Size { tiles, pitch }.side()
        };
        let size = (modules(left, right), modules(top, bottom));
        let nodes = |first: i32, count: usize| Steps {
            first: first as f32 + (0.5 - ANCHOR as f32 / 2.0) / pitch.modules() as f32,
            step: 1.0 / pitch.modules() as f32,
            count,
        };
        let raster = lattice.raster((nodes(first.0, size.0), nodes(first.1, size.1)), zoom);
        let mosaic = Mosaic::new(image, size, &raster, |column, row| {
            open.shows(pitch, column, row)
        });
        Self {
            pitch,
            mosaic,
            first,
            largest,
        }
    }

    /// Mosaic index of the symbol's first module and steps to the next column and row, for
    /// an assumed orientation.
    fn walk(&self, orientation: Orientation) -> (isize, isize, isize) {
        let pitch = self.pitch.modules() as isize;
        let along = |origin: i32, is_flipped: bool| {
            let offset = -origin as isize * pitch;
            if is_flipped {
                (ANCHOR as isize - 1 - offset, -1)
            } else {
                (offset, 1)
            }
        };
        let column = along(orientation.origin.0, orientation.flip_column);
        let row = along(orientation.origin.1, orientation.flip_row);
        let line = self.mosaic.columns as isize;
        let (column_scale, row_scale) = if orientation.transposed {
            (line, 1)
        } else {
            (1, line)
        };
        let first = (self.first.0 as isize + self.first.1 as isize * line) * pitch;
        let corner = column.0 * column_scale + row.0 * row_scale - first;
        (corner, column.1 * column_scale, row.1 * row_scale)
    }

    /// The same for a symbol that starts at the first corner of a lattice `turned` this way.
    fn walk_from_corner(&self, bounds: Bounds, turned: Orientation) -> (isize, isize, isize) {
        let (low, _) = bounds.within_symbol(turned);
        self.walk(Orientation {
            origin: (turned.origin.0 - low.0, turned.origin.1 - low.1),
            ..turned
        })
    }

    /// Ranks all orientations and origins by a small sample of pilots, and returns the
    /// best ones.
    ///
    /// Also returns how much stronger the evidence for the wrong ones is than chance
    /// explains. It is one unless the image repeats itself.
    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    fn promising(&self, bounds: Bounds, absent: &AbsentAnchors) -> (Vec<Orientation>, f32) {
        /// Lattice steps that must lie inside the symbol.
        const OVERLAP: i32 = 2;
        let pilots = pilots(self.pitch);
        let (block, per_side) = (self.pitch.pilot_block(), self.pitch.blocks_per_side());
        let blocks_per_tile = (self.pitch.modules() / block) as isize;
        let mut ranked = Vec::new();
        for turned in Orientation::all() {
            let (low, high) = bounds.within_symbol(turned);
            let open = self.open_blocks(bounds, turned);
            let (rows, columns) = bounds.origins(turned, (self.largest, OVERLAP));
            let columns = clips(self.pitch, columns, (low.0, high.0));
            let walk = self.walk_from_corner(bounds, turned);
            let spots = spot_steps(block, walk);
            for (rows, open_rows) in clips(self.pitch, rows, (low.1, high.1)) {
                let open = open.within(&open_rows);
                for (columns, open_columns) in &columns {
                    let samples = open.samples(&open_rows, open_columns);
                    let samples = samples.map(|places| {
                        let places = places.iter().map(|&(row, column)| {
                            let first = (row * block, column * block);
                            (row * per_side + column, step(walk, first))
                        });
                        places.collect::<Vec<_>>()
                    });
                    let origins = rows.clone().flat_map(|row| {
                        let columns = columns.clone();
                        columns.map(move |column| (column, row))
                    });
                    let orientations = origins.map(|origin| Orientation { origin, ..turned });
                    let is_plausible = |orientation: &Orientation| {
                        // The smallest symbol that contains the lattice's first corner.
                        let (column, row) = orientation.origin;
                        let last = (low.0 + column).max(low.1 + row).max(1);
                        absent.within(*orientation, last) <= absent.limit
                    };
                    ranked.extend(orientations.filter(is_plausible).map(|orientation| {
                        let (column, row) = orientation.origin;
                        let first = ((low.1 + row) as isize * per_side as isize
                            + (low.0 + column) as isize)
                            * blocks_per_tile;
                        let nats = samples.each_ref().map(|places| {
                            self.nats(places.iter().map(|&(place, module)| {
                                let pilot = pilots[place.wrapping_add_signed(first)];
                                (
                                    pilot.label(),
                                    module.wrapping_add_signed(spots[pilot.spot()]),
                                )
                            }))
                        });
                        (nats[0].max(nats[1]), orientation)
                    }));
                }
            }
        }
        ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
        let tail = ranked.get(ranked.len() / 100).map_or(0.0, |entry| entry.0);
        ranked.truncate(PROMISING);
        let orientations = ranked.into_iter().map(|(_, orientation)| orientation);
        (orientations.collect(), (tail / CHANCE_TAIL).max(1.0))
    }

    /// Orientations and sizes with enough evidence from the pilots.
    fn supported(&self, bounds: Bounds, absent: &AbsentAnchors) -> Vec<Supported> {
        let (promising, inflation) = self.promising(bounds, absent);
        let mut supported = Vec::new();
        for orientation in promising {
            let tallies = self.tallies_by_size(bounds, orientation);
            let sizes = tallies.iter().enumerate().take(self.largest + 1);
            for (tiles, tally) in sizes.skip(*self.pitch.tiles().start()) {
                let nats = tally.nats(&self.mosaic);
                let size = self.size(tiles);
                supported.extend(
                    (1..=MAX_BITS)
                        .map(|bits| Supported {
                            orientation,
                            size,
                            bits,
                            nats: nats[bits] / inflation,
                            inflation,
                        })
                        .filter(|entry| entry.nats >= MIN_FIRST_EVIDENCE),
                );
            }
        }
        supported
    }

    fn size(&self, tiles: usize) -> Size {
        Size {
            tiles,
            pitch: self.pitch,
        }
    }

    /// Lists the pilot blocks that are not covered if the lattice is `turned` this way.
    ///
    /// Origins are whole tiles apart, so they make no difference.
    fn open_blocks(&self, bounds: Bounds, turned: Orientation) -> OpenBlocks {
        let (low, high) = bounds.within_symbol(turned);
        let walk = self.walk_from_corner(bounds, turned);
        let (rows, columns) = (
            blocks_across(self.pitch, low.1, high.1),
            blocks_across(self.pitch, low.0, high.0),
        );
        let colors = self.mosaic.colors();
        // Covered areas are larger than blocks, so none fits between the corners of one.
        let length = self.pitch.pilot_block();
        let ends = |block: usize| [block * length, (block + 1) * length - 1];
        let is_open = |&(row, column): &(usize, usize)| {
            ends(row).into_iter().any(|row| {
                let mut columns = ends(column).into_iter();
                columns.any(|column| colors[step(walk, (row, column))][3] > 0.0)
            })
        };
        let places = (0..rows).flat_map(|row| (0..columns).map(move |column| (row, column)));
        let mut places = places.filter(is_open).enumerate().collect::<Vec<_>>();
        places.sort_unstable_by_key(|(index, _)| index.reverse_bits());
        OpenBlocks {
            places: places.into_iter().map(|(_, place)| place).collect(),
        }
    }

    /// Evidence from some `pilots`, given by label and mosaic index.
    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    fn nats(&self, pilots: impl Iterator<Item = (usize, usize)>) -> f32 {
        let nats = self.mosaic.tally(pilots).nats(&self.mosaic);
        nats.into_iter().fold(0.0, f32::max)
    }

    /// Colors of the pilots in every size of symbol under an assumed orientation.
    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    fn tallies_by_size(&self, bounds: Bounds, orientation: Orientation) -> Vec<Tally> {
        let walk = self.walk(orientation);
        let mut tallies = vec![Tally::default(); self.pitch.tiles().end() + 1];
        let (rows, columns) = bounds.blocks(self.pitch, orientation);
        let (block, per_side) = (self.pitch.pilot_block(), self.pitch.blocks_per_side());
        for row in rows {
            let pilots = &pilots(self.pitch)[row * per_side..][..per_side];
            for (column, pilot) in columns.clone().zip(&pilots[columns.clone()]) {
                let Some(module) = pilot.module(block, (row, column)) else {
                    continue;
                };
                // The smallest symbol that contains the pilot.
                let last = module.0.max(module.1);
                let tiles = (last + 1)
                    .saturating_sub(ANCHOR)
                    .div_ceil(self.pitch.modules());
                self.mosaic
                    .count(pilot.label(), step(walk, module), &mut tallies[tiles]);
            }
        }
        for tiles in 1..tallies.len() {
            let (smaller, larger) = tallies.split_at_mut(tiles);
            larger[0].include(&smaller[tiles - 1]);
        }
        tallies
    }
}

/// Pilot blocks of a lattice that are not covered, for one of its orientations.
struct OpenBlocks {
    /// Rows and columns relative to the lattice's first block. Any number of them from the
    /// start on is spread evenly.
    places: Vec<(usize, usize)>,
}

impl OpenBlocks {
    /// Only those in some `rows`.
    fn within(&self, rows: &Range<usize>) -> Self {
        let places = self.places.iter().filter(|(row, _)| rows.contains(row));
        Self {
            places: places.copied().collect(),
        }
    }

    /// Chooses blocks to compare from the `rows` and `columns` that lie inside a symbol.
    ///
    /// The first ones are a dense corner, which belongs to a single symbol even if several
    /// share the lattice. The others, if there are any, come from everywhere and still count
    /// if that corner is covered. Blocks in other rows must be gone already.
    fn samples(&self, rows: &Range<usize>, columns: &Range<usize>) -> [Vec<(usize, usize)>; 2] {
        /// Blocks per axis of the corner.
        const CORNER: usize = 8;
        /// Blocks from everywhere.
        const SAMPLE: usize = 80;
        let (last_row, last_column) = (rows.start + CORNER, columns.start + CORNER);
        let is_larger = rows.len() * columns.len() > CORNER * CORNER;
        let mut corner = Vec::with_capacity(CORNER * CORNER);
        let mut others = Vec::with_capacity(SAMPLE);
        for &(row, column) in &self.places {
            if !columns.contains(&column) {
                continue;
            }
            if row < last_row && column < last_column {
                corner.push((row, column));
            }
            if is_larger && others.len() < SAMPLE {
                others.push((row, column));
            }
        }
        [corner, others]
    }
}

/// Groups the `origins` of one axis by the blocks, relative to the lattice's first one, that
/// lie inside a symbol. `low` and `high` are the lattice's ends for the origin zero.
fn clips(
    pitch: Pitch,
    origins: RangeInclusive<i32>,
    (low, high): (i32, i32),
) -> Vec<(RangeInclusive<i32>, Range<usize>)> {
    let mut groups: Vec<(RangeInclusive<i32>, Range<usize>)> = Vec::new();
    for origin in origins {
        let blocks = blocks_between(pitch, low + origin, high + origin);
        let first = (low + origin) as isize * (pitch.modules() / pitch.pilot_block()) as isize;
        let inside =
            blocks.start.saturating_add_signed(-first)..blocks.end.saturating_add_signed(-first);
        match groups.last_mut() {
            Some((origins, blocks)) if *blocks == inside => *origins = *origins.start()..=origin,
            _ => groups.push((origin..=origin, inside)),
        }
    }
    groups
}

/// Number of pilot blocks along one axis from one anchor to another.
fn blocks_across(pitch: Pitch, low: i32, high: i32) -> usize {
    (high - low) as usize * pitch.modules() / pitch.pilot_block() + 1
}

/// Pilot blocks along one axis between two anchors, as far as symbols reach.
fn blocks_between(pitch: Pitch, low: i32, high: i32) -> Range<usize> {
    let (tile, block) = (pitch.modules(), pitch.pilot_block());
    let end = (high.max(0) as usize * tile).div_ceil(block) + 1;
    low.max(0) as usize * tile / block..end.min(pitch.blocks_per_side())
}

/// Steps from the first module of a block with this side to each [spot](BlockPilot::spot), for a
/// [walk](Surroundings::walk). The last one leads out of any mosaic.
fn spot_steps(
    block: usize,
    (_, across, down): (isize, isize, isize),
) -> [isize; BlockPilot::NOWHERE + 1] {
    std::array::from_fn(|spot| {
        if spot == BlockPilot::NOWHERE {
            isize::MAX / 2
        } else {
            (spot / block) as isize * down + (spot % block) as isize * across
        }
    })
}

/// Mosaic index of the module at `(row, column)` when walking through a symbol. The lattice's
/// margin ensures that modules near its edge do not wrap around.
fn step((corner, across, down): (isize, isize, isize), (row, column): (usize, usize)) -> usize {
    (corner + column as isize * across + row as isize * down) as usize
}

/// The pilot of a block: its place among the modules times [`MAX_COLORS`] plus its label.
#[derive(Debug, Clone, Copy)]
struct BlockPilot(u16);

impl BlockPilot {
    /// Spot of a pilot that does not exist.
    const NOWHERE: usize = MAX_PILOT_BLOCK * MAX_PILOT_BLOCK;

    fn new(pitch: Pitch, (row, column): (usize, usize)) -> Self {
        let (side, block) = (pitch.largest().side(), pitch.pilot_block());
        let pilot = pitch.pilot_in_block(row, column);
        let is_used =
            pilot.row < side && pilot.column < side && !pitch.is_anchor(pilot.row, pilot.column);
        let spot = if is_used {
            pilot.row % block * block + pilot.column % block
        } else {
            Self::NOWHERE
        };
        Self((spot * MAX_COLORS) as u16 + u16::from(pilot.label(MAX_BITS)))
    }

    /// Label in a symbol with [`MAX_COLORS`].
    fn label(self) -> usize {
        usize::from(self.0) % MAX_COLORS
    }

    /// Row-major index of the module within its block, or [`NOWHERE`](Self::NOWHERE).
    fn spot(self) -> usize {
        usize::from(self.0) / MAX_COLORS
    }

    /// Row and column of the module, for the side, row and column of the block.
    fn module(self, block: usize, (row, column): (usize, usize)) -> Option<(usize, usize)> {
        let spot = self.spot();
        (spot != Self::NOWHERE)
            .then_some((row * block + spot / block, column * block + spot % block))
    }
}

/// Pilots by block of the largest symbol with this pitch. Smaller symbols use its first blocks.
fn pilots(pitch: Pitch) -> &'static [BlockPilot] {
    static PILOTS: LazyLock<[Vec<BlockPilot>; Pitch::ALL.len()]> = LazyLock::new(|| {
        Pitch::ALL.map(|pitch| {
            let per_side = pitch.blocks_per_side();
            (0..per_side * per_side)
                .map(|block| BlockPilot::new(pitch, (block / per_side, block % per_side)))
                .collect()
        })
    });
    &PILOTS[pitch.index()]
}

/// First and last lattice column and row.
#[derive(Debug, Clone, Copy)]
struct Bounds((i32, i32), (i32, i32));

impl Bounds {
    /// Corners in symbol coordinates, smaller one first.
    fn within_symbol(self, orientation: Orientation) -> ((i32, i32), (i32, i32)) {
        let (a, b) = (orientation.apply(self.0), orientation.apply(self.1));
        ((a.0.min(b.0), a.1.min(b.1)), (a.0.max(b.0), a.1.max(b.1)))
    }

    /// Rows and columns of all origins that put a fair part of the lattice into a symbol with
    /// up to `largest` tiles per side, where at least `overlap` lattice steps lie inside.
    fn origins(
        self,
        turned: Orientation,
        (largest, overlap): (usize, i32),
    ) -> (RangeInclusive<i32>, RangeInclusive<i32>) {
        let (low, high) = self.within_symbol(turned);
        let range = |low: i32, high: i32| overlap - high..=largest as i32 - overlap - low;
        (range(low.1, high.1), range(low.0, high.0))
    }

    /// All orientations that put the lattice's first corner within `slack` of the symbol's.
    fn aligned(self, slack: i32) -> impl Iterator<Item = Orientation> {
        let offsets = move || -slack..=slack;
        Orientation::all().flat_map(move |turned| {
            let (low, _) = self.within_symbol(turned);
            offsets().flat_map(move |row| {
                offsets().map(move |column| Orientation {
                    origin: (column - low.0, row - low.1),
                    ..turned
                })
            })
        })
    }

    /// Rows and columns of the pilot blocks that the lattice covers.
    fn blocks(self, pitch: Pitch, orientation: Orientation) -> (Range<usize>, Range<usize>) {
        let (low, high) = self.within_symbol(orientation);
        (
            blocks_between(pitch, low.1, high.1),
            blocks_between(pitch, low.0, high.0),
        )
    }
}

/// Interprets `lattice` as a symbol that is completely visible, by the bright directions of
/// its anchors alone.
///
/// This is much faster than [`readings`] and nearly always right for clear photos. The
/// results are only guesses, because the lattice may cover a part of a symbol or several. There
/// is more than one if compact symbols of different formats suit the anchors equally well, as
/// they may if a logo hides the anchor in the middle.
pub(crate) fn whole_symbols(lattice: &Lattice) -> Vec<Reading> {
    let (left, top, right, bottom) = lattice.bounds();
    let bounds = Bounds((left, top), (right, bottom));
    let tiles = (right - left).max(bottom - top) as usize;
    let signs = signs(lattice);
    // The outermost row or column may be missing, or belong to something else.
    let found = (0..=1).map(|slack| {
        let guesses = Size::all()
            .filter(|size| size.tiles.abs_diff(tiles) <= slack)
            .flat_map(|size| (1..=MAX_BITS).map(move |bits| (size, bits)))
            .flat_map(|size| {
                let orientations = bounds.aligned(slack as i32);
                orientations.map(move |orientation| (orientation, size))
            });
        let mut readings = guesses
            .flat_map(|(orientation, size)| rate_readings(&signs, orientation, size))
            .filter(|reading| {
                let least = if reading.format.size.is_compact() {
                    MIN_COMPACT_SCORE
                } else {
                    MIN_WHOLE_SCORE
                };
                reading.score >= least
            })
            .collect::<Vec<_>>();
        let best = readings
            .iter()
            .copied()
            .max_by(|a, b| a.score.total_cmp(&b.score));
        if let Some(best) = best {
            let has_equals = best.format.size.is_compact();
            readings.retain(|reading| {
                reading.is_same(&best) || (has_equals && reading.score >= best.score)
            });
        }
        readings
    });
    let mut found = found.skip_while(Vec::is_empty);
    found.next().unwrap_or_default()
}

/// Lists the most plausible formats and orientations of `lattice`, best first.
///
/// The pilots settle where the lattice lies within its symbol, because their positions do
/// not depend on the format. The bright direction of each anchor then gives one sign; the
/// signs are compared with those of all sizes and color counts, for all code rates and
/// both polarities at once with a Walsh-Hadamard transform. Anchors expected inside the
/// photo but not found count against a reading.
///
/// `photo_size` is the width and height of the image the lattice was found in, and `image` is
/// `zoom` times as large.
pub(crate) fn readings(
    lattice: &Lattice,
    photo_size: (usize, usize),
    (image, zoom): (&RgbImage, f32),
) -> Vec<Reading> {
    /// Anchors that rule out symbols with only nine of them. The others would be chance.
    const MANY: usize = 18;
    let (left, top, right, bottom) = lattice.bounds();
    let bounds = Bounds((left, top), (right, bottom));
    let absent = AbsentAnchors::new(lattice, photo_size);
    let is_plausible = |pitch: &Pitch| *pitch == Pitch::REGULAR || lattice.anchors.len() < MANY;
    let supported = Pitch::ALL
        .into_iter()
        .filter(is_plausible)
        .flat_map(|pitch| {
            Surroundings::new(lattice, pitch, (image, zoom)).supported(bounds, &absent)
        })
        .collect::<Vec<_>>();
    let Some(best) = supported.iter().map(|entry| entry.nats).reduce(f32::max) else {
        return Vec::new();
    };
    // Stickers and logos cost the true size more evidence than a smaller one that avoids
    // them, so plentiful evidence must not outvote the anchors.
    let scale = (SATURATION / best).min(1.0);
    let signs = signs(lattice);
    let mut readings = Vec::new();
    for entry in supported {
        let Supported {
            orientation,
            size,
            bits,
            nats,
            inflation,
        } = entry;
        if scale * (best - nats) > MAX_DEFICIT {
            continue;
        }
        let absences = absent
            .within(orientation, size.tiles as i32)
            .min(MAX_ABSENCES);
        let absence = ABSENCE_LOSS * absences as f32;
        readings.extend(
            rate_readings(&signs, orientation, (size, bits))
                // Regular patterns such as checkerboards fail here.
                .filter(|reading| reading.score - absence > -SIGN_SLACK * nats)
                .map(|reading| Reading {
                    inflation,
                    score: scale * nats + reading.score - absence,
                    ..reading
                }),
        );
    }
    readings.sort_by(|a, b| b.score.total_cmp(&a.score));
    let best = readings.first().map_or(0.0, |reading| reading.score);
    readings.truncate(MAX_READINGS);
    readings.retain(|reading| reading.score >= best - MAX_DEFICIT);
    readings
}

/// Log-likelihood ratios of an anchor with a positive and a negative sign to other modules, where
/// the normalized correlation with a positive one is `agreement`.
pub(crate) fn anchor_nats(agreement: f32) -> [f32; 2] {
    /// Share of anchors that are covered or destroyed.
    const LOST: f32 = 0.4;
    /// Correlation of a partly damaged anchor. All larger ones are equally likely.
    const LEAST: f32 = 0.2;
    /// Spread of the correlation with random modules.
    const SPREAD: f32 = 0.27;
    let chance = (-0.5 * (agreement / SPREAD).powi(2)).exp() / (SPREAD * TAU.sqrt());
    [agreement, -agreement].map(|value| {
        let density = f32::from(value > LEAST) / (1.0 - LEAST);
        (LOST + (1.0 - LOST) * density / chance).ln()
    })
}

/// Lists the most plausible symbols on a lattice whose geometry is known, best first.
///
/// All anchors and pilots are judged together, because many of them may show wrong colors.
///
/// `image` is `zoom` times as large as the one `anchorage` was found in.
pub(crate) fn readings_on(anchorage: &Anchorage, image: &RgbImage, zoom: f32) -> Vec<Reading> {
    /// Interpretations that are looked at closely.
    const CHOICES: usize = 1 << 12;
    /// Evidence, in nats, by which a reading may fall short of the best one.
    const DEFICIT: f32 = 10.0;
    /// Evidence, in nats, that a symbol loses for each e-fold of it outside of the photo.
    /// Symbols that fit only if most of them is hidden are rarely real.
    const SHARE_WEIGHT: f32 = 10.0;
    let columns = anchorage.columns as i32;
    let nats = anchorage
        .agreements
        .iter()
        .map(|agreement| agreement.map_or([0.0; 2], anchor_nats))
        .collect::<Vec<_>>();
    let mut choices = choices(anchorage, &nats, (image, zoom));
    choices.sort_unstable_by(|a, b| b.bound.total_cmp(&a.bound));
    choices.truncate(CHOICES);
    let mut readings: Vec<Reading> = Vec::new();
    let mut best = 0.0_f32;
    for choice in choices {
        if choice.bound < best - DEFICIT {
            break;
        }
        let Supported {
            orientation,
            size,
            bits,
            nats: pilots,
            ..
        } = choice.supported;
        for reading in anchor_readings(&nats, columns, orientation, (size, bits)) {
            let score = reading.score + pilots;
            if score >= best - DEFICIT {
                best = best.max(score);
                readings.push(Reading { score, ..reading });
            }
        }
    }
    readings.sort_by(|a, b| b.score.total_cmp(&a.score));
    readings.truncate(MAX_READINGS);
    readings.retain(|reading| reading.score >= best - DEFICIT);
    let size = (image.width() as f32 / zoom, image.height() as f32 / zoom);
    for reading in &mut readings {
        let share = anchorage.shown_share(reading, size).max(f32::MIN_POSITIVE);
        reading.score += SHARE_WEIGHT * share.ln() - anchorage.doubt;
    }
    readings
}

/// A symbol that is worth a closer look.
struct Choice {
    supported: Supported,
    /// Largest evidence, in nats, that anchors and pilots can give.
    bound: f32,
}

/// Lists the orientations and sizes that many of the anchors agree with, given the `nats` of
/// both signs of each.
fn choices(
    anchorage: &Anchorage,
    nats: &[[f32; 2]],
    (image, zoom): (&RgbImage, f32),
) -> Vec<Choice> {
    /// Least evidence from the anchors, in nats, and as a share of what all together can give.
    const LEAST: (f32, f32) = (12.0, 0.7);
    /// Tiles by which a symbol may exceed the lattice.
    const MAX_EXCESS: usize = 8;
    let (columns, rows) = (anchorage.columns, nats.len() / anchorage.columns);
    let highest = |[positive, negative]: [f32; 2]| positive.max(negative);
    let all = nats.iter().map(|&nats| highest(nats).max(0.0)).sum::<f32>();
    let least = LEAST.0.max(LEAST.1 * all);
    if all < least {
        return Vec::new();
    }
    let sums = AreaSums::new((columns, rows), |column, row| {
        [highest(nats[row * columns + column])]
    });
    let longest = columns.max(rows);
    let sizes = anchorage.pitch.tiles();
    let smallest = *sizes.start();
    let largest = (longest + longest.min(MAX_EXCESS)).clamp(smallest, *sizes.end());
    let bounds = Bounds((0, 0), (columns as i32 - 1, rows as i32 - 1));
    let open = OpenNodes {
        columns: columns + 2,
        is_open: (-1..=rows as i32)
            .flat_map(|row| (-1..=columns as i32).map(move |column| (column, row)))
            .map(|key| anchorage.is_open(key))
            .collect(),
    };
    let surroundings = Surroundings::over(
        (&anchorage.surface, anchorage.pitch),
        (bounds, open),
        (image, zoom),
        largest,
    );
    let anchors_inside = |orientation: Orientation, tiles: usize| {
        let (a, b) = (
            orientation.invert(Point::default()),
            orientation.invert(Point::new(tiles as f32, tiles as f32)),
        );
        let range = |a: f32, b: f32| a.min(b).max(0.0) as usize..(a.max(b) + 1.0).max(0.0) as usize;
        let [anchors] = sums.within(range(a.x, b.x), range(a.y, b.y));
        anchors
    };
    let mut choices = Vec::new();
    let mut sizes = Vec::with_capacity(largest);
    for turned in Orientation::all() {
        let (rows, columns) = bounds.origins(turned, (largest, 1));
        let origins = rows.flat_map(|row| columns.clone().map(move |column| (column, row)));
        for origin in origins {
            let orientation = Orientation { origin, ..turned };
            // Larger symbols contain all anchors of smaller ones.
            sizes.clear();
            sizes.extend(
                (smallest..=largest)
                    .rev()
                    .map(|tiles| (tiles, anchors_inside(orientation, tiles)))
                    .take_while(|&(_, anchors)| anchors > least),
            );
            if sizes.is_empty() {
                continue;
            }
            let tallies = surroundings.tallies_by_size(bounds, orientation);
            for &(tiles, anchors) in &sizes {
                let pilots = tallies[tiles].nats(&surroundings.mosaic);
                let size = surroundings.size(tiles);
                choices.extend((1..=MAX_BITS).map(|bits| Choice {
                    supported: Supported {
                        orientation,
                        size,
                        bits,
                        nats: pilots[bits],
                        inflation: 1.0,
                    },
                    bound: anchors + pilots[bits],
                }));
            }
        }
    }
    choices
}

impl Anchorage {
    /// Follows the anchors and the module grid within the symbol of `reading` more closely, and
    /// returns whether the grid is clear enough for that.
    ///
    /// `windows` show the `image` that this was found in. A loose fit trusts anchors whose
    /// neighbors moved differently, which helps with crumpled paper.
    pub(crate) fn polish(
        &mut self,
        reading: &Reading,
        (image, windows): (&RgbImage, &Windows),
        is_loose: bool,
    ) -> bool {
        /// Points measured per tile along each axis.
        const DENSITY: usize = 3;
        let is_known = self.follow_anchors(reading, image, is_loose);
        let per_side = DENSITY * reading.format.size.tiles + 1;
        let nodes = grid(per_side)
            .map(|node| {
                reading
                    .orientation
                    .invert(node.scaled(1.0 / DENSITY as f32))
            })
            .collect::<Vec<_>>();
        let mut is_node_known = vec![false; nodes.len()];
        let anchors_per_side = reading.format.size.tiles + 1;
        for (index, is_known) in is_known.into_iter().enumerate() {
            let (row, column) = (index / anchors_per_side, index % anchors_per_side);
            is_node_known[DENSITY * (row * per_side + column)] = is_known;
        }
        let polished = windows.polished(self, &nodes, &is_node_known);
        let is_clear = polished.is_some();
        if let Some(surface) = polished {
            self.surface = surface;
        }
        is_clear
    }

    /// Bends the surface through the anchors of `reading` that are found next to it, and returns
    /// which ones are, row by row.
    fn follow_anchors(&mut self, reading: &Reading, image: &RgbImage, is_loose: bool) -> Vec<bool> {
        const ROUNDS: usize = 3;
        let mut is_found = Vec::new();
        for round in 0..ROUNDS {
            let to_lattice = |anchor| reading.orientation.invert(anchor);
            let frames = grid(reading.format.size.tiles + 1)
                .map(|anchor| {
                    Frame::new(anchor, reading.format.size.pitch, |at| {
                        self.surface.pixel(to_lattice(at))
                    })
                })
                .collect::<Vec<_>>();
            let strays = anchor_strays(image, reading, &frames);
            // Look-alikes are most common while the surface is still far off.
            let accepts_all = is_loose && round > 0;
            is_found = (0..strays.len())
                .map(|index| {
                    strays[index].is_some() && (accepts_all || is_steady(&strays, &frames, index))
                })
                .collect();
            let shifts = strays.iter().zip(&is_found);
            let shifts = shifts.map(|(stray, is_found)| stray.filter(|_| *is_found));
            let pairs = grid(reading.format.size.tiles + 1).zip(&frames).zip(shifts);
            let pairs = pairs.map(|((anchor, frame), shift)| {
                let pixel = frame.center.plus(shift.unwrap_or_default());
                (to_lattice(anchor), pixel)
            });
            self.surface = self.surface.bent_through(&pairs.collect::<Vec<_>>());
        }
        is_found
    }

    /// Share of a symbol's anchors that lie in a photo with the given width and height.
    fn shown_share(&self, reading: &Reading, (width, height): (f32, f32)) -> f32 {
        let per_side = reading.format.size.tiles + 1;
        let shown = grid(per_side).filter(|&node| {
            let pixel = self.surface.visible_pixel(reading.orientation.invert(node));
            pixel.is_some_and(|pixel| {
                (0.0..width).contains(&pixel.x) && (0.0..height).contains(&pixel.y)
            })
        });
        shown.count() as f32 / (per_side * per_side) as f32
    }
}

/// Points of a square grid, row by row.
fn grid(per_side: usize) -> impl Iterator<Item = Point> {
    (0..per_side * per_side)
        .map(move |index| Point::new((index % per_side) as f32, (index / per_side) as f32))
}

/// How far each anchor of `reading` lies from its frame, if it is found nearby.
fn anchor_strays(image: &RgbImage, reading: &Reading, frames: &[Frame]) -> Vec<Option<Point>> {
    let frames = frames.iter().enumerate();
    frames
        .map(|(index, start)| {
            let found = match_anchor(image, start, reading.expected_sign(index))?;
            Some(found.minus(start.center))
        })
        .collect()
}

/// Judges every code rate of a symbol with a given number of tiles and bits by the `nats` of
/// both signs of each anchor, row by row.
fn anchor_readings(
    nats: &[[f32; 2]],
    columns: i32,
    orientation: Orientation,
    (size, bits): (Size, usize),
) -> impl Iterator<Item = Reading> {
    let format = Format::first(size, bits);
    let range = 0..=size.tiles as i32;
    let mut sum = 0.0;
    let mut balances = [0.0; RATE_COUNT];
    for (index, [positive, negative]) in nats.iter().enumerate() {
        let (column, row) = orientation.apply((index as i32 % columns, index as i32 / columns));
        if range.contains(&column) && range.contains(&row) {
            let (row, column) = (row as usize, column as usize);
            // A positive anchor is bright along the main diagonal.
            let is_positive = format.anchor_sign(row, column) == orientation.flips_signs();
            let half = 0.5 * (positive - negative);
            sum += 0.5 * (positive + negative);
            balances[Format::rate_mask(size, row, column)] +=
                if is_positive { half } else { -half };
        }
    }
    transform(&mut balances);
    Format::distinct(size, bits)
        .zip(balances)
        .map(move |(format, balance)| {
            let is_negative = balance < 0.0;
            let score = sum + balance.abs() - if is_negative { NEGATIVE_LOSS } else { 0.0 };
            Reading {
                format,
                orientation,
                is_negative,
                inflation: 1.0,
                sign_nats: score,
                score,
            }
        })
}

/// Lattice coordinates and sign of every anchor.
fn signs(lattice: &Lattice) -> Vec<((i32, i32), bool)> {
    let anchors = lattice.anchors.iter();
    anchors
        .map(|(&key, crossing)| (key, anchor_sign(lattice, key, crossing)))
        .collect()
}

/// Judges every code rate of a symbol with a given number of tiles and bits by the `signs` of
/// the anchors, if any lie inside.
fn rate_readings(
    signs: &[((i32, i32), bool)],
    orientation: Orientation,
    (size, bits): (Size, usize),
) -> impl Iterator<Item = Reading> {
    let placed = signs
        .iter()
        .map(|&(key, sign)| (orientation.apply(key), sign != orientation.flips_signs()));
    let inside = AnchorsInside::new(placed, size, bits);
    let anchors = signs.len();
    inside.into_iter().flat_map(move |inside| {
        let outside = (anchors - inside.count).min(MAX_OUTSIDE);
        let balances = Format::distinct(size, bits).zip(inside.rate_balances());
        balances.map(move |(format, balance)| {
            let matches = (inside.count as i32 + balance.abs()) / 2;
            let mismatches = inside.count as i32 - matches;
            let is_negative = balance < 0;
            let signs = MATCH_GAIN * matches as f32 - MISMATCH_LOSS * mismatches as f32;
            Reading {
                format,
                orientation,
                is_negative,
                inflation: 1.0,
                sign_nats: signs - SIGN_CHOICES,
                score: signs
                    - OUTSIDE_LOSS * outside as f32
                    - if is_negative { NEGATIVE_LOSS } else { 0.0 },
            }
        })
    })
}

/// Lattice positions that lie inside the photo but where no anchor was found.
struct AbsentAnchors {
    /// Lattice coordinates of the first table cell.
    first: (i32, i32),
    sums: AreaSums<i32, 1>,
    /// Most that a symbol on the lattice may have.
    limit: i32,
}

impl AbsentAnchors {
    fn new(lattice: &Lattice, (width, height): (usize, usize)) -> Self {
        /// Absent anchors for each one that was found.
        const MAX_SHARE: i32 = 4;
        let reach = MAX_TILES as i32;
        let (left, top, right, bottom) = lattice.bounds();
        let first = (left - reach, top - reach);
        let size = (
            (right + reach - first.0 + 1) as usize,
            (bottom + reach - first.1 + 1) as usize,
        );
        let sums = AreaSums::new(size, |column, row| {
            let key = (first.0 + column as i32, first.1 + row as i32);
            let point = Point::new(key.0 as f32, key.1 as f32);
            let is_absent = !lattice.anchors.contains_key(&key)
                && lattice.visible_pixel(point).is_some_and(|pixel| {
                    (0.0..width as f32).contains(&pixel.x)
                        && (0.0..height as f32).contains(&pixel.y)
                });
            [i32::from(is_absent)]
        });
        Self {
            first,
            sums,
            limit: MAX_SHARE * lattice.anchors.len() as i32,
        }
    }

    /// Number of absent anchors in a symbol whose last lattice index is `last`.
    fn within(&self, orientation: Orientation, last: i32) -> i32 {
        let corner = |index: i32| orientation.invert(Point::new(index as f32, index as f32));
        let (a, b) = (corner(0), corner(last));
        let range = |a: f32, b: f32, first: i32| {
            let cell = |node: f32| (node as i32 - first).max(0) as usize;
            cell(a.min(b))..cell(a.max(b) + 1.0)
        };
        let [count] = self
            .sums
            .within(range(a.x, b.x, self.first.0), range(a.y, b.y, self.first.1));
        count
    }
}

/// True when the anchor's dark quadrants lie along the lattice's main diagonal.
fn anchor_sign(lattice: &Lattice, (column, row): (i32, i32), crossing: &Crossing) -> bool {
    let at = |dx: f32, dy: f32| lattice.pixel(Point::new(column as f32 + dx, row as f32 + dy));
    let step = 0.1;
    let main = at(step, step).minus(at(-step, -step));
    let anti = at(step, -step).minus(at(-step, step));
    let (sin, cos) = crossing.bright_axis.sin_cos();
    let bright = Point::new(cos, sin);
    (bright.dot(anti) / anti.length()).abs() > (bright.dot(main) / main.length()).abs()
}

/// Lattice anchors that fall inside a symbol of assumed size, origin and color count,
/// sorted by the rate mask at their position.
struct AnchorsInside {
    count: usize,
    /// For each rate mask, how many more anchors agree with rate 0 than disagree.
    balances: [i32; RATE_COUNT],
}

impl AnchorsInside {
    /// Returns `None` if no anchor lies inside.
    fn new(
        placed: impl Iterator<Item = ((i32, i32), bool)>,
        size: Size,
        bits: usize,
    ) -> Option<Self> {
        let mut inside = Self {
            count: 0,
            balances: [0; RATE_COUNT],
        };
        let format = Format::first(size, bits);
        let range = 0..=size.tiles as i32;
        for ((column, row), sign) in placed {
            if range.contains(&column) && range.contains(&row) {
                let (row, column) = (row as usize, column as usize);
                let agrees = format.anchor_sign(row, column) == sign;
                inside.count += 1;
                inside.balances[Format::rate_mask(size, row, column)] +=
                    if agrees { 1 } else { -1 };
            }
        }
        (inside.count > 0).then_some(inside)
    }

    /// Matches minus mismatches for every code rate. A negative balance means that the
    /// signs suit a photo negative.
    fn rate_balances(&self) -> [i32; RATE_COUNT] {
        let mut scores = self.balances;
        transform(&mut scores);
        scores
    }
}

/// In-place Walsh-Hadamard transform: entry `rate` of the sums by rate mask becomes the balance
/// of that rate.
fn transform<T: Copy + Add<Output = T> + Sub<Output = T>>(scores: &mut [T; RATE_COUNT]) {
    let mut half = 1;
    while half < RATE_COUNT {
        for block in (0..RATE_COUNT).step_by(2 * half) {
            for index in block..block + half {
                let (a, b) = (scores[index], scores[index + half]);
                scores[index] = a + b;
                scores[index + half] = a - b;
            }
        }
        half *= 2;
    }
}

/// Pixel position of every module of a located symbol.
///
/// A smooth surface through all anchors, so lens distortion and curved or wavy paper are
/// followed instead of averaged.
#[derive(Debug, Clone)]
pub(crate) struct Placement {
    pub(crate) format: Format,
    surface: Surface,
    pub(crate) is_mirrored: bool,
    /// True if dark and light are swapped.
    pub(crate) is_negative: bool,
    /// See [`Reading::inflation`].
    inflation: f32,
    /// Anchors that were found where they should be, row-major.
    matched: Vec<bool>,
}

impl Placement {
    /// Pins down every anchor of `reading` on `image`.
    ///
    /// `zoom` is the size of `image` relative to the one the lattice was found in.
    /// Returns `None` if no anchor is where it should be.
    pub(crate) fn new(
        lattice: &Lattice,
        reading: &Reading,
        image: &RgbImage,
        zoom: f32,
    ) -> Option<Self> {
        let format = reading.format;
        let (per_side, pitch) = (format.size.tiles + 1, format.size.pitch);
        let sheet = Sheet {
            columns: per_side,
            rows: per_side,
            density: 1.0,
        };
        let mut surface = Surface {
            plane: lattice.plane,
            orientation: reading.orientation,
            zoom,
            sheet,
            shifts: vec![Point::default(); per_side * per_side],
        };
        let mut measured = surface.departures(lattice, reading);
        surface.shifts = surface.sheet.relax(&measured, CROSSING_STIFFNESS);
        let mut found = 0;
        for _ in 0..MAX_PASSES {
            let frames = grid(per_side)
                .map(|anchor| surface.frame(anchor, pitch))
                .collect::<Vec<_>>();
            let strays = anchor_strays(image, reading, &frames);
            for (index, measured) in measured.iter_mut().enumerate() {
                *measured = strays[index]
                    .filter(|_| is_steady(&strays, &frames, index))
                    .map(|stray| surface.shifts[index].plus(stray));
            }
            if measured.iter().all(Option::is_none) {
                return None;
            }
            surface.follow(&measured, &frames);
            // Every pass may reach anchors that were too far from their predictions.
            let before = std::mem::replace(&mut found, measured.iter().flatten().count());
            if found <= before || found == measured.len() {
                break;
            }
        }
        let matched = measured.iter().map(Option::is_some).collect();
        Some(Self::new_on(surface, reading, matched))
    }

    /// Places a symbol on a lattice whose geometry is known.
    pub(crate) fn on(anchorage: &Anchorage, reading: &Reading, zoom: f32) -> Self {
        let density = anchorage.surface.density();
        let nodes = |per_side: usize, density: f32| {
            grid(per_side).map(move |node| reading.orientation.invert(node.scaled(1.0 / density)))
        };
        let per_side = reading.format.size.tiles * density as usize + 1;
        let shift = |node| anchorage.surface.departure(node).scaled(zoom);
        let surface = Surface {
            plane: anchorage.surface.plane,
            orientation: reading.orientation,
            zoom,
            sheet: Sheet {
                columns: per_side,
                rows: per_side,
                density,
            },
            shifts: nodes(per_side, density).map(shift).collect(),
        };
        let matched = nodes(reading.format.size.tiles + 1, 1.0)
            .map(|node| anchorage.is_open((node.x as i32, node.y as i32)))
            .collect();
        Self::new_on(surface, reading, matched)
    }

    fn new_on(surface: Surface, reading: &Reading, matched: Vec<bool>) -> Self {
        let origin = surface.frame(Point::default(), reading.format.size.pitch);
        Self {
            format: reading.format,
            is_mirrored: origin.right.cross(origin.down) < 0.0,
            is_negative: reading.is_negative,
            inflation: reading.inflation,
            matched,
            surface,
        }
    }

    /// Modules per lattice step.
    fn pitch(&self) -> f32 {
        self.format.size.pitch.modules() as f32
    }

    /// Pixel position of a point given in modules from the symbol's top-left corner.
    pub(crate) fn pixel(&self, module: Point) -> Point {
        let anchor = Point::new(ANCHOR as f32 / 2.0, ANCHOR as f32 / 2.0);
        self.surface
            .pixel(module.minus(anchor).scaled(1.0 / self.pitch()))
    }

    /// Pixel positions of a square grid of points, whose rows and columns lie at `modules`
    /// from the symbol's top left corner.
    pub(crate) fn raster(&self, modules: Steps) -> Raster {
        let nodes = Steps {
            first: (modules.first - ANCHOR as f32 / 2.0) / self.pitch(),
            step: modules.step / self.pitch(),
            count: modules.count,
        };
        self.surface.raster(nodes)
    }

    /// Pixel positions of the symbol's corners, clockwise from its own top left.
    pub(crate) fn corners(&self) -> Quad {
        let side = self.format.size.side() as f32;
        Quad(
            [(0.0, 0.0), (side, 0.0), (side, side), (0.0, side)]
                .map(|(x, y)| self.pixel(Point::new(x, y))),
        )
    }

    /// Samples the middle of every module from `image`, or only of those near anchors that
    /// were found.
    pub(crate) fn mosaic(&self, image: &RgbImage, only_open: bool) -> Mosaic {
        let side = self.format.size.side();
        let centers = Steps {
            first: 0.5,
            step: 1.0,
            count: side,
        };
        Mosaic::new(image, (side, side), &self.raster(centers), |column, row| {
            !only_open || self.is_open(row, column)
        })
    }

    /// Whether every anchor was found.
    pub(crate) fn is_complete(&self) -> bool {
        !self.matched.contains(&false)
    }

    /// Whether the anchor nearest to a module was found. Others may be covered.
    fn is_open(&self, row: usize, column: usize) -> bool {
        let Size { tiles, pitch } = self.format.size;
        self.matched[nearest_node(pitch, row) * (tiles + 1) + nearest_node(pitch, column)]
    }

    /// Evidence from the pilots in `mosaic`, in nats, that a symbol is really there.
    ///
    /// Leaves out the surroundings of anchors that were not found, which may be covered.
    pub(crate) fn evidence(&self, mosaic: &Mosaic) -> f32 {
        const MAX_PILOTS: usize = 1000;
        let Format { size, bits, .. } = self.format;
        let side = size.side();
        let is_open = |pilot: &Pilot| self.is_open(pilot.row, pilot.column);
        let pilots = sample_pilots(size, MAX_PILOTS).filter(is_open);
        let pilots = pilots.map(|pilot| {
            let label = usize::from(pilot.label(MAX_BITS));
            (label, pilot.row * side + pilot.column)
        });
        mosaic.tally(pilots).nats(mosaic)[bits] / self.inflation
    }
}

/// Map from symbol anchors, by column and row, to pixels.
#[derive(Debug, Clone)]
struct Surface {
    plane: Homography,
    orientation: Orientation,
    zoom: f32,
    sheet: Sheet,
    /// Departure of each anchor from the plane.
    shifts: Vec<Point>,
}

impl Surface {
    fn flat(&self, anchor: Point) -> Point {
        self.plane
            .apply(self.orientation.invert(anchor))
            .scaled(self.zoom)
    }

    fn pixel(&self, anchor: Point) -> Point {
        let shift = self.sheet.interpolate(&self.shifts, anchor);
        self.flat(anchor).plus(shift)
    }

    fn raster(&self, nodes: Steps) -> Raster {
        let at = |x: f32, y: f32| self.orientation.invert(Point::new(x, y));
        let origin = at(0.0, 0.0);
        let (right, down) = (at(1.0, 0.0).minus(origin), at(0.0, 1.0).minus(origin));
        let turn = [
            [right.x, down.x, origin.x].map(f64::from),
            [right.y, down.y, origin.y].map(f64::from),
        ];
        let plane = self.plane.after(turn, f64::from(self.zoom));
        Raster::new(&plane, self.sheet, self.shifts.clone(), (nodes, nodes))
    }

    /// How far the detected crossings of `lattice` lie from the plane, for each anchor.
    ///
    /// Leaves out those with the wrong sign, which are look-alikes in the data.
    fn departures(&self, lattice: &Lattice, reading: &Reading) -> Vec<Option<Point>> {
        let per_side = self.sheet.columns;
        let inside = 0..per_side as i32;
        let mut departures = vec![None; self.shifts.len()];
        for (&key, crossing) in &lattice.anchors {
            let (column, row) = self.orientation.apply(key);
            if !inside.contains(&column) || !inside.contains(&row) {
                continue;
            }
            let index = row as usize * per_side + column as usize;
            let sign = anchor_sign(lattice, key, crossing) != self.orientation.flips_signs();
            if sign == reading.expected_sign(index) {
                let flat = self.flat(Point::new(column as f32, row as f32));
                departures[index] = Some(crossing.position.scaled(self.zoom).minus(flat));
            }
        }
        departures
    }

    /// Bends the surface towards the `measured` shifts of the anchors, whose module grids
    /// are `frames`, but no more sharply than necessary.
    fn follow(&mut self, measured: &[Option<Point>], frames: &[Frame]) {
        let measured = self.refit(measured);
        // Not at all, if possible.
        for stiffness in std::iter::once(None).chain(STIFFNESSES.map(Some)) {
            self.shifts = stiffness.map_or_else(
                || vec![Point::default(); measured.len()],
                |stiffness| self.sheet.relax(&measured, stiffness),
            );
            let errors = measured.iter().zip(&self.shifts).zip(frames);
            let errors = errors.filter_map(|((measured, shift), frame)| {
                let allowed = MAX_PIXEL_ERROR.max(MAX_SURFACE_ERROR * frame.module());
                Some(measured.as_ref()?.minus(*shift).length() / allowed)
            });
            if median(errors.collect()) <= 1.0 {
                break;
            }
        }
    }

    /// Moves the plane into the middle of the anchors, and returns their shifts from there.
    fn refit(&mut self, measured: &[Option<Point>]) -> Vec<Option<Point>> {
        let per_side = self.sheet.columns;
        let node = |index: usize| Point::new((index % per_side) as f32, (index / per_side) as f32);
        let places = measured
            .iter()
            .enumerate()
            .map(|(index, shift)| Some(self.flat(node(index)).plus((*shift)?)))
            .collect::<Vec<_>>();
        let pairs = places
            .iter()
            .enumerate()
            .filter_map(|(index, place)| {
                let from = self.orientation.invert(node(index));
                Some((from, (*place)?.scaled(1.0 / self.zoom)))
            })
            .collect::<Vec<_>>();
        if let Some(plane) = Homography::fit_steadily(&pairs) {
            self.plane = plane;
        }
        places
            .into_iter()
            .enumerate()
            .map(|(index, place)| Some(place?.minus(self.flat(node(index)))))
            .collect()
    }

    /// The module grid around `anchor`.
    fn frame(&self, anchor: Point, pitch: Pitch) -> Frame {
        Frame::new(anchor, pitch, |at| self.pixel(at))
    }
}

/// Local module grid at an anchor: its center and one module step along each axis.
#[derive(Debug, Clone, Copy)]
struct Frame {
    center: Point,
    right: Point,
    down: Point,
}

impl Frame {
    /// The module grid around `anchor` where `pixel` puts it.
    fn new(anchor: Point, pitch: Pitch, pixel: impl Fn(Point) -> Point) -> Self {
        // About the reach of the anchor pattern.
        let reach = 2.25 / pitch.modules() as f32;
        let slope = |dx: f32, dy: f32| {
            let offset = Point::new(dx * reach, dy * reach);
            let span = pixel(anchor.plus(offset)).minus(pixel(anchor.minus(offset)));
            span.scaled(0.5 / (reach * pitch.modules() as f32))
        };
        Self {
            center: pixel(anchor),
            right: slope(1.0, 0.0),
            down: slope(0.0, 1.0),
        }
    }

    /// Length of the shorter side of a module.
    fn module(&self) -> f32 {
        self.right.length().min(self.down.length())
    }
}

/// Samples per module when looking for an anchor.
const FINE: usize = 4;
/// Largest shift of an anchor in samples.
const REACH: usize = FINE;
/// Half-width of the compared area in samples. It stops short of the anchor's outer edge,
/// where blur mixes in unknown neighbors.
const HALF: usize = 6;
/// Samples per side around an anchor.
const PATCH: usize = 2 * (HALF + REACH);
/// Shifts tried along each axis.
const SHIFTS: usize = 2 * REACH + 1;

/// Summed-area tables of luma and its square around an anchor, which give any quadrant in
/// four lookups.
struct Patch([[(f32, f32); PATCH + 1]; PATCH + 1]);

impl Patch {
    /// Samples `image` around `start`, or returns `None` if the anchor is not inside.
    fn new(image: &RgbImage, start: &Frame) -> Option<Self> {
        // Interpolation needs one more pixel to the right and below.
        let limits = (image.width() as f32 - 1.01, image.height() as f32 - 1.01);
        let core = HALF as f32 / FINE as f32;
        let (across, down) = (start.right.scaled(core), start.down.scaled(core));
        let is_inside = [across.plus(down), across.minus(down)]
            .iter()
            .all(|&diagonal| {
                [start.center.plus(diagonal), start.center.minus(diagonal)]
                    .iter()
                    .all(|corner| {
                        (0.0..=limits.0).contains(&corner.x) && (0.0..=limits.1).contains(&corner.y)
                    })
            });
        if !is_inside || limits.0 < 0.0 || limits.1 < 0.0 {
            return None;
        }
        let raw = image.as_raw();
        let stride = image.width() as usize * 3;
        let mut sums = [[(0.0_f32, 0.0_f32); PATCH + 1]; PATCH + 1];
        for row in 0..PATCH {
            let mut line = (0.0, 0.0);
            for column in 0..PATCH {
                let offset = |index: usize| (index as f32 + 0.5 - (PATCH / 2) as f32) / FINE as f32;
                let pixel = start
                    .center
                    .plus(start.right.scaled(offset(column)))
                    .plus(start.down.scaled(offset(row)))
                    .minus(Point::new(0.5, 0.5));
                let pixel = Point::new(pixel.x.clamp(0.0, limits.0), pixel.y.clamp(0.0, limits.1));
                let (left, top) = (pixel.x as usize, pixel.y as usize);
                let (across, down) = (pixel.x - left as f32, pixel.y - top as f32);
                let luma = |index: usize| {
                    f32::from(raw[index])
                        + 2.0 * f32::from(raw[index + 1])
                        + f32::from(raw[index + 2])
                };
                let base = top * stride + left * 3;
                let upper = luma(base) * (1.0 - across) + luma(base + 3) * across;
                let lower = luma(base + stride) * (1.0 - across) + luma(base + stride + 3) * across;
                let value = upper * (1.0 - down) + lower * down;
                line = (line.0 + value, line.1 + value * value);
                let above = sums[row][column + 1];
                sums[row + 1][column + 1] = (above.0 + line.0, above.1 + line.1);
            }
        }
        Some(Self(sums))
    }

    /// Sums of luma and its square over a rectangle.
    fn area(&self, top: usize, left: usize, height: usize, width: usize) -> (f32, f32) {
        let at = |row: usize, column: usize| self.0[row][column];
        let (a, b) = (at(top, left), at(top + height, left + width));
        let (c, d) = (at(top, left + width), at(top + height, left));
        (a.0 + b.0 - c.0 - d.0, a.1 + b.1 - c.1 - d.1)
    }

    /// Normalized correlation with a positive anchor whose compared area starts at the given
    /// sample.
    fn correlation(&self, down: usize, across: usize) -> f32 {
        const COUNT: f32 = (4 * HALF * HALF) as f32;
        let main = self.area(down, across, HALF, HALF).0
            + self.area(down + HALF, across + HALF, HALF, HALF).0;
        let (sum, squares) = self.area(down, across, 2 * HALF, 2 * HALF);
        let deviation = (squares / COUNT - (sum / COUNT).powi(2)).max(1.0).sqrt();
        // `main` holds half the samples; its excess over the mean is the contrast.
        (2.0 * main - sum) / COUNT / deviation
    }
}

/// Finds the anchor pattern with the given sign within a module of `start`.
///
/// Compares the bright and dark quadrants for every quarter-module shift, then
/// interpolates the best one. Returns `None` if nothing there resembles the anchor.
fn match_anchor(image: &RgbImage, start: &Frame, sign: bool) -> Option<Point> {
    let patch = Patch::new(image, start)?;
    let mut scores = [[0.0_f32; SHIFTS]; SHIFTS];
    let mut best = (0, 0);
    for down in 0..SHIFTS {
        for across in 0..SHIFTS {
            let score = flip(patch.correlation(down, across), sign);
            scores[down][across] = score;
            if score > scores[best.0][best.1] {
                best = (down, across);
            }
        }
    }
    if scores[best.0][best.1] < MIN_ANCHOR_MATCH {
        return None;
    }
    let (down, across) = best;
    let peak = scores[down][across];
    // At the edge of the searched area, the peak stays where it is.
    let at = |down: usize, across: usize| Some(*scores.get(down)?.get(across)?);
    let fine = |before: Option<f32>, after: Option<f32>| {
        before
            .zip(after)
            .map_or(0.0, |(before, after)| vertex(before, peak, after))
    };
    let fine_down = fine(at(down.wrapping_sub(1), across), at(down + 1, across));
    let fine_across = fine(at(down, across.wrapping_sub(1)), at(down, across + 1));
    let modules = |index: usize, fine: f32| (index as f32 - REACH as f32 + fine) / FINE as f32;
    Some(
        start
            .center
            .plus(start.right.scaled(modules(across, fine_across)))
            .plus(start.down.scaled(modules(down, fine_down))),
    )
}

/// True if an anchor strayed from its prediction about as far as its neighbors did.
///
/// A bent or distorted surface moves neighboring anchors together, so an anchor far from
/// its neighbors' median was misplaced.
fn is_steady(strays: &[Option<Point>], frames: &[Frame], index: usize) -> bool {
    let Some(own) = strays[index] else {
        return false;
    };
    let per_side = strays.len().isqrt();
    let (row, column) = (index / per_side, index % per_side);
    let near = |position: usize| position.saturating_sub(1)..=(position + 1).min(per_side - 1);
    let others = near(row)
        .flat_map(|r| near(column).map(move |c| r * per_side + c))
        .filter(|&other| other != index)
        .filter_map(|other| strays[other])
        .collect::<Vec<_>>();
    if others.is_empty() {
        return false;
    }
    let middle = |axis: fn(&Point) -> f32| median(others.iter().map(axis).collect());
    let expected = Point::new(middle(|stray| stray.x), middle(|stray| stray.y));
    own.minus(expected).length() <= MAX_ANCHOR_STRAY * frames[index].module()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::QoolrConfig;
    use crate::detect::{SCALES, lattices_in};
    use crate::encode::encode_bytes;
    use crate::pyramid::luma;

    /// All orientations, each with an origin of its own.
    fn orientations() -> impl Iterator<Item = Orientation> {
        Orientation::all()
            .zip(0..)
            .map(|(orientation, index)| Orientation {
                origin: (index - 3, 2 - index),
                ..orientation
            })
    }

    /// A drawn symbol, its size in modules, and the lattice found in the drawing. Modules that
    /// happen to look like anchors often extend the lattice or hide anchors, so messages are
    /// tried until none do.
    fn drawn() -> (RgbImage, usize, Lattice) {
        let config = QoolrConfig::new().with_side_modules(76);
        let draw = |byte| {
            let symbol = encode_bytes(&[byte; 90], &config).expect("the message fits");
            let drawing = symbol.drawing().with_module_pixels(4);
            let image = drawing.with_margin_modules(2).to_image().expect("drawable");
            let gray = luma(&image);
            let lattice = SCALES
                .iter()
                .flat_map(|&scale| lattices_in(&gray, scale))
                .max_by_key(|lattice| lattice.anchors.len())?;
            let (left, top, right, bottom) = lattice.bounds();
            ((right - left, bottom - top) == (4, 4) && lattice.anchors.len() == 25)
                .then(|| (image, symbol.side_modules(), lattice))
        };
        (0..=u8::MAX)
            .find_map(draw)
            .expect("a lattice of anchors only")
    }

    #[test]
    fn orientations_can_be_inverted() {
        for orientation in orientations() {
            for key in [(0, 0), (3, -2), (-5, 7)] {
                let (column, row) = orientation.apply(key);
                let back = orientation.invert(Point::new(column as f32, row as f32));
                assert_eq!((back.x as i32, back.y as i32), key, "{orientation:?}");
            }
        }
    }

    #[test]
    fn walks_reach_the_same_modules_as_the_orientation() {
        let image = RgbImage::new(1, 1);
        let sheet = Sheet {
            columns: 4,
            rows: 4,
            density: 1.0,
        };
        let steps = Steps {
            first: 0.0,
            step: 1.0,
            count: 400,
        };
        let beyond = Raster::new(
            &[[0.0, 0.0, -1.0], [0.0, 0.0, -1.0], [0.0, 0.0, 1.0]],
            sheet,
            vec![Point::default(); 16],
            (steps, steps),
        );
        let center = ANCHOR as f32 / 2.0 - 0.5;
        let cases = Pitch::ALL
            .into_iter()
            .flat_map(|pitch| orientations().map(move |orientation| (pitch, orientation)));
        for (pitch, orientation) in cases {
            let surroundings = Surroundings {
                pitch,
                mosaic: Mosaic::new(&image, (400, 400), &beyond, |_, _| true),
                first: (-9, -8),
                largest: *pitch.tiles().end(),
            };
            let walk = surroundings.walk(orientation);
            let (pilots, tile) = (pilots(pitch), pitch.modules() as f32);
            let module = |block: usize| pilots[block].module(pitch.pilot_block(), (0, block));
            for (row, column) in (0..3).filter_map(module) {
                let node = |module: usize| (module as f32 - center) / tile;
                let place = orientation.invert(Point::new(node(column), node(row)));
                let module = |node: f32, first: i32| {
                    ((node - first as f32) * tile + center).round() as usize
                };
                let expected = module(place.y, surroundings.first.1) * 400
                    + module(place.x, surroundings.first.0);
                assert_eq!(step(walk, (row, column)), expected, "{orientation:?}");
            }
        }
    }

    #[test]
    fn packed_pilots_match_the_layout() {
        let regular = [(0, 5), (7, 11), (40, 63), (96, 95)].map(|place| (Pitch::REGULAR, place));
        let compact = [(0, 5), (7, 1), (4, 6)].map(|place| (Pitch::ALL[0], place));
        for (pitch, (row, column)) in regular.into_iter().chain(compact) {
            let (packed, pilot) = (
                pilots(pitch)[row * pitch.blocks_per_side() + column],
                pitch.pilot_in_block(row, column),
            );
            assert_eq!(packed.label(), usize::from(pilot.label(MAX_BITS)));
            let block = pitch.pilot_block();
            let spots = spot_steps(block, (0, 1, 1000));
            match packed.module(block, (row, column)) {
                Some(module) => {
                    assert_eq!(module, (pilot.row, pilot.column));
                    let first = (1000 * row + column) * block;
                    let step = first as isize + spots[packed.spot()];
                    assert_eq!(step as usize, 1000 * pilot.row + pilot.column);
                }
                None => {
                    let is_last = row + 1 == pitch.blocks_per_side();
                    assert!(pitch.is_anchor(pilot.row, pilot.column) || is_last);
                }
            }
        }
    }

    #[test]
    fn small_photos_show_no_large_symbols() {
        let (image, _, lattice) = drawn();
        let size = (image.width() as f32, image.height() as f32);
        assert!((16..=32).contains(&largest_symbol(&lattice, size)));
        assert!(largest_symbol(&lattice, (0.4 * size.0, 0.4 * size.1)) < 16);
        assert!(largest_symbol(&lattice, (1e4, 1e4)) > MAX_TILES);
    }

    #[test]
    fn origins_that_clip_alike_are_grouped() {
        let groups = clips(Pitch::REGULAR, -3..=30, (0, 2));
        let covered = groups.iter().flat_map(|(origins, _)| origins.clone());
        assert!(covered.eq(-3..=30));
        // Partly before the symbol, inside of it, and partly beyond its end.
        assert_eq!(groups[2], (-1..=-1, 3..7));
        assert_eq!(groups[3].1, 0..7);
        assert!(groups[3].0.contains(&20));
    }

    #[test]
    fn single_gaps_are_open_and_large_ones_covered() {
        let (_, _, mut lattice) = drawn();
        let (left, top, right, bottom) = lattice.bounds();
        assert_eq!((right - left, bottom - top), (4, 4));
        lattice.anchors.remove(&(left + 3, top + 3));
        for (column, row) in [(0, 0), (1, 0), (0, 1), (1, 1), (2, 0), (0, 2)] {
            lattice.anchors.remove(&(left + column, top + row));
        }
        let open = OpenNodes::new(&lattice, (left, top), (right, bottom));
        let shows = |column, row| open.shows(Pitch::REGULAR, column, row);
        assert!(shows(56, 56));
        assert!(!shows(0, 0));
        assert!(shows(72, 0));
    }

    #[test]
    fn absent_anchors_are_counted_inside_the_photo() {
        let (image, _, mut lattice) = drawn();
        let size = (image.width() as usize, image.height() as usize);
        let (left, top, right, bottom) = lattice.bounds();
        let orientation = Orientation {
            origin: (-left, -top),
            ..Orientation::all().next().expect("eight orientations")
        };
        assert_eq!((right - left, bottom - top), (4, 4));
        assert_eq!(AbsentAnchors::new(&lattice, size).within(orientation, 4), 0);
        lattice.anchors.remove(&(left + 1, top + 1));
        lattice.anchors.remove(&(right, bottom));
        let absent = AbsentAnchors::new(&lattice, size);
        assert_eq!(absent.within(orientation, 4), 2);
        assert_eq!(absent.within(orientation, 3), 1);
        // Nothing outside the photo is missing.
        assert_eq!(absent.within(orientation, 30), 2);
    }

    #[test]
    fn anchor_signs_reveal_rate_and_polarity() {
        let size = Size::regular(6);
        let formats = Format::distinct(size, 3).enumerate();
        for (rate, format) in formats.filter(|(rate, _)| [0, 5, RATE_COUNT - 1].contains(rate)) {
            for is_negative in [false, true] {
                let placed = (0..49).map(|index| {
                    let sign = format.anchor_sign(index / 7, index % 7) != is_negative;
                    (((index % 7) as i32, (index / 7) as i32), sign)
                });
                let inside = AnchorsInside::new(placed, size, 3).expect("anchors inside");
                let balances = inside.rate_balances();
                assert_eq!(balances[rate], if is_negative { -49 } else { 49 });
                let others = (0..RATE_COUNT).filter(|&other| other != rate);
                assert!(others.into_iter().all(|other| balances[other].abs() < 49));
            }
        }
        assert!(AnchorsInside::new([((7, 0), true)].into_iter(), size, 3).is_none());
    }

    #[test]
    fn anchors_are_found_next_to_their_prediction() {
        let (x, y) = (30.0, 26.0);
        let image = RgbImage::from_fn(60, 60, |column, row| {
            let is_bright = (column as f32 + 0.5 < x) == (row as f32 + 0.5 < y);
            image::Rgb([if is_bright { 230 } else { 20 }; 3])
        });
        let start = Frame {
            center: Point::new(x + 2.6, y - 1.9),
            right: Point::new(5.0, 0.0),
            down: Point::new(0.0, 5.0),
        };
        let found = match_anchor(&image, &start, false).expect("an anchor");
        assert!(found.minus(Point::new(x, y)).length() < 0.4, "{found:?}");
        assert!(match_anchor(&image, &start, true).is_none());
        let outside = Frame {
            center: Point::new(2.0, 2.0),
            ..start
        };
        assert!(match_anchor(&image, &outside, false).is_none());
    }

    #[test]
    fn anchors_that_leave_their_neighbors_are_unsteady() {
        let frame = Frame {
            center: Point::default(),
            right: Point::new(4.0, 0.0),
            down: Point::new(0.0, 4.0),
        };
        let mut strays = [Some(Point::new(3.0, 1.0)); 9];
        strays[8] = Some(Point::new(0.0, 1.0));
        strays[0] = None;
        let is_steady = |index| is_steady(&strays, &[frame; 9], index);
        assert!(is_steady(4) && is_steady(1));
        assert!(!is_steady(8) && !is_steady(0));
    }

    #[test]
    fn placements_follow_the_drawing() {
        let (image, side, lattice) = drawn();
        let size = (image.width() as usize, image.height() as usize);
        let readings = readings(&lattice, size, (&image, 1.0));
        let best = readings.first().expect("a reading");
        assert_eq!((best.format.size.tiles, best.format.bits), (4, 3));
        let placement = Placement::new(&lattice, best, &image, 1.0).expect("anchors");
        assert!(!placement.is_mirrored && !placement.is_negative);
        assert!(placement.evidence(&placement.mosaic(&image, true)) > 20.0);
        let far = 8.0 + 4.0 * side as f32;
        let expected = [(8.0, 8.0), (far, 8.0), (far, far), (8.0, far)];
        for (corner, (x, y)) in placement.corners().0.into_iter().zip(expected) {
            assert!(corner.minus(Point::new(x, y)).length() < 1.0, "{corner:?}");
        }
    }

    #[test]
    fn intact_anchors_outweigh_random_modules() {
        let [positive, negative] = anchor_nats(0.95);
        assert!(positive > 5.0 && negative < 0.0);
        assert_eq!(anchor_nats(-0.95), [negative, positive]);
        assert!(
            anchor_nats(0.0)
                .iter()
                .all(|&nats| (-1.0..0.0).contains(&nats))
        );
    }

    #[test]
    fn anchorages_reveal_format_and_place() {
        let (image, side, lattice) = drawn();
        let nodes = lattice.anchors.keys().collect::<Vec<_>>();
        let mut anchorage =
            Anchorage::around((&lattice, Pitch::REGULAR), nodes.into_iter(), &image)
                .expect("the lattice is in sight");

        let reading = readings_on(&anchorage, &image, 1.0)[0];
        // Modules this large show no clear grid, so only the anchors are followed.
        anchorage.polish(&reading, (&image, &Windows::new(&image)), false);
        let placement = Placement::on(&anchorage, &reading, 1.0);

        assert_eq!(reading.format.size.tiles, 4);
        assert!(reading.score() > 50.0, "{}", reading.score());
        let last = 4.0 * (side as f32 + 2.0);
        let expected = [(8.0, 8.0), (last, 8.0), (last, last), (8.0, last)];
        for (corner, (x, y)) in placement.corners().0.into_iter().zip(expected) {
            assert!(corner.minus(Point::new(x, y)).length() < 1.0, "{corner:?}");
        }
    }
}
