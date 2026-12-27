//! Learns each photo's blur and colors, then turns samples into bit beliefs.
//!
//! Neighboring squares bleed into each other through lens blur, demosaicing and JPEG,
//! and nothing is known about the palette. The pilots show what each label looks like in
//! this photo. One linear filter per channel, trained on the photo itself, then undoes
//! the blur. It starts from the known squares. Once the error correction has formed an
//! opinion, every square becomes training data, and the filter may also subtract what
//! the neighbors are now believed to be.
//!
//! Those beliefs come with an echo: what a neighbor was read as depends on what this square
//! was believed to be before. Left in place, it confirms mistakes from round to round until
//! the reading falls apart. So every square sees its neighbors without its own influence.
//!
//! What a square shows need not be what was written. Dirt and damage give it another color,
//! and that color blurs into the neighbors like any other. So blur is undone with the colors
//! that squares seem to show, while the error correction is told what they were probably
//! written as.

use crate::parallel::prelude::*;

use crate::cover::Cover;
use crate::layout::{MAX_BITS, MAX_COLORS, Size, light_label};
use crate::linear::{
    Color, Gram, Matrix, axpy, dot, exp, factorize, invert, larger, ln, mul_add, ridge, substitute,
};
use crate::sample::Field;
use crate::trust::{Extent, doubts};

/// Color channels of a photo.
const CHANNELS: usize = 3;
/// Light samples entering the filter for one square.
const SAMPLE_INPUTS: usize = Field::WINDOW * Field::WINDOW * CHANNELS;
/// Squares on each side whose expected colors enter the filter.
const REACH: isize = 2;
/// Neighbors of one square, diagonal ones included.
const NEIGHBORS: usize = ((2 * REACH + 1) * (2 * REACH + 1) - 1) as usize;
/// Share of a square's influence on its neighbors that is removed again. The estimate of
/// that influence is rough, and removing all of it slows progress.
const ECHO_SHARE: f32 = 0.5;
/// Parts of the photo whose equations are added up separately. A fixed number, so the thread
/// count cannot change the result.
const TRAINING_PARTS: usize = 8;
/// Fewest squares worth a task of their own.
const LEAST_TASK: usize = 2048;
/// Labels that are handled together, in as many lanes of vector registers.
const LABEL_LANES: usize = 8;
/// Passes over the outputs that settle the color clusters.
const CLUSTER_PASSES: usize = 3;
/// Squares of average scatter that every cluster starts from.
const SHARED_WEIGHT: f32 = 100.0;
/// Extra scatter of clusters that only know the pilots, which are too few to show all of it.
const FIRST_SPREAD: f32 = 1.5;
/// Least scatter of the filtered colors, so that perfect images do not divide by zero.
pub(crate) const MIN_VARIANCE: f32 = 2e-3;
/// Probability of a wrong color before the photo has been looked at.
const FIRST_DOUBT: f32 = 0.1;
/// Logarithm of the worst fit. No label is so unlikely that its product with others vanishes.
const LEAST_LOG_FIT: f32 = -40.0;
/// Contrast that the filter leaves, for clusters without examples.
const TYPICAL_CONTRAST: f32 = 0.8;

/// Expected bit values in `[-1, 1]`; planes beyond the code's bits per square are zero.
pub(crate) type SoftBits = [f32; MAX_BITS];

/// Expected bits of a square whose label is certain.
pub(crate) fn certain(label: u8, bits: usize) -> SoftBits {
    std::array::from_fn(|plane| match plane {
        plane if plane >= bits => 0.0,
        plane if label >> (bits - 1 - plane) & 1 == 1 => 1.0,
        _ => -1.0,
    })
}

/// Probability of every label given independent expected bits.
fn label_probabilities(expected: &SoftBits, bits: usize) -> Shares {
    let mut probabilities = [0.0; MAX_COLORS];
    probabilities[0] = 1.0;
    for (plane, bit) in expected[..bits].iter().enumerate() {
        let on = (0.5 * (1.0 + bit)).max(1e-6);
        let off = (0.5 * (1.0 - bit)).max(1e-6);
        for prefix in (0..1 << plane).rev() {
            let share = probabilities[prefix];
            probabilities[2 * prefix] = share * off;
            probabilities[2 * prefix + 1] = share * on;
        }
    }
    probabilities
}

/// A number for every label, usually its probability. Those of unused labels are zero.
pub(crate) type Shares = [f32; MAX_COLORS];

/// One weight vector per channel.
type Filter = [Vec<f32>; CHANNELS];

/// Positions of all neighbors relative to a square. The opposite of entry `i` is entry
/// `NEIGHBORS - 1 - i`.
fn neighbor_offsets() -> impl Iterator<Item = (isize, isize)> {
    (-REACH..=REACH)
        .flat_map(|down| (-REACH..=REACH).map(move |across| (down, across)))
        .filter(|&offset| offset != (0, 0))
}

/// One photo of a code.
#[derive(Debug)]
struct View<'a> {
    field: &'a Field,
    /// Stands in for the samples of squares that the photo does not show.
    typical: Color,
}

/// What a round needs to know about the one before.
#[derive(Debug)]
struct LastRound {
    /// Believed colors that entered the filter, or none in the first round.
    colors: Vec<Color>,
    /// Effect of each neighbor's color on the output.
    weights: [Matrix; NEIGHBORS],
    clusters: Clusters,
    /// Filtered color of every square.
    outputs: Vec<Color>,
}

/// Believed colors, and how each of them came about.
#[derive(Debug)]
struct Hints<'a> {
    colors: Vec<Color>,
    /// The last round and the change of every believed color per change of its output, if
    /// beliefs already played a part in it.
    echo: Option<(&'a LastRound, Vec<Matrix>)>,
}

impl Hints<'_> {
    /// Believed color of square `other`, without the influence of square `square`, of which it
    /// is neighbor number `number`.
    #[inline]
    fn color(&self, other: usize, square: usize, number: usize) -> Color {
        let color = self.colors[other];
        let Some((last, gains)) = &self.echo else {
            return color;
        };
        let weights = &last.weights[NEIGHBORS - 1 - number];
        let influence = weights.map(|line| dot3(&line, &last.colors[square]));
        std::array::from_fn(|channel| {
            color[channel] - ECHO_SHARE * dot3(&gains[other][channel], &influence)
        })
    }
}

#[inline]
fn dot3(a: &Color, b: &Color) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Turns the samples of one code into log-likelihood ratios.
///
/// Several photos of the code share one filter that takes the samples of all of them.
#[derive(Debug)]
pub(crate) struct Equalizer<'a> {
    /// Photos of the code, best first.
    views: Vec<View<'a>>,
    side: usize,
    bits: usize,
    /// Labels fixed by the format; `None` for data squares.
    known: &'a [Option<u8>],
    /// Whether any photo shows each square.
    visible: Vec<bool>,
    /// Whether also nothing is known to cover it.
    telling: Vec<bool>,
    /// Color of each label in this photo.
    targets: [Color; MAX_COLORS],
    last: Option<LastRound>,
    /// Probability that each square does not show what was written, if that is considered.
    doubts: Option<Vec<f32>>,
}

impl<'a> Equalizer<'a> {
    /// Learns the colors of the photo from the known squares of a code with `side`
    /// squares per side and `bits` bits per square.
    ///
    /// There must be at least one photo, and the first one defines the colors.
    pub(crate) fn new(
        photos: Vec<&'a Field>,
        side: usize,
        bits: usize,
        known: &'a [Option<u8>],
    ) -> Self {
        let visible = (0..known.len())
            .map(|square| photos.iter().any(|field| field.visible[square]))
            .collect::<Vec<_>>();
        Self {
            side,
            bits,
            known,
            targets: learn_targets(photos[0], Extent { side, bits }, known, &visible),
            telling: visible.clone(),
            visible,
            views: photos
                .into_iter()
                .map(|field| View {
                    field,
                    typical: mean_color(field, side),
                })
                .collect(),
            last: None,
            doubts: None,
        }
    }

    /// Learns nothing from the squares under `cover` from now on, but from all others. They are
    /// still read.
    pub(crate) fn set_cover(&mut self, cover: Option<&Cover>) {
        self.telling.copy_from_slice(&self.visible);
        for square in cover.into_iter().flat_map(|cover| cover.squares(self.side)) {
            self.telling[square] = false;
        }
        let extent = Extent {
            side: self.side,
            bits: self.bits,
        };
        self.targets = learn_targets(self.views[0].field, extent, self.known, &self.telling);
    }

    /// Starts over. If `is_skeptical`, many squares may show wrong colors from now on.
    pub(crate) fn start_over(&mut self, is_skeptical: bool) {
        self.last = None;
        self.doubts = is_skeptical.then(|| vec![FIRST_DOUBT; self.known.len()]);
    }

    /// Log-likelihood ratios for every square bit, positive for a bit that is on.
    ///
    /// # Arguments
    ///
    /// * `expected` - What is known about each bit without this photo's own evidence.
    /// * `beliefs` - The same with that evidence. Only matters for the first reading, if a
    ///   quicker look at the photo supplied it.
    pub(crate) fn evidence(
        &mut self,
        expected: &[SoftBits],
        beliefs: Option<&[SoftBits]>,
    ) -> Vec<SoftBits> {
        let mut last = self.last.take();
        let outputs = last.as_mut().map(|last| std::mem::take(&mut last.outputs));
        let outputs = outputs.unwrap_or_default();
        let last = last.as_ref();
        let guesses = if last.is_some() {
            Some(expected)
        } else {
            beliefs
        };
        let hints = guesses.map(|guesses| {
            let shown = |square: usize| {
                let plausible = self.plausible(square, &self.written(guesses, square));
                match last {
                    Some(last) if self.telling[square] => {
                        normalized(product(&plausible, &last.clusters.fits(&outputs[square])))
                    }
                    _ => plausible,
                }
            };
            Hints {
                colors: self.for_all(|square| self.mean_color(&shown(square))),
                echo: last.filter(|last| !last.colors.is_empty()).map(|last| {
                    let precision = last.clusters.mean_precision();
                    let gain =
                        |square| self.gain(&shown(square), &last.clusters.centers, &precision);
                    (last, self.for_all(gain))
                }),
            }
        });
        drop(outputs);
        let filter = self.train(hints.as_ref());
        let outputs = self.apply(&filter, hints.as_ref());
        let clusters = self.learn_clusters(&outputs, expected);
        if self.doubts.is_some() {
            let extent = Extent {
                side: self.side,
                bits: self.bits,
            };
            self.doubts = Some(doubts(extent, |square| {
                self.telling[square].then(|| {
                    let written = self.written(expected, square);
                    (clusters.fits(&outputs[square]), written)
                })
            }));
        }
        let evidence = self.for_all(|square| {
            if self.visible[square] {
                self.judge(square, &clusters.fits(&outputs[square]), &expected[square])
            } else {
                [0.0; MAX_BITS]
            }
        });
        self.last = Some(LastRound {
            weights: self.neighbor_weights(&filter, hints.is_some()),
            colors: hints.map(|hints| hints.colors).unwrap_or_default(),
            clusters,
            outputs,
        });
        evidence
    }

    /// Results of `work` for every square.
    fn for_all<T: Send>(&self, work: impl Fn(usize) -> T + Send + Sync) -> Vec<T> {
        (0..self.known.len())
            .into_par_iter()
            .with_min_len(LEAST_TASK)
            .map(work)
            .collect()
    }

    /// Probability that each label was written to `square`, without the photo's own evidence.
    #[inline]
    fn written(&self, expected: &[SoftBits], square: usize) -> Shares {
        match self.known[square] {
            Some(label) => only(label),
            None => label_probabilities(&expected[square], self.bits),
        }
    }

    /// Probability that `square` shows each label, if it looks like nothing in particular.
    #[inline]
    fn plausible(&self, square: usize, written: &Shares) -> Shares {
        let Some(doubts) = &self.doubts else {
            return *written;
        };
        let doubt = doubts[square];
        let floor = doubt / (1 << self.bits) as f32;
        let mut shares = Shares::default();
        for (share, written) in shares[..1 << self.bits].iter_mut().zip(written) {
            *share = floor + (1.0 - doubt) * written;
        }
        shares
    }

    /// Mean color for the given shares of the labels.
    #[inline]
    fn mean_color(&self, shares: &Shares) -> Color {
        weighted_mean(&self.targets[..1 << self.bits], shares)
    }

    /// Effect of each neighbor's color on the output of `filter`, if there were `hints`.
    fn neighbor_weights(&self, filter: &Filter, had_hints: bool) -> [Matrix; NEIGHBORS] {
        if !had_hints {
            return [Matrix::default(); NEIGHBORS];
        }
        let start = self.views.len() * SAMPLE_INPUTS;
        std::array::from_fn(|number| {
            std::array::from_fn(|output| {
                std::array::from_fn(|input| filter[output][start + number * CHANNELS + input])
            })
        })
    }

    /// Change of a believed color per change of the output it is based on, for the shares of
    /// the labels, the `centers` of their clusters and the mean `precision` of these.
    fn gain(&self, shares: &Shares, centers: &[Color; MAX_COLORS], precision: &Matrix) -> Matrix {
        let color = self.mean_color(shares);
        let mut spread = Matrix::default();
        let targets = self.targets[..1 << self.bits].iter();
        for ((target, center), share) in targets.zip(centers).zip(shares) {
            for (line, (target, mean)) in spread.iter_mut().zip(target.iter().zip(color)) {
                axpy(line, share * (target - mean), center);
            }
        }
        spread.map(|line| {
            std::array::from_fn(|channel| {
                (0..CHANNELS).map(|k| line[k] * precision[k][channel]).sum()
            })
        })
    }

    /// Applies `filter` to all squares.
    fn apply(&self, filter: &Filter, hints: Option<&Hints>) -> Vec<Color> {
        (0..self.known.len())
            .into_par_iter()
            .with_min_len(LEAST_TASK)
            .map_init(
                || vec![0.0; self.width(hints.is_some())],
                |inputs, square| {
                    self.fill_inputs(hints, square, inputs);
                    std::array::from_fn(|channel| dot(&filter[channel], inputs))
                },
            )
            .collect()
    }

    /// Turns the fits of the labels of a visible square into log-likelihood ratios.
    #[inline]
    fn judge(&self, square: usize, fits: &Shares, expected: &SoftBits) -> SoftBits {
        let doubt = self.doubts.as_ref().map_or(0.0, |doubts| doubts[square]);
        let floor = doubt * fits.iter().sum::<f32>() / (1 << self.bits) as f32;
        let mut likelihood = Shares::default();
        for (likelihood, fit) in likelihood[..1 << self.bits].iter_mut().zip(fits) {
            *likelihood = floor + (1.0 - doubt) * fit;
        }
        if self.known[square].is_some() {
            return bit_evidence(&likelihood, &[0.0; MAX_BITS], self.bits);
        }
        let posterior = product(&likelihood, &label_probabilities(expected, self.bits));
        bit_evidence(&posterior, expected, self.bits)
    }

    /// Known squares, or all but the anchors once the others have beliefs.
    ///
    /// The anchors can be larger than other squares and so look darker or lighter.
    fn training_squares(&self, have_beliefs: bool) -> Vec<usize> {
        let is_anchor = Size::anchor_test(self.side);
        let is_usable = |&square: &usize| {
            self.telling[square]
                && if have_beliefs {
                    !is_anchor(square)
                } else {
                    self.known[square].is_some()
                }
        };
        (0..self.known.len()).filter(is_usable).collect()
    }

    /// Number of filter inputs, including unused ones at the end.
    fn width(&self, have_hints: bool) -> usize {
        Gram::width(self.input_count(have_hints))
    }

    /// Number of filter inputs: samples, colors of the neighbors if there are hints about them,
    /// and a constant.
    fn input_count(&self, have_hints: bool) -> usize {
        let colors = if have_hints { NEIGHBORS * CHANNELS } else { 0 };
        self.views.len() * SAMPLE_INPUTS + colors + 1
    }

    /// Collects the filter inputs of one square.
    fn fill_inputs(&self, hints: Option<&Hints>, square: usize, inputs: &mut [f32]) {
        let (row, column) = (square / self.side, square % self.side);
        let (photos, rest) = inputs.split_at_mut(self.views.len() * SAMPLE_INPUTS);
        let photos = photos.as_chunks_mut::<SAMPLE_INPUTS>().0;
        for (view, inputs) in self.views.iter().zip(photos) {
            let samples = inputs.as_chunks_mut().0;
            if view.field.visible[square] {
                view.field.window(row, column, samples);
            } else {
                samples.fill(view.typical);
            }
        }
        if let Some(hints) = hints {
            let light = self.targets[usize::from(light_label(self.bits))];
            let colors = rest[..NEIGHBORS * CHANNELS].as_chunks_mut().0;
            let colors = colors.iter_mut().enumerate();
            for ((down, across), (number, color)) in neighbor_offsets().zip(colors) {
                let row = row.checked_add_signed(down).filter(|&row| row < self.side);
                let column = column
                    .checked_add_signed(across)
                    .filter(|&column| column < self.side);
                *color = match (row, column) {
                    (Some(row), Some(column)) => {
                        hints.color(row * self.side + column, square, number)
                    }
                    _ => light,
                };
            }
        }
        inputs[self.input_count(hints.is_some()) - 1] = 1.0;
    }

    /// Ridge regression from filter inputs to the expected colors.
    fn train(&self, hints: Option<&Hints>) -> Filter {
        let colors = hints.map(|hints| &hints.colors);
        let target = |square: usize| match (colors, self.known[square]) {
            (Some(colors), _) => colors[square],
            (None, Some(label)) => self.targets[usize::from(label)],
            (None, None) => [0.0; CHANNELS],
        };
        let columns = self.input_count(hints.is_some());
        let width = Gram::width(columns);
        let squares = self.training_squares(colors.is_some());
        let mut sums = squares
            .par_chunks(squares.len().div_ceil(TRAINING_PARTS).max(1))
            .map(|squares| {
                let mut covariance = Gram::new(columns);
                let mut correlation: Filter = std::array::from_fn(|_| vec![0.0; width]);
                let mut inputs = vec![0.0; Gram::ROWS * width];
                for squares in squares.chunks(Gram::ROWS) {
                    let inputs = &mut inputs[..squares.len() * width];
                    for (&square, inputs) in squares.iter().zip(inputs.chunks_exact_mut(width)) {
                        self.fill_inputs(hints, square, inputs);
                        for (line, value) in correlation.iter_mut().zip(target(square)) {
                            axpy(line, value, inputs);
                        }
                    }
                    covariance.add(inputs);
                }
                (covariance, correlation)
            })
            .collect::<Vec<_>>()
            .into_iter();
        let Some((mut covariance, mut correlation)) = sums.next() else {
            return std::array::from_fn(|_| vec![0.0; width]);
        };
        for (other_covariance, other_correlation) in sums {
            covariance.merge(&other_covariance);
            for (line, other) in correlation.iter_mut().zip(&other_correlation) {
                axpy(line, 1.0, other);
            }
        }
        let mut covariance = covariance.into_matrix();
        let diagonal = (0..columns - 1).map(|index| covariance[index * (width + 1)]);
        // Colors of neighbors count even while they are unknown.
        let shrink = ridge(diagonal.sum(), self.input_count(true) - 1);
        for value in covariance.iter_mut().step_by(width + 1) {
            *value += shrink;
        }
        factorize(&mut covariance, width);
        for line in &mut correlation {
            substitute(&covariance, line);
        }
        correlation
    }

    /// Finds where each label lands after filtering, starting from the pilots.
    fn learn_clusters(&self, outputs: &[Color], expected: &[SoftBits]) -> Clusters {
        let is_anchor = Size::anchor_test(self.side);
        let mut clusters: Option<Clusters> = None;
        for _ in 0..CLUSTER_PASSES {
            let shares = |square: usize| match (&clusters, self.known[square]) {
                _ if !self.telling[square] || is_anchor(square) => None,
                (None, label) => label.map(only),
                (Some(clusters), _) => {
                    let plausible = self.plausible(square, &self.written(expected, square));
                    let shares = product(&clusters.fits(&outputs[square]), &plausible);
                    Some(normalized(shares))
                }
            };
            let part = outputs.len().div_ceil(TRAINING_PARTS);
            // The known squares are too few to share.
            let least_parts = if clusters.is_none() {
                TRAINING_PARTS
            } else {
                1
            };
            let parts = outputs
                .par_chunks(part)
                .enumerate()
                .with_min_len(least_parts)
                .map(|(index, outputs)| {
                    let mut scatters = Scatters::default();
                    for (square, output) in (index * part..).zip(outputs) {
                        if let Some(shares) = shares(square) {
                            scatters.add(output, &shares, self.bits);
                        }
                    }
                    scatters
                })
                .collect::<Vec<_>>();
            // Added in a fixed order, like the equations of the filter.
            let mut scatters = Scatters::default();
            for part in &parts {
                scatters.merge(part);
            }
            let spread = if clusters.is_none() {
                FIRST_SPREAD
            } else {
                1.0
            };
            clusters = Some(Clusters::fit(&scatters, &self.targets, self.bits, spread));
        }
        clusters.expect("there is at least one pass")
    }
}

/// Shares of a square that certainly has one `label`.
fn only(label: u8) -> Shares {
    let mut shares = Shares::default();
    shares[usize::from(label)] = 1.0;
    shares
}

fn product(a: &Shares, b: &Shares) -> Shares {
    std::array::from_fn(|label| a[label] * b[label])
}

/// `shares` scaled so that their sum is one.
fn normalized(shares: Shares) -> Shares {
    let total = shares.iter().sum::<f32>().max(f32::MIN_POSITIVE);
    shares.map(|share| share / total)
}

/// Log-likelihood ratio of each bit of a label with the given `shares`, less the one that was
/// `expected`.
#[inline]
fn bit_evidence(shares: &Shares, expected: &SoftBits, bits: usize) -> SoftBits {
    let mut shares = *shares;
    let (mut off, mut on) = ([1.0; MAX_BITS], [1.0; MAX_BITS]);
    for plane in 0..bits {
        let half = 1 << (bits - 1 - plane);
        let (without, with) = shares[..2 * half].split_at_mut(half);
        off[plane] = 1e-12 + without.iter().sum::<f32>();
        on[plane] = 1e-12 + with.iter().sum::<f32>();
        // The other planes do not care about this one.
        for (without, with) in without.iter_mut().zip(with) {
            *without += *with;
        }
    }
    std::array::from_fn(|plane| {
        let expected = expected[plane].clamp(-0.9999, 0.9999);
        ln(on[plane] * (1.0 - expected) / (off[plane] * (1.0 + expected)))
    })
}

fn weighted_mean(colors: &[Color], weights: &[f32]) -> Color {
    colors
        .iter()
        .zip(weights)
        .fold([0.0; CHANNELS], |sum, (color, weight)| {
            std::array::from_fn(|channel| sum[channel] + weight * color[channel])
        })
}

/// Mean color of the squares that `field` shows.
fn mean_color(field: &Field, side: usize) -> Color {
    let mut sum = [0.0; CHANNELS];
    let mut count = 0.0;
    for square in (0..side * side).filter(|&square| field.visible[square]) {
        let color = field.square_color(square / side, square % side);
        sum = std::array::from_fn(|channel| sum[channel] + color[channel]);
        count += 1.0;
    }
    sum.map(|value| value / f32::max(count, 1.0))
}

/// Averages the `telling` pilots of each label, then centers and scales the result.
fn learn_targets(
    field: &Field,
    Extent { side, bits }: Extent,
    known: &[Option<u8>],
    telling: &[bool],
) -> [Color; MAX_COLORS] {
    let is_anchor = Size::anchor_test(side);
    // Of the pilots and of the anchors with each label.
    let mut sums = [[(Color::default(), 0_u32); 2]; MAX_COLORS];
    for (square, label) in known.iter().enumerate() {
        if let Some(label) = label
            && field.visible[square]
            && telling[square]
        {
            let color = field.square_color(square / side, square % side);
            let (sum, count) = &mut sums[usize::from(*label)][usize::from(is_anchor(square))];
            *sum = std::array::from_fn(|channel| sum[channel] + color[channel]);
            *count += 1;
        }
    }
    let mean_of =
        |(sum, count): (Color, u32)| (count > 0).then(|| sum.map(|value| value / count as f32));
    let pilots = sums
        .iter()
        .fold((Color::default(), 0), |total, [pilots, _]| {
            let sum = std::array::from_fn(|channel| total.0[channel] + pilots.0[channel]);
            (sum, total.1 + pilots.1)
        });
    let overall = mean_of(pilots).unwrap_or_default();
    let mut targets = [Color::default(); MAX_COLORS];
    let count = 1 << bits;
    for (target, [pilots, anchors]) in targets[..count].iter_mut().zip(sums) {
        *target = mean_of(pilots)
            .or_else(|| mean_of(anchors))
            .unwrap_or(overall);
    }
    let shares = [1.0 / count as f32; MAX_COLORS];
    let mean = weighted_mean(&targets[..count], &shares);
    let deviation = |channel: usize| {
        let power = targets[..count]
            .iter()
            .map(|target| (target[channel] - mean[channel]).powi(2))
            .sum::<f32>();
        (power / count as f32).sqrt()
    };
    let scale = (0..CHANNELS).map(deviation).fold(1e-4, f32::max);
    for target in &mut targets[..count] {
        *target = std::array::from_fn(|channel| (target[channel] - mean[channel]) / scale);
    }
    targets
}

/// Where each label lands after filtering, and how far it scatters.
#[derive(Debug, Clone, Copy)]
struct Clusters {
    bits: usize,
    centers: [Color; MAX_COLORS],
    /// Inverse covariance of the scatter around each center.
    precisions: [Matrix; MAX_COLORS],
    /// Logarithm of the density of each cluster, up to a common constant, as a polynomial of
    /// the color: factors of its [`moments`].
    logs: [[f32; MAX_COLORS]; MOMENTS],
}

/// Number of [`moments`].
const MOMENTS: usize = 10;

/// All products of up to two channels: one, each channel, and then the pairs in reading order.
#[inline(always)]
fn moments([r, g, b]: &Color) -> [f32; MOMENTS] {
    [1.0, *r, *g, *b, r * r, r * g, r * b, g * g, g * b, b * b]
}

/// The same for the lanes of `labels`.
#[inline(always)]
fn label_lanes<const N: usize>(
    lines: &[[f32; MAX_COLORS]; N],
    group: usize,
) -> [&[f32; LABEL_LANES]; N] {
    lines.each_ref().map(|line| &line.as_chunks().0[group])
}

impl Clusters {
    fn fit(scatters: &Scatters, targets: &[Color; MAX_COLORS], bits: usize, spread: f32) -> Self {
        let count = 1 << bits;
        let statistics: [Scatter; MAX_COLORS] = std::array::from_fn(|label| scatters.of(label));
        let centers: [Color; MAX_COLORS] =
            std::array::from_fn(|label| statistics[label].center(&targets[label]));
        let total = statistics[..count].iter().map(|s| s.weight).sum::<f32>();
        let scatters: [Matrix; MAX_COLORS] =
            std::array::from_fn(|label| statistics[label].scatter(&centers[label]));
        let shared: Matrix = std::array::from_fn(|i| {
            std::array::from_fn(|j| {
                scatters[..count].iter().map(|s| s[i][j]).sum::<f32>() / total.max(1.0)
            })
        });
        let mut logs = [[0.0; MAX_COLORS]; MOMENTS];
        let precisions = std::array::from_fn(|label| {
            let weight = statistics[label].weight;
            let covariance = std::array::from_fn(|i| {
                std::array::from_fn(|j| {
                    let ridge = if i == j { MIN_VARIANCE } else { 0.0 };
                    let sum = scatters[label][i][j] + SHARED_WEIGHT * shared[i][j];
                    spread * sum / (weight + SHARED_WEIGHT) + ridge
                })
            });
            let (precision, determinant) = invert(&covariance);
            let slopes = precision.map(|line| dot3(&line, &centers[label]));
            let [xx, xy, xz, yy, yz, zz] = [(0, 0), (0, 1), (0, 2), (1, 1), (1, 2), (2, 2)]
                .map(|(i, j)| -0.5 * precision[i][j] * if i == j { 1.0 } else { 2.0 });
            let offset = -0.5 * (determinant.ln() + dot3(&slopes, &centers[label]));
            let factors = [
                offset, slopes[0], slopes[1], slopes[2], xx, xy, xz, yy, yz, zz,
            ];
            for (line, factor) in logs.iter_mut().zip(factors) {
                line[label] = factor;
            }
            precision
        });
        Self {
            bits,
            centers,
            precisions,
            logs,
        }
    }

    fn mean_precision(&self) -> Matrix {
        let used = &self.precisions[..1 << self.bits];
        std::array::from_fn(|i| {
            std::array::from_fn(|j| used.iter().map(|p| p[i][j]).sum::<f32>() / used.len() as f32)
        })
    }

    /// Relative likelihood of each label; the largest is one.
    #[inline]
    fn fits(&self, output: &Color) -> Shares {
        let count = 1_usize << self.bits;
        let moments = moments(output);
        let mut fits = Shares::default();
        for (group, fits) in fits.as_chunks_mut().0[..count.div_ceil(LABEL_LANES)]
            .iter_mut()
            .enumerate()
        {
            let fits: &mut [f32; LABEL_LANES] = fits;
            for (factors, moment) in label_lanes(&self.logs, group).into_iter().zip(moments) {
                for (log, factor) in fits.iter_mut().zip(factors) {
                    *log = mul_add(*factor, moment, *log);
                }
            }
        }
        let peak = fits[..count]
            .iter()
            .copied()
            .fold(f32::NEG_INFINITY, larger);
        for fit in &mut fits {
            *fit = exp(larger(*fit - peak, LEAST_LOG_FIT));
        }
        fits[count..].fill(0.0);
        fits
    }
}

/// Weighted sums of the [`moments`] of filter outputs, for every label.
#[derive(Debug, Clone, Copy, Default)]
struct Scatters {
    sums: [[f32; MAX_COLORS]; MOMENTS],
}

impl Scatters {
    /// Adds an output that has one of `2^bits` labels, with the given shares.
    #[inline]
    fn add(&mut self, output: &Color, shares: &Shares, bits: usize) {
        let groups = (1_usize << bits).div_ceil(LABEL_LANES);
        for (sums, moment) in self.sums.iter_mut().zip(moments(output)) {
            let sums = sums.as_chunks_mut::<LABEL_LANES>().0;
            let shares = shares.as_chunks::<LABEL_LANES>().0;
            for (sums, shares) in sums.iter_mut().zip(shares).take(groups) {
                for (sum, share) in sums.iter_mut().zip(shares) {
                    *sum = mul_add(moment, *share, *sum);
                }
            }
        }
    }

    fn merge(&mut self, other: &Self) {
        axpy(self.sums.as_flattened_mut(), 1.0, other.sums.as_flattened());
    }

    /// Sums for one `label`.
    fn of(&self, label: usize) -> Scatter {
        let [weight, r, g, b, rr, rg, rb, gg, gb, bb] = self.sums.map(|line| line[label]);
        Scatter {
            weight,
            sum: [r, g, b],
            square: [[rr, rg, rb], [rg, gg, gb], [rb, gb, bb]],
        }
    }
}

/// Weighted first and second moments of filter outputs.
#[derive(Debug, Clone, Copy)]
struct Scatter {
    weight: f32,
    sum: Color,
    square: Matrix,
}

impl Scatter {
    /// Summed outer products of the deviations from `center`.
    fn scatter(&self, center: &Color) -> Matrix {
        std::array::from_fn(|i| {
            std::array::from_fn(|j| {
                self.square[i][j] - self.sum[i] * center[j] - center[i] * self.sum[j]
                    + self.weight * center[i] * center[j]
            })
        })
    }

    /// Mean output, leaning on the pilot color while there are few examples.
    fn center(&self, target: &Color) -> Color {
        const PRIOR: f32 = 2.0;
        std::array::from_fn(|i| {
            (self.sum[i] + PRIOR * TYPICAL_CONTRAST * target[i]) / (self.weight + PRIOR)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Format, Layout};
    use crate::sample::tests::clear_field;

    fn random_label(square: usize, bits: usize) -> u8 {
        crate::hash::mix(&[square as u64]) as u8 % (1 << bits)
    }

    #[test]
    fn independent_bits_give_label_probabilities() {
        let probabilities = label_probabilities(&[1.0, 0.0, -0.5, 0.0], 3);
        for (label, expected) in [(0b100, 0.375), (0b101, 0.125), (0b110, 0.375), (0b000, 0.0)] {
            assert!((probabilities[label] - expected).abs() < 1e-5);
        }
        assert_eq!(certain(0b101, 3), [1.0, -1.0, 1.0, 0.0]);
        assert!((label_probabilities(&certain(0b101, 3), 3)[0b101] - 1.0).abs() < 1e-5);
    }

    #[test]
    fn scatter_is_measured_around_the_center() {
        let mut scatters = Scatters::default();
        let shares = only(5).map(|share| 100.0 * share);
        for value in [1.0, 3.0] {
            scatters.add(&[value, 0.0, -value], &shares, 3);
        }
        assert_eq!(scatters.of(4).weight, 0.0);
        let scatter = scatters.of(5);
        let center = scatter.center(&[2.5, 0.0, -2.5]);
        assert!((center[0] - 2.0).abs() < 1e-3);
        let moments = scatter.scatter(&[2.0, 0.0, -2.0]);
        assert_eq!((moments[0][0], moments[0][2]), (200.0, -200.0));
    }

    #[test]
    fn fits_follow_the_distance_from_the_centers() {
        for bits in 1..=MAX_BITS {
            let mut scatters = Scatters::default();
            for square in 0..40 << bits {
                let noise = |channel: u64| {
                    (crate::hash::mix(&[square, channel]) % 1000) as f32 / 2000.0 - 0.25
                };
                let label = square as usize % (1 << bits);
                let color = [2, 1, 0].map(|plane| (label >> plane & 1) as f32 + noise(plane));
                scatters.add(&color, &only(label as u8), bits);
            }
            let clusters = Clusters::fit(&scatters, &[[0.5; 3]; MAX_COLORS], bits, 1.0);
            let output = [0.3, 0.9, 0.2];
            let distances = (0..1 << bits).map(|label| {
                let offset: Color = std::array::from_fn(|i| output[i] - clusters.centers[label][i]);
                let precision = &clusters.precisions[label];
                let squared = dot3(&precision.map(|line| dot3(&line, &offset)), &offset);
                (0.5 * invert(precision).1.ln() - 0.5 * squared).max(-1e3)
            });
            let logs = distances.collect::<Vec<_>>();
            let peak = logs.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            let fits = clusters.fits(&output);
            for (fit, log) in fits.iter().zip(&logs) {
                let expected = (log - peak).max(LEAST_LOG_FIT).exp();
                assert!((fit - expected).abs() < 1e-3, "{fit} {expected}");
            }
            assert!(fits[1 << bits..].iter().all(|fit| *fit == 0.0));
        }
    }

    #[test]
    fn neighbors_are_numbered_symmetrically() {
        let offsets = neighbor_offsets().collect::<Vec<_>>();
        assert_eq!(offsets.len(), NEIGHBORS);
        for (number, (down, across)) in offsets.iter().enumerate() {
            assert_eq!(offsets[NEIGHBORS - 1 - number], (-down, -across));
        }
    }

    #[test]
    fn echoes_are_removed_from_neighbors() {
        let scaled = |factor: f32| -> Matrix {
            std::array::from_fn(|i| std::array::from_fn(|j| if i == j { factor } else { 0.0 }))
        };
        let mut last = LastRound {
            colors: vec![[1.0, 2.0, -1.0], [0.0; 3]],
            weights: [scaled(0.0); NEIGHBORS],
            clusters: Clusters::fit(&Scatters::default(), &[[0.0; CHANNELS]; MAX_COLORS], 1, 1.0),
            outputs: Vec::new(),
        };
        // Square 1 is neighbor 3 of square 0, so square 0 is the opposite one of square 1.
        last.weights[NEIGHBORS - 1 - 3] = scaled(0.2);
        let mut hints = Hints {
            colors: vec![[0.0; 3], [0.5; 3]],
            echo: None,
        };
        assert_eq!(hints.color(1, 0, 3), [0.5; 3]);
        hints.echo = Some((&last, vec![scaled(0.0), scaled(0.5)]));
        let color = hints.color(1, 0, 3);
        for (value, echo) in color.iter().zip([0.1, 0.2, -0.1]) {
            assert!((value - (0.5 - ECHO_SHARE * echo)).abs() < 1e-6);
        }
    }

    /// Colors, blur between neighbors and a hidden corner are all learned from the pilots.
    #[test]
    fn unknown_colors_are_told_apart() {
        for bits in 1..=3 {
            let format = Format {
                size: Size::regular(5),
                bits,
                info_columns: 20,
            };
            let layout = Layout::new(format.size);
            let (side, known) = (layout.side(), layout.reference_labels(format));
            let label = |square: usize| known[square].unwrap_or(random_label(square, bits));
            let color = |row: usize, column: usize| {
                let label = f32::from(label(row * side + column));
                [0.3 + 0.1 * label, 1.0 - 0.1 * label, (label % 3.0) * 0.2]
            };
            let mut field = clear_field(side, |row, column| {
                let (own, next) = (color(row, column), color(row, (column + 1).min(side - 1)));
                std::array::from_fn(|channel| 0.8 * own[channel] + 0.2 * next[channel])
            });
            field.visible[..9].fill(false);
            let mut equalizer = Equalizer::new(vec![&field], side, bits, &known);
            let expected = vec![[0.0; MAX_BITS]; side * side];
            let rounds = (0..3).map(|_| equalizer.evidence(&expected, None));
            let evidence = rounds.last().expect("there are several rounds");
            assert_eq!(evidence[8], [0.0; MAX_BITS]);
            let is_wrong = |square: &usize| contradicts(&evidence[*square], label(*square), bits);
            assert_eq!((9..side * side).filter(is_wrong).count(), 0, "{bits} bits");
        }
    }

    #[test]
    fn even_partly_wrong_beliefs_help_the_first_reading() {
        let format = Format {
            size: Size::regular(5),
            bits: 3,
            info_columns: 20,
        };
        let bits = format.bits;
        let layout = Layout::new(format.size);
        let (side, known) = (layout.side(), layout.reference_labels(format));
        let label = |square: usize| known[square].unwrap_or(random_label(square, bits));
        // Half of the light of every square comes from its neighbors.
        let field = clear_field(side, |row, column| {
            let near = [
                (row, column),
                (row, (column + 1).min(side - 1)),
                (row, column.saturating_sub(1)),
                ((row + 1).min(side - 1), column),
                (row.saturating_sub(1), column),
            ];
            let near = near.map(|(row, column)| label(row * side + column));
            [2, 1, 0].map(|plane| {
                let light = near.map(|label| f32::from(label >> plane & 1));
                let noise = crate::hash::mix(&[row as u64, column as u64, plane]) % 1024;
                0.5 * light[0]
                    + 0.125 * light[1..].iter().sum::<f32>()
                    + 0.5 * (noise as f32 / 1024.0 - 0.5)
            })
        });
        let expected = vec![[0.0; MAX_BITS]; side * side];
        let beliefs = (0..side * side).map(|square| {
            let is_wrong = crate::hash::mix(&[square as u64, 7]).is_multiple_of(4);
            let other = random_label(square + side * side, bits);
            certain(if is_wrong { other } else { label(square) }, bits)
        });
        let beliefs = beliefs.collect::<Vec<_>>();
        let misread = |beliefs: Option<&[SoftBits]>| {
            let mut equalizer = Equalizer::new(vec![&field], side, bits, &known);
            let evidence = equalizer.evidence(&expected, beliefs);
            let is_wrong = |square: &usize| contradicts(&evidence[*square], label(*square), bits);
            (0..side * side).filter(is_wrong).count()
        };
        let (with, without) = (misread(Some(&beliefs)), misread(None));
        assert!(10 * with < 9 * without, "{with} {without}");
    }

    fn contradicts(evidence: &SoftBits, label: u8, bits: usize) -> bool {
        let pairs = certain(label, bits).into_iter().zip(evidence);
        pairs
            .map(|(truth, value)| truth * value)
            .any(|product| product < 0.0)
    }

    #[test]
    fn skeptics_trust_no_square_fully() {
        let (format, bits) = (
            Format {
                size: Size::regular(5),
                bits: 3,
                info_columns: 20,
            },
            3,
        );
        let layout = Layout::new(format.size);
        let (side, known) = (layout.side(), layout.reference_labels(format));
        let is_dirty = |square: usize| crate::hash::mix(&[square as u64, 1]).is_multiple_of(3);
        let shown = |square: usize| {
            let written = known[square].unwrap_or(random_label(square, bits));
            if is_dirty(square) {
                random_label(square + side * side, bits)
            } else {
                written
            }
        };
        let field = clear_field(side, |row, column| {
            let label = shown(row * side + column);
            [2, 1, 0].map(|plane| f32::from(label >> plane & 1))
        });
        let mut equalizer = Equalizer::new(vec![&field], side, bits, &known);
        let strongest = |evidence: Vec<SoftBits>| {
            let values = evidence.into_iter().flatten().map(f32::abs);
            values.fold(0.0, f32::max)
        };
        let expected = vec![[0.0; MAX_BITS]; side * side];
        equalizer.start_over(true);
        for _ in 0..3 {
            equalizer.evidence(&expected, None);
        }
        let evidence = equalizer.evidence(&expected, None);
        let is_wrong = |square: &usize| contradicts(&evidence[*square], shown(*square), bits);
        assert!((0..side * side).filter(is_wrong).count() < side * side / 100);
        // With a third of random colors, a bit is wrong with a probability of one sixth.
        assert!((1.0..3.5).contains(&strongest(evidence)));
    }

    #[test]
    fn shares_give_evidence_for_every_bit() {
        let shares = normalized(product(&[2.0; MAX_COLORS], &{
            let mut shares = only(0b10);
            shares[0b11] = 3.0;
            shares
        }));
        assert_eq!((shares[0b10], shares[0b11]), (0.25, 0.75));
        let evidence = bit_evidence(&shares, &[0.0; MAX_BITS], 2);
        assert!(evidence[0] > 20.0 && (evidence[1] - 3.0_f32.ln()).abs() < 1e-3);
        assert_eq!(evidence[2..], [0.0; 2]);
        let expected = [0.0, 0.5, 0.0, 0.0];
        let surplus = bit_evidence(&shares, &expected, 2);
        // An expectation of one half stands for odds of three to one.
        assert!(surplus[0] == evidence[0] && surplus[1].abs() < 1e-3);
    }
}
