//! Lookup tables that the encoder and the decoder share.

use std::sync::{Arc, LazyLock, OnceLock, RwLock};

use crate::equalize::{SoftBits, certain};
use crate::layout::{Format, Layout, MAX_BITS, interleave, scramble_bits};
use crate::ldpc::{BLOCK_COLUMNS, Codeword, LdpcCode};
use crate::linear::certainty;

/// Bits of all cached tables together, enough for the largest color code.
const MAX_CACHED_BITS: usize = 1 << 21;
/// Agreement of the parity checks, in standard deviations, that chance does not explain.
const CLEAR_AGREEMENT: f32 = 6.0;
/// Most code rates that are tried. The anchors of all but the smallest color codes leave no more.
const MAX_LIKELY: usize = 4;
/// Largest log-likelihood ratio that a photo may claim for a bit. Two parity checks can still
/// outvote it, so covered squares that look perfect cannot insist on being right.
const MAX_EVIDENCE: f32 = 7.0;

/// Lookup tables for all formats with the same anchors.
#[derive(Debug)]
pub(crate) struct FormatTables {
    side: usize,
    /// One code for every rate that the anchors cannot rule out, built when it is needed.
    codes: Vec<(Format, OnceLock<LdpcCode>)>,
    /// Known label of every square.
    known: Vec<Option<u8>>,
    /// Square, plane and scrambler bit behind every code bit.
    slots: Vec<Slot>,
    /// Labels of a color code whose code bits are all zero.
    blank: Vec<u8>,
}

/// Place of a code bit.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Slot(u32);

impl Slot {
    const PLANE_SHIFT: u32 = 1;
    const SQUARE_SHIFT: u32 = 3;

    fn new(square: u32, plane: usize, is_flipped: bool) -> Self {
        Self(
            square << Self::SQUARE_SHIFT
                | (plane as u32) << Self::PLANE_SHIFT
                | u32::from(is_flipped),
        )
    }

    /// Row-major index of the square.
    #[inline(always)]
    pub(crate) fn square(self) -> usize {
        (self.0 >> Self::SQUARE_SHIFT) as usize
    }

    /// Place of the bit in the label, from the most significant one.
    #[inline(always)]
    pub(crate) fn plane(self) -> usize {
        (self.0 >> Self::PLANE_SHIFT) as usize % MAX_BITS
    }

    /// Whether the color code shows the opposite bit.
    #[inline(always)]
    pub(crate) fn is_flipped(self) -> bool {
        self.0 & 1 == 1
    }

    /// Turns a log-likelihood ratio of the code bit into that of the shown bit, or back.
    #[inline(always)]
    pub(crate) fn turned(self, llr: f32) -> f32 {
        f32::from_bits(llr.to_bits() ^ self.0 << 31)
    }
}

impl FormatTables {
    /// Tables for `format`, which are kept for the next color code.
    pub(crate) fn shared(format: Format) -> Arc<Self> {
        static CACHE: LazyLock<RwLock<Vec<Arc<FormatTables>>>> = LazyLock::new(RwLock::default);
        let cached = CACHE.read().ok().and_then(|tables| {
            let mut tables = tables.iter();
            tables.find(|tables| tables.covers(format)).cloned()
        });
        cached.unwrap_or_else(|| {
            let built = Arc::new(Self::new(format));
            if let Ok(mut tables) = CACHE.write() {
                tables.push(Arc::clone(&built));
                // The oldest ones make room.
                let mut bits = tables
                    .iter()
                    .map(|tables| tables.slots.len())
                    .sum::<usize>();
                tables.retain(|tables| {
                    let is_kept = bits <= MAX_CACHED_BITS;
                    if !is_kept {
                        bits -= tables.slots.len();
                    }
                    is_kept
                });
            }
            built
        })
    }

    fn new(format: Format) -> Self {
        let layout = Layout::new(format.size);
        let lift = format.lift();
        let data = layout.data_squares();
        let known = layout.reference_labels(format);
        let mut blank = known
            .iter()
            .map(|label| label.unwrap_or(0))
            .collect::<Vec<_>>();
        let places = data
            .iter()
            .flat_map(|&square| (0..format.bits).map(move |plane| (square, plane)));
        let mut slots = Vec::with_capacity(data.len() * format.bits);
        let bits = scramble_bits(format, slots.capacity());
        slots.extend(
            places
                .zip(bits)
                .map(|((square, plane), bit)| Slot::new(square, plane, bit == 1)),
        );
        // Bits that are left over after the last code bit are scrambled too.
        for slot in &slots {
            blank[slot.square()] |= u8::from(slot.is_flipped()) << (format.bits - 1 - slot.plane());
        }
        interleave(format.size.tiles, &mut slots);
        slots.truncate(BLOCK_COLUMNS * lift);
        Self {
            side: layout.side(),
            codes: format
                .alternatives()
                .map(|format| (format, OnceLock::new()))
                .collect(),
            known,
            slots,
            blank,
        }
    }

    fn covers(&self, format: Format) -> bool {
        self.codes.iter().any(|(other, _)| *other == format)
    }

    /// Squares per side.
    pub(crate) fn side(&self) -> usize {
        self.side
    }

    /// Bits per square.
    pub(crate) fn bits(&self) -> usize {
        self.codes[0].0.bits
    }

    /// Known label of every square, row by row; data squares are `None`.
    pub(crate) fn known(&self) -> &[Option<u8>] {
        &self.known
    }

    /// What is known about the bits of every square without a photo.
    pub(crate) fn expected(&self) -> Vec<SoftBits> {
        let bits = self.bits();
        let known = self.known.iter();
        known
            .map(|label| label.map_or([0.0; MAX_BITS], |label| certain(label, bits)))
            .collect()
    }

    /// Places of all code bits.
    pub(crate) fn slots(&self) -> &[Slot] {
        &self.slots
    }

    /// The code of `format`, which must be one of the formats these tables are for.
    pub(crate) fn code(&self, format: Format) -> &LdpcCode {
        let entry = self.codes.iter().find(|(other, _)| *other == format);
        let (_, code) = entry.expect("the anchors fit the format");
        code.get_or_init(|| LdpcCode::new(format.info_columns, format.lift()))
    }

    /// The format whose parity checks agree best with `evidence` for all code bits.
    pub(crate) fn likeliest_format(&self, evidence: &[f32]) -> Format {
        self.likely_formats(evidence)[0]
    }

    /// The formats that agree best with `evidence` for all code bits, likeliest first.
    pub(crate) fn likely_formats(&self, evidence: &[f32]) -> Vec<Format> {
        let certainties = evidence
            .iter()
            .map(|llr| certainty(-llr))
            .collect::<Vec<_>>();
        let mut formats = self
            .codes
            .iter()
            .map(|&(format, _)| (format, self.code(format).agreement(&certainties)))
            .collect::<Vec<_>>();
        formats.sort_by(|a, b| b.1.total_cmp(&a.1));
        let limit = if formats[0].1 > CLEAR_AGREEMENT {
            1
        } else {
            MAX_LIKELY
        };
        formats.truncate(limit);
        formats.into_iter().map(|(format, _)| format).collect()
    }

    /// Labels of the color code that carries `codeword`.
    pub(crate) fn labels(&self, codeword: &Codeword) -> Vec<u8> {
        let mut labels = self.blank.clone();
        let top = 1 << (self.bits() - 1);
        let columns = self.slots.chunks(codeword.lift()).zip(codeword.columns());
        for (slots, words) in columns {
            for (slots, word) in slots.chunks(64).zip(words) {
                // Bits after the last slot have any value.
                let mut ones = word & u64::MAX >> (64 - slots.len());
                while ones != 0 {
                    let slot = slots[ones.trailing_zeros() as usize];
                    labels[slot.square()] ^= top >> slot.plane();
                    ones &= ones - 1;
                }
            }
        }
        labels
    }

    /// Collects the evidence for every code bit from that for the bits of all squares.
    pub(crate) fn gather(&self, squares: &[SoftBits]) -> Vec<f32> {
        let values = self.slots.iter().map(|slot| {
            let llr = squares[slot.square()][slot.plane()];
            slot.turned(llr.clamp(-MAX_EVIDENCE, MAX_EVIDENCE))
        });
        values.collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Size;

    fn format(info_columns: usize) -> Format {
        Format {
            size: Size::regular(4),
            bits: 3,
            info_columns,
        }
    }

    #[test]
    fn slots_keep_all_their_parts() {
        for square in [0, 1, 580 * 580 - 1] {
            for (plane, is_flipped) in
                (0..MAX_BITS).flat_map(|plane| [(plane, false), (plane, true)])
            {
                let slot = Slot::new(square, plane, is_flipped);
                assert_eq!(slot.square(), square as usize);
                assert_eq!((slot.plane(), slot.is_flipped()), (plane, is_flipped));
                assert_eq!(slot.turned(2.5), if is_flipped { -2.5 } else { 2.5 });
            }
        }
    }

    #[test]
    fn parity_checks_settle_the_code_rate() {
        for info_columns in [2, 8, 24, 40] {
            let format = format(info_columns);
            let tables = FormatTables::new(format);
            assert!(tables.codes.len() > 1);
            let code = tables.code(format);
            let info = (0..code.info_bits() as u64 / 8).map(|byte| crate::hash::mix(&[byte]) as u8);
            let codeword = code.encode(&info.collect::<Vec<_>>()).to_bits();
            let mut evidence = vec![0.0; tables.slots.len()];
            for (llr, bit) in evidence.iter_mut().zip(codeword) {
                *llr = 4.0 * f32::from(bit) - 2.0;
            }
            assert_eq!(tables.likely_formats(&evidence), [format]);
            let silence = vec![0.0; tables.slots.len()];
            assert_eq!(tables.likely_formats(&silence).len(), tables.codes.len());
        }
    }

    #[test]
    fn labels_carry_the_codeword() {
        for format in [2, 24].map(format) {
            let tables = FormatTables::new(format);
            let code = tables.code(format);
            let info = (0..code.info_bits() / 8).map(|byte| (byte * byte) as u8);
            let codeword = code.encode(&info.collect::<Vec<_>>());
            let labels = tables.labels(&codeword);
            let squares = labels
                .iter()
                .map(|label| [2, 1, 0, 3].map(|shift| f32::from(label >> shift & 1) - 0.5))
                .collect::<Vec<_>>();
            let received = tables.gather(&squares).into_iter();
            let received = received.map(|llr| u8::from(llr > 0.0));
            assert!(received.zip(codeword.to_bits()).all(|(a, b)| a == b));
            let known = tables.known.iter().zip(&labels);
            assert!(
                known
                    .into_iter()
                    .all(|(known, label)| known.is_none_or(|known| known == *label))
            );
        }
    }

    #[test]
    fn tables_are_built_once() {
        let first = FormatTables::shared(format(24));
        assert!(Arc::ptr_eq(&first, &FormatTables::shared(format(24))));
        assert!(Arc::ptr_eq(&first, &FormatTables::shared(format(40))));
        assert!(!Arc::ptr_eq(&first, &FormatTables::shared(format(25))));
    }
}
