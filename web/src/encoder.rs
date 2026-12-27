//! Message to a drawn code.

use qoolr::image::{DynamicImage, RgbaImage};
use qoolr::{
    Code, Drawing, ErrorCorrection, Logo, Message, Palette, Picture, QoolrConfig, QoolrError,
    QoolrResult, SIDES, Shape, SquareStyle, encode_bytes, encode_picture, open_image, parse_color,
};
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen::{Clamped, JsError};

use crate::{explain, hex, picture};

/// Points of a gradient that its colors are compared with to put them in order.
pub(crate) const ORDER_STEPS: usize = 128;
/// Colors of the largest palettes.
const MOST_COLORS: usize = 16;
/// Longest side of pictures that are kept, at least that of the largest code in squares.
const PICTURE_PIXELS: u32 = 1200;
const DEFAULT_SQUARE_PIXELS: u32 = 32;
/// Longest side of an image. Browsers on phones refuse canvases with more than 4096 by 4096 pixels.
const MAX_IMAGE_PIXELS: usize = 4096;
/// Squares that the margin adds to a side.
const MARGIN: usize = 2;
/// Text bytes per stored byte that are typical of long texts.
const TYPICAL_RATIO: f32 = 3.0;
/// Stored bytes of typical text that count as much as a text of the same size when the rest of it
/// is predicted, because a few words tell little.
const TYPICAL_BYTES: f32 = 32.0;
/// Pixels per square from which more of them do not make images easier to read.
const PLENTY_OF_PIXELS: u32 = 4;

/// What decides how large images are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scale {
    /// Pixels per side of a square, if the image does not get too large.
    Square(u32),
    /// Most pixels per side of the image.
    Image(usize),
}

const SQUARE_STYLES: [(&str, SquareStyle); 5] = [
    ("solid", SquareStyle::Solid),
    ("fluid", SquareStyle::Fluid),
    ("dots", SquareStyle::Dots),
    ("rounded", SquareStyle::Rounded),
    ("diamonds", SquareStyle::Diamonds),
];

const ERROR_CORRECTIONS: [(&str, ErrorCorrection); 4] = [
    ("low", ErrorCorrection::Low),
    ("medium", ErrorCorrection::Medium),
    ("high", ErrorCorrection::High),
    ("extreme", ErrorCorrection::Extreme),
];

/// Where the colors come from.
#[derive(Debug, Clone, PartialEq)]
enum Colors {
    /// A palette and points of its gradient, if it has a name.
    Fixed(Palette, Vec<[u8; 3]>),
    /// The picture, with this number of bits per square.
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
    error_correction: ErrorCorrection,
    side: Option<usize>,
    square_style: SquareStyle,
    shape: Option<Shape>,
    /// Color and width in squares of the line around the shape, if they were set.
    outline_color: Option<[u8; 3]>,
    outline_width: Option<f32>,
    /// What the squares form.
    picture: Option<RgbaImage>,
    /// What covers the middle.
    logo: Option<RgbaImage>,
    background: Option<[u8; 3]>,
    is_transparent: bool,
    scale: Scale,
    file_name: Option<String>,
    media_type: Option<String>,
    code: Option<Code>,
    /// Settings and size of the latest code, the length of its message and that after compression.
    latest: Option<(QoolrConfig, usize, usize)>,
    image: RgbaImage,
}

impl Default for Encoder {
    fn default() -> Self {
        Self {
            palette: String::new(),
            colors: Colors::Fixed(Palette::default(), Vec::new()),
            error_correction: ErrorCorrection::default(),
            side: None,
            square_style: SquareStyle::Rounded,
            shape: None,
            outline_color: None,
            outline_width: None,
            picture: None,
            logo: None,
            background: None,
            is_transparent: false,
            scale: Scale::Square(DEFAULT_SQUARE_PIXELS),
            file_name: None,
            media_type: None,
            code: None,
            latest: None,
            image: RgbaImage::default(),
        }
    }
}

#[wasm_bindgen]
impl Encoder {
    /// Starts with eight RGB colors, rounded squares and the smallest size that fits.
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

    /// Sets the minimum share of error correction: `low`, `medium`, `high` or `extreme`.
    ///
    /// # Errors
    ///
    /// Fails for other names.
    #[wasm_bindgen(js_name = setErrorCorrection)]
    pub fn set_error_correction(&mut self, name: &str) -> Result<(), JsError> {
        self.error_correction = choice(&ERROR_CORRECTIONS, name)?;
        Ok(())
    }

    /// Sets the number of squares per side, without margin, or the smallest that fits.
    #[wasm_bindgen(js_name = setSide)]
    pub fn set_side(&mut self, side: Option<usize>) {
        self.side = side;
    }

    /// Sets how each square is drawn: `solid`, `fluid`, `dots`, `rounded` or `diamonds`.
    ///
    /// # Errors
    ///
    /// Fails for other names.
    #[wasm_bindgen(js_name = setSquareStyle)]
    pub fn set_square_style(&mut self, name: &str) -> Result<(), JsError> {
        self.square_style = choice(&SQUARE_STYLES, name)?;
        Ok(())
    }

    /// Cuts the code into the silhouette in an image file, or makes it square again.
    ///
    /// # Errors
    ///
    /// Fails if the file is no image or shows no silhouette.
    #[wasm_bindgen(js_name = setShape)]
    pub fn set_shape(&mut self, file: Option<Box<[u8]>>) -> Result<(), JsError> {
        self.shape = match file {
            Some(file) => {
                let silhouette = open_reduced(&file)?;
                let shape = Shape::from_picture(&silhouette);
                Some(shape.map_err(explain::thrown(explain::encoding))?)
            }
            None => None,
        };
        Ok(())
    }

    /// Sets the color of a line around the shape, such as `#fff0dc`. Without one it is the darkest
    /// or the lightest color of the palette, whichever is less like the background.
    ///
    /// # Errors
    ///
    /// Fails if the color is not written like that.
    #[wasm_bindgen(js_name = setOutlineColor)]
    pub fn set_outline_color(&mut self, color: Option<String>) -> Result<(), JsError> {
        self.outline_color = single_color(color)?;
        Ok(())
    }

    /// Sets the width in squares of the line around the shape, at most 1 because the margin has no
    /// room for more. By default it is 1 if the line has a color, or else 0, which leaves it out.
    #[wasm_bindgen(js_name = setOutlineWidth)]
    pub fn set_outline_width(&mut self, squares: f32) {
        self.outline_width = Some(squares.min(1.0));
    }

    /// Lets the squares form the picture in an image file, or removes it.
    ///
    /// # Errors
    ///
    /// Fails if the file is no image.
    #[wasm_bindgen(js_name = setPicture)]
    pub fn set_picture(&mut self, file: Option<Box<[u8]>>) -> Result<(), JsError> {
        self.picture = file.map(|file| open_reduced(&file)).transpose()?;
        Ok(())
    }

    /// Covers the middle of the code with the logo in an image file, or removes it.
    ///
    /// # Errors
    ///
    /// Fails if the file is no image.
    #[wasm_bindgen(js_name = setLogo)]
    pub fn set_logo(&mut self, file: Option<Box<[u8]>>) -> Result<(), JsError> {
        self.logo = file.map(|file| open_reduced(&file)).transpose()?;
        Ok(())
    }

    /// Sets the color between and around the squares, such as `#fff0dc`. Without one it is the
    /// lightest color of the palette.
    ///
    /// # Errors
    ///
    /// Fails if the color is not written like that.
    #[wasm_bindgen(js_name = setBackground)]
    pub fn set_background(&mut self, color: Option<String>) -> Result<(), JsError> {
        self.background = single_color(color)?;
        Ok(())
    }

    /// Leaves the surroundings of the code transparent.
    #[wasm_bindgen(js_name = setTransparent)]
    pub fn set_transparent(&mut self, is_transparent: bool) {
        self.is_transparent = is_transparent;
    }

    /// Sets the pixels per square, at least 1. Images have at most 4096 pixels per side, so large
    /// codes get fewer.
    #[wasm_bindgen(js_name = setSquarePixels)]
    pub fn set_square_pixels(&mut self, pixels: u32) {
        self.scale = Scale::Square(pixels);
    }

    /// Draws with the most pixels per square that keep the sides of the image, margin included,
    /// within `pixels`, instead of a fixed number. Squares always get at least 1, and images have at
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
        self.store(message).map_err(|error| {
            JsError::new(&match error {
                QoolrError::MessageTooLong { length, capacity } => {
                    explain::too_long(length, capacity, &self.enlargements())
                }
                error => explain::encoding(&error),
            })
        })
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
    /// Fails if there is none, or if too little of it is left by its shape or picture.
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

    /// Squares per side of the latest code.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn side(&self) -> usize {
        self.code.as_ref().map_or(0, Code::side)
    }

    /// Pixels per square of the image.
    #[wasm_bindgen(getter, js_name = squarePixels)]
    #[must_use]
    pub fn square_pixels(&self) -> u32 {
        let (square, image) = match self.scale {
            Scale::Square(pixels) => (pixels, MAX_IMAGE_PIXELS),
            Scale::Image(pixels) => (u32::MAX, pixels.min(MAX_IMAGE_PIXELS)),
        };
        let most = image / (self.side() + MARGIN);
        square.min(most as u32).max(1)
    }

    /// Share of the latest code that is error correction, from 0 to 1.
    #[wasm_bindgen(getter, js_name = errorCorrectionShare)]
    #[must_use]
    pub fn error_correction_share(&self) -> f32 {
        self.code.as_ref().map_or(0.0, Code::error_correction_share)
    }

    /// Colors of the latest code, in the order of the gradient or from dark to light.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn colors(&self) -> Vec<String> {
        let Some(code) = &self.code else {
            return Vec::new();
        };
        ordered(
            code.palette(),
            match &self.colors {
                Colors::Fixed(_, line) => line,
                Colors::Picture(_) => &[],
            },
        )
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
        let filter = self.square_style.png_filter(self.square_pixels());
        picture::png(&self.image, filter).map_err(explain::thrown(explain::saving))
    }

    /// The latest code as SVG document.
    ///
    /// # Errors
    ///
    /// Fails under the same conditions as [`draw`](Self::draw).
    pub fn svg(&self) -> Result<String, JsError> {
        self.drawing()
            .and_then(|drawing| drawing.to_svg(self.is_transparent))
            .map_err(|error| self.drawing_error(&error))
    }
}

impl Encoder {
    /// Puts `message` into the latest code and notes how long it is.
    pub(crate) fn store(&mut self, message: &[u8]) -> QoolrResult<()> {
        self.latest = None;
        let config = self.config()?;
        let code = self.code_for(message, &config);
        let sized = match &code {
            Ok(code) => Some((config.with_side(code.side()), code.stored_bytes())),
            Err(QoolrError::MessageTooLong { length, .. }) => Some((config, *length)),
            Err(_) => None,
        };
        self.latest = sized.map(|(config, stored)| (config, message.len(), stored));
        self.code = Some(code?);
        Ok(())
    }

    /// The current settings of the code.
    fn config(&self) -> QoolrResult<QoolrConfig> {
        let palette = match (&self.colors, self.picture.as_ref().or(self.logo.as_ref())) {
            (Colors::Fixed(palette, _), _) => *palette,
            (&Colors::Picture(bits), Some(picture)) => Palette::from_picture(picture, bits)?,
            (Colors::Picture(_), None) => {
                return Err(QoolrError::InvalidPalette {
                    reason: "there is no image to take them from",
                });
            }
        };
        let mut config = QoolrConfig::new()
            .with_palette(palette)
            .with_error_correction(self.error_correction);
        if let Some(side) = self.side {
            config = config.with_side(side);
        }
        if let Some(shape) = &self.shape {
            config = config.with_shape(shape.clone());
        }
        Ok(config)
    }

    /// Encodes `message` with `config`, its description and the current picture.
    fn code_for(&self, message: &[u8], config: &QoolrConfig) -> QoolrResult<Code> {
        let mut message = Message::from(message);
        if let Some(name) = &self.file_name {
            message = message.with_file_name(name)?;
        }
        if let Some(media_type) = &self.media_type {
            message = message.with_media_type(media_type)?;
        }
        match &self.picture {
            Some(picture) => encode_picture(message, config, &Picture::new(picture)),
            None => encode_bytes(message, config),
        }
    }

    /// The latest code with the current looks.
    fn drawing(&self) -> QoolrResult<Drawing<'_>> {
        let code = self.code.as_ref().ok_or(QoolrError::NotFound)?;
        let mut drawing = code
            .drawing()
            .with_square_style(self.square_style)
            .with_square_pixels(self.square_pixels());
        if let Some(color) = self.background {
            drawing = drawing.with_background(color);
        }
        if let Some(color) = self.outline_color {
            drawing = drawing.with_outline_color(color);
        }
        if let Some(squares) = self.outline_width {
            drawing = drawing.with_outline_width(squares);
        }
        if let Some(logo) = &self.logo {
            drawing = drawing.with_logo(Logo::new(logo));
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
        // Images with a shape were read while they were drawn.
        if self.shape.is_some() {
            return None;
        }
        let image = self.image.clone().into();
        match self.drawing().and_then(|drawing| drawing.read_back(&image)) {
            Ok(read) if read == message => None,
            Ok(_) => Some("reading it back gives something else"),
            Err(QoolrError::NotFound) => Some("no code can be found in it"),
            Err(_) => Some("too many of its squares cannot be told apart"),
        }
    }

    fn drawing_error(&self, error: &QoolrError) -> JsError {
        let message = match error {
            QoolrError::UnreadableDrawing => {
                let flaw = if self.picture.is_some() {
                    "the picture leaves too little error correction"
                } else if self.logo.is_some() {
                    "the logo hides too many squares"
                } else {
                    "the shape cuts off too many squares"
                };
                explain::invalid(flaw, &self.remedies())
            }
            error => explain::encoding(error),
        };
        JsError::new(&message)
    }

    /// Changes to the current settings that make room for a longer message.
    pub(crate) fn enlargements(&self) -> Vec<&'static str> {
        // With anything less, pictures that the squares form are unreadable.
        let least = if self.picture.is_some() {
            ErrorCorrection::High
        } else {
            ErrorCorrection::Low
        };
        let bits = match &self.colors {
            Colors::Fixed(palette, _) => palette.bits(),
            &Colors::Picture(bits) => bits,
        };
        [
            (
                self.side.is_some_and(|side| Some(&side) != SIDES.last()),
                "a larger code size",
            ),
            (self.error_correction > least, "less error correction"),
            (1 << bits < MOST_COLORS, "more colors"),
        ]
        .into_iter()
        .filter_map(|(is_useful, change)| is_useful.then_some(change))
        .collect()
    }

    /// Changes to the current settings that make the image easier to read.
    pub(crate) fn remedies(&self) -> Vec<&'static str> {
        let is_picture = self.picture.is_some();
        [
            (
                self.square_pixels() < PLENTY_OF_PIXELS,
                match self.scale {
                    Scale::Square(_) => "more pixels per square",
                    Scale::Image(_) => "a larger image size",
                },
            ),
            (
                self.error_correction != ErrorCorrection::Extreme,
                "more error correction",
            ),
            (self.shape.is_some(), "a wider shape"),
            // Pictures fill all the room that a larger code adds.
            (self.shape.is_some() && !is_picture, "a larger code size"),
            (
                self.square_style != SquareStyle::Solid && !is_picture,
                "solid squares",
            ),
            (is_picture, "no picture"),
            (self.logo.is_some(), "no logo"),
            (self.background.is_some(), "another background"),
        ]
        .into_iter()
        .filter_map(|(is_useful, remedy)| is_useful.then_some(remedy))
        .collect()
    }
}

/// Reads a color such as `#fff0dc`, if there is one.
fn single_color(color: Option<String>) -> Result<Option<[u8; 3]>, JsError> {
    let parse = |color: String| {
        parse_color(&color).ok_or_else(|| {
            JsError::new("Colors are written as # and 6 digits, for example #14183c.")
        })
    };
    color.map(parse).transpose()
}

/// Finds the setting that is called `name`.
fn choice<T: Copy>(options: &[(&str, T)], name: &str) -> Result<T, JsError> {
    options
        .iter()
        .find(|(known, _)| *known == name)
        .map(|&(_, option)| option)
        .ok_or_else(|| JsError::new(&format!("There is no setting named {name}.")))
}

/// Colors of `palette` in the order of the gradient `line`, or from dark to light without one.
pub(crate) fn ordered(palette: &Palette, line: &[[u8; 3]]) -> Vec<String> {
    let mut colors = palette.colors().to_vec();
    if line.is_empty() {
        colors.sort_by_key(|&[red, green, blue]| {
            2 * u32::from(red) + 5 * u32::from(green) + u32::from(blue)
        });
    } else {
        colors.sort_by_cached_key(|&color| nearest(line, color));
    }
    colors.into_iter().map(hex).collect()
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
