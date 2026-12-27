//! End-to-end recovery from simulated phone photos.
#![allow(missing_docs)]

#[allow(dead_code)]
mod support;

use image::{DynamicImage, Rgb, RgbImage, imageops};
use qoolr::{
    ErrorCorrection, Palette, QoolrConfig, QoolrError, SIDES, capacity_bytes, decode_image,
    encode_image,
};
use support::camera::{Camera, Rng, photograph};
use support::transforms::{EVERYDAY, HARSH};

const MESSAGE_BYTES: usize = 2048;
/// Pixels per square of the images before they are damaged and photographed.
const MODULE: u32 = 8;

fn code(seed: u64, config: &QoolrConfig, bytes: usize) -> (Vec<u8>, RgbImage) {
    let message = Rng::new(seed).bytes(bytes);
    let config = config.clone().with_square_pixels(MODULE);
    let image = encode_image(&message, &config).expect("message fits");
    (message, image)
}

/// Photographs three codes of 112 squares from different angles after `alter`, and decodes them.
fn assert_survives(
    camera: &Camera,
    config: &QoolrConfig,
    bytes: usize,
    alter: impl Fn(&mut RgbImage, u64),
) {
    let config = config.clone().with_side(112);
    assert_size_survives(camera, &config, bytes, alter);
}

/// The same for codes of the size that `config` asks for.
fn assert_size_survives(
    camera: &Camera,
    config: &QoolrConfig,
    bytes: usize,
    alter: impl Fn(&mut RgbImage, u64),
) {
    for seed in 0..3 {
        let (message, mut image) = code(seed, config, bytes);
        alter(&mut image, seed);
        let camera = Camera {
            rotation: 40.0 + 113.0 * seed as f32,
            tilt_axis: 50.0 * seed as f32,
            seed,
            ..camera.clone()
        };
        let photo = DynamicImage::from(photograph(&image, &camera));
        let decoded = decode_image(&photo).unwrap_or_else(|error| panic!("seed {seed}: {error}"));
        assert_eq!(decoded.message(), message, "seed {seed}");
    }
}

fn untouched(_: &mut RgbImage, _: u64) {}

#[test]
fn ordinary_photos() {
    assert_survives(
        &Camera::default(),
        &QoolrConfig::new(),
        MESSAGE_BYTES,
        untouched,
    );
}

#[test]
fn blurry_noisy_compressed_photos() {
    assert_survives(
        &Camera::poor(),
        &QoolrConfig::new(),
        MESSAGE_BYTES,
        untouched,
    );
}

#[test]
fn steep_tilt_and_harsh_conditions() {
    for camera in [
        Camera {
            tilt: 35.0,
            ..Camera::default()
        },
        Camera {
            exposure: 0.15,
            ..Camera::default()
        },
        Camera {
            shake: 2.0,
            shake_angle: 30.0,
            ..Camera::default()
        },
        Camera {
            barrel: 0.06,
            ..Camera::default()
        },
    ] {
        assert_survives(&camera, &QoolrConfig::new(), MESSAGE_BYTES, untouched);
    }
}

/// Hides a `share` of the code under a patch in one of the corners.
fn cover(image: &mut RgbImage, share: f32, corner: u32) {
    let side = (image.width() as f32 * share.sqrt()) as u32;
    let far = image.width() - side;
    let (left, top) = (corner % 2 * far, corner / 2 * far);
    for y in top..top + side {
        for x in left..left + side {
            image.put_pixel(x, y, Rgb([224, 172, 140]));
        }
    }
}

#[test]
fn any_corner_covered() {
    let camera = Camera {
        footprint: 340.0,
        ..Camera::default()
    };
    let config = QoolrConfig::new();
    assert_survives(&camera, &config, MESSAGE_BYTES, |image, seed| {
        cover(image, 0.3, seed as u32);
    });
    assert_survives(&camera, &config, MESSAGE_BYTES, |image, _| {
        cover(image, 0.3, 3)
    });
}

#[test]
fn most_of_the_code_covered() {
    let camera = Camera {
        footprint: 340.0,
        ..Camera::default()
    };
    assert_survives(&camera, &QoolrConfig::new(), 1000, |image, seed| {
        cover(image, 0.55, seed as u32);
    });
}

/// Replaces a `share` of the squares by random colors.
fn scramble(image: &mut RgbImage, share: f32, seed: u64) {
    let mut rng = Rng::new(seed ^ 11);
    for y in (0..image.height()).step_by(MODULE as usize) {
        for x in (0..image.width()).step_by(MODULE as usize) {
            if rng.range(0.0, 1.0) >= share {
                continue;
            }
            let color = rng.next_u64();
            let color = Rgb([0, 1, 2].map(|channel| (color >> channel & 1) as u8 * 255));
            let patch = RgbImage::from_pixel(MODULE, MODULE, color);
            imageops::replace(image, &patch, x.into(), y.into());
        }
    }
}

#[test]
fn half_of_the_squares_wrong() {
    let camera = Camera {
        footprint: 300.0,
        ..Camera::default()
    };
    let config = QoolrConfig::new().with_margin(0);
    assert_survives(&camera, &config, 100, |image, seed| {
        scramble(image, 0.5, seed);
    });
}

#[test]
fn small_codes_without_clear_anchors_are_found() {
    let config = QoolrConfig::new().with_side(58).with_margin(0);
    let read = (0..24).filter(|&seed| {
        let (message, mut image) = code(seed, &config, 40);
        scramble(&mut image, 0.45, seed);
        let camera = Camera {
            footprint: 180.0,
            rotation: 15.0 * seed as f32,
            seed,
            ..Camera::default()
        };
        let decoded = decode_image(&photograph(&image, &camera).into());
        decoded.is_ok_and(|decoded| decoded.message() == message)
    });
    let count = read.count();
    assert!(count >= 20, "{count} of 24");
}

#[test]
fn third_of_the_squares_wrong_in_a_fuller_code() {
    let camera = Camera {
        footprint: 300.0,
        ..Camera::default()
    };
    let config = QoolrConfig::new().with_margin(0);
    assert_survives(&camera, &config, 1000, |image, seed| {
        scramble(image, 0.34, seed);
    });
}

#[test]
fn hopeless_codes_are_damaged_not_absent() {
    let config = QoolrConfig::new().with_margin(0);
    for seed in 0..3 {
        let (_, mut image) = code(seed, &config, MESSAGE_BYTES);
        scramble(&mut image, 0.5, seed);
        let result = decode_image(&image.into());
        assert!(matches!(result, Err(QoolrError::Unreadable)), "{result:?}");
    }
}

#[test]
fn empty_messages_fit_the_smallest_codes() {
    for palette in ["viridis2", "viridis4", "rgb8", "rgb16"] {
        let config = QoolrConfig::new().with_palette(palette.parse().expect("a known name"));
        let image = encode_image(b"", &config.with_side(SIDES[0])).expect("nothing to store");
        let decoded = decode_image(&image.into()).expect("a clean drawing");
        assert!(decoded.message().is_empty(), "{palette}");
    }
}

#[test]
fn blur_wider_than_a_square() {
    let camera = Camera {
        footprint: 300.0,
        blur: 3.2,
        ..Camera::default()
    };
    let gradient = "viridis8".parse().expect("a known name");
    let config = QoolrConfig::new().with_palette(gradient);
    assert_survives(&camera, &config, 100, untouched);
}

#[test]
fn distant_codes_with_little_content() {
    let camera = Camera {
        footprint: 1.35 * 112.0,
        ..Camera::default()
    };
    assert_survives(&camera, &QoolrConfig::new(), 500, untouched);
}

#[test]
fn photo_cuts_off_a_third() {
    let (message, image) = code(4, &QoolrConfig::new(), MESSAGE_BYTES);
    let camera = Camera {
        footprint: 340.0,
        surround: 0.0,
        ..Camera::default()
    };
    let photo = photograph(&image, &camera);
    let kept = imageops::crop_imm(&photo, 0, 0, photo.width() * 2 / 3, photo.height()).to_image();
    let decoded = decode_image(&kept.into()).expect("readable");
    assert_eq!(decoded.message(), message);
}

#[test]
fn mirrored_and_inverted_codes_are_recognized() {
    let (message, image) = code(5, &QoolrConfig::new(), MESSAGE_BYTES);
    let photo = photograph(&image, &Camera::default());
    let mirrored = decode_image(&imageops::flip_horizontal(&photo).into()).expect("readable");
    assert_eq!(mirrored.message(), message);
    assert!(mirrored.is_mirrored() && !mirrored.is_negative());
    let mut negative = photo;
    imageops::invert(&mut negative);
    let negative = decode_image(&negative.into()).expect("readable");
    assert_eq!(negative.message(), message);
    assert!(negative.is_negative() && !negative.is_mirrored());
}

#[test]
fn gradients_need_no_hint() {
    for (gradient, bits, bytes) in [
        (colorous::VIRIDIS, 3, 1800),
        (colorous::INFERNO, 2, 1024),
        (colorous::CIVIDIS, 1, 600),
        (colorous::BLUES, 2, 1024),
    ] {
        let palette = Palette::gradient(gradient, bits).expect("valid palette");
        let config = QoolrConfig::new().with_palette(palette);
        assert_survives(&Camera::default(), &config, bytes, untouched);
    }
}

#[test]
fn full_codes_survive_stickers() {
    let camera = Camera {
        footprint: 336.0,
        tilt: 8.0,
        ..Camera::default()
    };
    for (error_correction, share) in [
        (ErrorCorrection::Medium, 0.25_f32),
        (ErrorCorrection::High, 0.35),
    ] {
        let config = QoolrConfig::new()
            .with_error_correction(error_correction)
            .with_margin(0)
            .with_compression(false);
        let bytes = capacity_bytes(6, 3, error_correction);
        assert_survives(&camera, &config, bytes, |image, seed| {
            let mut rng = Rng::new(seed);
            let side = (image.width() as f32 * share.sqrt()) as u32;
            let room = (image.width() - side) as f32;
            let sticker = RgbImage::from_pixel(side, side, Rgb([210, 190, 90]));
            let (x, y) = (rng.range(0.0, room), rng.range(0.0, room));
            imageops::replace(image, &sticker, x as i64, y as i64);
        });
    }
}

#[test]
fn every_size_round_trips_at_two_pixels_per_square() {
    for side in [58, 76, 166, 292, 580] {
        let message = Rng::new(side as u64).bytes(capacity_bytes(side, 3, ErrorCorrection::Low));
        let config = QoolrConfig::new()
            .with_side(side)
            .with_error_correction(ErrorCorrection::Low)
            .with_square_pixels(2);
        let image = encode_image(&message, &config).expect("message fits");
        let decoded = decode_image(&image.into()).unwrap_or_else(|e| panic!("{side} squares: {e}"));
        assert_eq!(decoded.message(), message);
    }
}

#[test]
fn small_codes_survive_photos_and_covered_corners() {
    for side in [22, 28, 34, 40] {
        for (palette, bits, pixels) in [("viridis2", 1, 3.0), ("rgb8", 3, 3.0), ("rgb16", 4, 5.0)] {
            let bytes = capacity_bytes(side, bits, ErrorCorrection::High).max(1);
            let config = QoolrConfig::new()
                .with_palette(palette.parse().expect("a known name"))
                .with_error_correction(ErrorCorrection::High)
                .with_side(side);
            let camera = Camera {
                footprint: pixels * side as f32,
                ..Camera::default()
            };
            assert_size_survives(&camera, &config, bytes, |image, _| {
                let size = image.width() / 5;
                let sticker = RgbImage::from_pixel(size, size, Rgb([120, 90, 60]));
                imageops::replace(image, &sticker, 0, 0);
            });
        }
    }
}

#[test]
fn empty_and_repetitive_scenes_contain_nothing() {
    let mut rng = Rng::new(6);
    let noise = RgbImage::from_fn(400, 300, |_, _| Rgb([rng.next_u64() as u8; 3]));
    let checkers = |size: u32| {
        RgbImage::from_fn(400, 300, |x, y| {
            Rgb([((x / size + y / size) % 2 * 255) as u8; 3])
        })
    };
    for (name, image) in [
        ("noise", noise),
        ("fine checkers", checkers(5)),
        ("medium checkers", checkers(9)),
        ("coarse checkers", checkers(25)),
        ("black", RgbImage::new(400, 300)),
        ("tiny", RgbImage::new(3, 2)),
        ("empty", RgbImage::new(0, 0)),
    ] {
        assert_eq!(
            decode_image(&image.into()),
            Err(QoolrError::NotFound),
            "{name}"
        );
    }
}

#[test]
fn edited_copies_stay_readable() {
    for palette in [
        Palette::rgb8(),
        Palette::cmyk(3).expect("valid palette"),
        Palette::gradient(colorous::VIRIDIS, 3).expect("valid palette"),
    ] {
        let config = QoolrConfig::new()
            .with_palette(palette)
            .with_square_pixels(4);
        let message = Rng::new(8).bytes(MESSAGE_BYTES);
        let image = DynamicImage::from(encode_image(&message, &config).expect("message fits"));
        let failures = EVERYDAY
            .iter()
            .chain(&HARSH)
            .filter(|(_, transform)| {
                let decoded = decode_image(&transform(&image));
                !decoded.is_ok_and(|decoded| decoded.message() == message)
            })
            .map(|(name, _)| *name)
            .collect::<Vec<_>>();
        assert!(failures.is_empty(), "{} bits: {failures:?}", palette.bits());
    }
}
