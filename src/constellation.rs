//! Picks the colors a symbol uses from a longer list, and the bits each one stands for.
//!
//! A camera does not see all color differences equally well. Green is measured by half of
//! the sensor and carries most of the brightness, which JPEG keeps at full resolution.
//! Blue is measured by a quarter of the sensor and suffers most from chroma compression.
//! So distances are measured in units of camera noise, and colors that are easily
//! confused get labels that differ in few bits.

use crate::hash::mix;
use crate::layout::{DARK, MAX_BITS, MAX_COLORS, light_label};
use crate::linear::to_light;

/// An 8-bit sRGB color.
pub(crate) type Srgb = [u8; 3];

/// Inverse Cholesky factor of the noise that remains after deblurring, for square roots of
/// linear light. Its shape was fitted to simulated photos with two pixels per module.
const WHITENING: [[f64; 3]; 3] = [[10.2, 0.0, 0.0], [2.6, 14.9, 0.0], [1.4, 5.1, 6.1]];
/// Smallest useful distance between two colors in 8-bit RGB.
const MIN_STEP: f64 = 8.0;
/// Penalty that keeps the search from using colors closer than [`MIN_STEP`].
const TOO_CLOSE: f64 = 1e3;
/// Searches from random colors; the best result wins.
const RANDOM_STARTS: u64 = 24;
/// Labels from the dark to the light end in which neighbors differ in one bit, for 1 to 4
/// bits per module. The first search starts from this order.
const GRAY_LABELS: [&[usize]; MAX_BITS + 1] = [
    &[0],
    &[0, 1],
    &[0, 2, 3, 1],
    &[0, 1, 3, 2, 6, 4, 5, 7],
    &[0, 2, 3, 1, 9, 11, 10, 8, 12, 4, 6, 14, 15, 13, 5, 7],
];

/// Chooses `2^bits` of the `candidates` and returns them by label.
///
/// The darkest candidate gets the dark label and the lightest one the light label. A local
/// search places the others so that the expected number of misread bits is smallest. The
/// result depends on nothing but the arguments.
///
/// Returns `None` if there are not enough clearly different candidates.
pub(crate) fn choose_colors(candidates: &[Srgb], bits: usize) -> Option<[Srgb; MAX_COLORS]> {
    let by_luma = |&index: &usize| luma(candidates[index]);
    let indices = 0..candidates.len();
    let dark = indices.clone().min_by_key(by_luma)?;
    let light = indices.max_by_key(by_luma)?;
    let confusion = Confusion::new(candidates, bits);
    let count = 1 << bits;
    let light_label = usize::from(light_label(bits));
    let free = (0..count)
        .filter(|&label| label != usize::from(DARK) && label != light_label)
        .collect::<Vec<_>>();
    let last = candidates.len() - 1;
    let mut ordered = [dark; MAX_COLORS];
    for (index, &label) in GRAY_LABELS[bits].iter().enumerate() {
        ordered[label] = index * last / (count - 1);
    }
    let random = (0..RANDOM_STARTS).map(|start| {
        std::array::from_fn(|label| (mix(&[start, label as u64]) % (last as u64 + 1)) as usize)
    });
    let mut best = (ordered, f64::INFINITY);
    for mut picks in std::iter::once(ordered).chain(random) {
        picks[usize::from(DARK)] = dark;
        picks[light_label] = light;
        let cost = confusion.descend(&mut picks[..count], &free);
        if cost < best.1 {
            best = (picks, cost);
        }
    }
    (best.1 < TOO_CLOSE).then(|| {
        std::array::from_fn(|label| {
            if label < count {
                candidates[best.0[label]]
            } else {
                [0; 3]
            }
        })
    })
}

/// Four times the brightness as seen by the anchor detector.
pub(crate) fn luma([r, g, b]: Srgb) -> u16 {
    u16::from(r) + 2 * u16::from(g) + u16::from(b)
}

/// How easily any two candidates are mistaken for each other.
struct Confusion {
    count: usize,
    /// Row-major bounds on the error probability, up to a common factor.
    pairs: Vec<f64>,
}

impl Confusion {
    fn new(candidates: &[Srgb], bits: usize) -> Self {
        // Sixteen colors only pay off in photos with about half the noise.
        let sharpness = if bits == 4 { 4.0 } else { 1.0 };
        let points = candidates
            .iter()
            .map(|&color| (color.map(f64::from), whiten(color)))
            .collect::<Vec<_>>();
        let pairs = points
            .iter()
            .flat_map(|(a, white_a)| {
                points.iter().map(move |(b, white_b)| {
                    if squared_distance(a, b) < MIN_STEP * MIN_STEP {
                        TOO_CLOSE
                    } else {
                        (-sharpness * squared_distance(white_a, white_b) / 8.0).exp()
                    }
                })
            })
            .collect();
        Self {
            count: points.len(),
            pairs,
        }
    }

    /// Expected misread bits caused by `label` if it used `candidate`.
    fn label_cost(&self, picks: &[usize], label: usize, candidate: usize) -> f64 {
        let line = &self.pairs[candidate * self.count..][..self.count];
        picks
            .iter()
            .enumerate()
            .filter(|&(other, _)| other != label)
            .map(|(other, &pick)| f64::from((label ^ other).count_ones()) * line[pick])
            .sum()
    }

    fn total_cost(&self, picks: &[usize]) -> f64 {
        let labels = picks.iter().enumerate();
        labels
            .map(|(label, &pick)| self.label_cost(picks, label, pick))
            .sum()
    }

    /// Moves and swaps the `free` labels until nothing helps. Returns the final cost.
    fn descend(&self, picks: &mut [usize], free: &[usize]) -> f64 {
        let mut cost = self.total_cost(picks);
        loop {
            for &label in free {
                let costs = (0..self.count).map(|pick| (self.label_cost(picks, label, pick), pick));
                if let Some((_, pick)) = costs.min_by(|a, b| a.0.total_cmp(&b.0)) {
                    picks[label] = pick;
                }
            }
            for (index, &a) in free.iter().enumerate() {
                for &b in &free[..index] {
                    let before = self.total_cost(picks);
                    picks.swap(a, b);
                    if self.total_cost(picks) >= before {
                        picks.swap(a, b);
                    }
                }
            }
            let improved = self.total_cost(picks);
            if improved >= cost * (1.0 - 1e-9) {
                return improved;
            }
            cost = improved;
        }
    }
}

fn squared_distance(a: &[f64; 3], b: &[f64; 3]) -> f64 {
    a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum()
}

/// Color in units of camera noise, equally strong and independent along every axis.
fn whiten(color: Srgb) -> [f64; 3] {
    let light = color.map(|value| f64::from(to_light(f32::from(value))).sqrt());
    WHITENING.map(|line| line.iter().zip(light).map(|(a, b)| a * b).sum())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grays(count: usize) -> Vec<Srgb> {
        (0..count)
            .map(|index| [(index * 255 / (count - 1)) as u8; 3])
            .collect()
    }

    #[test]
    fn ends_get_the_anchor_labels() {
        let mut candidates = grays(40);
        candidates.rotate_left(13);
        for bits in 1..=MAX_BITS {
            let colors = choose_colors(&candidates, bits).expect("enough grays");
            assert_eq!(colors[usize::from(DARK)], [0; 3]);
            assert_eq!(colors[usize::from(light_label(bits))], [255; 3]);
        }
    }

    #[test]
    fn neighboring_grays_differ_in_one_bit() {
        for bits in 1..=3 {
            let colors = choose_colors(&grays(64), bits).expect("enough grays");
            let mut labels = (0..1_usize << bits).collect::<Vec<_>>();
            labels.sort_by_key(|&label| colors[label]);
            assert!(
                labels
                    .windows(2)
                    .all(|pair| (pair[0] ^ pair[1]).count_ones() == 1)
            );
        }
    }

    #[test]
    fn search_beats_even_spacing() {
        let candidates = (0..128)
            .map(|step| colorous::VIRIDIS.eval_rational(step, 128).into_array())
            .collect::<Vec<_>>();
        let confusion = Confusion::new(&candidates, 3);
        let mut even = [0; 8];
        for (index, &label) in GRAY_LABELS[3].iter().enumerate() {
            even[label] = index * 127 / 7;
        }
        let chosen = choose_colors(&candidates, 3)
            .expect("viridis has eight colors")
            .iter()
            .take(8)
            .filter_map(|color| candidates.iter().position(|other| other == color))
            .collect::<Vec<_>>();
        assert_eq!(chosen.len(), 8);
        assert!(confusion.total_cost(&chosen) < 0.95 * confusion.total_cost(&even));
    }

    #[test]
    fn too_few_different_colors_are_refused() {
        assert_eq!(choose_colors(&[], 1), None);
        assert_eq!(
            choose_colors(&[[0; 3], [255; 3], [250; 3], [3; 3]], 2),
            None
        );
    }
}
