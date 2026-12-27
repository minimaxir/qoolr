//! Learns from the surroundings of a module what its bits probably are.
//!
//! The bits of ordinary symbols are scrambled and say nothing about their neighbors. If the
//! modules form a picture, nearby ones resemble each other.

use crate::equalize::SoftBits;
use crate::layout::MAX_BITS;
use crate::linear::AreaSums;

/// Modules on each side that count as surroundings.
const REACH: usize = 3;
/// Modules on each side that do not count, because blur misreads them together.
const HOLE: usize = 1;
/// Least share of the differences between places that chance does not explain. In pictures it
/// is about 0.9. In ordinary symbols it is near zero, but errors that blur causes in clusters
/// can raise it to 0.6.
const MIN_SIGNAL: f32 = 0.7;
/// Trust in the surroundings, because errors reach further than [`HOLE`].
const WEIGHT: f32 = 0.5;
/// Largest expectation that surroundings may cause.
const MAX_EXPECTED: f32 = 0.95;

/// Log-likelihood ratios for the bits of every module that follow from the modules around
/// it, or `None` if they show no picture. Planes that do not take part get zeros.
///
/// # Arguments
///
/// * `beliefs` - Expected bits of every module.
/// * `known` - Labels fixed by the format, which are not part of a picture.
/// * `side` - Modules per side.
pub(crate) fn surroundings(
    beliefs: &[SoftBits],
    known: &[Option<u8>],
    side: usize,
) -> Option<Vec<SoftBits>> {
    let sums = AreaSums::<f64, { MAX_BITS + 1 }>::new((side, side), |column, row| {
        let module = row * side + column;
        let is_data = known[module].is_none();
        std::array::from_fn(|plane| match beliefs[module].get(plane) {
            _ if !is_data => 0.0,
            Some(&bit) => f64::from(bit),
            None => 1.0,
        })
    });
    let within = |module: usize, reach: usize| {
        let near = |position: usize| position.saturating_sub(reach)..position + reach + 1;
        sums.within(near(module % side), near(module / side))
    };
    let means = (0..side * side)
        .map(|module| {
            let (outer, inner) = (within(module, REACH), within(module, HOLE));
            let count = (outer[MAX_BITS] - inner[MAX_BITS]).max(1.0);
            std::array::from_fn(|plane| ((outer[plane] - inner[plane]) / count) as f32)
        })
        .collect::<Vec<SoftBits>>();
    let share = 1.0 / ((2 * REACH + 1).pow(2) - (2 * HOLE + 1).pow(2)) as f32;
    let mut priors = None;
    for plane in 0..MAX_BITS {
        let (mean, spread) = moments(means.iter().map(|bits| bits[plane]));
        let (_, noise) = moments(beliefs.iter().map(|bits| bits[plane]));
        let signal = 1.0 - share * noise / spread.max(f32::MIN_POSITIVE);
        if noise > 0.0 && signal > MIN_SIGNAL {
            let priors = priors.get_or_insert_with(|| vec![[0.0; MAX_BITS]; means.len()]);
            for (prior, bits) in priors.iter_mut().zip(&means) {
                let expected = mean + signal * (bits[plane] - mean);
                let bounded = expected.clamp(-MAX_EXPECTED, MAX_EXPECTED);
                prior[plane] = WEIGHT * 2.0 * bounded.atanh();
            }
        }
    }
    priors
}

/// Mean and variance.
fn moments(values: impl ExactSizeIterator<Item = f32> + Clone) -> (f32, f32) {
    let count = values.len() as f32;
    let mean = values.clone().sum::<f32>() / count;
    let variance = values.map(|value| (value - mean).powi(2)).sum::<f32>() / count;
    (mean, variance)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::mix;

    const SIDE: usize = 60;

    /// Random bits, of which the first one is mostly on in the left half if `is_picture`.
    fn beliefs(is_picture: bool) -> Vec<SoftBits> {
        (0..SIDE * SIDE)
            .map(|module| {
                std::array::from_fn(|plane| {
                    let value = mix(&[module as u64, plane as u64]);
                    let is_biased = is_picture && plane == 0 && value >> 32 & 3 > 0;
                    let bit = if is_biased {
                        module % SIDE < SIDE / 2
                    } else {
                        value & 1 == 1
                    };
                    if bit { 0.8 } else { -0.8 }
                })
            })
            .collect()
    }

    #[test]
    fn scrambled_bits_have_no_surroundings() {
        let priors = surroundings(&beliefs(false), &[None; SIDE * SIDE], SIDE);
        assert_eq!(priors, None);
    }

    #[test]
    fn pictures_are_continued() {
        let priors = surroundings(&beliefs(true), &[None; SIDE * SIDE], SIDE);
        let priors = priors.expect("half of the modules are biased");
        for (module, prior) in priors.iter().enumerate() {
            let column = module % SIDE;
            assert_eq!(prior[1..], [0.0; MAX_BITS - 1]);
            if column.abs_diff(SIDE / 2) > REACH {
                assert_eq!(prior[0] > 0.0, column < SIDE / 2, "module {module}");
            }
        }
    }
}
