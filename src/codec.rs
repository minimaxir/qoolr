//! Compression of messages before they are stored.
//!
//! A message of up to 128 KiB is one arithmetic code driven by the predictions of a
//! [`Model`]. It needs no length, because its end is predicted and coded like everything
//! else: as a zero byte and a bit that tells it from zeros in the message. The last digit
//! of the code is not part of the stream. It is stored in the tag, which has room for it.
//!
//! The stream of a longer message starts with its length, followed by the length of every
//! block but the last, all as LEB128. Then come the blocks. Each covers 1 MiB of the message
//! and is an arithmetic code of its own.

use std::borrow::Cow;

use crate::parallel::prelude::*;

use crate::error::{QoolrError, QoolrResult};
use crate::mixing::{MESSAGE_END, Model};

/// Message bytes per block. Blocks are independent and use one thread each.
const BLOCK_BYTES: usize = 1 << 20;
/// Longest message for a stream of any length, and further message bytes for every byte of
/// the stream. Bounds the time that a short hostile stream can take.
const FREE_BYTES: usize = 1 << 17;
const MAX_EXPANSION: usize = 64;
/// Longest message worth compressing. Its length takes at most four LEB128 digits.
const MAX_COMPRESSED_BYTES: usize = (1 << 28) - 1;

/// How the stored stream encodes the message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Codec {
    Stored,
    /// A single arithmetic code that marks its end.
    Mixed(LastDigit),
    /// Arithmetic codes of blocks with known lengths.
    Blocks,
}

/// Continues an arithmetic code after its last whole byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LastDigit(u8);

impl LastDigit {
    /// Number of different digits.
    pub(crate) const COUNT: u8 = 61;

    /// Digit with the given value, or `None` if there is none.
    pub(crate) fn new(value: u8) -> Option<Self> {
        (value < Self::COUNT).then_some(Self(value))
    }

    pub(crate) fn value(self) -> u8 {
        self.0
    }

    /// The byte that this digit stands for.
    fn byte(self) -> u8 {
        (u32::from(self.0) * 256 / u32::from(Self::COUNT)) as u8
    }
}

/// Picks the shortest encoding of `message`.
pub(crate) fn compress(message: &[u8]) -> (Codec, Cow<'_, [u8]>) {
    if message.len() > MAX_COMPRESSED_BYTES || is_random(message) {
        return (Codec::Stored, message.into());
    }
    let (codec, stream) = if message.len() > FREE_BYTES {
        (Codec::Blocks, compress_blocks(message))
    } else {
        let (stream, digit) = compress_message(message);
        (Codec::Mixed(digit), stream)
    };
    if stream.len() < message.len() {
        (codec, stream.into())
    } else {
        (Codec::Stored, message.into())
    }
}

/// Whether `message` looks like random numbers, as encrypted or already compressed data does.
///
/// Trying to compress it would take thousands of times longer. All bytes and the differences
/// of nearby ones must be as evenly distributed as chance makes them, and no four bytes may
/// recur more often. Whatever passes could hardly shrink by more than a few bytes.
fn is_random(message: &[u8]) -> bool {
    /// Shorter messages are quick to compress and tell little about their distribution.
    const MIN_BYTES: usize = 512;
    /// Distances of the bytes that are compared.
    const DISTANCES: [usize; 5] = [1, 2, 3, 4, 8];
    if message.len() < MIN_BYTES {
        return false;
    }
    is_even(message.iter().copied())
        && DISTANCES.iter().all(|&distance| {
            let pairs = message.iter().zip(&message[distance..]);
            is_even(pairs.map(|(left, right)| left.wrapping_sub(*right)))
        })
        && !recurs(message)
}

/// Whether all values are about equally frequent, but not more so than in random numbers.
fn is_even(values: impl ExactSizeIterator<Item = u8>) -> bool {
    /// Mean and largest deviation, four times the standard one, of the chi-squared statistic.
    const MEAN: f64 = 255.0;
    const TOLERANCE: f64 = 90.0;
    let expected = values.len() as f64 / 256.0;
    let mut counts = [0_u32; 256];
    values.for_each(|value| counts[usize::from(value)] += 1);
    let squares = counts.map(|count| (f64::from(count) - expected).powi(2));
    (squares.iter().sum::<f64>() / expected - MEAN).abs() < TOLERANCE
}

/// Whether more groups of four bytes occur repeatedly than in random numbers.
fn recurs(message: &[u8]) -> bool {
    let mut groups = message
        .windows(4)
        .map(|group| u32::from_ne_bytes([group[0], group[1], group[2], group[3]]))
        .collect::<Vec<_>>();
    groups.par_sort_unstable();
    let repeated = groups.windows(2).filter(|pair| pair[0] == pair[1]);
    // Half of all pairs, each with a chance of one in 2^32, and a generous margin.
    let expected = (groups.len() as f64).powi(2) / 2.0_f64.powi(33);
    repeated.count() as f64 > 2.0 + 2.0 * expected
}

/// Length of the shortest valid stream for a message of `message_length` bytes.
fn min_stream_length(message_length: usize) -> usize {
    message_length
        .saturating_sub(FREE_BYTES)
        .div_ceil(MAX_EXPANSION)
}

/// Restores a message of at most `limit` bytes.
///
/// # Errors
///
/// Returns [`QoolrError::Decompression`] for an invalid stream and
/// [`QoolrError::MessageTooLarge`] if the message exceeds `limit`.
pub(crate) fn decompress(codec: Codec, stream: &[u8], limit: usize) -> QoolrResult<Vec<u8>> {
    match codec {
        Codec::Stored if stream.len() > limit => Err(QoolrError::MessageTooLarge { limit }),
        Codec::Stored => Ok(stream.to_vec()),
        Codec::Mixed(digit) => decompress_message(digit, stream, limit),
        Codec::Blocks => {
            let (length, blocks) = read_leb128(stream).ok_or(QoolrError::Decompression)?;
            if length > limit {
                return Err(QoolrError::MessageTooLarge { limit });
            }
            if min_stream_length(length) > stream.len() {
                return Err(QoolrError::Decompression);
            }
            decompress_blocks(length, blocks).ok_or(QoolrError::Decompression)
        }
    }
}

/// Returns the code of a message with a marked end, up to its last digit.
fn compress_message(message: &[u8]) -> (Vec<u8>, LastDigit) {
    Model::with_primed(|model| {
        let mut encoder = Encoder::new(message.len() / 2);
        let mut zeros = 0;
        for &byte in message {
            encoder.push(byte, model);
            if byte == MESSAGE_END {
                encoder.push_bit(0, end_probability(zeros));
                zeros += 1;
            }
        }
        encoder.push(MESSAGE_END, model);
        encoder.push_bit(1, end_probability(zeros));
        encoder.finish()
    })
}

/// Reverses [`compress_message`].
///
/// # Errors
///
/// Returns the errors of [`decompress`].
fn decompress_message(digit: LastDigit, stream: &[u8], limit: usize) -> QoolrResult<Vec<u8>> {
    let digit = [digit.byte()];
    Model::with_primed(|model| {
        let mut decoder = Decoder::new(stream.iter().chain(&digit).copied());
        let mut message = Vec::new();
        let mut zeros = 0;
        loop {
            let byte = decoder.next(model);
            if byte == MESSAGE_END {
                if decoder.next_bit(end_probability(zeros)) == 1 {
                    return Ok(message);
                }
                zeros += 1;
            }
            if message.len() == limit {
                return Err(QoolrError::MessageTooLarge { limit });
            }
            if message.len() == FREE_BYTES {
                return Err(QoolrError::Decompression);
            }
            message.push(byte);
        }
    })
}

/// Probability, in units of `1 / 65536`, that a zero byte after `zeros` others ends the
/// message. Texts contain none, but some files contain many.
fn end_probability(zeros: u32) -> u32 {
    match zeros {
        0 => 0xfc00,
        _ => (0x1_0000 / (zeros + 2)).max(1),
    }
}

/// Returns the stream of a message that has several blocks or could have.
fn compress_blocks(message: &[u8]) -> Vec<u8> {
    let blocks = message
        .par_chunks(BLOCK_BYTES)
        .map(compress_block)
        .collect::<Vec<_>>();
    let mut stream = Vec::with_capacity(message.len() / 2);
    let lengths = blocks.split_last().map_or(&[][..], |(_, others)| others);
    for length in std::iter::once(message.len()).chain(lengths.iter().map(Vec::len)) {
        write_leb128(&mut stream, length);
    }
    stream.extend(blocks.iter().flatten());
    // Zeros after the last block change nothing and make room for very repetitive messages.
    stream.resize(stream.len().max(min_stream_length(message.len())), 0);
    stream
}

/// Restores all blocks of a message of `length` bytes, or `None` if the stream is invalid.
fn decompress_blocks(length: usize, mut stream: &[u8]) -> Option<Vec<u8>> {
    let block_count = length.div_ceil(BLOCK_BYTES);
    let mut stream_lengths = Vec::with_capacity(block_count);
    for _ in 1..block_count {
        let (stream_length, rest) = read_leb128(stream)?;
        stream_lengths.push(stream_length);
        stream = rest;
    }
    let mut streams = Vec::with_capacity(block_count);
    for stream_length in stream_lengths {
        let (block, rest) = stream.split_at_checked(stream_length)?;
        streams.push(block);
        stream = rest;
    }
    streams.push(stream);
    let mut message = vec![0; length];
    message
        .par_chunks_mut(BLOCK_BYTES)
        .zip(streams)
        .for_each(|(block, stream)| decompress_block(stream, block));
    Some(message)
}

fn compress_block(block: &[u8]) -> Vec<u8> {
    Model::with_primed(|model| {
        let mut encoder = Encoder::new(block.len() / 2);
        block.iter().for_each(|&byte| encoder.push(byte, model));
        let (mut stream, digit) = encoder.finish();
        stream.push(digit.byte());
        stream
    })
}

/// Fills `block` from `stream`, which continues with zeros past its end.
fn decompress_block(stream: &[u8], block: &mut [u8]) {
    Model::with_primed(|model| {
        let mut decoder = Decoder::new(stream.iter().copied());
        block.fill_with(|| decoder.next(model));
    });
}

/// Writes an arithmetic code.
struct Encoder {
    interval: Interval,
    stream: Vec<u8>,
}

impl Encoder {
    fn new(capacity: usize) -> Self {
        Self {
            interval: Interval::FULL,
            stream: Vec::with_capacity(capacity),
        }
    }

    /// Appends a bit that is a one with a probability of `probability / 65536`.
    fn push_bit(&mut self, bit: u32, probability: u32) {
        self.interval.narrow(bit, self.interval.split(probability));
        while let Some(byte) = self.interval.shift_out() {
            self.stream.push(byte);
        }
    }

    fn push(&mut self, byte: u8, model: &mut Model) {
        for shift in (0..8).rev() {
            let bit = u32::from(byte >> shift & 1);
            self.push_bit(bit, model.probability());
            model.update(bit);
        }
    }

    /// Completes the code with as few bytes as possible.
    fn finish(mut self) -> (Vec<u8>, LastDigit) {
        let (byte, digit) = self.interval.shortest_code();
        self.stream.extend(byte);
        (self.stream, digit)
    }
}

/// Reads an arithmetic code that continues with zeros past its end.
struct Decoder<I> {
    interval: Interval,
    code: u64,
    stream: I,
}

impl<I: Iterator<Item = u8>> Decoder<I> {
    fn new(stream: I) -> Self {
        let mut decoder = Self {
            interval: Interval::FULL,
            code: 0,
            stream,
        };
        (0..8).for_each(|_| decoder.shift_in());
        decoder
    }

    fn shift_in(&mut self) {
        self.code = self.code << 8 | u64::from(self.stream.next().unwrap_or(0));
    }

    /// Returns the bit that was pushed with the same probability.
    fn next_bit(&mut self, probability: u32) -> u32 {
        let split = self.interval.split(probability);
        let bit = u32::from(self.code <= split);
        self.interval.narrow(bit, split);
        while self.interval.shift_out().is_some() {
            self.shift_in();
        }
        bit
    }

    fn next(&mut self, model: &mut Model) -> u8 {
        (0..8).fold(0, |byte, _| {
            let bit = self.next_bit(model.probability());
            model.update(bit);
            byte << 1 | bit as u8
        })
    }
}

/// Range of codes that stand for the bits so far, without the leading bytes that are
/// already certain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Interval {
    low: u64,
    high: u64,
}

impl Interval {
    const FULL: Self = Self {
        low: 0,
        high: u64::MAX,
    };

    /// Highest code that stands for a one bit, which has a probability of
    /// `probability / 65536`.
    fn split(self, probability: u32) -> u64 {
        let range = self.high - self.low;
        let probability = u64::from(probability);
        self.low + (range >> 16) * probability + (((range & 0xffff) * probability) >> 16)
    }

    fn narrow(&mut self, bit: u32, split: u64) {
        if bit == 1 {
            self.high = split;
        } else {
            self.low = split + 1;
        }
    }

    /// Removes the leading byte once it is certain.
    fn shift_out(&mut self) -> Option<u8> {
        let [low, high] = [self.low, self.high].map(|bound| (bound >> 56) as u8);
        (low == high).then(|| {
            self.low <<= 8;
            self.high = self.high << 8 | 0xff;
            low
        })
    }

    /// The digit that lies in the interval when zeros follow, and a byte before it if no digit
    /// is enough.
    fn shortest_code(self) -> (Option<u8>, LastDigit) {
        let digit = (0..LastDigit::COUNT).map(LastDigit).find(|digit| {
            let code = u64::from(digit.byte()) << 56;
            (self.low..=self.high).contains(&code)
        });
        match digit {
            Some(digit) => (None, digit),
            // The leading bytes of both ends differ.
            None => (Some((self.high >> 56) as u8), LastDigit(0)),
        }
    }
}

fn write_leb128(bytes: &mut Vec<u8>, mut value: usize) {
    while value >= 0x80 {
        bytes.push(value as u8 | 0x80);
        value >>= 7;
    }
    bytes.push(value as u8);
}

/// Returns the number and the remaining bytes, or `None` if it has more than 28 bits.
fn read_leb128(bytes: &[u8]) -> Option<(usize, &[u8])> {
    let last = bytes.iter().take(4).position(|byte| byte & 0x80 == 0)?;
    let (digits, rest) = bytes.split_at(last + 1);
    let value = digits
        .iter()
        .rev()
        .fold(0, |value, byte| value << 7 | usize::from(byte & 0x7f));
    Some((value, rest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::mix;

    fn noise(length: usize) -> Vec<u8> {
        (0..length as u64)
            .map(|index| mix(&[index]) as u8)
            .collect()
    }

    fn assert_round_trip(message: &[u8]) -> usize {
        let (codec, stream) = compress(message);
        assert!(stream.len() <= message.len());
        let restored = decompress(codec, &stream, message.len());
        assert!(restored.is_ok_and(|restored| restored == message));
        stream.len()
    }

    #[test]
    fn short_messages_shrink() {
        for (message, limit) in [
            ("https://www.example.com/", 3),
            (
                "The meeting has been moved to Thursday afternoon at 4 pm.",
                16,
            ),
            (
                r#"{"id":7,"name":"Ada","active":true,"tags":["x","y"]}"#,
                16,
            ),
        ] {
            let length = assert_round_trip(message.as_bytes());
            assert!(length <= limit, "{length} bytes for {message}");
        }
    }

    #[test]
    fn incompressible_messages_are_stored() {
        for message in [&b""[..], b"q7", &noise(5000)] {
            assert_eq!(compress(message), (Codec::Stored, message.into()));
        }
    }

    #[test]
    fn any_bytes_survive() {
        let mut message = noise(300);
        message.extend("Zażółć gęślą jaźń, 日本語, 🙂\r\n\0\0\0".repeat(20).bytes());
        message.extend([0xff; 700]);
        assert_round_trip(&message);
    }

    #[test]
    fn zeros_do_not_end_a_message() {
        for zeros in [1, 2, 600] {
            let mut message = b"before".repeat(5);
            message.resize(message.len() + zeros, 0);
            assert_round_trip(&message);
            message.extend(b"after");
            assert!(assert_round_trip(&message) < 30);
        }
    }

    #[test]
    fn only_longer_messages_have_blocks() {
        let message = b"again and ".repeat(FREE_BYTES / 10 + 1);
        for (length, has_blocks) in [(FREE_BYTES, false), (FREE_BYTES + 1, true)] {
            let message = &message[..length];
            assert_eq!(compress(message).0 == Codec::Blocks, has_blocks);
            assert_round_trip(message);
        }
    }

    #[test]
    fn long_messages_span_several_blocks() {
        let mut message = vec![0; 2 * BLOCK_BYTES + 5];
        message[BLOCK_BYTES - 3..][..12].copy_from_slice(b"over an edge");
        let length = assert_round_trip(&message);
        assert!(length <= 2 * BLOCK_BYTES / MAX_EXPANSION);
    }

    /// Any change of the predictions would make existing symbols unreadable.
    #[test]
    fn streams_never_change() {
        let mut message = b"Gate 12, seat 31A;\tboarding 18:45\r\n<ok/>\n".repeat(3);
        message.extend(noise(400));
        message.extend("A wise old owl sat in an oak. Größe: 5 µm".bytes());
        let (_, stream) = compress(&message);
        assert_eq!(
            (stream.len(), crc32fast::hash(&stream)),
            (468, 3_316_795_020)
        );
    }

    #[test]
    fn oversized_messages_are_refused() {
        let (codec, stream) = compress(&[0; 100_000]);
        assert_eq!(
            decompress(codec, &stream, 99_999),
            Err(QoolrError::MessageTooLarge { limit: 99_999 })
        );
    }

    #[test]
    fn invalid_streams_are_reported() {
        let mut too_dense = Vec::new();
        write_leb128(&mut too_dense, FREE_BYTES + 24 * MAX_EXPANSION);
        too_dense.extend([1; 20]);
        let mut missing_block = Vec::new();
        for length in [BLOCK_BYTES + 1, 5000] {
            write_leb128(&mut missing_block, length);
        }
        missing_block.extend([1; 4999]);
        for stream in [&[][..], &[0x80; 9], &too_dense, &missing_block] {
            assert_eq!(
                decompress(Codec::Blocks, stream, usize::MAX),
                Err(QoolrError::Decompression)
            );
        }
        let endless = compress_message(&vec![0; FREE_BYTES + 1]);
        assert_eq!(
            decompress_message(endless.1, &endless.0, usize::MAX),
            Err(QoolrError::Decompression)
        );
    }

    #[test]
    fn hostile_streams_decode_to_something_harmless() {
        let extremes = [vec![0; 60], vec![0xff; 60], vec![0xaa; 60]];
        for body in (0..20)
            .map(|seed| noise(60 + seed).split_off(seed))
            .chain(extremes)
        {
            for digit in [0, 30, 60].map(LastDigit) {
                let message = decompress(Codec::Mixed(digit), &body, 20_000);
                assert!(
                    message.is_ok()
                        || message == Err(QoolrError::MessageTooLarge { limit: 20_000 })
                );
            }
            let mut stream = Vec::new();
            write_leb128(&mut stream, 20_000);
            stream.extend(body);
            let message = decompress(Codec::Blocks, &stream, 20_000);
            assert!(message.is_ok_and(|message| message.len() == 20_000));
        }
    }

    #[test]
    fn codes_end_in_the_fewest_bytes() {
        let code = |low, high| {
            let (byte, digit) = Interval { low, high }.shortest_code();
            (byte, digit.value())
        };
        assert_eq!(code(0, 1 << 56), (None, 0));
        assert_eq!(code(1, u64::MAX), (None, 1));
        assert_eq!(code(0xfa << 56, u64::MAX), (None, 60));
        assert_eq!(code((0xfc << 56) + 1, u64::MAX), (Some(0xff), 0));
        assert_eq!(code((0x12 << 56) + 9, 0x13 << 56), (Some(0x13), 0));
    }

    #[test]
    fn digits_are_ordered_bytes() {
        let digits = (0..=u8::MAX).map_while(LastDigit::new).collect::<Vec<_>>();
        assert_eq!(digits.len(), usize::from(LastDigit::COUNT));
        assert!(
            digits
                .windows(2)
                .all(|pair| pair[0].byte() < pair[1].byte())
        );
        assert_eq!(LastDigit::new(LastDigit::COUNT), None);
    }

    #[test]
    fn leb128_numbers_round_trip() {
        for value in [0, 127, 128, 16_383, 16_384, MAX_COMPRESSED_BYTES] {
            let mut bytes = Vec::new();
            write_leb128(&mut bytes, value);
            assert_eq!(read_leb128(&bytes), Some((value, &[][..])));
        }
        assert_eq!(read_leb128(&[0xff; 5]), None);
        assert_eq!(read_leb128(&[0x80]), None);
    }

    #[test]
    fn only_random_bytes_skip_compression() {
        let random = |count: u64| {
            (0..count)
                .map(|index| mix(&[index]) as u8)
                .collect::<Vec<_>>()
        };
        for count in [512, 2048, 100_000] {
            assert!(is_random(&random(count)), "{count} bytes");
        }
        assert!(!is_random(&random(300)));
        assert!(!is_random(&random(600).repeat(2)));
        let counting = (0..5000).map(|index| index as u8).collect::<Vec<_>>();
        assert!(!is_random(&counting));
        let text = random(4000)
            .iter()
            .map(|byte| b'a' + byte % 26)
            .collect::<Vec<_>>();
        assert!(!is_random(&text));
        let mut walk = 0_u8;
        let walk = random(5000).into_iter().map(|byte| {
            walk = walk.wrapping_add(byte % 32);
            walk
        });
        assert!(!is_random(&walk.collect::<Vec<_>>()));
    }
}
