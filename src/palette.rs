//! Colors a code can be drawn in. Only the encoder knows them: the decoder learns the
//! colors of each photo from the pilots.

use std::str::FromStr;

use image::{RgbaImage, imageops};

use crate::constellation::{Srgb, choose_colors, luma};
use crate::error::{QoolrError, QoolrResult};
use crate::layout::{MAX_BITS, MAX_COLORS};
use crate::linear::round;

/// Smallest difference in luma between the darkest and lightest color.
const MIN_CONTRAST: u16 = 128;
/// Points of a gradient the colors are chosen from.
const GRADIENT_STEPS: usize = 128;
/// Steps in which the darkest and lightest color may move toward black and white.
const EXTENSION_STEPS: u16 = 64;
/// Longest list of colors to choose from; the search looks at every pair.
const MAX_CANDIDATES: usize = 512;
/// Columns and rows of the reduced picture that colors are taken from.
const PICTURE_SAMPLES: u32 = 22;

macro_rules! by_name {
    ($($name:ident),* $(,)?) => {
        [$((stringify!($name), &colorous::$name)),*]
    };
}

/// Every continuous [`colorous`] gradient.
const GRADIENTS: [(&str, &colorous::Gradient); 38] = by_name![
    VIRIDIS,
    MAGMA,
    INFERNO,
    PLASMA,
    CIVIDIS,
    TURBO,
    WARM,
    COOL,
    CUBEHELIX,
    RAINBOW,
    SINEBOW,
    SPECTRAL,
    RED_BLUE,
    RED_GREY,
    RED_YELLOW_BLUE,
    RED_YELLOW_GREEN,
    BROWN_GREEN,
    PINK_GREEN,
    PURPLE_GREEN,
    PURPLE_ORANGE,
    BLUES,
    GREENS,
    GREYS,
    ORANGES,
    PURPLES,
    REDS,
    BLUE_GREEN,
    BLUE_PURPLE,
    GREEN_BLUE,
    ORANGE_RED,
    PURPLE_BLUE,
    PURPLE_BLUE_GREEN,
    PURPLE_RED,
    RED_PURPLE,
    YELLOW_GREEN,
    YELLOW_GREEN_BLUE,
    YELLOW_ORANGE_BROWN,
    YELLOW_ORANGE_RED,
];

/// Gradients through several hues, which keeps their colors easy to tell apart.
const THEMES: [(&str, &[u32]); 10] = [
    (
        "SUNSET",
        &[0x1b0b3b, 0x6a1b9a, 0xe0245e, 0xff7b3a, 0xffd166, 0xfff6dc],
    ),
    (
        "OCEAN",
        &[0x031430, 0x0a3d91, 0x0091d5, 0x1fd1b2, 0xa8f0c6, 0xf6fff8],
    ),
    (
        "FOREST",
        &[0x10200f, 0x1f5c2e, 0x7a4a1e, 0x6fae3a, 0xe3c14b, 0xfaf6e0],
    ),
    (
        "CANDY",
        &[0x3a0a45, 0xe6007e, 0x3f8efc, 0xff8ac6, 0x8ef0e0, 0xfff5fb],
    ),
    (
        "NEON",
        &[0x08001a, 0x5b00ff, 0xff00a8, 0x00d5ff, 0x39ff14, 0xf8ff9e],
    ),
    (
        "AURORA",
        &[0x050b2c, 0x3b2a8c, 0x0f8f8a, 0x34e39a, 0xc58bff, 0xf2fff4],
    ),
    (
        "EMBER",
        &[0x140505, 0x7a0c0c, 0xe03a00, 0xff9a00, 0xffdf6b, 0xfffbe8],
    ),
    (
        "BERRY",
        &[0x1d0628, 0x5a189a, 0xc2185b, 0x5c7cfa, 0xffa3c4, 0xfff3f7],
    ),
    (
        "RETRO",
        &[0x1d2b38, 0x006d77, 0xd1495b, 0xedae49, 0x83c5be, 0xfdf6e3],
    ),
    (
        "ICE",
        &[0x06142e, 0x27408b, 0x6a5acd, 0x3fb8e8, 0xb8e6ff, 0xfcffff],
    ),
];

/// Paper, the solid process inks, and the overprints of two of them, from the cheapest to print to
/// the most expensive one: white, black, cyan, magenta, yellow, red, green and blue.
const INKS: [u32; 8] = [
    0xffffff, 0x000000, 0x00aeef, 0xec008c, 0xfff200, 0xed1c24, 0x00a651, 0x2e3192,
];

/// Every categorical [`colorous`] palette.
const CATEGORIES: [(&str, &[colorous::Color]); 10] = by_name![
    ACCENT, CATEGORY10, DARK2, PAIRED, PASTEL1, PASTEL2, SET1, SET2, SET3, TABLEAU10,
];

/// Colors used to draw a code.
///
/// # Examples
///
/// ```
/// use qoolr::{Palette, QoolrConfig};
///
/// let spectral = Palette::gradient(colorous::SPECTRAL, 3)?;
/// assert_eq!("spectral8".parse(), Ok(spectral));
/// let config = QoolrConfig::new().with_palette(spectral);
/// # Ok::<(), qoolr::QoolrError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    /// Colors by label; only the first `1 << bits` are used.
    colors: [Srgb; MAX_COLORS],
    bits: usize,
    /// True if the colors were taken from a line that gets steadily lighter or darker.
    is_gradient: bool,
}

impl Default for Palette {
    /// The same as [`Palette::rgb8`].
    fn default() -> Self {
        Self::rgb8()
    }
}

impl Palette {
    /// Eight colors near the corners of the RGB cube, the most robust choice.
    ///
    /// The camera sees blue worst. So the four colors with blue are drawn toward green
    /// and those without it away from green, which makes blue visible in the brightness.
    #[must_use]
    pub fn rgb8() -> Self {
        Self::from_table(&[
            0x000000, 0xff0000, 0x0050ff, 0xff50ff, 0x00d000, 0xffd000, 0x00ffff, 0xffffff,
        ])
    }

    /// Black, green, magenta and white: two bits per square, for small or blurry photos.
    #[must_use]
    pub fn rgb4() -> Self {
        Self::from_table(&[0x000000, 0xffffff, 0xff00ff, 0x00ff00])
    }

    /// Two levels of red and blue and four levels of green: four bits per square.
    #[must_use]
    pub fn rgb16() -> Self {
        Self::from_table(&[
            0x000000, 0x0000ff, 0x00ff00, 0x00ffff, 0xff0000, 0xff00ff, 0xffff00, 0xffffff,
            0x005e00, 0x005eff, 0x00b200, 0x00b2ff, 0xff5e00, 0xff5eff, 0xffb200, 0xffb2ff,
        ])
    }

    /// Solid printing inks, which are cheap to print on packaging because none of them needs a
    /// halftone.
    ///
    /// Two colors are white and black, four add cyan and magenta, and eight add yellow and the
    /// overprints red (magenta and yellow), green (cyan and yellow) and blue (cyan and magenta).
    /// White is the bare paper.
    ///
    /// Images store them as RGB. The print shop has to assign the inks, because an automatic
    /// conversion mixes every color, even black, from several inks.
    ///
    /// # Arguments
    ///
    /// * `bits` - Bits per square from 1 to 3, which gives 2 to 8 colors.
    ///
    /// # Errors
    ///
    /// Returns [`QoolrError::InvalidPalette`] if `bits` is out of range.
    ///
    /// # Examples
    ///
    /// ```
    /// let cyan = [0x00, 0xae, 0xef];
    /// assert!(qoolr::Palette::cmyk(2)?.colors().contains(&cyan));
    /// # Ok::<(), qoolr::QoolrError>(())
    /// ```
    pub fn cmyk(bits: usize) -> QoolrResult<Self> {
        match bits {
            1..=3 => Self::choose(from_hexes(&INKS[..1 << bits]), bits),
            _ => invalid("cmyk has 2, 4 or 8 colors"),
        }
    }

    /// Picks the most distinguishable colors of a [`colorous`] gradient.
    ///
    /// Works for all of them, whether brightness rises, falls, peaks in the middle or
    /// goes around in circles. The colors are not evenly spaced: they are as far apart as
    /// possible for a camera. If the gradient holds too little contrast between dark and
    /// light, its darkest color is moved toward black and its lightest one toward white,
    /// both by the same share and no more than needed.
    ///
    /// # Arguments
    ///
    /// * `gradient` - Any continuous gradient.
    /// * `bits` - Bits per square from 1 to 4, which gives 2 to 16 colors.
    ///
    /// # Errors
    ///
    /// Returns [`QoolrError::InvalidPalette`] if `bits` is out of range.
    pub fn gradient(gradient: colorous::Gradient, bits: usize) -> QoolrResult<Self> {
        let colors = (0..GRADIENT_STEPS)
            .map(|step| gradient.eval_rational(step, GRADIENT_STEPS).into_array())
            .collect();
        Self::choose_along(colors, bits)
    }

    /// Picks the most distinguishable colors of a gradient through evenly spaced `stops`.
    ///
    /// Contrast is extended as in [`Palette::gradient`].
    ///
    /// # Errors
    ///
    /// Returns [`QoolrError::InvalidPalette`] if `bits` is not between 1 and 4, or if the
    /// stops are too few or too similar.
    pub fn from_stops(stops: &[[u8; 3]], bits: usize) -> QoolrResult<Self> {
        let [_, _, ..] = stops else {
            return invalid("a gradient needs at least two stops");
        };
        Self::choose_along(between(stops, GRADIENT_STEPS), bits)
    }

    /// Uses the given colors in any order. Repeated ones count once.
    ///
    /// Of a list whose length is not a power of two, or of more than 16 colors, the most
    /// distinguishable 2, 4, 8 or 16 are used. Contrast is extended as in
    /// [`Palette::gradient`].
    ///
    /// # Errors
    ///
    /// Returns [`QoolrError::InvalidPalette`] if there are fewer than 2 or more than 512
    /// colors, or if the colors are too similar.
    pub fn from_colors(colors: &[[u8; 3]]) -> QoolrResult<Self> {
        let mut colors = colors.to_vec();
        colors.sort_unstable();
        colors.dedup();
        let Some(bits) = colors.len().checked_ilog2().filter(|&bits| bits > 0) else {
            return invalid("a palette needs at least two different colors");
        };
        if colors.len() > MAX_CANDIDATES {
            return invalid("a list may have at most 512 colors");
        }
        Self::choose(colors, (bits as usize).min(MAX_BITS))
    }

    /// Picks the most distinguishable colors of `picture`, which suits codes that show it.
    ///
    /// The colors are closer together than those of [`Palette::rgb8`], so the code needs
    /// better photos. Contrast is extended as in [`Palette::gradient`].
    ///
    /// # Arguments
    ///
    /// * `picture` - Its transparent parts are ignored.
    /// * `bits` - Bits per square from 1 to 4, which gives 2 to 16 colors.
    ///
    /// # Errors
    ///
    /// Returns [`QoolrError::InvalidPalette`] if `bits` is out of range or the picture has too
    /// few colors.
    pub fn from_picture(picture: &RgbaImage, bits: usize) -> QoolrResult<Self> {
        let small = imageops::thumbnail(picture, PICTURE_SAMPLES, PICTURE_SAMPLES);
        let mut colors = small
            .pixels()
            .filter(|pixel| pixel.0[3] == u8::MAX)
            .map(|pixel| [pixel.0[0], pixel.0[1], pixel.0[2]])
            .collect::<Vec<_>>();
        let by_luma = |&color: &Srgb| luma(color);
        let ends = colors.iter().copied().min_by_key(by_luma);
        let ends = ends.zip(colors.iter().copied().max_by_key(by_luma));
        let (dark, light) = ends.ok_or(QoolrError::InvalidPalette {
            reason: "the picture is transparent",
        })?;
        let mut ends = [dark, light];
        extend_contrast(&mut ends);
        // Flat pictures have too few colors of their own.
        colors.extend((0..=MAX_COLORS).map(|step| {
            let share = step as f32 / MAX_COLORS as f32;
            blend(ends[0], ends[1], share)
        }));
        Self::choose(colors, bits)
    }

    /// Names understood when a palette is parsed from text, in lower case.
    ///
    /// A name may be followed by the number of colors, as in `viridis4`; without one it
    /// stands for eight colors. Case, spaces, `-` and `_` do not matter. Text may also be a
    /// list of colors such as `#14183c,#c8285a,#ff8c5a,#fff0dc`, which is passed to
    /// [`Palette::from_colors`].
    pub fn names() -> impl Iterator<Item = String> {
        let gradients = GRADIENTS.iter().map(|(name, _)| *name);
        let themes = THEMES.iter().map(|(name, _)| *name);
        let categories = CATEGORIES.iter().map(|(name, _)| *name);
        ["RGB", "CMYK"]
            .into_iter()
            .chain(themes)
            .chain(gradients)
            .chain(categories)
            .map(str::to_ascii_lowercase)
    }

    /// Evenly spaced colors of a named palette, for example to show it in a menu.
    ///
    /// These are the original colors in their original order. A code uses the most
    /// distinguishable of them, with more contrast where necessary.
    ///
    /// # Arguments
    ///
    /// * `name` - One of [`Palette::names`], without a number of colors.
    /// * `count` - Number of colors, at least 2. `rgb` and `cmyk` have 8, categorical palettes have
    ///   at most 12, and all of them ignore it.
    ///
    /// # Returns
    ///
    /// The colors, or `None` if there is no such palette or `count` is too small.
    ///
    /// # Examples
    ///
    /// ```
    /// let colors = qoolr::Palette::samples("greys", 5).expect("a known palette");
    /// assert_eq!((colors[0], colors[4]), ([255, 255, 255], [0, 0, 0]));
    /// ```
    #[must_use]
    pub fn samples(name: &str, count: usize) -> Option<Vec<[u8; 3]>> {
        if count < 2 {
            return None;
        }
        let name = simplified(name);
        let is_named = |known: &str| simplified(known) == name;
        if let Some((_, stops)) = THEMES.iter().find(|(known, _)| is_named(known)) {
            return Some(between(&from_hexes(stops), count));
        }
        if let Some((_, gradient)) = GRADIENTS.iter().find(|(known, _)| is_named(known)) {
            let last = (count - 1) as f64;
            let color = |step| gradient.eval_continuous(step as f64 / last).into_array();
            return Some((0..count).map(color).collect());
        }
        if name == "rgb" {
            return Some(Self::rgb8().colors().to_vec());
        }
        if name == "cmyk" {
            return Some(from_hexes(&INKS));
        }
        let (_, colors) = CATEGORIES.iter().find(|(known, _)| is_named(known))?;
        Some(colors.iter().map(|color| color.into_array()).collect())
    }

    /// Bits stored in each square.
    #[must_use]
    pub fn bits(&self) -> usize {
        self.bits
    }

    /// Colors in the order of the bit patterns they stand for.
    #[must_use]
    pub fn colors(&self) -> &[[u8; 3]] {
        &self.colors[..1 << self.bits]
    }

    /// Says which colors are used if they are not exactly those that were `listed`.
    #[cfg(any(feature = "cli", feature = "python"))]
    pub(crate) fn describe_changes(&self, listed: &[Srgb]) -> Option<String> {
        let colors = self.colors();
        let is_same = colors.iter().all(|color| listed.contains(color))
            && listed.iter().all(|color| colors.contains(color));
        if is_same {
            return None;
        }
        let names = colors
            .iter()
            .map(|[red, green, blue]| format!("#{red:02x}{green:02x}{blue:02x}"))
            .collect::<Vec<_>>();
        Some(format!(
            "the code uses {} and not exactly your colors, because it needs 2, 4, 8 or 16 that \
             are easy to tell apart",
            names.join(", ")
        ))
    }

    /// Color drawn for `label`.
    pub(crate) fn color(&self, label: u8) -> Srgb {
        self.colors[usize::from(label)]
    }

    /// Uses `0xrrggbb` colors, listed by label.
    fn from_table(table: &[u32]) -> Self {
        let mut colors = [[0; 3]; MAX_COLORS];
        for (color, value) in colors.iter_mut().zip(table) {
            *color = from_hex(*value);
        }
        Self {
            colors,
            bits: table.len().ilog2() as usize,
            is_gradient: false,
        }
    }

    /// Extends the contrast of `candidates` if necessary and picks `2^bits` of them.
    fn choose(mut candidates: Vec<Srgb>, bits: usize) -> QoolrResult<Self> {
        if !(1..=MAX_BITS).contains(&bits) {
            return invalid("a palette needs 2, 4, 8 or 16 colors");
        }
        extend_contrast(&mut candidates);
        let colors = choose_colors(&candidates, bits).ok_or(QoolrError::InvalidPalette {
            reason: "the colors are too similar",
        })?;
        Ok(Self {
            colors,
            bits,
            is_gradient: false,
        })
    }

    /// Like [`Self::choose`] for candidates along a line.
    fn choose_along(candidates: Vec<Srgb>, bits: usize) -> QoolrResult<Self> {
        let is_gradient = candidates.iter().is_sorted_by_key(|&color| luma(color))
            || candidates
                .iter()
                .rev()
                .is_sorted_by_key(|&color| luma(color));
        let palette = Self::choose(candidates, bits)?;
        Ok(Self {
            is_gradient,
            ..palette
        })
    }

    /// True if the colors form a line from dark to light.
    pub(crate) fn is_gradient(&self) -> bool {
        self.is_gradient
    }
}

impl FromStr for Palette {
    type Err = QoolrError;

    /// Parses a name from [`Palette::names`] or a list of hexadecimal colors.
    fn from_str(text: &str) -> QoolrResult<Self> {
        if text.contains(',') {
            let colors = text.split(',').map(parse_color).collect::<Option<Vec<_>>>();
            return colors.map_or_else(
                || invalid("colors must look like #14183c"),
                |colors| Self::from_colors(&colors),
            );
        }
        let name = simplified(text);
        let bits_after = |prefix: &str| match name.strip_prefix(&simplified(prefix))? {
            "2" => Some(1),
            "4" => Some(2),
            "" | "8" => Some(3),
            "16" => Some(4),
            _ => None,
        };
        match bits_after("RGB") {
            Some(2) => return Ok(Self::rgb4()),
            Some(3) => return Ok(Self::rgb8()),
            Some(4) => return Ok(Self::rgb16()),
            _ => {}
        }
        if let Some(bits) = bits_after("CMYK") {
            return Self::cmyk(bits);
        }
        for (name, stops) in THEMES {
            if let Some(bits) = bits_after(name) {
                return Self::from_stops(&from_hexes(stops), bits);
            }
        }
        for (name, gradient) in GRADIENTS {
            if let Some(bits) = bits_after(name) {
                return Self::gradient(*gradient, bits);
            }
        }
        for (name, colors) in CATEGORIES {
            if let Some(bits) = bits_after(name) {
                if colors.len() < 1 << bits {
                    return invalid("it has fewer colors than that");
                }
                let colors = colors.iter().map(|color| color.into_array()).collect();
                return Self::choose(colors, bits);
            }
        }
        invalid(
            "expected a name such as rgb8 or viridis8 with 2, 4, 8 or 16 colors, \
             or a list of colors",
        )
    }
}

/// `count` evenly spaced colors, at least 2, of the gradient through two or more `stops`.
fn between(stops: &[Srgb], count: usize) -> Vec<Srgb> {
    let last = count - 1;
    (0..count)
        .map(|step| {
            let position = step * (stops.len() - 1);
            let first = (position / last).min(stops.len() - 2);
            let share = (position - first * last) as f32 / last as f32;
            blend(stops[first], stops[first + 1], share)
        })
        .collect()
}

fn invalid<T>(reason: &'static str) -> QoolrResult<T> {
    Err(QoolrError::InvalidPalette { reason })
}

/// Lower-case letters and digits of a palette name.
fn simplified(name: &str) -> String {
    name.chars()
        .filter(|letter| !matches!(letter, ' ' | '-' | '_'))
        .map(|letter| letter.to_ascii_lowercase())
        .collect()
}

/// Reads a color in CSS notation.
///
/// # Arguments
///
/// * `text` - Six hexadecimal digits such as `#ff8c5a`; the `#` is optional.
///
/// # Returns
///
/// Red, green and blue, or `None` if `text` is no color.
#[must_use]
pub fn parse_color(text: &str) -> Option<[u8; 3]> {
    let text = text.trim();
    let digits = text.strip_prefix('#').unwrap_or(text);
    let is_valid = digits.len() == 6 && digits.bytes().all(|digit| digit.is_ascii_hexdigit());
    let value = u32::from_str_radix(digits, 16).ok().filter(|_| is_valid)?;
    Some(from_hex(value))
}

/// Color written as `0xrrggbb`.
fn from_hex(value: u32) -> Srgb {
    let [_, red, green, blue] = value.to_be_bytes();
    [red, green, blue]
}

/// The same for a list.
fn from_hexes(values: &[u32]) -> Vec<Srgb> {
    values.iter().copied().map(from_hex).collect()
}

/// Moves the darkest color toward black and the lightest one toward white until they
/// differ enough for the anchors.
fn extend_contrast(colors: &mut [Srgb]) {
    let indices = 0..colors.len();
    let (Some(dark), Some(light)) = (
        indices.clone().min_by_key(|&index| luma(colors[index])),
        indices.max_by_key(|&index| luma(colors[index])),
    ) else {
        return;
    };
    let ends = (colors[dark], colors[light]);
    for step in 0..=EXTENSION_STEPS {
        let share = f32::from(step) / f32::from(EXTENSION_STEPS);
        colors[dark] = blend(ends.0, [0; 3], share);
        colors[light] = blend(ends.1, [u8::MAX; 3], share);
        if luma(colors[light]).abs_diff(luma(colors[dark])) >= 4 * MIN_CONTRAST {
            return;
        }
    }
}

/// Color that is the given share of the way from `a` to `b`.
pub(crate) fn blend(a: Srgb, b: Srgb, share: f32) -> Srgb {
    std::array::from_fn(|channel| {
        let (a, b) = (f32::from(a[channel]), f32::from(b[channel]));
        round(a + share * (b - a)) as u8
    })
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;
    use crate::layout::{DARK, light_label};

    #[test]
    fn every_gradient_gives_distinct_colors_with_contrast() {
        for (name, gradient) in GRADIENTS {
            for bits in 1..=MAX_BITS {
                let palette = Palette::gradient(*gradient, bits)
                    .unwrap_or_else(|error| panic!("{name} with {bits} bits: {error}"));
                let [dark, light] = [DARK, light_label(bits)].map(|label| palette.color(label));
                assert!(luma(light) - luma(dark) >= 4 * MIN_CONTRAST, "{name}");
                for (index, &color) in palette.colors().iter().enumerate() {
                    assert!((luma(dark)..=luma(light)).contains(&luma(color)), "{name}");
                    assert!(!palette.colors()[..index].contains(&color), "{name}");
                }
            }
        }
    }

    #[test]
    fn themes_give_distinct_colors() {
        for (name, stops) in THEMES {
            let stops = from_hexes(stops);
            for bits in 1..=MAX_BITS {
                let palette = Palette::from_stops(&stops, bits)
                    .unwrap_or_else(|error| panic!("{name} with {bits} bits: {error}"));
                for (index, color) in palette.colors().iter().enumerate() {
                    assert!(!palette.colors()[..index].contains(color), "{name}");
                }
            }
        }
    }

    #[test]
    fn pictures_give_palettes() {
        let stripes = RgbaImage::from_fn(80, 60, |x, _| {
            let colors = [[20, 20, 60], [200, 30, 40], [250, 230, 200], [40, 120, 200]];
            let [r, g, b] = colors[x as usize / 20];
            Rgba([r, g, b, 255])
        });
        let palette = Palette::from_picture(&stripes, 2).expect("four distinct colors");
        assert!(palette.colors().contains(&[200, 30, 40]), "{palette:?}");
        for bits in 1..=3 {
            let flat = RgbaImage::from_pixel(9, 9, Rgba([200, 30, 60, 255]));
            assert!(Palette::from_picture(&flat, bits).is_ok(), "{bits}");
        }
        for (picture, bits) in [(RgbaImage::new(9, 9), 3), (stripes, 5)] {
            let error = Palette::from_picture(&picture, bits);
            assert!(matches!(error, Err(QoolrError::InvalidPalette { .. })));
        }
    }

    #[test]
    fn samples_run_from_end_to_end() {
        let theme = Palette::samples("sunset", 11).expect("a theme");
        assert_eq!(theme.len(), 11);
        for (index, &stop) in THEMES[0].1.iter().enumerate() {
            assert_eq!(theme[2 * index], from_hex(stop));
        }
        let gradient = Palette::samples("Red Blue", 2).expect("a gradient");
        let ends = [0.0, 1.0].map(|end| colorous::RED_BLUE.eval_continuous(end).into_array());
        assert_eq!(gradient, ends);
        assert_eq!(Palette::samples("set1", 3).map(|set| set.len()), Some(9));
        assert_eq!(Palette::samples("viridis", 1), None);
        assert_eq!(Palette::samples("no such palette", 8), None);
        for name in Palette::names() {
            assert!(Palette::samples(&name, 8).is_some(), "{name}");
        }
    }

    #[test]
    fn every_name_parses() {
        for name in Palette::names() {
            assert_eq!(
                name.parse::<Palette>(),
                format!("{}-8", name.to_uppercase()).parse(),
                "{name}"
            );
            assert_eq!(
                format!("{name}4").parse::<Palette>().map(|p| p.bits()),
                Ok(2)
            );
        }
        assert_eq!("rgb16".parse(), Ok(Palette::rgb16()));
        assert!("rgb2".parse::<Palette>().is_err());
        assert!("viridis5".parse::<Palette>().is_err());
        assert!("".parse::<Palette>().is_err());
    }

    #[test]
    fn cmyk_uses_the_cheapest_inks_unchanged() {
        for bits in 1..=3 {
            let palette = Palette::cmyk(bits).expect("enough inks");
            let mut colors = palette.colors().to_vec();
            let mut inks = from_hexes(&INKS[..1 << bits]);
            colors.sort_unstable();
            inks.sort_unstable();
            assert_eq!(colors, inks);
            assert_eq!(format!("CMYK {}", 1 << bits).parse(), Ok(palette));
        }
        for bits in [0, 4] {
            assert!(Palette::cmyk(bits).is_err(), "{bits}");
        }
        assert!("cmyk16".parse::<Palette>().is_err());
    }

    #[test]
    fn color_lists_parse() {
        let colors = [[20, 24, 60], [200, 40, 90], [255, 140, 90], [255, 240, 220]];
        let palette = "#14183c, #C8285a,ff8c5a,#fff0dc".parse::<Palette>();
        assert_eq!(palette, Palette::from_colors(&colors));
        for text in ["#14183c,", "#14183c,#+8285a", "#14183c,#fff"] {
            assert!(text.parse::<Palette>().is_err(), "{text}");
        }
    }

    #[test]
    fn repeated_colors_count_once() {
        let repeated = Palette::from_colors(&[[0; 3], [255; 3], [255; 3], [255; 3]]);
        assert_eq!(repeated, Palette::from_colors(&[[0; 3], [255; 3]]));
    }

    #[test]
    fn enough_contrast_is_left_alone() {
        let colors = [[0, 0, 80], [255, 255, 200]];
        let palette = Palette::from_colors(&colors).expect("two clearly different colors");
        assert_eq!(palette.colors(), colors);
    }

    #[test]
    fn weak_contrast_is_extended_as_little_as_possible() {
        let palette = Palette::from_colors(&[[100; 3], [150; 3]]).expect("two different grays");
        let contrast = luma(palette.colors()[1]) - luma(palette.colors()[0]);
        assert!((4 * MIN_CONTRAST..4 * MIN_CONTRAST + 20).contains(&contrast));
    }

    #[test]
    fn unusable_lists_are_refused() {
        for colors in [&[][..], &[[0; 3]], &[[0; 3], [0; 3]]] {
            assert!(Palette::from_colors(colors).is_err());
        }
        assert!(Palette::from_colors(&[[0; 3]; MAX_CANDIDATES + 1]).is_err());
        assert!(Palette::from_stops(&[[0; 3]], 2).is_err());
        assert!(Palette::gradient(colorous::VIRIDIS, 0).is_err());
        assert!(Palette::gradient(colorous::VIRIDIS, MAX_BITS + 1).is_err());
    }

    #[test]
    fn stops_are_reached_exactly() {
        let stops = [[255, 255, 255], [0, 128, 255], [0, 0, 0]];
        let palette = Palette::from_stops(&stops, 1).expect("black and white differ");
        assert_eq!(palette.colors(), [[0; 3], [255; 3]]);
    }
}
