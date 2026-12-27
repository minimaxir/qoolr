//! A quick first look at the colors of a code.
//!
//! Most photos are good enough to be read without undoing their blur exactly. One sample
//! per square is compared with its eight neighbors by a small linear filter, trained on the
//! squares whose labels are known. This costs a small part of the time of the full
//! [`equalizer`](crate::equalize), which is only needed if the error correction fails.

use crate::equalize::{MIN_VARIANCE, SoftBits};
use crate::layout::{MAX_BITS, MAX_COLORS, Size};
use crate::linear::{
    Color, Matrix, axpy, dot, factorize, invert, larger, mul_add, ridge, substitute,
};

/// A color and one, or all zero for a square that cannot be seen.
type Sample = [f32; 4];

/// The square itself and its neighbors.
const NEAR: usize = 9;
/// Filter inputs of one square.
const INPUTS: usize = NEAR * 4;

/// Weights of every input for the color channels of the output, and an unused one.
type Filter = [Sample; INPUTS];

/// Log-likelihood ratios for the bits of every square of a code, positive for a bit that is
/// on.
///
/// # Arguments
///
/// * `side` - Squares per side.
/// * `sample` - Color of every square, by its row-major index, with even lighting.
/// * `known` - Label of every square, where the format fixes it.
/// * `bits` - Bits per square.
#[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
pub(crate) fn evidence(
    side: usize,
    sample: impl Fn(usize) -> Sample,
    known: &[Option<u8>],
    bits: usize,
) -> Vec<SoftBits> {
    let window = Window::new(side, sample);
    let mut labeled = known
        .iter()
        .enumerate()
        .filter_map(|(square, label)| Some((square, usize::from((*label)?))))
        .filter(|&(square, _)| window.sample(square)[3] > 0.0)
        .collect::<Vec<_>>();
    let means = label_means(
        labeled
            .iter()
            .map(|&(square, label)| (label, window.sample(square))),
    );
    let filter = train(&window, &labeled, &means);
    let mut outputs = window.filtered(&filter);
    // Anchors can be larger than other squares and so look darker or lighter.
    let is_anchor = Size::anchor_test(side);
    let has_pilot = labeled
        .iter()
        .filter(|&&(square, _)| !is_anchor(square))
        .fold([false; MAX_COLORS], |mut has_pilot, &(_, label)| {
            has_pilot[label] = true;
            has_pilot
        });
    labeled.retain(|&(square, label)| !is_anchor(square) || !has_pilot[label]);
    let judge = Judge::new(&outputs, &labeled, bits);
    // The number of squares per side is even.
    for outputs in outputs.as_chunks_mut().0 {
        judge.judge(outputs);
    }
    for (square, evidence) in outputs.iter_mut().enumerate() {
        if window.sample(square)[3] == 0.0 {
            *evidence = [0.0; MAX_BITS];
        }
    }
    outputs
}

/// Samples of a square code with a border of zeros.
struct Window {
    side: usize,
    samples: Vec<Sample>,
}

impl Window {
    fn new(side: usize, sample: impl Fn(usize) -> Sample) -> Self {
        let stride = side + 2;
        let mut samples = vec![[0.0; 4]; stride * stride];
        for (row, line) in samples
            .chunks_exact_mut(stride)
            .skip(1)
            .take(side)
            .enumerate()
        {
            for (column, target) in line[1..=side].iter_mut().enumerate() {
                *target = sample(row * side + column);
            }
        }
        Self { side, samples }
    }

    /// Place of the first neighbor of `square`.
    fn corner(&self, square: usize) -> usize {
        square / self.side * (self.side + 2) + square % self.side
    }

    fn sample(&self, square: usize) -> Sample {
        self.samples[self.corner(square) + self.side + 3]
    }

    /// The samples of `square` and its neighbors.
    fn inputs(&self, square: usize) -> [f32; INPUTS] {
        let corner = self.corner(square);
        let mut inputs = [0.0; INPUTS];
        for (row, line) in inputs.as_chunks_mut::<12>().0.iter_mut().enumerate() {
            let near = &self.samples[corner + row * (self.side + 2)..][..3];
            line.copy_from_slice(near.as_flattened());
        }
        inputs
    }

    /// Applies `filter` to every square.
    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    fn filtered(&self, filter: &Filter) -> Vec<Sample> {
        let stride = self.side + 2;
        let mut outputs = vec![[0.0; 4]; self.side * self.side];
        for (row, outputs) in outputs.chunks_exact_mut(self.side).enumerate() {
            // One line of neighbors after another, so that no sum waits for all others.
            for (down, weights) in filter.as_chunks::<12>().0.iter().enumerate() {
                let near = self.samples[(row + down) * stride..][..stride].windows(3);
                for (output, near) in outputs.iter_mut().zip(near) {
                    let mut sum = *output;
                    for (weights, value) in weights.iter().zip(near.as_flattened()) {
                        for (sum, weight) in sum.iter_mut().zip(weights) {
                            *sum = mul_add(*weight, *value, *sum);
                        }
                    }
                    *output = sum;
                }
            }
        }
        outputs
    }
}

/// Mean color of every label.
fn label_means(labeled: impl Iterator<Item = (usize, Sample)>) -> [Color; MAX_COLORS] {
    let mut sums = [[0.0_f32; 4]; MAX_COLORS];
    for (label, sample) in labeled {
        axpy(&mut sums[label], 1.0, &sample);
    }
    sums.map(|[r, g, b, count]| [r, g, b].map(|value| value / count.max(1.0)))
}

/// Ridge regression from the samples around each labeled square to the mean of its label.
#[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
fn train(window: &Window, labeled: &[(usize, usize)], means: &[Color; MAX_COLORS]) -> Filter {
    let mut covariance = [[0.0_f32; INPUTS]; INPUTS];
    let mut correlation = [[0.0; INPUTS]; 3];
    for &(square, label) in labeled {
        let inputs = window.inputs(square);
        for (line, factor) in covariance.iter_mut().zip(inputs) {
            add(line, factor, &inputs);
        }
        for (line, target) in correlation.iter_mut().zip(means[label]) {
            add(line, target, &inputs);
        }
    }
    let power = (0..INPUTS)
        .map(|index| covariance[index][index])
        .sum::<f32>();
    let shrink = ridge(power, INPUTS);
    for (index, line) in covariance.iter_mut().enumerate() {
        line[index] += shrink;
    }
    let covariance = covariance.as_flattened_mut();
    factorize(covariance, INPUTS);
    for line in &mut correlation {
        substitute(covariance, line);
    }
    let [red, green, blue] = correlation;
    std::array::from_fn(|input| [red[input], green[input], blue[input], 0.0])
}

/// Adds `factor * values` to `target`. The fixed length suits vector registers.
fn add(target: &mut [f32; INPUTS], factor: f32, values: &[f32; INPUTS]) {
    for (target, value) in target.iter_mut().zip(values) {
        *target += factor * value;
    }
}

/// Tells the labels apart by their distance from the filtered colors. All labels scatter
/// alike, which makes the logarithm of each probability linear.
struct Judge {
    bits: usize,
    /// Slopes along each channel and offset of the log-probability of every label.
    scores: [[f32; MAX_COLORS]; 4],
}

impl Judge {
    fn new(outputs: &[Sample], labeled: &[(usize, usize)], bits: usize) -> Self {
        let colors = labeled.iter().map(|&(square, label)| {
            let [r, g, b, _] = outputs[square];
            (label, [r, g, b, 1.0])
        });
        let centers = label_means(colors);
        let mut covariance: Matrix = [[0.0; 3]; 3];
        for &(square, label) in labeled {
            let offset: Color =
                std::array::from_fn(|channel| outputs[square][channel] - centers[label][channel]);
            for (line, value) in covariance.iter_mut().zip(offset) {
                axpy(line, value / labeled.len() as f32, &offset);
            }
        }
        for (index, line) in covariance.iter_mut().enumerate() {
            line[index] += MIN_VARIANCE;
        }
        let (precision, _) = invert(&covariance);
        let mut scores = [[0.0; MAX_COLORS]; 4];
        for (label, center) in centers.iter().enumerate() {
            let slopes = [0, 1, 2].map(|channel| dot(&precision[channel], center));
            for (line, slope) in scores.iter_mut().zip(slopes) {
                line[label] = slope;
            }
            scores[3][label] = -0.5 * dot(&slopes, center);
        }
        Self { bits, scores }
    }

    /// Replaces the filtered colors of four squares by the log-likelihood ratio of each bit,
    /// from the best label with and without it.
    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    fn judge(&self, squares: &mut [Sample; 4]) {
        let [red, green, blue] =
            [0, 1, 2].map(|channel| -> [f32; 4] { std::array::from_fn(|n| squares[n][channel]) });
        let mut logs = [[0.0_f32; 4]; MAX_COLORS];
        for (label, logs) in logs[..1 << self.bits].iter_mut().enumerate() {
            let [r, g, b, offset] = [0, 1, 2, 3].map(|line| self.scores[line][label]);
            for (n, log) in logs.iter_mut().enumerate() {
                *log = mul_add(r, red[n], mul_add(g, green[n], mul_add(b, blue[n], offset)));
            }
        }
        *squares = [[0.0; MAX_BITS]; 4];
        for plane in 0..self.bits {
            let half = 1 << (self.bits - 1 - plane);
            let (off, on) = logs[..2 * half].split_at_mut(half);
            let mut best = [off[0], on[0]];
            for (off, on) in off.iter_mut().zip(on) {
                for n in 0..4 {
                    best[0][n] = larger(best[0][n], off[n]);
                    best[1][n] = larger(best[1][n], on[n]);
                    // The other planes do not care about this one.
                    off[n] = larger(off[n], on[n]);
                }
            }
            for (n, square) in squares.iter_mut().enumerate() {
                square[plane] = best[1][n] - best[0][n];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::mix;
    use crate::layout::{Format, Layout, Size};

    /// Share of misread bits in the data squares of a code whose squares spill the share
    /// `blur` of their light into each neighbor.
    fn misread(bits: usize, blur: f32) -> f32 {
        let format = Format {
            size: Size::regular(5),
            bits,
            info_columns: 24,
        };
        let layout = Layout::new(format.size);
        let side = layout.side();
        let known = layout.reference_labels(format);
        let labels = (0..side * side)
            .map(|square| known[square].unwrap_or(mix(&[square as u64]) as u8 % (1 << bits)))
            .collect::<Vec<_>>();
        let color = |row: usize, column: usize| {
            let label = labels[row.min(side - 1) * side + column.min(side - 1)];
            [0, 1, 2].map(|channel| f32::from(label >> channel & 1) - 0.4)
        };
        let mut samples = (0..side * side)
            .map(|square| {
                let (row, column) = (square / side, square % side);
                let near = [
                    color(row.saturating_sub(1), column),
                    color(row + 1, column),
                    color(row, column.saturating_sub(1)),
                    color(row, column + 1),
                ];
                let [r, g, b]: Color = std::array::from_fn(|channel| {
                    let spilled = near.iter().map(|color| color[channel]).sum::<f32>();
                    (1.0 - 4.0 * blur) * color(row, column)[channel] + blur * spilled
                });
                [r, g, b, 1.0]
            })
            .collect::<Vec<_>>();
        samples[side + 7] = [0.0; 4];
        let evidence = evidence(side, |square| samples[square], &known, bits);
        assert_eq!(evidence[side + 7], [0.0; MAX_BITS]);
        let mut wrong = 0;
        for &square in layout.data_squares() {
            for (plane, value) in evidence[square as usize][..bits].iter().enumerate() {
                let is_on = labels[square as usize] >> (bits - 1 - plane) & 1 == 1;
                wrong += usize::from((*value > 0.0) != is_on);
            }
        }
        wrong as f32 / (layout.data_squares().len() * bits) as f32
    }

    #[test]
    fn blurred_squares_are_told_apart() {
        for bits in 1..=3 {
            assert!(misread(bits, 0.0) < 0.001, "{bits} bits");
            assert!(misread(bits, 0.12) < 0.01, "{bits} bits");
        }
    }
}
