//! Encoder settings and capacity queries.

use crate::error::{QoolrError, QoolrResult};
use crate::frame::{body_capacity, frame_bytes};
use crate::layout::{Format, INFO_COLUMNS, MAX_BITS, SIDES, Size, lift};
use crate::ldpc::{info_bits, least_info_columns};
use crate::palette::Palette;
use crate::render::DEFAULT_MARGIN_SQUARES;
use crate::shape::Shape;

/// How much of the code is spent on error correction.
///
/// These are minimums: space left over by a short message always becomes extra error
/// correction instead of padding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
#[cfg_attr(feature = "cli", derive(clap::ValueEnum))]
pub enum ErrorCorrection {
    /// About a tenth of the code. For screens and clean, close captures.
    Low,
    /// About a third of the code. For ordinary handheld photos.
    Medium,
    /// Half of the code. For small, blurry or partly covered codes.
    #[default]
    High,
    /// Two thirds of the code. For rough handling and distant captures.
    Extreme,
}

impl ErrorCorrection {
    /// Most block columns of the error-correcting code that this level fills with data.
    pub(crate) fn max_info_columns(self) -> usize {
        match self {
            Self::Low => *INFO_COLUMNS.end(),
            Self::Medium => 32,
            Self::High => 24,
            Self::Extreme => 16,
        }
    }
}

/// Settings for creating a code.
#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub struct QoolrConfig {
    pub(crate) side: Option<usize>,
    pub(crate) error_correction: ErrorCorrection,
    pub(crate) palette: Palette,
    pub(crate) compression: bool,
    pub(crate) square_pixels: Option<u32>,
    pub(crate) margin: u32,
    pub(crate) shape: Option<Shape>,
}

impl Default for QoolrConfig {
    /// The smallest code that fits, half of it error correction, eight colors, compression, the
    /// square size of a [`Drawing`](crate::Drawing) and a one-square margin.
    fn default() -> Self {
        Self {
            side: None,
            error_correction: ErrorCorrection::default(),
            palette: Palette::default(),
            compression: true,
            square_pixels: None,
            margin: DEFAULT_MARGIN_SQUARES,
            shape: None,
        }
    }
}

impl QoolrConfig {
    /// Creates the default configuration.
    pub fn new() -> Self {
        Self::default()
    }

    /// Fixes the size to one of [`SIDES`], in squares per side without margin, instead of
    /// choosing the smallest that fits.
    ///
    /// [`side_for_footprint`] helps to choose the size.
    pub fn with_side(mut self, side: usize) -> Self {
        self.side = Some(side);
        self
    }

    /// Sets the minimum share of the code spent on error correction.
    pub fn with_error_correction(mut self, error_correction: ErrorCorrection) -> Self {
        self.error_correction = error_correction;
        self
    }

    /// Sets the colors, and with them the number of bits per square.
    pub fn with_palette(mut self, palette: Palette) -> Self {
        self.palette = palette;
        self
    }

    /// Cuts the code into a shape.
    ///
    /// The error correction then applies to the visible part, so the capacity shrinks with the
    /// area.
    pub fn with_shape(mut self, shape: impl Into<Shape>) -> Self {
        self.shape = Some(shape.into());
        self
    }

    /// Turns compression on or off. It is only used where it saves space.
    pub fn with_compression(mut self, enabled: bool) -> Self {
        self.compression = enabled;
        self
    }

    /// Sets the size of one square in pixels (at least 1) for
    /// [`encode_image`](crate::encode_image). A [`Drawing`](crate::Drawing) has its own.
    pub fn with_square_pixels(mut self, pixels: u32) -> Self {
        self.square_pixels = Some(pixels);
        self
    }

    /// Sets the light border in squares for [`encode_image`](crate::encode_image). The
    /// decoder does not need one.
    pub fn with_margin(mut self, squares: u32) -> Self {
        self.margin = squares;
        self
    }

    /// Largest message in bytes, after compression, that fits in one code.
    ///
    /// Assumes the largest size if none is set, and allows for the shape. Returns zero for
    /// unsupported settings. [`Code::stored_bytes`](crate::Code::stored_bytes) tells how much
    /// of it a message takes.
    ///
    /// # Examples
    ///
    /// ```
    /// use qoolr::{QoolrConfig, ErrorCorrection, capacity_bytes};
    ///
    /// let config = QoolrConfig::new().with_side(112);
    /// assert_eq!(config.capacity_bytes(), capacity_bytes(112, 3, ErrorCorrection::High));
    /// ```
    #[must_use]
    pub fn capacity_bytes(&self) -> usize {
        let largest = self.sizes().ok().and_then(|mut sizes| sizes.next_back());
        largest.map_or(0, |size| size.capacity(self.error_correction))
    }

    /// Sizes this configuration may use, smallest first.
    fn sizes(&self) -> QoolrResult<impl DoubleEndedIterator<Item = Fit>> {
        let bits = self.palette.bits();
        if let Some(side) = self.side
            && Size::from_side(side).is_none()
        {
            return Err(QoolrError::UnsupportedSize { side });
        }
        let mut sizes = Size::all()
            .filter(|size| self.side.is_none_or(|side| side == size.side()))
            .filter_map(move |size| {
                let share = match &self.shape {
                    Some(shape) => shape.visible_share(size)?,
                    None => 1.0,
                };
                let lift = lift(size, bits);
                Some(Fit { size, lift, share })
            })
            .peekable();
        match sizes.peek() {
            Some(_) => Ok(sizes),
            None => Err(QoolrError::ShapeTooNarrow),
        }
    }

    /// Chooses the size and code rate for a body of `length` bytes.
    ///
    /// The lowest rate that still fits is used, so spare room turns into parity.
    pub(crate) fn plan(&self, length: usize) -> QoolrResult<Format> {
        let mut capacity = 0;
        for Fit { size, lift, share } in self.sizes()? {
            capacity = Fit { size, lift, share }.capacity(self.error_correction);
            if capacity < length {
                continue;
            }
            // The rest of the lowest rate is padding, which the reader knows.
            let info_columns = (least_info_columns(lift)..=*INFO_COLUMNS.end())
                .find(|&columns| info_bits(columns, lift) / 8 >= frame_bytes(length))
                .expect("no capacity exceeds the highest rate");
            return Ok(Format {
                size,
                bits: self.palette.bits(),
                info_columns,
            });
        }
        Err(QoolrError::MessageTooLong { length, capacity })
    }
}

/// A size of code that suits a configuration.
#[derive(Debug, Clone, Copy)]
struct Fit {
    size: Size,
    /// Circulant size of the code.
    lift: usize,
    /// Share of the squares that the shape leaves visible.
    share: f32,
}

impl Fit {
    /// Largest body in bytes at the given error correction. Cut-off squares use up parity.
    fn capacity(self, error_correction: ErrorCorrection) -> usize {
        let code_bits = (error_correction.max_info_columns() * self.lift) as f32;
        body_capacity((code_bits * self.share) as usize)
    }
}

/// Squares per side of the largest code that is readable at `camera_pixels` pixels of the photo.
///
/// # Arguments
///
/// * `camera_pixels` - Width of the code in the photo, without margin.
/// * `pixels_per_square` - Camera pixels per square, at least 2.05 for ordinary photos and
///   2.4 for poor ones.
///
/// # Returns
///
/// A number for [`QoolrConfig::with_side`], or `None` if the footprint is too small for
/// any code.
///
/// # Examples
///
/// ```
/// assert_eq!(qoolr::side_for_footprint(270.0, 2.4), Some(112));
/// assert_eq!(qoolr::side_for_footprint(50.0, 2.4), None);
/// ```
#[must_use]
pub fn side_for_footprint(camera_pixels: f32, pixels_per_square: f32) -> Option<usize> {
    let squares = (camera_pixels / pixels_per_square) as usize;
    SIDES.into_iter().rfind(|&side| side <= squares)
}

/// Largest message of one code.
///
/// # Arguments
///
/// * `side` - Squares per side, one of [`SIDES`].
/// * `bits` - Bits per square, for example 3 for a palette of 8 colors.
/// * `error_correction` - Minimum share of error correction.
///
/// # Returns
///
/// Bytes after compression, or zero for unsupported combinations. A signature takes 96 of them.
#[must_use]
pub fn capacity_bytes(side: usize, bits: usize, error_correction: ErrorCorrection) -> usize {
    Size::from_side(side)
        .filter(|_| (1..=MAX_BITS).contains(&bits))
        .map_or(0, |size| {
            body_capacity(error_correction.max_info_columns() * lift(size, bits))
        })
}

#[cfg(test)]
mod tests {
    use image::{Rgba, RgbaImage};

    use super::*;

    #[test]
    fn spare_room_becomes_parity() {
        let config = QoolrConfig::new().with_side(112);
        let short = config.plan(50).expect("a short message fits");
        let full = config
            .plan(capacity_bytes(112, 3, ErrorCorrection::High))
            .expect("a full message fits");
        assert_eq!(short.info_columns, *INFO_COLUMNS.start());
        assert_eq!(full.info_columns, ErrorCorrection::High.max_info_columns());
    }

    #[test]
    fn every_plan_has_room_for_the_frame() {
        for (bits, side) in (1..=4).flat_map(|bits| SIDES.map(|side| (bits, side))) {
            let palette = format!("viridis{}", 1 << bits).parse().expect("a name");
            let config = QoolrConfig::new().with_palette(palette).with_side(side);
            for length in [0, 1, 7] {
                let Ok(format) = config.plan(length) else {
                    assert!(capacity_bytes(side, bits, ErrorCorrection::High) < length.max(1));
                    continue;
                };
                let room = info_bits(format.info_columns, format.lift()) / 8;
                assert!(room >= frame_bytes(length), "{bits} {side} {length}");
            }
        }
    }

    #[test]
    fn automatic_size_is_the_smallest_that_fits() {
        let length = capacity_bytes(94, 3, ErrorCorrection::High) + 1;
        let format = QoolrConfig::new().plan(length).expect("the message fits");
        assert_eq!(format.size.side(), 112);
        let format = QoolrConfig::new().plan(1).expect("the message fits");
        assert_eq!(format.size.side(), 22);
    }

    #[test]
    fn footprints_give_supported_sizes() {
        assert_eq!(side_for_footprint(f32::NAN, 2.0), None);
        assert_eq!(side_for_footprint(500.0, 0.0), Some(580));
        assert_eq!(side_for_footprint(-5.0, 2.0), None);
        assert_eq!(side_for_footprint(2.0 * 57.0, 2.0), Some(40));
        assert_eq!(side_for_footprint(2.0 * 22.0, 2.0), Some(22));
    }

    #[test]
    fn impossible_requests_are_reported() {
        let config = QoolrConfig::new();
        assert_eq!(
            config.clone().with_side(41).plan(1).err(),
            Some(QoolrError::UnsupportedSize { side: 41 })
        );
        let capacity = capacity_bytes(76, 3, ErrorCorrection::High);
        assert_eq!(
            config.with_side(76).plan(capacity + 1).err(),
            Some(QoolrError::MessageTooLong {
                length: capacity + 1,
                capacity
            })
        );
        assert_eq!(capacity_bytes(58, 5, ErrorCorrection::Low), 0);
    }

    #[test]
    fn configurations_know_their_largest_message() {
        let disc = RgbaImage::from_fn(99, 99, |x, y| {
            let is_inside = (x as f32 - 49.0).hypot(y as f32 - 49.0) < 49.0;
            Rgba([0, 0, 0, if is_inside { 255 } else { 0 }])
        });
        let disc = Shape::from_picture(&disc).expect("a disc has an area");
        let config = QoolrConfig::new();
        assert_eq!(
            config.capacity_bytes(),
            capacity_bytes(580, 3, ErrorCorrection::High)
        );
        let shaped = config.clone().with_shape(disc);
        assert!(shaped.capacity_bytes() < config.capacity_bytes());
        for config in [config, shaped.clone(), shaped.with_side(148)] {
            let most = config.capacity_bytes();
            assert!(config.plan(most).is_ok());
            assert!(config.plan(most + 1).is_err());
        }
        assert_eq!(QoolrConfig::new().with_side(41).capacity_bytes(), 0);
    }
}
