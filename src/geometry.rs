//! Points, quadrilaterals and plane-to-image mapping.

use crate::linear::{dot, invert};

/// Projective map, row by row.
pub(crate) type Matrix = [[f64; 3]; 3];

/// Depth, relative to the origin of a plane, from which on it counts as visible.
const MIN_DEPTH: f32 = 0.05;

/// A 2D point or direction in pixels, modules or lattice units.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Point {
    pub(crate) x: f32,
    pub(crate) y: f32,
}

impl Point {
    pub(crate) const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    pub(crate) fn plus(self, other: Self) -> Self {
        Self::new(self.x + other.x, self.y + other.y)
    }

    pub(crate) fn minus(self, other: Self) -> Self {
        Self::new(self.x - other.x, self.y - other.y)
    }

    pub(crate) fn scaled(self, factor: f32) -> Self {
        Self::new(self.x * factor, self.y * factor)
    }

    pub(crate) fn length(self) -> f32 {
        self.dot(self).sqrt()
    }

    pub(crate) fn dot(self, other: Self) -> f32 {
        self.x * other.x + self.y * other.y
    }

    pub(crate) fn cross(self, other: Self) -> f32 {
        self.x * other.y - self.y * other.x
    }
}

/// Middle value, or infinity if there is none.
pub(crate) fn median(mut values: Vec<f32>) -> f32 {
    values.sort_unstable_by(f32::total_cmp);
    values
        .get(values.len() / 2)
        .copied()
        .unwrap_or(f32::INFINITY)
}

/// Offset, up to half a step, of the peak of a parabola through three values one step apart.
pub(crate) fn vertex(before: f32, middle: f32, after: f32) -> f32 {
    let curvature = before - 2.0 * middle + after;
    if curvature < 0.0 {
        (0.5 * (before - after) / curvature).clamp(-0.5, 0.5)
    } else {
        0.0
    }
}

/// Corners of a convex area, in order around it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Quad(pub(crate) [Point; 4]);

impl Quad {
    /// Length of the longer diagonal.
    pub(crate) fn diagonal(&self) -> f32 {
        let [a, b, c, d] = self.0;
        c.minus(a).length().max(d.minus(b).length())
    }

    /// True if `point` lies inside or on an edge.
    pub(crate) fn contains(&self, point: Point) -> bool {
        let sides: [f32; 4] = std::array::from_fn(|index| {
            let edge = self.0[(index + 1) % 4].minus(self.0[index]);
            edge.cross(point.minus(self.0[index]))
        });
        sides.iter().all(|&side| side >= 0.0) || sides.iter().all(|&side| side <= 0.0)
    }

    /// Where a horizontal line at height `y` enters and leaves the area, if it does.
    pub(crate) fn span(&self, y: f32) -> Option<(f32, f32)> {
        let crossings = (0..4).filter_map(|index| {
            let (a, b) = (self.0[index], self.0[(index + 1) % 4]);
            let is_crossed = (a.y <= y) != (b.y <= y);
            is_crossed.then(|| a.x + (y - a.y) / (b.y - a.y) * (b.x - a.x))
        });
        crossings.fold(None, |span: Option<(f32, f32)>, x| {
            Some(span.map_or((x, x), |(left, right)| (left.min(x), right.max(x))))
        })
    }

    /// Mean of the corners.
    pub(crate) fn center(&self) -> Point {
        self.0
            .iter()
            .fold(Point::default(), |sum, &corner| sum.plus(corner))
            .scaled(0.25)
    }

    /// The same area in an image `factor` times as large.
    pub(crate) fn scaled(&self, factor: f32) -> Self {
        Self(self.0.map(|corner| corner.scaled(factor)))
    }
}

/// Projective map between two planes; the bottom-right coefficient is fixed to one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Homography([f64; 8]);

impl Homography {
    /// Least-squares fit of `pairs` of `(from, to)` points.
    ///
    /// Returns `None` for fewer than four pairs or a degenerate arrangement.
    pub(crate) fn fit(pairs: &[(Point, Point)]) -> Option<Self> {
        (pairs.len() >= 4).then_some(())?;
        Self::fit_with(pairs, (0.0, 0.0))
    }

    /// Least-squares fit that assumes a plane seen from the front unless the pairs show
    /// something else.
    ///
    /// Returns `None` for fewer than two different pairs.
    pub(crate) fn fit_damped(pairs: &[(Point, Point)]) -> Option<Self> {
        /// Squared ratio of the typical error of a position to typical perspective, and to
        /// typical differences between the axes, relative to the size of the arrangement.
        const DAMPING: (f64, f64) = (2e-3, 1e-3);
        (pairs.len() >= 2).then_some(())?;
        Self::fit_with(pairs, DAMPING)
    }

    /// Least-squares fit with penalties for perspective and for stretching or skewing.
    fn fit_with(pairs: &[(Point, Point)], (perspective, skew): (f64, f64)) -> Option<Self> {
        // Centering and scaling both planes keeps the normal equations well conditioned.
        let from = Normalizer::new(pairs.iter().map(|pair| pair.0))?;
        let to = Normalizer::new(pairs.iter().map(|pair| pair.1))?;
        let mut system = [[0.0_f64; 9]; 8];
        system[6][6] = perspective;
        system[7][7] = perspective;
        // The squares of `h[0] - h[4]` and `h[1] + h[3]`.
        for (first, second, sign) in [(0, 4, -1.0), (1, 3, 1.0)] {
            system[first][first] = skew;
            system[second][second] = skew;
            system[first][second] = sign * skew;
            system[second][first] = sign * skew;
        }
        for &(source, target) in pairs {
            let (x, y) = from.apply(source);
            let (u, v) = to.apply(target);
            let rows = [
                [x, y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y, u],
                [0.0, 0.0, 0.0, x, y, 1.0, -v * x, -v * y, v],
            ];
            for row in rows {
                for (line, &factor) in system.iter_mut().zip(&row[..8]) {
                    for (cell, value) in line.iter_mut().zip(row) {
                        *cell += factor * value;
                    }
                }
            }
        }
        let h = solve(system)?;
        // Undo the normalization: inverse(to) * h * from.
        let h = [[h[0], h[1], h[2]], [h[3], h[4], h[5]], [h[6], h[7], 1.0]];
        let result = product(&to.inverse_matrix(), &product(&h, &from.matrix()));
        Self::from_matrix(&result)
    }

    /// Least-squares fit that assumes no perspective if there are too few pairs to show it.
    ///
    /// Returns `None` for fewer than three pairs or a degenerate arrangement.
    pub(crate) fn fit_steadily(pairs: &[(Point, Point)]) -> Option<Self> {
        const MIN_PERSPECTIVE: usize = 12;
        if pairs.len() < MIN_PERSPECTIVE {
            Self::fit_affine(pairs)
        } else {
            Self::fit(pairs)
        }
    }

    /// Least-squares fit without perspective, for few or imprecise pairs.
    ///
    /// Returns `None` for fewer than three pairs or if they lie on a line.
    pub(crate) fn fit_affine(pairs: &[(Point, Point)]) -> Option<Self> {
        let mut square = [[0.0_f32; 3]; 3];
        let mut target = [[0.0_f32; 3]; 2];
        let count = pairs.len().max(1) as f32;
        let sum = pairs
            .iter()
            .fold(Point::default(), |sum, pair| sum.plus(pair.0));
        let middle = sum.scaled(1.0 / count);
        for &(from, to) in pairs {
            let from = from.minus(middle);
            let terms = [from.x, from.y, 1.0];
            for (i, term) in terms.into_iter().enumerate() {
                for (cell, other) in square[i].iter_mut().zip(terms) {
                    *cell += term * other;
                }
                target[0][i] += term * to.x;
                target[1][i] += term * to.y;
            }
        }
        let (inverse, determinant) = invert(&square);
        (determinant > 1e-3).then(|| {
            let row = |target: &[f32; 3]| {
                let [a, b, c] = inverse.map(|line| f64::from(dot(&line, target)));
                let (x, y) = (f64::from(middle.x), f64::from(middle.y));
                [a, b, c - a * x - b * y]
            };
            let ([a, b, c], [d, e, f]) = (row(&target[0]), row(&target[1]));
            Self([a, b, c, d, e, f, 0.0, 0.0])
        })
    }

    /// Maps `point`.
    pub(crate) fn apply(&self, point: Point) -> Point {
        let h = &self.0;
        let (x, y) = (f64::from(point.x), f64::from(point.y));
        let depth = h[6] * x + h[7] * y + 1.0;
        Point::new(
            ((h[0] * x + h[1] * y + h[2]) / depth) as f32,
            ((h[3] * x + h[4] * y + h[5]) / depth) as f32,
        )
    }

    /// Maps `point`, or returns `None` if it lies beyond the plane's horizon.
    pub(crate) fn apply_visible(&self, point: Point) -> Option<Point> {
        let depth = self.0[6] * f64::from(point.x) + self.0[7] * f64::from(point.y) + 1.0;
        (depth > f64::from(MIN_DEPTH)).then(|| self.apply(point))
    }

    /// The map from the second plane to the first, or `None` if there is none.
    pub(crate) fn inverse(&self) -> Option<Self> {
        let [a, b, c, d, e, f, g, h] = self.0;
        Self::from_matrix(&[
            [e - f * h, c * h - b, b * f - c * e],
            [f * g - d, a - c * g, c * d - a * f],
            [d * h - e * g, b * g - a * h, a * e - b * d],
        ])
    }

    /// The same map with the origin of the first plane at `point`, or `None` if it cannot be seen.
    pub(crate) fn moved(&self, point: Point) -> Option<Self> {
        self.apply_visible(point)?;
        let (x, y) = (f64::from(point.x), f64::from(point.y));
        Self::from_matrix(&self.after([[1.0, 0.0, x], [0.0, 1.0, y]], 1.0))
    }

    fn from_matrix(matrix: &Matrix) -> Option<Self> {
        let scale = matrix[2][2];
        (scale.abs() > 1e-12).then(|| {
            Self(std::array::from_fn(|index| {
                matrix[index / 3][index % 3] / scale
            }))
        })
    }

    /// The map that takes `(x, y)` to `scale` times where this one takes
    /// `(a x + b y + c, d x + e y + f)`, for the lines `[a, b, c]` and `[d, e, f]`.
    pub(crate) fn after(&self, [first, second]: [[f64; 3]; 2], scale: f64) -> Matrix {
        let h = &self.0;
        let own = [[h[0], h[1], h[2]], [h[3], h[4], h[5]], [h[6], h[7], 1.0]];
        let [x, y, depth] = product(&own, &[first, second, [0.0, 0.0, 1.0]]);
        [
            x.map(|value| scale * value),
            y.map(|value| scale * value),
            depth,
        ]
    }
}

/// A grid of measured shifts with gaps, treated as a thin elastic sheet.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sheet {
    pub(crate) columns: usize,
    pub(crate) rows: usize,
    /// Nodes per unit of length along both axes.
    pub(crate) density: f32,
}

impl Sheet {
    /// Pull towards zero shift, which only matters far from any measurement.
    const REST: f64 = 1e-5;

    /// The sheet that bends least while staying close to the `measured` shifts, row-major.
    ///
    /// Gaps and edges continue the slope of their surroundings. A higher `stiffness`
    /// averages more noise away but follows sharp bends less closely.
    pub(crate) fn relax(self, measured: &[Option<Point>], stiffness: f32) -> Vec<Point> {
        let pulls = measured
            .iter()
            .map(|shift| Self::REST + if shift.is_some() { 1.0 } else { 0.0 });
        let mut forces = Banded::diagonal(pulls, 2 * self.columns);
        self.add_bending(f64::from(stiffness), &mut forces);
        let shifts = measured
            .iter()
            .map(|shift| shift.map_or([0.0; 2], |shift| [shift.x, shift.y].map(f64::from)))
            .collect::<Vec<_>>();
        forces.solve(shifts)
    }

    /// The sheet that bends least while staying close to the shifts of `pairs` anywhere on it,
    /// each with its position from the first node on.
    pub(crate) fn fit(self, pairs: &[(Point, Point)], stiffness: f32) -> Vec<Point> {
        if self.columns > self.rows {
            // The effort grows with the square of the number of columns.
            let turned = Self {
                columns: self.rows,
                rows: self.columns,
                ..self
            };
            let pairs = pairs
                .iter()
                .map(|&(at, shift)| (Point::new(at.y, at.x), shift))
                .collect::<Vec<_>>();
            let shifts = turned.fit(&pairs, stiffness);
            return (0..shifts.len())
                .map(|index| shifts[index % self.columns * self.rows + index / self.columns])
                .collect();
        }
        let count = self.columns * self.rows;
        let pulls = std::iter::repeat_n(Self::REST, count);
        let mut forces = Banded::diagonal(pulls, 2 * self.columns);
        self.add_bending(f64::from(stiffness), &mut forces);
        let mut shifts = vec![[0.0; 2]; count];
        for &(at, shift) in pairs {
            let at = at.scaled(self.density);
            let cell = |place: f32, count: usize| {
                let first = (place.max(0.0) as usize).min(count.saturating_sub(2));
                (first, f64::from(place - first as f32))
            };
            let ((column, across), (row, down)) = (cell(at.x, self.columns), cell(at.y, self.rows));
            let first = row * self.columns + column;
            let terms = [
                (first, (1.0 - across) * (1.0 - down)),
                (first + 1, across * (1.0 - down)),
                (first + self.columns, (1.0 - across) * down),
                (first + self.columns + 1, across * down),
            ];
            forces.add_square(terms, 1.0);
            for (index, weight) in terms {
                shifts[index][0] += weight * f64::from(shift.x);
                shifts[index][1] += weight * f64::from(shift.y);
            }
        }
        forces.solve(shifts)
    }

    /// Adds `stiffness` times the sheet's bending energy: squared second differences along
    /// rows, columns and, twice, across both.
    fn add_bending(self, stiffness: f64, forces: &mut Banded) {
        let line = self.columns;
        for row in 0..self.rows {
            for column in 0..self.columns {
                let first = row * line + column;
                if column + 2 < self.columns {
                    let bend = [(first, 1.0), (first + 1, -2.0), (first + 2, 1.0)];
                    forces.add_square(bend, stiffness);
                }
                if row + 2 < self.rows {
                    let bend = [(first, 1.0), (first + line, -2.0), (first + 2 * line, 1.0)];
                    forces.add_square(bend, stiffness);
                }
                if column + 1 < self.columns && row + 1 < self.rows {
                    let below = first + line;
                    let twist = [
                        (first, 1.0),
                        (first + 1, -1.0),
                        (below, -1.0),
                        (below + 1, 1.0),
                    ];
                    forces.add_square(twist, 2.0 * stiffness);
                }
            }
        }
    }

    /// Smooth interpolation of `shifts` at a position from the first node on, exact for cubic
    /// curves. Positions outside continue the edge.
    pub(crate) fn interpolate(self, shifts: &[Point], at: Point) -> Point {
        let at = at.scaled(self.density);
        let (first_column, across, columns) = cubic_weights(at.x, self.columns);
        let (first_row, down, rows) = cubic_weights(at.y, self.rows);
        let mut sum = Point::default();
        for (row, weight) in down[..rows].iter().enumerate() {
            let start = (first_row + row) * self.columns + first_column;
            let line = shifts[start..start + columns]
                .iter()
                .zip(&across)
                .fold(Point::default(), |sum, (shift, &share)| {
                    sum.plus(shift.scaled(share))
                });
            sum = sum.plus(line.scaled(*weight));
        }
        sum
    }
}

/// Upper half of a symmetric matrix that is zero farther than `band` from its diagonal.
struct Banded {
    band: usize,
    /// Blocks per row.
    width: usize,
    /// Row by row, each from its diagonal on. At least one block of zeros follows, so that
    /// loops over the whole blocks from any place in a row miss nothing.
    cells: Vec<[f64; 4]>,
}

impl Banded {
    fn diagonal(values: impl ExactSizeIterator<Item = f64>, band: usize) -> Self {
        let width = (band + 1).div_ceil(4) + 1;
        // Rows are eliminated in pairs, so an unrelated one may follow the last.
        let mut cells = vec![[0.0; 4]; values.len().next_multiple_of(2) * width];
        let diagonal = values.chain(std::iter::once(1.0));
        for (row, value) in cells.chunks_exact_mut(width).zip(diagonal) {
            row[0][0] = value;
        }
        Self { band, width, cells }
    }

    /// Adds the second derivatives of `scale / 2` times the square of a weighted sum. Its
    /// `terms` are positions, in order, and their weights.
    fn add_square<const N: usize>(&mut self, terms: [(usize, f64); N], scale: f64) {
        let cells = self.cells.as_flattened_mut();
        for (index, &(row, weight)) in terms.iter().enumerate() {
            for &(column, other) in &terms[index..] {
                cells[row * 4 * self.width + column - row] += scale * weight * other;
            }
        }
    }

    /// The vectors that this matrix, which must be positive, maps to `values`.
    fn solve(mut self, mut values: Vec<[f64; 2]>) -> Vec<Point> {
        let count = values.len();
        values.resize(count.next_multiple_of(2), [0.0; 2]);
        for first in (0..count).step_by(2) {
            let (pair, below) = self.cells[first * self.width..].split_at_mut(2 * self.width);
            let (upper, lower) = pair.split_at_mut(self.width);
            let (upper, lower) = (upper.as_flattened_mut(), lower.as_flattened_mut());
            let (known, rest) = values[first..].split_at_mut(2);
            normalize(upper, &mut known[0]);
            let factor = upper[1];
            for (cell, above) in lower.iter_mut().zip(&upper[1..]) {
                *cell -= factor * above;
            }
            known[1] = [0, 1].map(|axis| known[1][axis] - factor * known[0][axis]);
            normalize(lower, &mut known[1]);
            let below = below.chunks_exact_mut(self.width).zip(rest);
            for (index, (row, value)) in below.take(self.band).enumerate() {
                let (upper, lower) = (&upper[index + 2..], &lower[index + 1..]);
                eliminate(row, upper, lower);
                *value = [0, 1].map(|axis| {
                    value[axis] - upper[0] * known[0][axis] - lower[0] * known[1][axis]
                });
            }
        }
        for (index, row) in self.cells.chunks_exact(self.width).enumerate().rev() {
            let row = row.as_flattened();
            let (value, below) = values[index..].split_at_mut(1);
            let mut sums = [[0.0; 2]; 4];
            let below = below.chunks(4).zip(row[1..=self.band].chunks(4));
            for (values, factors) in below {
                for ((sum, value), factor) in sums.iter_mut().zip(values).zip(factors) {
                    *sum = [sum[0] + factor * value[0], sum[1] + factor * value[1]];
                }
            }
            value[0] = [0, 1].map(|axis| {
                (value[0][axis] - sums.iter().map(|sum| sum[axis]).sum::<f64>()) / row[0]
            });
        }
        let points = values.into_iter().take(count);
        points
            .map(|[x, y]| Point::new(x as f32, y as f32))
            .collect()
    }
}

/// Divides an equation by the square root of its first coefficient.
fn normalize(row: &mut [f64], value: &mut [f64; 2]) {
    let scale = 1.0 / row[0].sqrt();
    row.iter_mut().for_each(|cell| *cell *= scale);
    *value = value.map(|value| value * scale);
}

/// Subtracts two rows from `target`, each times its own first element.
fn eliminate(target: &mut [[f64; 4]], first: &[f64], second: &[f64]) {
    let factors = (first[0], second[0]);
    let sources = first.as_chunks::<4>().0.iter();
    for (target, (a, b)) in target
        .iter_mut()
        .zip(sources.zip(second.as_chunks::<4>().0))
    {
        *target =
            std::array::from_fn(|lane| target[lane] - factors.0 * a[lane] - factors.1 * b[lane]);
    }
}

/// Evenly spaced positions.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Steps {
    pub(crate) first: f32,
    pub(crate) step: f32,
    pub(crate) count: usize,
}

impl Steps {
    fn scaled(self, factor: f32) -> Self {
        Self {
            first: factor * self.first,
            step: factor * self.step,
            ..self
        }
    }

    fn weights(self, nodes: usize) -> Vec<(usize, [f32; 4], usize)> {
        (0..self.count)
            .map(|index| cubic_weights(self.first + self.step * index as f32, nodes))
            .collect()
    }
}

/// Maps a regular grid of points to pixels: a plane plus the shifts of an elastic sheet.
///
/// Faster than mapping one point after another, because the points of a row or column share
/// most of the work.
pub(crate) struct Raster {
    /// Column, row and one to pixels and depth.
    plane: [[f32; 3]; 3],
    sheet: Sheet,
    shifts: Vec<Point>,
    columns: Vec<(usize, [f32; 4], usize)>,
    rows: Vec<(usize, [f32; 4], usize)>,
}

impl Raster {
    /// Prepares a grid of points at `columns` and `rows`, counted from the first
    /// node of the `sheet` on, with the given `shifts`.
    ///
    /// `plane` maps the same positions to pixels without the shifts.
    pub(crate) fn new(
        plane: &Matrix,
        sheet: Sheet,
        shifts: Vec<Point>,
        (columns, rows): (Steps, Steps),
    ) -> Self {
        let to_nodes = [
            [f64::from(columns.step), 0.0, f64::from(columns.first)],
            [0.0, f64::from(rows.step), f64::from(rows.first)],
            [0.0, 0.0, 1.0],
        ];
        let plane = product(plane, &to_nodes);
        Self {
            plane: plane.map(|line| line.map(|value| value as f32)),
            sheet,
            shifts,
            columns: columns.scaled(sheet.density).weights(sheet.columns),
            rows: rows.scaled(sheet.density).weights(sheet.rows),
        }
    }

    /// Pixels of all points in one row. Points beyond the plane's horizon are not a number.
    pub(crate) fn row(&self, row: usize) -> Vec<Point> {
        let (first, down, count) = self.rows[row];
        let mut nodes = vec![[0.0; 2]; self.sheet.columns];
        let lines = self.shifts.chunks_exact(self.sheet.columns).skip(first);
        for (line, weight) in lines.zip(&down[..count]) {
            for (node, shift) in nodes.iter_mut().zip(line) {
                *node = [node[0] + weight * shift.x, node[1] + weight * shift.y];
            }
        }
        let start = self.plane.map(|line| line[1] * row as f32 + line[2]);
        let step = self.plane.map(|line| line[0]);
        let mut points = (0..self.columns.len())
            .map(|column| {
                let [x, y, depth] = [0, 1, 2].map(|axis| start[axis] + step[axis] * column as f32);
                let scale = if depth > MIN_DEPTH {
                    1.0 / depth
                } else {
                    f32::NAN
                };
                Point::new(x * scale, y * scale)
            })
            .collect::<Vec<_>>();
        for (point, &(first, across, count)) in points.iter_mut().zip(&self.columns) {
            for (node, weight) in nodes[first..first + count].iter().zip(across) {
                *point = point.plus(Point::new(node[0], node[1]).scaled(weight));
            }
        }
        points
    }
}

/// First node, weights and number of nodes that interpolate at `position` among `count`
/// evenly spaced nodes.
fn cubic_weights(position: f32, count: usize) -> (usize, [f32; 4], usize) {
    let nodes = count.min(4);
    let cell = (position.max(0.0) as usize).min(count.saturating_sub(2));
    let first = cell.saturating_sub(1).min(count - nodes);
    // Extrapolation is limited to a fraction of a step, which symbols need at their edge.
    let x = position.clamp(-0.2, count as f32 - 0.8) - first as f32;
    let mut weights = [0.0; 4];
    for (node, weight) in weights[..nodes].iter_mut().enumerate() {
        *weight = (0..nodes)
            .filter(|&other| other != node)
            .map(|other| (x - other as f32) / (node as f32 - other as f32))
            .product();
    }
    (first, weights, nodes)
}

fn product(left: &Matrix, right: &Matrix) -> Matrix {
    std::array::from_fn(|row| {
        std::array::from_fn(|column| (0..3).map(|k| left[row][k] * right[k][column]).sum())
    })
}

/// Shift and scale that center a point set at the origin with unit spread.
struct Normalizer {
    center: (f64, f64),
    scale: f64,
}

impl Normalizer {
    fn new(points: impl Iterator<Item = Point> + Clone) -> Option<Self> {
        let count = points.clone().count() as f64;
        let sum = points.clone().fold((0.0, 0.0), |sum, point| {
            (sum.0 + f64::from(point.x), sum.1 + f64::from(point.y))
        });
        let center = (sum.0 / count, sum.1 / count);
        let spread = points
            .map(|p| (f64::from(p.x) - center.0).hypot(f64::from(p.y) - center.1))
            .sum::<f64>()
            / count;
        (spread > 1e-9).then(|| Self {
            center,
            scale: 1.0 / spread,
        })
    }

    fn apply(&self, point: Point) -> (f64, f64) {
        (
            (f64::from(point.x) - self.center.0) * self.scale,
            (f64::from(point.y) - self.center.1) * self.scale,
        )
    }

    fn matrix(&self) -> Matrix {
        let (s, (cx, cy)) = (self.scale, self.center);
        [[s, 0.0, -s * cx], [0.0, s, -s * cy], [0.0, 0.0, 1.0]]
    }

    fn inverse_matrix(&self) -> Matrix {
        let (s, (cx, cy)) = (1.0 / self.scale, self.center);
        [[s, 0.0, cx], [0.0, s, cy], [0.0, 0.0, 1.0]]
    }
}

/// Solves an 8x8 linear system given as an augmented matrix.
fn solve(mut system: [[f64; 9]; 8]) -> Option<[f64; 8]> {
    for pivot in 0..8 {
        let best = (pivot..8)
            .max_by(|&a, &b| system[a][pivot].abs().total_cmp(&system[b][pivot].abs()))?;
        if system[best][pivot].abs() < 1e-12 {
            return None;
        }
        system.swap(pivot, best);
        let lead = system[pivot];
        for row in system.iter_mut().skip(pivot + 1) {
            let factor = row[pivot] / lead[pivot];
            for (cell, value) in row.iter_mut().zip(lead) {
                *cell -= factor * value;
            }
        }
    }
    let mut solution = [0.0; 8];
    for row in (0..8).rev() {
        let known = (row + 1..8)
            .map(|column| system[row][column] * solution[column])
            .sum::<f64>();
        solution[row] = (system[row][8] - known) / system[row][row];
    }
    Some(solution)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn banded_systems_are_solved() {
        for (size, band) in [(1, 0), (2, 1), (9, 4), (30, 6), (31, 6), (70, 21), (40, 39)] {
            let mut matrix = Banded::diagonal(vec![0.01; size].into_iter(), band);
            for index in 0..size - band {
                let middle = index + band.min(1);
                matrix.add_square([(index, 1.0), (middle, -2.0), (index + band, 1.5)], 0.7);
            }
            let truth = |index: usize| [(index as f64).sin(), index as f64 - 10.0];
            let cell = |a: usize, b: usize| {
                let (row, column) = (a.min(b), a.max(b));
                let row = matrix.cells[row * matrix.width..][..matrix.width].as_flattened();
                row.get(column - a.min(b)).copied().unwrap_or(0.0)
            };
            let values = (0..size)
                .map(|row| {
                    [0, 1].map(|axis| {
                        (0..size)
                            .map(|column| cell(row, column) * truth(column)[axis])
                            .sum()
                    })
                })
                .collect::<Vec<[f64; 2]>>();
            let solution = matrix.solve(values);
            assert_eq!(solution.len(), size);
            for (index, point) in solution.into_iter().enumerate() {
                assert!((f64::from(point.x) - truth(index)[0]).abs() < 1e-5);
                assert!((f64::from(point.y) - truth(index)[1]).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn vertex_finds_the_peak_of_a_parabola() {
        let parabola = |x: f32| 3.0 - 2.0 * (x - 0.3).powi(2);
        let peak = vertex(parabola(-1.0), parabola(0.0), parabola(1.0));
        assert!((peak - 0.3).abs() < 1e-5);
        assert_eq!(vertex(1.0, 1.0, 1.0), 0.0);
    }

    #[test]
    fn fit_recovers_a_perspective_map() {
        let truth = Homography([1.2, 0.1, 40.0, -0.2, 0.9, 15.0, 0.001, -0.0005]);
        let pairs = (0..25)
            .map(|index| Point::new((index % 5) as f32 * 20.0, (index / 5) as f32 * 20.0))
            .map(|point| (point, truth.apply(point)))
            .collect::<Vec<_>>();
        let fitted = Homography::fit(&pairs).expect("a grid is not degenerate");
        let probe = Point::new(33.0, 71.0);
        assert!(fitted.apply(probe).minus(truth.apply(probe)).length() < 1e-2);
    }

    #[test]
    fn few_pairs_are_fitted_without_perspective() {
        let truth = Homography([1.2, 0.1, 40.0, -0.2, 0.9, 15.0, 0.0, 0.0]);
        let pairs = [(0.0, 0.0), (90.0, 5.0), (20.0, 70.0), (60.0, 60.0)]
            .map(|(x, y)| Point::new(x, y))
            .map(|point| (point, truth.apply(point)));
        let fitted = Homography::fit_steadily(&pairs).expect("not on a line");
        let far = Point::new(500.0, -300.0);
        assert!(fitted.apply(far).minus(truth.apply(far)).length() < 0.05);
        assert!(Homography::fit_steadily(&pairs[..2]).is_none());
        let line = [0.0, 1.0, 2.0].map(|x| (Point::new(x, x), Point::new(x, 0.0)));
        assert!(Homography::fit_affine(&line).is_none());
    }

    #[test]
    fn quads_contain_their_center_in_either_direction() {
        let corners =
            [(0.0, 0.0), (9.0, 1.0), (8.0, 7.0), (1.0, 6.0)].map(|(x, y)| Point::new(x, y));
        let mut reversed = corners;
        reversed.reverse();
        for quad in [Quad(corners), Quad(reversed)] {
            assert!(quad.contains(quad.center()));
            assert!((quad.diagonal() - 113.0_f32.sqrt()).abs() < 1e-4);
            assert!(quad.contains(corners[0]));
            assert!(!quad.contains(Point::new(9.0, 8.0)));
            assert!(quad.scaled(2.0).contains(Point::new(15.0, 13.0)));
            let (left, right) = quad.span(4.0).expect("a part of the line is inside");
            assert!((left - 2.0 / 3.0).abs() < 1e-3 && (right - 8.5).abs() < 1e-3);
            assert_eq!(quad.span(7.5), None);
        }
    }

    #[test]
    fn a_sheet_continues_its_slope_and_interpolates_curves() {
        let sheet = Sheet {
            columns: 7,
            rows: 6,
            density: 1.0,
        };
        let slope = |column: usize, row: usize| {
            Point::new(column as f32 - 0.5 * row as f32, 0.25 * row as f32)
        };
        let measured = (0..42)
            .map(|index| (index % 7, index / 7))
            .map(|(column, row)| (column < 4 && row != 2).then(|| slope(column, row)))
            .collect::<Vec<_>>();
        let relaxed = sheet.relax(&measured, 0.05);
        let error = relaxed[41].minus(slope(6, 5)).length();
        assert!(error < 0.1, "{error}");
        let curve = |x: f32, y: f32| Point::new(0.1 * x * x * x - y, y * y);
        let shifts = (0..42)
            .map(|index| curve((index % 7) as f32, (index / 7) as f32))
            .collect::<Vec<_>>();
        for (x, y) in [(3.4, 2.7), (0.2, 4.9), (6.1, -0.1)] {
            let found = sheet.interpolate(&shifts, Point::new(x, y));
            assert!(found.minus(curve(x, y)).length() < 1e-3);
        }
    }

    #[test]
    fn collinear_points_are_rejected() {
        let pairs = (0..6)
            .map(|index| Point::new(index as f32, 2.0 * index as f32))
            .map(|point| (point, point))
            .collect::<Vec<_>>();
        assert!(Homography::fit(&pairs).is_none());
    }

    #[test]
    fn rasters_match_single_points() {
        let plane = Homography([12.0, 1.0, 40.0, -2.0, 9.0, 15.0, 0.01, -0.02]);
        let sheet = Sheet {
            columns: 5,
            rows: 4,
            density: 1.0,
        };
        let shifts = (0..20)
            .map(|index| Point::new((index % 3) as f32, (index % 7) as f32))
            .collect::<Vec<_>>();
        let steps = |first: f32, count: usize| Steps {
            first,
            step: 0.3,
            count,
        };
        let turn = [[0.0, -1.0, 3.0], [1.0, 0.0, 0.5]];
        let raster = Raster::new(
            &plane.after(turn, 2.0),
            sheet,
            shifts.clone(),
            (steps(-0.1, 14), steps(0.2, 9)),
        );
        for row in 0..9 {
            for (column, point) in raster.row(row).into_iter().enumerate() {
                let at = Point::new(0.3 * column as f32 - 0.1, 0.3 * row as f32 + 0.2);
                let flat = plane.apply(Point::new(3.0 - at.y, at.x + 0.5));
                let expected = flat.scaled(2.0).plus(sheet.interpolate(&shifts, at));
                assert!(point.minus(expected).length() < 1e-3, "{point:?}");
            }
        }
        let steep = Homography([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, -0.5, 0.0]);
        let raster = Raster::new(
            &steep.after([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], 1.0),
            sheet,
            shifts,
            (steps(0.0, 9), steps(0.0, 1)),
        );
        let is_visible = raster.row(0).into_iter().map(|point| !point.x.is_nan());
        assert_eq!(is_visible.filter(|&visible| visible).count(), 7);
    }

    #[test]
    fn damped_fits_need_only_two_pairs() {
        let turned = |x: f32, y: f32| Point::new(3.0 * x - 4.0 * y + 7.0, 4.0 * x + 3.0 * y - 2.0);
        let pairs = [(0.0, 0.0), (2.0, 1.0)].map(|(x, y)| (Point::new(x, y), turned(x, y)));

        let map = Homography::fit_damped(&pairs).expect("two pairs");

        assert!(
            map.apply(Point::new(-1.0, 3.0))
                .minus(turned(-1.0, 3.0))
                .length()
                < 1e-2
        );
        assert!(Homography::fit_damped(&pairs[..1]).is_none());
    }

    #[test]
    fn homographies_are_inverted_and_moved() {
        let corners = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)];
        let places = [(10.0, 20.0), (90.0, 30.0), (70.0, 80.0), (15.0, 95.0)];
        let point = |(x, y): (f32, f32)| Point::new(x, y);
        let pairs = std::array::from_fn::<_, 4, _>(|i| (point(corners[i]), point(places[i])));
        let map = Homography::fit(&pairs).expect("four corners");

        let inverse = map.inverse().expect("not degenerate");
        let moved = map.moved(point((0.25, 0.5))).expect("in sight");

        let at = point((0.6, 0.3));
        assert!(inverse.apply(map.apply(at)).minus(at).length() < 1e-4);
        let expected = map.apply(at.plus(point((0.25, 0.5))));
        assert!(moved.apply(at).minus(expected).length() < 1e-3);
    }

    #[test]
    fn sheets_fit_scattered_shifts() {
        let sheet = Sheet {
            columns: 10,
            rows: 7,
            density: 3.0,
        };
        let shift = |at: Point| Point::new(at.x * at.x, 0.5 * at.y - at.x);
        let places = (0..60).map(|i| Point::new((i * 7 % 60) as f32 / 20.0, i as f32 / 30.0));
        let pairs = places.map(|at| (at, shift(at))).collect::<Vec<_>>();

        let shifts = sheet.fit(&pairs, 0.001);

        for at in [(0.4, 0.3), (1.5, 1.0), (2.6, 1.7)].map(|(x, y)| Point::new(x, y)) {
            let error = sheet.interpolate(&shifts, at).minus(shift(at)).length();
            assert!(error < 0.05, "{at:?} {error}");
        }
    }

    #[test]
    fn wide_sheets_fit_like_tall_ones() {
        let turn = |at: Point| Point::new(at.y, at.x);
        let wide = Sheet {
            columns: 4000,
            rows: 4,
            density: 1.0,
        };
        let tall = Sheet {
            columns: wide.rows,
            rows: wide.columns,
            ..wide
        };
        let pairs = (0..200)
            .map(|i| Point::new(i as f32 * 19.7, (i * 7 % 30) as f32 / 10.0))
            .map(|at| (at, Point::new((at.x / 90.0).sin(), at.y)))
            .collect::<Vec<_>>();
        let turned = pairs.iter().map(|&(at, shift)| (turn(at), shift));

        let across = wide.fit(&pairs, 0.01);
        let down = tall.fit(&turned.collect::<Vec<_>>(), 0.01);

        for &(at, _) in &pairs {
            let difference = wide
                .interpolate(&across, at)
                .minus(tall.interpolate(&down, turn(at)));
            assert!(difference.length() < 1e-4, "{at:?} {difference:?}");
        }
    }
}
