//! Chooses the free information bits of a codeword so that chosen code bits get chosen
//! values.
//!
//! Information bits are set directly. Every parity bit that is chosen as well gives one
//! linear equation over the information bits that nobody asked for.

use std::cmp::Reverse;
use std::collections::HashSet;

use crate::parallel::prelude::*;

use crate::ldpc::LdpcCode;

/// Fewest equations that are worth a thread of their own.
const LINES_PER_TASK: usize = 512;

/// A system of linear equations over bits.
struct Equations {
    unknowns: usize,
    /// Words per equation. The right side is the bit after the last unknown.
    stride: usize,
    words: Vec<u64>,
}

impl Equations {
    fn new(count: usize, unknowns: usize) -> Self {
        let stride = unknowns / 64 + 1;
        Self {
            unknowns,
            stride,
            words: vec![0; count * stride],
        }
    }

    /// Flips the coefficient of `unknown`, or the right side if that is the number of unknowns.
    fn flip(&mut self, equation: usize, unknown: usize) {
        self.words[equation * self.stride + unknown / 64] ^= 1 << (unknown % 64);
    }

    fn line(&self, equation: usize) -> &[u64] {
        &self.words[equation * self.stride..][..self.stride]
    }

    /// Solves the equations. Unknowns are zero unless the ones before them do not suffice.
    ///
    /// # Errors
    ///
    /// Returns the numbers of equations without which the others can be solved.
    fn solve(mut self) -> Result<Vec<u8>, Vec<usize>> {
        let stride = self.stride;
        let mut origins = (0..self.words.len() / stride).collect::<Vec<_>>();
        let mut pivots = Vec::new();
        for unknown in 0..self.unknowns {
            let (from, bit) = (unknown / 64, 1 << (unknown % 64));
            let start = pivots.len() * stride;
            let mut lines = self.words[start..].chunks_exact(stride);
            let Some(found) = lines.position(|line| line[from] & bit != 0) else {
                continue;
            };
            origins.swap(pivots.len(), pivots.len() + found);
            let (pivot, others) = self.words[start..].split_at_mut(stride);
            if let Some(index) = found.checked_sub(1) {
                pivot.swap_with_slice(&mut others[index * stride..][..stride]);
            }
            others
                .par_chunks_exact_mut(stride)
                .skip(found)
                .with_min_len(LINES_PER_TASK)
                .filter(|line| line[from] & bit != 0)
                .for_each(|line| add(&mut line[from..], &pivot[from..]));
            pivots.push(unknown);
        }
        let contradictions = self
            .words
            .chunks_exact(stride)
            .zip(&origins)
            .skip(pivots.len())
            .filter(|(line, _)| line[self.unknowns / 64] >> (self.unknowns % 64) & 1 == 1)
            .map(|(_, &origin)| origin)
            .collect::<Vec<_>>();
        if !contradictions.is_empty() {
            return Err(contradictions);
        }
        let mut solution = vec![0; self.unknowns];
        let mut packed = vec![0_u64; stride];
        packed[self.unknowns / 64] |= 1 << (self.unknowns % 64);
        for (&pivot, line) in pivots.iter().zip(self.words.chunks_exact(stride)).rev() {
            let odd = line
                .iter()
                .zip(&packed)
                .fold(0, |sum, (a, b)| sum ^ (a & b))
                .count_ones()
                & 1;
            if odd == 1 {
                solution[pivot] ^= 1;
                packed[pivot / 64] ^= 1 << (pivot % 64);
            }
        }
        Ok(solution)
    }
}

fn add(target: &mut [u64], line: &[u64]) {
    for (target, value) in target.iter_mut().zip(line) {
        *target ^= value;
    }
}

/// A code bit and the value it should have.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Wish {
    pub(crate) bit: usize,
    pub(crate) value: u8,
}

/// Equation over few unknowns.
#[derive(Debug, Clone, Default)]
struct SparseEquation {
    unknowns: Vec<u32>,
    right: u8,
}

/// Solves `equations` for `count` unknowns.
///
/// Unknowns are guessed until some equation has a single one left, which follows from the
/// others. That goes on until all unknowns are guessed or derived. Only equations between the
/// guesses remain to be solved by elimination.
///
/// # Errors
///
/// Returns the numbers of equations without which the others can be solved.
fn solve_sparse(equations: &[SparseEquation], count: usize) -> Result<Vec<u8>, Vec<usize>> {
    let mut uses = vec![Vec::new(); count];
    // Number and sum of the unknowns left in each equation.
    let mut left = Vec::with_capacity(equations.len());
    for (index, equation) in equations.iter().enumerate() {
        for &unknown in &equation.unknowns {
            uses[unknown as usize].push(index);
        }
        let sum = equation
            .unknowns
            .iter()
            .fold(0, |sum, unknown| sum ^ unknown);
        left.push((equation.unknowns.len(), sum));
    }
    let mut by_use = (0..count as u32).collect::<Vec<_>>();
    by_use.sort_unstable_by_key(|&unknown| Reverse((uses[unknown as usize].len(), unknown)));
    let mut candidates = by_use.into_iter();
    let mut ready = (0..left.len())
        .filter(|&index| left[index].0 == 1)
        .collect::<Vec<_>>();
    let mut is_settled = vec![false; count];
    let mut is_used = vec![false; equations.len()];
    let mut guesses = Vec::new();
    let mut derived = Vec::with_capacity(count);
    loop {
        let unknown = if let Some(index) = ready.pop() {
            let (1, unknown) = left[index] else {
                continue;
            };
            is_used[index] = true;
            derived.push((unknown as usize, index));
            unknown
        } else if let Some(unknown) = candidates.find(|&unknown| !is_settled[unknown as usize]) {
            guesses.push(unknown as usize);
            unknown
        } else {
            break;
        };
        is_settled[unknown as usize] = true;
        for &index in &uses[unknown as usize] {
            let (number, sum) = &mut left[index];
            *number -= 1;
            *sum ^= unknown;
            if *number == 1 {
                ready.push(index);
            }
        }
    }

    // Every unknown as a sum of guesses.
    let mut forms = Equations::new(count, guesses.len());
    for (number, &unknown) in guesses.iter().enumerate() {
        forms.flip(unknown, number);
    }
    let sum_up = |forms: &Equations, index: usize, line: &mut [u64]| {
        let SparseEquation { unknowns, right } = &equations[index];
        for &unknown in unknowns {
            add(line, forms.line(unknown as usize));
        }
        line[guesses.len() / 64] ^= u64::from(*right) << (guesses.len() % 64);
    };
    let mut line = vec![0; forms.stride];
    for &(unknown, index) in &derived {
        line.fill(0);
        sum_up(&forms, index, &mut line);
        forms.words[unknown * forms.stride..][..forms.stride].copy_from_slice(&line);
    }
    let rest = (0..equations.len())
        .filter(|&index| !is_used[index])
        .collect::<Vec<_>>();
    let mut core = Equations::new(rest.len(), guesses.len());
    core.words
        .par_chunks_mut(forms.stride)
        .zip(&rest)
        .for_each(|(line, &index)| sum_up(&forms, index, line));
    let values = core.solve().map_err(|contradictions| {
        contradictions
            .into_iter()
            .map(|index| rest[index])
            .collect::<Vec<_>>()
    })?;
    let mut solution = vec![0; count];
    for (&unknown, value) in guesses.iter().zip(values) {
        solution[unknown] = value;
    }
    for (unknown, index) in derived {
        let SparseEquation { unknowns, right } = &equations[index];
        let sum = unknowns
            .iter()
            .fold(*right, |sum, &other| sum ^ solution[other as usize]);
        solution[unknown] = sum;
    }
    Ok(solution)
}

/// Completes the information bits of `code`, of which `known` lists the given ones.
///
/// Nearly all `wishes` come true as long as there are fewer of them than open bits. The
/// exceptions are parity bits that depend on others.
pub(crate) fn steer(code: &LdpcCode, known: &[Option<u8>], wishes: &[Wish]) -> Vec<u8> {
    let mut info = known.to_vec();
    let mut chain = Vec::new();
    for wish in wishes {
        match wish.bit.checked_sub(info.len()) {
            Some(index) => chain.push((code.chain_position(index), wish.value)),
            None => _ = info[wish.bit].get_or_insert(wish.value),
        }
    }
    chain.sort_unstable();
    let mut numbers = vec![None; info.len()];
    let unknown = (0..info.len())
        .filter(|&bit| info[bit].is_none())
        .collect::<Vec<_>>();
    for (&bit, number) in unknown.iter().zip(0..) {
        numbers[bit] = Some(number);
    }
    loop {
        match solve_sparse(
            &parity_equations(code, &info, &numbers, &chain),
            unknown.len(),
        ) {
            Ok(solution) => {
                return info
                    .into_iter()
                    .zip(numbers)
                    .map(|(bit, number)| bit.or(number.map(|index| solution[index as usize])))
                    .map(|bit| bit.expect("every bit is given or solved for"))
                    .collect();
            }
            Err(contradictions) => {
                let dropped = contradictions.into_iter().collect::<HashSet<_>>();
                let mut is_kept = (0..).map(|index| !dropped.contains(&index));
                chain.retain(|_| is_kept.next().unwrap_or(true));
            }
        }
    }
}

/// Equations that give the parity bits at the sorted positions in `chain` their values. The
/// bits of `info` that are open have `numbers`.
fn parity_equations(
    code: &LdpcCode,
    info: &[Option<u8>],
    numbers: &[Option<u32>],
    chain: &[(usize, u8)],
) -> Vec<SparseEquation> {
    let before = std::iter::once((0, 0)).chain(chain.iter().map(|&(end, value)| (end + 1, value)));
    before
        .zip(chain)
        .map(|((start, before), &(end, value))| {
            let mut equation = SparseEquation {
                unknowns: Vec::new(),
                right: before ^ value,
            };
            for bit in (start..=end).flat_map(|position| code.check_inputs(position)) {
                equation.right ^= info[bit].unwrap_or(0);
                equation.unknowns.extend(numbers[bit]);
            }
            equation.unknowns.sort_unstable();
            // Pairs cancel out.
            let pairs = equation.unknowns.chunk_by(|a, b| a == b);
            equation.unknowns = pairs
                .filter(|same| same.len() % 2 == 1)
                .map(|same| same[0])
                .collect();
            equation
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::pack_bits;
    use crate::hash::mix;

    #[test]
    fn small_systems_are_solved() {
        for unknowns in [5, 8, 20, 64, 65, 200, 700] {
            let count = unknowns * 9 / 10;
            let mut equations = Equations::new(count, unknowns);
            for equation in 0..count {
                for unknown in 0..=unknowns {
                    if mix(&[equation as u64, unknown as u64]).is_multiple_of(5) {
                        equations.flip(equation, unknown);
                    }
                }
            }
            let words = equations.words.clone();
            let stride = equations.stride;
            let solution = equations.solve().expect("solvable");
            let wrong = words
                .chunks(stride)
                .filter(|line| {
                    let bit = |index: usize| (line[index / 64] >> (index % 64)) as u8 & 1;
                    let sum =
                        (0..unknowns).fold(bit(unknowns), |sum, i| sum ^ bit(i) & solution[i]);
                    sum == 1
                })
                .count();
            assert_eq!(wrong, 0, "{unknowns}");
        }
    }

    #[test]
    fn wishes_for_any_code_bit_come_true() {
        for (info_columns, lift) in [(24, 61), (12, 300), (40, 200)] {
            let code = LdpcCode::new(info_columns, lift);
            let known = (0..code.info_bits())
                .map(|bit| (bit < 50).then_some((bit % 3 == 0) as u8))
                .collect::<Vec<_>>();
            let count = code.info_bits() - 60;
            let mut order = (0..code.code_bits()).collect::<Vec<_>>();
            order.sort_by_key(|&bit| mix(&[bit as u64]));
            let wishes = order
                .into_iter()
                .filter(|&bit| bit >= 50)
                .take(count)
                .map(|bit| Wish {
                    bit,
                    value: (bit / 7 % 2) as u8,
                })
                .collect::<Vec<_>>();
            let info = steer(&code, &known, &wishes);
            assert!(
                known
                    .iter()
                    .zip(&info)
                    .all(|(a, b)| a.is_none_or(|a| a == *b))
            );
            let codeword = code.encode(&pack_bits(&info)).to_bits();
            let missed = wishes
                .iter()
                .filter(|wish| codeword[wish.bit] != wish.value)
                .count();
            assert!(missed * 100 <= 5 * count, "{missed} of {count}");
        }
    }
}
