//! Codes whose squares form a picture.
#![allow(missing_docs)]

#[allow(dead_code)]
mod support;

use qoolr::image::{Rgba, RgbaImage};
use qoolr::{
    ErrorCorrection, Palette, Picture, QoolrConfig, QoolrError, Shape, SquareStyle, decode_image,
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

/// Ellipse that covers most of the code.
fn egg() -> Shape {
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
    Shape::from_picture(&outline).expect("a compact shape")
}

#[test]
fn pictures_survive_photos() {
    let sunset = sunset();
    let own = Palette::from_picture(&sunset, 3).expect("a colorful picture");
    let named = ["rgb8", "magma8", "viridis8", "sunset4"].map(|name| name.parse().expect(name));
    for (seed, palette) in (40..).zip(named.into_iter().chain([own])) {
        for shape in [None, Some(egg())] {
            let message = Rng::new(seed).bytes(60);
            let mut config = QoolrConfig::new().with_palette(palette);
            if let Some(shape) = shape {
                config = config.with_shape(shape);
            }
            let code = encode_picture(&message, &config, &Picture::new(&sunset));
            let code = code.expect("the message fits");
            let image = code.drawing().to_image().expect("readable");
            let camera = Camera {
                footprint: 2.7 * code.side() as f32,
                rotation: 30.0 * seed as f32,
                tilt: 10.0,
                seed,
                ..Camera::default()
            };
            let found = decode_image(&photograph(&image, &camera).into());
            let found = found.unwrap_or_else(|error| panic!("{palette:?}: {error}"));
            assert_eq!(found.message(), message);
        }
    }
}

#[test]
fn long_messages_are_read_from_photos() {
    let sunset = sunset();
    for (seed, length) in (60..).zip([1000, 2000, 4000]) {
        for palette in ["rgb8", "sunset8"] {
            let message = Rng::new(seed).bytes(length);
            let config = QoolrConfig::new().with_palette(palette.parse().expect("a known name"));
            let code = encode_picture(&message, &config, &Picture::new(&sunset));
            let code = code.expect("the message fits");
            let image = code.drawing().to_image().expect("readable");
            let camera = Camera {
                footprint: 2.7 * code.side() as f32,
                rotation: 100.0,
                seed,
                ..Camera::default()
            };
            for photo in [photograph(&image, &camera), image] {
                let found = decode_image(&photo.into());
                let found = found.unwrap_or_else(|error| panic!("{palette} {length}: {error}"));
                assert_eq!(found.message(), message);
            }
        }
    }
}

#[test]
fn unreadable_pictures_are_refused() {
    let sunset = sunset();
    let config = QoolrConfig::new()
        .with_palette("viridis16".parse().expect("a known name"))
        .with_error_correction(ErrorCorrection::Low);
    let picture = Picture::new(&sunset).with_strength(1.0);
    let code = encode_picture("hi", &config, &picture).expect("it fits");
    let refusal = Some(QoolrError::UnreadableDrawing);
    assert_eq!(code.drawing().to_image().err(), refusal);
    assert_eq!(code.drawing().to_svg(false).err(), refusal);
    let plain = encode_bytes("hi", &config).expect("it fits");
    assert!(plain.drawing().to_image().is_ok());
}

#[test]
fn pictures_combine_with_shapes_and_vectors() {
    let sunset = sunset();
    let config = QoolrConfig::new();
    let code = encode_picture("hi", &config, &Picture::new(&sunset)).expect("it fits");
    for shape in [SquareStyle::Fluid, SquareStyle::Dots, SquareStyle::Rounded] {
        let drawing = code.drawing().with_square_style(shape);
        let found = decode_image(&drawing.to_image().expect("readable").into());
        assert_eq!(found.expect("readable").message_text(), Some("hi"));
    }
    let svg = code.drawing().to_svg(false).expect("readable");
    let plain = encode_bytes("hi", &config.with_side(code.side())).expect("it fits");
    let plain = plain.drawing().to_svg(false).expect("readable");
    let colors = |svg: &str| svg.matches("<path").count();
    assert!(colors(&svg) > 2 * colors(&plain));
}
