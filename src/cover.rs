//! Finds the logo on a code by its nonsense.
//!
//! Read as squares, a logo contradicts the known squares and the error correction, and squares
//! next to each other look alike more often than elsewhere. Neither shows in a single square, but
//! logos are placed in the middle or in a corner, which leaves so few areas to compare that their
//! sums do. Once the logo is known to be one, error correction copes with twice as much of it, and
//! it no longer spoils what is learned about the colors of the photo.

use std::ops::Range;

use crate::equalize::SoftBits;
use crate::layout::MAX_BITS;
use crate::linear::{AreaSums, certainty, ln};

/// Rows and columns of the smallest logo, with the empty squares around it.
const MIN_LENGTH: usize = 3;
/// Largest share of the code that is considered, as a fraction.
const MAX_SHARE: (usize, usize) = (1, 4);
/// How many heights and widths are tried. A row more or less hardly matters in large codes.
const MOST_LENGTHS: usize = 64;
/// Evidence, in nats, from which an area counts as covered. One in a hundred codes without a logo
/// reaches it by chance.
const MIN_EVIDENCE: f32 = 6.0;
/// Share of neighbors in a logo that show the same color.
const ALIKE_SHARE: f32 = 0.5;
/// Share of squares outside of logos that show any color, whatever was written.
const RANDOM_SHARE: f32 = 0.1;

/// Squares that something hides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Cover {
    rows: Range<usize>,
    columns: Range<usize>,
}

impl Cover {
    /// Indexes of the squares in a code with `side` squares per side.
    pub(crate) fn squares(&self, side: usize) -> impl Iterator<Item = usize> {
        let columns = self.columns.clone();
        self.rows
            .clone()
            .flat_map(move |row| columns.clone().map(move |column| row * side + column))
    }
}

/// Finds a logo and erases the evidence of the squares that it hides.
///
/// # Arguments
///
/// * `evidence` - Log-likelihood ratios for every square bit, zero for squares that cannot be
///   seen, changed in place.
/// * `expected` - Independent expectation for every bit, as for [`discount`].
/// * `side` - Squares per side.
///
/// [`discount`]: crate::trust::discount
#[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
pub(crate) fn erase_cover(
    evidence: &mut [SoftBits],
    expected: &[SoftBits],
    side: usize,
) -> Option<Cover> {
    let scores = scores(evidence, expected, side);
    let sums = AreaSums::new((side, side), |column, row| [scores[row * side + column]]);
    let max_area = side * side * MAX_SHARE.0 / MAX_SHARE.1;
    let lengths = |longest: usize| (MIN_LENGTH..=longest).step_by(1 + side / MOST_LENGTHS);
    let areas = lengths(side).flat_map(|height| {
        lengths(side.min(max_area / height)).flat_map(move |width| places(side, height, width))
    });
    let (cover, nats) = areas
        .map(|cover| {
            let [nats] = sums.within(cover.columns.clone(), cover.rows.clone());
            (cover, nats)
        })
        .max_by(|(_, a), (_, b)| a.total_cmp(b))?;
    if nats < MIN_EVIDENCE {
        return None;
    }
    for square in cover.squares(side) {
        evidence[square] = [0.0; MAX_BITS];
    }
    Some(cover)
}

/// The middle, to each side of it if it is between two squares, and the corners.
fn places(side: usize, height: usize, width: usize) -> impl Iterator<Item = Cover> {
    let (below, right) = (side - height, side - width);
    let middles = (below / 2..=below.div_ceil(2))
        .flat_map(move |top| (right / 2..=right.div_ceil(2)).map(move |left| (top, left)));
    let corners = [(0, 0), (0, right), (below, 0), (below, right)];
    middles.chain(corners).map(move |(top, left)| Cover {
        rows: top..top + height,
        columns: left..left + width,
    })
}

/// Evidence that each square is hidden, in nats.
#[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
fn scores(evidence: &[SoftBits], expected: &[SoftBits], side: usize) -> Vec<f32> {
    let seen = evidence
        .iter()
        .map(|bits| bits.map(certainty))
        .collect::<Vec<_>>();
    // How alike each square is to the one below and to the next one, and 1 if both can be seen.
    let mut pairs = vec![[[0.0_f32; 2]; 2]; seen.len()];
    let compare = |pair: &mut [f32; 2], own: &SoftBits, other: &SoftBits| {
        let are_seen = f32::from(u8::from(is_seen(own) & is_seen(other)));
        *pair = [likeness(own, other) * are_seen, are_seen];
    };
    for (pairs, (own, below)) in pairs.iter_mut().zip(seen.iter().zip(&seen[side..])) {
        compare(&mut pairs[0], own, below);
    }
    for (pairs, seen) in pairs.chunks_exact_mut(side).zip(seen.chunks_exact(side)) {
        for (pairs, (own, next)) in pairs.iter_mut().zip(seen.iter().zip(&seen[1..])) {
            compare(&mut pairs[1], own, next);
        }
    }
    let [sum, count] = pairs
        .as_flattened()
        .iter()
        .fold([0.0; 2], |[sum, count], pair| {
            [sum + pair[0], count + pair[1]]
        });
    let scale = ALIKE_SHARE * count / f32::max(sum, f32::MIN_POSITIVE);
    seen.iter()
        .zip(&pairs)
        .zip(expected)
        .map(|((own, pairs), expected)| {
            let [below, next] = pairs
                .map(|[likeness, are_seen]| are_seen * ln(1.0 - ALIKE_SHARE + scale * likeness));
            let chance = RANDOM_SHARE + (1.0 - RANDOM_SHARE) * likeness(own, expected);
            below + next - f32::from(u8::from(is_seen(own))) * ln(chance)
        })
        .collect()
}

/// True unless nothing is known about a square.
#[inline(always)]
fn is_seen(bits: &SoftBits) -> bool {
    bits.iter()
        .fold(false, |is_seen, &bit| is_seen | (bit != 0.0))
}

/// How much likelier than by chance it is that two squares have the same label.
#[inline(always)]
fn likeness(a: &SoftBits, b: &SoftBits) -> f32 {
    (0..MAX_BITS)
        .map(|plane| 1.0 + a[plane] * b[plane])
        .product()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::equalize::certain;
    use crate::hash::mix;

    const SIDE: usize = 40;
    const BITS: usize = 3;

    /// Evidence for random labels, and expectations that are certain for every eighth square.
    fn code(seed: u64) -> (Vec<SoftBits>, Vec<SoftBits>) {
        let labels =
            (0..SIDE * SIDE).map(|square| certain(mix(&[seed, square as u64]) as u8 % 8, BITS));
        let evidence = labels.map(|bits| bits.map(|bit| 2.0 * bit)).collect();
        let expected = |(square, bits): (usize, &SoftBits)| match square % 8 {
            0 => bits.map(|bit| 0.5 * bit),
            _ => [0.0; MAX_BITS],
        };
        let evidence: Vec<SoftBits> = evidence;
        let expected = evidence.iter().enumerate().map(expected).collect();
        (evidence, expected)
    }

    /// Paints stripes of two colors.
    fn cover(evidence: &mut [SoftBits], cover: &Cover) {
        for square in cover.squares(SIDE) {
            let label = if square / SIDE % 5 < 2 { 6 } else { 1 };
            evidence[square] = certain(label, BITS).map(|bit| 2.0 * bit);
        }
    }

    #[test]
    fn logos_are_found_where_they_may_be() {
        for (rows, columns) in [(15..25, 15..25), (17..23, 13..28), (0..9, 31..40)] {
            let logo = Cover { rows, columns };
            let (mut evidence, expected) = code(1);
            cover(&mut evidence, &logo);
            let found = erase_cover(&mut evidence, &expected, SIDE).expect("there is a logo");
            let hidden = logo
                .squares(SIDE)
                .filter(|&square| evidence[square] == [0.0; MAX_BITS])
                .count();
            let (total, erased) = (logo.squares(SIDE).count(), found.squares(SIDE).count());
            assert!(
                hidden * 10 >= total * 8,
                "{found:?} misses much of {logo:?}"
            );
            assert!(
                erased * 10 <= total * 13,
                "{found:?} is larger than {logo:?}"
            );
        }
    }

    #[test]
    fn codes_without_logo_hardly_ever_seem_to_have_one() {
        let is_changed = |seed: &u64| {
            let (mut evidence, expected) = code(*seed);
            erase_cover(&mut evidence, &expected, SIDE).is_some()
        };
        assert!((0..200).filter(is_changed).count() <= 5);
    }

    #[test]
    fn hidden_squares_say_nothing() {
        let (_, expected) = code(0);
        let mut evidence = vec![[0.0; MAX_BITS]; SIDE * SIDE];
        assert_eq!(erase_cover(&mut evidence, &expected, SIDE), None);
    }
}
