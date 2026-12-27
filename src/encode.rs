//! Payload bytes to a rendered symbol.

use std::borrow::Cow;
use std::fmt;

use image::RgbImage;

use crate::codec::{Codec, compress};
use crate::config::QoolrConfig;
use crate::error::QoolrResult;
use crate::frame::{ContentType, Package};
use crate::layout::{DARK, Format, Size, light_label};
use crate::mask::Mask;
use crate::palette::Palette;
use crate::payload::Payload;
use crate::render::Drawing;
use crate::tables::FormatTables;

/// An encoded symbol, ready to be drawn at any scale.
#[derive(Clone, PartialEq)]
#[must_use]
pub struct Symbol {
    size: Size,
    /// Row-major labels.
    labels: Vec<u8>,
    /// Row-major colors of the modules if they differ from those of the palette.
    tints: Option<Vec<[u8; 3]>>,
    palette: Palette,
    code_rate: (usize, usize),
    stored_bytes: usize,
    mask: Option<Mask>,
}

impl fmt::Debug for Symbol {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Symbol")
            .field("side", &self.size.side())
            .field("bits", &self.palette.bits())
            .field("code_rate", &self.code_rate)
            .finish_non_exhaustive()
    }
}

impl Symbol {
    /// Modules per side, without margin, as in [`QoolrConfig::with_side_modules`].
    #[must_use]
    pub fn side_modules(&self) -> usize {
        self.size.side()
    }

    pub(crate) fn size(&self) -> Size {
        self.size
    }

    /// Share of the code that is parity, from 0 to 1.
    #[must_use]
    pub fn parity_share(&self) -> f32 {
        1.0 - self.code_rate.0 as f32 / self.code_rate.1 as f32
    }

    /// Bytes that the message takes after compression.
    #[must_use]
    pub fn stored_bytes(&self) -> usize {
        self.stored_bytes
    }

    /// Shape that the symbol is cut into, if any.
    #[must_use]
    pub fn mask(&self) -> Option<&Mask> {
        self.mask.as_ref()
    }

    /// Colors the symbol is drawn in.
    #[must_use]
    pub fn palette(&self) -> &Palette {
        &self.palette
    }

    /// Color of the module at `(row, column)`, or `None` outside the symbol.
    #[must_use]
    pub fn module_color(&self, row: usize, column: usize) -> Option<[u8; 3]> {
        let side = self.side_modules();
        (row < side && column < side).then(|| {
            let index = row * side + column;
            match &self.tints {
                Some(tints) => tints[index],
                None => self.palette.color(self.labels[index]),
            }
        })
    }

    /// Row-major labels of the modules.
    pub(crate) fn labels(&self) -> &[u8] {
        &self.labels
    }

    /// Draws the modules in other colors, listed row by row, that resemble their own.
    pub(crate) fn with_tints(mut self, tints: Vec<[u8; 3]>) -> Self {
        self.tints = Some(tints);
        self
    }

    /// Starts a drawing of the symbol, with 32 pixels per module, or fewer if it is
    /// large, and a one-module margin.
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

    /// Number of modules whose loss would use up the error correction.
    pub(crate) fn parity_modules(&self) -> f32 {
        let visible = self
            .mask
            .as_ref()
            .map_or(Some(1.0), |mask| mask.visible_share(self.size));
        let parity = visible.unwrap_or(0.0) + self.parity_share() - 1.0;
        self.side_modules().pow(2) as f32 * parity.max(0.0)
    }

    /// True if modules have other colors than those of the palette.
    pub(crate) fn is_tinted(&self) -> bool {
        self.tints.is_some()
    }
}

/// Encodes `payload` into a symbol.
///
/// # Arguments
///
/// * `payload` - Any bytes or text, up to [`capacity_bytes`](crate::capacity_bytes) after
///   compression, or a [`Payload`] with a file name.
/// * `config` - Size, colors and redundancy; the defaults pick the smallest suitable size.
///
/// # Returns
///
/// The symbol, ready to be drawn.
///
/// # Errors
///
/// Returns [`PayloadTooLarge`](crate::QoolrError::PayloadTooLarge) or
/// [`UnsupportedSize`](crate::QoolrError::UnsupportedSize).
///
/// # Examples
///
/// ```
/// use qoolr::{QoolrConfig, encode_bytes};
///
/// let symbol = encode_bytes(&[7; 2000], &QoolrConfig::new())?;
/// let image = symbol.drawing().to_image()?;
/// assert_eq!(image.width(), image.height());
/// # Ok::<(), qoolr::QoolrError>(())
/// ```
pub fn encode_bytes<'a>(
    payload: impl Into<Payload<'a>>,
    config: &QoolrConfig,
) -> QoolrResult<Symbol> {
    encode_package(pack(payload, config.compression), config)
}

/// Compresses `payload` if that is allowed and helps.
pub(crate) fn pack<'a>(payload: impl Into<Payload<'a>>, may_compress: bool) -> Package {
    let payload = payload.into();
    let message = payload.to_bytes();
    let (codec, stream) = if may_compress {
        compress(&message)
    } else {
        (Codec::Stored, Cow::Borrowed(&*message))
    };
    Package {
        content_type: ContentType {
            codec,
            is_described: payload.is_described(),
        },
        stream: stream.into_owned(),
    }
}

/// Encodes a package into the smallest symbol that suits it.
pub(crate) fn encode_package(package: Package, config: &QoolrConfig) -> QoolrResult<Symbol> {
    let format = config.plan(package.stream.len())?;
    let tables = FormatTables::shared(format);
    Ok(encode_in_format(package, format, &tables, config))
}

/// Encodes `payload` and renders it with the configured module size and margin.
///
/// # Arguments
///
/// * `payload` - Any bytes or text.
/// * `config` - Settings of the symbol, its module size in pixels and its margin in modules.
///
/// # Returns
///
/// The image, one margin wider on each side than the symbol.
///
/// # Errors
///
/// Fails under the same conditions as [`encode_bytes`] and [`Drawing::to_image`].
pub fn encode_image<'a>(
    payload: impl Into<Payload<'a>>,
    config: &QoolrConfig,
) -> QoolrResult<RgbImage> {
    let symbol = encode_bytes(payload, config)?;
    let mut drawing = symbol.drawing().with_margin_modules(config.margin_modules);
    if let Some(pixels) = config.module_pixels {
        drawing = drawing.with_module_pixels(pixels);
    }
    drawing.to_image()
}

/// Turns a package that fits `format` into a symbol.
pub(crate) fn encode_in_format(
    package: Package,
    format: Format,
    tables: &FormatTables,
    config: &QoolrConfig,
) -> Symbol {
    let stored_bytes = package.stream.len();
    let info = package.into_frame(tables.code(format).info_bits());
    encode_info(&info, stored_bytes, format, tables, config)
}

/// Turns the information bits of a codeword, packed into bytes, into a symbol.
///
/// `stored_bytes` is the length of the message among them.
pub(crate) fn encode_info(
    info: &[u8],
    stored_bytes: usize,
    format: Format,
    tables: &FormatTables,
    config: &QoolrConfig,
) -> Symbol {
    let code = tables.code(format);
    Symbol {
        size: format.size,
        labels: tables.labels(&code.encode(info)),
        tints: None,
        palette: config.palette,
        code_rate: (code.info_bits(), code.code_bits()),
        stored_bytes,
        mask: config.mask.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::QoolrError;
    use crate::layout::{Layout, MAX_COLORS};

    #[test]
    fn places_outside_a_symbol_have_no_color() {
        let symbol = encode_bytes("a", &QoolrConfig::new()).expect("the message fits");
        let last = symbol.side_modules() - 1;
        assert!(symbol.module_color(last, last).is_some());
        for (row, column) in [(0, last + 1), (last + 1, 0), (usize::MAX, usize::MAX)] {
            assert_eq!(symbol.module_color(row, column), None);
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
        let symbol = encode_bytes(&text, &config).expect("the message fits");
        assert_eq!(symbol.stored_bytes(), text.len());
    }

    #[test]
    fn symbols_keep_known_labels_and_use_all_colors_evenly() {
        let config = QoolrConfig::new()
            .with_side_modules(94)
            .with_compression(false);
        let symbol = encode_bytes(&[0; 1000], &config);
        let symbol = symbol.expect("the message fits");
        let format = config.plan(1000).expect("the message fits");
        let known = Layout::new(Size::regular(5)).reference_labels(format);
        assert_eq!(known.len(), symbol.labels.len());
        let mut counts = [0_usize; MAX_COLORS];
        for (known, &label) in known.iter().zip(&symbol.labels) {
            assert!(known.is_none_or(|known| known == label));
            counts[usize::from(label)] += 1;
        }
        let expected = symbol.labels.len() / 8;
        for count in &counts[..8] {
            assert!(count.abs_diff(expected) < expected / 3, "{counts:?}");
        }
    }

    #[test]
    fn messages_that_do_not_fit_are_refused() {
        let config = QoolrConfig::new()
            .with_side_modules(58)
            .with_compression(false);
        let result = encode_bytes(&[0; 5000], &config);
        assert!(matches!(
            result,
            Err(QoolrError::PayloadTooLarge { length: 5000, .. })
        ));
    }

    /// Any difference would make existing symbols unreadable.
    #[test]
    fn descriptions_never_change() {
        let payload = Payload::from("[1]").with_file_name("a.json");
        let payload = payload.and_then(|payload| payload.with_media_type("application/json"));
        let package = pack(payload.expect("a valid description"), false);
        assert_eq!(package.stream, b"a.json\tapplication/json\n[1]");
        assert_eq!(package.content_type.tag(), 0x81);
    }

    /// Any difference would make existing symbols unreadable.
    #[test]
    fn symbols_never_change() {
        let message = (0..700_u32)
            .map(|n| ((n * n) >> 3) as u8)
            .collect::<Vec<_>>();
        // The last one has room for sums of its few bits.
        let symbols = [
            ("rgb4", 58, 300),
            ("viridis8", 112, 600),
            ("rgb16", 94, 500),
            ("rgb8", 112, 40),
            ("rgb16", 22, 60),
        ];
        let hashes = symbols.map(|(palette, side, length)| {
            let palette = palette.parse().expect("a known palette");
            let config = QoolrConfig::new()
                .with_palette(palette)
                .with_side_modules(side);
            let symbol = encode_bytes(&message[..length], &config.with_compression(false));
            crc32fast::hash(&symbol.expect("the message fits").labels)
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
