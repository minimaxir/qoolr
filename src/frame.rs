//! Content framing inside the codeword.
//!
//! ```text
//! variable  stream
//! 1 byte    tag, never zero
//! variable  zero padding
//! 4 bytes   CRC-32
//! ```
//!
//! A message may also be followed by filler that is chosen freely, for instance to form a
//! picture. The checksum does not cover the filler:
//!
//! ```text
//! variable  stream
//! 1 byte    tag
//! variable  filler
//! 4 bytes   length of stream and tag
//! 1 byte    0x40
//! 4 bytes   CRC-32 of everything but the filler
//! ```
//!
//! The tag names the content type and holds the last digit of a compressed stream. Its highest
//! bit says that the message starts with a description. A stream needs no length because it ends
//! before the last byte that is not zero. A package is a stream and its tag.

use std::f32::consts::LN_2;
use std::fmt;

use crate::codec::{Codec, LastDigit};
use crate::error::{QoolrError, QoolrResult};
use crate::linear::{exp, ln};
use crate::unpacked::ByteCount;

const CHECKSUM_BYTES: usize = 4;
/// Limits how much a mistaken start of the padding can harm.
const MAX_PADDING_CERTAINTY: f32 = 0.999;
const TAG_BYTES: usize = 1;
/// Tag of a message that is followed by arbitrary filler instead of zeros.
const FILLED_TAG: u8 = 0x40;
/// Added to the tag of a message with a file name or type. Never a tag of its own.
const DESCRIBED_TAG: u8 = 0x80;
/// Tag of a mixed message whose code ends in the digit zero.
const FIRST_DIGIT_TAG: u8 = 3;
/// Bytes at the end of a filled message: package length, tag and checksum.
const FILLED_TRAILER_BYTES: usize = size_of::<u32>() + TAG_BYTES + CHECKSUM_BYTES;
/// Bytes that a message takes in addition if it is followed by filler.
pub(crate) const FILLED_EXTRA_BYTES: usize = FILLED_TRAILER_BYTES - CHECKSUM_BYTES;

/// How a stream encodes its message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ContentType {
    pub(crate) codec: Codec,
    /// Whether the message starts with a file name or type.
    pub(crate) is_described: bool,
}

impl ContentType {
    /// Bit 7 marks a description. The bits below hold the codec and the last digit of its code,
    /// and stay below [`FILLED_TAG`].
    pub(crate) fn tag(self) -> u8 {
        let codec = match self.codec {
            Codec::Stored => 1,
            Codec::Blocks => 2,
            Codec::Mixed(digit) => FIRST_DIGIT_TAG + digit.value(),
        };
        let description = if self.is_described { DESCRIBED_TAG } else { 0 };
        codec | description
    }

    /// Content type with the given tag, or `None` if it is unknown.
    fn from_tag(tag: u8) -> Option<Self> {
        let codec = match tag & !DESCRIBED_TAG {
            0 => return None,
            1 => Codec::Stored,
            2 => Codec::Blocks,
            codec => Codec::Mixed(LastDigit::new(codec - FIRST_DIGIT_TAG)?),
        };
        Some(Self {
            codec,
            is_described: tag & DESCRIBED_TAG != 0,
        })
    }
}

/// A complete message as it is stored.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Package {
    pub(crate) content_type: ContentType,
    pub(crate) stream: Vec<u8>,
}

impl fmt::Debug for Package {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Package")
            .field("content_type", &self.content_type)
            .field("stream", &ByteCount(&self.stream))
            .finish()
    }
}

impl Package {
    /// The stream followed by its tag.
    fn into_bytes(self) -> Vec<u8> {
        let mut bytes = self.stream;
        bytes.push(self.content_type.tag());
        bytes
    }

    /// Reverses [`Self::into_bytes`], even if zeros were appended.
    ///
    /// # Errors
    ///
    /// Returns [`QoolrError::UnsupportedContent`] if the tag is unknown.
    fn from_padded(bytes: &[u8]) -> QoolrResult<Self> {
        let (tag, stream) = split_tag(bytes).unwrap_or_default();
        let content_type =
            ContentType::from_tag(tag).ok_or(QoolrError::UnsupportedContent { tag })?;
        Ok(Self {
            content_type,
            stream: stream.to_vec(),
        })
    }

    /// Writes the package as a frame that fills the whole bytes in `info_bits` bits.
    ///
    /// The caller guarantees that the stream fits.
    pub(crate) fn into_frame(self, info_bits: usize) -> Vec<u8> {
        let size = info_bits / 8;
        let mut bytes = self.into_bytes();
        debug_assert!(bytes.len() + CHECKSUM_BYTES <= size);
        bytes.resize(size - CHECKSUM_BYTES, 0);
        bytes.extend(crc32fast::hash(&bytes).to_le_bytes());
        bytes
    }

    /// Recovers a package from the decoded bytes of a frame.
    ///
    /// Returns `None` if the frame is damaged and an error if it is intact but made by a
    /// newer version of the format.
    pub(crate) fn from_frame(bytes: &[u8]) -> Option<QoolrResult<Self>> {
        if let Some(package) = parse_filled(bytes) {
            return Some(package);
        }
        let (content, checksum) = bytes.split_last_chunk::<CHECKSUM_BYTES>()?;
        let is_intact = crc32fast::hash(content).to_le_bytes() == *checksum;
        let is_blank = content.iter().all(|&byte| byte == 0);
        (is_intact && !is_blank).then(|| Self::from_padded(content))
    }
}

/// Splits off the last byte that is not zero, or returns `None` if there is none.
fn split_tag(padded: &[u8]) -> Option<(u8, &[u8])> {
    let end = padded.iter().rposition(|&byte| byte != 0)?;
    Some((padded[end], &padded[..end]))
}

/// Bytes of a frame with a stream of `length` bytes.
pub(crate) fn frame_bytes(length: usize) -> usize {
    length + TAG_BYTES + CHECKSUM_BYTES
}

/// Longest stream that fits in `info_bits` information bits.
pub(crate) fn body_capacity(info_bits: usize) -> usize {
    (info_bits / 8).saturating_sub(frame_bytes(0))
}

/// Bits of a frame that holds `package`, `None` for those that may have any value.
///
/// The caller guarantees that the package fits.
pub(crate) fn filled_bits(package: Package, info_bits: usize) -> Vec<Option<u8>> {
    let mut content = package.into_bytes();
    let end = content.len();
    content.extend((end as u32).to_le_bytes());
    content.push(FILLED_TAG);
    content.extend(crc32fast::hash(&content).to_le_bytes());
    let (package, trailer) = content.split_at(end);
    let trailer_start = 8 * (info_bits / 8 - trailer.len());
    let mut bits = vec![None; info_bits];
    for (start, bytes) in [(0, package), (trailer_start, trailer)] {
        for (target, bit) in bits[start..].iter_mut().zip(bits_of(bytes)) {
            *target = Some(bit);
        }
    }
    bits
}

/// Splits bytes into bits, least significant first.
pub(crate) fn bits_of(bytes: &[u8]) -> impl Iterator<Item = u8> {
    bytes
        .iter()
        .flat_map(|byte| (0..8).map(move |shift| byte >> shift & 1))
}

/// Packs bits, one per byte, into bytes, least significant first.
pub(crate) fn pack_bits(bits: &[u8]) -> Vec<u8> {
    let bytes = bits.chunks(8);
    bytes
        .map(|bits| bits.iter().rev().fold(0, |byte, bit| byte << 1 | bit))
        .collect()
}

/// Log-likelihood ratios for the information bits of a frame that follow from its zero padding.
///
/// Where the padding starts is not stored, but the evidence shows it: zeros from there on
/// are far likelier than chance. Weighing all starts by their likelihood turns the unused
/// room of short messages into known bits.
///
/// # Arguments
///
/// * `evidence` - Moderate log-likelihood ratios of the information bits, positive for ones.
pub(crate) fn padding_prior(evidence: &[f32]) -> Vec<f32> {
    let end = (evidence.len() / 8).saturating_sub(CHECKSUM_BYTES);
    // How much likelier zeros are than random bits from each byte on. Index `end` stands for
    // no padding at all.
    let mut gains = vec![0.0_f32; end + 1];
    for (start, byte) in evidence.as_chunks::<8>().0[..end].iter().enumerate().rev() {
        let gain = byte
            .map(|llr| LN_2 - ln(1.0 + exp(llr)))
            .iter()
            .sum::<f32>();
        gains[start] = gains[start + 1] + gain;
    }
    let most = gains.iter().copied().fold(0.0, f32::max);
    let total = gains.iter().map(|gain| (gain - most).exp()).sum::<f32>();
    let mut prior = vec![0.0; evidence.len()];
    let mut share = 0.0;
    for (gain, bits) in gains.iter().zip(prior.as_chunks_mut::<8>().0).take(end) {
        share += (gain - most).exp() / total;
        bits.fill(-2.0 * share.min(MAX_PADDING_CERTAINTY).atanh());
    }
    prior
}

/// Recovers a package that is followed by filler, or returns `None` if there is none.
fn parse_filled(bytes: &[u8]) -> Option<QoolrResult<Package>> {
    let (rest, trailer) = bytes.split_last_chunk::<FILLED_TRAILER_BYTES>()?;
    let (head, checksum) = trailer.split_last_chunk::<CHECKSUM_BYTES>()?;
    let (length, &[FILLED_TAG]) = head.split_last_chunk()? else {
        return None;
    };
    let length = u32::from_le_bytes(length.try_into().ok()?) as usize;
    let package = rest.get(..length)?;
    let mut hasher = crc32fast::Hasher::new();
    hasher.update(package);
    hasher.update(head);
    (hasher.finalize().to_le_bytes() == *checksum).then(|| Package::from_padded(package))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::mix;

    fn message(length: usize) -> Package {
        Package {
            content_type: ContentType {
                codec: Codec::Stored,
                is_described: false,
            },
            stream: (0..length).map(|value| !value as u8).collect(),
        }
    }

    /// A frame with a valid checksum and arbitrary content.
    fn checked_bytes(content: &[u8]) -> Vec<u8> {
        [content, &crc32fast::hash(content).to_le_bytes()].concat()
    }

    #[test]
    fn padding_is_recognized_by_its_zeros() {
        let (content, padding) = (40, 160);
        let evidence = |length: usize| {
            bits_of(
                &(0..length as u64)
                    .map(|n| mix(&[n]) as u8 | 1)
                    .collect::<Vec<_>>(),
            )
            .chain(std::iter::repeat(0))
            .take(8 * (content + padding + CHECKSUM_BYTES))
            .enumerate()
            // Weak evidence, one bit in seven is wrong.
            .map(|(index, bit)| {
                if (bit == 1) == (index % 7 > 0) {
                    1.5
                } else {
                    -1.5
                }
            })
            .collect::<Vec<_>>()
        };
        let prior = padding_prior(&evidence(content));
        assert!(prior[..8 * (content - 4)].iter().all(|llr| *llr > -0.1));
        let end = 8 * (content + padding);
        assert!(prior[8 * (content + 4)..end].iter().all(|llr| *llr < -5.0));
        assert!(prior[end..].iter().all(|llr| *llr == 0.0));
        let full = padding_prior(&evidence(content + padding));
        assert!(full.iter().all(|llr| *llr > -0.5));
    }

    #[test]
    fn frames_round_trip_at_every_boundary() {
        for info_bits in [803, 1100, 1108, 140_000] {
            for length in [0, 1, 50, body_capacity(info_bits)] {
                let package = message(length);
                let bytes = package.clone().into_frame(info_bits);
                assert_eq!(bytes.len(), info_bits / 8);
                assert_eq!(Package::from_frame(&bytes), Some(Ok(package)));
            }
        }
    }

    #[test]
    fn filler_may_have_any_value() {
        for (length, info_bits) in [(0, 200), (30, 805), (90, 805)] {
            let package = message(length);
            let known = filled_bits(package.clone(), info_bits);
            let fixed = 8 * (length + TAG_BYTES + FILLED_TRAILER_BYTES);
            assert_eq!(known.iter().flatten().count(), fixed);
            for seed in 0..3 {
                let filler = |index: usize| mix(&[seed, index as u64]) as u8 & 1;
                let mut bits = (0..info_bits)
                    .map(|index| known[index].unwrap_or(filler(index)))
                    .collect::<Vec<_>>();
                let read = |bits: &[u8]| Package::from_frame(&pack_bits(bits)[..info_bits / 8]);
                assert_eq!(read(&bits), Some(Ok(package.clone())));
                bits[3] ^= 1;
                assert_eq!(read(&bits), None);
            }
        }
    }

    #[test]
    fn any_flipped_bit_is_rejected() {
        let info_bits = 240;
        let bytes = message(7).into_frame(info_bits);
        for index in 0..info_bits {
            let mut damaged = bytes.clone();
            damaged[index / 8] ^= 1 << (index % 8);
            assert_eq!(Package::from_frame(&damaged), None, "bit {index}");
        }
    }

    #[test]
    fn tags_name_every_content_type_once() {
        let known = (0..=u8::MAX)
            .filter_map(|tag| ContentType::from_tag(tag).map(|content| (tag, content.tag())))
            .collect::<Vec<_>>();
        assert_eq!(known.len(), 2 * (2 + usize::from(LastDigit::COUNT)));
        assert!(known.iter().all(|(tag, restored)| tag == restored));
        for tag in [0, FILLED_TAG, DESCRIBED_TAG] {
            assert_eq!(ContentType::from_tag(tag), None);
        }
    }

    #[test]
    fn arbitrary_content_with_a_valid_checksum_is_handled() {
        for seed in 0..4000_u64 {
            let length = (mix(&[seed]) % 40) as usize;
            let mut content = (0..length as u64)
                .map(|index| mix(&[seed, index]) as u8)
                .collect::<Vec<_>>();
            // Half of the frames carry a plausible tag.
            if let Some(tag) = content.last_mut().filter(|_| seed % 2 == 0) {
                *tag %= 24;
            }
            match Package::from_frame(&checked_bytes(&content)) {
                Some(Ok(package)) => {
                    let info_bits = 8 * (length + CHECKSUM_BYTES);
                    assert_eq!(package.into_frame(info_bits), checked_bytes(&content));
                }
                Some(Err(error)) => {
                    assert!(matches!(error, QoolrError::UnsupportedContent { .. }));
                }
                None => {}
            }
        }
        assert_eq!(Package::from_frame(&checked_bytes(&[0; 30])), None);
        assert_eq!(Package::from_frame(&[]), None);
    }
}
