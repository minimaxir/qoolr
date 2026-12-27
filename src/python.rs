//! Python module `qoolr`.
//!
//! Drawing, encoding and decoding release the interpreter lock, so Python threads can do them
//! in parallel.

mod convert;
mod decode;
mod draw;
mod encode;
mod error;

use std::ffi::OsString;

use pyo3::prelude::*;

/// Runs the command line and returns the exit code.
#[pyfunction]
fn main(py: Python<'_>) -> PyResult<u8> {
    let arguments = py
        .import("sys")?
        .getattr("argv")?
        .extract::<Vec<OsString>>()?;
    // The interpreter could only react to Ctrl+C after the program is done.
    let signal = py.import("signal")?;
    signal.call_method1(
        "signal",
        (signal.getattr("SIGINT")?, signal.getattr("SIG_DFL")?),
    )?;
    Ok(py.detach(|| crate::cli::run(arguments)))
}

/// Square color codes that hold kilobytes and survive photos, damage and cropping.
#[pymodule]
mod qoolr {
    use pyo3::prelude::*;

    /// Version of the package.
    #[pymodule_export]
    #[allow(non_upper_case_globals)]
    const __version__: &str = env!("CARGO_PKG_VERSION");

    /// Adds what is not meant for programs that import the module.
    #[pymodule_init]
    fn init(module: &Bound<'_, PyModule>) -> PyResult<()> {
        module.setattr("_main", wrap_pyfunction!(super::main, module)?)
    }

    #[pymodule_export]
    use super::decode::{
        DecodedCode, DecodedImage, UnreadableCode, decode, decode_all, decode_burst,
    };
    #[pymodule_export]
    use super::draw::{Code, Logo, Style, Watermark};
    #[pymodule_export]
    use super::encode::{
        Palette, Picture, QoolrConfig, Shape, capacity_bytes, encode, side_for_footprint,
    };
    #[pymodule_export]
    use super::error::{MessageTooLongError, NotFoundError, QoolrError, UnreadableError};
}
