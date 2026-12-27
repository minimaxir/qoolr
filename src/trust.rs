//! Decides how far each part of the symbol can be believed.
//!
//! A sticker, finger or reflection does not look noisy: it reads as confident nonsense,
//! which hurts error correction twice as much as a known gap. Two signs give it away.
//! Data is never one color over an area, not even in a picture, and nonsense agrees with the known
//! modules and with the error correction only half of the time.
//!
//! A more thorough look, for symbols that cannot be read otherwise, estimates how many modules
//! show a wrong color, everywhere and in each area.

use std::ops::Range;

use crate::equalize::{Shares, SoftBits};
use crate::layout::MAX_BITS;
use crate::linear::{axpy, dot};
use crate::sample::surrounding;

/// Modules per side of the blocks that share one reliability estimate.
const BLOCK: usize = 6;
/// Modules on each side of the center in the uniformity test.
const REACH: usize = 2;
/// Share of modules with the same label, as a fraction, that hardly ever occurs over such an
/// area, neither by chance nor in a picture.
const UNIFORM_SHARE: (usize, usize) = (3, 4);
/// Bits of typical behavior assumed per block before any evidence.
const PRIOR_WEIGHT: f32 = 4.0;
/// Influence of the eight surrounding blocks on a block's estimate.
const SURROUND_WEIGHT: f32 = 0.5;
/// Shares of wrong modules that a block may have.
const DOUBTS: [f32; 10] = [0.002, 0.03, 0.08, 0.15, 0.25, 0.37, 0.5, 0.65, 0.82, 0.995];
/// Influence of every module on the estimate. The labels' fits are not quite independent.
const FIT_WEIGHT: f32 = 0.3;
/// Passes that settle how common each share is, and blocks assumed for each before them.
const DOUBT_PASSES: usize = 8;
const DOUBT_WEIGHT: f32 = 0.02;

/// Scales down evidence that comes from covered or washed-out areas.
///
/// # Arguments
///
/// * `evidence` - Log-likelihood ratios for every module bit, changed in place.
/// * `side` - Modules per side.
/// * `bits` - Bits per module.
/// * `expected` - Independent expectation for every bit: certain for known modules,
///   the error correction's opinion for data, zero where there is none. Without it, only plain
///   areas are ignored.
pub(crate) fn discount(
    evidence: &mut [SoftBits],
    side: usize,
    bits: usize,
    expected: Option<&[SoftBits]>,
) {
    let scales = expected.map(|expected| block_scales(evidence, side, expected));
    let blocks = side.div_ceil(BLOCK);
    let labels = Labels::new(evidence, side, bits);
    let mut counts = vec![0; side];
    for (row, line) in evidence.chunks_exact_mut(side).enumerate() {
        labels.count_alike(row, &mut counts);
        let rows = near(row, side).len();
        for (column, (values, &count)) in line.iter_mut().zip(&counts).enumerate() {
            let area = rows * near(column, side).len();
            let is_plain = usize::from(count) * UNIFORM_SHARE.1 > area * UNIFORM_SHARE.0;
            let scale = match &scales {
                _ if is_plain => 0.0,
                Some(scales) => scales[row / BLOCK * blocks + column / BLOCK],
                None => continue,
            };
            *values = values.map(|value| value * scale);
        }
    }
}

/// Rows or columns around `position`, itself included, that decide whether an area is plain.
fn near(position: usize, side: usize) -> Range<usize> {
    position.saturating_sub(REACH)..(position + REACH + 1).min(side)
}

/// The likeliest label of every module, with a border of labels that no module has.
struct Labels {
    side: usize,
    padded: Vec<u8>,
}

impl Labels {
    fn new(evidence: &[SoftBits], side: usize, bits: usize) -> Self {
        let stride = side + 2 * REACH;
        let mut padded = vec![u8::MAX; stride * stride];
        let lines = padded.chunks_exact_mut(stride).skip(REACH);
        for (line, evidence) in lines.zip(evidence.chunks_exact(side)) {
            for (label, values) in line[REACH..].iter_mut().zip(evidence) {
                let bit = |plane: usize| u8::from(values[plane] > 0.0) << (MAX_BITS - 1 - plane);
                *label = (bit(0) | bit(1) | bit(2) | bit(3)) >> (MAX_BITS - bits);
            }
        }
        Self { side, padded }
    }

    /// Counts for every module in `row` how many of those around it, itself included, have its
    /// label.
    fn count_alike(&self, row: usize, counts: &mut [u8]) {
        let stride = self.side + 2 * REACH;
        let own = &self.padded[(row + REACH) * stride + REACH..][..self.side];
        counts.fill(0);
        for line in self.padded[row * stride..]
            .chunks_exact(stride)
            .take(2 * REACH + 1)
        {
            for offset in 0..=2 * REACH {
                for ((count, own), other) in counts.iter_mut().zip(own).zip(&line[offset..]) {
                    *count += u8::from(own == other);
                }
            }
        }
    }
}

/// Factor between 0 and 1 for each block, from its agreement with `expected`.
fn block_scales(evidence: &[SoftBits], side: usize, expected: &[SoftBits]) -> Vec<f32> {
    let blocks = side.div_ceil(BLOCK);
    let mut tallies = vec![Tally::default(); blocks * blocks];
    let rows = evidence.chunks_exact(side).zip(expected.chunks_exact(side));
    for (row, (evidence, expected)) in rows.enumerate() {
        let tallies = &mut tallies[row / BLOCK * blocks..][..blocks];
        let parts = evidence.chunks(BLOCK).zip(expected.chunks(BLOCK));
        for (tally, (evidence, expected)) in tallies.iter_mut().zip(parts) {
            for (evidence, expected) in evidence.iter().zip(expected) {
                tally.add(evidence, expected);
            }
        }
    }
    let overall = tallies
        .iter()
        .fold(Tally::default(), |sum, tally| sum.plus(tally, 1.0));
    let typical = overall.agreement(0.5, 1.0).clamp(0.55, 0.995);
    let log_odds = |share: f32| (share / (1.0 - share)).ln();
    (0..tallies.len())
        .map(|block| {
            let combined = blocks_around(block, blocks).fold(tallies[block], |sum, other| {
                sum.plus(&tallies[other], SURROUND_WEIGHT)
            });
            let agreement = combined.agreement(typical, PRIOR_WEIGHT).min(typical);
            (log_odds(agreement) / log_odds(typical)).clamp(0.0, 1.0)
        })
        .collect()
}

/// Block that a module belongs to.
fn block_of(module: usize, side: usize) -> usize {
    module / side / BLOCK * side.div_ceil(BLOCK) + module % side / BLOCK
}

/// The blocks next to `block` in a square of `blocks` per side.
fn blocks_around(block: usize, blocks: usize) -> impl Iterator<Item = usize> {
    surrounding((block / blocks, block % blocks), blocks)
        .map(move |(row, column)| row * blocks + column)
        .filter(move |&other| other != block)
}

/// Size of a symbol.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Extent {
    /// Modules per side.
    pub(crate) side: usize,
    /// Bits per module.
    pub(crate) bits: usize,
}

/// Probability that each module shows another color than the one it was written with.
///
/// The color of a wrong module is random, so it often contradicts what is known. How often
/// is estimated for every block and its surroundings, starting from how common each share of
/// wrong modules is in the whole symbol.
///
/// # Arguments
///
/// * `extent` - Size of the symbol.
/// * `module` - Relative likelihood of each label by the color of a module, and the probability
///   of each without looking at it. `None` if the module cannot be seen.
pub(crate) fn doubts(
    Extent { side, bits }: Extent,
    module: impl Fn(usize) -> Option<(Shares, Shares)>,
) -> Vec<f32> {
    let blocks = side.div_ceil(BLOCK);
    let mut own = vec![[0.0_f32; DOUBTS.len()]; blocks * blocks];
    for index in 0..side * side {
        let Some((fits, written)) = module(index) else {
            continue;
        };
        let chance = fits.iter().sum::<f32>() / (1 << bits) as f32;
        let ratio = dot(&fits, &written) / chance;
        for (log, doubt) in own[block_of(index, side)].iter_mut().zip(DOUBTS) {
            *log += FIT_WEIGHT * (doubt + (1.0 - doubt) * ratio).ln();
        }
    }
    let logs = (0..own.len())
        .map(|block| {
            let mut sum = own[block];
            for other in blocks_around(block, blocks) {
                axpy(&mut sum, SURROUND_WEIGHT, &own[other]);
            }
            sum
        })
        .collect::<Vec<_>>();
    let mut common = [1.0 / DOUBTS.len() as f32; DOUBTS.len()];
    for _ in 0..DOUBT_PASSES {
        let mut total = [DOUBT_WEIGHT; DOUBTS.len()];
        for log in &logs {
            axpy(&mut total, 1.0, &posterior(log, &common));
        }
        let count = total.iter().sum::<f32>();
        common = total.map(|sum| sum / count);
    }
    let means = logs
        .iter()
        .map(|log| dot(&posterior(log, &common), &DOUBTS))
        .collect::<Vec<_>>();
    (0..side * side)
        .map(|module| means[block_of(module, side)])
        .collect()
}

/// Probability of each share of wrong modules, from the logarithm of its likelihood and how
/// `common` it is.
fn posterior(logs: &[f32; DOUBTS.len()], common: &[f32; DOUBTS.len()]) -> [f32; DOUBTS.len()] {
    let peak = logs.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let weights: [f32; DOUBTS.len()] =
        std::array::from_fn(|index| common[index] * (logs[index] - peak).exp());
    let total = weights.iter().sum::<f32>();
    weights.map(|weight| weight / total)
}

/// Weighted count of bits that match or contradict an expectation, for each plane.
#[derive(Debug, Clone, Copy, Default)]
struct Tally {
    agree: SoftBits,
    total: SoftBits,
}

impl Tally {
    #[inline]
    fn add(&mut self, evidence: &SoftBits, expected: &SoftBits) {
        for plane in 0..MAX_BITS {
            let (evidence, expected) = (evidence[plane], expected[plane]);
            // Bits without evidence say nothing about reliability.
            let weight = if evidence == 0.0 { 0.0 } else { expected.abs() };
            let is_match = (evidence > 0.0) == (expected > 0.0);
            self.total[plane] += weight;
            self.agree[plane] += if is_match { weight } else { 0.0 };
        }
    }

    fn plus(self, other: &Self, weight: f32) -> Self {
        Self {
            agree: std::array::from_fn(|n| self.agree[n] + weight * other.agree[n]),
            total: std::array::from_fn(|n| self.total[n] + weight * other.total[n]),
        }
    }

    /// Share of matching bits, starting from `weight` bits that match at rate `prior`.
    fn agreement(&self, prior: f32, weight: f32) -> f32 {
        let [agree, total] = [self.agree, self.total].map(|bits| bits.iter().sum::<f32>());
        (agree + weight * prior) / (total + weight)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::equalize::certain;
    use crate::hash::mix;

    const SIDE: usize = 36;

    fn scrambled(seed: u64, bits: usize) -> Vec<SoftBits> {
        (0..SIDE * SIDE)
            .map(|module| certain(mix(&[seed, module as u64]) as u8 % (1 << bits), bits))
            .collect()
    }

    fn strong(truth: &[SoftBits]) -> Vec<SoftBits> {
        truth.iter().map(|bits| bits.map(|bit| 5.0 * bit)).collect()
    }

    fn mean_strength(evidence: &[SoftBits], rows: std::ops::Range<usize>, bits: usize) -> f32 {
        let part = &evidence[rows.start * SIDE..rows.end * SIDE];
        part.iter().flatten().map(|value| value.abs()).sum::<f32>() / (bits * part.len()) as f32
    }

    #[test]
    fn single_color_areas_are_erased() {
        // Two colors alone often fill a small area by chance.
        for bits in 2..=MAX_BITS {
            let mut evidence = strong(&scrambled(0, bits));
            evidence[..12 * SIDE].fill(certain(1, bits).map(|bit| 5.0 * bit));
            discount(&mut evidence, SIDE, bits, None);
            assert!(mean_strength(&evidence, 0..11, bits) < 0.1);
            assert!(mean_strength(&evidence, 14..SIDE, bits) > 4.9);
        }
    }

    #[test]
    fn equal_labels_are_counted_up_to_the_edges() {
        let evidence = scrambled(3, 1);
        let labels = Labels::new(&evidence, SIDE, 1);
        let mut counts = vec![0; SIDE];
        for row in 0..SIDE {
            labels.count_alike(row, &mut counts);
            for (column, &count) in counts.iter().enumerate() {
                let around = near(row, SIDE)
                    .flat_map(|row| near(column, SIDE).map(move |column| row * SIDE + column));
                let own = evidence[row * SIDE + column];
                let expected = around.filter(|&other| evidence[other] == own).count();
                assert_eq!(usize::from(count), expected, "{row}, {column}");
            }
        }
    }

    #[test]
    fn contradicted_areas_are_discounted() {
        let truth = scrambled(0, 3);
        let mut evidence = strong(&truth);
        evidence[..12 * SIDE].copy_from_slice(&strong(&scrambled(1, 3))[..12 * SIDE]);
        discount(&mut evidence, SIDE, 3, Some(&truth));
        assert!(mean_strength(&evidence, 0..6, 3) < 1.0);
        assert!(mean_strength(&evidence, 24..SIDE, 3) > 4.0);
    }

    #[test]
    fn wrong_colors_are_counted_where_they_are() {
        const LABELS: u64 = 8;
        let shares = |label: u64, rest: f32| {
            std::array::from_fn(|other| match other as u64 {
                other if other == label => 1.0,
                other if other < LABELS => rest,
                _ => 0.0,
            })
        };
        let written = (0..(SIDE * SIDE) as u64).map(|module| mix(&[0, module]) % LABELS);
        // The upper third shows random colors.
        let shown = written.clone().enumerate().map(|(module, label)| {
            if module < 12 * SIDE {
                mix(&[1, module as u64]) % LABELS
            } else {
                label
            }
        });
        let modules = shown.zip(written).collect::<Vec<_>>();
        let extent = Extent {
            side: SIDE,
            bits: 3,
        };
        let doubts = doubts(extent, |module| {
            let (shown, written) = modules[module];
            Some((shares(shown, 1e-3), shares(written, 0.0)))
        });
        assert!(doubts[0] > 0.9 && doubts[SIDE * SIDE - 1] < 0.05);
    }
}
