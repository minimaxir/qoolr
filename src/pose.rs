//! Finds lattices through a few scattered crossings.
//!
//! Between stickers and strokes hardly any two neighboring anchors survive, and on steep photos
//! neighbors look unlike a square. So every plausible small group of crossings is taken for a
//! part of a flat lattice, which tells where all other anchors have to be.

use std::cmp::Reverse;
use std::collections::BTreeSet;

use crate::parallel::prelude::*;
use image::RgbImage;

use crate::detect::{
    Crossing, Lattice, MAX_COORDINATE, Neighborhood, Placed, Scale, agreement, axes_at,
    diagonal_turn, node, nodes_around, placed_pairs, unit,
};
use crate::geometry::{Homography, Point, median};
use crate::grid::{Anchorage, Windows, anchor_agreement};
use crate::layout::Pitch;
use crate::locate::anchor_nats;

/// Strongest crossings that lattices start from.
const SEEDS: usize = 64;
/// Crossings around a seed that are combined with it.
const PARTNERS: usize = 24;
/// The same for corners, which need two of them.
const NEIGHBORS: usize = 12;
/// Corners tried per seed.
const CORNERS: usize = 24;
/// Groups per seed that are extended to the end: those with the most crossings next to them.
const GROWN_STARTS: usize = 12;
/// Fewest crossings of a lattice.
const MIN_PLACED: usize = 3;
/// Fewest crossings among which some can be told to be strays.
const MIN_JUDGED: usize = 5;
/// Offsets, in lattice steps, between two anchors that are not too far apart.
const OFFSETS: [(i32, i32); 6] = [(1, 0), (1, 1), (2, 0), (2, 1), (1, 2), (2, 2)];
/// Shortest and longest lattice step, relative to the smallest and largest module of a scale.
/// Steep photos shorten steps along one axis.
const STEPS: (f32, f32) = (0.45, 1.6);

/// Crossings on a common lattice.
#[derive(Debug, Clone, PartialEq)]
struct Pose {
    placed: Placed,
    /// Evidence, in nats, that there are anchors at its nodes.
    score: f32,
}

/// Lists the most plausible lattices through few of the `crossings`, best first.
///
/// # Arguments
///
/// * `crossings` - Crossings of `image`, strongest first.
/// * `scale` - Module sizes to look for.
/// * `least_module` - Smallest module, in pixels, that is worth looking for.
/// * `image` - The photo, and its windows, which continue the lattices.
pub(crate) fn find_poses(
    crossings: &[Crossing],
    scale: Scale,
    least_module: f32,
    (image, windows): (&RgbImage, &Windows),
) -> Vec<Anchorage> {
    /// Most lattices.
    const LIMIT: usize = 6;
    let modules = (
        (STEPS.0 * scale.module_range.0).max(least_module),
        STEPS.1 * scale.module_range.1,
    );
    let [smallest, .., largest] = Pitch::ALL.map(|pitch| pitch.modules() as f32);
    let steps = (modules.0 * smallest, modules.1 * largest);
    let neighborhood = Neighborhood::new(crossings, 0.5 * steps.0);
    let mut poses = (0..crossings.len().min(SEEDS))
        .into_par_iter()
        .filter_map(|seed| {
            let mut starts = starts(&neighborhood, seed, steps)
                .into_iter()
                .filter_map(|start| widened(&neighborhood, &start))
                .collect::<Vec<_>>();
            starts.sort_by_key(|start| Reverse(start.len()));
            starts.truncate(GROWN_STARTS);
            starts
                .into_iter()
                .filter_map(|start| grow(&neighborhood, start, image))
                .max_by(|a, b| a.score.total_cmp(&b.score))
        })
        .collect::<Vec<_>>();
    poses.sort_by(|a, b| b.score.total_cmp(&a.score));
    keep_different(&mut poses, crossings.len());
    poses.truncate(LIMIT);
    poses
        .into_par_iter()
        .flat_map_iter(|pose| {
            let pose = bend(&neighborhood, &pose, image)
                .filter(|bent| bent.score > pose.score)
                .unwrap_or(pose);
            let pairs = placed_pairs(&neighborhood, &pose.placed);
            Pitch::ALL.into_iter().filter_map(move |pitch| {
                let surface = windows.surface_from(pairs.clone(), pitch)?;
                Anchorage::around((&surface, pitch), pose.placed.keys(), image)
            })
        })
        .collect()
}

/// Removes `poses` that mostly repeat better ones. `crossings` is the number of crossings.
fn keep_different(poses: &mut Vec<Pose>, crossings: usize) {
    let mut is_covered = vec![false; crossings];
    poses.retain(|pose| {
        let members = pose.placed.values();
        let known = members
            .filter(|&&index| std::mem::replace(&mut is_covered[index], true))
            .count();
        3 * known < 2 * pose.placed.len()
    });
}

/// Small groups of crossings around a `seed` that may be neighbors on a lattice whose steps have
/// lengths within `steps`.
fn starts(neighborhood: &Neighborhood, seed: usize, steps: (f32, f32)) -> Vec<Placed> {
    let crossings = neighborhood.crossings;
    let origin = &crossings[seed];
    let mut near = neighborhood
        .within(origin.position, 2.0 * std::f32::consts::SQRT_2 * steps.1)
        .filter(|&(offset, _)| offset.length() >= steps.0)
        .collect::<Vec<_>>();
    // Indices are ordered by strength.
    near.sort_unstable_by_key(|&(_, index)| index);
    let partners = near.iter().take(PARTNERS);
    let mut starts = partners
        .flat_map(|partner| OFFSETS.map(|offset| (partner, offset)))
        .filter(|&(&(offset, other), (columns, rows))| {
            let (along, across) = (columns as f32, rows as f32);
            let square = along * along + across * across;
            // One lattice step along the first axis if both axes look equally long.
            let u = Point::new(
                offset.x * along + offset.y * across,
                offset.y * along - offset.x * across,
            )
            .scaled(1.0 / square);
            let diagonal = diagonal_turn((unit(u), unit(Point::new(-u.y, u.x))));
            (steps.0..steps.1).contains(&u.length())
                && [seed, other]
                    .iter()
                    .all(|&index| agreement(diagonal, crossings[index].turn) >= 0.5)
        })
        .map(|(&(_, other), offset)| Placed::from([((0, 0), seed), (offset, other)]))
        .collect::<Vec<_>>();
    near.retain(|(offset, _)| offset.length() < steps.1);
    near.truncate(NEIGHBORS);
    starts.extend(corners(neighborhood, seed, &near));
    starts
}

/// Corners between a `seed` and pairs of crossings `near` it, with and without the fourth one.
fn corners(neighborhood: &Neighborhood, seed: usize, near: &[(Point, usize)]) -> Vec<Placed> {
    /// Least sine of the angle between both edges.
    const MIN_SINE: f32 = 0.35;
    /// Largest ratio of their lengths.
    const MAX_RATIO: f32 = 3.3;
    /// Least agreement of the crossing with the edges.
    const MIN_AGREEMENT: f32 = 0.3;
    /// Farthest the fourth crossing may lie from its place, as a share of the shorter edge.
    const TOLERANCE: f32 = 0.35;
    let origin = &neighborhood.crossings[seed];
    let mut corners = near
        .iter()
        .flat_map(|right| near.iter().map(move |below| (right, below)))
        .filter(|((u, _), (v, _))| {
            let ratio = u.length() / v.length();
            let (u, v) = (unit(*u), unit(*v));
            u.cross(v) >= MIN_SINE
                && (1.0 / MAX_RATIO..MAX_RATIO).contains(&ratio)
                && agreement(diagonal_turn((u, v)), origin.turn) >= MIN_AGREEMENT
        })
        .collect::<Vec<_>>();
    corners.sort_unstable_by_key(|((_, right), (_, below))| (right.max(below), right, below));
    corners.truncate(CORNERS);
    corners
        .into_iter()
        .flat_map(|(&(u, right), &(v, below))| {
            let placed = Placed::from([((0, 0), seed), ((1, 0), right), ((0, 1), below)]);
            let radius = TOLERANCE * u.length().min(v.length());
            let fourth = neighborhood
                .within(origin.position.plus(u).plus(v), radius)
                .map(|(_, index)| index)
                .min();
            let square = fourth.map(|fourth| {
                let mut square = placed.clone();
                square.insert((1, 1), fourth);
                square
            });
            square.into_iter().chain([placed])
        })
        .collect()
}

/// Adds the crossings next to a small group of them that lie on the same plane.
fn widened(neighborhood: &Neighborhood, start: &Placed) -> Option<Placed> {
    /// Allowed distance from the prediction, as a share of the lattice step.
    const TOLERANCE: f32 = 0.13;
    let plane = Homography::fit_damped(&placed_pairs(neighborhood, start))?;
    Some(extended(neighborhood, start, TOLERANCE, |point| {
        plane.apply_visible(point)
    }))
}

/// Extends a group of crossings on a plane, or returns `None` if it stays too small.
fn grow(neighborhood: &Neighborhood, start: Placed, image: &RgbImage) -> Option<Pose> {
    /// Allowed distance from the prediction in each round, as a share of the lattice step.
    const TOLERANCES: [f32; 5] = [0.09, 0.09, 0.07, 0.05, 0.05];
    let (mut placed, mut plane) = without_strays(neighborhood, start)?;
    for tolerance in TOLERANCES {
        let next = extended(neighborhood, &placed, tolerance, |point| {
            plane.apply_visible(point)
        });
        if next == placed {
            break;
        }
        (placed, plane) = without_strays(neighborhood, next)?;
    }
    (placed.len() >= MIN_PLACED).then(|| {
        let score = score(&placed, image, |point| plane.apply_visible(point));
        Pose { placed, score }
    })
}

/// Fits a plane to the `placed` crossings and drops those that fit much worse than the others,
/// which are look-alikes next to a covered anchor.
fn without_strays(neighborhood: &Neighborhood, mut placed: Placed) -> Option<(Placed, Homography)> {
    const ROUNDS: usize = 2;
    let mut plane = Homography::fit_damped(&placed_pairs(neighborhood, &placed))?;
    for _ in 0..ROUNDS {
        if placed.len() < MIN_JUDGED {
            break;
        }
        let error = |key: (i32, i32), index: usize| {
            let expected = plane.apply(node(key));
            neighborhood.crossings[index]
                .position
                .minus(expected)
                .length()
        };
        let typical = median(
            placed
                .iter()
                .map(|(&key, &index)| error(key, index))
                .collect(),
        );
        let before = placed.len();
        placed.retain(|&key, &mut index| error(key, index) <= 3.0 * typical + 0.3);
        if placed.len() == before {
            break;
        }
        plane = Homography::fit_damped(&placed_pairs(neighborhood, &placed))?;
    }
    Some((placed, plane))
}

/// Extends a flat lattice along a bent surface, or returns `None` if that adds no crossing.
fn bend(neighborhood: &Neighborhood, pose: &Pose, image: &RgbImage) -> Option<Pose> {
    const ROUNDS: usize = 4;
    const TOLERANCE: f32 = 0.14;
    let mut placed = pose.placed.clone();
    let mut surface = Lattice::through(&placed_pairs(neighborhood, &placed))?;
    for _ in 0..ROUNDS {
        let next = extended(neighborhood, &placed, TOLERANCE, |point| {
            surface.visible_pixel(point)
        });
        if next == placed || next.len() < placed.len() {
            break;
        }
        placed = next;
        surface = Lattice::through(&placed_pairs(neighborhood, &placed))?;
    }
    (placed.len() > pose.placed.len()).then(|| {
        let score = score(&placed, image, |point| surface.visible_pixel(point));
        Pose { placed, score }
    })
}

/// The crossings at and next to the nodes of `placed` that lie where `pixel` puts them, up to a
/// `tolerance` in lattice steps.
fn extended(
    neighborhood: &Neighborhood,
    placed: &Placed,
    tolerance: f32,
    pixel: impl Fn(Point) -> Option<Point>,
) -> Placed {
    let nodes = nodes_near(placed);
    let mut used = BTreeSet::new();
    nodes
        .into_iter()
        .filter(|(column, row)| column.abs().max(row.abs()) <= MAX_COORDINATE)
        .filter_map(|key| {
            pixel(node(key))?;
            let (predicted, axes) = axes_at(key, |point| pixel(point).unwrap_or_default());
            let all = neighborhood.crossings.len();
            let index = neighborhood.anchor_near(predicted, axes, tolerance, all)?;
            used.insert(index).then_some((key, index))
        })
        .collect()
}

/// Evidence, in nats, that there are anchors at and next to the nodes of `placed`.
fn score(placed: &Placed, image: &RgbImage, pixel: impl Fn(Point) -> Option<Point>) -> f32 {
    nodes_near(placed)
        .into_iter()
        .filter_map(|key| anchor_agreement(image, &pixel, node(key)))
        .map(|agreement| {
            let [positive, negative] = anchor_nats(agreement);
            positive.max(negative)
        })
        .sum()
}

/// The nodes of `placed` and their neighbors.
fn nodes_near(placed: &Placed) -> BTreeSet<(i32, i32)> {
    placed
        .keys()
        .flat_map(|&key| nodes_around(key, 1))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::SCALES;

    const STEP: f32 = 45.0;

    /// Crossings at some `nodes` of a turned lattice, and what they look like.
    fn scene(nodes: &[(i32, i32)]) -> (Vec<Crossing>, RgbImage) {
        let (sin, cos) = 0.3_f32.sin_cos();
        let place = |(column, row): (i32, i32)| {
            let (x, y) = (STEP * column as f32, STEP * row as f32);
            Point::new(120.0 + cos * x - sin * y, 60.0 + sin * x + cos * y)
        };
        let axis = 0.3 + std::f32::consts::FRAC_PI_4;
        let crossings = nodes
            .iter()
            .map(|&key| Crossing::new(place(key), axis, 1.0))
            .collect();
        let image = RgbImage::from_fn(420, 420, |x, y| {
            let at = Point::new(x as f32 + 0.5, y as f32 + 0.5);
            let quadrant = nodes.iter().find_map(|&key| {
                let offset = at.minus(place(key));
                let (u, v) = (
                    cos * offset.x + sin * offset.y,
                    cos * offset.y - sin * offset.x,
                );
                (u.abs().max(v.abs()) < STEP / 9.0).then_some((u > 0.0) == (v > 0.0))
            });
            image::Rgb([quadrant.map_or(128, |is_bright| if is_bright { 250 } else { 10 }); 3])
        });
        (crossings, image)
    }

    #[test]
    fn scattered_anchors_form_a_lattice() {
        // No two of them are direct neighbors.
        let nodes = [(0, 0), (1, 1), (2, 0), (3, 1), (2, 2), (1, 3), (4, 2)];
        let (crossings, image) = scene(&nodes);
        let windows = Windows::new(&image);

        let poses = find_poses(&crossings, SCALES[0], 0.0, (&image, &windows));

        let best = poses.first().expect("the crossings lie on a lattice");
        for crossing in &crossings {
            let is_near = (0..12)
                .flat_map(|row| (0..12).map(move |column| (column, row)))
                .any(|key| {
                    let pixel = best.surface.pixel(node(key));
                    pixel.minus(crossing.position).length() < 0.5
                });
            assert!(is_near, "{:?}", crossing.position);
        }
    }

    #[test]
    fn strays_leave_a_flat_lattice() {
        let nodes = [
            (0, 0),
            (1, 0),
            (2, 0),
            (0, 1),
            (1, 1),
            (2, 1),
            (0, 2),
            (1, 2),
        ];
        let (mut crossings, _) = scene(&nodes);
        crossings[4].position = crossings[4].position.plus(Point::new(6.0, 0.0));
        let neighborhood = Neighborhood::new(&crossings, 20.0);
        let placed = nodes.iter().copied().zip(0..).collect::<Placed>();

        let (kept, _) = without_strays(&neighborhood, placed).expect("enough crossings");

        assert_eq!(kept.len(), nodes.len() - 1);
        assert!(!kept.contains_key(&(1, 1)));
    }

    #[test]
    fn repeated_poses_are_dropped() {
        let pose = |members: std::ops::Range<usize>| Pose {
            placed: members.map(|index| ((index as i32, 0), index)).collect(),
            score: 1.0,
        };
        let mut poses = vec![pose(0..6), pose(2..7), pose(5..9)];
        keep_different(&mut poses, 9);
        assert_eq!(poses, [pose(0..6), pose(5..9)]);
    }
}
