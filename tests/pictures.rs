//! Symbols whose modules form a picture.
#![allow(missing_docs)]

#[allow(dead_code)]
mod support;

use qoolr::image::{Rgba, RgbaImage};
use qoolr::{
    Mask, ModuleShape, Palette, Picture, QoolrConfig, QoolrError, Redundancy, decode_image,
    encode_bytes, encode_picture,
};
use support::camera::{Camera, Rng, photograph};

/// A sun over hills.
fn sunset() -> RgbaImage {
    RgbaImage::from_fn(400, 400, |x, y| {
        let (x, y) = (x as f32 / 400.0, y as f32 / 400.0);
        let is_hill = y > 0.7 - 0.1 * (7.0 * x).sin();
        let is_sun = (x - 0.6).hypot(y - 0.4) < 0.17;
        let sky = [60.0 + 190.0 * y, 40.0 + 130.0 * y, 120.0 - 40.0 * y];
        let [r, g, b] = match (is_hill, is_sun) {
            (true, _) => [40, 20, 60],
            (false, true) => [255, 240, 170],
            (false, false) => sky.map(|value| value as u8),
        };
        Rgba([r, g, b, 255])
    })
}

/// Ellipse that covers most of the symbol.
fn egg() -> Mask {
    let outline = RgbaImage::from_fn(200, 200, |x, y| {
        let (x, y) = (x as f32 - 100.0, y as f32 - 100.0);
        Rgba([
            0,
            0,
            0,
            if (x / 80.0).hypot(y / 98.0) < 1.0 {
                255
            } else {
                0
            },
        ])
    });
    Mask::from_picture(&outline).expect("a compact shape")
}

#[test]
fn pictures_survive_photos() {
    let sunset = sunset();
    let own = Palette::from_picture(&sunset, 3).expect("a colorful picture");
    let named = ["rgb8", "magma8", "viridis8", "sunset4"].map(|name| name.parse().expect(name));
    for (seed, palette) in (40..).zip(named.into_iter().chain([own])) {
        for mask in [None, Some(egg())] {
            let payload = Rng::new(seed).bytes(60);
            let mut config = QoolrConfig::new().with_palette(palette);
            if let Some(mask) = mask {
                config = config.with_mask(mask);
            }
            let symbol = encode_picture(&payload, &config, &Picture::new(&sunset));
            let symbol = symbol.expect("the payload fits");
            let image = symbol.drawing().to_image().expect("readable");
            let camera = Camera {
                footprint: 2.7 * symbol.side_modules() as f32,
                rotation: 30.0 * seed as f32,
                tilt: 10.0,
                seed,
                ..Camera::default()
            };
            let found = decode_image(&photograph(&image, &camera).into());
            let found = found.unwrap_or_else(|error| panic!("{palette:?}: {error}"));
            assert_eq!(found.message(), payload);
        }
    }
}

#[test]
fn long_messages_are_read_from_photos() {
    let sunset = sunset();
    for (seed, length) in (60..).zip([1000, 2000, 4000]) {
        for palette in ["rgb8", "sunset8"] {
            let payload = Rng::new(seed).bytes(length);
            let config = QoolrConfig::new().with_palette(palette.parse().expect("a known name"));
            let symbol = encode_picture(&payload, &config, &Picture::new(&sunset));
            let symbol = symbol.expect("the payload fits");
            let image = symbol.drawing().to_image().expect("readable");
            let camera = Camera {
                footprint: 2.7 * symbol.side_modules() as f32,
                rotation: 100.0,
                seed,
                ..Camera::default()
            };
            for photo in [photograph(&image, &camera), image] {
                let found = decode_image(&photo.into());
                let found = found.unwrap_or_else(|error| panic!("{palette} {length}: {error}"));
                assert_eq!(found.message(), payload);
            }
        }
    }
}

#[test]
fn unreadable_pictures_are_refused() {
    let sunset = sunset();
    let config = QoolrConfig::new()
        .with_palette("viridis16".parse().expect("a known name"))
        .with_redundancy(Redundancy::Low);
    let picture = Picture::new(&sunset).with_strength(1.0);
    let symbol = encode_picture("hi", &config, &picture).expect("it fits");
    let refusal = Some(QoolrError::UnreadableDrawing);
    assert_eq!(symbol.drawing().to_image().err(), refusal);
    assert_eq!(symbol.drawing().to_svg().err(), refusal);
    let plain = encode_bytes("hi", &config).expect("it fits");
    assert!(plain.drawing().to_image().is_ok());
}

#[test]
fn pictures_combine_with_shapes_and_vectors() {
    let sunset = sunset();
    let config = QoolrConfig::new();
    let symbol = encode_picture("hi", &config, &Picture::new(&sunset)).expect("it fits");
    for shape in [ModuleShape::Fluid, ModuleShape::Dots, ModuleShape::Tiles] {
        let drawing = symbol.drawing().with_shape(shape);
        let found = decode_image(&drawing.to_image().expect("readable").into());
        assert_eq!(found.expect("readable").message_text(), Some("hi"));
    }
    let svg = symbol.drawing().to_svg().expect("readable");
    let plain =
        encode_bytes("hi", &config.with_side_modules(symbol.side_modules())).expect("it fits");
    let plain = plain.drawing().to_svg().expect("readable");
    let colors = |svg: &str| svg.matches("<path").count();
    assert!(colors(&svg) > 2 * colors(&plain));
}
