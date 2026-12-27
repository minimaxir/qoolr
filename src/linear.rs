//! Small linear algebra and light conversion shared by the receiver.

use std::ops::{Add, Range, Sub};

/// Three color channels as numbers.
pub(crate) type Color = [f32; 3];
/// Relates color channels to each other, row by row.
pub(crate) type Matrix = [Color; 3];

/// Sums over any rectangle of a grid in constant time.
pub(crate) struct AreaSums<T, const N: usize> {
    columns: usize,
    rows: usize,
    /// Row-major sums of all cells above and left of each corner.
    corners: Vec<[T; N]>,
}

impl<T: Copy + Default + Add<Output = T> + Sub<Output = T>, const N: usize> AreaSums<T, N> {
    /// Adds up `cell(column, row)` for every cell.
    pub(crate) fn new(
        (columns, rows): (usize, usize),
        cell: impl Fn(usize, usize) -> [T; N],
    ) -> Self {
        let zero = [T::default(); N];
        let stride = columns + 1;
        let mut corners = vec![zero; stride * (rows + 1)];
        for row in 0..rows {
            let mut line = zero;
            for column in 0..columns {
                let cell = cell(column, row);
                line = std::array::from_fn(|index| line[index] + cell[index]);
                let above = corners[row * stride + column + 1];
                corners[(row + 1) * stride + column + 1] =
                    std::array::from_fn(|index| above[index] + line[index]);
            }
        }
        Self {
            columns,
            rows,
            corners,
        }
    }

    /// Sum over the part of a rectangle that lies in the grid.
    pub(crate) fn within(&self, columns: Range<usize>, rows: Range<usize>) -> [T; N] {
        let at = |column: usize, row: usize| {
            self.corners[row.min(self.rows) * (self.columns + 1) + column.min(self.columns)]
        };
        let (first, last) = (at(columns.start, rows.start), at(columns.end, rows.end));
        let (right, below) = (at(columns.end, rows.start), at(columns.start, rows.end));
        std::array::from_fn(|index| last[index] + first[index] - right[index] - below[index])
    }
}

/// Natural logarithm of a positive, normal number, accurate to a few units in the last place
/// of the result or of one, and exact at one. Unlike the one of the system's library, it suits
/// vector registers.
#[inline(always)]
pub(crate) fn ln(value: f32) -> f32 {
    /// Bits of the square root of one half.
    const LOWEST: u32 = 0x3f35_04f3;
    let bits = value.to_bits().wrapping_sub(LOWEST);
    let exponent = (bits as i32 >> 23) as f32;
    let mantissa = f32::from_bits((bits & 0x007f_ffff) + LOWEST);
    // The logarithm is twice the inverse hyperbolic tangent of this ratio.
    let ratio = (mantissa - 1.0) / (mantissa + 1.0);
    let square = ratio * ratio;
    let series = 1.0 + square * (1.0 / 3.0 + square * (0.2 + square / 7.0));
    exponent * std::f32::consts::LN_2 + 2.0 * ratio * series
}

/// `e^value` for values that neither overflow nor underflow. Suits vector registers.
#[inline(always)]
pub(crate) fn exp(value: f32) -> f32 {
    /// Pushes the fraction of a small number out of the mantissa, which rounds it. The library
    /// function for that is a call on some processors.
    const ROUNDER: f32 = 12_582_912.0;
    let scaled = value * std::f32::consts::LOG2_E;
    let shifted = scaled + ROUNDER;
    let x = (scaled - (shifted - ROUNDER)) * std::f32::consts::LN_2;
    let series = 1.0 + x * (1.0 + x * (0.5 + x * (1.0 / 6.0 + x * (1.0 / 24.0 + x / 120.0))));
    series * f32::from_bits((shifted.to_bits() << 23).wrapping_add(1.0_f32.to_bits()))
}

/// `tanh(value / 2)`: how certain a bit with the log-likelihood ratio `value` is, from -1 to 1.
#[inline(always)]
pub(crate) fn certainty(value: f32) -> f32 {
    1.0 - 2.0 / (1.0 + exp(value.clamp(-16.0, 16.0)))
}

/// Amount to add to each of the `count` diagonal elements of a covariance matrix, which sum up
/// to `power`, so that its inverse stays small.
pub(crate) fn ridge(power: f32, count: usize) -> f32 {
    /// Share of the average element.
    const SHARE: f32 = 2e-3;
    /// Least amount, for photos without any noise.
    const LEAST: f32 = 1e-3;
    SHARE * power / count as f32 + LEAST
}

/// `a * b + c`, in one step where the processor is sure to have an instruction for it.
#[inline(always)]
pub(crate) fn mul_add(a: f32, b: f32, c: f32) -> f32 {
    if cfg!(any(target_arch = "aarch64", target_feature = "fma")) {
        a.mul_add(b, c)
    } else {
        a * b + c
    }
}

/// The same as [`f32::round`], which is a slow call in WebAssembly.
#[inline(always)]
pub(crate) fn round(value: f32) -> f32 {
    if cfg!(target_arch = "wasm32") {
        round_by_truncating(value)
    } else {
        value.round()
    }
}

#[inline(always)]
fn round_by_truncating(value: f32) -> f32 {
    // Exactly one half would round the number below it up.
    (value + 0.5_f32.next_down().copysign(value)).trunc()
}

/// The larger number. Unlike [`f32::max`], this is a single instruction, but numbers are all it
/// can compare.
#[inline(always)]
pub(crate) fn larger(a: f32, b: f32) -> f32 {
    if a > b { a } else { b }
}

/// Linear light, from 0 to 1, of an sRGB level from 0 to 255.
pub(crate) fn to_light(level: f32) -> f32 {
    let value = level / 255.0;
    if value <= 0.040_45 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

/// Adds `factor * values` to `target`.
#[inline]
pub(crate) fn axpy(target: &mut [f32], factor: f32, values: &[f32]) {
    for (target, value) in target.iter_mut().zip(values) {
        *target += factor * value;
    }
}

/// Sum of the products of both vectors' elements.
#[inline]
pub(crate) fn dot(left: &[f32], right: &[f32]) -> f32 {
    // Eight independent sums let the compiler use vector registers.
    let mut sums = [0.0_f32; 8];
    let (left_blocks, left_rest) = left.as_chunks::<8>();
    let (right_blocks, right_rest) = right.as_chunks::<8>();
    for (a, b) in left_blocks.iter().zip(right_blocks) {
        for lane in 0..8 {
            sums[lane] += a[lane] * b[lane];
        }
    }
    let rest = left_rest.iter().zip(right_rest).map(|(a, b)| a * b);
    sums.iter().sum::<f32>() + rest.sum::<f32>()
}

/// Columns of one [`Tile`], as many as the vector registers can hold four rows of.
const TILE_COLUMNS: usize = if cfg!(target_arch = "aarch64") { 16 } else { 8 };
/// Rows of one [`Tile`].
const TILE_ROWS: usize = 4;
/// A small part of a matrix whose sums stay in registers while many products are added.
type Tile = [[f32; TILE_COLUMNS]; TILE_ROWS];

/// Sums of the products of all pairs of columns of a matrix that arrives in parts.
#[derive(Debug, Clone)]
pub(crate) struct Gram {
    width: usize,
    /// Tiles that touch the upper triangle, row by row.
    tiles: Vec<Tile>,
}

impl Gram {
    /// Rows to add at once. Together they should fit the fastest cache.
    pub(crate) const ROWS: usize = 32;

    /// Sums of nothing for a matrix with [`width`](Self::width)`(columns)` columns.
    pub(crate) fn new(columns: usize) -> Self {
        let width = Self::width(columns);
        Self {
            width,
            tiles: vec![Tile::default(); Self::places(width).count()],
        }
    }

    /// Number of columns after unused ones were appended to fill whole tiles.
    pub(crate) fn width(columns: usize) -> usize {
        columns.next_multiple_of(TILE_COLUMNS)
    }

    /// First row and column of every tile.
    fn places(width: usize) -> impl Iterator<Item = (usize, usize)> {
        (0..width).step_by(TILE_ROWS).flat_map(move |row| {
            let first = row / TILE_COLUMNS * TILE_COLUMNS;
            (first..width)
                .step_by(TILE_COLUMNS)
                .map(move |column| (row, column))
        })
    }

    /// Adds the products for more `rows`.
    pub(crate) fn add(&mut self, rows: &[f32]) {
        for (tile, place) in self.tiles.iter_mut().zip(Self::places(self.width)) {
            add_products(tile, rows, self.width, place);
        }
    }

    /// Adds the sums for other rows.
    pub(crate) fn merge(&mut self, other: &Self) {
        let sums = self.tiles.as_flattened_mut().as_flattened_mut();
        axpy(sums, 1.0, other.tiles.as_flattened().as_flattened());
    }

    /// The whole matrix row by row, of which only the upper triangle is meaningful.
    pub(crate) fn into_matrix(self) -> Vec<f32> {
        let mut matrix = vec![0.0; self.width * self.width];
        for (tile, (row, column)) in self.tiles.iter().zip(Self::places(self.width)) {
            for (offset, line) in tile.iter().enumerate() {
                matrix[(row + offset) * self.width + column..][..TILE_COLUMNS]
                    .copy_from_slice(line);
            }
        }
        matrix
    }
}

/// Adds the products of some columns of `rows`, each `width` long, from `row` and `column` on.
fn add_products(tile: &mut Tile, rows: &[f32], width: usize, (row, column): (usize, usize)) {
    let mut sums = *tile;
    for inputs in rows.chunks_exact(width) {
        let factors: &[f32; TILE_ROWS] = inputs[row..].first_chunk().expect("tiles fit");
        let values: &[f32; TILE_COLUMNS] = inputs[column..].first_chunk().expect("tiles fit");
        for (line, factor) in sums.iter_mut().zip(factors) {
            for (sum, value) in line.iter_mut().zip(values) {
                *sum = mul_add(*factor, *value, *sum);
            }
        }
    }
    *tile = sums;
}

/// Cholesky factorization `U^T U`, in place, of a positive definite matrix with `width`
/// columns, given row by row, whose upper triangle is filled in.
pub(crate) fn factorize(matrix: &mut [f32], width: usize) {
    for pivot in 0..width {
        let (done, below) = matrix.split_at_mut((pivot + 1) * width);
        let lead = &mut done[pivot * width..];
        let root = lead[pivot].max(1e-12).sqrt();
        for value in &mut lead[pivot..] {
            *value /= root;
        }
        for (offset, line) in below.chunks_exact_mut(width).enumerate() {
            let column = pivot + 1 + offset;
            axpy(&mut line[column..], -lead[column], &lead[column..]);
        }
    }
}

/// Solves `U^T U x = right` in place for the result of [`factorize`].
pub(crate) fn substitute(factors: &[f32], right: &mut [f32]) {
    let width = right.len();
    for (row, factors) in factors.chunks_exact(width).enumerate() {
        right[row] /= factors[row];
        let value = right[row];
        axpy(&mut right[row + 1..], -value, &factors[row + 1..]);
    }
    for (row, factors) in factors.chunks_exact(width).enumerate().rev() {
        let known = dot(&factors[row + 1..], &right[row + 1..]);
        right[row] = (right[row] - known) / factors[row];
    }
}

/// Inverse and determinant.
pub(crate) fn invert(m: &Matrix) -> (Matrix, f32) {
    let minor = |a: usize, b: usize, c: usize, d: usize| m[a][b] * m[c][d] - m[a][d] * m[c][b];
    let cofactors = [
        [minor(1, 1, 2, 2), minor(0, 2, 2, 1), minor(0, 1, 1, 2)],
        [minor(1, 2, 2, 0), minor(0, 0, 2, 2), minor(0, 2, 1, 0)],
        [minor(1, 0, 2, 1), minor(0, 1, 2, 0), minor(0, 0, 1, 1)],
    ];
    let determinant =
        m[0][0] * cofactors[0][0] + m[0][1] * cofactors[1][0] + m[0][2] * cofactors[2][0];
    let inverse = cofactors.map(|line| line.map(|value| value / determinant));
    (inverse, determinant)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncating_rounds_like_the_library() {
        let halves = (0..1000).map(|whole| whole as f32 + 0.5);
        let halves = halves.flat_map(|half| [half.next_down(), half, half.next_up()]);
        let others = (0..u32::MAX).step_by(9973).map(f32::from_bits);
        for value in halves.chain(others).filter(|value| !value.is_nan()) {
            for value in [value, -value] {
                let rounded = round_by_truncating(value);
                assert_eq!(rounded.to_bits(), value.round().to_bits(), "{value:e}");
            }
        }
    }

    #[test]
    fn gram_adds_products_of_columns() {
        for columns in [1, 36, 109, 181] {
            let width = Gram::width(columns);
            let rows = (0..70 * width)
                .map(|index| {
                    let is_used = index % width < columns;
                    f32::from(u8::from(is_used)) * (index * index % 7) as f32
                })
                .collect::<Vec<_>>();
            let (first, second) = rows.split_at(40 * width);
            let mut sums = Gram::new(columns);
            sums.add(first);
            let mut others = Gram::new(columns);
            others.add(second);
            sums.merge(&others);
            for (index, sum) in sums.into_matrix().iter().enumerate() {
                let (left, right) = (index / width, index % width);
                let products = rows.chunks(width).map(|row| row[left] * row[right]);
                assert!(left > right || *sum == products.sum::<f32>());
            }
        }
    }

    #[test]
    fn area_sums_match_direct_ones() {
        let cell = |column: usize, row: usize| [(column * column + 7 * row) as i32];
        let sums = AreaSums::new((5, 4), cell);
        for (columns, rows) in [(0..5, 0..4), (1..3, 2..3), (2..2, 0..4), (3..9, 1..9)] {
            let direct = rows
                .clone()
                .flat_map(|row| columns.clone().map(move |column| (column, row)))
                .filter(|&(column, row)| column < 5 && row < 4)
                .map(|(column, row)| cell(column, row)[0]);
            assert_eq!(sums.within(columns.clone(), rows), [direct.sum::<i32>()]);
        }
    }

    #[test]
    fn logarithms_match_the_library() {
        for exponent in -40..40 {
            for step in 0..64 {
                let value = 2.0_f32.powi(exponent) * (1.0 + step as f32 / 64.0);
                let error = ln(value) - value.ln();
                assert!(error.abs() <= 3e-7 * value.ln().abs().max(1.0), "{value}");
            }
        }
        assert_eq!(ln(1.0), 0.0);
    }

    #[test]
    fn exponentials_match_the_library() {
        for value in (-400..=400).map(|step| 0.1 * step as f32) {
            assert!((exp(value) / value.exp() - 1.0).abs() < 1e-5, "{value}");
            let exact = (0.5 * value).tanh();
            assert!((certainty(value) - exact).abs() < 1e-6, "{value}");
        }
    }

    #[test]
    fn light_has_the_ends_and_middle_of_srgb() {
        assert_eq!(to_light(0.0), 0.0);
        assert!((to_light(255.0) - 1.0).abs() < 1e-6);
        assert!((to_light(188.0) - 0.5).abs() < 0.01);
    }

    #[test]
    fn dot_adds_every_product_once() {
        let left = (0..21).map(|value| value as f32).collect::<Vec<_>>();
        assert_eq!(dot(&left, &[1.0; 21]), 210.0);
    }

    #[test]
    fn factors_solve_a_symmetric_system() {
        // Only the upper triangle counts.
        let mut matrix = [4.0, 2.0, 1.0, f32::NAN, 5.0, 3.0, f32::NAN, f32::NAN, 6.0];
        factorize(&mut matrix, 3);
        let mut solution = [11.0, 21.0, 25.0];
        substitute(&matrix, &mut solution);
        for (value, expected) in solution.into_iter().zip([1.0, 2.0, 3.0]) {
            assert!((value - expected).abs() < 1e-5, "{solution:?}");
        }
    }

    #[test]
    fn inverse_undoes_the_matrix() {
        let matrix = [[2.0, 0.5, 0.0], [0.5, 3.0, 1.0], [0.0, 1.0, 4.0]];
        let (inverse, determinant) = invert(&matrix);
        assert!((determinant - 21.0).abs() < 1e-4);
        for (row, line) in inverse.iter().enumerate() {
            for column in 0..3 {
                let value = dot(line, &matrix.map(|line| line[column]));
                assert!((value - f32::from(u8::from(row == column))).abs() < 1e-5);
            }
        }
    }
}
