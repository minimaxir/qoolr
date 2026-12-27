//! Decorated codes in simulated photos, and drawing limits.
#![allow(missing_docs)]

#[allow(dead_code)]
mod support;

use qoolr::image::{RgbImage, Rgba, RgbaImage};
use qoolr::{
    Code, Drawing, Logo, LogoPosition, Palette, QoolrConfig, QoolrError, QoolrResult, SquareStyle,
    decode_image, encode_bytes,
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

/// Draws codes with the default error correction, photographs each and decodes it.
fn assert_survives(camera: &Camera, draw: impl Fn(&Code) -> QoolrResult<RgbImage>) {
    for (seed, palette, bytes) in [(0, "rgb8", 1600), (1, "rgb8", 2048), (2, "viridis4", 1100)] {
        let message = Rng::new(40 + seed).bytes(bytes);
        let palette = palette.parse::<Palette>().expect("a known palette");
        let config = QoolrConfig::new().with_side(112).with_palette(palette);
        let code = encode_bytes(&message, &config).expect("the message fits");
        let image = draw(&code).expect("drawable");
        let camera = Camera {
            rotation: 25.0 + 100.0 * seed as f32,
            seed,
            ..camera.clone()
        };
        let photo = photograph(&image, &camera).into();
        let decoded = decode_image(&photo).unwrap_or_else(|error| panic!("seed {seed}: {error}"));
        assert_eq!(decoded.message(), message, "seed {seed}");
    }
}

#[test]
fn shapes_survive_poor_photos() {
    for shape in [SquareStyle::Fluid, SquareStyle::Dots] {
        assert_survives(
            &Camera {
                footprint: 300.0,
                ..Camera::poor()
            },
            |code| code.drawing().with_square_style(shape).to_image(),
        );
    }
}

#[test]
fn dark_backgrounds_survive_ordinary_photos() {
    assert_survives(&Camera::default(), |code| {
        code.drawing()
            .with_square_style(SquareStyle::Dots)
            .with_background([0; 3])
            .to_image()
    });
}

#[test]
fn logos_survive_photos() {
    let picture = ring();
    for position in [LogoPosition::Center, LogoPosition::BottomRight] {
        assert_survives(&Camera::default(), |code| {
            let logo = Logo::new(&picture).with_position(position);
            code.drawing().with_logo(logo).to_image()
        });
    }
}

/// The decoder has to find out what a logo hides, or there are too many errors to correct.
#[test]
fn small_blurry_codes_can_have_logos() {
    let picture = ring();
    let message = Rng::new(5).bytes(300);
    let code = encode_bytes(&message, &QoolrConfig::new()).expect("the message fits");
    for style in [SquareStyle::Solid, SquareStyle::Diamonds] {
        for position in [LogoPosition::Center, LogoPosition::TopRight] {
            let drawing = code
                .drawing()
                .with_square_style(style)
                .with_square_pixels(12)
                .with_logo(Logo::new(&picture).with_position(position));
            let camera = Camera {
                footprint: 2.0 * code.side() as f32,
                blur: 0.9,
                ..Camera::default()
            };
            let image = drawing.to_image().expect("drawable");
            let photo = photograph(&image, &camera).into();
            let found = decode_image(&photo)
                .unwrap_or_else(|error| panic!("{style:?} {position:?}: {error}"));
            assert_eq!(found.message(), message);
        }
    }
}

#[test]
fn large_logos_work_up_close() {
    let picture = ring();
    let camera = Camera {
        footprint: 450.0,
        ..Camera::default()
    };
    assert_survives(&camera, |code| {
        let logo = Logo::new(&picture).with_share(0.13);
        code.drawing().with_logo(logo).to_image()
    });
}

#[test]
fn watermarks_survive_photos() {
    let picture = RgbaImage::from_fn(90, 60, |x, y| {
        let is_light = (x as f32 / 9.0).sin() + (y as f32 / 7.0).cos() > 0.0;
        Rgba(if is_light {
            [250, 220, 90, 255]
        } else {
            [30, 40, 120, 255]
        })
    });
    for (camera, opacity) in [(Camera::default(), 0.25), (Camera::poor(), 0.15)] {
        assert_survives(&camera, |code| {
            code.drawing().with_watermark(&picture, opacity).to_image()
        });
    }
    let code = encode_bytes("hidden", &QoolrConfig::new()).expect("the message fits");
    for opacity in [0.97, f32::INFINITY] {
        let drawing = code.drawing().with_watermark(&picture, opacity);
        assert_eq!(drawing.to_image(), Err(QoolrError::UnreadableDrawing));
        assert_eq!(drawing.to_svg(false), Err(QoolrError::UnreadableDrawing));
    }
}

#[test]
fn every_shape_reads_at_every_scale() {
    let code = encode_bytes("scale", &QoolrConfig::new()).expect("the message fits");
    for shape in [
        SquareStyle::Solid,
        SquareStyle::Fluid,
        SquareStyle::Dots,
        SquareStyle::Rounded,
        SquareStyle::Diamonds,
    ] {
        for pixels in [2, 3, 5, 8, 17, 40] {
            let image = code
                .drawing()
                .with_square_style(shape)
                .with_square_pixels(pixels)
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
        SquareStyle::Rounded,
        SquareStyle::Solid,
        SquareStyle::Dots,
        SquareStyle::Diamonds,
    ];
    for side in [22, 28, 34, 40, 58, 112] {
        let config = QoolrConfig::new().with_side(side);
        let code = encode_bytes("read back", &config).expect("the message is short");
        for (pixels, shape) in [2, 7, 8, 33].into_iter().zip(shapes) {
            let drawing = code
                .drawing()
                .with_square_style(shape)
                .with_square_pixels(pixels);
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
    let code = encode_bytes("read back", &QoolrConfig::new()).expect("the message is short");
    let drawing = code.drawing();
    for side in [1, 768] {
        let blank = RgbImage::new(side, side).into();
        assert_eq!(drawing.read_back(&blank), Err(QoolrError::NotFound));
    }
}

#[test]
fn logos_beyond_the_error_correction_are_refused() {
    let picture = ring();
    let code = encode_bytes("small", &QoolrConfig::new()).expect("the message fits");
    let drawing = code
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
    let code = encode_bytes(&secret, &config).expect("the message fits");
    let image = code.drawing().to_image().expect("drawable");
    let decoded = decode_image(&image.into()).expect("readable");
    let bytes = format!("{:?}", &secret.as_bytes()[..9]);
    let bytes = bytes.trim_matches(['[', ']']);
    for text in [format!("{code:?}"), format!("{decoded:?}")] {
        assert!(!text.contains("correct") && !text.contains(bytes), "{text}");
        assert!(text.len() < 1000, "{text}");
    }
}

#[test]
fn types_can_cross_threads() {
    fn assert_shareable<T: Send + Sync>() {}
    assert_shareable::<Code>();
    assert_shareable::<Drawing>();
    assert_shareable::<qoolr::DecodedImage>();
    assert_shareable::<QoolrError>();
}
