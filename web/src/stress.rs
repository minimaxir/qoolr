//! Shows whether a code survives bad conditions, by taking simulated photos of it.

use qoolr::image::{
    DynamicImage, ImageResult, Rgb, Rgb32FImage, RgbImage,
    imageops::{self, FilterType},
};
use qoolr::{Corners, DecodedSymbol, open_image};
use wasm_bindgen::JsError;
use wasm_bindgen::prelude::wasm_bindgen;

use crate::decoder::{find, flat};
use crate::scene::{self, Point, Shot, Surface, View};
use crate::{camera, explain};

/// Share of the width of a photo that the code takes.
const SHARE: f32 = 0.7;
/// Photo pixels per tile, if [`PHOTO_SIDES`] allows it.
const TILE_PIXELS: f32 = 10.0;
/// Smallest and largest side of a photo in pixels.
const PHOTO_SIDES: (f32, f32) = (900.0, 2000.0);

/// Something that happens to codes in daily life.
#[wasm_bindgen]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Condition {
    /// Little and warm light, which makes the photo grainy.
    DimRoom,
    /// Sunlight, with the shadow of a hand and phone on the code.
    HardShadow,

    /// A photo from the side.
    SteepAngle,
    /// A photo from too far away.
    FarAway,
    /// A code on a wall across the room.
    VeryFarAway,
    /// A camera that focused on something else.
    OutOfFocus,
    /// A hand that moved during the photo.
    ShakyHand,
    /// Paper that was crumpled and flattened again.
    Crumpled,
    /// A label around a bottle.
    Bottle,
    /// Coffee on the print.
    Coffee,
    /// A missing corner.
    Torn,
    /// Ink bleached by the sun.
    Faded,
    /// Scribbles with a marker.
    Marker,
    /// A photo of a screen, with its pixels and reflections.
    Screen,
    /// A small and strongly compressed copy, forwarded by a chat app.
    ChatApp,
}

/// How bad a [`Condition`] is.
#[wasm_bindgen]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// Happens every day.
    Everyday,
    /// Happens now and then.
    Rough,
    /// Hardly happens.
    Extreme,
}

impl Severity {
    /// The value for this severity, of three from mild to extreme.
    fn pick<T: Copy>(self, values: [T; 3]) -> T {
        values[self as usize]
    }
}

/// The codes of an image, ready to be photographed again.
#[wasm_bindgen]
#[derive(Debug, Clone)]
pub struct StressTest {
    /// The whole image, on white where it is transparent.
    image: RgbImage,
    /// The part with the codes, in linear light.
    codes: Rgb32FImage,
    /// Top left of that part in the image.
    start: [u32; 2],
    symbols: Vec<DecodedSymbol>,
    /// Side of a photo in pixels.
    side: usize,
}

/// One simulated photo, and what was read in it.
#[wasm_bindgen]
#[derive(Debug, Clone, PartialEq)]
pub struct Trial {
    photo: Vec<u8>,
    corners: Vec<f32>,
    missed: Vec<usize>,
    problem: Option<String>,
}

#[wasm_bindgen]
impl Trial {
    /// The photo as JPEG file, exactly as it was read.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn photo(&self) -> Vec<u8> {
        self.photo.clone()
    }

    /// Where all codes of the image are in the photo: four pairs of x and y for each.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn corners(&self) -> Vec<f32> {
        self.corners.clone()
    }

    /// Codes that were not read, as ascending positions among all codes of the image.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn missed(&self) -> Vec<usize> {
        self.missed.clone()
    }

    /// Why codes were missed, if any were.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn problem(&self) -> Option<String> {
        self.problem.clone()
    }
}

#[wasm_bindgen]
impl StressTest {
    /// Finds the codes to test.
    ///
    /// # Arguments
    ///
    /// * `file` - PNG, JPEG or WebP with at least one code that can be read.
    ///
    /// # Errors
    ///
    /// Fails if the file is no image or no code can be read in it.
    #[wasm_bindgen(constructor)]
    pub fn new(file: &[u8]) -> Result<Self, JsError> {
        let image = open_image(file).map_err(explain::thrown(explain::picture))?;
        Self::of(&image).ok_or_else(|| JsError::new(explain::NOTHING_TO_TEST))
    }

    /// Takes a photo under `condition` and reads it. The same input gives the same photo.
    ///
    /// # Errors
    ///
    /// Fails if the photo cannot be saved.
    pub fn run(&self, condition: Condition, severity: Severity) -> Result<Trial, JsError> {
        self.trial(condition, severity)
            .map_err(explain::thrown(explain::picture))
    }
}

impl StressTest {
    /// Cuts the codes out of `image`, with some of what is around them.
    pub(crate) fn of(image: &DynamicImage) -> Option<Self> {
        let symbols = find(image).into_symbols();
        let tile = symbols.iter().map(tile_side).reduce(f32::min)?;
        let corners = symbols.iter().flat_map(DecodedSymbol::corners);
        let bounds = corners.fold([f32::MAX, f32::MAX, 0.0, 0.0], |bounds, (x, y)| {
            let [left, top, right, bottom] = bounds;
            [left.min(x), top.min(y), right.max(x), bottom.max(y)]
        });
        let margin = 2.0 * tile;
        let start = [bounds[0], bounds[1]].map(|edge| (edge - margin).max(0.0) as u32);
        let size = [bounds[2] - start[0] as f32, bounds[3] - start[1] as f32]
            .map(|length| (length + margin).ceil() as u32);

        let image = on_white(image);
        let codes = imageops::crop_imm(&image, start[0], start[1], size[0], size[1]);
        let codes = scene::linear(&codes.to_image());
        let tiles = codes.width().max(codes.height()) as f32 / tile;
        let side = (tiles * TILE_PIXELS / SHARE).clamp(PHOTO_SIDES.0, PHOTO_SIDES.1);
        Some(Self {
            image,
            codes,
            start,
            symbols,
            side: (side as usize).next_multiple_of(16),
        })
    }

    pub(crate) fn trial(&self, condition: Condition, severity: Severity) -> ImageResult<Trial> {
        let (photo, places) = match condition {
            Condition::ChatApp => {
                let (file, scale) = forwarded(&self.image, severity)?;
                (file, self.places(|(x, y)| (x * scale[0], y * scale[1])))
            }
            _ => {
                // From afar, the code gets only a few of all the pixels that a phone has.
                let side = if condition == Condition::VeryFarAway {
                    PHOTO_SIDES.1 as usize
                } else {
                    self.side
                };
                let shot = shot(condition, severity);
                let view = View::new(&self.codes, side, &shot);
                let (width, height) = self.codes.dimensions();
                let longest = width.max(height) as f32;
                let middle = side as f32 / 2.0;
                let places = self.places(|(x, y)| {
                    let across = 2.0 * (x - self.start[0] as f32) - width as f32;
                    let down = 2.0 * (y - self.start[1] as f32) - height as f32;
                    let (right, low) = view.project((across / longest, down / longest));
                    (middle + right, middle + low)
                });
                (camera::jpeg(&view.photograph(side), 85), places)
            }
        };
        let reading = find(&open_image(&photo)?);
        // Codes can hold the same message, so the closest one of those is taken.
        let mut missed: Vec<usize> = (0..self.symbols.len()).collect();
        for symbol in reading.symbols() {
            let distance = |index: usize| {
                let ([(x, y), ..], [(other_x, other_y), ..]) = (symbol.corners(), places[index]);
                (x - other_x).hypot(y - other_y)
            };
            let closest = (0..missed.len())
                .filter(|&at| self.symbols[missed[at]].message() == symbol.message())
                .min_by(|&a, &b| distance(missed[a]).total_cmp(&distance(missed[b])));
            if let Some(at) = closest {
                missed.remove(at);
            }
        }
        let problem = (!missed.is_empty()).then(|| {
            let is_found = !reading.symbols().is_empty() || !reading.unreadable().is_empty();
            let problem = if is_found {
                explain::TOO_DAMAGED
            } else {
                explain::NOT_FOUND
            };
            problem.into()
        });
        Ok(Trial {
            photo,
            corners: places.into_iter().flat_map(flat).collect(),
            missed,
            problem,
        })
    }

    /// Corners of all codes in a photo, in which `project` finds a pixel of the image.
    fn places(&self, project: impl Fn(Point) -> Point) -> Vec<Corners> {
        let corners = self.symbols.iter().map(DecodedSymbol::corners);
        corners.map(|corners| corners.map(&project)).collect()
    }
}

/// Pixels per tile along the first side of `symbol`.
fn tile_side(symbol: &DecodedSymbol) -> f32 {
    let [(x, y), (other_x, other_y), ..] = symbol.corners();
    (x - other_x).hypot(y - other_y) / symbol.side_modules() as f32
}

fn on_white(image: &DynamicImage) -> RgbImage {
    if !image.color().has_alpha() {
        return image.to_rgb8();
    }
    let pixels = image.to_rgba8();
    RgbImage::from_fn(pixels.width(), pixels.height(), |x, y| {
        let [color @ .., alpha] = pixels.get_pixel(x, y).0;
        let alpha = u16::from(alpha);
        Rgb(color.map(|value| ((u16::from(value) * alpha + 255 * (255 - alpha)) / 255) as u8))
    })
}

/// What a chat app leaves of `image` after a few people passed it on, and how much smaller each side
/// is.
fn forwarded(image: &RgbImage, severity: Severity) -> ImageResult<(Vec<u8>, [f32; 2])> {
    let (longest, quality, times) = severity.pick([(1080, 70, 1), (480, 45, 2), (240, 30, 3)]);
    let scale = (longest as f32 / image.width().max(image.height()) as f32).min(1.0);
    let mut copy = image.clone();
    let mut file = Vec::new();
    for time in 0..times {
        // Every app has its own idea of the best size.
        let scale = scale * 0.93_f32.powi(time);
        let [width, height] =
            [image.width(), image.height()].map(|length| ((length as f32 * scale) as u32).max(1));
        file = camera::jpeg(
            &imageops::resize(&copy, width, height, FilterType::Triangle),
            quality,
        );
        copy = open_image(&file)?.into_rgb8();
    }
    let scale = [
        copy.width() as f32 / image.width() as f32,
        copy.height() as f32 / image.height() as f32,
    ];
    Ok((file, scale))
}

/// The photo that shows `condition`. Nobody holds a camera perfectly straight, so all of them are
/// a little turned and tilted.
fn shot(condition: Condition, severity: Severity) -> Shot {
    let ordinary = Shot {
        share: SHARE,
        seed: condition as u32,
        turn: 7.0 - 3.0 * (condition as u32 % 5) as f32,
        ..Shot::default()
    };
    match condition {
        Condition::DimRoom => Shot {
            light: severity.pick([[1.0, 0.8, 0.55], [1.0, 0.68, 0.36], [1.0, 0.58, 0.22]]),
            photons: severity.pick([250.0, 60.0, 14.0]),
            shake: severity.pick([0.002, 0.004, 0.007]),
            falloff: 3.0,
            ..ordinary
        },
        Condition::HardShadow => Shot {
            shadow: severity.pick([0.6, 0.8, 0.93]),
            ..ordinary
        },

        Condition::SteepAngle => Shot {
            share: 0.62,
            tilt: severity.pick([40.0, 55.0, 68.0]),
            ..ordinary
        },
        Condition::FarAway => Shot {
            share: severity.pick([0.35, 0.22, 0.13]),
            ..ordinary
        },
        Condition::VeryFarAway => Shot {
            surface: Surface::Wall,
            share: severity.pick([0.1, 0.06, 0.04]),
            turn: 2.0,
            tilt: 5.0,
            // The lamp is far away as well.
            falloff: 0.01,
            photons: 700.0,
            ..ordinary
        },
        Condition::OutOfFocus => Shot {
            defocus: severity.pick([0.004, 0.009, 0.018]),
            ..ordinary
        },
        Condition::ShakyHand => Shot {
            shake: severity.pick([0.01, 0.02, 0.035]),
            ..ordinary
        },
        Condition::Crumpled => Shot {
            creases: severity.pick([0.6, 1.1, 1.8]),
            ..ordinary
        },
        Condition::Bottle => Shot {
            surface: Surface::Bottle {
                wrap: severity.pick([90.0, 120.0, 150.0]),
            },
            ..ordinary
        },
        Condition::Coffee => Shot {
            coffee: severity.pick([0.45, 0.8, 1.2]),
            ..ordinary
        },
        Condition::Torn => Shot {
            torn: severity.pick([0.3, 0.6, 0.95]),
            ..ordinary
        },
        Condition::Faded => Shot {
            fading: severity.pick([0.45, 0.7, 0.88]),
            ..ordinary
        },
        Condition::Marker => Shot {
            strokes: severity.pick([1, 2, 4]),
            ..ordinary
        },
        // No camera is involved.
        Condition::ChatApp => ordinary,
        Condition::Screen => Shot {
            surface: Surface::Screen {
                contrast: severity.pick([0.3, 0.55, 0.85]),
            },
            glare: severity.pick([0.0, 0.12, 0.25]),
            ..ordinary
        },
    }
}
