//! Photos of codes, simulated along the way that light takes. This is the first part, the print and
//! what happened to it and the room around it. The second is the [camera].
//!
//! Positions on the print go from -1 to 1 along the longer side of the code. All colors are linear
//! until the file is written.

use std::f32::consts::TAU;

use crate::camera;
use qoolr::image::{
    Rgb, Rgb32FImage, RgbImage,
    imageops::{self, FilterType},
};

pub(crate) type Color = [f32; 3];
pub(crate) type Point = (f32, f32);

/// White paper around the code.
const PAPER_EDGE: f32 = 0.1;
/// Distance of the camera from the print, if the code were as wide as the photo.
const DISTANCE: f32 = 2.4;
const PAPER: Color = [0.86, 0.85, 0.82];
/// Light that even black ink reflects.
const INK_BLACK: f32 = 0.03;
/// Width of the white edge of torn paper.
const TORN_EDGE: f32 = 0.05;
/// Light that coffee takes from red, green and blue.
const COFFEE: Color = [0.72, 1.15, 1.75];

/// What the code is on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Surface {
    /// A sheet of paper on a wooden desk.
    Desk,
    /// A sheet of paper on the wall of a room.
    Wall,
    /// A label that covers `wrap` degrees of an upright bottle.
    Bottle { wrap: f32 },
    /// A display whose pixels show with `contrast` from 0 to 1.
    Screen { contrast: f32 },
}

/// The circumstances of one photo.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Shot {
    pub(crate) surface: Surface,
    /// Width of the code as share of the photo.
    pub(crate) share: f32,
    /// Rotation in the plane of the photo, in degrees.
    pub(crate) turn: f32,
    /// Angle between the camera and the view from straight above, in degrees.
    pub(crate) tilt: f32,
    pub(crate) light: Color,
    /// Brightness lost from the lit side of the print to the other.
    pub(crate) falloff: f32,
    /// Light particles that a photosite collects from a white area. Few make the photo grainy.
    pub(crate) photons: f32,
    /// Share of the light that the shadow of a hand and phone takes.
    pub(crate) shadow: f32,
    /// Size and strength of the reflection of a window, up to 1.
    pub(crate) glare: f32,
    /// Radius of a blurred point as share of the photo.
    pub(crate) defocus: f32,
    /// Length of a point smeared by motion as share of the photo.
    pub(crate) shake: f32,
    /// Steepness of the creases of crumpled paper, or 0.
    pub(crate) creases: f32,
    /// Size of the coffee stains, or 0.
    pub(crate) coffee: f32,
    /// How far the tear reaches from a corner towards the middle, or 0.
    pub(crate) torn: f32,
    /// Share of the ink that light has bleached.
    pub(crate) fading: f32,
    /// Strokes of a marker.
    pub(crate) strokes: usize,
    pub(crate) seed: u32,
}

impl Default for Shot {
    /// A good photo of an intact print.
    fn default() -> Self {
        Self {
            surface: Surface::Desk,
            share: 0.7,
            turn: 0.0,
            tilt: 12.0,
            light: [1.0, 0.96, 0.88],
            falloff: 0.2,
            photons: 1500.0,
            shadow: 0.0,
            glare: 0.0,
            defocus: 0.0,
            shake: 0.0,
            creases: 0.0,
            coffee: 0.0,
            torn: 0.0,
            fading: 0.0,
            strokes: 0,
            seed: 0,
        }
    }
}

/// Converts an image to linear light.
pub(crate) fn linear(image: &RgbImage) -> Rgb32FImage {
    let levels: [f32; 256] = std::array::from_fn(|value| {
        let value = value as f32 / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    });
    Rgb32FImage::from_fn(image.width(), image.height(), |x, y| {
        Rgb(image
            .get_pixel(x, y)
            .0
            .map(|value| levels[usize::from(value)]))
    })
}

/* ---------- Print ---------- */

/// The print from straight above and in even light. The last channel tells how much of a pixel it
/// covers.
struct Sheet {
    pixels: Vec<[f32; 4]>,
    side: usize,
    /// Half the width and height, with the white edge.
    half: Point,
    relief: Relief,
}

impl Sheet {
    /// With room for corners that bend up and so come closer to the camera.
    const REACH: f32 = 1.1 + PAPER_EDGE;

    fn new(codes: &Rgb32FImage, side: usize, shot: &Shot) -> Self {
        let longest = codes.width().max(codes.height()) as f32;
        let (half_x, half_y) = (
            codes.width() as f32 / longest,
            codes.height() as f32 / longest,
        );
        let pixels_per_unit = side as f32 / (2.0 * Self::REACH);
        // Small squares are averaged here, because the lens cannot see them one by one either.
        let is_reduced = longest > 2.0 * pixels_per_unit;
        let reduced = is_reduced.then(|| {
            let [width, height] =
                [half_x, half_y].map(|half| (2.0 * half * pixels_per_unit).ceil() as u32);
            imageops::resize(codes, width, height, FilterType::Triangle)
        });
        let codes = reduced.as_ref().unwrap_or(codes);
        let half = (half_x + PAPER_EDGE, half_y + PAPER_EDGE);
        let ink = marker(side, pixels_per_unit, shot);
        let coffee = Coffee::new(shot);
        let relief = Relief::new(shot);

        let mut pixels = Vec::with_capacity(side * side);
        for row in 0..side {
            for column in 0..side {
                let at = |index: usize| (index as f32 + 0.5) / pixels_per_unit - Self::REACH;
                let seen = (at(column), at(row));
                let bend = bend(seen, relief.sample(seen), shot.creases);
                let point = (seen.0 + bend.shift.0, seen.1 + bend.shift.1);
                let (edge, tear) = (outside(point, half), torn(point, shot));
                let cover = (0.5 - edge.max(tear) * pixels_per_unit).clamp(0.0, 1.0);
                if cover == 0.0 {
                    pixels.push([0.0; 4]);
                    continue;
                }
                let across = (point.0 / half_x + 1.0) / 2.0;
                let down = (point.1 / half_y + 1.0) / 2.0;
                let is_printed = (0.0..1.0).contains(&across) && (0.0..1.0).contains(&down);
                // Where paper tears, its white core shows. The noise is at most 1.
                let is_whole = tear < -TORN_EDGE
                    || tear < -TORN_EDGE * noise((point.0 * 22.0, point.1 * 22.0), 5);
                let mut color = if is_printed && is_whole {
                    let x = (across * codes.width() as f32) as u32;
                    let y = (down * codes.height() as f32) as u32;
                    codes.get_pixel(x, y).0
                } else {
                    [1.0; 3]
                };
                if shot.fading > 0.0 {
                    // Something lay on one side of the print and kept the sun away.
                    let covered = smooth((point.0 + 0.12 * point.1 + 0.72) / 0.05);
                    let share = 0.45 + 0.55 * covered;
                    color = fade(color, share * shot.fading * (0.85 + 0.3 * noise(point, 11)));
                }
                if !matches!(shot.surface, Surface::Screen { .. }) {
                    let grain = 0.985 + 0.03 * lattice(column as i32, row as i32, 3);
                    color = std::array::from_fn(|channel| {
                        (INK_BLACK + (1.0 - INK_BLACK) * color[channel]) * PAPER[channel] * grain
                    });
                }
                if let Some(coffee) = &coffee {
                    color = coffee.stain(color, point);
                }
                if let Some(&cover) = ink.get(row * side + column) {
                    color = std::array::from_fn(|channel| {
                        color[channel] + ([0.022, 0.022, 0.03][channel] - color[channel]) * cover
                    });
                }
                // Ink breaks off along sharp folds.
                let worn = if bend.wear > 0.0 {
                    let flakes = 1.4 * noise((point.0 * 40.0, point.1 * 40.0), 7) - 0.2;
                    (0.7 * bend.wear * flakes).max(0.0)
                } else {
                    0.0
                };
                let [red, green, blue] = std::array::from_fn(|channel| {
                    (color[channel] + (PAPER[channel] - color[channel]) * worn) * bend.shade * cover
                });
                pixels.push([red, green, blue, cover]);
            }
        }
        Self {
            pixels,
            side,
            half,
            relief,
        }
    }

    /// The print at `point`, already multiplied by its coverage.
    fn sample(&self, (x, y): Point) -> [f32; 4] {
        let scale = self.side as f32 / (2.0 * Self::REACH);
        let [x, y] = [x, y].map(|position| (position + Self::REACH) * scale - 0.5);
        let last = (self.side - 1) as f32;
        if x < 0.0 || y < 0.0 || x >= last || y >= last {
            return [0.0; 4];
        }
        let (column, row) = (x as usize, y as usize);
        let (right, low) = (x - column as f32, y - row as f32);
        let start = row * self.side + column;
        let [a, b] = [self.pixels[start], self.pixels[start + 1]];
        let [c, d] = [
            self.pixels[start + self.side],
            self.pixels[start + self.side + 1],
        ];
        std::array::from_fn(|channel| {
            let upper = a[channel] + (b[channel] - a[channel]) * right;
            let lower = c[channel] + (d[channel] - c[channel]) * right;
            upper + (lower - upper) * low
        })
    }
}

/// Height and slopes of a sheet that does not lie quite flat, on a coarse grid.
struct Relief(Vec<[f32; 3]>);

impl Relief {
    const CELLS: usize = 96;
    const SCALE: f32 = Self::CELLS as f32 / (2.0 * Sheet::REACH);

    fn new(shot: &Shot) -> Self {
        // Labels are glued on, and displays are flat.
        let is_loose = matches!(shot.surface, Surface::Desk | Surface::Wall);
        let height = |x: f32, y: f32| {
            let corners = [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)];
            let curl = (0..).zip(corners).map(|(index, (right, low))| {
                let lift = 0.11 * lattice(index, shot.seed as i32, 82);
                let near = ((x * right + y * low - 1.1) / 1.1).max(0.0);
                lift * near * near
            });
            // Paper swells where it got wet.
            let swell = 0.035 * shot.coffee * noise((3.5 * x, 3.5 * y), 83);
            let wave = 0.08 * noise((1.1 * x + shot.seed as f32, 1.1 * y), 81);
            wave + swell + curl.sum::<f32>()
        };
        let cells = (0..Self::CELLS * Self::CELLS).map(|index| {
            if !is_loose {
                return [0.0; 3];
            }
            let [x, y] = [index % Self::CELLS, index / Self::CELLS]
                .map(|cell| (cell as f32 + 0.5) / Self::SCALE - Sheet::REACH);
            let here = height(x, y);
            let slope = |other: f32| (other - here) * Self::SCALE;
            [
                here,
                slope(height(x + 1.0 / Self::SCALE, y)),
                slope(height(x, y + 1.0 / Self::SCALE)),
            ]
        });
        Self(cells.collect())
    }

    /// Height and slopes at a point, or at the edge of the sheet if it is outside.
    fn sample(&self, (x, y): Point) -> [f32; 3] {
        let [x, y] = [x, y].map(|position| {
            let cell = (position + Sheet::REACH) * Self::SCALE - 0.5;
            cell.clamp(0.0, (Self::CELLS - 1) as f32 - 0.001)
        });
        let start = y as usize * Self::CELLS + x as usize;
        let (right, low) = (x.fract(), y.fract());
        let [a, b] = [self.0[start], self.0[start + 1]];
        let [c, d] = [self.0[start + Self::CELLS], self.0[start + Self::CELLS + 1]];
        std::array::from_fn(|index| {
            let upper = a[index] + (b[index] - a[index]) * right;
            let lower = c[index] + (d[index] - c[index]) * right;
            upper + (lower - upper) * low
        })
    }
}

/// What the shape of the paper does to a point.
struct Bend {
    shift: Point,
    shade: f32,
    wear: f32,
}

/// Crumpled paper is a net of facets. Here they are triangles between points of random height,
/// large ones with smaller ones on top, added to the `relief` of the sheet.
fn bend(point: Point, relief: [f32; 3], creases: f32) -> Bend {
    let [mut height, mut across, mut down] = relief;
    let mut wear = 0.0_f32;
    let mut hollow = 0.0;
    let layers = [
        (1.7, 0.5, 0.4, 0.9, 71),
        (3.9, 0.42, 1.3, 0.6, 72),
        (9.5, 0.26, 2.3, 0.2, 73),
    ];
    let layers = layers.iter().filter(|_| creases > 0.0);
    for &(size, steepness, turn, sharpness, seed) in layers {
        // Bent lines keep the net from looking regular.
        let warp = |seed| 0.24 * noise((2.1 * point.0, 2.1 * point.1), seed);
        let (sin, cos) = f32::sin_cos(turn);
        let (x, y) = (point.0 + warp(seed), point.1 + warp(seed + 10));
        let (x, y) = (size * (x * cos - y * sin), size * (x * sin + y * cos));
        let (column, row) = (x.floor(), y.floor());
        let (right, low) = (x - column, y - row);
        let at = |across, down| lattice(column as i32 + across, row as i32 + down, seed);
        let start = at(0, 0);
        let (slope, ridge) = if right > low {
            let corner = at(1, 0);
            ((corner - start, at(1, 1) - corner), (1.0 - right).min(low))
        } else {
            let corner = at(0, 1);
            ((at(1, 1) - corner, corner - start), right.min(1.0 - low))
        };
        let ridge = ridge.min((right - low).abs());
        // Facets are steepest next to their creases, because paper springs back.
        let steepness = creases * steepness * (0.75 + 0.6 * (-ridge * 9.0).exp());
        let level = start - 0.5 + right * slope.0 + low * slope.1;
        height += level * creases * 0.4 / size;
        across += (slope.0 * cos + slope.1 * sin) * steepness;
        down += (slope.1 * cos - slope.0 * sin) * steepness;
        hollow += (-level).max(0.0) * creases * sharpness * 0.22;
        wear = wear.max(sharpness * (1.0 - ridge / (0.009 * size)));
    }
    // Light comes from the upper left, and some from everywhere.
    let length = (1.0 + across * across + down * down).sqrt();
    let lit = (0.62 + 0.42 * across + 0.42 * down).max(0.0) / length;
    Bend {
        // High parts are closer to the camera.
        shift: (-0.4 * height * point.0, -0.4 * height * point.1),
        shade: (0.8 * lit / 0.62 + 0.2) * (1.0 - hollow.min(0.6)),
        wear: wear * creases.min(1.0),
    }
}

/// Distance from the line between two points.
fn limb((x, y): Point, from: Point, to: Point) -> f32 {
    let (along, up) = (to.0 - from.0, to.1 - from.1);
    let share = ((x - from.0) * along + (y - from.1) * up) / (along * along + up * up);
    let share = share.clamp(0.0, 1.0);
    hypot(x - from.0 - share * along, y - from.1 - share * up)
}

/// Distance from the rectangle with the given half sides, negative inside.
fn outside((x, y): Point, (half_x, half_y): Point) -> f32 {
    let (across, down) = (x.abs() - half_x, y.abs() - half_y);
    hypot(across.max(0.0), down.max(0.0)) + across.max(down).min(0.0)
}

/// Distance beyond the ragged line along which the lower right corner is torn off.
fn torn((x, y): Point, shot: &Shot) -> f32 {
    if shot.torn == 0.0 {
        return -1.0;
    }
    let ragged = 0.2 * (noise((x * 2.3, y * 2.3), 21) - 0.5)
        + 0.045 * (noise((x * 11.0, y * 11.0), 22) - 0.5)
        + 0.02 * (noise((x * 60.0, y * 60.0), 23) - 0.5);
    0.77 * x + 0.64 * y - (1.41 - shot.torn) + ragged
}

/// Bleaches ink. Yellow goes first and magenta next, so that blue and green light come back. The
/// paper turns yellow.
fn fade(color: Color, share: f32) -> Color {
    let lost = [0.55 * share, 0.85 * share, share];
    let paper = [0.0, 0.05, 0.24].map(|loss| 1.0 - loss * share);
    std::array::from_fn(|channel| {
        color[channel].max(0.004).powf(1.0 - lost[channel]) * paper[channel]
    })
}

/// A puddle, the ring of a cup and drops.
struct Coffee {
    /// Center and radius.
    puddles: Vec<(Point, f32)>,
    cup: Point,
}

impl Coffee {
    const CUP_RADIUS: f32 = 0.42;

    fn new(shot: &Shot) -> Option<Self> {
        if shot.coffee == 0.0 {
            return None;
        }
        let mut random = Random::new(shot.seed);
        let mut puddles = vec![
            ((0.42, 0.3), 0.55 * shot.coffee),
            ((0.1, 0.55), 0.38 * shot.coffee),
        ];
        puddles.extend((0..(14.0 * shot.coffee) as usize).map(|_| {
            let center = (random.range(-0.9, 0.9), random.range(-0.9, 0.9));
            (center, 0.012 + 0.06 * random.range(0.0, 1.0).powi(3))
        }));
        Some(Self {
            puddles,
            cup: (-0.4, -0.35),
        })
    }

    fn stain(&self, color: Color, point: Point) -> Color {
        let wobble = 0.7 * (noise((point.0 * 3.0, point.1 * 3.0), 31) - 0.5)
            + 0.2 * (noise((point.0 * 11.0, point.1 * 11.0), 34) - 0.5);
        let distance = |(x, y): Point| hypot(point.0 - x, point.1 - y);
        let (depth, radius) = self
            .puddles
            .iter()
            .map(|&(center, radius)| (radius * (1.0 + 0.7 * wobble) - distance(center), radius))
            .fold((f32::MIN, 1.0), |deepest, other| {
                if other.0 > deepest.0 { other } else { deepest }
            });
        let mut density = 0.0;
        if depth > 0.0 {
            // Drying coffee moves to the rim, in several steps if there is much of it.
            let line = |place: f32, width: f32| (-((depth - place) / width).powi(2)).exp();
            let rim = 0.75 * line(0.004, 0.009) + 0.25 * line(0.07 + 0.1 * wobble, 0.02);
            let body = 0.35 + 0.45 * noise((point.0 * 2.5, point.1 * 2.5), 32);
            density += (depth / 0.006).min(1.0) * (body + rim * (radius / 0.1).min(1.0));
        }
        // The foot of a cup touches the paper with two edges, and not everywhere.
        let ring = distance(self.cup) - Self::CUP_RADIUS - 0.015 * wobble;
        let edge = |place: f32, width: f32| (-((ring - place) / width).powi(2)).exp();
        let touch = smooth(2.2 * noise((point.0 * 2.1, point.1 * 2.1), 33) - 0.5);
        density += 1.3
            * touch
            * (0.8 * edge(0.0, 0.009) + 0.45 * edge(0.035, 0.006) + 0.2 * edge(0.017, 0.02));
        if density < 0.01 {
            return color;
        }
        std::array::from_fn(|channel| color[channel] * (-COFFEE[channel] * density).exp())
    }
}

/// Coverage of each pixel of the print by the strokes of a marker, or nothing without strokes.
fn marker(side: usize, pixels_per_unit: f32, shot: &Shot) -> Vec<f32> {
    if shot.strokes == 0 {
        return Vec::new();
    }
    // Crossing out in a hurry, a scrawl, and two lines.
    let strokes: [fn(f32) -> Point; 4] = [
        |t| {
            let swing = (TAU * 5.5 * t).sin();
            let height = 0.3 + 0.1 * (TAU * 1.3 * t).cos();
            (
                -0.72 + 1.35 * t + 0.16 * swing,
                0.28 - 0.22 * t - height * swing + 0.05 * (TAU * 2.1 * t).cos(),
            )
        },
        |t| {
            let (sin, cos) = (TAU * 4.0 * t).sin_cos();
            (-0.75 + 1.4 * t + 0.17 * sin, -0.58 + 0.17 * cos - 0.1 * t)
        },
        |t| {
            (
                -0.9 + 1.8 * t,
                0.86 - 0.16 * t + 0.05 * (TAU * 0.8 * t).sin(),
            )
        },
        |t| {
            (
                0.82 - 1.5 * t,
                -0.86 + 1.6 * t + 0.09 * (TAU * 0.6 * t).sin(),
            )
        },
    ];
    let mut cover = vec![0.0_f32; side * side];
    let steps = (300.0 * pixels_per_unit.sqrt()) as usize;
    for (index, stroke) in (0..).zip(&strokes[..shot.strokes.min(strokes.len())]) {
        let mut last = stroke(0.0);
        for step in 0..=steps {
            let share = step as f32 / steps as f32;
            let here = stroke(share);
            let direction = (here.1 - last.1).atan2(here.0 - last.0);
            last = here;
            // The tip is a wedge, so the width of a line depends on its direction.
            let width = 0.026 + 0.014 * (direction + 0.8).sin().abs();
            let radius = width * pixels_per_unit * (0.9 + 0.2 * noise((share * 25.0, 0.0), 91));
            // Ink runs dry towards the end and leaves streaks.
            let dry = smooth((share - 0.75) / 0.25);
            let [x, y] = [here.0, here.1].map(|place| (place + Sheet::REACH) * pixels_per_unit);
            let range = |center: f32| {
                let last = (center + radius + 1.0).max(0.0) as usize;
                (center - radius - 1.0).max(0.0) as usize..last.min(side)
            };
            let (sin, cos) = direction.sin_cos();
            for row in range(y) {
                for column in range(x) {
                    let (right, low) = (column as f32 + 0.5 - x, row as f32 + 0.5 - y);
                    let edge = (radius - hypot(right, low) + 0.5).clamp(0.0, 1.0);
                    if edge == 0.0 {
                        continue;
                    }
                    let across = (low * cos - right * sin) / radius;
                    let streak = noise((6.0 * across, 14.0 * share), 92 + index);
                    let ink = 0.98 - 0.08 * streak - 0.8 * dry * smooth(3.0 * streak - 1.2);
                    let pixel = &mut cover[row * side + column];
                    *pixel = pixel.max(edge * ink);
                }
            }
        }
    }
    cover
}

/* ---------- Room ---------- */

/// Where a line of sight ends.
#[derive(Debug, Clone, Copy)]
enum Place {
    Room(Point),
    /// Point on the paper, or on what is behind it.
    Paper(Point),
    /// Direction, and the radius of the bottle.
    Bottle(Point, f32),
    /// Point on the display, and the contrast of its pixels.
    Display(Point, f32),
}

/// Radius of a bottle whose label covers `wrap` degrees of it.
fn bottle_radius(wrap: f32) -> f32 {
    2.0 / wrap.to_radians()
}

/// How much lower a line around a bottle appears where the glass faces the camera by `front`,
/// because the bottle is seen slightly from above.
fn sag(radius: f32, front: f32) -> f32 {
    0.16 * radius * (front - 0.8)
}

/// What the camera sees.
pub(crate) struct View<'a> {
    sheet: Sheet,
    shot: &'a Shot,
    turn: Point,
    tilt: Point,
    /// Pixels of a display across the code.
    display: f32,
    /// Size of a pixel of the photo on the print.
    pixel: f32,
    distance: f32,
}

impl<'a> View<'a> {
    /// Holds a camera over `codes`.
    ///
    /// # Arguments
    ///
    /// * `codes` - The print, in linear light.
    /// * `side` - Side of the square photo in pixels, an even number.
    /// * `shot` - The circumstances.
    pub(crate) fn new(codes: &Rgb32FImage, side: usize, shot: &'a Shot) -> Self {
        let width = shot.share * side as f32;
        let (turn_sin, turn_cos) = shot.turn.to_radians().sin_cos();
        let (tilt_sin, tilt_cos) = shot.tilt.to_radians().sin_cos();
        Self {
            sheet: Sheet::new(codes, (width * 1.5) as usize, shot),
            pixel: 2.0 / width,
            distance: DISTANCE / shot.share,
            shot,
            turn: (turn_sin, turn_cos),
            tilt: (tilt_sin, tilt_cos),
            display: width / 1.7,
        }
    }

    /// Takes the photo, whose `side` is the same as for [`View::new`].
    pub(crate) fn photograph(&self, side: usize) -> RgbImage {
        let scene = self.render(side);
        camera::develop(scene, side, self.shot, |row| self.blur(row, side))
    }

    /// Where a point of the print is in the photo, in pixels from the middle. This is the inverse
    /// of [`View::place`].
    pub(crate) fn project(&self, point: Point) -> Point {
        /// Paper bends so little that each step leaves a small share of the error.
        const STEPS: usize = 4;
        let creases = self.shot.creases;
        let (across, down) = (0..STEPS).fold(point, |seen, _| {
            let (right, low) = bend(seen, self.sheet.relief.sample(seen), creases).shift;
            (point.0 - right, point.1 - low)
        });
        let (sin, cos) = self.turn;
        let turned = |x: f32, y: f32| (x * cos - y * sin, y * cos + x * sin);
        let (x, y) = if let Surface::Bottle { wrap } = self.shot.surface {
            let radius = bottle_radius(wrap);
            let (side, front) = (across / radius).sin_cos();
            turned(radius * side, down + sag(radius, front))
        } else {
            let (tilt_sin, tilt_cos) = self.tilt;
            let (x, far) = turned(across, down);
            let nearness = 1.0 - far * tilt_sin / self.distance;
            (x / nearness, far * tilt_cos / nearness)
        };
        (x / self.pixel, y / self.pixel)
    }

    /// The light that reaches each pixel of the photo, as average of several points on the print.
    fn render(&self, side: usize) -> Vec<Color> {
        // The pattern of a display is about as fine as the pixels of the photo.
        let points = match self.shot.surface {
            Surface::Screen { .. } => 3,
            Surface::Desk | Surface::Wall | Surface::Bottle { .. } => 2,
        };
        let middle = side as f32 / 2.0;
        let mut scene = Vec::with_capacity(side * side);
        for row in 0..side {
            for column in 0..side {
                let [x, y] = [column, row].map(|index| (index as f32 + 0.5 - middle) * self.pixel);
                let place = self.place(x, y);
                // What is around the print has no detail finer than a pixel.
                if self.is_around(place) {
                    scene.push(self.light(place));
                    continue;
                }
                let mut color = [0.0; 3];
                for point in 0..points * points {
                    let [right, low] = [point % points, point / points]
                        .map(|index| ((index as f32 + 0.5) / points as f32 - 0.5) * self.pixel);
                    let light = self.light(self.place(x + right, y + low));
                    add(&mut color, light, 1.0 / (points * points) as f32);
                }
                scene.push(color);
            }
        }
        scene
    }

    /// Radius of a blurred point in `row`, in pixels. The camera focuses on the middle, and what is
    /// closer or farther is less sharp.
    fn blur(&self, row: usize, side: usize) -> f32 {
        /// Radius for points at infinity, as share of the width of the code.
        const APERTURE: f32 = 0.013;
        let shot = self.shot;
        let (sin, cos) = match shot.surface {
            Surface::Bottle { .. } => (0.0, 1.0),
            Surface::Desk | Surface::Wall | Surface::Screen { .. } => self.tilt,
        };
        let y = (2.0 * row as f32 / side as f32 - 1.0) / shot.share;
        let depth = (self.distance * cos + y * sin).max(0.01);
        // How much closer to the camera than the middle, as share of the distance.
        let closer = y * sin / depth;
        let distance = (1.0 - closer).max(0.05);
        let share = shot.defocus + APERTURE * shot.share * (1.0 - 1.0 / distance).abs().min(1.0);
        share * side as f32
    }

    /// What is seen in the direction `(x, y)`, in which 1 is half the width of the code.
    fn place(&self, x: f32, y: f32) -> Place {
        let (sin, cos) = self.turn;
        let turned = |x: f32, y: f32| (x * cos + y * sin, y * cos - x * sin);
        if let Surface::Bottle { wrap } = self.shot.surface {
            let (x, y) = turned(x, y);
            let radius = bottle_radius(wrap);
            let is_glass = x.abs() < radius;
            return if is_glass {
                Place::Bottle((x, y), radius)
            } else {
                Place::Room((x, y))
            };
        }
        let (tilt_sin, tilt_cos) = self.tilt;
        // Lines of sight above the horizon end at the wall.
        let depth = self.distance * tilt_cos + y * tilt_sin;
        if depth < 0.08 * self.distance {
            return Place::Room((x, y));
        }
        let far = y * self.distance / depth;
        let point = turned(x * (1.0 - far * tilt_sin / self.distance), far);
        match self.shot.surface {
            Surface::Screen { contrast } => Place::Display(point, contrast),
            Surface::Desk | Surface::Wall | Surface::Bottle { .. } => Place::Paper(point),
        }
    }

    /// Whether `place` is clear of the print.
    fn is_around(&self, place: Place) -> bool {
        match place {
            Place::Room(_) => true,
            Place::Bottle(..) => false,
            Place::Paper(point) => self.sheet.sample(point)[3] == 0.0,
            Place::Display(point, _) => outside(point, self.sheet.half) > 0.14,
        }
    }

    fn light(&self, place: Place) -> Color {
        match place {
            Place::Room(point) => room(point),
            Place::Bottle(point, radius) => self.bottle(point, radius),
            Place::Paper((x, y)) => self.paper(x, y),
            Place::Display((x, y), contrast) => self.display(x, y, contrast),
        }
    }

    fn paper(&self, x: f32, y: f32) -> Color {
        let shot = self.shot;
        let [red, green, blue, cover] = self.sheet.sample((x, y));
        let mut color = [red, green, blue];
        if cover < 1.0 {
            // The higher the edge, the wider and softer its shadow.
            let [height, ..] = self.sheet.relief.sample((x, y));
            let lift = height.max(0.0);
            let behind = (x - 0.015 - 0.5 * lift, y - 0.02 - 0.6 * lift);
            let edge = outside(behind, self.sheet.half).max(torn(behind, shot));
            let contact = 1.0 - 0.7 * smooth(0.65 - edge / (0.05 + 1.1 * lift));
            let behind = if shot.surface == Surface::Wall {
                self.wall((x, y))
            } else {
                self.table((x, y))
            };
            add(&mut color, behind, (1.0 - cover) * contact);
        }
        let shadow = if shot.shadow > 0.0 {
            shot.shadow * hand((x, y))
        } else {
            0.0
        };
        let sun = lamp((x, y), shot.falloff) * (1.0 - shadow);
        std::array::from_fn(|channel| {
            // The sky still lights the shadow, and it is blue.
            let sky = shadow * (1.0 - shot.shadow) * [0.8, 1.0, 1.35][channel];
            color[channel] * shot.light[channel] * (sun + sky)
        })
    }

    /// The wall of a room with a door, a picture and the floor. One unit is about ten centimeters.
    fn wall(&self, (x, y): Point) -> Color {
        const FLOOR: f32 = 13.0;
        if y > FLOOR {
            // The camera is as high as the print, and the floor runs towards it.
            let share = FLOOR / y;
            let point = (x * share + 40.0, 0.6 * self.distance * (1.0 - share));
            return wood(point, 3.0 * self.pixel);
        }
        let soft = |edge: f32| (0.5 - edge / self.pixel).clamp(0.0, 1.0);
        let blend = |from: Color, to: Color, share: f32| -> Color {
            std::array::from_fn(|channel| from[channel] + (to[channel] - from[channel]) * share)
        };
        // A roller leaves a fine texture in the paint, and light from the side shows dents.
        let texture = 0.05 * (noise((6.0 * x, 6.0 * y), 111) - 0.5)
            + 0.1 * (noise((0.13 * x, 0.13 * y), 112) - 0.5);
        let mut color = [0.6, 0.57, 0.51].map(|value| value * (1.0 + texture));
        let shade = |edge: f32, width: f32| 1.0 - 0.45 * smooth(0.6 - edge / width);

        let board = FLOOR - 1.0 - y;
        color = color.map(|value| value * shade(board + 0.1, 0.3));
        color = blend(color, [0.74, 0.73, 0.7], soft(board));

        // A light switch.
        let switch = |x: f32, y: f32| outside((x + 5.6, y - 2.6), (0.4, 0.4));
        color = color.map(|value| value * shade(switch(x - 0.05, y - 0.06), 0.12));
        color = blend(color, [0.78, 0.77, 0.73], soft(switch(x, y)));
        let rocker = outside((x + 5.6, y - 2.6), (0.24, 0.27)).abs() - 0.02;
        color = blend(color, [0.45, 0.44, 0.42], soft(rocker));

        // A door with two panels.
        let door = (x + 11.6, y - 3.5);
        let frame = outside(door, (4.7, 11.0));
        color = color.map(|value| value * shade(frame - 0.05, 0.35));
        color = blend(color, [0.73, 0.72, 0.68], soft(frame));
        let leaf = outside(door, (4.1, 10.4));
        color = blend(color, [0.62, 0.61, 0.57], soft(leaf));
        color = blend(color, [0.2, 0.19, 0.17], soft(leaf.abs() - 0.05));
        let panel = outside((door.0, (door.1 - 0.6).abs() - 4.7), (2.9, 3.6));
        color = blend(color, [0.42, 0.41, 0.38], soft(panel.abs() - 0.06));
        let handle = outside((door.0 - 3.1, door.1 - 0.4), (0.55, 0.09)) - 0.05;
        color = blend(color, [0.3, 0.27, 0.2], soft(handle));

        // A framed picture of hills.
        let picture = |x: f32, y: f32| outside((x - 7.4, y + 1.2), (3.1, 2.3));
        let edge = picture(x, y);
        color = color.map(|value| value * shade(picture(x - 0.15, y - 0.2), 0.5));
        color = blend(color, [0.05, 0.035, 0.025], soft(edge));
        color = blend(color, [0.72, 0.71, 0.67], soft(edge + 0.2));
        let hill = |height: f32, seed: u32| y + 1.2 - height + 1.1 * noise((0.55 * x, 0.0), seed);
        let mut view = [0.42, 0.52, 0.6];
        view = blend(view, [0.2, 0.3, 0.32], soft(-hill(0.4, 113)));
        view = blend(view, [0.09, 0.16, 0.08], soft(-hill(1.3, 114)));
        blend(color, view, soft(edge + 0.8))
    }

    /// The desk with what else lies on it.
    fn table(&self, point: Point) -> Color {
        let (x, y) = point;
        let mut color = wood(point, self.pixel).map(|value| value + 0.05 * sheen(point));
        if x.abs().max(y.abs()) < 1.3 {
            return color;
        }
        let mut put = |thing: Color, edge: f32, shadow: f32| {
            let cover = (0.5 - edge / self.pixel).clamp(0.0, 1.0);
            let light = 1.0 - 0.6 * smooth(0.5 - shadow);
            color = std::array::from_fn(|channel| {
                color[channel] * light * (1.0 - cover) + thing[channel] * cover
            });
        };

        // A page of notes.
        let page = |x: f32, y: f32| {
            let (x, y) = (x + 2.7, y - 2.5);
            (0.96 * x + 0.28 * y, 0.96 * y - 0.28 * x)
        };
        let (across, down) = page(x, y);
        let line = (down / 0.13).floor();
        let is_text = across.abs() < 0.85 + 0.2 * lattice(line as i32, 0, 101)
            && (down / 0.13 - line - 0.5).abs() < 0.17
            && down.abs() < 1.2
            && noise((across * 9.0, 7.3 * line), 102) > 0.34;
        let letters = 0.25 + 0.5 * lattice((across * 45.0) as i32, line as i32, 103);
        let text = if is_text { letters } else { 0.8 };
        let shadow = outside(page(x - 0.03, y - 0.04), (1.1, 1.5)) / 0.08;
        put(
            [text, text, 0.96 * text],
            outside((across, down), (1.1, 1.5)),
            shadow,
        );

        // A pencil with a sharpened end.
        let pencil = |x: f32, y: f32| {
            let (x, y) = (x - 1.95, y + 0.1);
            (0.98 * x + 0.17 * y, 0.98 * y - 0.17 * x)
        };
        let radius = |along: f32| 0.058 * ((along + 1.45) / 0.26).clamp(0.02, 1.0);
        let (across, along) = pencil(x, y);
        let thickness =
            |(across, along): Point| (across.abs() - radius(along)).max(along.abs() - 1.45);
        let facet = [0.62, 1.0, 0.4][((across / 0.058 + 1.0) * 1.5).clamp(0.0, 2.9) as usize];
        let paint = match along {
            ..-1.37 => [0.05; 3],
            ..-1.19 => [0.62, 0.42, 0.24],
            ..1.18 => [0.62, 0.3, 0.03],
            ..1.32 => [0.5, 0.5, 0.48],
            _ => [0.55, 0.2, 0.18],
        };
        let shadow = thickness(pencil(x - 0.05, y - 0.06)) / 0.05;
        put(
            paint.map(|value| value * facet),
            thickness((across, along)),
            shadow,
        );

        // A mug of coffee, whose top is closer to the camera than its foot.
        const HEIGHT: f32 = 1.3;
        let foot = (2.5, -2.7);
        let (tilt_sin, tilt_cos) = self.tilt;
        let rise = HEIGHT / (self.distance * tilt_cos - HEIGHT).max(1.0);
        let top = (
            foot.0 * (1.0 + rise),
            foot.1 + (foot.1 - self.distance * tilt_sin) * rise,
        );
        let middle = ((foot.0 + top.0) / 2.0 + 0.72, (foot.1 + top.1) / 2.0 + 0.35);
        let handle = (hypot(x - middle.0, y - middle.1) - 0.24).abs() - 0.06;
        let side = (limb(point, foot, top) - 0.62).min(handle);
        let shadow = limb((x - 0.1, y - 0.12), foot, (foot.0 + 0.7, foot.1 + 0.85)) - 0.55;
        let round = 0.5 - 0.28 * ((x - foot.0) + 0.7 * (y - foot.1)).clamp(-1.0, 1.2);
        put([round, round, 0.97 * round], side, shadow / 0.35);
        let (across, down) = (x - top.0, y - top.1);
        let distance = hypot(across, down);
        let inside = smooth((0.6 - distance) / 0.02);
        // The wall of the mug above the coffee, and the lamp mirrored in it.
        let wall = smooth((hypot(across + 0.05, down + 0.08) - 0.5) / 0.03);
        let glint = smooth((0.09 - hypot(across + 0.18, down + 0.16)) / 0.03);
        let coffee = [0.05, 0.022, 0.01].map(|value| value + 0.36 * wall + 0.5 * glint);
        let china = std::array::from_fn(|channel| 0.8 + (coffee[channel] - 0.8) * inside);
        put(china, distance - 0.66, 1.0);
        color
    }

    /// An upright bottle with a label around it.
    fn bottle(&self, (x, y): Point, radius: f32) -> Color {
        let angle = (x / radius).asin();
        let front = angle.cos();
        let point = (radius * angle, y - sag(radius, front));
        let [red, green, blue, cover] = self.sheet.sample(point);
        // Glass bends the room behind it upside down into the middle and is dark at the edges.
        let behind = room((-0.6 * x, 0.25 - 0.4 * y));
        let bent = 0.6 + 0.9 * noise((3.5 * angle, 0.5 * y), 62);
        let through = bent * (0.16 + 0.84 * smooth(1.5 * front));
        let near = outside((point.0 - 0.01, point.1 - 0.015), self.sheet.half);
        let contact = 1.0 - 0.45 * smooth(0.6 - near / 0.05);
        let glass: Color = std::array::from_fn(|channel| {
            ([0.05, 0.17, 0.06][channel] * behind[channel] + [0.004, 0.013, 0.007][channel])
                * through
                * contact
        });
        // The reflection of a tall window and of a brighter wall on the other side.
        let pane = outside((angle + 0.72, (point.1 + 0.1).abs() - 0.72), (0.085, 0.68));
        let wall = smooth(1.0 - (angle - 1.02).abs() / 0.14);
        let rim = (1.0 - front).powi(4);
        let shine = |blur: f32| smooth(0.5 - pane / blur);
        let lit = 0.12 + 0.88 * (angle + 0.35).cos().max(0.0);
        std::array::from_fn(|channel| {
            let tint = [0.92, 1.0, 1.1][channel];
            let label = [red, green, blue][channel] * lit * self.shot.light[channel]
                + cover * tint * (0.1 * shine(0.35) + 0.02 * wall);
            let gloss = tint * (0.8 * shine(0.06) + 0.09 * wall + 0.12 * rim);
            label + (1.0 - cover) * (glass[channel] + gloss)
        })
    }

    fn display(&self, x: f32, y: f32, contrast: f32) -> Color {
        let bezel = outside((x, y), self.sheet.half);
        if bezel > 0.13 {
            // The display lights the desk next to it.
            let glow = 0.1 + 0.1 * (-(bezel - 0.13) / 0.25).exp();
            return wood((x, y), self.pixel).map(|value| glow * value);
        }
        let mirrored = window((x, y), self.shot.glare).map(|value| 0.012 + value);
        if bezel > 0.0 {
            // A polished edge catches some light.
            let edge = 0.05 * smooth(1.0 - (bezel - 0.118).abs() / 0.008);
            return mirrored.map(|value| 0.004 + edge + value);
        }
        let [red, green, blue, _] = self.sheet.sample((x, y));
        // Every pixel is three stripes with a dark gap below them.
        let [column, row] = [x, y].map(|position| (position + 2.0) * self.display / 2.0);
        let stripe = (3.0 * column.fract()) as usize;
        let gap = if row.fract() < 0.8 { 1.25 } else { 0.0 };
        // The picture is refreshed while the photo is taken, line by line.
        let refresh = 1.0 - 0.3 * contrast * (0.5 + 0.5 * (4.5 * y + 1.0).sin());
        // Fingers leave smears along their way, and dust settles.
        let swipe = (x * 1.5 + 0.8 * y * y, y * 0.7 - 0.5 * x);
        let smear = smooth(2.6 * noise((swipe.0 * 2.2, swipe.1 * 1.1), 41) - 1.35);
        let grease = 0.035 * smear * (0.6 + 0.4 * noise((swipe.0 * 45.0, swipe.1 * 3.0), 42));
        let dust = 0.25 * smooth(40.0 * (noise((x * 42.0, y * 42.0), 43) - 0.965));
        let color = [red, 0.97 * green, 1.08 * blue];
        std::array::from_fn(|channel| {
            let lit = if channel == stripe { 3.0 * gap } else { 0.0 };
            let lit = color[channel] * refresh * (1.0 + contrast * (lit - 1.0));
            lit * (1.0 - 2.0 * grease) + mirrored[channel] + grease + dust
        })
    }
}

/// Brightness on the desk under a lamp on the upper left, 1 in the middle of the print.
fn lamp((x, y): Point, falloff: f32) -> f32 {
    const LAMP: [f32; 3] = [-2.2, -2.6, 3.5];
    let squares = |x: f32, y: f32| x * x + y * y + LAMP[2] * LAMP[2];
    let distance = squares(x - LAMP[0], y - LAMP[1]) / squares(LAMP[0], LAMP[1]);
    (1.0 + falloff) / (1.0 + falloff * distance)
}

/// How much of the lamp is mirrored in the varnish of the desk.
fn sheen((x, y): Point) -> f32 {
    let (x, y) = (x + 1.9, y + 2.2);
    1.0 / (1.0 + 0.5 * (x * x + y * y))
}

/// How much of the light a phone and the hand that holds it block at a point of the print.
fn hand((x, y): Point) -> f32 {
    const SOFTNESS: f32 = 0.07;
    /// Both ends and the radius of each part.
    const LIMBS: [(Point, Point, f32); 7] = [
        // The fingertips reach around one side, and the thumb lies on the other.
        ((-0.47, 0.1 - 0.03), (0.3, 0.1 + 0.13), 0.078),
        ((-0.54, 0.29 - 0.03), (0.3, 0.29 + 0.13), 0.078),
        ((-0.52, 0.48 - 0.03), (0.3, 0.48 + 0.13), 0.078),
        ((-0.46, 0.65 - 0.03), (0.3, 0.65 + 0.13), 0.078),
        ((0.44, -0.12), (0.62, 0.6), 0.09),
        // The palm and the arm.
        ((0.42, 0.75), (0.75, 1.15), 0.33),
        ((0.75, 1.15), (1.9, 2.9), 0.27),
    ];
    let (across, down) = (0.94 * x + 0.34 * y - 0.3, 0.94 * y - 0.34 * x - 0.25);
    let phone = outside((across, down), (0.3, 0.72)) - 0.11;
    // The shadow of a part ends within its soft edge.
    let is_near = |&&(from, to, radius): &&(Point, Point, f32)| {
        let reach = radius + SOFTNESS;
        across > from.0.min(to.0) - reach
            && across < from.0.max(to.0) + reach
            && down > from.1.min(to.1) - reach
            && down < from.1.max(to.1) + reach
    };
    let distance = LIMBS
        .iter()
        .filter(is_near)
        .map(|&(from, to, radius)| limb((across, down), from, to) - radius)
        .fold(phone, f32::min);
    smooth(0.5 - distance / SOFTNESS)
}

/// Light from the mirror image of a window with four panes and trees in front of it.
fn window((x, y): Point, strength: f32) -> Color {
    if strength == 0.0 {
        return [0.0; 3];
    }
    let (across, down) = (0.96 * x - 0.28 * y + 0.2, 0.28 * x + 0.96 * y + 0.15);
    let (width, height) = (0.42 + 0.3 * strength, 0.5 + 0.35 * strength);
    let pane = outside(
        (across.abs() - width / 2.0, down.abs() - height / 2.0),
        (width / 2.0 - 0.035, height / 2.0 - 0.035),
    );
    // Paper is not a perfect mirror, so nothing in it has a sharp edge.
    let glass = smooth(0.5 - pane / 0.16);
    let crowns = 0.3 * height
        + 0.35 * (noise((2.6 * across, 1.0), 63) - 0.5)
        + 0.16 * (noise((9.0 * across, 7.0 * down), 64) - 0.5);
    let sky = smooth(0.5 + (crowns - down) / 0.22);
    let halo = 0.16 * (-(hypot(across, down) / 0.8).powi(2)).exp();
    let (leaves, clouds) = ([0.34, 0.4, 0.3], [3.5, 3.9, 4.4]);
    std::array::from_fn(|channel| {
        let outdoors = leaves[channel] + (clouds[channel] - leaves[channel]) * sky;
        strength * strength * (outdoors * glass + halo)
    })
}

/// Planks of a desk. Detail finer than a `pixel` is left out.
fn wood((x, y): Point, pixel: f32) -> Color {
    const PLANK: f32 = 1.45;
    let (x, y) = (0.97 * x - 0.24 * y, 0.24 * x + 0.97 * y + 0.35);
    let plank = (y / PLANK).floor();
    let place = y - plank * PLANK;
    let own = |seed| lattice(plank as i32, 0, seed);
    let x = x + 9.0 * own(55);
    // Growth rings run along the plank and around a knot now and then.
    let cell = (x / 5.0).floor();
    let knot = (
        (cell + 0.3 + 0.4 * lattice(cell as i32, plank as i32, 56)) * 5.0,
        PLANK * (0.2 + 0.6 * lattice(cell as i32, plank as i32, 57)),
    );
    let around = hypot(0.45 * (x - knot.0), place - knot.1);
    let rings = 5.0 * place
        + 5.0 * noise((0.22 * x, 1.6 * place), 51)
        + 0.6 * noise((1.3 * x, 7.0 * place), 58)
        + 2.6 * (-(around / 0.2).powi(2)).exp();
    let ring = rings.fract();
    let late = smooth((ring - 0.2) / 0.7) * (1.0 - smooth((ring - 0.88) / 0.12));
    let late = late * (0.4 + 0.9 * noise((0.8 * x, 3.0 * place), 60));
    let visible = |size: f32| (1.5 - 2.0 * pixel / size).clamp(0.0, 1.0);
    let fiber = visible(0.012) * (noise((1.6 * x, 62.0 * place), 52) - 0.5);
    let pore = visible(0.007) * smooth(6.0 * noise((5.0 * x, 140.0 * place), 53) - 4.4);
    let cloud = noise((0.7 * x, 2.4 * place), 59) - 0.5;
    let core = (-(around / 0.055).powi(2)).exp();
    let tone = 0.66 - 0.22 * late + 0.34 * fiber + 0.3 * cloud + 0.3 * (own(54) - 0.5);
    let tone = (tone - 0.3 * pore - 0.6 * core).clamp(0.0, 1.0);
    // The edges of a plank are rounded, with a dark gap between them.
    let edge = place.min(PLANK - place);
    let gap = 0.12 + 0.88 * smooth((edge - 0.004) / 0.018);
    let (dark, light) = ([0.12, 0.05, 0.022], [0.5, 0.29, 0.145]);
    std::array::from_fn(|channel| (dark[channel] + (light[channel] - dark[channel]) * tone) * gap)
}

/// A room far out of focus, in which every lamp is a disc.
fn room((x, y): Point) -> Color {
    const LAMPS: [(Point, f32, Color); 7] = [
        ((-1.22, -0.95), 0.2, [0.75, 0.5, 0.26]),
        ((-1.42, -0.45), 0.16, [0.4, 0.27, 0.15]),
        ((-1.08, 0.32), 0.13, [0.16, 0.2, 0.26]),
        ((1.18, -0.78), 0.18, [0.62, 0.42, 0.22]),
        ((1.36, -0.16), 0.2, [0.22, 0.25, 0.3]),
        ((1.05, 0.55), 0.12, [0.32, 0.14, 0.09]),
        ((0.2, -1.2), 0.17, [0.5, 0.36, 0.2]),
    ];
    let shade = 0.07 + 0.2 * noise((0.9 * x + 3.0, 0.8 * y + 9.0), 61);
    // A shelf and the edge of a table.
    let shelf = 0.06 * smooth(1.0 - (y - 0.02).abs() / 0.16);
    let table = 0.16 * smooth((y - 0.85) / 0.3);
    let base = [1.0, 0.85, 0.7].map(|tint| tint * (shade + shelf));
    let mut color =
        std::array::from_fn(|channel| base[channel] + table * [1.0, 0.62, 0.36][channel]);
    for (center, radius, light) in LAMPS {
        let depth = radius - hypot(x - center.0, y - center.1);
        if depth > -0.03 {
            // Lenses draw such discs with a brighter rim.
            let rim = 1.0 + 0.35 * (-(depth / 0.03).powi(2)).exp();
            add(&mut color, light, rim * smooth(depth / 0.05 + 0.5));
        }
    }
    color
}

/* ---------- Numbers ---------- */

pub(crate) fn add(sum: &mut Color, color: Color, weight: f32) {
    for (sum, value) in sum.iter_mut().zip(color) {
        *sum += weight * value;
    }
}

/// Eases from 0 to 1.
fn smooth(share: f32) -> f32 {
    let share = share.clamp(0.0, 1.0);
    share * share * (3.0 - 2.0 * share)
}

/// The same as [`f32::hypot`], which is a slow call in WebAssembly, except for lengths far beyond
/// those in a scene.
fn hypot(x: f32, y: f32) -> f32 {
    let [x, y] = [x, y].map(f64::from);
    ((x * x + y * y) as f32).sqrt()
}

/// Random value from 0 to 1 that depends only on the arguments.
fn lattice(x: i32, y: i32, seed: u32) -> f32 {
    let mut value = (x as u32).wrapping_mul(0x9e37_79b1)
        ^ (y as u32).wrapping_mul(0x85eb_ca77)
        ^ seed.wrapping_mul(0xc2b2_ae3d);
    value = (value ^ (value >> 15)).wrapping_mul(0x2c1b_3c6d);
    value = (value ^ (value >> 12)).wrapping_mul(0x297a_2d39);
    ((value ^ (value >> 15)) >> 8) as f32 / (1 << 24) as f32
}

/// Random values that change smoothly over a distance of about 1.
fn noise((x, y): Point, seed: u32) -> f32 {
    let (column, row) = (x.floor(), y.floor());
    let (right, low) = (smooth(x - column), smooth(y - row));
    let at = |across, down| lattice(column as i32 + across, row as i32 + down, seed);
    let upper = at(0, 0) + (at(1, 0) - at(0, 0)) * right;
    let lower = at(0, 1) + (at(1, 1) - at(0, 1)) * right;
    upper + (lower - upper) * low
}

/// Repeatable random numbers (SplitMix64).
pub(crate) struct Random(u64);

impl Random {
    pub(crate) fn new(seed: u32) -> Self {
        Self(u64::from(seed) + 1)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^ (value >> 31)
    }

    fn range(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * (self.next() >> 40) as f32 / (1 << 24) as f32
    }

    /// Nearly normal, as sum of four even numbers.
    pub(crate) fn normal(&mut self) -> f32 {
        let bits = self.next();
        let sum: u64 = (0..4).map(|part| bits >> (16 * part) & 0xffff).sum();
        (sum as f32 - 131_070.0) / 37_837.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_match_the_library() {
        for (x, y) in [
            (3.0, 4.0),
            (0.0, 0.0),
            (-1e-3, 0.0),
            (40.0, -7.0),
            (0.1, 0.7),
        ] {
            let expected = f32::hypot(x, y);
            assert!((hypot(x, y) - expected).abs() <= f32::EPSILON * expected);
        }
    }

    #[test]
    fn distant_parts_of_a_hand_cast_no_shadow() {
        assert_eq!(hand((-1.4, -1.4)), 0.0);
        // The middle of the phone and of the arm.
        assert_eq!(hand((0.2, 0.34)), 1.0);
        assert_eq!(hand((0.75, 2.69)), 1.0);
    }
}
