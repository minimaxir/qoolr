//! What goes into a symbol: bytes and, if they are a file, its name and type.
//!
//! The content of a described message follows a line of text:
//!
//! ```text
//! variable  file name, if any
//! 0 or 1    tab, if there is a media type
//! variable  media type, if any
//! 1 byte    line feed
//! ```

use std::borrow::Cow;
use std::fmt;

use crate::error::{QoolrError, QoolrResult};
use crate::message::ByteCount;

/// Longest file name in bytes, as in common file systems.
const MAX_NAME_BYTES: usize = 255;
/// Longest media type in bytes.
const MAX_TYPE_BYTES: usize = 127;
/// Longest description, including the tab and the line feed.
pub(crate) const MAX_DESCRIPTION_BYTES: usize = MAX_NAME_BYTES + MAX_TYPE_BYTES + 2;
const SEPARATOR: char = '\t';
const END: u8 = b'\n';

/// A message to encode: text, bytes, or a file with its name and type.
///
/// Text and bytes convert into a payload, so functions that take one can be called with them
/// directly.
///
/// # Examples
///
/// ```
/// use qoolr::{Payload, QoolrConfig, decode_image, encode_bytes};
///
/// let file = Payload::from(b"%PDF-1.7").with_file_name("ticket.pdf")?;
/// let symbol = encode_bytes(file, &QoolrConfig::new())?;
/// let decoded = decode_image(&symbol.drawing().to_image()?.into())?;
/// assert_eq!(decoded.message(), b"%PDF-1.7");
/// assert_eq!(decoded.file_name(), Some("ticket.pdf"));
/// # Ok::<(), qoolr::QoolrError>(())
/// ```
#[derive(Clone, PartialEq, Eq)]
#[must_use]
pub struct Payload<'a> {
    content: Cow<'a, [u8]>,
    file_name: Option<&'a str>,
    media_type: Option<&'a str>,
}

impl fmt::Debug for Payload<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Payload")
            .field("content", &ByteCount(&self.content))
            .finish_non_exhaustive()
    }
}

impl<'a, T: AsRef<[u8]> + ?Sized> From<&'a T> for Payload<'a> {
    fn from(content: &'a T) -> Self {
        Cow::Borrowed(content.as_ref()).into()
    }
}

impl From<Vec<u8>> for Payload<'_> {
    fn from(content: Vec<u8>) -> Self {
        Cow::<[u8]>::Owned(content).into()
    }
}

impl<'a> From<Cow<'a, [u8]>> for Payload<'a> {
    fn from(content: Cow<'a, [u8]>) -> Self {
        Self {
            content,
            file_name: None,
            media_type: None,
        }
    }
}

impl<'a> Payload<'a> {
    /// Stores the name that readers save the content under. It takes about as many bytes of the
    /// capacity as it has letters.
    ///
    /// # Errors
    ///
    /// Returns [`QoolrError::InvalidFileName`] for paths and for names that readers could not
    /// use safely. Names have at most 255 bytes and no slashes, colons or invisible characters.
    pub fn with_file_name(mut self, name: &'a str) -> QoolrResult<Self> {
        self.file_name = Some(checked_name(name)?);
        Ok(self)
    }

    /// Stores what kind of content this is, such as `application/json`. Files with a name rarely
    /// need it, because the extension tells the same.
    ///
    /// # Errors
    ///
    /// Returns [`QoolrError::InvalidMediaType`] unless there is text on both sides of a slash and
    /// at most 127 ASCII characters in all.
    pub fn with_media_type(mut self, media_type: &'a str) -> QoolrResult<Self> {
        self.media_type = Some(checked_type(media_type)?);
        Ok(self)
    }

    /// True if the content follows a description.
    pub(crate) fn is_described(&self) -> bool {
        self.file_name.is_some() || self.media_type.is_some()
    }

    /// The description, if there is one, and the content.
    pub(crate) fn to_bytes(&self) -> Cow<'_, [u8]> {
        if !self.is_described() {
            return Cow::Borrowed(&self.content);
        }
        let mut bytes = Vec::with_capacity(MAX_DESCRIPTION_BYTES + self.content.len());
        bytes.extend(self.file_name.unwrap_or_default().bytes());
        if let Some(media_type) = self.media_type {
            bytes.push(SEPARATOR as u8);
            bytes.extend(media_type.bytes());
        }
        bytes.push(END);
        bytes.extend_from_slice(&self.content);
        bytes.into()
    }
}

/// What a message says about itself.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Description {
    pub(crate) file_name: Option<String>,
    pub(crate) media_type: Option<String>,
}

impl Description {
    /// Removes the description from the beginning of a described message.
    ///
    /// # Errors
    ///
    /// Returns [`QoolrError::InvalidFileName`] or [`QoolrError::InvalidMediaType`] for those that
    /// [`Payload`] refuses, and [`QoolrError::Decompression`] if there is no description.
    pub(crate) fn split_from(message: &mut Vec<u8>) -> QoolrResult<Self> {
        let end = message.iter().take(MAX_DESCRIPTION_BYTES);
        let end = end.copied().position(|byte| byte == END);
        let line = end.and_then(|end| str::from_utf8(&message[..end]).ok());
        let line = line.ok_or(QoolrError::Decompression)?;
        let (name, media_type) = match line.split_once(SEPARATOR) {
            Some((name, media_type)) => (name, Some(checked_type(media_type)?)),
            None => (line, None),
        };
        // Only a media type can stand alone.
        let is_nameless = name.is_empty() && media_type.is_some();
        let description = Self {
            file_name: (!is_nameless)
                .then(|| checked_name(name).map(str::to_owned))
                .transpose()?,
            media_type: media_type.map(str::to_owned),
        };
        message.drain(..=line.len());
        Ok(description)
    }
}

/// Returns `name` if it can only stand for a file in the folder where it is saved, and looks like
/// what it is.
fn checked_name(name: &str) -> QoolrResult<&str> {
    let is_safe = !matches!(name, "" | "." | "..")
        && name.len() <= MAX_NAME_BYTES
        && !name.contains(|letter: char| {
            matches!(
                letter,
                // Colons name drives and hidden streams on Windows.
                '/' | '\\' | ':'
                // Marks that change the direction of text can disguise the extension.
                | '\u{61c}' | '\u{200e}' | '\u{200f}'
                | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
            ) || letter.is_control()
        });
    is_safe.then_some(name).ok_or(QoolrError::InvalidFileName)
}

fn checked_type(media_type: &str) -> QoolrResult<&str> {
    let is_valid = media_type.len() <= MAX_TYPE_BYTES
        && media_type.bytes().all(|byte| matches!(byte, b' '..=b'~'))
        && media_type
            .split_once('/')
            .is_some_and(|(kind, name)| !kind.is_empty() && !name.is_empty());
    is_valid
        .then_some(media_type)
        .ok_or(QoolrError::InvalidMediaType)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(bytes: &[u8]) -> QoolrResult<(Description, Vec<u8>)> {
        let mut message = bytes.to_vec();
        Description::split_from(&mut message).map(|description| (description, message))
    }

    #[test]
    fn descriptions_are_split_from_the_content() {
        for name in [None, Some("notes.txt"), Some(" größe, 東京 (1).tar.gz")] {
            for media_type in [None, Some("text/plain; charset=utf-8")] {
                for content in [&b""[..], b"\n\t\0", b"a\nb"] {
                    let mut payload = Payload::from(content);
                    if let Some(name) = name {
                        payload = payload.with_file_name(name).expect("a valid name");
                    }
                    if let Some(media_type) = media_type {
                        payload = payload.with_media_type(media_type).expect("a valid type");
                    }
                    let bytes = payload.to_bytes();
                    if !payload.is_described() {
                        assert_eq!(bytes, content);
                        continue;
                    }
                    let expected = Description {
                        file_name: name.map(str::to_owned),
                        media_type: media_type.map(str::to_owned),
                    };
                    assert_eq!(split(&bytes), Ok((expected, content.to_vec())));
                }
            }
        }
    }

    #[test]
    fn names_cannot_leave_their_folder_or_deceive() {
        let long = "n".repeat(MAX_NAME_BYTES + 1);
        for name in [
            "",
            ".",
            "..",
            "../a",
            "/etc/passwd",
            "a\\b",
            "C:a",
            "a\0b",
            "a\x1b[2J",
            "invoice\u{202e}fdp.exe",
            &long,
        ] {
            let payload = Payload::from("a").with_file_name(name);
            assert_eq!(payload, Err(QoolrError::InvalidFileName), "{name:?}");
            let message = [name.as_bytes(), b"\na"].concat();
            assert!(split(&message).is_err(), "{name:?}");
        }
        let longest = &long[1..];
        assert!(Payload::from("a").with_file_name(longest).is_ok());
        assert!(split(format!("{longest}\ta/b\n").as_bytes()).is_ok());
    }

    #[test]
    fn media_types_have_two_parts() {
        let refused = |media_type| {
            Payload::from("a").with_media_type(media_type) == Err(QoolrError::InvalidMediaType)
        };
        for media_type in ["", "text", "/plain", "text/", "text/pl\u{e4}in"] {
            assert!(refused(media_type), "{media_type:?}");
            assert_eq!(
                split(format!("a\t{media_type}\n").as_bytes()),
                Err(QoolrError::InvalidMediaType)
            );
        }
        assert!(refused("a/b\nc"));
    }

    #[test]
    fn messages_without_a_description_are_invalid() {
        let endless = [b'a'; MAX_DESCRIPTION_BYTES + 1];
        for message in [&b""[..], b"notes.txt", b"\xff\n", &endless] {
            assert_eq!(split(message), Err(QoolrError::Decompression));
        }
    }

    #[test]
    fn debug_output_hides_the_content() {
        let text = format!("{:?}", Payload::from("hello"));
        assert!(
            text.contains("5 bytes") && !text.contains("hello"),
            "{text}"
        );
    }
}
