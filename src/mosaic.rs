//! Symbols whose modules form a picture.
//!
//! A message rarely fills its symbol. The room that is left holds filler of any value, and
//! the code is linear, so the filler can be chosen such that about as many code bits as there
//! are filler bits get a wanted value, wherever they are. The encoder spends them where they
//! make a module resemble the picture most and lets error diffusion make up for the rest.
//! Then every module is drawn in a color that lies slightly nearer to the picture than the
//! palette does.

use std::fmt;

use image::imageops::{self, FilterType};
use image::{Pixel, RgbaImage};

use crate::config::QoolrConfig;
use crate::constellation::Srgb;
use crate::encode::{Symbol, encode_info, pack};
use crate::error::QoolrResult;
use crate::frame::{FILLED_EXTRA_BYTES, filled_bits, pack_bits};
use crate::hash::mix;
use crate::layout::Format;
use crate::ldpc::MIN_PLAIN_COLUMNS;
use crate::linear::{Color, dot};
use crate::mixer::{LUMA, Mixer, Mixture, combine, from_mixture, to_mixture};
use crate::payload::Payload;
use crate::steer::{Wish, steer};
use crate::tables::FormatTables;

/// Tiles per side below which pictures are hard to recognize.
const MIN_SIDE: usize = 130;
/// Largest share of the way from its palette color to the picture that a module may move, for
/// a palette whose colors are as far apart as black and one primary color.
const MAX_PULL: f32 = 0.4;
const DEFAULT_STRENGTH: f32 = 0.5;
/// Share of the darkest and lightest modules that contrast enhancement may clip.
const CLIPPED: f32 = 0.01;
/// Smallest range of brightness that is stretched to the full one.
const MIN_RANGE: f32 = 0.1;
/// Largest factor by which contrast enhancement makes colors more vivid.
const MAX_VIVIDNESS: f32 = 1.5;
/// Share of the error of a module that its neighbors make up for.
const DIFFUSED: f32 = 0.95;
/// Largest error that is passed on.
const MAX_ERROR: f32 = 0.6;
/// Largest advantage that chance gives a module over another, relative to its own merit.
const MAX_CHANCE: f32 = 0.25;

/// A picture for [`encode_picture`].
///
/// It is cut to a square and its contrast is enhanced. Transparent parts take the lightest
/// color of the palette. With a gradient, brightness decides about the color; other palettes
/// mix the colors of the picture.
///
/// # Examples
///
/// ```
/// use qoolr::image::{Rgba, RgbaImage};
/// use qoolr::{Picture, QoolrConfig, decode_image, encode_picture};
///
/// let sun = RgbaImage::from_fn(200, 200, |x, y| {
///     let is_sun = (x as f32 - 100.0).hypot(y as f32 - 100.0) < 60.0;
///     Rgba(if is_sun { [255, 200, 60, 255] } else { [40, 70, 160, 255] })
/// });
/// let symbol = encode_picture("good morning", &QoolrConfig::new(), &Picture::new(&sun))?;
/// let decoded = decode_image(&symbol.drawing().to_image()?.into())?;
/// assert_eq!(decoded.message_text(), Some("good morning"));
/// # Ok::<(), qoolr::QoolrError>(())
/// ```
#[derive(Clone, Copy)]
#[must_use]
pub struct Picture<'a> {
    image: &'a RgbaImage,
    strength: f32,
}

impl fmt::Debug for Picture<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Picture")
            .field("size", &self.image.dimensions())
            .field("strength", &self.strength)
            .finish()
    }
}

impl<'a> Picture<'a> {
    /// Uses `image` at a strength that suits ordinary photos.
    pub fn new(image: &'a RgbaImage) -> Self {
        Self {
            image,
            strength: DEFAULT_STRENGTH,
        }
    }

    /// Sets how far the colors of the modules may move toward the picture, from 0 (not at
    /// all) to 1. The default is 0.5. More makes the picture smoother and the symbol harder
    /// to read from afar.
    pub fn with_strength(mut self, strength: f32) -> Self {
        self.strength = if strength.is_nan() {
            0.0
        } else {
            strength.clamp(0.0, 1.0)
        };
        self
    }

    /// Color of every module of a symbol with `side` modules per side, on the scale of the
    /// palette's `mixer`.
    fn colors(&self, mixer: &Mixer, side: usize, shown: &[bool]) -> Vec<Color> {
        let (width, height) = self.image.dimensions();
        let size = width.min(height);
        let (left, top) = ((width - size) / 2, (height - size) / 2);
        let part = imageops::crop_imm(self.image, left, top, size, size);
        let modules = side as u32;
        let small = imageops::resize(&*part, modules, modules, FilterType::Triangle);
        let mut colors = small
            .pixels()
            .map(|&pixel| {
                let mut color = mixer.light();
                color.blend(&pixel);
                let [r, g, b, _] = color.0;
                to_mixture([r, g, b])
            })
            .collect::<Vec<_>>();
        colors.resize(side * side, to_mixture([u8::MAX; 3]));
        let mut lumas = colors
            .iter()
            .zip(shown)
            .filter(|(_, shown)| **shown)
            .map(|(color, _)| dot(&LUMA, color))
            .collect::<Vec<_>>();
        lumas.sort_unstable_by(f32::total_cmp);
        let clipped = (CLIPPED * lumas.len() as f32) as usize;
        let ends = lumas.get(clipped).zip(lumas.iter().nth_back(clipped));
        let (low, high) = ends.map_or((0.0, 1.0), |(&low, &high)| (low, high));
        let contrast = 1.0 / (high - low).max(MIN_RANGE);
        for color in &mut colors {
            let luma = dot(&LUMA, color);
            let level = ((luma - low) * contrast).clamp(0.0, 1.0);
            let vivid = combine(
                [luma; 3],
                contrast.min(MAX_VIVIDNESS),
                combine(*color, -1.0, [luma; 3]),
            );
            *color = mixer.adapt(vivid, level);
        }
        colors
    }
}

/// Encodes `payload` into a symbol whose modules form a picture.
///
/// Room that the message leaves shows the picture instead of becoming extra error
/// correction, so little more than the redundancy in `config` remains. Less redundancy gives
/// a finer picture. Sizes that are chosen automatically have at least 130 modules per side and
/// hold about twice the message.
///
/// Drawings of the symbol are checked for readability and refused with
/// [`QoolrError::UnreadableDrawing`](crate::QoolrError::UnreadableDrawing) if too little error
/// correction remains. This is likely with [`Redundancy::Low`](crate::Redundancy::Low).
///
/// # Arguments
///
/// * `payload` - Any bytes or text. The shorter it is, the clearer the picture.
/// * `config` - Size, colors, redundancy and shape.
/// * `picture` - What the symbol shows.
///
/// # Returns
///
/// A symbol that is read like any other.
///
/// # Errors
///
/// Fails under the same conditions as [`encode_bytes`](crate::encode_bytes).
pub fn encode_picture<'a>(
    payload: impl Into<Payload<'a>>,
    config: &QoolrConfig,
    picture: &Picture,
) -> QoolrResult<Symbol> {
    let package = pack(payload, config.compression);
    let stored_bytes = package.stream.len();
    let mut format = roomy_format(stored_bytes + FILLED_EXTRA_BYTES, config)?;
    // Modules that the mask cuts off use up parity. A picture leaves too little of it if it
    // takes all visible bits that a message may take.
    let share = config.mask.as_ref();
    let share = share.and_then(|mask| mask.visible_share(format.size));
    let columns = config.redundancy.max_info_columns() as f32 * share.unwrap_or(1.0).powi(2);
    let columns = MIN_PLAIN_COLUMNS.max(columns as usize);
    format.info_columns = format.info_columns.max(columns);

    let tables = FormatTables::shared(format);
    let scene = Scene::new(picture, config, &tables);
    let code = tables.code(format);
    let known = filled_bits(package, code.info_bits());
    let free = known.iter().filter(|bit| bit.is_none()).count();
    let counts = scene.distribute(free);
    let wishes = wishes(&tables, &scene.choose(&counts));
    let info = steer(code, &known, &wishes);
    let symbol = encode_info(&pack_bits(&info), stored_bytes, format, &tables, config);
    let tints = scene.tint(symbol.labels(), &counts, picture.strength);
    Ok(symbol.with_tints(tints))
}

/// Format for `length` bytes that leaves about as much room for a picture unless `config`
/// sets the size.
fn roomy_format(length: usize, config: &QoolrConfig) -> QoolrResult<Format> {
    if config.side_modules.is_some() {
        return config.plan(length);
    }
    let roomy = config.plan(2 * length);
    let side = roomy.or_else(|_| config.plan(length))?.size.side();
    let config = config.clone().with_side_modules(side.max(MIN_SIDE));
    config.plan(length)
}

/// Values that code bits must have so that the modules get their `choices`.
fn wishes(tables: &FormatTables, choices: &[Option<Mixture>]) -> Vec<Wish> {
    let last = tables.bits() - 1;
    let slots = tables.slots().iter().enumerate();
    slots
        .filter_map(|(bit, slot)| {
            let choice = choices[slot.module()]?;
            let mask = 1 << (last - slot.plane());
            let value = (choice.value & mask != 0) ^ slot.is_flipped();
            (choice.fixed & mask != 0).then_some(Wish {
                bit,
                value: value.into(),
            })
        })
        .collect()
}

/// Everything known about a symbol before its filler is chosen.
struct Scene {
    mixer: Mixer,
    side: usize,
    /// Row-major colors that the modules should have.
    colors: Vec<Color>,
    /// Labels fixed by the format.
    reference: Vec<Option<u8>>,
    /// Modules that the mask does not cut off.
    shown: Vec<bool>,
}

impl Scene {
    fn new(picture: &Picture, config: &QoolrConfig, tables: &FormatTables) -> Self {
        let side = tables.side();
        let mixer = Mixer::new(config.palette);
        let shown = config.mask.as_ref().map_or_else(
            || vec![true; side * side],
            |mask| {
                let coverage = mask.coverage(side);
                coverage.iter().map(|&share| share > 0.5).collect()
            },
        );
        Self {
            colors: picture.colors(&mixer, side, &shown),
            reference: tables.known().to_vec(),
            side,
            shown,
            mixer,
        }
    }

    /// Distributes `free` bits over the data modules. Returns how many each module gets.
    fn distribute(&self, free: usize) -> Vec<usize> {
        let bits = self.mixer.palette.bits();
        let modules = (0..self.colors.len())
            .filter(|&module| self.shown[module] && self.reference[module].is_none())
            .collect::<Vec<_>>();
        let least = (free / modules.len().max(1)).min(bits);
        let mut counts = vec![least; self.colors.len()];
        if least == bits {
            return counts;
        }
        let extra = free - least * modules.len();
        // One more goes to those that gain most from it. Chance softens the borders.
        let merit = |&module: &usize| {
            let [before, after] =
                [least, least + 1].map(|count| self.mixer.nearest(count, self.colors[module]).1);
            let chance = (mix(&[0x90, module as u64]) >> 32) as f32 / u32::MAX as f32;
            (before - after) * (1.0 + MAX_CHANCE * chance)
        };
        let mut merits = modules
            .iter()
            .map(|module| (merit(module), module))
            .collect::<Vec<_>>();
        merits.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
        for &(_, &module) in &merits[..extra] {
            counts[module] += 1;
        }
        counts
    }

    /// Colors as close to the wanted ones as modules can mix that have some of their bits
    /// fixed, given by `counts`, and may move by the share `pull`.
    fn targets(&self, counts: &[usize], pull: f32) -> Vec<Color> {
        let hulls = (0..=self.mixer.palette.bits())
            .map(|count| self.mixer.hull(count, pull))
            .collect::<Vec<_>>();
        let colors = self.colors.iter().zip(counts);
        colors
            .map(|(&color, &count)| hulls[count].fit(color))
            .collect()
    }

    /// Decides which bits of the data modules to fix, given their `counts`.
    fn choose(&self, counts: &[usize]) -> Vec<Option<Mixture>> {
        let mut choices = vec![None; self.colors.len()];
        self.diffuse(&self.targets(counts, 0.0), |module, wanted| {
            if let Some(label) = self.reference[module] {
                return self.mixer.color(label);
            }
            let (mixture, _) = self.mixer.nearest(counts[module], wanted);
            choices[module] = Some(mixture);
            mixture.mean
        });
        choices
    }

    /// Color to draw each module in, a mix of that of its label and the picture.
    fn tint(&self, labels: &[u8], counts: &[usize], strength: f32) -> Vec<Srgb> {
        let pull = strength * MAX_PULL * self.mixer.spacing().min(1.0).sqrt();
        let mut tints = labels
            .iter()
            .map(|&label| self.mixer.palette.color(label))
            .collect::<Vec<_>>();
        let targets = self.targets(counts, pull).into_iter();
        let targets = targets
            .map(|color| self.mixer.drawn(color))
            .collect::<Vec<_>>();
        self.diffuse(&targets, |module, wanted| {
            let own = tints[module];
            let wanted = from_mixture(wanted);
            tints[module] = std::array::from_fn(|channel| {
                let low = (1.0 - pull) * f32::from(own[channel]);
                wanted[channel].clamp(low, low + pull * 255.0).round() as u8
            });
            to_mixture(tints[module])
        });
        tints
    }

    /// Visits all shown modules, row by row in alternating direction. `paint` gets the color
    /// that would make up for the errors before and returns the one that it achieves.
    fn diffuse(&self, targets: &[Color], mut paint: impl FnMut(usize, Color) -> Color) {
        let side = self.side;
        let mut errors = vec![Color::default(); side * side];
        for row in 0..side {
            for step in 0..side {
                let is_reversed = row % 2 == 1;
                let column = if is_reversed { side - 1 - step } else { step };
                let module = row * side + column;
                if !self.shown[module] {
                    continue;
                }
                let wanted = combine(targets[module], 1.0, errors[module]);
                let error = combine(wanted, -1.0, paint(module, wanted))
                    .map(|error| (DIFFUSED * error).clamp(-MAX_ERROR, MAX_ERROR));
                let neighbors = [(0, 1, 7.0), (1, -1, 3.0), (1, 0, 5.0), (1, 1, 1.0)];
                for (down, ahead, share) in neighbors {
                    let across = if is_reversed { -ahead } else { ahead };
                    let column = column.checked_add_signed(across);
                    if let Some(column) = column.filter(|&column| column < side)
                        && let Some(sum) = errors.get_mut((row + down) * side + column)
                    {
                        *sum = combine(*sum, share / 16.0, error);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    /// Left half dark, right half light.
    fn halves() -> RgbaImage {
        RgbaImage::from_fn(300, 200, |x, _| {
            Rgba(if x < 150 {
                [20, 30, 90, 255]
            } else {
                [240, 220, 180, 255]
            })
        })
    }

    /// Mean brightness from 0 to 255 of the left and the right half.
    fn brightness(symbol: &Symbol) -> [f32; 2] {
        let side = symbol.side_modules();
        [0..side / 2, side / 2..side].map(|columns| {
            let count = (side * columns.len()) as f32;
            let modules =
                (0..side).flat_map(|row| columns.clone().map(move |column| (row, column)));
            let lumas = modules.filter_map(|(row, column)| symbol.module_color(row, column));
            lumas
                .map(|color| dot(&LUMA, &color.map(f32::from)))
                .sum::<f32>()
                / count
        })
    }

    #[test]
    fn modules_follow_the_picture() {
        let halves = halves();
        for palette in ["rgb8", "magma8", "viridis4", "rgb16"] {
            let config = QoolrConfig::new().with_palette(palette.parse().expect("a known name"));
            let mut contrast = 0.0;
            for strength in [0.0, 0.5, 1.0] {
                let picture = Picture::new(&halves).with_strength(strength);
                let symbol = encode_picture("hello", &config, &picture).expect("it fits");
                assert_eq!(symbol.side_modules(), MIN_SIDE);
                let [dark, light] = brightness(&symbol);
                assert!(light - dark > contrast + 1.0, "{palette} {strength}");
                contrast = light - dark;
            }
            assert!(contrast > 80.0, "{palette}: {contrast}");
        }
    }

    #[test]
    fn without_strength_only_palette_colors_are_used() {
        let config = QoolrConfig::new();
        let halves = halves();
        let picture = Picture::new(&halves).with_strength(f32::NAN);
        let symbol = encode_picture("hello", &config, &picture).expect("it fits");
        let side = symbol.side_modules();
        let palette = config.palette.colors();
        for module in 0..side * side {
            let color = symbol.module_color(module / side, module % side);
            assert!(color.is_some_and(|color| palette.contains(&color)));
        }
    }

    #[test]
    fn long_messages_leave_room() {
        let payload = (0..4000).map(|n| mix(&[n]) as u8).collect::<Vec<_>>();
        let halves = halves();
        let symbol = encode_picture(&payload, &QoolrConfig::new(), &Picture::new(&halves));
        let symbol = symbol.expect("it fits");
        assert!(crate::capacity_bytes(symbol.side_modules(), 3, crate::Redundancy::High) >= 8000);
        let [dark, light] = brightness(&symbol);
        assert!(light - dark > 60.0, "{dark} {light}");
        assert!(roomy_format(56_000, &QoolrConfig::new()).is_ok());
    }

    #[test]
    fn full_and_odd_symbols_are_valid() {
        let config = QoolrConfig::new().with_side_modules(76);
        let most = crate::capacity_bytes(76, 3, config.redundancy) - FILLED_EXTRA_BYTES;
        let payload = (0..most as u64)
            .map(|n| mix(&[n]) as u8)
            .collect::<Vec<_>>();
        for picture in [halves(), RgbaImage::new(0, 5), RgbaImage::new(1, 1)] {
            let symbol = encode_picture(&payload, &config, &Picture::new(&picture));
            assert_eq!(symbol.map(|symbol| symbol.side_modules()), Ok(76));
        }
        let more = [&payload[..], &[7]].concat();
        assert!(encode_picture(&more, &config, &Picture::new(&halves())).is_err());
    }
}
