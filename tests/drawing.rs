//! Decorated symbols in simulated photos, and drawing limits.
#![allow(missing_docs)]

#[allow(dead_code)]
mod support;

use qoolr::image::{RgbImage, Rgba, RgbaImage};
use qoolr::{
    Drawing, Logo, LogoPosition, ModuleShape, Palette, QoolrConfig, QoolrError, QoolrResult,
    Symbol, decode_image, encode_bytes,
};
use support::camera::{Camera, Rng, photograph};

fn ring() -> RgbaImage {
    RgbaImage::from_fn(120, 120, |x, y| {
        let radius = (x as f32 - 59.5).hypot(y as f32 - 59.5);
        match radius {
            0.0..25.0 => Rgba([255, 200, 40, 255]),
            25.0..58.0 => Rgba([20, 90, 200, 255]),
            _ => Rgba([0; 4]),
        }
    })
}

/// Draws symbols with the default redundancy, photographs each and decodes it.
fn assert_survives(camera: &Camera, draw: impl Fn(&Symbol) -> QoolrResult<RgbImage>) {
    for (seed, palette, bytes) in [(0, "rgb8", 1600), (1, "rgb8", 2048), (2, "viridis4", 1100)] {
        let payload = Rng::new(40 + seed).bytes(bytes);
        let palette = palette.parse::<Palette>().expect("a known palette");
        let config = QoolrConfig::new()
            .with_side_modules(112)
            .with_palette(palette);
        let symbol = encode_bytes(&payload, &config).expect("the payload fits");
        let image = draw(&symbol).expect("drawable");
        let camera = Camera {
            rotation: 25.0 + 100.0 * seed as f32,
            seed,
            ..camera.clone()
        };
        let photo = photograph(&image, &camera).into();
        let decoded = decode_image(&photo).unwrap_or_else(|error| panic!("seed {seed}: {error}"));
        assert_eq!(decoded.message(), payload, "seed {seed}");
    }
}

#[test]
fn shapes_survive_poor_photos() {
    for shape in [ModuleShape::Fluid, ModuleShape::Dots] {
        assert_survives(
            &Camera {
                footprint: 300.0,
                ..Camera::poor()
            },
            |symbol| symbol.drawing().with_shape(shape).to_image(),
        );
    }
}

#[test]
fn dark_backgrounds_survive_ordinary_photos() {
    assert_survives(&Camera::default(), |symbol| {
        symbol
            .drawing()
            .with_shape(ModuleShape::Dots)
            .with_margin_color([0; 3])
            .to_image()
    });
}

#[test]
fn logos_survive_photos() {
    let picture = ring();
    for position in [LogoPosition::Center, LogoPosition::BottomRight] {
        assert_survives(&Camera::default(), |symbol| {
            let logo = Logo::new(&picture).with_position(position);
            symbol.drawing().with_logo(logo).to_image()
        });
    }
}

#[test]
fn large_logos_work_up_close() {
    let picture = ring();
    let camera = Camera {
        footprint: 450.0,
        ..Camera::default()
    };
    assert_survives(&camera, |symbol| {
        let logo = Logo::new(&picture).with_share(0.13);
        symbol.drawing().with_logo(logo).to_image()
    });
}

#[test]
fn backdrops_survive_photos() {
    let picture = RgbaImage::from_fn(90, 60, |x, y| {
        let is_light = (x as f32 / 9.0).sin() + (y as f32 / 7.0).cos() > 0.0;
        Rgba(if is_light {
            [250, 220, 90, 255]
        } else {
            [30, 40, 120, 255]
        })
    });
    for (camera, opacity) in [(Camera::default(), 0.25), (Camera::poor(), 0.15)] {
        assert_survives(&camera, |symbol| {
            symbol.drawing().with_backdrop(&picture, opacity).to_image()
        });
    }
    let symbol = encode_bytes("hidden", &QoolrConfig::new()).expect("the message fits");
    for opacity in [0.97, f32::INFINITY] {
        let drawing = symbol.drawing().with_backdrop(&picture, opacity);
        assert_eq!(drawing.to_image(), Err(QoolrError::UnreadableDrawing));
        assert_eq!(drawing.to_svg(), Err(QoolrError::UnreadableDrawing));
    }
}

#[test]
fn every_shape_reads_at_every_scale() {
    let symbol = encode_bytes("scale", &QoolrConfig::new()).expect("the message fits");
    for shape in [
        ModuleShape::Square,
        ModuleShape::Fluid,
        ModuleShape::Dots,
        ModuleShape::Tiles,
        ModuleShape::Diamonds,
    ] {
        for pixels in [2, 3, 5, 8, 17, 40] {
            let image = symbol
                .drawing()
                .with_shape(shape)
                .with_module_pixels(pixels)
                .to_image()
                .expect("drawable");
            let decoded = decode_image(&image.into())
                .unwrap_or_else(|error| panic!("{shape:?} at {pixels}: {error}"));
            assert_eq!(decoded.message_text(), Some("scale"));
        }
    }
}

#[test]
fn drawings_read_back_at_every_size() {
    let shapes = [
        ModuleShape::Tiles,
        ModuleShape::Square,
        ModuleShape::Dots,
        ModuleShape::Diamonds,
    ];
    for side in [22, 28, 34, 40, 58, 112] {
        let config = QoolrConfig::new().with_side_modules(side);
        let symbol = encode_bytes("read back", &config).expect("the message is short");
        for (pixels, shape) in [2, 7, 8, 33].into_iter().zip(shapes) {
            let drawing = symbol
                .drawing()
                .with_shape(shape)
                .with_module_pixels(pixels);
            for image in [
                drawing.to_image().expect("drawable").into(),
                drawing.to_transparent_image().expect("drawable").into(),
            ] {
                let read = drawing.read_back(&image);
                assert_eq!(read, Ok(b"read back".to_vec()), "{side} at {pixels}");
            }
        }
    }
}

#[test]
fn other_images_do_not_read_back() {
    let symbol = encode_bytes("read back", &QoolrConfig::new()).expect("the message is short");
    let drawing = symbol.drawing();
    for side in [1, 768] {
        let blank = RgbImage::new(side, side).into();
        assert_eq!(drawing.read_back(&blank), Err(QoolrError::NotFound));
    }
}

#[test]
fn logos_beyond_the_error_correction_are_refused() {
    let picture = ring();
    let symbol = encode_bytes("small", &QoolrConfig::new()).expect("the message fits");
    let drawing = symbol
        .drawing()
        .with_logo(Logo::new(&picture).with_share(0.6));
    assert!(matches!(
        drawing.to_image(),
        Err(QoolrError::LogoTooLarge {
            percent: 59..=60,
            limit: 1..50
        })
    ));
}

#[test]
fn debug_output_hides_messages() {
    let secret = "correct horse battery staple ".repeat(9);
    let config = QoolrConfig::new().with_compression(false);
    let symbol = encode_bytes(&secret, &config).expect("the message fits");
    let image = symbol.drawing().to_image().expect("drawable");
    let decoded = decode_image(&image.into()).expect("readable");
    let bytes = format!("{:?}", &secret.as_bytes()[..9]);
    let bytes = bytes.trim_matches(['[', ']']);
    for text in [format!("{symbol:?}"), format!("{decoded:?}")] {
        assert!(!text.contains("correct") && !text.contains(bytes), "{text}");
        assert!(text.len() < 1000, "{text}");
    }
}

#[test]
fn types_can_cross_threads() {
    fn assert_shareable<T: Send + Sync>() {}
    assert_shareable::<Symbol>();
    assert_shareable::<Drawing>();
    assert_shareable::<qoolr::DecodedImage>();
    assert_shareable::<QoolrError>();
}
