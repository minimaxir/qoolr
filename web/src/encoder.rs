//! Message to a drawn code.

use qoolr::image::{DynamicImage, RgbaImage};
use qoolr::{
    Drawing, Logo, Mask, ModuleShape, Palette, Payload, Picture, QoolrConfig, QoolrError,
    QoolrResult, Redundancy, Symbol, encode_bytes, encode_picture, open_image, parse_color,
};
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen::{Clamped, JsError};

use crate::{explain, hex, picture};

/// Points of a gradient that its colors are compared with to put them in order.
const ORDER_STEPS: usize = 128;
/// Longest side of pictures that are kept, at least that of the largest code in modules.
const PICTURE_PIXELS: u32 = 1200;
const DEFAULT_MODULE_PIXELS: u32 = 32;
/// Longest side of an image. Browsers on phones refuse canvases with more than 4096 by 4096 pixels.
const MAX_IMAGE_PIXELS: usize = 4096;
/// Tiles that the margin adds to a side.
const MARGIN: usize = 2;
/// Text bytes per stored byte that are typical of long texts.
const TYPICAL_RATIO: f32 = 3.0;
/// Stored bytes of typical text that count as much as a text of the same size when the rest of it is
/// predicted, because a few words tell little.
const TYPICAL_BYTES: f32 = 32.0;
/// Pixels per tile from which more of them do not make images easier to read.
const PLENTY_OF_PIXELS: u32 = 4;

/// What decides how large images are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scale {
    /// Pixels per side of a tile, if the image does not get too large.
    Tile(u32),
    /// Most pixels per side of the image.
    Image(usize),
}

const SHAPES: [(&str, ModuleShape); 5] = [
    ("tiles", ModuleShape::Tiles),
    ("square", ModuleShape::Square),
    ("fluid", ModuleShape::Fluid),
    ("dots", ModuleShape::Dots),
    ("diamonds", ModuleShape::Diamonds),
];

const REDUNDANCIES: [(&str, Redundancy); 4] = [
    ("low", Redundancy::Low),
    ("medium", Redundancy::Medium),
    ("high", Redundancy::High),
    ("extreme", Redundancy::Extreme),
];

const ROLES: [(&str, Role); 2] = [("mosaic", Role::Mosaic), ("logo", Role::Logo)];

/// What a picture does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    /// The tiles form it.
    Mosaic,
    /// It covers the middle of the code.
    Logo,
}

/// Where the colors come from.
#[derive(Debug, Clone, PartialEq)]
enum Colors {
    /// A palette and points of its gradient, if it has a name.
    Fixed(Palette, Vec<[u8; 3]>),
    /// The picture, with this number of bits per tile.
    Picture(usize),
}

/// Makes codes from text and files.
///
/// Settings stay until they are changed. [`encode`](Self::encode) puts a message into a code and
/// [`draw`](Self::draw) turns that into an image, so that each of them can be timed.
#[wasm_bindgen]
#[derive(Debug)]
pub struct Encoder {
    /// Text that the colors were parsed from, which takes longer than most encoding.
    palette: String,
    colors: Colors,
    redundancy: Redundancy,
    side: Option<usize>,
    shape: ModuleShape,
    outline: Option<Mask>,
    picture: Option<(RgbaImage, Role)>,
    grout: Option<[u8; 3]>,
    is_transparent: bool,
    scale: Scale,
    file_name: Option<String>,
    media_type: Option<String>,
    symbol: Option<Symbol>,
    /// Settings and size of the latest code, the length of its message and that after compression.
    latest: Option<(QoolrConfig, usize, usize)>,
    image: RgbaImage,
}

impl Default for Encoder {
    fn default() -> Self {
        Self {
            palette: String::new(),
            colors: Colors::Fixed(Palette::default(), Vec::new()),
            redundancy: Redundancy::default(),
            side: None,
            shape: ModuleShape::Tiles,
            outline: None,
            picture: None,
            grout: None,
            is_transparent: false,
            scale: Scale::Tile(DEFAULT_MODULE_PIXELS),
            file_name: None,
            media_type: None,
            symbol: None,
            latest: None,
            image: RgbaImage::default(),
        }
    }
}

#[wasm_bindgen]
impl Encoder {
    /// Starts with eight RGB colors, separate tiles and the smallest size that fits.
    #[wasm_bindgen(constructor)]
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the colors.
    ///
    /// # Arguments
    ///
    /// * `name` - A palette with its number of colors such as `viridis8`, a list such as
    ///   `#14183c,#fff0dc`, or `picture8` for colors of the picture.
    ///
    /// # Errors
    ///
    /// Fails if there is no such palette or its colors are too similar.
    #[wasm_bindgen(js_name = setPalette)]
    pub fn set_palette(&mut self, name: &str) -> Result<(), JsError> {
        if self.palette != name {
            self.colors = parse_colors(name).map_err(explain::thrown(explain::encoding))?;
            self.palette = name.into();
        }
        Ok(())
    }

    /// Sets the share of error correction: `low`, `medium`, `high` or `extreme`.
    ///
    /// # Errors
    ///
    /// Fails for other names.
    #[wasm_bindgen(js_name = setProtection)]
    pub fn set_protection(&mut self, name: &str) -> Result<(), JsError> {
        self.redundancy = choice(&REDUNDANCIES, name)?;
        Ok(())
    }

    /// Sets the number of tiles per side, without margin, or the smallest that fits.
    #[wasm_bindgen(js_name = setSide)]
    pub fn set_side(&mut self, side: Option<usize>) {
        self.side = side;
    }

    /// Sets the shape of the tiles: `tiles`, `square`, `fluid`, `dots` or `diamonds`.
    ///
    /// # Errors
    ///
    /// Fails for other names.
    #[wasm_bindgen(js_name = setShape)]
    pub fn set_shape(&mut self, name: &str) -> Result<(), JsError> {
        self.shape = choice(&SHAPES, name)?;
        Ok(())
    }

    /// Cuts the code into the silhouette in an image file, or makes it square again.
    ///
    /// # Errors
    ///
    /// Fails if the file is no image or shows no silhouette.
    #[wasm_bindgen(js_name = setOutline)]
    pub fn set_outline(&mut self, file: Option<Box<[u8]>>) -> Result<(), JsError> {
        self.outline = match file {
            Some(file) => {
                let silhouette = open_reduced(&file)?;
                let mask = Mask::from_picture(&silhouette);
                Some(mask.map_err(explain::thrown(explain::encoding))?)
            }
            None => None,
        };
        Ok(())
    }

    /// Shows an image file in the code, or removes it.
    ///
    /// # Arguments
    ///
    /// * `file` - PNG, JPEG or WebP.
    /// * `role` - `mosaic` if the tiles form the picture, `logo` if it covers the middle.
    ///
    /// # Errors
    ///
    /// Fails if the file is no image, and for other roles.
    #[wasm_bindgen(js_name = setPicture)]
    pub fn set_picture(&mut self, file: Option<Box<[u8]>>, role: &str) -> Result<(), JsError> {
        self.picture = match file {
            Some(file) => Some((open_reduced(&file)?, choice(&ROLES, role)?)),
            None => None,
        };
        Ok(())
    }

    /// Sets the color between and around the tiles, such as `#fff0dc`. Without one it is the
    /// lightest color of the palette.
    ///
    /// # Errors
    ///
    /// Fails if the color is not written like that.
    #[wasm_bindgen(js_name = setGrout)]
    pub fn set_grout(&mut self, color: Option<String>) -> Result<(), JsError> {
        self.grout = match color {
            Some(color) => Some(parse_color(&color).ok_or_else(|| {
                JsError::new("Colors are written as # and 6 digits, for example #14183c.")
            })?),
            None => None,
        };
        Ok(())
    }

    /// Leaves the surroundings of the code transparent. SVG files keep their background.
    #[wasm_bindgen(js_name = setTransparent)]
    pub fn set_transparent(&mut self, is_transparent: bool) {
        self.is_transparent = is_transparent;
    }

    /// Sets the pixels per tile, at least 1. Images have at most 4096 pixels per side, so large
    /// codes get fewer.
    #[wasm_bindgen(js_name = setTilePixels)]
    pub fn set_tile_pixels(&mut self, pixels: u32) {
        self.scale = Scale::Tile(pixels);
    }

    /// Draws with the most pixels per tile that keep the sides of the image, margin included,
    /// within `pixels`, instead of a fixed number. Tiles always get at least 1, and images have at
    /// most 4096 per side.
    #[wasm_bindgen(js_name = setImagePixels)]
    pub fn set_image_pixels(&mut self, pixels: usize) {
        self.scale = Scale::Image(pixels);
    }

    /// Sets the name that readers save the message under, or none.
    #[wasm_bindgen(js_name = setFileName)]
    pub fn set_file_name(&mut self, name: Option<String>) {
        self.file_name = name;
    }

    /// Sets the kind of the message, such as `application/json`, or none.
    #[wasm_bindgen(js_name = setMediaType)]
    pub fn set_media_type(&mut self, media_type: Option<String>) {
        self.media_type = media_type;
    }

    /// Compresses `message` and puts it into a code.
    ///
    /// # Errors
    ///
    /// Fails if the message does not fit, the settings contradict each other, or the file name or
    /// media type is not valid.
    pub fn encode(&mut self, message: &[u8]) -> Result<(), JsError> {
        self.store(message)
            .map_err(explain::thrown(explain::encoding))
    }

    /// About the most bytes that a text like the latest one may have in a code of the same size, or
    /// in the largest one if it was too long. Compression decides, so this gets better the longer
    /// the text is.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn limit(&self) -> Option<usize> {
        let (config, length, stored) = self.latest.as_ref()?;
        Some(predict_limit(*length, *stored, config.capacity_bytes()))
    }

    /// Draws the latest code.
    ///
    /// # Errors
    ///
    /// Fails if there is none, or if too little of it is left by its outline or picture.
    pub fn draw(&mut self) -> Result<(), JsError> {
        self.image = self.drawn().map_err(|error| self.drawing_error(&error))?;
        Ok(())
    }

    /// Reads the image like a photo and makes sure that it gives `message` back.
    ///
    /// # Errors
    ///
    /// Fails if the image is not valid, and says why.
    pub fn check(&self, message: &[u8]) -> Result<(), JsError> {
        match self.flaw(message) {
            Some(flaw) => Err(JsError::new(&explain::invalid(flaw, &self.remedies()))),
            None => Ok(()),
        }
    }

    /// Width and height of the image in pixels.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn pixels(&self) -> u32 {
        self.image.width()
    }

    /// Tiles per side of the latest code.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn side(&self) -> usize {
        self.symbol.as_ref().map_or(0, Symbol::side_modules)
    }

    /// Pixels per tile of the image.
    #[wasm_bindgen(getter, js_name = tilePixels)]
    #[must_use]
    pub fn tile_pixels(&self) -> u32 {
        let (tile, image) = match self.scale {
            Scale::Tile(pixels) => (pixels, MAX_IMAGE_PIXELS),
            Scale::Image(pixels) => (u32::MAX, pixels.min(MAX_IMAGE_PIXELS)),
        };
        let most = image / (self.side() + MARGIN);
        tile.min(most as u32).max(1)
    }

    /// Share of the latest code that is error correction, from 0 to 1.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn parity(&self) -> f32 {
        self.symbol.as_ref().map_or(0.0, Symbol::parity_share)
    }

    /// Colors of the latest code, in the order of the gradient or from dark to light.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn colors(&self) -> Vec<String> {
        let Some(symbol) = &self.symbol else {
            return Vec::new();
        };
        let mut colors = symbol.palette().colors().to_vec();
        match &self.colors {
            Colors::Fixed(_, line) if !line.is_empty() => {
                colors.sort_by_cached_key(|&color| nearest(line, color));
            }
            Colors::Fixed(..) | Colors::Picture(_) => {
                colors.sort_by_key(|&[red, green, blue]| {
                    2 * u32::from(red) + 5 * u32::from(green) + u32::from(blue)
                });
            }
        }
        colors.into_iter().map(hex).collect()
    }

    /// Red, green, blue and opacity of every pixel, for a canvas.
    #[must_use]
    pub fn rgba(&self) -> Clamped<Vec<u8>> {
        Clamped(self.image.as_raw().clone())
    }

    /// The image as PNG file.
    ///
    /// # Errors
    ///
    /// Fails if nothing was drawn.
    pub fn png(&self) -> Result<Vec<u8>, JsError> {
        let filter = self.shape.png_filter(self.tile_pixels());
        picture::png(&self.image, filter).map_err(explain::thrown(explain::saving))
    }

    /// The latest code as SVG document.
    ///
    /// # Errors
    ///
    /// Fails under the same conditions as [`draw`](Self::draw).
    pub fn svg(&self) -> Result<String, JsError> {
        self.drawing()
            .and_then(|drawing| drawing.to_svg())
            .map_err(|error| self.drawing_error(&error))
    }
}

impl Encoder {
    /// Puts `message` into the latest code and notes how long it is.
    pub(crate) fn store(&mut self, message: &[u8]) -> QoolrResult<()> {
        self.latest = None;
        let config = self.config()?;
        let symbol = self.symbol_for(message, &config);
        let sized = match &symbol {
            Ok(symbol) => Some((
                config.with_side_modules(symbol.side_modules()),
                symbol.stored_bytes(),
            )),
            Err(QoolrError::PayloadTooLarge { length, .. }) => Some((config, *length)),
            Err(_) => None,
        };
        self.latest = sized.map(|(config, stored)| (config, message.len(), stored));
        self.symbol = Some(symbol?);
        Ok(())
    }

    /// The current settings of the code.
    fn config(&self) -> QoolrResult<QoolrConfig> {
        let palette = match (&self.colors, &self.picture) {
            (Colors::Fixed(palette, _), _) => *palette,
            (&Colors::Picture(bits), Some((picture, _))) => Palette::from_picture(picture, bits)?,
            (Colors::Picture(_), None) => {
                return Err(QoolrError::InvalidPalette {
                    reason: "there is no image to take them from",
                });
            }
        };
        let mut config = QoolrConfig::new()
            .with_palette(palette)
            .with_redundancy(self.redundancy);
        if let Some(side) = self.side {
            config = config.with_side_modules(side);
        }
        if let Some(outline) = &self.outline {
            config = config.with_mask(outline.clone());
        }
        Ok(config)
    }

    /// Encodes `message` with `config`, its description and the current picture.
    fn symbol_for(&self, message: &[u8], config: &QoolrConfig) -> QoolrResult<Symbol> {
        let mut payload = Payload::from(message);
        if let Some(name) = &self.file_name {
            payload = payload.with_file_name(name)?;
        }
        if let Some(media_type) = &self.media_type {
            payload = payload.with_media_type(media_type)?;
        }
        let mosaic = match &self.picture {
            Some((picture, Role::Mosaic)) => Some(Picture::new(picture)),
            Some((_, Role::Logo)) | None => None,
        };
        match &mosaic {
            Some(picture) => encode_picture(payload, config, picture),
            None => encode_bytes(payload, config),
        }
    }

    /// The latest code with the current looks.
    fn drawing(&self) -> QoolrResult<Drawing<'_>> {
        let symbol = self.symbol.as_ref().ok_or(QoolrError::NotFound)?;
        let mut drawing = symbol
            .drawing()
            .with_shape(self.shape)
            .with_module_pixels(self.tile_pixels());
        if let Some(grout) = self.grout {
            drawing = drawing.with_margin_color(grout);
        }
        if let Some((picture, Role::Logo)) = &self.picture {
            drawing = drawing.with_logo(Logo::new(picture));
        }
        Ok(drawing)
    }

    pub(crate) fn drawn(&self) -> QoolrResult<RgbaImage> {
        let drawing = self.drawing()?;
        if self.is_transparent {
            return drawing.to_transparent_image();
        }
        Ok(DynamicImage::from(drawing.to_image()?).into_rgba8())
    }
}

impl Encoder {
    /// What is wrong with the image if `message` cannot be read from it.
    pub(crate) fn flaw(&self, message: &[u8]) -> Option<&'static str> {
        // Images with an outline were read while they were drawn.
        if self.outline.is_some() {
            return None;
        }
        let image = self.image.clone().into();
        match self.drawing().and_then(|drawing| drawing.read_back(&image)) {
            Ok(read) if read == message => None,
            Ok(_) => Some("reading it back gives something else"),
            Err(QoolrError::NotFound) => Some("no code can be found in it"),
            Err(_) => Some("too many of its tiles cannot be told apart"),
        }
    }

    fn drawing_error(&self, error: &QoolrError) -> JsError {
        let message = match (error, &self.picture) {
            (QoolrError::UnreadableDrawing, picture) => {
                let flaw = match picture {
                    Some((_, Role::Mosaic)) => "the picture leaves too little damage protection",
                    Some((_, Role::Logo)) => "the logo hides too many tiles",
                    None => "the outline cuts off too many tiles",
                };
                explain::invalid(flaw, &self.remedies())
            }
            (error, _) => explain::encoding(error),
        };
        JsError::new(&message)
    }

    /// Changes to the current settings that make the image easier to read.
    pub(crate) fn remedies(&self) -> Vec<&'static str> {
        let is_mosaic = matches!(self.picture, Some((_, Role::Mosaic)));
        [
            (
                self.tile_pixels() < PLENTY_OF_PIXELS,
                match self.scale {
                    Scale::Tile(_) => "more pixels per tile",
                    Scale::Image(_) => "a larger image size",
                },
            ),
            (
                self.redundancy != Redundancy::Extreme,
                "stronger damage protection",
            ),
            (self.outline.is_some(), "a wider outline"),
            // Mosaics fill all the room that a larger code adds.
            (self.outline.is_some() && !is_mosaic, "a larger code size"),
            (
                self.shape != ModuleShape::Square && !is_mosaic,
                "square tiles",
            ),
            (self.picture.is_some(), "no picture"),
            (self.grout.is_some(), "another grout color"),
        ]
        .into_iter()
        .filter_map(|(is_useful, remedy)| is_useful.then_some(remedy))
        .collect()
    }
}

/// Finds the setting that is called `name`.
fn choice<T: Copy>(options: &[(&str, T)], name: &str) -> Result<T, JsError> {
    options
        .iter()
        .find(|(known, _)| *known == name)
        .map(|&(_, option)| option)
        .ok_or_else(|| JsError::new(&format!("There is no setting named {name}.")))
}

fn parse_colors(name: &str) -> QoolrResult<Colors> {
    if let Some(count) = name.strip_prefix("picture") {
        return match count.parse::<usize>() {
            Ok(count @ (2 | 4 | 8 | 16)) => Ok(Colors::Picture(count.ilog2() as usize)),
            _ => Err(QoolrError::InvalidPalette {
                reason: "their number must be 2, 4, 8 or 16",
            }),
        };
    }
    let base = name.trim_end_matches(|letter: char| letter.is_ascii_digit());
    let line = Palette::samples(base, ORDER_STEPS).unwrap_or_default();
    Ok(Colors::Fixed(name.parse()?, line))
}

/// Longest text in bytes that fits if it goes on like one of `length` bytes.
///
/// # Arguments
///
/// * `length` - Bytes of the text.
/// * `stored` - Bytes that it takes after compression.
/// * `capacity` - Bytes that fit after compression.
///
/// # Returns
///
/// At least `length` if the text fits, and less than that if it does not.
pub(crate) fn predict_limit(length: usize, stored: usize, capacity: usize) -> usize {
    let [text, stored_text, room] = [length, stored, capacity].map(|bytes| bytes as f32);
    if stored > capacity {
        return (text * room / stored_text) as usize;
    }
    let ratio = (text + TYPICAL_RATIO * TYPICAL_BYTES) / (stored_text + TYPICAL_BYTES);
    length + ((capacity - stored) as f32 * ratio) as usize
}

/// Position of the point of `line` that is most similar to `color`.
fn nearest(line: &[[u8; 3]], color: [u8; 3]) -> Option<usize> {
    let distance = |point: &[u8; 3]| {
        let differences = point
            .iter()
            .zip(color)
            .map(|(a, b)| i32::from(*a) - i32::from(b));
        differences.map(|value| value * value).sum::<i32>()
    };
    (0..line.len()).min_by_key(|&index| distance(&line[index]))
}

/// Opens a picture and reduces it, because every change of the text reads all of it.
fn open_reduced(file: &[u8]) -> Result<RgbaImage, JsError> {
    let picture = open_image(file).map_err(explain::thrown(explain::picture))?;
    let is_large = picture.width().max(picture.height()) > PICTURE_PIXELS;
    Ok(if is_large {
        picture
            .thumbnail(PICTURE_PIXELS, PICTURE_PIXELS)
            .into_rgba8()
    } else {
        picture.into_rgba8()
    })
}
