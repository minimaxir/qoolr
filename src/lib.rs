//! High-capacity color codes that survive photos, damage and cropping.

mod burst;
#[cfg(feature = "cli")]
#[doc(hidden)]
pub mod cli;
mod codec;
mod config;
mod constellation;
mod cover;
mod decode;
mod detect;
mod encode;
mod equalize;
mod error;
mod evidence;
mod frame;
mod geometry;
mod glance;
mod grid;
mod hash;
mod layout;
mod ldpc;
mod linear;
mod locate;
mod lossless;
mod message;
mod mixer;
mod mixing;
mod mosaic;
mod open;
mod overlay;
mod palette;
mod parallel;
mod pose;
mod pyramid;
#[cfg(feature = "python")]
mod python;
mod render;
mod rescue;
mod sample;
mod shade;
mod shape;
mod steer;
mod tables;
mod trust;
mod unpacked;

/// Gradients for [`Palette::gradient`].
pub use colorous;
pub use config::{ErrorCorrection, QoolrConfig, capacity_bytes, side_for_footprint};
pub use decode::{
    Corners, DecodeOptions, DecodedCode, DecodedImage, UnreadableCode, decode_all, decode_burst,
    decode_image,
};
pub use encode::{Code, encode_bytes, encode_image};
pub use error::{QoolrError, QoolrResult};
/// Image types used by this crate.
pub use image;
pub use layout::SIDES;
pub use message::Message;
pub use mosaic::{Picture, encode_picture};
pub use open::open_image;
pub use overlay::{Logo, LogoPosition};
pub use palette::{Palette, parse_color};
pub use render::{Drawing, SquareStyle};
pub use shape::Shape;

/// Compiles the examples of the read-me.
#[cfg(all(doctest, feature = "icons"))]
#[doc = include_str!("../README.md")]
struct ReadMe;
