//! Lists symbols that are too damaged, too steep or too tiny for a clear lattice of anchors.
//!
//! The module grid and small groups of crossings suggest where modules may lie. All anchors and
//! pilots together then decide which of them form a symbol, and what is left of the grid tells
//! precisely where its modules are.

use std::cmp::Reverse;

use crate::parallel::prelude::*;
use image::RgbImage;
use image::imageops::{FilterType, resize};

use crate::detect::{SCALES, find_crossings, select_crossings};
use crate::evidence::Mosaic;
use crate::grid::{Anchorage, Windows};
use crate::layout::Pitch;
use crate::locate::{Placement, Reading, readings_on};
use crate::pose::find_poses;
use crate::pyramid::luma;

/// Pixels of the largest copy of a photo that is searched for groups of crossings.
const MAX_PIXELS: usize = 1 << 19;
/// The same for the original photo if only its module grid is looked at.
const MAX_GRID_PIXELS: usize = 1 << 20;

/// A copy of a photo to look for symbols in, and how.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Rescue<'a> {
    pub(crate) image: &'a RgbImage,
    /// The copy to read symbols from.
    pub(crate) finer: &'a RgbImage,
    /// Size of `finer` relative to `image`.
    pub(crate) zoom: f32,
    /// Whether a finer copy will be searched too.
    pub(crate) is_coarse: bool,
}

/// A symbol that may be in a photo.
pub(crate) struct Candidate {
    pub(crate) reading: Reading,
    pub(crate) placement: Placement,
    /// The colors of its modules.
    pub(crate) mosaic: Mosaic,
    /// Whether this is so likely and its place so precise that finer copies need no look.
    pub(crate) is_clear: bool,
}

/// Whether [`Rescue::candidates`] can afford to look at an image, which may be the
/// original photo.
pub(crate) fn is_searchable(image: &RgbImage, is_original: bool) -> bool {
    let limit = if is_original {
        MAX_GRID_PIXELS
    } else {
        MAX_PIXELS
    };
    (1..=limit).contains(&pixels(image))
}

fn pixels(image: &RgbImage) -> usize {
    image.width() as usize * image.height() as usize
}

/// Twice as large copy of a photo, in which the grid of tiny modules can be seen, or `None` if
/// it would be too large or empty.
pub(crate) fn enlarged(photo: &RgbImage) -> Option<RgbImage> {
    (1..=MAX_PIXELS / 4).contains(&pixels(photo)).then(|| {
        let (width, height) = (2 * photo.width(), 2 * photo.height());
        resize(photo, width, height, FilterType::CatmullRom)
    })
}

impl Rescue<'_> {
    /// Lists the most plausible symbols, best first.
    pub(crate) fn candidates(self) -> Vec<Candidate> {
        /// Most candidates.
        const LIMIT: usize = 3;
        /// Least evidence, in nats.
        const MIN_SCORE: f32 = 14.0;
        let windows = Windows::new(self.image);
        let anchorages = self.anchorages(&windows);
        let mut readings = anchorages
            .par_iter()
            .flat_map_iter(|anchorage| {
                let readings = readings_on(anchorage, self.finer, self.zoom).into_iter();
                readings.map(move |reading| (reading, anchorage))
            })
            .filter(|(reading, _)| reading.score() >= MIN_SCORE)
            .collect::<Vec<_>>();
        readings.sort_by(|a, b| b.0.score().total_cmp(&a.0.score()));
        readings.truncate(LIMIT);
        readings
            .into_par_iter()
            .filter_map(|(reading, anchorage)| self.placed(&reading, anchorage, &windows))
            .collect()
    }

    /// Lattices that may belong to a symbol.
    fn anchorages(self, windows: &Windows) -> Vec<Anchorage> {
        /// Lattices whose anchors are looked at closely, enough for some of every pitch.
        const LIMIT: usize = 24;
        /// Fewest windows of a grid in an image that is too large for a full search.
        const MIN_WINDOWS: usize = 40;
        /// Smallest module, in pixels, that a finer copy does not show better.
        const LEAST_MODULE: f32 = 1.2;
        if pixels(self.image) > MAX_PIXELS {
            return windows.anchorages(MIN_WINDOWS, self.image);
        }
        let mut anchorages = windows.anchorages(1, self.image);
        let gray = luma(self.image);
        let least_module = if self.is_coarse { LEAST_MODULE } else { 0.0 };
        for scale in SCALES {
            let crossings = find_crossings(&gray, scale, &[]);
            let crossings = select_crossings(
                &crossings,
                scale.step_ranges()[0].0,
                (gray.width, gray.height),
            );
            anchorages.extend(find_poses(
                &crossings,
                scale,
                least_module,
                (self.image, windows),
            ));
        }
        anchorages.sort_by_cached_key(|anchorage| Reverse(anchorage.evidence() as i32));
        anchorages.truncate(LIMIT);
        anchorages
    }

    /// Finds the exact place of a symbol, or returns `None` if there are none of its pilots.
    fn placed(
        self,
        reading: &Reading,
        anchorage: &Anchorage,
        windows: &Windows,
    ) -> Option<Candidate> {
        /// Evidence, in nats, from which on a symbol is clear.
        const CLEAR: f32 = 50.0;
        /// Least evidence from the pilots, in nats, for each tile beyond the smallest symbol,
        /// whose pilots may all be covered, and the most that is needed.
        const LEAST: (f32, f32) = (0.2, 60.0);
        let variants = [false, true].map(|is_loose| {
            let mut anchorage = anchorage.clone();
            let is_clear = anchorage.polish(reading, (self.image, windows), is_loose);
            let placement = Placement::on(&anchorage, reading, self.zoom);
            let mosaic = placement.mosaic(self.finer, false);
            let nats = placement.evidence(&mosaic);
            let candidate = Candidate {
                is_clear: is_clear && reading.score() >= CLEAR,
                reading: *reading,
                placement,
                mosaic,
            };
            (nats, candidate)
        });
        let [strict, loose] = variants;
        let (nats, candidate) = if loose.0 > strict.0 { loose } else { strict };
        let smallest = Pitch::REGULAR.tiles().start().pow(2);
        let tiles = (reading.format.size.tiles.pow(2) - smallest) as f32;
        (nats >= (LEAST.0 * tiles).min(LEAST.1)).then_some(candidate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::QoolrConfig;
    use crate::encode::encode_bytes;
    use crate::hash::mix;

    /// Pixels per module.
    const MODULE: u32 = 3;

    /// A symbol of which almost every other module shows a random color.
    fn damaged() -> RgbImage {
        let config = QoolrConfig::new().with_side_modules(58);
        let symbol = encode_bytes(b"found by its grid", &config).expect("fits");
        let drawing = symbol.drawing().with_module_pixels(MODULE);
        let mut image = drawing.to_image().expect("drawable");
        for (x, y, pixel) in image.enumerate_pixels_mut() {
            let bits = mix(&[u64::from(x / MODULE), u64::from(y / MODULE)]);
            if bits % 100 < 45 {
                pixel.0 = [8, 9, 10].map(|bit| if bits >> bit & 1 == 1 { 255 } else { 0 });
            }
        }
        image::imageops::blur(&image, 0.8)
    }

    #[test]
    fn half_destroyed_symbols_are_located() {
        let image = damaged();
        let rescue = Rescue {
            image: &image,
            finer: &image,
            zoom: 1.0,
            is_coarse: false,
        };
        let candidates = rescue.candidates();
        let best = candidates.first().expect("a symbol");
        assert_eq!(best.reading.format.size.tiles, 3);
        let margin = (image.width() - MODULE * 58) as f32 / 2.0;
        let corner = best.placement.pixel(crate::geometry::Point::new(0.0, 0.0));
        assert!(
            (corner.x - margin).abs() < 2.0 && (corner.y - margin).abs() < 2.0,
            "{corner:?}"
        );
    }

    #[test]
    fn plain_images_show_no_symbol() {
        let image = RgbImage::from_pixel(200, 200, image::Rgb([90, 120, 30]));
        let rescue = Rescue {
            image: &image,
            finer: &image,
            zoom: 1.0,
            is_coarse: false,
        };
        assert!(rescue.candidates().is_empty());
    }

    #[test]
    fn only_small_photos_are_enlarged() {
        assert_eq!(
            enlarged(&RgbImage::new(300, 200)).map(|image| image.dimensions()),
            Some((600, 400))
        );
        assert!(enlarged(&RgbImage::new(500, 400)).is_none());
        assert!(enlarged(&RgbImage::new(0, 0)).is_none());
        assert!(!is_searchable(&RgbImage::new(0, 0), true));
        assert!(is_searchable(&RgbImage::new(1000, 1000), true));
        assert!(!is_searchable(&RgbImage::new(1000, 1000), false));
    }

    #[test]
    fn images_smaller_than_a_module_are_harmless() {
        for size in [(1, 1), (1, 300), (300, 2), (17, 40)] {
            let image = RgbImage::from_fn(size.0, size.1, |x, y| image::Rgb([(x ^ y) as u8; 3]));
            let rescue = Rescue {
                image: &image,
                finer: &image,
                zoom: 1.0,
                is_coarse: false,
            };
            assert!(rescue.candidates().is_empty(), "{size:?}");
        }
    }
}
