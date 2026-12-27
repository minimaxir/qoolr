//! Makes and reads qoolr codes in a web page.

#[cfg(feature = "stress")]
mod camera;
mod decoder;
mod encoder;
mod explain;
mod picture;
#[cfg(feature = "stress")]
mod scene;
#[cfg(feature = "stress")]
mod stress;

#[cfg(all(test, feature = "stress"))]
mod benches;
#[cfg(all(test, feature = "stress"))]
mod tests;

pub use decoder::{DecodedCode, DecodedImage, decode, decode_pixels};
pub use encoder::Encoder;
use encoder::{ORDER_STEPS, ordered};
#[cfg(feature = "stress")]
pub use stress::{Condition, Severity, StressTest, Trial};

use qoolr::Palette;
use wasm_bindgen::prelude::wasm_bindgen;

/// Shows the reason in the browser console if the module ever panics.
#[wasm_bindgen(start)]
fn start() {
    console_error_panic_hook::set_once();
}

/// Colors that codes with a palette have, for menus.
///
/// # Arguments
///
/// * `name` - Name of a gradient, theme or categorical palette.
/// * `count` - Number of colors: 2, 4, 8 or 16.
///
/// # Returns
///
/// Colors such as `#14183c`, or nothing if there is no such palette.
#[wasm_bindgen(js_name = paletteSamples)]
#[must_use]
pub fn palette_samples(name: &str, count: usize) -> Vec<String> {
    let line = Palette::samples(name, ORDER_STEPS).unwrap_or_default();
    let palette = format!("{name}{count}").parse::<Palette>();
    palette.map_or_else(|_| Vec::new(), |palette| ordered(&palette, &line))
}

/// Color as CSS understands it.
fn hex([red, green, blue]: [u8; 3]) -> String {
    format!("#{red:02x}{green:02x}{blue:02x}")
}
