//! Reads symbols from several views that are too poor to be read alone.
//!
//! Views of the same symbol, in one photo or in many, are refined and decoded as one.

use std::sync::Arc;

use crate::parallel::prelude::*;

use crate::decode::{DecodeOptions, DecodedSymbol, Found, Reader, ViewInfo};
use crate::geometry::Quad;
use crate::layout::Format;
use crate::sample::Field;
use crate::tables::FormatTables;

/// Views of one symbol that are combined; more add time but little accuracy.
const MAX_VIEWS: usize = 8;
/// Agreement of two views, relative to undamaged views of the same symbol.
const MIN_VIEW_AGREEMENT: f32 = 0.3;
/// Standard deviations by which a match must exceed chance.
const MIN_DEVIATIONS: f32 = 6.0;

/// A symbol that was located but could not be decoded.
#[derive(Debug)]
pub(crate) struct Unread {
    pub(crate) view: ViewInfo,
    /// Its format, except that the code rate is only one of those with the same anchors.
    pub(crate) format: Format,
    pub(crate) tables: Arc<FormatTables>,
    /// Proof from the pilots that the symbol is there.
    pub(crate) nats: f32,
    /// Log-likelihood ratios of all code bits.
    pub(crate) evidence: Vec<f32>,
    pub(crate) field: Field,
}

impl Unread {
    fn place(&self) -> (usize, Quad) {
        (self.view.photo, self.view.corners)
    }

    /// True if `sighting` shows this symbol in another photo.
    fn matches(&self, sighting: &Sighting) -> bool {
        self.view.photo != sighting.photo
            && self.format == sighting.format
            && is_same_symbol(&self.evidence, &sighting.evidence)
    }
}

/// What one photo showed of a symbol that was read.
#[derive(Debug)]
pub(crate) struct Sighting {
    pub(crate) photo: usize,
    /// As in [`Unread`].
    pub(crate) format: Format,
    /// Log-likelihood ratios of all code bits.
    pub(crate) evidence: Vec<f32>,
}

/// One undecoded symbol with all its views, best first.
#[derive(Debug)]
struct Word {
    views: Vec<Unread>,
    /// Photo and area of all views, including those left out of `views`.
    places: Vec<(usize, Quad)>,
    /// Sum of the evidence of all views.
    evidence: Vec<f32>,
    /// The format that fits this evidence best.
    format: Format,
}

impl Word {
    fn new(unread: Unread) -> Self {
        Self {
            evidence: unread.evidence.clone(),
            format: unread.tables.likeliest_format(&unread.evidence),
            places: vec![unread.place()],
            views: vec![unread],
        }
    }

    fn reader(&self) -> Reader<'_> {
        let photos = self.views.iter().map(|unread| &unread.field);
        Reader::new(photos.collect(), self.format, &self.views[0].tables).with_format(self.format)
    }

    /// True if `unread` shows this symbol from another angle.
    fn matches(&self, unread: &Unread) -> bool {
        self.views[0].format == unread.format && is_same_symbol(&self.evidence, &unread.evidence)
    }

    fn add(&mut self, unread: Unread) {
        self.places.push(unread.place());
        if self.views.len() == MAX_VIEWS {
            return;
        }
        for (sum, value) in self.evidence.iter_mut().zip(&unread.evidence) {
            *sum += value;
        }
        self.format = unread.tables.likeliest_format(&self.evidence);
        self.views.push(unread);
    }
}

/// True if two photos' evidence for all code bits comes from the same symbol.
fn is_same_symbol(first: &[f32], second: &[f32]) -> bool {
    let pairs = first.iter().zip(second);
    let agreement = Agreement::of(pairs.map(|(a, b)| (0.5 * a).tanh() * (0.5 * b).tanh()));
    agreement.relative() > MIN_VIEW_AGREEMENT && agreement.deviations() > MIN_DEVIATIONS
}

/// Decides whether products of beliefs are positive more often than by chance.
#[derive(Debug, Clone, Copy, Default)]
struct Agreement {
    sum: f32,
    possible: f32,
    square: f32,
}

impl Agreement {
    fn of(products: impl Iterator<Item = f32>) -> Self {
        products.fold(Self::default(), |total, product| Self {
            sum: total.sum + product,
            possible: total.possible + product.abs(),
            square: total.square + product * product,
        })
    }

    /// From -1 to 1; zero for unrelated beliefs.
    fn relative(&self) -> f32 {
        self.sum / self.possible.max(f32::MIN_POSITIVE)
    }

    fn deviations(&self) -> f32 {
        self.sum / self.square.max(f32::MIN_POSITIVE).sqrt()
    }
}

/// Decodes the unread symbols of `found` that have several views, and adds them to the results.
pub(crate) fn read_together(found: &mut Found, options: &DecodeOptions) {
    if found.unread.is_empty() || found.decoded.len() >= options.max_symbols() {
        return;
    }
    let sightings = std::mem::take(&mut found.sightings);
    let (known, mut unread): (Vec<_>, Vec<_>) = std::mem::take(&mut found.unread)
        .into_par_iter()
        .partition(|unread| sightings.iter().any(|sighting| unread.matches(sighting)));
    found.read.extend(known.iter().map(Unread::place));
    unread.sort_by(|a, b| b.nats.total_cmp(&a.nats));
    let mut words: Vec<Word> = Vec::new();
    for unread in unread {
        match words.iter_mut().find(|word| word.matches(&unread)) {
            Some(word) => word.add(unread),
            None => words.push(Word::new(unread)),
        }
    }

    let readings = words
        .into_par_iter()
        .filter(|word| word.views.len() > 1)
        .filter_map(|word| {
            let reading = word.reader().read_repeatedly()?;
            Some((word, reading))
        })
        .collect::<Vec<_>>();
    for (word, reading) in readings {
        let view = word.views[0].view;
        match DecodedSymbol::new(reading, view, options) {
            Ok(symbol) => {
                found.read.extend(word.places);
                found.add_symbol(symbol, options);
            }
            Err(error) => found.unusable.push((view, error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unrelated_beliefs_do_not_agree() {
        let belief = |seed: u64, bit: u64| {
            if crate::hash::mix(&[seed, bit]) & 1 == 1 {
                0.9
            } else {
                -0.9
            }
        };
        let compare = |a, b| Agreement::of((0..2000).map(|bit| belief(a, bit) * belief(b, bit)));
        assert!(compare(1, 1).deviations() > 40.0);
        assert!((compare(1, 1).relative() - 1.0).abs() < 1e-3);
        assert!(compare(1, 2).deviations().abs() < MIN_DEVIATIONS);
        assert_eq!(Agreement::of(std::iter::empty()).relative(), 0.0);
    }
}
