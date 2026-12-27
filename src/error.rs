//! Error type shared by encoding and decoding.

/// Result alias used throughout the crate.
pub type QoolrResult<T> = Result<T, QoolrError>;

/// Reasons a code could not be created or read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum QoolrError {
    /// The message does not fit in the requested or largest code.
    #[error("message of {length} bytes exceeds the {capacity}-byte capacity")]
    MessageTooLong {
        /// Bytes that had to be stored, after compression.
        length: usize,
        /// Largest number of bytes that fits under the requested configuration.
        capacity: usize,
    },
    /// No code has the requested number of squares per side.
    #[error("no code has {side} squares per side")]
    UnsupportedSize {
        /// Requested squares per side.
        side: usize,
    },
    /// The colors cannot be told apart reliably.
    #[error("unusable palette: {reason}")]
    InvalidPalette {
        /// The requirement that is not met.
        reason: &'static str,
    },
    /// The drawing would have too many pixels.
    #[error("an image of {width}x{height} pixels is too large")]
    ImageTooLarge {
        /// Width in pixels.
        width: u64,
        /// Height in pixels.
        height: u64,
    },
    /// The drawing cannot be made this small.
    #[error("{limit} pixels are too few for {needed} squares per side")]
    ImageTooSmall {
        /// Requested number of pixels per side.
        limit: u32,
        /// Squares per side, margin included.
        needed: usize,
    },
    /// The logo hides more than the error correction can safely replace.
    #[error("a logo on {percent}% of the code is too large, the limit is {limit}%")]
    LogoTooLarge {
        /// Share of the squares hidden by the logo, in percent.
        percent: u8,
        /// Largest allowed share in percent.
        limit: u8,
    },
    /// The logo has no room, because its share is too small or its picture too narrow or empty.
    #[error("the logo does not fit into {percent}% of the code")]
    LogoTooSmall {
        /// Share of the squares that the logo may hide, in percent.
        percent: u8,
    },
    /// The code could not be read as it was to be drawn.
    #[error(
        "the drawing is unreadable; use more pixels per square, a smaller logo, a fainter \
         watermark or picture, a wider shape, solid squares or more error correction"
    )]
    UnreadableDrawing,
    /// No code was found in the image.
    #[error("no code was found in the image")]
    NotFound,
    /// A code was found, but too much of it was damaged to recover the message.
    #[error("a code was found but its message could not be recovered")]
    Unreadable,
    /// The code is intact, but was made by another version of this crate.
    #[error("the code uses an unknown content type {tag:#04x}")]
    UnsupportedContent {
        /// First byte of the frame, which names the content type.
        tag: u8,
    },
    /// The compressed content is invalid.
    #[error("the compressed content is invalid")]
    Decompression,
    /// The message is longer than the caller allows.
    #[error("the message is longer than the limit of {limit} bytes")]
    LimitExceeded {
        /// Configured limit in bytes.
        limit: usize,
    },
    /// The name of a file is a path or could not be used safely.
    #[error("file names have 1 to 255 bytes and no slashes, colons or invisible characters")]
    InvalidFileName,
    /// The type of a file is not written like `text/plain`.
    #[error("media types are written like text/plain, with at most 127 characters")]
    InvalidMediaType,
    /// No icon for a [`Shape`](crate::Shape) has this name.
    #[error("there is no icon named {name}")]
    UnknownIcon {
        /// The requested name.
        name: String,
    },
    /// The picture for a [`Shape`](crate::Shape) shows no silhouette.
    #[error("the picture for the shape is empty")]
    EmptyShape,
    /// Too little of the code is visible through its shape.
    #[error("the shape leaves too little of the code; use a wider one or a larger code")]
    ShapeTooNarrow,
}
