//! Message bytes to a rendered code.

use std::borrow::Cow;
use std::fmt;

use image::RgbImage;

use crate::codec::{Codec, compress};
use crate::config::QoolrConfig;
use crate::error::QoolrResult;
use crate::frame::{ContentType, Package};
use crate::layout::{DARK, Format, Size, light_label};
use crate::message::Message;
use crate::palette::Palette;
use crate::render::Drawing;
use crate::shape::Shape;
use crate::tables::FormatTables;

/// An encoded code, ready to be drawn at any scale.
#[derive(Clone, PartialEq)]
#[must_use]
pub struct Code {
    size: Size,
    /// Row-major labels.
    labels: Vec<u8>,
    /// Row-major colors of the squares if they differ from those of the palette.
    tints: Option<Vec<[u8; 3]>>,
    palette: Palette,
    code_rate: (usize, usize),
    stored_bytes: usize,
    shape: Option<Shape>,
}

impl fmt::Debug for Code {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Code")
            .field("side", &self.size.side())
            .field("bits", &self.palette.bits())
            .field("code_rate", &self.code_rate)
            .finish_non_exhaustive()
    }
}

impl Code {
    /// Squares per side, without margin, as in [`QoolrConfig::with_side`].
    #[must_use]
    pub fn side(&self) -> usize {
        self.size.side()
    }

    pub(crate) fn size(&self) -> Size {
        self.size
    }

    /// Share of the code that is error correction, from 0 to 1.
    #[must_use]
    pub fn error_correction_share(&self) -> f32 {
        1.0 - self.code_rate.0 as f32 / self.code_rate.1 as f32
    }

    /// Bytes that the message takes after compression.
    #[must_use]
    pub fn stored_bytes(&self) -> usize {
        self.stored_bytes
    }

    /// Shape that the code is cut into, if any.
    #[must_use]
    pub fn shape(&self) -> Option<&Shape> {
        self.shape.as_ref()
    }

    /// Colors the code is drawn in.
    #[must_use]
    pub fn palette(&self) -> &Palette {
        &self.palette
    }

    /// Color of the square at `(row, column)`, or `None` outside the code.
    #[must_use]
    pub fn square_color(&self, row: usize, column: usize) -> Option<[u8; 3]> {
        let side = self.side();
        (row < side && column < side).then(|| {
            let index = row * side + column;
            match &self.tints {
                Some(tints) => tints[index],
                None => self.palette.color(self.labels[index]),
            }
        })
    }

    /// Row-major labels of the squares.
    pub(crate) fn labels(&self) -> &[u8] {
        &self.labels
    }

    /// Draws the squares in other colors, listed row by row, that resemble their own.
    pub(crate) fn with_tints(mut self, tints: Vec<[u8; 3]>) -> Self {
        self.tints = Some(tints);
        self
    }

    /// Starts a drawing of the code, with 32 pixels per square, or fewer if it is
    /// large, and a one-square margin.
    pub fn drawing(&self) -> Drawing<'_> {
        Drawing::new(self)
    }

    /// Lightest color of the palette.
    pub(crate) fn light(&self) -> [u8; 3] {
        self.palette.color(light_label(self.palette.bits()))
    }

    /// Darkest color of the palette.
    pub(crate) fn dark(&self) -> [u8; 3] {
        self.palette.color(DARK)
    }

    /// Number of squares whose loss would use up the error correction.
    pub(crate) fn parity_squares(&self) -> f32 {
        let visible = self
            .shape
            .as_ref()
            .map_or(Some(1.0), |shape| shape.visible_share(self.size));
        let parity = visible.unwrap_or(0.0) + self.error_correction_share() - 1.0;
        self.side().pow(2) as f32 * parity.max(0.0)
    }

    /// True if squares have other colors than those of the palette.
    pub(crate) fn is_tinted(&self) -> bool {
        self.tints.is_some()
    }
}

/// Encodes `message` into a code.
///
/// # Arguments
///
/// * `message` - Any bytes or text, up to [`capacity_bytes`](crate::capacity_bytes) after
///   compression, or a [`Message`] with a file name.
/// * `config` - Size, colors and error correction; the defaults pick the smallest suitable size.
///
/// # Returns
///
/// The code, ready to be drawn.
///
/// # Errors
///
/// Returns [`MessageTooLong`](crate::QoolrError::MessageTooLong) or
/// [`UnsupportedSize`](crate::QoolrError::UnsupportedSize).
///
/// # Examples
///
/// ```
/// use qoolr::{QoolrConfig, encode_bytes};
///
/// let code = encode_bytes(&[7; 2000], &QoolrConfig::new())?;
/// let image = code.drawing().to_image()?;
/// assert_eq!(image.width(), image.height());
/// # Ok::<(), qoolr::QoolrError>(())
/// ```
pub fn encode_bytes<'a>(
    message: impl Into<Message<'a>>,
    config: &QoolrConfig,
) -> QoolrResult<Code> {
    encode_package(pack(message, config.compression), config)
}

/// Compresses `message` if that is allowed and helps.
pub(crate) fn pack<'a>(message: impl Into<Message<'a>>, may_compress: bool) -> Package {
    let message = message.into();
    let bytes = message.to_bytes();
    let (codec, stream) = if may_compress {
        compress(&bytes)
    } else {
        (Codec::Stored, Cow::Borrowed(&*bytes))
    };
    Package {
        content_type: ContentType {
            codec,
            is_described: message.is_described(),
        },
        stream: stream.into_owned(),
    }
}

/// Encodes a package into the smallest code that suits it.
pub(crate) fn encode_package(package: Package, config: &QoolrConfig) -> QoolrResult<Code> {
    let format = config.plan(package.stream.len())?;
    let tables = FormatTables::shared(format);
    Ok(encode_in_format(package, format, &tables, config))
}

/// Encodes `message` and renders it with the configured square size and margin.
///
/// # Arguments
///
/// * `message` - Any bytes or text.
/// * `config` - Settings of the code, its square size in pixels and its margin in squares.
///
/// # Returns
///
/// The image, one margin wider on each side than the code.
///
/// # Errors
///
/// Fails under the same conditions as [`encode_bytes`] and [`Drawing::to_image`].
pub fn encode_image<'a>(
    message: impl Into<Message<'a>>,
    config: &QoolrConfig,
) -> QoolrResult<RgbImage> {
    let code = encode_bytes(message, config)?;
    let mut drawing = code.drawing().with_margin(config.margin);
    if let Some(pixels) = config.square_pixels {
        drawing = drawing.with_square_pixels(pixels);
    }
    drawing.to_image()
}

/// Turns a package that fits `format` into a code.
pub(crate) fn encode_in_format(
    package: Package,
    format: Format,
    tables: &FormatTables,
    config: &QoolrConfig,
) -> Code {
    let stored_bytes = package.stream.len();
    let info = package.into_frame(tables.code(format).info_bits());
    encode_info(&info, stored_bytes, format, tables, config)
}

/// Turns the information bits of a codeword, packed into bytes, into a code.
///
/// `stored_bytes` is the length of the message among them.
pub(crate) fn encode_info(
    info: &[u8],
    stored_bytes: usize,
    format: Format,
    tables: &FormatTables,
    config: &QoolrConfig,
) -> Code {
    let code = tables.code(format);
    Code {
        size: format.size,
        labels: tables.labels(&code.encode(info)),
        tints: None,
        palette: config.palette,
        code_rate: (code.info_bits(), code.code_bits()),
        stored_bytes,
        shape: config.shape.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::QoolrError;
    use crate::layout::{Layout, MAX_COLORS};

    #[test]
    fn places_outside_a_code_have_no_color() {
        let code = encode_bytes("a", &QoolrConfig::new()).expect("the message fits");
        let last = code.side() - 1;
        assert!(code.square_color(last, last).is_some());
        for (row, column) in [(0, last + 1), (last + 1, 0), (usize::MAX, usize::MAX)] {
            assert_eq!(code.square_color(row, column), None);
        }
    }

    #[test]
    fn compression_is_optional() {
        let text = "again and ".repeat(20);
        assert!(pack(&text, true).stream.len() < 40);
        let stored = pack(&text, false);
        assert_eq!(
            (stored.content_type.codec, &stored.stream[..]),
            (Codec::Stored, text.as_bytes())
        );
        let config = QoolrConfig::new().with_compression(false);
        let code = encode_bytes(&text, &config).expect("the message fits");
        assert_eq!(code.stored_bytes(), text.len());
    }

    #[test]
    fn codes_keep_known_labels_and_use_all_colors_evenly() {
        let config = QoolrConfig::new().with_side(94).with_compression(false);
        let code = encode_bytes(&[0; 1000], &config);
        let code = code.expect("the message fits");
        let format = config.plan(1000).expect("the message fits");
        let known = Layout::new(Size::regular(5)).reference_labels(format);
        assert_eq!(known.len(), code.labels.len());
        let mut counts = [0_usize; MAX_COLORS];
        for (known, &label) in known.iter().zip(&code.labels) {
            assert!(known.is_none_or(|known| known == label));
            counts[usize::from(label)] += 1;
        }
        let expected = code.labels.len() / 8;
        for count in &counts[..8] {
            assert!(count.abs_diff(expected) < expected / 3, "{counts:?}");
        }
    }

    #[test]
    fn messages_that_do_not_fit_are_refused() {
        let config = QoolrConfig::new().with_side(58).with_compression(false);
        let result = encode_bytes(&[0; 5000], &config);
        assert!(matches!(
            result,
            Err(QoolrError::MessageTooLong { length: 5000, .. })
        ));
    }

    /// Any difference would make existing codes unreadable.
    #[test]
    fn descriptions_never_change() {
        let message = Message::from("[1]").with_file_name("a.json");
        let message = message.and_then(|message| message.with_media_type("application/json"));
        let package = pack(message.expect("a valid description"), false);
        assert_eq!(package.stream, b"a.json\tapplication/json\n[1]");
        assert_eq!(package.content_type.tag(), 0x81);
    }

    /// Any difference would make existing codes unreadable.
    #[test]
    fn codes_never_change() {
        let message = (0..700_u32)
            .map(|n| ((n * n) >> 3) as u8)
            .collect::<Vec<_>>();
        // The last one has room for sums of its few bits.
        let codes = [
            ("rgb4", 58, 300),
            ("viridis8", 112, 600),
            ("rgb16", 94, 500),
            ("rgb8", 112, 40),
            ("rgb16", 22, 60),
        ];
        let hashes = codes.map(|(palette, side, length)| {
            let palette = palette.parse().expect("a known palette");
            let config = QoolrConfig::new().with_palette(palette).with_side(side);
            let code = encode_bytes(&message[..length], &config.with_compression(false));
            crc32fast::hash(&code.expect("the message fits").labels)
        });
        assert_eq!(
            hashes,
            [
                2_173_372_021,
                4_290_057_437,
                3_842_320_710,
                1_542_013_115,
                1_849_501_685
            ]
        );
    }
}
