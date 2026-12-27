//! Prediction of the next bit of a message.
//!
//! Many small models each look at a different part of the preceding text. Their
//! predictions are weighted by small networks that keep learning while they run. The
//! model starts out trained on a built-in text, so that even the first bytes of a message
//! are predicted well.
//!
//! The decoder must predict exactly what the encoder predicted. Everything uses integers
//! and is therefore the same on every platform, and any change to this module or to the
//! built-in text changes the format.

use std::sync::{Arc, LazyLock, Mutex};

/// Messages of many kinds that train the model before the first byte of a message.
const PRIMER: &[u8] = include_bytes!("primer.txt");
/// Stands between them.
const SEPARATOR: &[u8] = b"\n%\n";

/// Byte that follows every message.
pub(crate) const MESSAGE_END: u8 = 0;

/// Contexts that select a model of their own.
const CONTEXTS: usize = 15;
/// The first of them, ordered from general to specific. The last one that occurred before
/// helps to select weights.
const ORDERED_CONTEXTS: usize = 5;
/// Lengths of preceding text that must recur before a match model follows it.
const MATCH_LENGTHS: [usize; 2] = [4, 12];
/// Contexts and an unused one, which fill whole vector registers.
const LANES: usize = CONTEXTS + 1;
/// Numbers passed to the networks: two per context and one per match.
const INPUTS: usize = 2 * CONTEXTS + MATCH_LENGTHS.len();
/// Networks whose outputs are combined by a final one.
const NETWORKS: usize = 4;
/// Sets of weights in each network. One set is active, depending on the context.
const WEIGHT_SETS: [usize; NETWORKS] = [5 * ORDERED_CONTEXTS, 32 * 8, 32 * 32, 2 * 256];

/// Fixed-point logits have this many units per nat.
const UNIT: i32 = 256;
const MAX_LOGIT: i32 = 12 * UNIT - 1;
/// Largest input of a network. Even if all are this large, sums of products do not overflow.
const MAX_INPUT: i32 = 8 * UNIT - 1;
/// A probability of one. Probabilities are those of a one bit.
const ONE: i32 = 1 << 16;

/// Logarithm of the number of cache lines for statistics, 16 MiB in total.
const LINE_BITS: u32 = 18;
const RECENT_BITS: u32 = 16;
const REFINER_BITS: u32 = 12;
/// Longest match length that is told apart from longer ones.
const MAX_MATCH: usize = 400;

/// Learning rates of the first layer during training and afterward, and of the final layer.
const TRAINING_RATE: i32 = 50;
const LAYER_RATE: i32 = 130;
const FINAL_RATE: i32 = 14;
/// Errors that are too small to learn from.
const MIN_ERROR: i32 = ONE / 100;
/// Updates after which the trust in a match stops slowing down.
const TRUST_MEMORY: u32 = 255;
/// The same limits for what the built-in text has taught, so that a message soon outweighs
/// it.
const PRIMED_COUNT: u16 = 2;
/// Bytes at the end of the built-in text that are learned after the statistics were limited
/// once, so that the networks know how much limited statistics are worth.
const REHEARSAL_BYTES: usize = 60_000;

/// Models that are kept for the next messages, and cells of each of their tables.
const MAX_SPARE_MODELS: usize = 2;
const MAX_SPARE_CELLS: usize = 1 << 16;

/// Cells that start out as those of another table and are copied once they may change.
///
/// A short message changes few of them, so many models can share the built-in knowledge.
#[derive(Debug, Clone)]
#[cfg_attr(test, derive(PartialEq))]
struct Table<T> {
    original: Arc<Vec<T>>,
    /// Number of the copy of every cell, starting at one, or zero if it did not change.
    copy: Vec<u32>,
    copies: Vec<T>,
    /// Cells that were copied.
    changed: Vec<u32>,
}

impl<T: Copy> Table<T> {
    fn new(cells: Vec<T>) -> Self {
        Self {
            original: Arc::default(),
            copy: (1..=cells.len() as u32).collect(),
            copies: cells,
            changed: Vec::new(),
        }
    }

    /// Number of the copy of a cell that may change from now on.
    #[inline]
    fn change(&mut self, index: usize) -> usize {
        if self.copy[index] == 0 {
            self.copies.push(self.original[index]);
            self.changed.push(index as u32);
            self.copy[index] = self.copies.len() as u32;
        }
        self.copy[index] as usize - 1
    }

    /// Makes the current cells the original ones. All of them must be new. Only tables that
    /// were [restored](Self::restore) can be used from then on.
    fn freeze(&mut self) {
        self.original = Arc::new(std::mem::take(&mut self.copies));
        self.copy = Vec::new();
    }

    /// Returns to the original cells.
    fn restore(&mut self) {
        self.copy.resize(self.original.len(), 0);
        for index in self.changed.drain(..) {
            self.copy[index as usize] = 0;
        }
        self.copies.clear();
        self.copies.shrink_to(MAX_SPARE_CELLS);
        self.changed.shrink_to(MAX_SPARE_CELLS);
    }
}

/// The logistic function and its inverse.
#[cfg_attr(test, derive(Debug, PartialEq))]
struct Curves {
    /// Probability for every logit from `-MAX_LOGIT` to `MAX_LOGIT`.
    squash: [u16; 2 * MAX_LOGIT as usize + 1],
    /// Inputs for the centers of 4096 equal ranges of probabilities.
    stretch: [i16; 1 << 12],
}

static CURVES: LazyLock<Curves> = LazyLock::new(|| {
    const STEPS: u64 = 16;
    let middle = MAX_LOGIT as usize;
    let mut squash = [0; 2 * MAX_LOGIT as usize + 1];
    // Integrates p' = p (1 - p) outward from one half, with 32 fractional bits.
    let mut probability = 1_u64 << 31;
    for logit in 0..=middle {
        let upper = (probability >> 16) as u16;
        squash[middle + logit] = upper;
        squash[middle - logit] = upper.wrapping_neg();
        for _ in 0..STEPS {
            let slope = ((probability >> 4) * (((1 << 32) - probability) >> 4)) >> 24;
            probability += slope / (STEPS * UNIT as u64);
        }
    }
    let mut logit = 0;
    let stretch = std::array::from_fn(|index| {
        let probability = (2 * index as i32 + 1) << (Curves::STRETCH_SHIFT - 1);
        while logit < 2 * middle && i32::from(squash[logit]) < probability {
            logit += 1;
        }
        (logit as i32 - MAX_LOGIT).clamp(-MAX_INPUT, MAX_INPUT) as i16
    });
    Curves { squash, stretch }
});

impl Curves {
    const STRETCH_SHIFT: u32 = 4;

    fn squash(&self, logit: i32) -> i32 {
        i32::from(self.squash[(logit.clamp(-MAX_LOGIT, MAX_LOGIT) + MAX_LOGIT) as usize])
    }

    /// Input for a probability with 12 bits.
    fn stretch(&self, probability: u16) -> i16 {
        self.stretch[usize::from(probability)]
    }
}

/// An adaptive probability with 22 bits above a 10-bit update count.
#[derive(Debug, Clone, Copy)]
#[cfg_attr(test, derive(PartialEq))]
struct Counter(u32);

impl Default for Counter {
    fn default() -> Self {
        Self((ONE as u32 / 2) << 16)
    }
}

impl Counter {
    const COUNT_MASK: u32 = (1 << 10) - 1;

    /// Share of a new observation after every number of updates, close to `1 / (n + 1.1)`.
    const SHARES: [i32; TRUST_MEMORY as usize + 1] = {
        let mut shares = [0; TRUST_MEMORY as usize + 1];
        let mut count = 0;
        while count < shares.len() {
            shares[count] = 10 * ONE / (10 * count as i32 + 11);
            count += 1;
        }
        shares
    };

    fn probability(self) -> u16 {
        (self.0 >> 16) as u16
    }

    fn count(self) -> u32 {
        self.0 & Self::COUNT_MASK
    }

    fn update(&mut self, bit: u32) {
        let old = i64::from(self.0 >> 10);
        let target = i64::from(bit * ((1 << 22) - 1));
        let share = i64::from(Self::SHARES[self.count() as usize]);
        let new = old + (((target - old) * share) >> 16);
        self.0 = (new as u32) << 10 | (self.count() + 1).min(TRUST_MEMORY);
    }
}

/// What followed a context and the bits already known of the current byte: a 4-bit count above a
/// probability with 12 bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Slot(u16);

impl Slot {
    const EMPTY: Self = Self(1 << 11);
    const MAX_COUNT: u16 = 15;
    /// Kinds of slots that are told apart by their [`kind`](Self::kind).
    const KINDS: usize = 1 << 10;

    /// Share of a new observation after every number of updates, close to `1 / (n + 1.1)`. The
    /// last one stands for many more.
    const SHARES: [u16; Self::MAX_COUNT as usize + 1] = {
        let mut shares = [0; Self::MAX_COUNT as usize + 1];
        let mut count = 0;
        while count < shares.len() {
            let updates = if count < shares.len() - 1 { count } else { 29 };
            shares[count] = (10 * ONE / (10 * updates as i32 + 11)) as u16;
            count += 1;
        }
        shares
    };

    fn count(self) -> u16 {
        self.0 >> 12
    }

    fn probability(self) -> u16 {
        self.0 & 0xfff
    }

    /// Count, and probability rounded to one of 64.
    fn kind(self) -> usize {
        usize::from(self.0 >> 6)
    }

    /// Counts the next bit in all of the `slots`.
    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    fn update_all(slots: &mut [Self; LANES], bit: u32) {
        let shares = slots.map(|slot| Self::SHARES[usize::from(slot.count())]);
        let target = bit as i32 * 0xfff;
        for (slot, share) in slots.iter_mut().zip(shares) {
            let old = i32::from(slot.probability());
            let change = ((target - old) * i32::from(share) + (1 << 15)) >> 16;
            let count = (slot.count() + 1).min(Self::MAX_COUNT);
            *slot = Self(count << 12 | (old + change) as u16);
        }
    }
}

/// Weights with 13 fractional bits, or as many inputs.
#[derive(Debug, Clone, Copy)]
#[cfg_attr(test, derive(PartialEq))]
#[repr(align(64))]
struct Row<const N: usize>([i16; N]);

impl<const N: usize> Row<N> {
    const ONE: i32 = 1 << 13;

    /// Sum of all products.
    // Inlined into a loop over several networks, this would not be vectorized.
    #[inline(never)]
    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    fn dot(&self, other: &Self) -> i32 {
        let pairs = self.0.iter().zip(&other.0);
        pairs.map(|(a, b)| i32::from(*a) * i32::from(*b)).sum()
    }

    /// Adds `inputs` times `step / 2^17`.
    #[inline(never)]
    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    fn add(&mut self, inputs: &Self, step: i16) {
        for (weight, input) in self.0.iter_mut().zip(&inputs.0) {
            let change = ((i32::from(*input) * i32::from(step)) >> 16) as i16;
            *weight = weight.saturating_add((change + 1) >> 1);
        }
    }
}

/// One layer of weights, with as many alternatives as there are sets.
#[derive(Debug, Clone)]
#[cfg_attr(test, derive(PartialEq))]
struct Network<const N: usize> {
    sets: Table<Row<N>>,
    /// Copy of the active set.
    active: usize,
    probability: i32,
}

impl<const N: usize> Network<N> {
    /// Every weight is `1 / share` at first.
    fn new(sets: usize, share: i32) -> Self {
        Self {
            sets: Table::new(vec![Row([(Row::<N>::ONE / share) as i16; N]); sets]),
            active: 0,
            probability: ONE / 2,
        }
    }

    /// Weighted sum of `inputs`, as a logit.
    fn mix(&mut self, inputs: &Row<N>, set: usize, curves: &Curves) -> i16 {
        self.active = self.sets.change(set);
        let sum = inputs.dot(&self.sets.copies[self.active]);
        let logit = (sum / Row::<N>::ONE).clamp(-MAX_LOGIT, MAX_LOGIT);
        self.probability = curves.squash(logit);
        logit as i16
    }

    /// Moves the active weights toward a better prediction of `bit`.
    fn update(&mut self, inputs: &Row<N>, bit: u32, rate: i32) {
        let error = bit as i32 * ONE - self.probability;
        if error.abs() < MIN_ERROR {
            return;
        }
        let step = (error * rate) >> 8;
        let step = step.clamp(-i32::from(i16::MAX), i32::from(i16::MAX));
        self.sets.copies[self.active].add(inputs, step as i16);
    }
}

/// Corrects probabilities that turn out too high or too low in a context.
#[derive(Debug, Clone)]
#[cfg_attr(test, derive(PartialEq))]
struct Refiner {
    /// Corrected probabilities at evenly spaced logits.
    curves: Table<[u16; Self::POINTS]>,
    /// Copy of the active curve, and the point nearest to the last logit.
    active: (usize, usize),
}

impl Refiner {
    const POINTS: usize = 33;
    const SPACING: i32 = 176;
    const REACH: i32 = Self::SPACING * (Self::POINTS as i32 / 2);

    fn new(contexts: usize, curves: &Curves) -> Self {
        let identity = std::array::from_fn(|point| {
            curves.squash(point as i32 * Self::SPACING - Self::REACH) as u16
        });
        Self {
            curves: Table::new(vec![identity; contexts]),
            active: (0, 0),
        }
    }

    fn refine(&mut self, logit: i32, context: usize) -> i32 {
        let position = logit.clamp(-Self::REACH, Self::REACH - 1) + Self::REACH;
        let point = (position / Self::SPACING) as usize;
        let excess = position % Self::SPACING;
        let context = self.curves.change(context);
        self.active = (context, point + usize::from(2 * excess >= Self::SPACING));
        let curve = &self.curves.copies[context];
        let [low, high] = [point, point + 1].map(|at| i32::from(curve[at]));
        (low * (Self::SPACING - excess) + high * excess) / Self::SPACING
    }

    fn update(&mut self, bit: u32) {
        let (context, point) = self.active;
        let value = &mut self.curves.copies[context][point];
        let target = bit as i32 * (ONE - 1);
        *value = (i32::from(*value) + ((target - i32::from(*value)) >> 5)) as u16;
    }
}

/// Follows the most recent place where the same text occurred.
#[derive(Debug, Clone)]
#[cfg_attr(test, derive(PartialEq))]
struct Match {
    min_length: usize,
    /// End of the latest occurrence, by hash of the preceding text.
    recent: Table<[u32; Self::GROUP]>,
    /// Position of the predicted byte.
    position: usize,
    /// Bytes that agree, or zero if nothing is followed.
    length: usize,
    predicted: u8,
    /// Trust in the predicted bit by length and value.
    trust: Vec<Counter>,
    active: usize,
}

impl Match {
    /// Occurrences in one cache line.
    const GROUP: usize = 16;

    fn new(min_length: usize) -> Self {
        Self {
            min_length,
            recent: Table::new(vec![[0; Self::GROUP]; (1 << RECENT_BITS) / Self::GROUP]),
            position: 0,
            length: 0,
            predicted: 0,
            trust: [Counter(15_000 << 16), Counter(50_000 << 16)].repeat(64),
            active: 0,
        }
    }

    fn restore(&mut self, original: &Self) {
        self.recent.restore();
        self.trust.copy_from_slice(&original.trust);
        self.position = original.position;
        self.length = original.length;
        self.predicted = original.predicted;
        self.active = original.active;
    }

    /// Extends the match or looks for a new one after a byte was added to `text`.
    fn advance(&mut self, text: &[u8]) {
        if self.length > 0 {
            self.length += 1;
            self.position += 1;
        }
        let Some(start) = text.len().checked_sub(self.min_length) else {
            return;
        };
        let key = text[start..]
            .iter()
            .fold(0, |key, &byte| hash(key, u32::from(byte)));
        let place = (key >> (32 - RECENT_BITS)) as usize;
        let group = self.recent.change(place / Self::GROUP);
        let recent = &mut self.recent.copies[group][place % Self::GROUP];
        if self.length == 0 {
            self.position = *recent as usize;
            self.length = text[..self.position]
                .iter()
                .rev()
                .zip(text.iter().rev())
                .take(MAX_MATCH)
                .take_while(|(old, new)| old == new)
                .count();
        }
        *recent = text.len() as u32;
        self.predicted = text.get(self.position).copied().unwrap_or(0);
    }

    /// Writes the input for the next bit and returns the class of the match length.
    fn predict(&mut self, known_bits: u32, input: &mut i16, curves: &Curves) -> usize {
        if self.length == 0 {
            *input = 0;
            return 0;
        }
        let bit = usize::from(self.predicted >> (7 - known_bits) & 1);
        let class = match self.length {
            length @ ..16 => length,
            length => (length / 8 + 14).min(63),
        };
        self.active = 2 * class + bit;
        *input = curves.stretch(self.trust[self.active].probability() >> Curves::STRETCH_SHIFT);
        match class {
            ..9 => 1,
            9..16 => 2,
            16..25 => 3,
            _ => 4,
        }
    }

    fn update(&mut self, known_bits: u32, bit: u32) {
        if self.length == 0 {
            return;
        }
        self.trust[self.active].update(bit);
        if u32::from(self.predicted >> (7 - known_bits) & 1) != bit {
            self.length = 0;
        }
    }
}

fn hash(state: u32, value: u32) -> u32 {
    let mixed = (state.wrapping_mul(0x9e37_79b1) ^ value.wrapping_add(0x7f4a_7c15))
        .wrapping_mul(0x85eb_ca6b);
    mixed ^ mixed >> 15
}

/// Kind of a character, below 32.
fn class(byte: u8) -> u8 {
    match byte {
        b'0'..=b'9' => 1,
        b'a'..=b'z' => 2,
        b'A'..=b'Z' => 3,
        0xc0.. => 4,
        0x80.. => 5,
        b' ' => 6,
        b'\n' | b'\r' => 7,
        _ => 8 + byte % 24,
    }
}

/// The text so far and its structure around the current position.
#[derive(Debug, Clone, Default)]
#[cfg_attr(test, derive(PartialEq))]
struct Text {
    bytes: Vec<u8>,
    /// Where the current message starts. Contexts do not reach further back.
    start: usize,
    /// Hash of the letters since the last other character, without case.
    word: u32,
    /// The word before that.
    previous_word: u32,
    /// Hash of the current run of letters, digits, hyphens and underscores.
    token: u32,
    /// Last token before a colon, an equals sign or a quotation mark.
    key: u32,
    /// Last byte from 0xc3 on. Tells scripts apart, and texts with accents from those without.
    language: u32,
    /// Hash of the first two bytes of the line.
    line_kind: u32,
    /// Classes of the last characters, 5 bits each.
    shape: u32,
    line_start: usize,
    previous_line: usize,
}

impl Text {
    /// Forgets everything after the text of `original`.
    fn restore(&mut self, original: &Self) {
        let mut bytes = std::mem::take(&mut self.bytes);
        bytes.truncate(original.bytes.len());
        *self = Self { bytes, ..*original };
    }

    /// The byte `distance` positions back, starting at one.
    fn back(&self, distance: usize) -> u32 {
        self.bytes
            .len()
            .checked_sub(distance)
            .filter(|&index| index >= self.start)
            .map_or(0, |index| u32::from(self.bytes[index]))
    }

    /// Lets a new message follow.
    fn begin_message(&mut self) {
        let bytes = std::mem::take(&mut self.bytes);
        let start = bytes.len();
        *self = Self {
            bytes,
            start,
            line_start: start,
            previous_line: start,
            ..Self::default()
        };
    }

    fn push(&mut self, byte: u8) {
        if self.bytes.len() < self.line_start + 2 {
            self.line_kind = hash(self.line_kind, u32::from(byte));
        }
        self.bytes.push(byte);
        if byte.is_ascii_alphabetic() || byte >= 0x80 {
            self.word = hash(self.word, u32::from(byte.to_ascii_lowercase()));
        } else if self.word != 0 {
            self.previous_word = self.word;
            self.word = 0;
        }
        if byte.is_ascii_alphanumeric() || byte >= 0x80 || matches!(byte, b'_' | b'-') {
            self.token = hash(self.token, u32::from(byte));
        } else {
            if self.token != 0 && matches!(byte, b':' | b'=' | b'"') {
                self.key = self.token;
            }
            self.token = 0;
        }
        if byte >= 0xc3 {
            self.language = u32::from(byte);
        }
        self.shape = self.shape << 5 | u32::from(class(byte));
        if byte == b'\n' {
            self.previous_line = self.line_start;
            self.line_start = self.bytes.len();
            self.line_kind = 0;
        }
    }

    /// The byte in the previous line above the next one.
    fn above(&self) -> u32 {
        let index = self.previous_line + self.bytes.len() - self.line_start;
        if index < self.line_start {
            u32::from(self.bytes[index])
        } else {
            0
        }
    }

    /// Hashes of everything that selects a model for the next byte.
    fn contexts(&self) -> [u32; CONTEXTS] {
        let mut order = 0;
        let orders: [u32; 6] = std::array::from_fn(|index| {
            order = hash(order, self.back(index + 1) + 1);
            order
        });
        let last = self.back(1);
        let shape = self.shape & ((1 << 20) - 1);
        let mut contexts = [
            hash(self.line_kind, shape),
            hash(self.line_kind, last),
            orders[2],
            orders[3],
            orders[5],
            hash(self.word, last),
            hash(hash(self.word, self.previous_word), last),
            hash(self.language, self.word),
            hash(self.line_kind, self.above()),
            self.shape & ((1 << 30) - 1),
            hash(shape, last),
            hash(self.key, self.token),
            hash(last, self.above()),
            hash(self.language, orders[1]),
            0,
        ];
        for (number, context) in (1..).zip(&mut contexts) {
            *context = hash(*context, number);
        }
        contexts
    }
}

/// Predicts one bit after another, most significant first.
#[derive(Clone)]
#[cfg_attr(test, derive(Debug, PartialEq))]
pub(crate) struct Model {
    curves: &'static Curves,
    text: Text,
    contexts: [u32; CONTEXTS],
    /// Statistics of all contexts, found by hash.
    lines: Table<Line>,
    /// Line, among those that changed, and place in it of every context's family.
    places: [(u32, u8); CONTEXTS],
    /// Copies of these families, and the place of their active slots.
    families: [Family; CONTEXTS],
    member: usize,
    /// Copies of the active slots.
    slots: [Slot; LANES],
    /// How often a one follows each [kind](Slot::kind) of slot, for every context.
    outcomes: Box<[[u16; Slot::KINDS]; CONTEXTS]>,
    matches: [Match; MATCH_LENGTHS.len()],
    inputs: Row<INPUTS>,
    networks: [Network<INPUTS>; NETWORKS],
    opinions: Row<NETWORKS>,
    judge: Network<NETWORKS>,
    refiner: Refiner,
    /// Known bits of the current byte below a leading one.
    partial: u32,
    known_bits: u32,
    probability: u32,
    layer_rate: i32,
}

impl Model {
    /// Lends a model that knows the built-in text to `work`.
    pub(crate) fn with_primed<T>(work: impl FnOnce(&mut Self) -> T) -> T {
        static PRIMED: LazyLock<Model> = LazyLock::new(Model::primed);
        static SPARES: Mutex<Vec<Model>> = Mutex::new(Vec::new());
        let spare = SPARES.lock().ok().and_then(|mut spares| spares.pop());
        let mut model = spare.unwrap_or_else(|| PRIMED.lent());
        let result = work(&mut model);
        model.restore(&PRIMED);
        if let Ok(mut spares) = SPARES.lock()
            && spares.len() < MAX_SPARE_MODELS
        {
            spares.push(model);
        }
        result
    }

    fn primed() -> Self {
        let mut model = Model::new();
        let mut rest = PRIMER;
        while !rest.is_empty() {
            let end = rest
                .windows(SEPARATOR.len())
                .position(|part| part == SEPARATOR);
            let (message, others) = rest.split_at(end.unwrap_or(rest.len()));
            for byte in message.iter().chain(&[MESSAGE_END]) {
                for shift in (0..8).rev() {
                    model.update(u32::from(byte >> shift & 1));
                }
            }
            let others = others.strip_prefix(SEPARATOR).unwrap_or_default();
            if (others.len()..rest.len()).contains(&REHEARSAL_BYTES) {
                model.limit_statistics();
            }
            model.begin_message();
            rest = others;
        }
        model.limit_statistics();
        model.layer_rate = LAYER_RATE;
        model.freeze();
        model
    }

    /// A model that starts out with everything this one has learned.
    fn lent(&self) -> Self {
        let mut model = self.clone();
        model.restore(self);
        model
    }

    /// Lets a new message follow.
    fn begin_message(&mut self) {
        self.text.begin_message();
        self.contexts = self.text.contexts();
        for followed in &mut self.matches {
            followed.length = 0;
        }
        self.predict();
    }

    /// Lowers the confidence in everything learned so far.
    fn limit_statistics(&mut self) {
        let families = self.lines.copies.iter_mut().flat_map(|line| &mut line.0);
        for slot in families.flat_map(|family| &mut family.slots) {
            slot.0 -= slot.count().saturating_sub(PRIMED_COUNT) << 12;
        }
    }

    /// Makes the current state the one that [`lent`](Self::lent) models start from.
    fn freeze(&mut self) {
        self.lines.freeze();
        for followed in &mut self.matches {
            followed.recent.freeze();
        }
        for network in &mut self.networks {
            network.sets.freeze();
        }
        self.judge.sets.freeze();
        self.refiner.curves.freeze();
    }

    /// Forgets everything since this model was a copy of `original`, which is between messages.
    fn restore(&mut self, original: &Self) {
        self.text.restore(&original.text);
        self.contexts = original.contexts;
        self.lines.restore();
        self.outcomes.clone_from(&original.outcomes);
        for (followed, original) in self.matches.iter_mut().zip(&original.matches) {
            followed.restore(original);
        }
        for network in &mut self.networks {
            network.sets.restore();
        }
        self.judge.sets.restore();
        self.refiner.curves.restore();
        self.slots = original.slots;
        self.partial = original.partial;
        self.known_bits = original.known_bits;
        self.predict();
    }

    fn new() -> Self {
        let curves = &*CURVES;
        let outcomes = std::array::from_fn(|kind| (kind as u16 % 64) << 10 | 1 << 9);
        let text = Text::default();
        let mut model = Self {
            curves,
            contexts: text.contexts(),
            text,
            lines: Table::new(vec![Line([Family::EMPTY; Line::FAMILIES]); 1 << LINE_BITS]),
            places: [(0, 0); CONTEXTS],
            families: [Family::EMPTY; CONTEXTS],
            member: 0,
            slots: [Slot::EMPTY; LANES],
            outcomes: Box::new([outcomes; CONTEXTS]),
            matches: MATCH_LENGTHS.map(Match::new),
            inputs: Row([0; INPUTS]),
            networks: WEIGHT_SETS.map(|sets| Network::new(sets, 16)),
            opinions: Row([0; NETWORKS]),
            judge: Network::new(5 * 32, NETWORKS as i32),
            refiner: Refiner::new(1 << REFINER_BITS, curves),
            partial: 1,
            known_bits: 0,
            probability: 0,
            layer_rate: TRAINING_RATE,
        };
        model.predict();
        model
    }

    /// Probability that the next bit is a one, in units of `1 / 65536` and never zero.
    pub(crate) fn probability(&self) -> u32 {
        self.probability
    }

    /// Learns the next bit and predicts the one after it.
    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    pub(crate) fn update(&mut self, bit: u32) {
        for network in &mut self.networks {
            network.update(&self.inputs, bit, self.layer_rate);
        }
        self.judge.update(&self.opinions, bit, FINAL_RATE);
        self.refiner.update(bit);
        let target = bit as i32 * (ONE - 1);
        for (slot, outcomes) in self.slots.iter().zip(&mut *self.outcomes) {
            let outcome = &mut outcomes[slot.kind()];
            *outcome = (i32::from(*outcome) + ((target - i32::from(*outcome)) >> 6)) as u16;
        }
        Slot::update_all(&mut self.slots, bit);
        for (family, slot) in self.families.iter_mut().zip(&self.slots) {
            family.slots[self.member % Family::SLOTS] = *slot;
        }
        for followed in &mut self.matches {
            followed.update(self.known_bits, bit);
        }
        self.partial = self.partial << 1 | bit;
        self.known_bits += 1;
        if self.known_bits.is_multiple_of(Family::BITS) || self.known_bits == 8 {
            for (&(line, way), family) in self.places.iter().zip(&self.families) {
                let line = &mut self.lines.copies[line as usize];
                line.0[usize::from(way) % Line::FAMILIES] = *family;
            }
        }
        if self.known_bits == 8 {
            self.text.push(self.partial as u8);
            self.contexts = self.text.contexts();
            for followed in &mut self.matches {
                followed.advance(&self.text.bytes);
            }
            self.partial = 1;
            self.known_bits = 0;
        }
        self.predict();
    }

    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    fn predict(&mut self) {
        let curves = self.curves;
        let depth = self.known_bits % Family::BITS;
        // The first bit uses slot 0, the second 1 and 2, and the third 3 to 6.
        self.member = (1 << depth | self.partial as usize & ((1 << depth) - 1)) - 1;
        if depth == 0 {
            let places = self.places.iter_mut().zip(&mut self.families);
            for ((place, family), &context) in places.zip(&self.contexts) {
                let key = hash(context, self.partial);
                let line = key.wrapping_mul(0xd6e8_feb9) >> (32 - LINE_BITS);
                let line = self.lines.change(line as usize);
                let way = self.lines.copies[line].find(key as u16);
                *place = (line as u32, way as u8);
                *family = self.lines.copies[line].0[way];
            }
        }
        let (context_inputs, match_inputs) = self.inputs.0.split_at_mut(2 * CONTEXTS);
        for (slot, family) in self.slots.iter_mut().zip(&self.families) {
            *slot = family.slots[self.member % Family::SLOTS];
        }
        let slots = self.slots.iter().zip(&*self.outcomes);
        for ((slot, outcomes), inputs) in slots.zip(context_inputs.as_chunks_mut::<2>().0) {
            let outcome = outcomes[slot.kind()] >> Curves::STRETCH_SHIFT;
            *inputs = [slot.probability(), outcome].map(|share| curves.stretch(share));
        }
        let mut ordered = self.slots[..ORDERED_CONTEXTS].iter();
        let most_specific = ordered.rposition(|slot| slot.count() > 0).unwrap_or(0);
        let mut match_class = 0;
        for (followed, input) in self.matches.iter_mut().zip(match_inputs) {
            match_class = match_class.max(followed.predict(self.known_bits, input, curves));
        }

        let partial = self.partial as usize;
        let last = self.text.back(1) as usize;
        let [last_class, second_class] =
            [0, 5].map(|shift| (self.text.shape >> shift) as usize % 32);
        let sets = [
            match_class * ORDERED_CONTEXTS + most_specific,
            last_class * 8 + self.known_bits as usize,
            last_class * 32 + second_class,
            usize::from(match_class > 0) * 256 + partial,
        ];
        for ((network, set), opinion) in
            self.networks.iter_mut().zip(sets).zip(&mut self.opinions.0)
        {
            *opinion = network.mix(&self.inputs, set, curves);
        }
        let logit = self
            .judge
            .mix(&self.opinions, match_class * 32 + last_class, curves);
        let refined = self
            .refiner
            .refine(i32::from(logit), refined_context(last, partial));
        let probability = (self.judge.probability + refined) / 2;
        self.probability = probability.clamp(1, ONE - 1) as u32;
    }
}

/// Where to look up the correction for a last byte and a partial one.
fn refined_context(last: usize, partial: usize) -> usize {
    let key = ((last << 8 | partial) as u32).wrapping_mul(0x9e37_79b1);
    (key >> (32 - REFINER_BITS)) as usize
}

/// Statistics of one context for up to three successive bits.
#[derive(Debug, Clone, Copy)]
#[cfg_attr(test, derive(PartialEq))]
struct Family {
    /// Tells contexts with the same position apart.
    check: u16,
    slots: [Slot; Self::SLOTS],
}

impl Family {
    const BITS: u32 = 3;
    const SLOTS: usize = 7;
    const EMPTY: Self = Self {
        check: 0,
        slots: [Slot::EMPTY; Self::SLOTS],
    };
}

/// Families that share a cache line.
#[derive(Debug, Clone, Copy)]
#[cfg_attr(test, derive(PartialEq))]
#[repr(align(64))]
struct Line([Family; Self::FAMILIES]);

impl Line {
    const FAMILIES: usize = 4;

    /// Finds the family with this `check`, or replaces the least used one.
    fn find(&mut self, check: u16) -> usize {
        let hits = (0..Self::FAMILIES).fold(0_u32, |hits, way| {
            hits | u32::from(self.0[way].check == check) << way
        });
        if hits != 0 {
            return hits.trailing_zeros() as usize;
        }
        // Every sequence of bits starts with the first slot.
        let uses = |way: usize| usize::from(self.0[way].slots[0].count()) * Self::FAMILIES + way;
        let least = (1..Self::FAMILIES).fold(uses(0), |least, way| least.min(uses(way)));
        let way = least % Self::FAMILIES;
        self.0[way] = Family {
            check,
            ..Family::EMPTY
        };
        way
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(content: &str) -> Text {
        let mut text = Text::default();
        content.bytes().for_each(|byte| text.push(byte));
        text
    }

    /// Learns `text` and returns its cost in bits.
    fn cost(model: &mut Model, text: &[u8]) -> f64 {
        let bits = text
            .iter()
            .flat_map(|byte| (0..8).rev().map(move |shift| u32::from(byte >> shift & 1)));
        bits.map(|bit| {
            let ones = f64::from(model.probability()) / f64::from(ONE);
            model.update(bit);
            -(if bit == 1 { ones } else { 1.0 - ones }).log2()
        })
        .sum()
    }

    #[test]
    fn curves_are_inverse_and_symmetric() {
        let curves = &*CURVES;
        assert_eq!(curves.squash(0), ONE / 2);
        // 1 / (1 + 1 / e) and 1 / (1 + e^5) in units of 1 / 65536.
        assert!((curves.squash(UNIT) - 47_911).abs() <= 2);
        assert!((curves.squash(-5 * UNIT) - 439).abs() <= 2);
        for logit in -MAX_LOGIT..=MAX_LOGIT {
            let probability = curves.squash(logit);
            assert!((1..ONE).contains(&probability));
            assert_eq!(probability + curves.squash(-logit), ONE);
            let input = i32::from(curves.stretch((probability >> Curves::STRETCH_SHIFT) as u16));
            let restored = curves.squash(input);
            // Half a range and one step of the logit where the curve is steepest.
            assert!(
                input.abs() == MAX_INPUT || (restored - probability).abs() <= 8 + ONE / 4 / UNIT
            );
        }
    }

    #[test]
    fn counters_approach_the_share_of_ones() {
        let mut counter = Counter::default();
        for index in 0..4000 {
            counter.update(u32::from(index % 4 == 0));
        }
        assert!((i32::from(counter.probability()) - ONE / 4).abs() < ONE / 100);
        assert_eq!(counter.count(), TRUST_MEMORY);
        for _ in 0..5000 {
            counter.update(1);
        }
        assert!(i32::from(counter.probability()) > ONE * 99 / 100);
    }

    #[test]
    fn slots_learn_a_probability_without_overflow() {
        let mut slots = [Slot::EMPTY; LANES];
        assert_eq!(slots[0].count(), 0);
        let mut last = slots[0];
        for _ in 0..200 {
            Slot::update_all(&mut slots, 1);
            assert!(
                slots[3].probability() >= last.probability()
                    && slots.iter().all(|slot| *slot == slots[0])
            );
            last = slots[3];
        }
        assert!(last.probability() > 4000 && last.count() == Slot::MAX_COUNT);
        assert!(last.kind() == Slot::KINDS - 1);
        for _ in 0..200 {
            Slot::update_all(&mut slots, 0);
            assert!(slots[3].probability() <= last.probability());
            last = slots[3];
        }
        assert!(last.probability() < 96);
    }

    #[test]
    fn families_keep_apart_contexts_with_the_same_place() {
        let mut line = Line([Family::EMPTY; Line::FAMILIES]);
        for check in 1..=Line::FAMILIES as u16 {
            let way = line.find(check);
            let mut slots = [line.0[way].slots[0]; LANES];
            (0..check % 4).for_each(|_| Slot::update_all(&mut slots, 1));
            line.0[way].slots[0] = slots[0];
        }
        let ways = [1, 2, 3, 4].map(|check| line.find(check));
        assert_eq!(line.0[ways[2]].slots[0].count(), 3);
        // The least used one makes room.
        assert_eq!(line.find(5), ways[3]);
        assert_eq!(
            line.0[ways[3]],
            Family {
                check: 5,
                ..Family::EMPTY
            }
        );
        assert_eq!([1, 2, 3].map(|check| line.find(check)), ways[..3]);
    }

    #[test]
    fn tables_copy_what_changes_and_return_to_the_original() {
        let mut table = Table::new((0..100).collect::<Vec<_>>());
        let place = table.change(7);
        table.copies[place] = 70;
        table.freeze();
        table.restore();
        let mut other = table.clone();
        for _ in 0..2 {
            for (index, expected) in [(7, 70), (9, 9), (7, 71)] {
                let place = other.change(index);
                assert_eq!(other.copies[place], expected);
                other.copies[place] += 1;
            }
            assert_eq!(other.copies.len(), 2);
            other.restore();
            assert_eq!(other, table);
        }
    }

    #[test]
    fn rows_saturate_and_round() {
        let mut weights = Row([i16::MAX, 0, 0, i16::MIN]);
        weights.add(&Row([2047, 2047, -100, -2047]), i16::MAX);
        assert_eq!(weights, Row([i16::MAX, 512, -25, i16::MIN]));
        let largest = Row([MAX_INPUT as i16; INPUTS]);
        let sum = largest.dot(&Row([i16::MIN; INPUTS]));
        assert_eq!(
            i64::from(sum),
            INPUTS as i64 * i64::from(MAX_INPUT) * -32768
        );
    }

    #[test]
    fn networks_learn_which_input_is_right() {
        let curves = &*CURVES;
        let mut network = Network::<2>::new(1, i32::MAX);
        const RIGHT: i16 = 2 * UNIT as i16;
        for index in 0..2000 {
            let bit = index % 2;
            let inputs = Row([if bit == 1 { RIGHT } else { -RIGHT }, UNIT as i16]);
            network.mix(&inputs, 0, curves);
            network.update(&inputs, bit, LAYER_RATE);
        }
        assert!(network.mix(&Row([RIGHT, UNIT as i16]), 0, curves) > RIGHT);
        assert!(network.mix(&Row([-RIGHT, UNIT as i16]), 0, curves) < -RIGHT);
    }

    #[test]
    fn refiners_start_neutral_and_learn() {
        let curves = &*CURVES;
        let mut refiner = Refiner::new(2, curves);
        for logit in [-2000, -176, 0, 352] {
            assert!((refiner.refine(logit, 1) - curves.squash(logit)).abs() < ONE / 100);
        }
        for _ in 0..200 {
            refiner.refine(0, 1);
            refiner.update(1);
        }
        assert!(refiner.refine(0, 1) > ONE * 9 / 10);
        assert_eq!(refiner.refine(0, 0), ONE / 2);
    }

    #[test]
    fn matches_follow_repeated_text() {
        let mut followed = Match::new(3);
        let content = b"red green red gr";
        for end in 1..=content.len() {
            followed.advance(&content[..end]);
        }
        assert_eq!((followed.length, followed.predicted), (6, b'e'));
        followed.predict(0, &mut 0, &CURVES);
        followed.update(0, 1);
        assert_eq!(followed.length, 0);
    }

    #[test]
    fn text_structure_is_tracked() {
        let table = text("ab;cde\nx;yz");
        assert_eq!(table.above(), u32::from(b'd'));
        assert_eq!(table.line_kind, text("x;").line_kind);
        assert_ne!(table.line_kind, text("ab").line_kind);
        let pair = text("\"size\": 1");
        assert_eq!(pair.key, text("size:").key);
        assert_ne!(pair.key, 0);
        assert_eq!(text("The cat").word, text("a CAT").word);
        assert_eq!(text("x cat ").previous_word, text("cat").word);
        assert_eq!(text("a7Z").shape, text("b1Q").shape);
        assert_eq!(text("für uns").language, 0xc3);
    }

    #[test]
    fn new_messages_do_not_look_back() {
        let mut second = text("one: two\nthree");
        second.begin_message();
        assert_eq!(second.contexts(), Text::default().contexts());
        second.push(b'x');
        assert_eq!([1, 2].map(|distance| second.back(distance)), [0x78, 0]);
        assert_eq!(second.contexts(), text("x").contexts());
    }

    #[test]
    fn training_and_repetition_make_text_cheap() {
        let sentence = b"The museum is closed on Mondays and on public holidays.";
        let mut untrained = Model::new();
        let mut trained = Model::primed().lent();
        let first = cost(&mut trained, sentence);
        assert!(first < 0.5 * cost(&mut untrained, sentence));
        assert!(first < 2.5 * sentence.len() as f64);
        let second = cost(&mut trained, sentence);
        assert!(second < 0.4 * first, "{second} and {first} bits");
    }

    #[test]
    fn models_lent_at_the_same_time_agree() {
        let message = b"Two readers, one message: 4711. ".repeat(20);
        let lend =
            || Model::with_primed(|model| [&message[..], b"next"].map(|part| cost(model, part)));
        let expected = lend();
        std::thread::scope(|scope| {
            let others = [(); 6].map(|()| scope.spawn(|| [lend(), lend()]));
            for other in others {
                assert_eq!(other.join().expect("no panic"), [expected; 2]);
            }
        });
    }

    #[test]
    fn models_forget_messages() {
        let original = Model::primed();
        let unused = original.lent();
        let mut model = original.lent();
        cost(
            &mut model,
            b"{\"key\": 12, \"other key\": 34}\n\x00\xff 12, 12",
        );
        // In the middle of a byte.
        (0..3).for_each(|_| model.update(1));
        assert!(model != unused);
        model.restore(&original);
        assert!(model == unused);
    }
}
