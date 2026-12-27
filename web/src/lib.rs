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

pub use decoder::{Code, Reading, decode, decode_pixels};
pub use encoder::Encoder;
#[cfg(feature = "stress")]
pub use stress::{Condition, Severity, StressTest, Trial};

use qoolr::Palette;
use wasm_bindgen::prelude::wasm_bindgen;

/// Shows the reason in the browser console if the module ever panics.
#[wasm_bindgen(start)]
fn start() {
    console_error_panic_hook::set_once();
}

/// Evenly spaced colors of a palette for menus.
///
/// # Arguments
///
/// * `name` - Name of a gradient, theme or categorical palette.
/// * `count` - Number of colors, at least 2. Categorical palettes ignore it.
///
/// # Returns
///
/// Colors such as `#14183c`, or nothing if there is no such palette.
#[wasm_bindgen(js_name = paletteSamples)]
#[must_use]
pub fn palette_samples(name: &str, count: usize) -> Vec<String> {
    let colors = Palette::samples(name, count).unwrap_or_default();
    colors.into_iter().map(hex).collect()
}

/// Color as CSS understands it.
fn hex([red, green, blue]: [u8; 3]) -> String {
    format!("#{red:02x}{green:02x}{blue:02x}")
}
