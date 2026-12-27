//! Error correction: one quasi-cyclic repeat-accumulate LDPC codeword per color code.
//!
//! The whole message is a single codeword, so every square carries evidence for every
//! byte and local damage is averaged over the full color code. The code is an array of
//! `lift x lift` circulants with 48 columns, or more at the lowest rates. Information
//! columns are irregular; parity columns form one long accumulator, which makes encoding
//! linear-time.
//!
//! The evidence itself improves while the code is being decoded: every bit that becomes
//! known helps to undo the blur around it. So the graph is shaped for an early start rather
//! than for a channel of fixed quality. Many checks are light and all of them share one
//! column, which lets part of the codeword settle while the photo still looks poor.
//!
//! Such a chain of parity bits wastes evidence at the lowest rates, because most of its checks
//! hold no information bit at all. There, a small and dense code of the same kind carries the
//! message, and every other bit of the color code shows the sum of a few of its bits. Each sum is
//! one more parity check, so the decoder treats both alike.
//!
//! Nothing is stored in tables: encoder and decoder rebuild the same graph from
//! `(info_columns, lift)` with integer arithmetic only, so a message can fill a color code of
//! any size exactly.

use std::ops::Range;

use crate::hash::mix;

/// Block columns of every code without sums; the code rate is `info_columns / BLOCK_COLUMNS`.
pub(crate) const BLOCK_COLUMNS: usize = 48;
/// Fewest information columns of a code without sums.
pub(crate) const MIN_PLAIN_COLUMNS: usize = 12;

/// Information columns of the dense code inside a code with sums.
const CORE_COLUMNS: usize = 32;
/// One in this many sums has [`HEAVY_SUM`] terms, the others have [`LIGHT_SUM`].
const HEAVY_SUM_PERIOD: usize = 5;
const LIGHT_SUM: usize = 2;
const HEAVY_SUM: usize = 4;
/// One in this many terms is a parity bit, the others are information bits.
const PARITY_TERM_PERIOD: u64 = 10;

/// Blocks of lanes processed together; keeps one row's scratch inside the L1 cache.
const CHUNK: usize = 32;
/// Circulant shifts examined per edge when avoiding short cycles.
const SHIFT_CANDIDATES: usize = 512;
/// Row weights are planned in this fraction of an edge.
const WEIGHT_UNITS: usize = 16;
/// Percentage of the rows that share the lightest planned weight.
const LIGHT_ROWS: usize = 30;
/// Percentage of the information columns with four or more checks, besides the first.
const HEAVY_COLUMNS: usize = 45;
/// Percentage of the rows that hold the second column. The first one is in every row.
const SECOND_COLUMN: usize = 40;

/// One nonzero circulant: check `z` touches bit `(z + shift) % lift` of `column`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Edge {
    column: usize,
    shift: usize,
}

/// How the information columns are spread over the checks of one code.
///
/// The numbers maximize the predicted decoding threshold over a fixed-quality channel and
/// over evidence that improves as measured on photos with two and eight-color palettes.
#[derive(Debug, Clone, Copy)]
struct Shape {
    /// Percentage of information columns with two checks.
    twos: usize,
    /// Planned weight of the light rows relative to the mean, in [`WEIGHT_UNITS`].
    light_weight: usize,
}

impl Shape {
    fn new(info_columns: usize) -> Self {
        // The lowest rates are picked for damage, where the evidence hardly improves.
        if info_columns < 18 {
            Self {
                twos: 30,
                light_weight: 12,
            }
        } else {
            Self {
                twos: 40,
                light_weight: 10,
            }
        }
    }

    /// Checks per information column, in falling order.
    fn degrees(self, info_columns: usize) -> Vec<usize> {
        let rows = BLOCK_COLUMNS - info_columns;
        let twos = self.twos * info_columns / 100;
        let heavy = HEAVY_COLUMNS * info_columns / 100;
        let mut degrees = vec![3; info_columns];
        degrees[..=heavy].fill(4);
        degrees[0] = rows;
        degrees[1] = (SECOND_COLUMN * rows / 100).max(4);
        degrees[info_columns - twos..].fill(2);
        degrees
    }

    /// Planned information edges of every row, in [`WEIGHT_UNITS`]: equally light rows
    /// followed by a linear ramp, shuffled so that heavy rows are apart in the chain.
    fn row_weights(self, rows: usize, edges: usize) -> Vec<usize> {
        let mut ranks = (0..rows).collect::<Vec<_>>();
        ranks.sort_unstable_by_key(|&row| mix(&[row as u64, 0x15]));
        let ramp = 100 - LIGHT_ROWS;
        let light = self.light_weight * edges / rows;
        let rest = (WEIGHT_UNITS - self.light_weight) * edges / rows;
        ranks
            .into_iter()
            .map(|rank| {
                let above = ((2 * rank + 1) * 50 / rows).saturating_sub(LIGHT_ROWS);
                light + rest * 200 * above / (ramp * ramp)
            })
            .collect()
    }
}

/// A rate- and length-specific code graph.
#[derive(Debug, Clone)]
pub(crate) struct LdpcCode {
    lift: usize,
    info_columns: usize,
    /// Edges of each block row. Parity edges come last, and the first row's final
    /// edge closes the accumulator chain (absent for lane 0, where the chain starts).
    /// After the rows of the accumulator come those of the sums, whose last edge is the sum.
    rows: Vec<Vec<Edge>>,
}

/// Fewest information columns of a code with this circulant size. With fewer, the dense code
/// inside has too few lanes to avoid short cycles.
pub(crate) fn least_info_columns(lift: usize) -> usize {
    const MIN_LANES: usize = 4;
    (MIN_LANES * CORE_COLUMNS)
        .div_ceil(lift)
        .min(MIN_PLAIN_COLUMNS)
}

/// Information columns and circulant size of the code that [`LdpcCode::new`] builds.
fn dense_size(info_columns: usize, lift: usize) -> (usize, usize) {
    if info_columns < MIN_PLAIN_COLUMNS {
        (CORE_COLUMNS, lift * info_columns / CORE_COLUMNS)
    } else {
        (info_columns, lift)
    }
}

/// Information bits of the code that [`LdpcCode::new`] builds.
pub(crate) fn info_bits(info_columns: usize, lift: usize) -> usize {
    let (info_columns, lift) = dense_size(info_columns, lift);
    info_columns * lift
}

impl LdpcCode {
    /// Builds the LDPC code for a color code with room for 48 block columns of `lift` bits, of
    /// which `info_columns` carry data.
    pub(crate) fn new(info_columns: usize, lift: usize) -> Self {
        let room = BLOCK_COLUMNS * lift;
        let (info_columns, lift) = dense_size(info_columns, lift);
        let mut code = Self::dense(info_columns, lift);
        let sums = room / lift - BLOCK_COLUMNS;
        code.rows.extend(sums_of_columns(info_columns, lift, sums));
        code
    }

    /// Builds a code without sums.
    fn dense(info_columns: usize, lift: usize) -> Self {
        let row_count = BLOCK_COLUMNS - info_columns;
        // Parity first, so information shifts are chosen against the finished chain.
        let mut rows = vec![Vec::new(); row_count];
        for (row, edges) in rows.iter_mut().enumerate() {
            let (previous, shift) = if row == 0 {
                (row_count - 1, lift - 1)
            } else {
                (row - 1, 0)
            };
            edges.push(Edge {
                column: info_columns + row,
                shift: 0,
            });
            edges.push(Edge {
                column: info_columns + previous,
                shift,
            });
        }
        let shape = Shape::new(info_columns);
        let degrees = shape.degrees(info_columns);
        let weights = shape.row_weights(row_count, degrees.iter().sum());
        let mut shifts = Shifts::new(&rows);
        let mut cost = vec![0_u32; lift];
        let mut chain = Chain {
            rows: row_count,
            lift,
            ties: Vec::new(),
        };
        for (column, degree) in degrees.into_iter().enumerate() {
            // Rows furthest below their planned weight first; the hash breaks ties.
            let mut order = (0..row_count).collect::<Vec<_>>();
            order.sort_unstable_by_key(|&row| {
                let surplus = (rows[row].len() * WEIGHT_UNITS) as isize - weights[row] as isize;
                (surplus, mix(&[column as u64, row as u64, 0x10]))
            });
            let mut placed: Vec<(usize, usize)> = Vec::with_capacity(degree);
            for &row in &order[..degree] {
                count_cycles(&rows, &shifts, &placed, row, &mut cost);
                if let (2, &[first]) = (degree, &placed[..]) {
                    chain.avoid_light_loops(first, row, &mut cost);
                }
                let start = shift_from(&[column as u64, row as u64, 0x20], lift);
                let shift = (0..lift.min(SHIFT_CANDIDATES))
                    .map(|step| (start + step) % lift)
                    .min_by_key(|&shift| cost[shift])
                    .unwrap_or(0);
                placed.push((row, shift));
                let edge = Edge { column, shift };
                rows[row].push(edge);
                shifts.add(row, edge);
            }
            if let [first, second] = placed[..] {
                chain.ties.push([first, second].map(|end| chain.place(end)));
            }
        }
        // Keep the chain-closing edge last in the first row for the decoder.
        for edges in &mut rows {
            edges.rotate_left(2);
        }
        Self {
            lift,
            info_columns,
            rows,
        }
    }

    /// Number of information bits.
    pub(crate) fn info_bits(&self) -> usize {
        self.info_columns * self.lift
    }

    /// Number of transmitted bits.
    pub(crate) fn code_bits(&self) -> usize {
        (self.info_columns + self.rows.len()) * self.lift
    }

    /// Number of parity checks.
    pub(crate) fn checks(&self) -> usize {
        self.rows.len() * self.lift
    }

    /// Rows of the accumulator.
    fn chain_rows(&self) -> &[Vec<Edge>] {
        &self.rows[..BLOCK_COLUMNS - self.info_columns]
    }

    /// Place in the accumulator chain of parity bit `index`.
    pub(crate) fn chain_position(&self, index: usize) -> usize {
        index % self.lift * self.chain_rows().len() + index / self.lift
    }

    /// Information bits whose sum is the difference between the parity bit at `position` in
    /// the chain and the one before it.
    pub(crate) fn check_inputs(&self, position: usize) -> impl Iterator<Item = usize> {
        let count = self.chain_rows().len();
        let (lane, row) = (position / count, position % count);
        self.rows[row]
            .iter()
            .filter(|edge| edge.column < self.info_columns)
            .map(move |edge| edge.column * self.lift + (lane + edge.shift) % self.lift)
    }

    /// Appends parity to `info`, bits packed into bytes, least significant first. Bits that are
    /// missing at the end are zero.
    pub(crate) fn encode(&self, info: &[u8]) -> Codeword {
        let lift = self.lift;
        let count = lift.div_ceil(64);
        // Every column holds its bits twice, so that a turned one is a plain stretch of them.
        let stride = 2 * count;
        let mut columns = vec![0_u64; stride * self.code_bits() / lift];
        let info = words(info, self.info_bits().div_ceil(64) + 1);
        for (index, column) in columns
            .chunks_exact_mut(stride)
            .take(self.info_columns)
            .enumerate()
        {
            add_stretch(&mut column[..count], &info, index * lift);
            repeat(column, lift);
        }
        let add_edges = |sum: &mut [u64], columns: &[u64], edges: &[Edge]| {
            for edge in edges {
                add_stretch(sum, &columns[edge.column * stride..][..stride], edge.shift);
            }
        };
        let (chain, sums) = self.rows.split_at(self.chain_rows().len());
        // The accumulator visits every block row of one lane before the next lane. These are
        // its values if every lane started at zero.
        let (info, parity) = columns.split_at_mut(self.info_columns * stride);
        let mut total = vec![0_u64; count];
        for (edges, parity) in chain.iter().zip(parity.chunks_exact_mut(stride)) {
            let inputs = edges.partition_point(|edge| edge.column < self.info_columns);
            add_edges(&mut total, info, &edges[..inputs]);
            parity[..count].copy_from_slice(&total);
        }
        sum_before(&mut total);
        for parity in parity.chunks_exact_mut(stride).take(chain.len()) {
            for (parity, start) in parity.iter_mut().zip(&total) {
                *parity ^= start;
            }
            repeat(parity, lift);
        }
        let (dense, rest) = columns.split_at_mut(BLOCK_COLUMNS * stride);
        for (edges, sum) in sums.iter().zip(rest.chunks_exact_mut(stride)) {
            add_edges(&mut sum[..count], dense, &edges[..edges.len() - 1]);
        }
        Codeword { lift, columns }
    }

    /// How clearly the parity checks agree with the `certainties` of all bits, each the
    /// [`certainty`](crate::linear::certainty) that the bit is zero, in standard deviations.
    /// Evidence for unrelated bits scores around zero, even if it is overconfident.
    pub(crate) fn agreement(&self, certainties: &[f32]) -> f32 {
        let (mut sum, mut power) = (0.0_f32, 0.0_f32);
        self.fold_checks(
            certainties,
            1.0,
            |product, value| product * value,
            |products| {
                for product in products {
                    sum += product;
                    power += product * product;
                }
                true
            },
        );
        sum / power.sqrt().max(f32::MIN_POSITIVE)
    }

    /// Combines the values of the bits in every check, and hands the results of each block row
    /// to `finish` until that returns false.
    fn fold_checks<T: Copy, V: Copy>(
        &self,
        values: &[V],
        start: T,
        combine: impl Fn(T, V) -> T,
        mut finish: impl FnMut(&[T]) -> bool,
    ) {
        let lift = self.lift;
        let mut results = vec![start; lift];
        for (row, edges) in self.rows.iter().enumerate() {
            results.fill(start);
            for (index, edge) in edges.iter().enumerate() {
                let first = results[0];
                let (wrapped, direct) = values[edge.column * lift..][..lift].split_at(edge.shift);
                let (head, tail) = results.split_at_mut(direct.len());
                for (results, values) in [(head, direct), (tail, wrapped)] {
                    for (result, &value) in results.iter_mut().zip(values) {
                        *result = combine(*result, value);
                    }
                }
                if is_chain_start(row, index, edges) {
                    results[0] = first;
                }
            }
            if !finish(&results) {
                return;
            }
        }
    }
}

/// Whether edge `index` of a block row closes the accumulator chain. The first check has no
/// such predecessor.
fn is_chain_start(row: usize, index: usize, edges: &[Edge]) -> bool {
    row == 0 && index + 1 == edges.len()
}

/// Shift of the edge in every row and column, or `None` where there is none.
struct Shifts(Vec<[Option<usize>; BLOCK_COLUMNS]>);

impl Shifts {
    fn new(rows: &[Vec<Edge>]) -> Self {
        let mut shifts = Self(vec![[None; BLOCK_COLUMNS]; rows.len()]);
        for (row, edges) in rows.iter().enumerate() {
            edges.iter().for_each(|&edge| shifts.add(row, edge));
        }
        shifts
    }

    fn add(&mut self, row: usize, edge: Edge) {
        self.0[row][edge.column] = Some(edge.shift);
    }
}

/// Counts the short cycles that each shift of a new edge in `row` would close.
///
/// Two columns meeting in two rows close a 4-cycle when their shifts agree; three
/// columns across three rows can close a 6-cycle. Both weaken iterative decoding.
fn count_cycles(
    rows: &[Vec<Edge>],
    shifts: &Shifts,
    placed: &[(usize, usize)],
    row: usize,
    cost: &mut [u32],
) {
    const FOUR_CYCLE: u32 = 1 << 16;
    let lift = cost.len();
    let wrap = |shift: usize| if shift < lift { shift } else { shift - lift };
    cost.fill(0);
    for &(other_row, other_shift) in placed {
        for near in &rows[row] {
            for (middle_row, middle_edges) in rows.iter().enumerate() {
                if middle_row == row {
                    continue;
                }
                let Some(near_far) = shifts.0[middle_row][near.column] else {
                    continue;
                };
                let first_leg = wrap(other_shift + wrap(near.shift + lift - near_far));
                if middle_row == other_row {
                    cost[first_leg] += FOUR_CYCLE;
                    continue;
                }
                for far in middle_edges.iter().filter(|e| e.column != near.column) {
                    if let Some(far_end) = shifts.0[other_row][far.column] {
                        let second_leg = wrap(far.shift + lift - far_end);
                        cost[wrap(first_leg + second_leg)] += 1;
                    }
                }
            }
        }
    }
}

/// A chain of parity bits with the columns that tie two of its places together.
struct Chain {
    rows: usize,
    lift: usize,
    /// Both ends of every column with two checks, as places in the chain for its bit in lane 0.
    ties: Vec<[usize; 2]>,
}

impl Chain {
    fn len(&self) -> usize {
        self.rows * self.lift
    }

    fn place(&self, (row, shift): (usize, usize)) -> usize {
        (self.lift - shift) % self.lift * self.rows + row
    }

    /// Shortest ways along the chain from `place` to some lane of `row`, one in each direction,
    /// as the place reached and the parity bits passed.
    fn walks(&self, place: usize, row: usize) -> [(usize, usize); 2] {
        let ahead = (row + self.rows - place % self.rows) % self.rows;
        let back = self.rows - ahead;
        [
            ((place + ahead) % self.len(), ahead),
            ((place + self.len() - back) % self.len(), back),
        ]
    }

    /// Raises the cost of shifts in `row` with which a column whose other check is `first`
    /// completes a light codeword.
    ///
    /// Such a column ties together two places of the chain. If a few ties and the short chain
    /// pieces between their ends form a loop, they are a codeword.
    fn avoid_light_loops(&self, first: (usize, usize), row: usize, cost: &mut [u32]) {
        /// Weight from which on a codeword is harmless.
        const HARMLESS: usize = 24;
        /// Most columns in a loop, and most bits of a column that closes one by itself.
        const TIES: usize = 3;
        let mut raise = |place: usize, weight: usize| {
            if weight < HARMLESS {
                let shift = (self.lift - place / self.rows) % self.lift;
                cost[shift] = cost[shift].saturating_add(1 << (HARMLESS - weight));
            }
        };
        let start = self.place(first);
        for (place, length) in self.walks(start, row) {
            for (bits, turns) in (2..=TIES).flat_map(|bits| (1..bits).map(move |turn| (bits, turn)))
            {
                let lanes = self.lift * turns;
                // Bits of the column that do not divide the ring evenly need another lane.
                let rest = lanes % bits;
                for (lanes, rest) in [
                    (lanes / bits, rest),
                    (lanes.div_ceil(bits), (bits - rest) % bits),
                ] {
                    let place = (place + lanes * self.rows) % self.len();
                    raise(place, bits * (1 + length) + rest * self.rows);
                }
            }
        }
        let mut reached = vec![(start, 1)];
        for _ in 0..TIES {
            for &(place, weight) in &reached {
                for (end, length) in self.walks(place, row) {
                    raise(end, weight + length);
                }
            }
            reached = reached
                .iter()
                .flat_map(|&reached| self.ties.iter().map(move |tie| (reached, tie)))
                .flat_map(|(reached, &[a, b])| [(reached, a, b), (reached, b, a)])
                .flat_map(|((place, weight), near, far)| {
                    self.walks(place, near % self.rows).map(|(end, length)| {
                        let far = (end + far + self.len() - near) % self.len();
                        (far, weight + length + 1)
                    })
                })
                .filter(|&(_, weight)| weight < HARMLESS)
                .collect();
        }
    }
}

/// Rows of `count` sums over the columns of a dense code. All information bits are in almost
/// equally many of them, and so are all parity bits.
fn sums_of_columns(
    info_columns: usize,
    lift: usize,
    count: usize,
) -> impl Iterator<Item = Vec<Edge>> {
    let mut terms = 0;
    let mut info = shuffled(0..info_columns);
    let mut parity = shuffled(info_columns..BLOCK_COLUMNS);
    (0..count).map(move |row| {
        let weight = if row % HEAVY_SUM_PERIOD == 0 {
            HEAVY_SUM
        } else {
            LIGHT_SUM
        };
        let mut edges = Vec::with_capacity(weight + 1);
        while edges.len() < weight {
            let is_parity = terms % PARITY_TERM_PERIOD == 0;
            let next = if is_parity {
                parity.next()
            } else {
                info.next()
            };
            let column = next.expect("the orders are endless");
            let shift = shift_from(&[terms, 0x40], lift);
            terms += 1;
            // One order may end with a column that the next one starts with.
            if edges.iter().all(|edge: &Edge| edge.column != column) {
                edges.push(Edge { column, shift });
            }
        }
        edges.push(Edge {
            column: BLOCK_COLUMNS + row,
            shift: 0,
        });
        edges
    })
}

/// A shift below `lift` that looks random and is the same on every platform.
fn shift_from(key: &[u64], lift: usize) -> usize {
    (mix(key) % lift as u64) as usize
}

/// Visits all `numbers` in a new order each time, endlessly.
fn shuffled(numbers: Range<usize>) -> impl Iterator<Item = usize> {
    (0_u64..).flat_map(move |turn| {
        let mut order = numbers.clone().collect::<Vec<_>>();
        order.sort_by_cached_key(|&number| mix(&[turn, (number - numbers.start) as u64, 0x41]));
        order
    })
}

/// The bits of a color code in block columns of `lift` bits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Codeword {
    lift: usize,
    /// Twice as many words per column as its bits need. Only the first `lift` bits count.
    columns: Vec<u64>,
}

impl Codeword {
    /// Bits per column.
    pub(crate) fn lift(&self) -> usize {
        self.lift
    }

    /// Words with the bits of each column, least significant first. Those after the last bit
    /// have any value.
    pub(crate) fn columns(&self) -> impl Iterator<Item = &[u64]> {
        let count = self.lift.div_ceil(64);
        self.columns
            .chunks_exact(2 * count)
            .map(move |column| &column[..count])
    }

    /// One bit per byte.
    #[cfg(test)]
    pub(crate) fn to_bits(&self) -> Vec<u8> {
        self.columns()
            .flat_map(|column| (0..self.lift).map(|bit| (column[bit / 64] >> (bit % 64)) as u8 & 1))
            .collect()
    }
}

/// Packs `bytes` into `count` words and fills up with zeros.
fn words(bytes: &[u8], count: usize) -> Vec<u64> {
    let mut words = vec![0; count];
    for (word, bytes) in words.iter_mut().zip(bytes.chunks(8)) {
        let mut padded = [0; 8];
        padded[..bytes.len()].copy_from_slice(bytes);
        *word = u64::from_le_bytes(padded);
    }
    words
}

/// Adds the bits of `bits` from `start` on to `sum`. One more word must follow them.
fn add_stretch(sum: &mut [u64], bits: &[u64], start: usize) {
    let bits = &bits[start / 64..][..=sum.len()];
    let shift = start % 64;
    for ((sum, low), high) in sum.iter_mut().zip(bits).zip(&bits[1..]) {
        *sum ^= low >> shift | high << 1 << (63 - shift);
    }
}

/// Repeats the first `lift` bits of a `column` after themselves and drops what was there.
fn repeat(column: &mut [u64], lift: usize) {
    let count = column.len() / 2;
    let (skipped, shift) = (lift / 64, lift % 64);
    if shift != 0 {
        column[count - 1] &= (1 << shift) - 1;
    }
    column[count..].fill(0);
    // From the end, so that no word is overwritten before it is read.
    for index in (0..count).rev() {
        let word = column[index];
        column[skipped + index] |= word << shift;
        if shift != 0
            && let Some(next) = column.get_mut(skipped + index + 1)
        {
            *next |= word >> (64 - shift);
        }
    }
}

/// Replaces every bit by the sum of all bits before it.
fn sum_before(bits: &mut [u64]) {
    let mut carry = 0_u64;
    for word in bits {
        let within = [1, 2, 4, 8, 16, 32]
            .iter()
            .fold(*word, |sums, shift| sums ^ sums << shift);
        let sums = within ^ carry;
        *word = sums << 1 | carry & 1;
        carry = (sums >> 63).wrapping_neg();
    }
}

/// A log-likelihood ratio in units of `1 / UNIT` nats. The sign bit is the decoded bit.
type Llr = i16;
/// Lanes that share a vector register. Loops over whole blocks need no scalar rest.
const LANES: usize = 8;
type Block = [Llr; LANES];

/// Units per nat. With this number, [`surplus`] needs no factor.
const UNIT: f32 = 116.0;
/// Largest evidence for a bit from outside the code. Must exceed everything that a reader
/// subtracts from the result again, or opinions would change their sign.
const MAX_CHANNEL: Llr = 31 * UNIT as Llr;
/// Largest message from a check to a bit, unless the bit is in very many checks.
const MAX_MESSAGE: Llr = 13 * UNIT as Llr;
/// Bound for the evidence and all messages of a bit together. Sums stay exact below it.
const MAX_SUM: Llr = 31_000;
/// A bit that is known for certain.
const CERTAIN_ZERO: Llr = 32_000;

/// `ln(1 + e^-x)` for `x >= 0`, with an error below 0.02 nats.
///
/// This is `(1 - x / 5.54)^4 ln 2`, which has the right value and slope at zero.
#[inline(always)]
fn surplus(x: Llr) -> Llr {
    /// Where the function reaches zero.
    const REACH: u16 = 643;
    let high_square = |a: u16| ((u32::from(a) * u32::from(a)) >> 16) as u16;
    let rest = REACH.saturating_sub(x as u16) << 6;
    (high_square(high_square(rest)) >> 7) as Llr
}

/// Certainty of the sum of two bits with the certainties `a` and `b`, all as absolute
/// log-likelihood ratios.
///
/// The result never exceeds the smaller one. A check would otherwise pass on more certainty
/// than it got, and a single mistake could travel along the parity chain and grow until it
/// ruins an almost finished codeword.
#[inline(always)]
fn joint(a: Llr, b: Llr) -> Llr {
    let (low, high) = (a.min(b), a.max(b));
    low.wrapping_sub(surplus(high.wrapping_sub(low)))
        .wrapping_add(surplus(high.wrapping_add(low)))
}

/// Takes the last `messages` back from the beliefs `values` in one bit per check, and adds what
/// is left to the `joined` certainties and the `signs` of the checks. Keeps the former values of
/// `joined` in `before`.
///
/// As a function of its own, this is known to work on separate memory, which vector code needs.
#[inline(never)]
#[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
fn collect(
    values: &mut [Block],
    messages: &[Block],
    before: &mut [Block],
    joined: &mut [Block],
    signs: &mut [Block],
) {
    let edges = values.iter_mut().zip(messages).zip(before);
    for (((value, message), before), (joined, sign)) in edges.zip(joined.iter_mut().zip(signs)) {
        *before = *joined;
        for lane in 0..value.len() {
            value[lane] = value[lane].wrapping_sub(message[lane]);
            sign[lane] ^= value[lane];
            joined[lane] = joint(joined[lane], value[lane].wrapping_abs());
        }
    }
}

/// Adds what all other bits say about one bit per check to its beliefs `values`, and keeps that
/// in `messages`. The certainties of the other bits are those of the bits `before` it and
/// `after` it, which this bit joins.
#[inline(never)]
#[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
fn spread(
    values: &mut [Block],
    messages: &mut [Block],
    before: &[Block],
    after: &mut [Block],
    (signs, limit): (&[Block], Llr),
) {
    let edges = values.iter_mut().zip(messages).zip(before);
    for (((value, message), before), (after, sign)) in edges.zip(after.iter_mut().zip(signs)) {
        for lane in 0..value.len() {
            let size = joint(before[lane], after[lane]).min(limit);
            after[lane] = joint(after[lane], value[lane].wrapping_abs());
            let flip = (sign[lane] ^ value[lane]) >> 15;
            message[lane] = (size ^ flip).wrapping_sub(flip);
            value[lane] = value[lane].wrapping_add(message[lane]);
        }
    }
}

/// Room for the bits of one chunk of checks.
struct Scratch {
    /// Beliefs, [`CHUNK`] blocks per edge.
    values: Vec<Block>,
    /// Joint certainty of the bits of all earlier edges.
    before: Vec<Block>,
}

/// Resumable layered belief-propagation decoder.
///
/// Check messages survive between calls, so the receiver can improve its channel
/// estimates halfway and continue instead of starting over.
#[derive(Debug, Clone)]
pub(crate) struct LdpcDecoder<'code> {
    code: &'code LdpcCode,
    /// Channel evidence plus all current check messages, per code bit.
    posterior: Vec<Llr>,
    /// Check-to-bit messages in row order, `lift` lanes per edge and unused ones up to the next
    /// whole block.
    messages: Vec<Block>,
    /// Largest message to the bits of each column.
    limits: Vec<Llr>,
}

impl<'code> LdpcDecoder<'code> {
    /// Creates a decoder with no evidence yet.
    pub(crate) fn new(code: &'code LdpcCode) -> Self {
        let mut checks = vec![0; code.code_bits() / code.lift];
        for edge in code.rows.iter().flatten() {
            checks[edge.column] += 1;
        }
        let edge_count = code.rows.iter().map(Vec::len).sum::<usize>();
        let blocks = code.lift.div_ceil(LANES);
        Self {
            code,
            posterior: vec![0; code.code_bits()],
            messages: vec![Block::default(); edge_count * blocks],
            limits: checks
                .into_iter()
                .map(|count: Llr| MAX_MESSAGE.min((MAX_SUM - MAX_CHANNEL) / count.max(1)))
                .collect(),
        }
    }

    /// Replaces the channel evidence (positive means bit 1) and keeps check messages. Values
    /// after the last code bit are ignored.
    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    pub(crate) fn set_channel(&mut self, llrs: impl IntoIterator<Item = f32>) {
        let limit = f32::from(MAX_CHANNEL);
        for (posterior, llr) in self.posterior.iter_mut().zip(llrs) {
            *posterior = (llr * -UNIT).clamp(-limit, limit) as Llr;
        }
        let lift = self.code.lift;
        let blocks = self.messages.chunks_exact(lift.div_ceil(LANES));
        for (edge, messages) in self.code.rows.iter().flatten().zip(blocks) {
            let column = &mut self.posterior[edge.column * lift..][..lift];
            let (wrapped, direct) = column.split_at_mut(edge.shift);
            let bits = direct.iter_mut().chain(wrapped);
            for (posterior, message) in bits.zip(messages.as_flattened()) {
                *posterior += message;
            }
        }
    }

    /// Runs up to `max_iterations`; returns true once every parity check holds.
    pub(crate) fn run(&mut self, max_iterations: usize) -> bool {
        let widest = self.code.rows.iter().map(Vec::len).max().unwrap_or(0);
        let mut scratch = Scratch {
            values: vec![Block::default(); widest * CHUNK],
            before: vec![Block::default(); widest * CHUNK],
        };
        for _ in 0..max_iterations {
            if self.is_codeword() {
                return true;
            }
            self.iterate(&mut scratch);
        }
        self.is_codeword()
    }

    /// Hard decisions for the information bits, packed into bytes, least significant first.
    /// Those after the last whole byte are left out.
    pub(crate) fn info(&self) -> Vec<u8> {
        let bytes = self.posterior[..self.code.info_bits()].as_chunks::<8>().0;
        bytes
            .iter()
            .map(|bits| {
                bits.iter()
                    .rev()
                    .fold(0, |byte, &value| byte << 1 | u8::from(value < 0))
            })
            .collect()
    }

    /// Current belief for every code bit in log-likelihood units.
    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    pub(crate) fn beliefs(&self) -> impl Iterator<Item = f32> + Clone + '_ {
        self.posterior
            .iter()
            .map(|&value| f32::from(value) * (-1.0 / UNIT))
    }

    /// One pass over all block rows.
    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    fn iterate(&mut self, scratch: &mut Scratch) {
        let lift = self.code.lift;
        let blocks = lift.div_ceil(LANES);
        let mut messages = &mut self.messages[..];
        for (row, edges) in self.code.rows.iter().enumerate() {
            let (own, rest) = messages.split_at_mut(edges.len() * blocks);
            messages = rest;
            for first in (0..blocks).step_by(CHUNK) {
                let chunk = first..blocks.min(first + CHUNK);
                let start = first * LANES;
                let count = (chunk.len() * LANES).min(lift - start);
                let mut joined = [[Llr::MAX; LANES]; CHUNK];
                let mut signs = [Block::default(); CHUNK];
                let slots = scratch.values.as_chunks_mut::<CHUNK>().0.iter_mut();
                let slots = slots.zip(scratch.before.as_chunks_mut::<CHUNK>().0);
                for ((index, edge), (values, before)) in edges.iter().enumerate().zip(slots) {
                    let values = &mut values[..chunk.len()];
                    let lanes = &mut values.as_flattened_mut()[..count];
                    let offset = (start + edge.shift) % lift;
                    let head = count.min(lift - offset);
                    let column = &self.posterior[edge.column * lift..][..lift];
                    lanes[..head].copy_from_slice(&column[offset..][..head]);
                    lanes[head..].copy_from_slice(&column[..count - head]);
                    if first == 0 && is_chain_start(row, index, edges) {
                        lanes[0] = CERTAIN_ZERO;
                    }
                    let messages = &own[index * blocks..][chunk.clone()];
                    collect(values, messages, before, &mut joined, &mut signs);
                }
                let mut after = [[Llr::MAX; LANES]; CHUNK];
                let slots = scratch.values.as_chunks_mut::<CHUNK>().0.iter_mut();
                let slots = slots
                    .zip(scratch.before.as_chunks::<CHUNK>().0)
                    .take(edges.len());
                for ((index, edge), (values, before)) in edges.iter().enumerate().zip(slots).rev() {
                    let values = &mut values[..chunk.len()];
                    let messages = &mut own[index * blocks..][chunk.clone()];
                    let limit = self.limits[edge.column];
                    spread(values, messages, before, &mut after, (&signs, limit));
                    let lanes = &values.as_flattened()[..count];
                    let offset = (start + edge.shift) % lift;
                    let head = count.min(lift - offset);
                    let column = &mut self.posterior[edge.column * lift..][..lift];
                    let kept = column[offset];
                    column[offset..][..head].copy_from_slice(&lanes[..head]);
                    column[..count - head].copy_from_slice(&lanes[head..]);
                    if first == 0 && is_chain_start(row, index, edges) {
                        column[offset] = kept;
                        messages[0][0] = 0;
                    }
                }
            }
        }
    }

    /// Whether the current hard decisions satisfy all parity checks.
    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    fn is_codeword(&self) -> bool {
        let mut is_valid = true;
        self.fold_signs(|sums| {
            is_valid = sums.iter().fold(0, |any, sum| any | sum) >= 0;
            is_valid
        });
        is_valid
    }

    /// Number of parity checks that the current hard decisions break.
    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    pub(crate) fn violations(&self) -> usize {
        let mut count = 0;
        self.fold_signs(|sums| {
            count += sums.iter().filter(|sum| **sum < 0).count();
            true
        });
        count
    }

    /// Hands numbers to `finish` whose signs tell which checks are broken, for one block row
    /// after another until that returns false.
    fn fold_signs(&self, finish: impl FnMut(&[Llr]) -> bool) {
        let add = |sum: Llr, value: Llr| sum ^ value;
        self.code.fold_checks(&self.posterior, 0, add, finish);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::frame::pack_bits;
    use crate::layout::INFO_COLUMNS;
    use crate::linear::certainty;

    const LIFT: usize = 180;

    fn codeword(code: &LdpcCode, seed: u64) -> (Vec<u8>, Vec<u8>) {
        let info = (0..code.info_bits() as u64)
            .map(|index| mix(&[seed, index]) as u8 & 1)
            .collect::<Vec<_>>();
        let codeword = code.encode(&pack_bits(&info)).to_bits();
        assert_eq!(codeword, encoded_slowly(code, &info));
        (info, codeword)
    }

    /// The codeword according to its definition, bit by bit.
    fn encoded_slowly(code: &LdpcCode, info: &[u8]) -> Vec<u8> {
        let lift = code.lift;
        let mut bits = info.to_vec();
        bits.resize(code.code_bits(), 0);
        let sum = |bits: &[u8], edges: &[Edge], lane: usize| {
            edges.iter().fold(0, |sum, edge| {
                sum ^ bits[edge.column * lift + (lane + edge.shift) % lift]
            })
        };
        let (chain, sums) = code.rows.split_at(code.chain_rows().len());
        let mut running = 0;
        for lane in 0..lift {
            for (row, edges) in chain.iter().enumerate() {
                running ^= sum(&bits, &edges[..edges.len() - 2], lane);
                bits[(code.info_columns + row) * lift + lane] = running;
            }
        }
        for (row, edges) in sums.iter().enumerate() {
            for lane in 0..lift {
                bits[(BLOCK_COLUMNS + row) * lift + lane] =
                    sum(&bits, &edges[..edges.len() - 1], lane);
            }
        }
        bits
    }

    #[test]
    fn clean_codewords_satisfy_every_check() {
        for (info_columns, lift) in
            INFO_COLUMNS.flat_map(|count| [62, 64, 125, 128, LIFT].map(|lift| (count, lift)))
        {
            let code = LdpcCode::new(info_columns, lift);
            let (info, codeword) = codeword(&code, 1);
            let llrs = codeword
                .iter()
                .map(|&bit| f32::from(bit) * 8.0 - 4.0)
                .collect::<Vec<_>>();
            let mut decoder = LdpcDecoder::new(&code);
            decoder.set_channel(llrs.iter().copied());
            assert!(decoder.run(3), "{info_columns} information columns");
            assert_eq!(decoder.violations(), 0);
            assert_eq!(decoder.info(), pack_bits(&info)[..info.len() / 8]);
        }
    }

    #[test]
    fn checks_hold_every_bit_once() {
        for (info_columns, lift) in INFO_COLUMNS.flat_map(|count| [(count, 62), (count, LIFT)]) {
            for edges in LdpcCode::new(info_columns, lift).rows {
                let columns = edges
                    .iter()
                    .map(|edge| edge.column)
                    .collect::<BTreeSet<_>>();
                assert_eq!(
                    columns.len(),
                    edges.len(),
                    "{info_columns}, {lift}: {edges:?}"
                );
            }
        }
    }

    #[test]
    fn half_rate_code_restores_a_third_of_the_bits() {
        let code = LdpcCode::new(24, LIFT);
        let (info, codeword) = codeword(&code, 2);
        let llrs = codeword
            .iter()
            .enumerate()
            .map(|(index, &bit)| {
                let is_lost = mix(&[3, index as u64]).is_multiple_of(3);
                if is_lost {
                    0.0
                } else {
                    f32::from(bit) * 8.0 - 4.0
                }
            })
            .collect::<Vec<_>>();
        let mut decoder = LdpcDecoder::new(&code);
        decoder.set_channel(llrs.iter().copied());
        decoder.run(40);
        assert_eq!(decoder.info(), pack_bits(&info)[..info.len() / 8]);
    }

    #[test]
    fn parity_checks_reveal_the_code() {
        let codes = [8, 24, 40].map(|info_columns| LdpcCode::new(info_columns, LIFT));
        for (index, code) in codes.iter().enumerate() {
            let (_, codeword) = codeword(code, 4);
            let llrs = codeword
                .iter()
                .enumerate()
                .map(|(position, &bit)| {
                    let is_wrong = mix(&[5, position as u64]).is_multiple_of(20);
                    if is_wrong == (bit == 1) {
                        -3.0_f32
                    } else {
                        3.0
                    }
                })
                .collect::<Vec<_>>();
            let certainties = llrs.iter().map(|llr| certainty(-llr)).collect::<Vec<_>>();
            for (other, candidate) in codes.iter().enumerate() {
                let agreement = candidate.agreement(&certainties);
                assert_eq!(agreement > 6.0, other == index, "{agreement}");
            }
        }
    }

    /// Weight of the lightest codeword with one or two information bits.
    fn least_weight(code: &LdpcCode) -> usize {
        let bits = code.info_bits();
        let pairs = (0..code.info_columns)
            .flat_map(|column| (0..bits).map(move |other| (column * code.lift, other)));
        let weights = pairs.map(|(first, second)| {
            let mut info = vec![0; bits];
            (info[first], info[second]) = (1, 1);
            let codeword = code.encode(&pack_bits(&info));
            codeword
                .to_bits()
                .into_iter()
                .filter(|&bit| bit == 1)
                .count()
        });
        weights.min().unwrap_or(0)
    }

    #[test]
    fn small_codes_have_no_light_codewords() {
        for (info_columns, lift) in [(16, 12), (19, 12), (19, 37), (26, 35), (28, 29), (36, 19)] {
            let weight = least_weight(&LdpcCode::new(info_columns, lift));
            assert!(weight >= 6, "{info_columns}, {lift}: {weight}");
        }
    }

    #[test]
    fn walks_along_the_chain_end_in_the_right_row() {
        let chain = Chain {
            rows: 10,
            lift: 5,
            ties: Vec::new(),
        };
        assert_eq!(chain.place((3, 2)), 33);
        assert_eq!(chain.walks(33, 7), [(37, 4), (27, 6)]);
        assert_eq!(chain.walks(48, 1), [(1, 3), (41, 7)]);
    }

    #[test]
    fn low_rates_fill_the_color_code_with_sums() {
        for (info_columns, lift) in [(1, 61), (3, 184), (MIN_PLAIN_COLUMNS - 1, 730)] {
            let code = LdpcCode::new(info_columns, lift);
            let room = BLOCK_COLUMNS * lift;
            assert_eq!(code.info_bits(), info_bits(info_columns, lift));
            assert!((room - code.lift..=room).contains(&code.code_bits()));
            let mut uses = vec![0_usize; CORE_COLUMNS];
            for edge in code.rows[code.chain_rows().len()..].iter().flatten() {
                if let Some(count) = uses.get_mut(edge.column) {
                    *count += 1;
                }
            }
            let most = uses.iter().max().expect("there are information columns");
            assert!(uses.iter().all(|count| most - count <= 2), "{uses:?}");
        }
    }

    #[test]
    fn short_messages_survive_when_most_bits_are_lost() {
        let code = LdpcCode::new(3, 184);
        let info = (0..code.info_bits() as u64)
            .map(|bit| mix(&[bit, 0x99]) as u8 & 1)
            .collect::<Vec<_>>();
        let received = code
            .encode(&pack_bits(&info))
            .to_bits()
            .into_iter()
            .enumerate();
        let received = received.map(|(index, bit)| match mix(&[index as u64, 0x98]) % 10 {
            0 => 8.0 * f32::from(bit) - 4.0,
            _ => 0.0,
        });
        let mut decoder = LdpcDecoder::new(&code);
        decoder.set_channel(received);
        assert!(decoder.run(100));
        assert_eq!(decoder.info(), pack_bits(&info)[..info.len() / 8]);
    }

    #[test]
    fn beliefs_never_grow_on_the_way_through_a_check() {
        for a in (0..=CERTAIN_ZERO).step_by(7) {
            for b in (0..2000).step_by(3) {
                assert!((0..=a.min(b)).contains(&joint(a, b)), "{a} and {b}");
            }
            assert_eq!(joint(Llr::MAX, a), a);
        }
    }

    #[test]
    fn joint_beliefs_are_accurate() {
        let nats = |value: Llr| f64::from(value) / f64::from(UNIT);
        for a in (0..1500).step_by(11) {
            for b in (0..1500).step_by(7) {
                let product = (0.5 * nats(a)).tanh() * (0.5 * nats(b)).tanh();
                let error = nats(joint(a, b)) - 2.0 * product.atanh();
                assert!(error.abs() < 0.04, "{a} and {b}: {error}");
            }
        }
    }

    #[test]
    fn sums_of_beliefs_stay_exact() {
        for info_columns in INFO_COLUMNS {
            let code = LdpcCode::new(info_columns, LIFT);
            let (_, codeword) = codeword(&code, 6);
            let mut decoder = LdpcDecoder::new(&code);
            // Evidence without a doubt, but a tenth of it is wrong.
            let channel = codeword.iter().enumerate().map(|(index, &bit)| {
                let is_wrong = mix(&[7, index as u64]).is_multiple_of(10);
                if is_wrong == (bit == 1) { -1e6 } else { 1e6 }
            });
            decoder.set_channel(channel.clone());
            decoder.run(20);
            assert!(decoder.posterior.iter().all(|sum| sum.abs() <= MAX_SUM));
            let posterior = decoder.posterior.clone();
            decoder.set_channel(channel);
            assert_eq!(decoder.posterior, posterior);
        }
    }

    #[test]
    fn sums_of_earlier_bits_cross_words() {
        let mut words = [0b1010, 1 << 63, 0];
        sum_before(&mut words);
        // One from the bit after the first one to the second one, and from the last one on.
        assert_eq!(words, [0b1100, 0, u64::MAX]);
    }
}
