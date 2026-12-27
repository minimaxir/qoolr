//! Photo to message.

use std::borrow::Cow;
use std::sync::Arc;

use crate::parallel::prelude::*;
use image::{DynamicImage, RgbImage};

use crate::burst::{Sighting, Unread, read_together};
use crate::cover::{Cover, erase_cover};
use crate::detect::{
    Crossing, Growth, Lattice, Look, SCALES, find_crossings, find_lattices, select_crossings,
};
use crate::equalize::{Equalizer, SoftBits};
use crate::error::{QoolrError, QoolrResult};
use crate::evidence::Mosaic;
use crate::frame::{Package, padding_prior};
use crate::geometry::{Point, Quad, median};
use crate::glance;
use crate::layout::{Format, Size};
use crate::ldpc::LdpcDecoder;
use crate::linear::certainty;
use crate::locate::{Placement, Reading, readings, whole_codes};
use crate::pyramid::{doubled, halvings, luma, smoothed};
use crate::rescue::{Candidate, Rescue, enlarged, is_searchable};
use crate::sample::{Field, hide_plain_areas};
use crate::shade::surroundings;
use crate::tables::FormatTables;
use crate::trust::discount;
use crate::unpacked::Unpacked;

/// Damaged codes on one lattice after which the rest of it is given up.
const MAX_FAILURES: usize = 8;
/// Rounds of re-reading the photo with help from the error correction.
const MAX_ROUNDS: usize = 32;
/// Rounds without a new low in violated parity checks after which a reading is given up.
const PATIENCE: usize = 3;
/// The same for a second attempt that expects many wrong colors. Finding out which ones takes
/// some rounds before the error correction makes any progress.
const SKEPTIC_PATIENCE: usize = 10;
/// Largest share of violated parity checks, by round, from which a code was ever read: a
/// limit for late rounds, and an allowance for the first one that shrinks by a constant
/// factor. All with a margin of a quarter.
const HOPELESS: (f32, f32, f32) = (0.1, 0.8, 0.75);
/// Error-correction iterations between two readings of the photo.
const ITERATIONS_PER_ROUND: usize = 12;
/// Largest share of violated parity checks after which a glance goes on correcting errors.
const NEARLY_READ: f32 = 0.04;
/// Lattices read at the same time when a single code is wanted.
const SINGLE_BATCH: usize = 8;
/// Evidence, in nats, that confirms a code. Thousands of lattices with hundreds of
/// readings each may be compared, and chance must not confirm any.
const MIN_EVIDENCE: f32 = 20.0;
/// The same for compact codes, whose few pilots prove less. Hardly any lattice shows exactly
/// their nine anchors by chance.
const MIN_COMPACT_EVIDENCE: f32 = 8.0;

/// Evidence, in nats, from which on another search for an unreadable code would only find it
/// at the same place.
const CERTAIN: f32 = 100.0;
/// Evidence, in nats, by which a reading must exceed one that failed at the same place.
const MIN_IMPROVEMENT: f32 = 5.0;

/// Pixels of the largest image that is smoothed or in which gaps between anchors are bridged.
const MAX_SMOOTHED_PIXELS: usize = 1 << 19;

/// Corners of a code in photo pixels, clockwise from the code's own top left.
pub type Corners = [(f32, f32); 4];

/// Limits for reading images.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub struct DecodeOptions {
    max_codes: usize,
    max_message_bytes: usize,
    is_quick: bool,
}

impl Default for DecodeOptions {
    /// Up to 256 codes and messages of up to 64 MiB.
    fn default() -> Self {
        Self {
            max_codes: 256,
            max_message_bytes: 64 << 20,
            is_quick: false,
        }
    }
}

impl DecodeOptions {
    /// Creates the default options.
    pub fn new() -> Self {
        Self::default()
    }

    /// Stops the search once this many codes were read.
    pub fn with_max_codes(mut self, count: usize) -> Self {
        self.max_codes = count;
        self
    }

    /// Refuses messages that decompress to more than `bytes` bytes.
    ///
    /// Decompression takes seconds of processor time per megabyte. A hostile code can claim
    /// up to 128 KiB plus 64 times its own size, so a service that reads photos of strangers
    /// should set this to the longest message it expects.
    pub fn with_max_message_bytes(mut self, bytes: usize) -> Self {
        self.max_message_bytes = bytes;
        self
    }

    /// Skips the slow searches for codes that are tiny, blurred or mostly destroyed.
    ///
    /// This suits the frames of a live camera: most show no code, which otherwise takes the
    /// longest to find out, and the next frame may be better.
    ///
    /// # Examples
    ///
    /// ```
    /// use qoolr::{DecodeOptions, QoolrConfig, decode_all, encode_image};
    ///
    /// let options = DecodeOptions::new().with_quick_search();
    /// let frame = encode_image(b"hello", &QoolrConfig::new())?;
    /// assert_eq!(decode_all(&frame.into(), &options).codes().len(), 1);
    /// # Ok::<(), qoolr::QoolrError>(())
    /// ```
    pub fn with_quick_search(mut self) -> Self {
        self.is_quick = true;
        self
    }

    pub(crate) fn max_codes(&self) -> usize {
        self.max_codes
    }
}

/// A code recovered from a photo.
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedCode {
    message: Unpacked,
    format: Format,
    pub(crate) view: ViewInfo,
    misread_share: f32,
    rounds: usize,
}

/// Where and how a code was seen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ViewInfo {
    /// Number of the photo in a burst.
    pub(crate) photo: usize,
    pub(crate) corners: Quad,
    pub(crate) is_mirrored: bool,
    pub(crate) is_negative: bool,
}

impl DecodedCode {
    /// Interprets an intact frame.
    pub(crate) fn new(
        reading: FrameReading,
        view: ViewInfo,
        options: &DecodeOptions,
    ) -> QoolrResult<Self> {
        Ok(Self {
            message: Unpacked::unpack(&reading.package?, options.max_message_bytes)?,
            format: reading.format,
            view,
            misread_share: reading.misread_share,
            rounds: reading.rounds,
        })
    }

    /// Zero-based number of the photo in which the code was found; always zero for a
    /// single photo.
    #[must_use]
    pub fn photo(&self) -> usize {
        self.view.photo
    }

    /// The message.
    #[must_use]
    pub fn message(&self) -> &[u8] {
        self.message.bytes()
    }

    /// The message as text, or `None` if it is not valid UTF-8.
    ///
    /// Anyone can print a code, so treat the text like any other untrusted input.
    #[must_use]
    pub fn message_text(&self) -> Option<&str> {
        self.message.text()
    }

    /// Name of the file that the message holds, if its maker stored one.
    ///
    /// It names no folder and has no slashes, colons or control characters. Anyone can choose it,
    /// so do not let it replace an existing file.
    #[must_use]
    pub fn file_name(&self) -> Option<&str> {
        self.message.file_name()
    }

    /// What the maker says the message is, such as `application/json`, if anything. The content
    /// may be something else.
    #[must_use]
    pub fn media_type(&self) -> Option<&str> {
        self.message.media_type()
    }

    /// Consumes the result and returns the message.
    #[must_use]
    pub fn into_message(self) -> Vec<u8> {
        self.message.into_bytes()
    }

    /// Squares per side of the code, without margin.
    #[must_use]
    pub fn side(&self) -> usize {
        self.format.size.side()
    }

    /// Bits stored in each square.
    #[must_use]
    pub fn bits_per_square(&self) -> usize {
        self.format.bits
    }

    /// Code corners in photo pixels, clockwise from the code's own top left.
    #[must_use]
    pub fn corners(&self) -> Corners {
        corner_pairs(&self.view.corners)
    }

    /// True if the code was seen as its mirror image.
    #[must_use]
    pub fn is_mirrored(&self) -> bool {
        self.view.is_mirrored
    }

    /// True if dark and light were swapped.
    #[must_use]
    pub fn is_negative(&self) -> bool {
        self.view.is_negative
    }

    /// Share of bits that were misread before error correction, from 0 to 0.5.
    #[must_use]
    pub fn misread_share(&self) -> f32 {
        self.misread_share
    }

    /// Times the photo was read before the content came out intact.
    #[must_use]
    pub fn rounds(&self) -> usize {
        self.rounds
    }
}

fn corner_pairs(area: &Quad) -> Corners {
    area.0.map(|corner| (corner.x, corner.y))
}

/// Everything found in one image.
#[derive(Debug, Clone, PartialEq, Default)]
#[must_use]
pub struct DecodedImage {
    codes: Vec<DecodedCode>,
    unreadable: Vec<UnreadableCode>,
}

/// A place where a code was located but could not be read.
#[derive(Debug, Clone, PartialEq)]
pub struct UnreadableCode {
    photo: usize,
    corners: Corners,
    error: QoolrError,
}

impl UnreadableCode {
    /// Number of the photo, counted from zero; only [`decode_burst`] reads more than one.
    #[must_use]
    pub fn photo(&self) -> usize {
        self.photo
    }

    /// Pixel positions of the corners in that photo.
    #[must_use]
    pub fn corners(&self) -> Corners {
        self.corners
    }

    /// The reason: [`QoolrError::Unreadable`] if the code is too damaged, or what is wrong
    /// with its content, such as [`QoolrError::Decompression`].
    #[must_use]
    pub fn error(&self) -> &QoolrError {
        &self.error
    }
}

impl DecodedImage {
    /// All codes that were read, in reading order.
    #[must_use]
    pub fn codes(&self) -> &[DecodedCode] {
        &self.codes
    }

    /// Consumes the result and returns the codes in reading order.
    #[must_use]
    pub fn into_codes(self) -> Vec<DecodedCode> {
        self.codes
    }

    /// Places where a code was located but could not be read.
    #[must_use]
    pub fn unreadable(&self) -> &[UnreadableCode] {
        &self.unreadable
    }
}

/// Finds a code in `photo` and recovers its message.
///
/// The code may be rotated, tilted, mirrored, inverted, partly covered or partly cut
/// off, and needs no margin. Size, colors and error correction are read from the code itself.
/// If there are several codes, any of them is returned.
///
/// # Arguments
///
/// * `photo` - The image, in any color format.
///
/// # Returns
///
/// The code with its message.
///
/// # Errors
///
/// Returns [`QoolrError::NotFound`] when no code is present and
/// [`QoolrError::Unreadable`] when one is present but too damaged. Codes with invalid or
/// oversized content return the matching error.
///
/// # Examples
///
/// Raw camera frames are wrapped with `image::GrayImage::from_raw(width, height, pixels)` or
/// `RgbImage::from_raw` first.
///
/// ```
/// use qoolr::{QoolrConfig, decode_image, encode_image};
///
/// let photo = encode_image("hello", &QoolrConfig::new())?;
/// assert_eq!(decode_image(&photo.into())?.message_text(), Some("hello"));
/// # Ok::<(), qoolr::QoolrError>(())
/// ```
pub fn decode_image(photo: &DynamicImage) -> QoolrResult<DecodedCode> {
    decode_first(photo, DecodeOptions::new())
}

/// Finds and reads one code like [`decode_image`], with a limit on the length of its message.
pub(crate) fn decode_first(
    photo: &DynamicImage,
    options: DecodeOptions,
) -> QoolrResult<DecodedCode> {
    read_single(&Search::new(photo, 0, options.with_max_codes(1)))
}

/// Reads the code in `image`, a drawing of nothing else with `square_pixels` per square and a
/// margin of `margin` around a code of this `size`.
///
/// Sharp edges in the squares look like many small codes at full size, which take long to rule
/// out, so this starts with a reduced copy.
pub(crate) fn read_drawing(
    image: &DynamicImage,
    square_pixels: u32,
    margin: u32,
    size: Size,
) -> QoolrResult<DecodedCode> {
    /// Fewest pixels per square that are left if the image is reduced.
    const MIN_PIXELS: u32 = 4;
    let mut search = Search::new(image, 0, DecodeOptions::new().with_max_codes(1));
    let halved = (square_pixels / MIN_PIXELS).max(1).ilog2() as usize;
    search.levels.drain(..halved.min(search.levels.len() - 1));
    let pixels = square_pixels as f32 / (1_u32 << halved) as f32;
    search.site = Some(Site::new(size, pixels, margin));
    read_single(&search)
}

/// The code that a `search` for only one finds.
fn read_single(search: &Search) -> QoolrResult<DecodedCode> {
    let mut found = search.run();
    read_together(&mut found, &search.options);
    if !found.decoded.is_empty() {
        return Ok(found.decoded.swap_remove(0));
    }
    Err(found.into_error())
}

/// Finds and reads every code in `photo`.
///
/// Codes may differ in size, colors, angle and distance. The result never depends on
/// the number of threads.
///
/// # Arguments
///
/// * `photo` - Image in any pixel format.
/// * `options` - Limits on the number of codes and the length of messages.
///
/// # Returns
///
/// The codes in reading order, and separately those that were found but not read.
///
/// # Examples
///
/// ```
/// use qoolr::{DecodeOptions, QoolrConfig, decode_all, encode_image};
///
/// let photo = encode_image(b"hello", &QoolrConfig::new())?;
/// let found = decode_all(&photo.into(), &DecodeOptions::new());
/// assert_eq!(found.codes().len(), 1);
/// # Ok::<(), qoolr::QoolrError>(())
/// ```
pub fn decode_all(photo: &DynamicImage, options: &DecodeOptions) -> DecodedImage {
    let mut found = Search::new(photo, 0, *options).run();
    read_together(&mut found, options);
    found.into_image()
}

/// Finds and reads every code in several photos of the same scene.
///
/// Photos in a burst, or neighboring frames of a video, blur and sample a code
/// differently each time. Codes that no photo shows well enough are recovered from all
/// photos together. The photos may be taken from different positions, and those that show
/// something else do no harm.
///
/// # Arguments
///
/// * `photos` - Images in any pixel format and of any size.
/// * `options` - Limits on the number of codes and the length of messages.
///
/// # Returns
///
/// Every code once, with the number of the photo its corners refer to. Codes are sorted
/// by photo and then in reading order.
///
/// # Examples
///
/// ```
/// use qoolr::{DecodeOptions, QoolrConfig, decode_burst, encode_image};
///
/// let photo = encode_image(b"hello", &QoolrConfig::new())?.into();
/// let found = decode_burst(&[photo], &DecodeOptions::new());
/// assert_eq!(found.codes()[0].message(), b"hello");
/// # Ok::<(), qoolr::QoolrError>(())
/// ```
pub fn decode_burst(photos: &[DynamicImage], options: &DecodeOptions) -> DecodedImage {
    let searches = photos
        .par_iter()
        .enumerate()
        .map(|(index, photo)| Search::new(photo, index, *options).run())
        .collect::<Vec<_>>();
    let mut found = Found::default();
    for search in searches {
        for code in search.decoded {
            found.add_code(code, options);
        }
        found.sightings.extend(search.sightings);
        found.located.extend(search.located);
        found.unusable.extend(search.unusable);
        found.unread.extend(search.unread);
    }
    read_together(&mut found, options);
    found.into_image()
}

/// Position of each area in reading order: rows from top to bottom, and each row from left
/// to right, also if the whole page is tilted.
fn reading_ranks(areas: &[Quad]) -> Vec<usize> {
    let slope = row_slope(&areas.iter().map(Quad::center).collect::<Vec<_>>());
    let mut items = areas
        .iter()
        .enumerate()
        .map(|(index, area)| {
            let turned = area
                .0
                .map(|corner| [corner.x + slope * corner.y, corner.y - slope * corner.x]);
            (
                index,
                [0, 1].map(|axis| core(turned.map(|corner| corner[axis]))),
            )
        })
        .collect::<Vec<_>>();
    arrange(&mut items, 1, false);
    let mut ranks = vec![0; areas.len()];
    for (rank, (index, _)) in items.into_iter().enumerate() {
        ranks[index] = rank;
    }
    ranks
}

/// Middle half of the range that `corners` span along one axis. Neighbors of different size
/// or height overlap there if they share a row, and the rows of a dense sheet do not.
fn core(corners: [f32; 4]) -> (f32, f32) {
    let low = corners.into_iter().fold(f32::INFINITY, f32::min);
    let high = corners.into_iter().fold(f32::NEG_INFINITY, f32::max);
    ((3.0 * low + high) / 4.0, (low + 3.0 * high) / 4.0)
}

/// Cuts `items` into rows (`axis` 1) or columns (`axis` 0) at all gaps between their cores,
/// and each of those along the other axis, until nothing is left to cut.
fn arrange(items: &mut [(usize, [(f32, f32); 2])], axis: usize, is_uncut: bool) {
    items.sort_by(|(_, a), (_, b)| a[axis].0.total_cmp(&b[axis].0));
    let mut start = 0;
    let mut end = f32::NEG_INFINITY;
    for index in 0..=items.len() {
        let next = items.get(index).map(|(_, cores)| cores[axis]);
        if index > start && next.is_none_or(|(low, _)| low > end) {
            let is_whole = index - start == items.len();
            if index - start > 1 && !(is_whole && is_uncut) {
                arrange(&mut items[start..index], 1 - axis, is_whole);
            }
            start = index;
        }
        end = end.max(next.map_or(end, |(_, high)| high));
    }
}

/// Slope of the rows if the `centers` form a regular sheet, or zero.
fn row_slope(centers: &[Point]) -> f32 {
    /// Steepest slope that still counts as a row.
    const STEEPEST: f32 = 0.5;
    /// Difference in slope among neighbors that perspective may cause.
    const TOLERANCE: f32 = 0.08;
    /// Fewest pairs of neighbors that show a pattern.
    const MIN_PAIRS: usize = 3;
    let slopes = centers
        .iter()
        .filter_map(|&center| {
            let to_right = centers
                .iter()
                .map(|other| other.minus(center))
                .filter(|offset| offset.x > 0.0 && offset.y.abs() <= STEEPEST * offset.x)
                .min_by(|a, b| a.length().total_cmp(&b.length()))?;
            Some(to_right.y / to_right.x)
        })
        .collect::<Vec<_>>();
    let middle = median(slopes.clone());
    let agreeing = slopes
        .iter()
        .filter(|&slope| (slope - middle).abs() <= TOLERANCE)
        .count();
    if agreeing >= MIN_PAIRS && 3 * agreeing >= 2 * slopes.len() {
        middle
    } else {
        0.0
    }
}

/// One pass over all scales of a photo.
struct Search<'a> {
    options: DecodeOptions,
    photo: usize,
    levels: Vec<Cow<'a, RgbImage>>,
    /// Where the only code is, if this is a drawing.
    site: Option<Site>,
}

/// Place of the code in a drawing, whose rows are level.
struct Site {
    /// Pixels between neighboring anchors.
    anchor_step: f32,
    corners: Quad,
}

impl Site {
    fn new(size: Size, square_pixels: f32, margin: u32) -> Self {
        let low = margin as f32 * square_pixels;
        let high = low + size.side() as f32 * square_pixels;
        let corners = [(low, low), (high, low), (high, high), (low, high)];
        Self {
            anchor_step: size.pitch.squares() as f32 * square_pixels,
            corners: Quad(corners.map(|(x, y)| Point::new(x, y))),
        }
    }

    /// True if `lattice`, found in an image `scale` times as large, has the steps of the code.
    fn suits(&self, lattice: &Lattice, scale: f32) -> bool {
        /// Largest deviation of a step, as a share of it.
        const TOLERANCE: f32 = 0.1;
        let step = self.anchor_step * scale;
        lattice.steps().into_iter().all(|offset| {
            let (short, long) = (offset.x.abs().min(offset.y.abs()), offset.length());
            short.max((long - step).abs()) <= TOLERANCE * step
        })
    }

    /// True if a code with these `corners` is the one in the drawing.
    fn is_at(&self, corners: &Quad) -> bool {
        let mut pairs = self.corners.0.iter().zip(corners.0);
        pairs.all(|(known, corner)| corner.minus(*known).length() < self.anchor_step / 2.0)
    }
}

/// Results in photo coordinates.
#[derive(Default)]
pub(crate) struct Found {
    pub(crate) decoded: Vec<DecodedCode>,
    /// Areas that look like a code, whether or not it was decoded, and their photos.
    located: Vec<(usize, Quad)>,
    /// Areas whose code was read, perhaps in another photo, and their photos.
    pub(crate) read: Vec<(usize, Quad)>,
    /// How the codes looked that were read on their own.
    pub(crate) sightings: Vec<Sighting>,
    /// Codes that could not be read on their own.
    pub(crate) unread: Vec<Unread>,
    /// Everything that was tried in vain.
    failures: Vec<Failure>,
    /// Codes that were read without errors but have unusable content.
    pub(crate) unusable: Vec<(ViewInfo, QoolrError)>,
}

impl Found {
    /// Adds a decoded code, unless another photo of the burst already gave it.
    pub(crate) fn add_code(&mut self, code: DecodedCode, options: &DecodeOptions) {
        let is_known = self
            .decoded
            .iter()
            .any(|other| other.photo() != code.photo() && other.message == code.message);
        if is_known || self.decoded.len() >= options.max_codes {
            self.read.push((code.view.photo, code.view.corners));
        } else {
            self.decoded.push(code);
        }
    }

    /// Areas of the decoded codes of a photo whose size is multiplied by `factor`.
    fn areas(&self, factor: f32) -> Vec<Quad> {
        let codes = self.decoded.iter();
        codes.map(|code| code.view.corners.scaled(factor)).collect()
    }

    /// Adds what came out of several lattices of one photo.
    fn add(&mut self, outcomes: Vec<Outcome>, options: &DecodeOptions) {
        for outcome in outcomes {
            self.located.extend(outcome.located);
            self.sightings.extend(outcome.sightings);
            self.failures.extend(outcome.failures);
            for unread in outcome.unread {
                self.add_unread(unread);
            }
            self.unusable.extend(outcome.unusable);
            for code in outcome.decoded {
                let center = code.view.corners.center();
                let mut others = self.decoded.iter();
                if !others.any(|other| other.view.corners.contains(center)) {
                    self.add_code(code, options);
                }
            }
        }
    }

    /// Adds a code that failed, unless a better view of the same place is known.
    fn add_unread(&mut self, unread: Unread) {
        let center = unread.view.corners.center();
        let known = self
            .unread
            .iter_mut()
            .find(|other| other.view.corners.contains(center));
        match known {
            Some(other) if other.nats >= unread.nats => {}
            Some(other) => *other = unread,
            None => self.unread.push(unread),
        }
    }

    /// Best explanation if nothing was decoded.
    fn into_error(self) -> QoolrError {
        let damage = (!self.located.is_empty()).then_some(QoolrError::Unreadable);
        let mut content = self.unusable.into_iter().map(|(_, error)| error);
        content.next().or(damage).unwrap_or(QoolrError::NotFound)
    }

    /// What is wrong with the code in `area` of a photo that could not be read.
    fn explain(&self, photo: usize, area: &Quad) -> QoolrError {
        self.unusable
            .iter()
            .find(|(view, _)| view.photo == photo && area.contains(view.corners.center()))
            .map_or(QoolrError::Unreadable, |(_, error)| error.clone())
    }

    fn into_image(mut self) -> DecodedImage {
        let mut unreadable: Vec<(usize, Quad)> = Vec::new();
        for (photo, area) in std::mem::take(&mut self.located) {
            // Coincidences in the data of a code look like larger codes around it.
            let is_known = self
                .decoded
                .iter()
                .map(|code| (code.view.photo, &code.view.corners))
                .chain(
                    self.read
                        .iter()
                        .chain(&unreadable)
                        .map(|(photo, area)| (*photo, area)),
                )
                .any(|(other, corners)| {
                    let is_overlap =
                        corners.contains(area.center()) || area.contains(corners.center());
                    other == photo && is_overlap
                });
            if !is_known {
                unreadable.push((photo, area));
            }
        }
        let unreadable = unreadable
            .iter()
            .map(|(photo, area)| UnreadableCode {
                photo: *photo,
                corners: corner_pairs(area),
                error: self.explain(*photo, area),
            })
            .collect();
        self.decoded.sort_by_key(DecodedCode::photo);
        let ranks = self
            .decoded
            .chunk_by(|a, b| a.photo() == b.photo())
            .flat_map(|codes| {
                let areas = codes.iter().map(|code| code.view.corners);
                reading_ranks(&areas.collect::<Vec<_>>())
            })
            .collect::<Vec<_>>();
        let mut codes = ranks.into_iter().zip(self.decoded).collect::<Vec<_>>();
        codes.sort_unstable_by_key(|(rank, code)| (code.view.photo, *rank));
        DecodedImage {
            codes: codes.into_iter().map(|(_, code)| code).collect(),
            unreadable,
        }
    }
}

/// What came out of one lattice.
#[derive(Default)]
struct Outcome {
    decoded: Vec<DecodedCode>,
    sightings: Vec<Sighting>,
    /// As in [`Found`].
    located: Vec<(usize, Quad)>,
    unread: Vec<Unread>,
    failures: Vec<Failure>,
    /// As in [`Found`].
    unusable: Vec<(ViewInfo, QoolrError)>,
}

impl Outcome {
    /// Adds an intact frame and what the photo showed of it.
    fn add(
        &mut self,
        reading: FrameReading,
        sighting: Sighting,
        view: ViewInfo,
        options: &DecodeOptions,
    ) {
        match DecodedCode::new(reading, view, options) {
            Ok(code) => {
                self.decoded.push(code);
                self.sightings.push(sighting);
            }
            Err(error) => self.unusable.push((view, error)),
        }
    }
}

/// A reading that failed, or may fail: its place in photo coordinates and the evidence for it.
#[derive(Debug, Clone, Copy)]
struct Failure {
    area: Quad,
    pilot_nats: f32,
    sign_nats: f32,
}

impl Failure {
    /// True if `other` would fail too, because it is at the same place and no evidence for it
    /// is stronger. Small codes inside a large failed one are worth a try, because the large
    /// one may be a coincidence.
    fn rules_out(&self, other: &Self) -> bool {
        let area = &other.area;
        let is_same_place = self.area.contains(area.center()) || area.contains(self.area.center());
        is_same_place
            && 2.0 * area.diagonal() > self.area.diagonal()
            && other.pilot_nats < self.pilot_nats + MIN_IMPROVEMENT
            && other.sign_nats < self.sign_nats + MIN_IMPROVEMENT
    }
}

/// The codes that a search is for, by the distance between their anchors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pitches {
    Regular,
    /// Those with only nine anchors.
    Compact,
}

/// The gray image a lattice was found in and the one it is read from.
#[derive(Clone, Copy)]
struct Views<'a> {
    /// Width and height of the gray image.
    size: (usize, usize),
    image: &'a RgbImage,
    /// Size of `image` relative to the gray image.
    zoom: f32,
    /// Size of the photo relative to `image`.
    to_photo: f32,
}

impl Views<'_> {
    /// Size of the gray image relative to the photo.
    fn to_gray(self) -> f32 {
        1.0 / (self.zoom * self.to_photo)
    }
}

impl<'a> Search<'a> {
    fn new(photo: &'a DynamicImage, index: usize, options: DecodeOptions) -> Self {
        Self {
            options,
            photo: index,
            levels: halvings(photo),
            site: None,
        }
    }

    /// False if `lattice` cannot be that of the drawing.
    fn is_possible(&self, lattice: &Lattice, views: Views) -> bool {
        let mut site = self.site.iter();
        site.all(|site| site.suits(lattice, views.to_gray()))
    }

    /// False if `located` is not where the drawing shows its code.
    fn is_expected(&self, located: &Located) -> bool {
        let mut site = self.site.iter();
        site.all(|site| site.is_at(&located.view.corners))
    }

    fn run(&self) -> Found {
        let mut found = Found::default();
        while self.search_levels(Growth::Steady, &mut found) {}
        let is_quick = self.options.is_quick;
        if !is_quick || found.decoded.is_empty() {
            while self.search_levels(Growth::Thorough, &mut found) {}
        }
        if !is_quick {
            self.search_harder(&mut found);
        }
        let Found {
            decoded, unread, ..
        } = &mut found;
        unread.retain(|unread| {
            let center = unread.view.corners.center();
            !decoded
                .iter()
                .any(|code| code.view.corners.contains(center))
        });
        found
    }

    /// Searches for codes that are damaged or hardly visible. Once another one was read, only
    /// those with gaps between their anchors, such as thin shapes, are worth the time.
    fn search_harder(&self, found: &mut Found) {
        while self.search_levels(Growth::Bridging, found) {}
        if found.decoded.is_empty() {
            while self.search_enlarged(found) {}
        }
        // In a drawing, codes at other places were never tried.
        let mut unread = found.unread.iter();
        let is_placed = unread.any(|unread| self.site.is_some() || unread.nats >= CERTAIN);
        if found.decoded.is_empty() && !is_placed {
            self.search_remains(found);
        }
    }

    /// Searches the photo at every resolution, smoothed if gaps are bridged. Returns true if there
    /// may be more codes.
    fn search_levels(&self, growth: Growth, found: &mut Found) -> bool {
        let is_smoothed = growth == Growth::Bridging;
        let mut doubtful = Vec::new();
        let mut scales = Vec::new();
        // Coarse levels are cheap and suit large codes, so they go first.
        for (index, level) in self.levels.iter().enumerate().rev() {
            // Read one level finer than the search level when there is one.
            let finer = index.saturating_sub(1);
            let views = Views {
                size: (level.width() as usize, level.height() as usize),
                image: &self.levels[finer],
                zoom: (1 << (index - finer)) as f32,
                to_photo: (1_u32 << finer) as f32,
            };
            if is_smoothed && views.size.0 * views.size.1 > MAX_SMOOTHED_PIXELS {
                break;
            }
            for scale in SCALES {
                if found.decoded.len() < self.options.max_codes {
                    let gray = luma(level);
                    let gray = if is_smoothed { smoothed(&gray) } else { gray };
                    let areas = found.areas(views.to_gray());
                    let mut crossings = find_crossings(&gray, scale, &areas);
                    // Reading needs the room.
                    drop(gray);
                    let [regular, compact] = scale.step_ranges();
                    let search = (regular, growth, Pitches::Regular);
                    doubtful.push((
                        self.search_steps(&mut crossings, views, search, found),
                        views,
                    ));
                    scales.push((crossings, views, compact));
                }
            }
        }
        // Compact codes are the rarest and take the most time to rule out.
        for (mut crossings, views, compact) in scales {
            let search = (compact, growth, Pitches::Compact);
            doubtful.push((
                self.search_steps(&mut crossings, views, search, found),
                views,
            ));
        }
        // A thorough search finds many lattices by chance, and those of codes are clear.
        let is_worthwhile = !self.options.is_quick && growth != Growth::Thorough;
        is_worthwhile && self.read_doubtful(doubtful, found)
    }

    /// Reads codes from lattices that did not clearly show one.
    ///
    /// These are expensive to interpret and mostly chance, so they come after everything else.
    /// Returns true if there was a code and there may be more, which are easier to find
    /// without it.
    fn read_doubtful(&self, doubtful: Vec<(Vec<Lattice>, Views)>, found: &mut Found) -> bool {
        let limit = self.options.max_codes;
        let before = found.decoded.len();
        for (lattices, views) in doubtful {
            if found.decoded.len() >= limit {
                break;
            }
            let areas = found.areas(views.to_gray());
            let leads = lattices.into_iter().filter_map(|mut lattice| {
                lattice.remove_inside(&areas);
                let glimpse = None;
                let is_worthwhile = lattice.is_credible() && self.is_possible(&lattice, views);
                is_worthwhile.then_some(Lead { lattice, glimpse })
            });
            self.read_leads(leads.collect(), views, found);
        }
        (before + 1..limit).contains(&found.decoded.len())
    }

    /// Searches an enlarged copy for codes whose squares are hardly larger than a pixel.
    /// Returns true if there may be more codes.
    fn search_enlarged(&self, found: &mut Found) -> bool {
        let gray = doubled(&luma(&self.levels[0]));
        let views = Views {
            size: (gray.width, gray.height),
            image: &self.levels[0],
            zoom: 0.5,
            to_photo: 1.0,
        };
        let growth = if gray.area() > MAX_SMOOTHED_PIXELS {
            Growth::Strict
        } else {
            Growth::Bridging
        };
        let mut crossings = find_crossings(&gray, SCALES[0], &found.areas(views.to_gray()));
        drop(gray);
        let [regular, compact] = SCALES[0].step_ranges();
        let searches = [(regular, Pitches::Regular), (compact, Pitches::Compact)];
        let doubtful = searches.map(|(steps, pitches)| {
            let search = (steps, growth, pitches);
            (
                self.search_steps(&mut crossings, views, search, found),
                views,
            )
        });
        self.read_doubtful(doubtful.into(), found)
    }

    /// Searches for a code of which so little is left that there is no clear lattice.
    fn search_remains(&self, found: &mut Found) {
        /// Most candidates that are read.
        const MAX_ATTEMPTS: usize = 3;
        let enlarged = enlarged(&self.levels[0]);
        let levels = self.levels.iter().enumerate().rev();
        let levels = levels.take_while(|&(index, level)| is_searchable(level, index == 0));
        let levels = levels.map(|(index, level)| {
            let finer = index.saturating_sub(1);
            let rescue = Rescue {
                image: level,
                finer: &self.levels[finer],
                zoom: (1 << (index - finer)) as f32,
                is_coarse: index > 0 && is_searchable(&self.levels[finer], false),
            };
            (rescue, finer)
        });
        let enlarged = enlarged.as_ref().map(|image| {
            let rescue = Rescue {
                image,
                finer: &self.levels[0],
                zoom: 0.5,
                is_coarse: false,
            };
            (rescue, 0)
        });
        let mut attempts = 0;
        let mut unclear = Vec::new();
        for (rescue, finer) in levels.chain(enlarged) {
            for candidate in rescue.candidates() {
                if !candidate.is_clear {
                    unclear.push((candidate, finer));
                    continue;
                }
                self.read_candidate(candidate, finer, found);
                attempts += 1;
                if !found.decoded.is_empty() || attempts == MAX_ATTEMPTS {
                    return;
                }
            }
        }
        unclear.sort_by(|(a, _), (b, _)| b.reading.score().total_cmp(&a.reading.score()));
        for (candidate, finer) in unclear.into_iter().take(MAX_ATTEMPTS - attempts) {
            self.read_candidate(candidate, finer, found);
            if !found.decoded.is_empty() {
                return;
            }
        }
    }

    /// Reads a code from the photo halved `finer` times.
    fn read_candidate(&self, candidate: Candidate, finer: usize, found: &mut Found) {
        /// Evidence, in nats, that makes a code worth reporting even if it is unreadable.
        const MIN_REPORTED: f32 = 28.0;
        let Candidate {
            reading,
            placement,
            mosaic,
            ..
        } = candidate;
        let score = reading.score();
        let to_photo = (1_u32 << finer) as f32;
        let located = self.located(placement, mosaic, to_photo, score);
        if !self.is_expected(&located) {
            return;
        }
        let view = located.view;
        let mut outcome = Outcome::default();
        match located.read(&self.levels[finer]) {
            Ok((frame, sighting)) => outcome.add(frame, sighting, view, &self.options),
            Err(unread) if score >= MIN_REPORTED => {
                outcome.located.push((self.photo, view.corners));
                outcome.unread.push(*unread);
            }
            Err(_) => {}
        }
        found.add(vec![outcome], &self.options);
    }

    /// Reads the codes that are easy to find among `crossings`, whose neighboring anchors are
    /// `steps` pixels apart. Returns the lattices that may show others.
    fn search_steps(
        &self,
        crossings: &mut Vec<Crossing>,
        views: Views,
        (steps, growth, pitches): ((f32, f32), Growth, Pitches),
        found: &mut Found,
    ) -> Vec<Lattice> {
        let limit = self.options.max_codes;
        while found.decoded.len() < limit {
            let before = found.decoded.len();
            // The rest is easier to tell apart without the codes that are already known, and
            // these free their region's quota for weaker crossings.
            let finished = found.areas(views.to_gray());
            crossings.retain(|crossing| {
                let mut areas = finished.iter();
                !areas.any(|area| area.contains(crossing.position))
            });
            let selected = select_crossings(crossings, steps.0, views.size, growth);
            let (lattices, outcomes) = find_lattices(&selected, steps, limit, growth, |lattice| {
                self.glance(lattice, views, pitches)
            });
            found.add(outcomes, &self.options);
            if found.decoded.len() == before {
                let mut leads = Vec::new();
                let mut doubtful = Vec::new();
                for (lattice, glimpse) in lattices {
                    if glimpse.is_some() {
                        leads.push(Lead { lattice, glimpse });
                    } else {
                        doubtful.push(lattice);
                    }
                }
                self.read_leads(leads, views, found);
                if found.decoded.len() == before {
                    return doubtful;
                }
            }
        }
        Vec::new()
    }

    /// Reads the `leads`, best first, until there is a new code.
    fn read_leads(&self, leads: Vec<Lead>, views: Views, found: &mut Found) {
        let before = found.decoded.len();
        // If one code is enough, the rest rarely matters.
        let batch_size = if self.options.max_codes == 1 {
            SINGLE_BATCH
        } else {
            usize::MAX
        };
        let mut leads = leads.into_iter();
        while found.decoded.len() == before && !leads.as_slice().is_empty() {
            let batch = leads.by_ref().take(batch_size).collect::<Vec<_>>();
            let outcomes = batch
                .into_par_iter()
                .map(|lead| self.read_lead(lead, views, &found.failures));
            let outcomes = outcomes.collect();
            found.add(outcomes, &self.options);
        }
    }

    /// The likeliest code of those that `lattice` may show completely.
    fn locate_whole(&self, lattice: &Lattice, views: Views) -> Option<Located> {
        let guesses = self
            .is_possible(lattice, views)
            .then(|| whole_codes(lattice));
        guesses
            .into_iter()
            .flatten()
            .filter_map(|guess| self.locate(lattice, &guess, views))
            .max_by(|a, b| a.nats.total_cmp(&b.nats))
    }

    /// Reads the code that `lattice` shows completely, if there is one and it is clear.
    fn glance(
        &self,
        lattice: &Lattice,
        views: Views,
        pitches: Pitches,
    ) -> Look<Outcome, Box<Glimpse>> {
        let located = self.locate_whole(lattice, views).or_else(|| {
            // Anchors of neighbors on a sheet can be in line, so that they form one lattice. The
            // neighbors of the likeliest code are found once it is out of the way.
            let parts = (pitches == Pitches::Compact).then(|| lattice.compact_parts());
            parts
                .into_iter()
                .flatten()
                .filter_map(|part| self.locate_whole(&part, views))
                .max_by(|a, b| a.nats.total_cmp(&b.nats))
        });
        let Some(located) = located else {
            return Look::Nothing;
        };
        let (view, size) = (located.view, located.format.size);
        match located.glance() {
            Ok((reading, sighting)) => {
                let mut result = Outcome::default();
                result.located.push((self.photo, view.corners));
                result.add(reading, sighting, view, &self.options);
                Look::Read {
                    area: view.corners.scaled(views.to_gray()),
                    size,
                    result,
                }
            }
            Err(glimpse) => Look::Unread(glimpse),
        }
    }

    /// Finds the exact place of a code, if `reading` is right.
    fn locate(&self, lattice: &Lattice, reading: &Reading, views: Views) -> Option<Located> {
        let placement = Placement::new(lattice, reading, views.image, views.zoom)?;
        let open = placement.mosaic(views.image, true);
        let nats = placement.evidence(&open);
        let least = if reading.format.size.is_compact() {
            MIN_COMPACT_EVIDENCE
        } else {
            MIN_EVIDENCE
        };
        if nats + reading.sign_nats.max(0.0) < least {
            return None;
        }
        let mosaic = if placement.is_complete() {
            open
        } else {
            placement.mosaic(views.image, false)
        };
        let located = self.located(placement, mosaic, views.to_photo, nats);
        self.is_expected(&located).then_some(located)
    }

    /// Describes a code whose squares have the colors in `mosaic`. The photo is `to_photo`
    /// times as large as the image it was found in.
    fn located(&self, placement: Placement, mosaic: Mosaic, to_photo: f32, nats: f32) -> Located {
        Located {
            view: ViewInfo {
                photo: self.photo,
                corners: placement.corners().scaled(to_photo),
                is_mirrored: placement.is_mirrored,
                is_negative: placement.is_negative,
            },
            format: placement.format,
            tables: FormatTables::shared(placement.format),
            placement,
            mosaic,
            nats,
        }
    }

    /// Reads every code that shares the lattice of `lead`, except where `failures` were better.
    fn read_lead(&self, mut lead: Lead, views: Views, failures: &[Failure]) -> Outcome {
        let mut outcome = Outcome::default();
        while let Some(area) = self.read_code(&mut lead, views, failures, &mut outcome) {
            // Failures take the longest, so there must be a success for each of them.
            let successes = outcome.decoded.len() + outcome.unusable.len();
            if outcome.unread.len() > successes.min(MAX_FAILURES)
                || outcome.decoded.len() >= self.options.max_codes
                || lead.lattice.remove_inside(&[area.scaled(views.to_gray())]) == 0
                || !lead.lattice.is_credible()
            {
                break;
            }
        }
        outcome
    }

    /// Tries the readings of the lattice of `lead` until one decodes, and adds the result to
    /// `outcome`.
    ///
    /// Returns the area of the code, whether or not it was decoded, or `None` if there is
    /// none.
    fn read_code(
        &self,
        lead: &mut Lead,
        views: Views,
        failures: &[Failure],
        outcome: &mut Outcome,
    ) -> Option<Quad> {
        let mut is_listed = false;
        let mut best: Option<Box<Unread>> = None;
        let mut glimpse = lead.glimpse.take();
        let lattice = &lead.lattice;
        let guesses = whole_codes(lattice);
        let others =
            std::iter::once_with(|| readings(lattice, views.size, (views.image, views.zoom)));
        let others = others
            .flatten()
            .filter(|reading| !guesses.iter().any(|guess| guess.is_same(reading)));
        for reading in guesses.iter().copied().chain(others) {
            // A glimpse is always one of the guesses, which come first and suit the anchors
            // equally well.
            let glimpse = glimpse.take().map(Sight::Glimpsed);
            let place = || {
                let located = self.locate(lattice, &reading, views);
                located.map(Box::new).map(Sight::Placed)
            };
            let Some(sight) = glimpse.or_else(place) else {
                continue;
            };
            let located = sight.located();
            let view = located.view;
            let attempt = Failure {
                area: view.corners,
                pilot_nats: located.nats,
                sign_nats: reading.sign_nats,
            };
            let mut failed = failures.iter().chain(&outcome.failures);
            if failed.any(|failure| failure.rules_out(&attempt)) {
                continue;
            }
            if !is_listed && located.nats >= MIN_EVIDENCE {
                outcome.located.push((self.photo, view.corners));
                is_listed = true;
            }
            match sight.read(views.image) {
                Ok((reading, sighting)) => {
                    outcome.add(reading, sighting, view, &self.options);
                    return Some(view.corners);
                }
                Err(unread) => {
                    outcome.failures.push(attempt);
                    if best.as_ref().is_none_or(|best| best.nats < unread.nats) {
                        best = Some(unread);
                    }
                }
            }
        }
        let area = best.as_ref().map(|unread| unread.view.corners);
        outcome.unread.extend(best.map(|unread| *unread));
        area
    }
}

/// A code whose place is certain.
struct Located {
    view: ViewInfo,
    /// As in [`Unread`].
    format: Format,
    tables: Arc<FormatTables>,
    placement: Placement,
    /// One sample per square, until they are looked at.
    mosaic: Mosaic,
    /// Evidence from the pilots.
    nats: f32,
}

impl Located {
    fn sighting(&self, evidence: Vec<f32>) -> Sighting {
        Sighting {
            photo: self.view.photo,
            format: self.format,
            evidence,
        }
    }

    /// Tries to read the code from a single sample of each square, which uses these up.
    /// Otherwise returns what was learned about it.
    ///
    /// Only if that fails, a second attempt looks for a logo and ignores what it hides.
    fn glance(mut self) -> Result<(FrameReading, Sighting), Box<Glimpse>> {
        let mut squares = self.glance_squares();
        let expected = self.tables.expected();
        let mut cover = None;
        let outcome = self.correct(squares.clone(), &expected).or_else(|learned| {
            cover = erase_cover(&mut squares, &expected, self.tables.side());
            if cover.is_none() {
                return Err(learned);
            }
            self.correct(squares, &expected)
        });
        match outcome {
            Ok((reading, evidence)) => Ok((reading, self.sighting(evidence))),
            Err(learned) => Err(Box::new(Glimpse {
                located: self,
                cover,
                learned,
            })),
        }
    }

    /// Corrects the errors of a single sample of each square, whose evidence is in `squares`.
    /// Returns the reading and the evidence for all code bits.
    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    fn correct(
        &self,
        mut squares: Vec<SoftBits>,
        expected: &[SoftBits],
    ) -> Result<(FrameReading, Vec<f32>), Learned> {
        let tables = &self.tables;
        discount(&mut squares, tables.side(), tables.bits(), Some(expected));
        let evidence = tables.gather(&squares);
        drop(squares);
        let formats = tables.likely_formats(&evidence);
        let format = formats[0];
        let code = tables.code(format);
        let mut decoder = LdpcDecoder::new(code);
        let mut priors = padding_prior(&evidence[..code.info_bits()]);
        priors.resize(evidence.len(), 0.0);
        decoder.set_channel(evidence.iter().zip(&priors).map(|(llr, prior)| llr + prior));
        drop(priors);
        // If the first iterations do not get close, more of them hardly ever do.
        let mut violations = (NEARLY_READ * code.checks() as f32) as usize;
        while !decoder.run(ITERATIONS_PER_ROUND) {
            let left = decoder.violations();
            if left >= violations {
                break;
            }
            violations = left;
        }
        match FrameReading::new(format, &decoder, &evidence, 1) {
            Some(reading) => Ok((reading, evidence)),
            None => Err(Learned {
                beliefs: decoder.beliefs().collect(),
                evidence,
                formats,
            }),
        }
    }

    /// Evidence for all square bits from a single sample of each square.
    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    fn glance_squares(&mut self) -> Vec<SoftBits> {
        let mosaic = std::mem::take(&mut self.mosaic);
        let (tables, colors) = (&self.tables, mosaic.colors());
        let side = tables.side();
        let mut visible = colors
            .iter()
            .map(|color| color[3] > 0.0)
            .collect::<Vec<_>>();
        hide_plain_areas(&mut visible, side, |row, column| {
            let [r, g, b, _] = colors[row * side + column];
            [r, g, b]
        });
        let sample = |square: usize| {
            if visible[square] {
                colors[square]
            } else {
                [0.0; 4]
            }
        };
        glance::evidence(side, sample, tables.known(), tables.bits())
    }

    /// Reads the code from `image` by all means, or returns what was learned about it.
    fn read(self, image: &RgbImage) -> Result<(FrameReading, Sighting), Box<Unread>> {
        self.glance().or_else(|glimpse| glimpse.read(image))
    }
}

/// A lattice that may show a code, and what a glance at the whole of it brought.
struct Lead {
    lattice: Lattice,
    glimpse: Option<Box<Glimpse>>,
}

/// A code whose place is known.
enum Sight {
    /// Not looked at any closer.
    Placed(Box<Located>),
    /// Already glanced at in vain.
    Glimpsed(Box<Glimpse>),
}

impl Sight {
    fn located(&self) -> &Located {
        match self {
            Self::Placed(located) => located,
            Self::Glimpsed(glimpse) => &glimpse.located,
        }
    }

    /// Reads the code from `image` by all means, or returns what was learned about it.
    fn read(self, image: &RgbImage) -> Result<(FrameReading, Sighting), Box<Unread>> {
        match self {
            Self::Placed(located) => located.read(image),
            Self::Glimpsed(glimpse) => glimpse.read(image),
        }
    }
}

/// What is known about a code after a glance that did not suffice.
struct Glimpse {
    /// The code, without its samples.
    located: Located,
    /// The logo, if one was found.
    cover: Option<Cover>,
    learned: Learned,
}

/// What an error correction that failed says about a code.
struct Learned {
    /// Evidence of the photo for every code bit.
    evidence: Vec<f32>,
    /// What the error correction made of it.
    beliefs: Vec<f32>,
    /// Formats that the evidence does not rule out, likeliest first.
    formats: Vec<Format>,
}

impl Glimpse {
    /// Reads the code from `image` by all means, or returns what was learned about it.
    fn read(self, image: &RgbImage) -> Result<(FrameReading, Sighting), Box<Unread>> {
        let Self {
            located,
            cover,
            learned,
        } = self;
        let tables = &located.tables;
        let field = Field::new(image, &located.placement, tables.side());
        let mut reader = Reader::new(vec![&field], located.format, tables);
        reader.equalizer.set_cover(cover.as_ref());
        reader.resume(learned);
        let reading = reader.read_repeatedly();
        let evidence = reader.into_evidence();
        match reading {
            Some(reading) => Ok((reading, located.sighting(evidence))),
            None => Err(Box::new(Unread {
                view: located.view,
                format: located.format,
                tables: located.tables,
                nats: located.nats,
                evidence,
                field,
            })),
        }
    }
}

/// An intact frame and how hard it was to read.
pub(crate) struct FrameReading {
    format: Format,
    package: QoolrResult<Package>,
    misread_share: f32,
    rounds: usize,
}

impl FrameReading {
    /// Returns `None` if `decoder` did not find an intact frame in the `evidence`.
    fn new(format: Format, decoder: &LdpcDecoder, evidence: &[f32], rounds: usize) -> Option<Self> {
        let package = Package::from_frame(&decoder.info())?;
        let (misread, bits) = evidence.iter().zip(decoder.beliefs()).fold(
            (0_usize, 0_usize),
            |(misread, bits), (&evidence, belief)| {
                let is_misread = (evidence > 0.0) != (belief > 0.0);
                (misread + usize::from(is_misread), bits + 1)
            },
        );
        Some(Self {
            format,
            package,
            misread_share: misread as f32 / bits as f32,
            rounds,
        })
    }
}

/// Whether more than any readable code's share of the parity `checks` is still violated
/// after some `rounds`.
fn is_hopeless(violations: usize, checks: usize, rounds: usize) -> bool {
    let (limit, allowance, decay) = HOPELESS;
    violations as f32 > checks as f32 * (limit + allowance * decay.powi(rounds as i32 - 1))
}

/// Alternates between reading the photos of one code and correcting errors until they
/// agree.
pub(crate) struct Reader<'a> {
    format: Format,
    /// False until the first reading if the code rate is still to be found.
    is_rate_known: bool,
    /// Formats that the first reading did not rule out, likeliest last.
    rivals: Vec<Format>,
    tables: &'a FormatTables,
    equalizer: Equalizer<'a>,
    /// True in the second attempt, which expects many wrong colors.
    is_skeptical: bool,
    decoder: LdpcDecoder<'a>,
    /// Evidence of the photos for every code bit.
    evidence: Vec<f32>,
    /// Best expectation for the bits of every square.
    beliefs: Option<Vec<SoftBits>>,
    /// What is known about them without the photos.
    expected: Vec<SoftBits>,
    rounds: usize,
    fewest_violations: usize,
    /// Last round that lowered the number of violated parity checks.
    last_progress: usize,
}

impl<'a> Reader<'a> {
    /// Prepares to read one code from all the `photos` that show it, best first. The
    /// first reading settles the code rate, unless it is known by then.
    pub(crate) fn new(photos: Vec<&'a Field>, format: Format, tables: &'a FormatTables) -> Self {
        let side = tables.side();
        let code = tables.code(format);
        Self {
            format,
            is_rate_known: false,
            rivals: Vec::new(),
            tables,
            equalizer: Equalizer::new(photos, side, format.bits, tables.known()),
            is_skeptical: false,
            decoder: LdpcDecoder::new(code),
            evidence: vec![0.0; code.code_bits()],
            beliefs: None,
            expected: tables.expected(),
            rounds: 0,
            fewest_violations: usize::MAX,
            last_progress: 0,
        }
    }

    /// Fixes the code rate.
    pub(crate) fn with_format(mut self, format: Format) -> Self {
        self.set_format(format);
        self
    }

    fn set_format(&mut self, format: Format) {
        self.format = format;
        self.is_rate_known = true;
        self.decoder = LdpcDecoder::new(self.tables.code(format));
    }

    /// The photos' evidence for every code bit, without any error correction.
    pub(crate) fn into_evidence(self) -> Vec<f32> {
        self.evidence
    }

    /// Reads the photos until the code is decoded or further rounds are pointless.
    ///
    /// If the colors contradict each other, a second attempt expects many wrong ones.
    pub(crate) fn read_repeatedly(&mut self) -> Option<FrameReading> {
        let mut reading = self.read_until_stuck(PATIENCE, 0);
        let likeliest = self.format;
        while let (None, Some(rival)) = (&reading, self.rivals.pop()) {
            self.start_over(rival, false);
            reading = self.read_until_stuck(PATIENCE, 0);
        }
        reading.or_else(|| {
            self.start_over(likeliest, true);
            self.read_until_stuck(SKEPTIC_PATIENCE, SKEPTIC_PATIENCE)
        })
    }

    /// Reads until there was no progress in `patience` rounds. Whether a reading is hopeless is
    /// decided after `trial_rounds`.
    fn read_until_stuck(&mut self, patience: usize, trial_rounds: usize) -> Option<FrameReading> {
        while self.rounds < MAX_ROUNDS && self.rounds < self.last_progress + patience {
            let reading = self.read();
            if reading.is_some() {
                return reading;
            }
            let code = self.tables.code(self.format);
            if self.rounds > trial_rounds
                && is_hopeless(self.decoder.violations(), code.checks(), self.rounds)
            {
                break;
            }
        }
        None
    }

    /// Forgets all readings. The next ones expect `format`, and many wrong colors if
    /// `is_skeptical`.
    fn start_over(&mut self, format: Format, is_skeptical: bool) {
        self.set_format(format);
        self.is_skeptical = is_skeptical;
        self.equalizer.start_over(is_skeptical);
        self.beliefs = None;
        self.expected = self.tables.expected();
        self.rounds = 0;
        self.fewest_violations = usize::MAX;
        self.last_progress = 0;
    }

    /// Reads the photos once more with the help of everything learned so far.
    fn read(&mut self) -> Option<FrameReading> {
        let (side, bits) = (self.tables.side(), self.format.bits);
        self.rounds += 1;
        let beliefs = self.beliefs.as_deref();
        let mut evidence = self.equalizer.evidence(&self.expected, beliefs);
        let cover = erase_cover(&mut evidence, &self.expected, side);
        self.equalizer.set_cover(cover.as_ref());
        let judges = (!self.is_skeptical).then_some(&self.expected[..]);
        discount(&mut evidence, side, bits, judges);
        self.evidence = self.tables.gather(&evidence);
        if !self.is_rate_known {
            self.settle_format(self.tables.likely_formats(&self.evidence));
        }
        let mut channel = self.evidence.clone();
        let info_bits = self.tables.code(self.format).info_bits();
        for (sum, padding) in channel
            .iter_mut()
            .zip(padding_prior(&self.evidence[..info_bits]))
        {
            *sum += padding;
        }
        let beliefs = self.beliefs.as_deref();
        let known = self.tables.known();
        if let Some(priors) = beliefs.and_then(|beliefs| surroundings(beliefs, known, side)) {
            for (sum, prior) in channel.iter_mut().zip(self.tables.gather(&priors)) {
                *sum += prior;
            }
        }
        self.decoder.set_channel(channel);
        self.decoder.run(ITERATIONS_PER_ROUND);
        let reading = FrameReading::new(self.format, &self.decoder, &self.evidence, self.rounds);
        if reading.is_some() {
            return reading;
        }
        let violations = self.decoder.violations();
        if violations < self.fewest_violations {
            self.fewest_violations = violations;
            self.last_progress = self.rounds;
        }
        let learned = self.decoder.beliefs().zip(&self.evidence);
        let beliefs = self.beliefs.get_or_insert_with(|| self.expected.clone());
        learn(self.tables, learned, beliefs, &mut self.expected);
        None
    }

    /// Fixes the code rate to the first of the `formats` and remembers the others.
    fn settle_format(&mut self, mut formats: Vec<Format>) {
        formats.reverse();
        self.set_format(formats.pop().expect("one format is always the likeliest"));
        self.rivals = formats;
    }

    /// Lets the first reading profit from what a [glance](Located::glance) at the only photo has
    /// `learned`.
    fn resume(
        &mut self,
        Learned {
            evidence,
            beliefs,
            formats,
        }: Learned,
    ) {
        self.settle_format(formats);
        let learned = beliefs.into_iter().zip(&evidence);
        let beliefs = self.beliefs.insert(self.expected.clone());
        learn(self.tables, learned, beliefs, &mut self.expected);
    }
}

/// Updates the `beliefs` about all square bits, and what is `expected` of them without the photo's
/// own evidence, from what is `learned`: the belief about every code bit and that evidence.
fn learn<'a>(
    tables: &FormatTables,
    learned: impl Iterator<Item = (f32, &'a f32)>,
    beliefs: &mut [SoftBits],
    expected: &mut [SoftBits],
) {
    for (slot, (belief, evidence)) in tables.slots().iter().zip(learned) {
        let (square, plane) = (slot.square(), slot.plane());
        beliefs[square][plane] = certainty(slot.turned(belief));
        expected[square][plane] = certainty(slot.turned(belief - evidence));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::QoolrConfig;
    use crate::encode::encode_in_format;
    use crate::hash::mix;
    use crate::layout::{Pitch, Size};
    use crate::sample::tests::clear_field;

    #[test]
    fn quick_searches_give_up_on_tiny_codes() {
        let code = crate::encode::encode_bytes(&MESSAGE, &QoolrConfig::new());
        let drawing = code.expect("the message is short");
        let image = drawing.drawing().with_square_pixels(4).to_image();
        let image = DynamicImage::from(image.expect("a small image"));
        let [thorough, quick] = [
            DecodeOptions::new(),
            DecodeOptions::new().with_quick_search(),
        ];
        let count = |photo: &DynamicImage, options| decode_all(photo, options).codes().len();
        assert_eq!(
            [&thorough, &quick].map(|options| count(&image, options)),
            [1, 1]
        );

        let side = image.width() * 3 / 10;
        let tiny = image.resize_exact(side, side, image::imageops::FilterType::Triangle);
        assert_eq!(
            [&thorough, &quick].map(|options| count(&tiny, options)),
            [1, 0]
        );
    }

    #[test]
    fn slow_progress_is_given_up_late() {
        assert!(!is_hopeless(500, 1000, 1));
        assert!(!is_hopeless(281, 1000, 5));
        assert!(!is_hopeless(76, 1000, 32));
        assert!(is_hopeless(400, 1000, 5));
        assert!(is_hopeless(130, 1000, 20));
    }

    const FORMAT: Format = Format {
        size: Size::regular(5),
        bits: 3,
        info_columns: 16,
    };
    const MESSAGE: [u8; 300] = [7; 300];

    /// A sharp view of a code with [`MESSAGE`] in which `share` of the squares, in percent,
    /// have a random color.
    fn scrambled_field(tables: &FormatTables, share: u64) -> Field {
        let config = QoolrConfig::new();
        let package = crate::encode::pack(&MESSAGE, false);
        let code = encode_in_format(package, FORMAT, tables, &config);
        let colors = code.palette().colors();
        clear_field(tables.side(), |row, column| {
            let random = mix(&[row as u64, column as u64]);
            let color = if random % 100 < share {
                colors[(random % colors.len() as u64) as usize]
            } else {
                let color = code.square_color(row, column);
                color.expect("the code has no shape")
            };
            color.map(|channel| f32::from(channel) / 255.0)
        })
    }

    /// A format that the anchors of [`FORMAT`] do not rule out.
    fn other_format() -> Format {
        let mut others = FORMAT.alternatives().filter(|&format| format != FORMAT);
        others.next().expect("anchors tell only a few rates apart")
    }

    fn assert_is_message(reading: Option<FrameReading>) {
        let reading = reading.expect("the code is readable");
        assert_eq!(reading.format, FORMAT);
        let package = reading.package.expect("the content type is known");
        assert_eq!(package.stream, MESSAGE);
    }

    #[test]
    fn clear_codes_need_one_round() {
        let tables = FormatTables::shared(FORMAT);
        let field = scrambled_field(&tables, 0);
        let mut reader = Reader::new(vec![&field], FORMAT, &tables);
        assert_is_message(reader.read_until_stuck(1, 0));
        assert_eq!(reader.rounds, 1);
    }

    /// A photo of a code with [`MESSAGE`] in which every third square outside
    /// the anchors has a random color.
    fn scrambled_photo() -> DynamicImage {
        const PIXELS: u32 = 3;
        let config = QoolrConfig::new().with_compression(false);
        let code = crate::encode::encode_bytes(&MESSAGE, &config).expect("the message is short");
        let drawing = code.drawing().with_square_pixels(PIXELS);
        let mut image: RgbImage = drawing.to_image().expect("the image is small");
        let size = image.width();
        for (x, y, pixel) in image.enumerate_pixels_mut() {
            let square = |pixel: u32| (pixel / PIXELS) as usize - 1;
            let is_inside = |pixel: u32| (PIXELS..size - PIXELS).contains(&pixel);
            if !is_inside(x) || !is_inside(y) || Pitch::REGULAR.is_anchor(square(y), square(x)) {
                continue;
            }
            let random = mix(&[square(x) as u64, square(y) as u64]);
            if random.is_multiple_of(3) {
                pixel.0 = [8, 9, 10].map(|bit| (random >> bit & 1) as u8 * 255);
            }
        }
        image.into()
    }

    /// Calls `check` with a search for `max_codes` in the scrambled photo, and the lattice of
    /// its code.
    fn with_lattice(max_codes: usize, check: impl Fn(&Search, Lattice, Views)) {
        let photo = scrambled_photo();
        let options = DecodeOptions::new().with_max_codes(max_codes);
        let search = Search::new(&photo, 0, options);
        let image = &search.levels[0];
        let gray = luma(image);
        let views = Views {
            size: (gray.width, gray.height),
            image,
            zoom: 1.0,
            to_photo: 1.0,
        };
        let mut lattices = crate::detect::lattices_in(&gray, SCALES[0]).into_iter();
        check(&search, lattices.next().expect("a lattice"), views);
    }

    #[test]
    fn drawings_show_one_code_at_one_place() {
        // The scrambled photo has three pixels per square and a margin of one.
        const SIDE: usize = 58;
        with_lattice(1, |search, lattice, views| {
            let guess = &whole_codes(&lattice)[0];
            let located = search.locate(&lattice, guess, views).expect("a code");
            let size = Size::from_side(SIDE).expect("a supported size");
            assert_eq!(located.format.size, size);
            for (pixels, margin, suits, is_there) in [
                (3.0, 1, true, true),
                (3.0, 0, true, true),
                (3.0, 10, true, false),
                (3.6, 1, false, false),
                (1.5, 1, false, false),
            ] {
                let site = Site::new(size, pixels, margin);
                assert_eq!(site.suits(&lattice, 1.0), suits, "{pixels}");
                assert_eq!(
                    site.is_at(&located.view.corners),
                    is_there,
                    "{pixels} {margin}"
                );
            }
        });
    }

    #[test]
    fn a_vain_glance_helps_the_full_reading() {
        with_lattice(1, |search, lattice, views| {
            let Look::Unread(glimpse) = search.glance(&lattice, views, Pitches::Regular) else {
                panic!("the code is found, but not easy to read");
            };
            let area = glimpse.located.view.corners;
            let mut lead = Lead {
                lattice,
                glimpse: Some(glimpse),
            };
            let mut outcome = Outcome::default();
            let read = search.read_code(&mut lead, views, &[], &mut outcome);
            assert_eq!(read, Some(area));
            assert!(lead.glimpse.is_none());
            assert_eq!(outcome.decoded[0].message(), MESSAGE);
        });
    }

    #[test]
    fn late_successes_ask_for_another_search() {
        for (max_codes, may_be_more) in [(1, false), (2, true)] {
            with_lattice(max_codes, |search, lattice, views| {
                let doubtful = || vec![(vec![lattice.clone()], views)];
                let mut found = Found::default();
                assert_eq!(search.read_doubtful(doubtful(), &mut found), may_be_more);
                assert_eq!(found.decoded.len(), 1);
                assert!(!search.read_doubtful(doubtful(), &mut found));
                assert_eq!(found.decoded.len(), 1);
            });
        }
    }

    #[test]
    fn resuming_equals_a_first_round() {
        let tables = FormatTables::shared(FORMAT);
        let field = scrambled_field(&tables, 40);
        let mut first = Reader::new(vec![&field], FORMAT, &tables);
        assert!(first.read().is_none());

        let mut second = Reader::new(vec![&field], FORMAT, &tables);
        let beliefs = first.decoder.beliefs().collect();
        second.resume(Learned {
            evidence: first.evidence.clone(),
            beliefs,
            formats: vec![FORMAT, other_format()],
        });
        assert_eq!(second.format, FORMAT);
        assert_eq!(second.rivals, [other_format()]);
        assert_eq!(second.beliefs, first.beliefs);
        assert_eq!(second.expected, first.expected);
        assert_is_message(second.read_until_stuck(PATIENCE, 0));
    }

    #[test]
    fn many_wrong_colors_need_a_skeptical_attempt() {
        let tables = FormatTables::shared(FORMAT);
        let field = scrambled_field(&tables, 56);
        let mut reader = Reader::new(vec![&field], FORMAT, &tables);
        assert!(reader.read_until_stuck(PATIENCE, 0).is_none());

        let mut reader = Reader::new(vec![&field], FORMAT, &tables);
        assert_is_message(reader.read_repeatedly());
        assert!(reader.is_skeptical);
    }

    #[test]
    fn rival_rates_are_tried_after_the_likeliest() {
        let tables = FormatTables::shared(FORMAT);
        let field = scrambled_field(&tables, 0);
        let wrong = other_format();
        let mut reader = Reader::new(vec![&field], wrong, &tables).with_format(wrong);
        reader.rivals = vec![FORMAT];
        assert_is_message(reader.read_repeatedly());
        assert!(!reader.is_skeptical);
    }

    #[test]
    fn starting_over_forgets_all_readings() {
        let tables = FormatTables::shared(FORMAT);
        let field = scrambled_field(&tables, 60);
        let mut reader = Reader::new(vec![&field], FORMAT, &tables).with_format(FORMAT);
        let expected = reader.expected.clone();
        assert!(reader.read().is_none());
        assert!(reader.expected != expected);

        let other = other_format();
        reader.start_over(other, true);
        assert_eq!((reader.rounds, reader.last_progress), (0, 0));
        assert_eq!((reader.format, reader.is_skeptical), (other, true));
        assert!(reader.beliefs.is_none());
        assert_eq!(reader.expected, expected);
    }

    /// Ranks of a grid of areas turned by `angle` radians, listed row by row.
    fn sheet_ranks(columns: usize, rows: usize, angle: f32) -> Vec<usize> {
        let (sin, cos) = angle.sin_cos();
        let areas = (0..columns * rows)
            .map(|index| {
                let (x, y) = ((index % columns) as f32, (index / columns) as f32);
                Quad(
                    [(0.0, 0.0), (0.8, 0.0), (0.8, 0.8), (0.0, 0.8)].map(|(dx, dy)| {
                        let (x, y) = (100.0 * (x + dx), 100.0 * (y + dy));
                        Point::new(x * cos - y * sin, x * sin + y * cos)
                    }),
                )
            })
            .collect::<Vec<_>>();
        reading_ranks(&areas)
    }

    #[test]
    fn failures_rule_out_weaker_readings_of_the_same_place() {
        let square = |left: f32, size: f32| {
            let corners = [(0.0, 0.0), (size, 0.0), (size, size), (0.0, size)];
            Quad(corners.map(|(x, y)| Point::new(left + x, y)))
        };
        let attempt = |area: Quad, pilot_nats: f32, sign_nats: f32| Failure {
            area,
            pilot_nats,
            sign_nats,
        };
        let failure = attempt(square(0.0, 100.0), 80.0, 5.0);
        assert!(failure.rules_out(&attempt(square(3.0, 100.0), 82.0, 5.0)));
        assert!(failure.rules_out(&attempt(square(0.0, 160.0), 60.0, 5.0)));
        assert!(!failure.rules_out(&attempt(square(3.0, 100.0), 90.0, 5.0)));
        assert!(!failure.rules_out(&attempt(square(3.0, 100.0), 60.0, 12.0)));
        assert!(!failure.rules_out(&attempt(square(20.0, 40.0), 60.0, 5.0)));
        assert!(!failure.rules_out(&attempt(square(200.0, 100.0), 60.0, 5.0)));
    }

    #[test]
    fn rows_may_mix_sizes_and_heights() {
        let square = |x: f32, y: f32, side: f32| {
            Quad(
                [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]
                    .map(|(dx, dy)| Point::new(x + side * dx, y + side * dy)),
            )
        };
        let row = [
            square(1006.0, 76.0, 348.0),
            square(64.0, 84.0, 232.0),
            square(425.0, 65.0, 470.0),
        ];
        assert_eq!(reading_ranks(&row), [2, 0, 1]);
        // A stack of small codes next to a large one.
        let stack = [
            square(500.0, 210.0, 80.0),
            square(500.0, 320.0, 80.0),
            square(0.0, 0.0, 600.0),
            square(650.0, 300.0, 80.0),
        ];
        assert_eq!(reading_ranks(&stack[..2]), [0, 1]);
        assert_eq!(reading_ranks(&stack[1..]), [1, 0, 2]);
        assert!(reading_ranks(&[]).is_empty());
    }

    #[test]
    fn tilted_sheets_are_read_row_by_row() {
        for (columns, rows) in [(1, 4), (3, 2), (6, 4), (9, 2)] {
            for angle in [-0.2, -0.05, 0.0, 0.1, 0.25] {
                let expected = (0..columns * rows).collect::<Vec<_>>();
                assert_eq!(
                    sheet_ranks(columns, rows, angle),
                    expected,
                    "{columns} by {rows} at {angle}"
                );
            }
        }
        // Turned by a quarter, columns become rows.
        assert_eq!(
            sheet_ranks(3, 2, std::f32::consts::FRAC_PI_2),
            [1, 3, 5, 0, 2, 4]
        );
    }

    #[test]
    fn unusable_content_is_told_from_damage() {
        let mut package = crate::encode::pack(&[u8::MAX; 200], false);
        package.content_type.codec = crate::codec::Codec::Blocks;
        let config = QoolrConfig::new();
        let code = crate::encode::encode_package(package, &config).expect("it fits");
        let photo = code.drawing().to_image().expect("drawable").into();
        assert_eq!(decode_image(&photo).err(), Some(QoolrError::Decompression));
        let found = decode_all(&photo, &DecodeOptions::new());
        assert!(found.codes().is_empty());
        let errors = found.unreadable().iter().map(UnreadableCode::error);
        assert_eq!(errors.collect::<Vec<_>>(), [&QoolrError::Decompression]);
    }
}
