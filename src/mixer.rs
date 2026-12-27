//! Colors that the modules of a palette mix from afar.

use image::Rgba;

use crate::constellation::Srgb;
use crate::layout::light_label;
use crate::linear::{Color, dot};
use crate::palette::Palette;

/// Exponent of the scale on which neighboring modules average out, between that of the light
/// that an eye sees from afar and that of the sRGB values that software averages.
const GAMMA: f32 = 1.6;
/// Channel weights of the brightness.
pub(crate) const LUMA: Color = [0.3, 0.59, 0.11];
/// Weights of errors in red and blue relative to errors in brightness.
const CHROMA: [f32; 2] = [1.0, 0.6];
/// Weight of the noise that random bits add to the color of a single module.
const NOISE: f32 = 1.0;
/// Sharpness of the transition to colors that the palette cannot mix.
const KNEE: f32 = 20.0;

/// Converts sRGB to the scale on which colors are averaged.
pub(crate) fn to_mixture(color: Srgb) -> Color {
    color.map(|value| (f32::from(value) / 255.0).powf(GAMMA))
}

/// Reverses [`to_mixture`] without rounding.
pub(crate) fn from_mixture(color: Color) -> Color {
    color.map(|value| 255.0 * value.clamp(0.0, 1.0).powf(1.0 / GAMMA))
}

/// `color + factor * other`.
pub(crate) fn combine(color: Color, factor: f32, other: Color) -> Color {
    std::array::from_fn(|channel| color[channel] + factor * other[channel])
}

/// How much a color error disturbs.
fn weigh(error: Color) -> f32 {
    let luma = dot(&LUMA, &error);
    luma * luma + CHROMA[0] * (error[0] - luma).powi(2) + CHROMA[1] * (error[2] - luma).powi(2)
}

/// Modules of which some bits are fixed and all others random.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Mixture {
    /// Bits of the label that are fixed, and their values.
    pub(crate) fixed: u8,
    pub(crate) value: u8,
    pub(crate) mean: Color,
    noise: f32,
}

/// What the colors of a palette can be mixed to.
#[derive(Debug)]
pub(crate) struct Mixer {
    pub(crate) palette: Palette,
    /// Colors by label, or gray of the same brightness for a gradient.
    colors: Vec<Color>,
    /// All mixtures by number of fixed bits.
    mixtures: Vec<Vec<Mixture>>,
    /// Colors from dark to light, if they form a gradient.
    gradient: Option<Vec<Color>>,
}

impl Mixer {
    pub(crate) fn new(palette: Palette) -> Self {
        let mut colors = palette
            .colors()
            .iter()
            .map(|&color| to_mixture(color))
            .collect::<Vec<_>>();
        let gradient = palette.is_gradient().then(|| {
            let mut stops = colors.clone();
            stops.sort_unstable_by(|a, b| dot(&LUMA, a).total_cmp(&dot(&LUMA, b)));
            for color in &mut colors {
                *color = [dot(&LUMA, color); 3];
            }
            stops
        });
        let mut mixtures = vec![Vec::new(); palette.bits() + 1];
        let labels = 0..colors.len() as u8;
        for fixed in labels.clone() {
            for value in labels.clone().filter(|value| value & !fixed == 0) {
                let members = labels
                    .clone()
                    .filter(|label| label & fixed == value)
                    .map(|label| colors[usize::from(label)])
                    .collect::<Vec<_>>();
                let mean = mean(&members);
                let errors = members
                    .iter()
                    .map(|&color| weigh(combine(color, -1.0, mean)));
                mixtures[fixed.count_ones() as usize].push(Mixture {
                    fixed,
                    value,
                    mean,
                    noise: NOISE * errors.sum::<f32>() / members.len() as f32,
                });
            }
        }
        Self {
            palette,
            colors,
            mixtures,
            gradient,
        }
    }

    /// The lightest color, opaque.
    pub(crate) fn light(&self) -> Rgba<u8> {
        let [r, g, b] = self.palette.color(light_label(self.palette.bits()));
        Rgba([r, g, b, u8::MAX])
    }

    /// Mean distance of a color from the nearest other one, relative to the sRGB range.
    pub(crate) fn spacing(&self) -> f32 {
        let colors = self.palette.colors();
        let nearest = colors.iter().map(|&color| {
            let others = colors.iter().filter(|&&other| other != color);
            let distances = others.map(|other| {
                let axes = color.iter().zip(other);
                axes.map(|(a, b)| f32::from(a.abs_diff(*b)).powi(2))
                    .sum::<f32>()
                    .sqrt()
            });
            distances.fold(f32::INFINITY, f32::min)
        });
        nearest.sum::<f32>() / (255.0 * colors.len() as f32)
    }

    pub(crate) fn color(&self, label: u8) -> Color {
        self.colors[usize::from(label)]
    }

    /// Brings a color with the brightness `luma` to the range of the palette, of which `level`
    /// is the share. Gradients replace the color by gray.
    pub(crate) fn adapt(&self, color: Color, level: f32) -> Color {
        let Some([dark, .., light]) = self.gradient.as_deref() else {
            let luma = dot(&LUMA, &color);
            return color.map(|value| (value + level - luma).clamp(0.0, 1.0));
        };
        let (dark, light) = (dot(&LUMA, dark), dot(&LUMA, light));
        [dark + level * (light - dark); 3]
    }

    /// The color to draw for a mixed one, which is that of the same brightness in a gradient.
    pub(crate) fn drawn(&self, color: Color) -> Color {
        let Some(stops) = &self.gradient else {
            return color;
        };
        let luma = |color: &Color| dot(&LUMA, color);
        let wanted = luma(&color);
        let last = stops.len() - 1;
        let above = stops[1..last].partition_point(|stop| luma(stop) < wanted) + 1;
        let (low, high) = (stops[above - 1], stops[above]);
        let share = (wanted - luma(&low)) / (luma(&high) - luma(&low)).max(f32::EPSILON);
        combine(low, share.clamp(0.0, 1.0), combine(high, -1.0, low))
    }

    /// Mixture with `count` fixed bits that comes closest to `wanted`, and its error.
    pub(crate) fn nearest(&self, count: usize, wanted: Color) -> (Mixture, f32) {
        self.mixtures[count]
            .iter()
            .map(|mixture| {
                let error = weigh(combine(mixture.mean, -1.0, wanted));
                (*mixture, error + mixture.noise)
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .expect("every number of fixed bits has mixtures")
    }

    /// Colors that areas can take if `count` bits of each module are fixed and modules may move
    /// by the share `pull` toward any color.
    pub(crate) fn hull(&self, count: usize, pull: f32) -> Hull {
        let center = self.mixtures[0][0].mean;
        let faces = (0..27)
            .map(|index| [index / 9, index / 3 % 3, index % 3].map(|step| step as f32 - 1.0))
            .filter(|direction| *direction != [0.0; 3])
            .map(|direction| {
                let mixed = self.mixtures[count]
                    .iter()
                    .map(|mixture| dot(&direction, &mixture.mean))
                    .fold(f32::NEG_INFINITY, f32::max);
                let cube = direction.iter().map(|axis| axis.max(0.0)).sum::<f32>();
                let limit = (1.0 - pull) * mixed + pull * cube;
                (direction, limit - dot(&direction, &center))
            })
            .collect();
        Hull { center, faces }
    }
}

/// Convex set of colors.
#[derive(Debug)]
pub(crate) struct Hull {
    center: Color,
    /// Directions, and how far the set extends from the center along each of them.
    faces: Vec<(Color, f32)>,
}

impl Hull {
    /// Moves `color` toward the center so far that it lies in the set.
    pub(crate) fn fit(&self, color: Color) -> Color {
        let offset = combine(color, -1.0, self.center);
        let excess = self
            .faces
            .iter()
            .map(|(direction, limit)| dot(direction, &offset) / limit.max(1e-3))
            .fold(0.0, f32::max);
        let share = (1.0 + excess.powf(KNEE)).powf(-1.0 / KNEE);
        combine(self.center, share, offset)
    }
}

fn mean(colors: &[Color]) -> Color {
    let share = 1.0 / colors.len() as f32;
    colors
        .iter()
        .fold([0.0; 3], |sum, &color| combine(sum, share, color))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mixer(name: &str) -> Mixer {
        Mixer::new(name.parse().expect("a known palette"))
    }

    fn distance(a: Color, b: Color) -> f32 {
        combine(a, -1.0, b).iter().map(|value| value.abs()).sum()
    }

    #[test]
    fn gradients_follow_the_brightness() {
        let color = [0.9, 0.2, 0.4];
        for name in ["viridis8", "magma4", "sunset8", "blues8"] {
            let mixer = mixer(name);
            let lumas = [0.0, 0.25, 0.5, 0.75, 1.0].map(|level| {
                let gray = mixer.adapt(color, level);
                let drawn = mixer.drawn(gray);
                assert!((dot(&LUMA, &drawn) - gray[0]).abs() < 1e-3, "{name}");
                gray[0]
            });
            assert!(lumas.is_sorted(), "{name}");
            let palette = mixer.palette;
            let light = to_mixture(palette.color(light_label(palette.bits())));
            assert!(distance(mixer.drawn([1.0; 3]), light) < 1e-3, "{name}");
        }
        for name in ["rgb8", "rainbow8"] {
            assert_eq!(mixer(name).drawn(color), color);
        }
    }

    #[test]
    fn gradients_have_closer_colors() {
        assert!((mixer("rgb4").spacing() - 1.0).abs() < 0.01);
        assert!(mixer("magma8").spacing() < 0.5 * mixer("rgb8").spacing());
    }

    #[test]
    fn fixing_all_bits_gives_the_colors_themselves() {
        let mixer = mixer("rgb8");
        for label in 0..8 {
            let color = mixer.color(label);
            let (mixture, error) = mixer.nearest(3, color);
            assert_eq!((mixture.fixed, mixture.value, error), (0b111, label, 0.0));
        }
        let (nothing, _) = mixer.nearest(0, mixer.color(5));
        assert_eq!(nothing.fixed, 0);
    }

    #[test]
    fn hulls_grow_with_freedom_and_pull() {
        let mixer = mixer("rgb8");
        let white = [1.0; 3];
        let reached = [(1, 0.0), (2, 0.0), (2, 0.3), (3, 0.3)]
            .map(|(count, pull)| dot(&LUMA, &mixer.hull(count, pull).fit(white)));
        assert!(reached.is_sorted(), "{reached:?}");
        assert!(reached[3] <= 1.0 && reached[0] > 0.5, "{reached:?}");
        let hull = mixer.hull(2, 0.0);
        let gray = mixer.nearest(0, white).0.mean;
        assert!(distance(hull.fit(gray), gray) < 1e-6);
    }
}
