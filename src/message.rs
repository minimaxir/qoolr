//! Messages as they come out of symbols.

use std::fmt;

use crate::codec::decompress;
use crate::error::{QoolrError, QoolrResult};
use crate::frame::Package;
use crate::payload::{Description, MAX_DESCRIPTION_BYTES};

/// Stands in for the content of a message in debug output, which may end up in logs.
pub(crate) struct ByteCount<'a>(pub(crate) &'a [u8]);

impl fmt::Debug for ByteCount<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} bytes", self.0.len())
    }
}

/// A complete message.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Message {
    bytes: Vec<u8>,
    description: Description,
}

impl fmt::Debug for Message {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Message")
            .field("bytes", &ByteCount(&self.bytes))
            .finish_non_exhaustive()
    }
}

impl Message {
    /// Decompresses the message and splits off its description.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`decompress`] and [`Description::split_from`].
    pub(crate) fn unpack(package: &Package, limit: usize) -> QoolrResult<Self> {
        let content_type = package.content_type;
        let too_large = QoolrError::MessageTooLarge { limit };
        // The limit is for the content alone.
        let room = if content_type.is_described {
            MAX_DESCRIPTION_BYTES
        } else {
            0
        };
        let mut bytes = decompress(
            content_type.codec,
            &package.stream,
            limit.saturating_add(room),
        )
        .map_err(|error| match error {
            QoolrError::MessageTooLarge { .. } => too_large.clone(),
            other => other,
        })?;
        let description = if content_type.is_described {
            Description::split_from(&mut bytes)?
        } else {
            Description::default()
        };
        if bytes.len() > limit {
            return Err(too_large);
        }
        Ok(Self { bytes, description })
    }

    /// The message.
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Consumes the result and returns the message.
    pub(crate) fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// The message as text, or `None` if it is not valid UTF-8.
    pub(crate) fn text(&self) -> Option<&str> {
        str::from_utf8(&self.bytes).ok()
    }

    /// Name of the file that the message holds.
    pub(crate) fn file_name(&self) -> Option<&str> {
        self.description.file_name.as_deref()
    }

    /// Kind of content.
    pub(crate) fn media_type(&self) -> Option<&str> {
        self.description.media_type.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encode::pack;
    use crate::payload::Payload;

    #[test]
    fn messages_are_unpacked_within_the_limit() {
        let package = pack(b"hello", false);
        let message = Message::unpack(&package, 5).expect("the message is valid");
        assert_eq!(
            (message.bytes(), message.text()),
            (&b"hello"[..], Some("hello"))
        );
        assert_eq!(message.into_bytes(), b"hello");
        assert_eq!(
            Message::unpack(&package, 4),
            Err(QoolrError::MessageTooLarge { limit: 4 })
        );
        let binary = Message::unpack(&pack(b"\xff", false), 5).expect("the message is valid");
        assert_eq!(binary.text(), None);
    }

    #[test]
    fn names_do_not_count_toward_the_limit() {
        let name = "n".repeat(200);
        for may_compress in [false, true] {
            let payload = Payload::from("hello hello hello").with_file_name(&name);
            let payload = payload.and_then(|payload| payload.with_media_type("text/plain"));
            let package = pack(payload.expect("a valid description"), may_compress);
            let message = Message::unpack(&package, 17).expect("the message is valid");
            assert_eq!(message.bytes(), b"hello hello hello");
            assert_eq!(message.file_name(), Some(&name[..]));
            assert_eq!(message.media_type(), Some("text/plain"));
            for limit in [0, 16] {
                assert_eq!(
                    Message::unpack(&package, limit),
                    Err(QoolrError::MessageTooLarge { limit })
                );
            }
        }
    }

    #[test]
    fn debug_output_hides_the_content() {
        let message = Message::unpack(&pack(b"hello", false), 5).expect("the message is valid");
        let text = format!("{message:?}");
        assert!(
            text.contains("5 bytes") && !text.contains("hello"),
            "{text}"
        );
    }
}
