//! Python exceptions.

use image::ImageError;
use pyo3::exceptions::{PyException, PyValueError};
use pyo3::{PyErr, create_exception};

create_exception!(
    qoolr,
    QoolrError,
    PyException,
    "A code could not be created or read."
);
create_exception!(
    qoolr,
    MessageTooLongError,
    QoolrError,
    "The message does not fit in the requested or largest code."
);
create_exception!(
    qoolr,
    NotFoundError,
    QoolrError,
    "No code was found in the image."
);
create_exception!(
    qoolr,
    UnreadableError,
    QoolrError,
    "A code was found, but too much of it was damaged to recover the message."
);

impl From<crate::QoolrError> for PyErr {
    fn from(error: crate::QoolrError) -> Self {
        let message = error.to_string();
        match error {
            crate::QoolrError::MessageTooLong { .. } => MessageTooLongError::new_err(message),
            crate::QoolrError::NotFound => NotFoundError::new_err(message),
            crate::QoolrError::Unreadable => UnreadableError::new_err(message),
            _ => QoolrError::new_err(message),
        }
    }
}

/// Describes an image file that cannot be read or written.
pub(super) fn image_error(error: ImageError) -> PyErr {
    match error {
        ImageError::IoError(error) => error.into(),
        error => PyValueError::new_err(error.to_string()),
    }
}
