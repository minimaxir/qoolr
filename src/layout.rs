//! Geometry of a code: which square is an anchor, a pilot, or data.
//!
//! A code is a square lattice of tiles. Every lattice corner holds an *anchor*, a
//! 4x4-square dark-and-light crossing that is easy to find at any angle and never looks
//! like data for long. There are no privileged corners: any handful of anchors locates
//! the code. The direction of each crossing carries one bit, and the bits together
//! spell the format and give the orientation.
//!
//! Sparse pilots between the anchors let the receiver learn the colors, blur and
//! lighting of each photo.

use std::ops::RangeInclusive;

use crate::hash::mix;
use crate::ldpc::{BLOCK_COLUMNS, MIN_PLAIN_COLUMNS, least_info_columns};

/// Squares between neighboring anchors of all but the three smallest codes.
pub(crate) const TILE: usize = 18;
/// Side of an anchor in squares; each of its four quadrants is half as wide.
pub(crate) const ANCHOR: usize = 4;
/// Squares between neighboring codes on a sheet, if each keeps its margin of one square. The
/// next code's anchors then lie six squares from those of this one, a third of a lattice step,
/// and are not mistaken for more of them.
pub(crate) const SHEET_GAP: usize = 2;
/// Most bits carried by one square.
pub(crate) const MAX_BITS: usize = 4;
/// Most colors in one code.
pub(crate) const MAX_COLORS: usize = 1 << MAX_BITS;
/// Most tiles per side.
pub(crate) const MAX_TILES: usize = 32;
/// Tiles per side of the four smallest codes, which differ in the pitch of their anchors.
const COMPACT_TILES: usize = 2;
/// Number of supported sizes.
const SIZE_COUNT: usize = Pitch::ALL.len() + MAX_TILES - COMPACT_TILES;
/// Supported sizes in squares per side, without margin: 22, 28, 34, 40, and from 58 to 580 in
/// steps of 18.
pub const SIDES: [usize; SIZE_COUNT] = {
    let mut sides = [0; SIZE_COUNT];
    let mut index = 0;
    while index < SIZE_COUNT {
        sides[index] = Size::nth(index).side();
        index += 1;
    }
    sides
};
/// Data in 48ths of all code bits. With more than 43, block columns of the error-correcting
/// code that share the few remaining checks form short loops, and good photos end in wrong
/// codewords.
pub(crate) const INFO_COLUMNS: RangeInclusive<usize> = 1..=43;
/// Number of code rates that the anchors tell apart; others start over.
pub(crate) const RATE_COUNT: usize = 16;
/// Data columns of the first of these rates.
const FIRST_RATE: usize = 8;
/// Most squares per side of a block with one pilot.
pub(crate) const MAX_PILOT_BLOCK: usize = 6;
/// Anchors of compact codes by pitch and bits per square, one bit each. No two of these patterns
/// look alike, however they are turned, mirrored or inverted, and those of one pitch differ in at
/// least two anchors.
const COMPACT_SIGNS: [[u16; MAX_BITS]; Pitch::ALL.len()] = [
    [3, 12, 29, 30],
    [41, 59, 86, 101],
    [13, 14, 19, 28],
    [43, 57, 70, 106],
];

/// Label of the darkest color.
pub(crate) const DARK: u8 = 0;

/// Label of the lightest color of a palette with `2^bits` colors.
pub(crate) const fn light_label(bits: usize) -> u8 {
    [0, 0b1, 0b1, 0b111, 0b111][bits]
}

/// Squares between neighboring anchors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Pitch(usize);

impl Pitch {
    /// The pitch of codes of any number of tiles.
    pub(crate) const REGULAR: Self = Self(TILE);
    /// Every pitch, smallest first.
    pub(crate) const ALL: [Self; 4] = [Self(9), Self(12), Self(15), Self::REGULAR];

    pub(crate) const fn squares(self) -> usize {
        self.0
    }

    /// Position in [`Pitch::ALL`].
    pub(crate) const fn index(self) -> usize {
        (self.0 - Self::ALL[0].0) / (Self::ALL[1].0 - Self::ALL[0].0)
    }

    /// Side of the blocks with one pilot each, in squares. The smallest codes need more pilots
    /// for their size.
    pub(crate) const fn pilot_block(self) -> usize {
        if self.0 == TILE { MAX_PILOT_BLOCK } else { 3 }
    }

    /// Numbers of tiles per side that codes with this pitch may have.
    pub(crate) const fn tiles(self) -> RangeInclusive<usize> {
        COMPACT_TILES..=if self.0 == TILE {
            MAX_TILES
        } else {
            COMPACT_TILES
        }
    }

    /// Blocks with one pilot each per side of the largest code with this pitch.
    pub(crate) const fn blocks_per_side(self) -> usize {
        self.largest().side().div_ceil(self.pilot_block())
    }

    /// The largest code with this pitch.
    pub(crate) const fn largest(self) -> Size {
        Size {
            tiles: *self.tiles().end(),
            pitch: self,
        }
    }

    /// True if the square at `(row, column)` belongs to an anchor.
    pub(crate) const fn is_anchor(self, row: usize, column: usize) -> bool {
        row % self.0 < ANCHOR && column % self.0 < ANCHOR
    }

    /// True if a corner of the anchor square at `(row, column)` lies inside or on a side of the
    /// anchor's quadrant, or in the middle of the anchor, where two quadrants meet.
    ///
    /// # Arguments
    ///
    /// * `is_bottom`, `is_right` - Which corner of the square is meant.
    pub(crate) const fn is_joined(
        self,
        (row, column): (usize, usize),
        (is_bottom, is_right): (bool, bool),
    ) -> bool {
        const MIDDLE: usize = ANCHOR / 2;
        let (down, across) = (
            row % self.0 + is_bottom as usize,
            column % self.0 + is_right as usize,
        );
        let is_quadrant_corner = down.is_multiple_of(MIDDLE) && across.is_multiple_of(MIDDLE);
        self.is_anchor(row, column) && (!is_quadrant_corner || (down == MIDDLE && across == MIDDLE))
    }

    /// Role of the square at `(row, column)`, or `None` if it carries data.
    fn known_square(self, row: usize, column: usize) -> Option<Known> {
        if self.is_anchor(row, column) {
            let on_diagonal = (row % self.0 < ANCHOR / 2) == (column % self.0 < ANCHOR / 2);
            return Some(Known::Anchor { on_diagonal });
        }
        let block = self.pilot_block();
        let pilot = self.pilot_in_block(row / block, column / block);
        ((row, column) == (pilot.row, pilot.column)).then_some(Known::Pilot { cycle: pilot.cycle })
    }

    /// The pilot of one block of squares.
    ///
    /// Positions depend only on the distance from the code's top-left corner, so they can
    /// be checked before the format is certain. The labels show the receiver every color about
    /// equally often, even in the smallest code, where anchors cover half of the blocks.
    pub(crate) fn pilot_in_block(self, block_row: usize, block_column: usize) -> Pilot {
        let block = self.pilot_block();
        let key = mix(&[0x40, block_row as u64, block_column as u64]);
        let spot = (key % (block * block) as u64) as usize;
        let cycle = 9 * block_row + 2 * block_column + 8 * (block_row / 4) + 9 * (block_column / 4);
        Pilot {
            row: block_row * block + spot / block,
            column: block_column * block + spot % block,
            cycle: (cycle % MAX_COLORS) as u8,
        }
    }
}

/// Size of a code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Size {
    /// Tiles per side.
    pub(crate) tiles: usize,
    pub(crate) pitch: Pitch,
}

impl Size {
    /// The supported size with this index, counted from the smallest.
    const fn nth(index: usize) -> Self {
        if index < Pitch::ALL.len() {
            Self {
                tiles: COMPACT_TILES,
                pitch: Pitch::ALL[index],
            }
        } else {
            Self::regular(index + COMPACT_TILES + 1 - Pitch::ALL.len())
        }
    }

    /// Inverse of [`Size::nth`].
    const fn index(self) -> usize {
        self.pitch.index() + self.tiles - COMPACT_TILES
    }

    /// A size with the regular pitch.
    pub(crate) const fn regular(tiles: usize) -> Self {
        Self {
            tiles,
            pitch: Pitch::REGULAR,
        }
    }

    /// All supported sizes, smallest first.
    pub(crate) fn all() -> impl DoubleEndedIterator<Item = Self> {
        (0..SIZE_COUNT).map(Self::nth)
    }

    /// The size with this many squares per side, if it is supported.
    pub(crate) fn from_side(side: usize) -> Option<Self> {
        SIDES.binary_search(&side).ok().map(Self::nth)
    }

    /// Tells by its row-major index if a square belongs to an anchor, in a code with this many
    /// squares per side.
    pub(crate) fn anchor_test(side: usize) -> impl Fn(usize) -> bool + Copy {
        let pitch = Self::from_side(side).map(|size| size.pitch);
        move |square| pitch.is_some_and(|pitch| pitch.is_anchor(square / side, square % side))
    }

    /// Squares per side, without margin.
    pub(crate) const fn side(self) -> usize {
        self.pitch.0 * self.tiles + ANCHOR
    }

    /// True if there are too few anchors to tell the code rate.
    pub(crate) const fn is_compact(self) -> bool {
        self.tiles == COMPACT_TILES
    }
}

/// Everything a decoder must know before it can read data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Format {
    pub(crate) size: Size,
    /// Bits per square, from 1 to [`MAX_BITS`].
    pub(crate) bits: usize,
    /// Code rate in 48ths, in [`INFO_COLUMNS`].
    pub(crate) info_columns: usize,
}

impl Format {
    /// Circulant size of the LDPC code that fills the color code.
    pub(crate) fn lift(self) -> usize {
        lift(self.size, self.bits)
    }

    /// Code-rate index below [`RATE_COUNT`] that the anchors spell.
    fn rate(self) -> usize {
        if self.size.is_compact() {
            0
        } else {
            (self.info_columns + RATE_COUNT - FIRST_RATE) % RATE_COUNT
        }
    }

    /// The first of the [`distinct`](Self::distinct) formats.
    pub(crate) fn first(size: Size, bits: usize) -> Self {
        let info_columns = if size.is_compact() {
            MIN_PLAIN_COLUMNS
        } else {
            FIRST_RATE
        };
        Self {
            size,
            bits,
            info_columns,
        }
    }

    /// One format for each code rate that the anchors tell apart, in the order of the rates.
    pub(crate) fn distinct(size: Size, bits: usize) -> impl Iterator<Item = Self> {
        let first = Self::first(size, bits);
        let count = if size.is_compact() { 1 } else { RATE_COUNT };
        (0..count).map(move |rate| Self {
            info_columns: first.info_columns + rate,
            ..first
        })
    }

    /// All formats with the same anchors as this one. Only the parity checks tell them
    /// apart.
    pub(crate) fn alternatives(self) -> impl Iterator<Item = Self> {
        (least_info_columns(self.lift())..=*INFO_COLUMNS.end())
            .map(move |info_columns| Self {
                info_columns,
                ..self
            })
            .filter(move |other| other.rate() == self.rate())
    }

    /// True when the anchor at lattice position `(row, column)` has its dark quadrants
    /// at the top left and bottom right.
    ///
    /// The rate index enters as a Hadamard code word, so any two rates differ in
    /// about half of the anchors.
    pub(crate) fn anchor_sign(self, row: usize, column: usize) -> bool {
        let Size { tiles, pitch } = self.size;
        let position = row * (tiles + 1) + column;
        if self.size.is_compact() {
            return COMPACT_SIGNS[pitch.index()][self.bits - 1] >> position & 1 == 1;
        }
        let base = mix(&[0x30, tiles as u64, self.bits as u64, position as u64]) & 1 == 1;
        let mask = Self::rate_mask(self.size, row, column);
        base ^ ((self.rate() & mask).count_ones() % 2 == 1)
    }

    /// Rate-index bits whose parity flips the anchor at `(row, column)`.
    pub(crate) fn rate_mask(size: Size, row: usize, column: usize) -> usize {
        if size.is_compact() {
            return 0;
        }
        ((row * (size.tiles + 1) + column) * 5 + 3) % RATE_COUNT
    }
}

/// A square whose label is known in advance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Pilot {
    pub(crate) row: usize,
    pub(crate) column: usize,
    /// Label before reduction modulo the number of colors.
    cycle: u8,
}

impl Pilot {
    /// Label of this pilot in a code with `2^bits` colors.
    pub(crate) fn label(self, bits: usize) -> u8 {
        self.cycle % (1 << bits)
    }
}

/// Up to about `limit` pilots spread evenly over a code.
pub(crate) fn sample_pilots(size: Size, limit: usize) -> impl Iterator<Item = Pilot> {
    let (side, pitch) = (size.side(), size.pitch);
    let blocks = side.div_ceil(pitch.pilot_block());
    // A step coprime with the row length visits every row and column evenly.
    let step = (blocks * blocks / limit).max(1);
    let step = if step > 1 && blocks.is_multiple_of(step) {
        step + 1
    } else {
        step
    };
    (0..blocks * blocks)
        .step_by(step)
        .map(move |block| pitch.pilot_in_block(block / blocks, block % blocks))
        .filter(move |&Pilot { row, column, .. }| {
            row < side && column < side && !pitch.is_anchor(row, column)
        })
}

/// Pilots of a code of every size.
const PILOT_COUNTS: [u16; SIZE_COUNT] = [
    32, 71, 110, 37, 82, 143, 224, 322, 442, 561, 715, 883, 1057, 1257, 1478, 1708, 1965, 2234,
    2520, 2822, 3138, 3485, 3827, 4209, 4592, 5002, 5429, 5868, 6320, 6792, 7287, 7799, 8311, 8865,
];

/// Circulant size of the LDPC code that fills a color code with `bits` bits per square.
pub(crate) fn lift(size: Size, bits: usize) -> usize {
    let anchors = (ANCHOR * (size.tiles + 1)).pow(2);
    let pilots = usize::from(PILOT_COUNTS[size.index()]);
    (size.side().pow(2) - anchors - pilots) * bits / BLOCK_COLUMNS
}

/// Role of a square that does not carry data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Known {
    Anchor { on_diagonal: bool },
    Pilot { cycle: u8 },
}

/// Square roles for one code size.
#[derive(Debug, Clone)]
pub(crate) struct Layout {
    size: Size,
    known: Vec<Option<Known>>,
    /// Row-major indices of the data squares.
    data: Vec<u32>,
}

impl Layout {
    /// Computes the layout for a code of some `size`.
    pub(crate) fn new(size: Size) -> Self {
        let side = size.side();
        let known = (0..side * side)
            .map(|index| size.pitch.known_square(index / side, index % side))
            .collect::<Vec<_>>();
        let data = (0..side * side)
            .filter(|&index| known[index].is_none())
            .map(|index| index as u32)
            .collect();
        Self { size, known, data }
    }

    /// Squares per side.
    pub(crate) fn side(&self) -> usize {
        self.size.side()
    }

    /// Row-major indices of the data squares, in slot order.
    pub(crate) fn data_squares(&self) -> &[u32] {
        &self.data
    }

    /// Known label of every square under `format`; data squares are `None`.
    pub(crate) fn reference_labels(&self, format: Format) -> Vec<Option<u8>> {
        let (side, pitch) = (self.side(), self.size.pitch.squares());
        self.known
            .iter()
            .enumerate()
            .map(|(index, known)| {
                known.map(|known| match known {
                    Known::Pilot { cycle } => cycle % (1 << format.bits),
                    Known::Anchor { on_diagonal } => {
                        let (row, column) = (index / side, index % side);
                        let sign = format.anchor_sign(row / pitch, column / pitch);
                        if sign == on_diagonal {
                            DARK
                        } else {
                            light_label(format.bits)
                        }
                    }
                })
            })
            .collect()
    }
}

/// Puts `places`, those of all bits in the order of the data squares, into the order of the
/// code bits.
///
/// A pseudo-random shuffle, so a scratch or glare spot touches every part of the
/// codeword lightly instead of erasing one stretch of it.
pub(crate) fn interleave<T>(tiles: usize, places: &mut [T]) {
    for index in (1..places.len()).rev() {
        let pick = mix(&[0x50, tiles as u64, index as u64]) % (index as u64 + 1);
        places.swap(index, pick as usize);
    }
}

/// Pseudo-random bits XORed onto the slots so any message looks colorful. They are the same
/// for all code rates.
pub(crate) fn scramble_bits(format: Format, count: usize) -> impl Iterator<Item = u8> {
    (0..count.div_ceil(64) as u64)
        .flat_map(move |word| {
            let bits = mix(&[0x60, format.size.tiles as u64, word]);
            (0..64).map(move |shift| (bits >> shift) as u8 & 1)
        })
        .take(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overhead_stays_below_a_tenth() {
        for tiles in [6, 10, 16] {
            let layout = Layout::new(Size::regular(tiles));
            let share = layout.data_squares().len() as f32 / (layout.side() * layout.side()) as f32;
            assert!(share > 0.9, "{tiles} tiles leave only {share} for data");
        }
    }

    #[test]
    fn anchor_quadrants_are_joined_in_the_middle_only() {
        let pitch = Pitch::REGULAR;
        let joined = |row, column| {
            [(false, false), (false, true), (true, false), (true, true)]
                .map(|corner| pitch.is_joined((row, column), corner))
        };
        for origin in [0, pitch.squares()] {
            assert_eq!(joined(origin, origin), [false, true, true, true]);
            assert_eq!(joined(origin + 1, origin + 1), [true; 4]);
            assert_eq!(joined(origin, origin + 2), [false, true, true, true]);
            assert_eq!(joined(origin, origin + ANCHOR), [false; 4]);
        }
    }

    #[test]
    fn anchors_are_told_by_index() {
        let is_anchor = Size::anchor_test(58);
        assert!(is_anchor(0) && is_anchor(3 * 58 + 3) && is_anchor(58 * 58 - 1));
        assert!(!is_anchor(4) && !is_anchor(4 * 58));
        assert!(!Size::anchor_test(57)(0));
    }

    #[test]
    fn pilots_are_counted_right() {
        let counts = Size::all().map(|size| sample_pilots(size, usize::MAX).count() as u16);
        assert_eq!(counts.collect::<Vec<_>>(), PILOT_COUNTS);
    }

    #[test]
    fn codes_fill_all_data_squares() {
        for size in Size::all() {
            let bits = Layout::new(size).data_squares().len() * 3;
            assert_eq!(lift(size, 3), bits / BLOCK_COLUMNS, "{size:?}");
        }
    }

    #[test]
    fn rates_differ_in_many_anchors() {
        for (tiles, bits) in [(3, 3), (6, 1), (11, 4)] {
            let signs = |rate| {
                let format = Format {
                    size: Size::regular(tiles),
                    bits,
                    info_columns: FIRST_RATE + rate,
                };
                (0..=tiles)
                    .flat_map(|row| (0..=tiles).map(move |column| (row, column)))
                    .map(|(row, column)| format.anchor_sign(row, column))
                    .collect::<Vec<_>>()
            };
            let anchors = (tiles + 1) * (tiles + 1);
            for left in 0..RATE_COUNT {
                for right in 0..left {
                    let (left, right) = (signs(left), signs(right));
                    let distance = left.iter().zip(&right).filter(|(a, b)| a != b).count();
                    assert!(distance * 5 >= anchors * 2, "{distance} of {anchors}");
                }
            }
        }
    }

    #[test]
    fn sizes_are_found_by_their_side() {
        assert!(SIDES.starts_with(&[22, 28, 34, 40, 58, 76]) && SIDES.ends_with(&[562, 580]));
        for size in Size::all() {
            assert_eq!(Size::from_side(size.side()), Some(size));
            assert_eq!(Size::nth(size.index()), size);
            assert!(size.pitch.tiles().contains(&size.tiles));
        }
        assert_eq!(Size::from_side(41), None);
    }

    #[test]
    fn pilots_show_every_color() {
        for size in Size::all().take(8) {
            for bits in 1..=MAX_BITS {
                let mut counts = vec![0; 1 << bits];
                for pilot in sample_pilots(size, usize::MAX) {
                    counts[usize::from(pilot.label(bits))] += 1;
                }
                let mean = counts.iter().sum::<usize>() / counts.len();
                let least = counts.iter().min();
                assert!(
                    least.is_some_and(|&least| 2 * least >= mean),
                    "{} squares: {counts:?}",
                    size.side()
                );
            }
        }
    }

    #[test]
    fn compact_codes_tell_their_format_and_orientation() {
        let formats = Size::all()
            .filter(|size| size.is_compact())
            .flat_map(|size| (1..=MAX_BITS).flat_map(move |bits| Format::distinct(size, bits)));
        let mut patterns = Vec::new();
        for format in formats {
            for variant in 0..16 {
                let pattern = (0..9).fold(0_u16, |pattern, index| {
                    let place =
                        |index: usize, is_flipped| if is_flipped { 2 - index } else { index };
                    let (is_down, is_across) = (variant & 1 == 1, variant & 2 == 2);
                    let (row, column) = (place(index / 3, is_down), place(index % 3, is_across));
                    let (row, column) = if variant & 4 == 4 {
                        (column, row)
                    } else {
                        (row, column)
                    };
                    let is_negative = variant & 8 == 8;
                    let sign = format.anchor_sign(row, column) ^ is_down ^ is_across ^ is_negative;
                    pattern << 1 | u16::from(sign)
                });
                patterns.push((format.size.pitch.index(), pattern));
            }
        }
        for (index, (pitch, pattern)) in patterns.iter().enumerate() {
            for (other_pitch, other) in &patterns[..index] {
                let least = if pitch == other_pitch { 2 } else { 1 };
                assert!(
                    (pattern ^ other).count_ones() >= least,
                    "{pitch} {other_pitch}"
                );
            }
        }
    }

    #[test]
    fn alternatives_cover_every_rate_once() {
        let format = |info_columns| Format {
            size: Size::regular(6),
            bits: 3,
            info_columns,
        };
        let mut found = (0..RATE_COUNT)
            .flat_map(|rate| format(FIRST_RATE + rate).alternatives())
            .map(|format| format.info_columns)
            .collect::<Vec<_>>();
        found.sort_unstable();
        assert_eq!(found, INFO_COLUMNS.collect::<Vec<_>>());
        for alternative in format(40).alternatives() {
            assert_eq!(alternative.anchor_sign(2, 3), format(40).anchor_sign(2, 3));
        }
        // The anchors of compact codes say nothing about the rate.
        for format in Format::distinct(Size::nth(0), 1) {
            let rates = format.alternatives().map(|format| format.info_columns);
            assert!(rates.eq(least_info_columns(format.lift())..=43));
        }
    }

    #[test]
    fn interleaving_is_a_permutation() {
        let mut places = (0..5000).collect::<Vec<_>>();
        interleave(3, &mut places);
        assert!(!places.is_sorted());
        places.sort_unstable();
        assert!(places.into_iter().eq(0..5000));
    }
}
