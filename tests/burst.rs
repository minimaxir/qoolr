//! Several photos of the same codes that only work together.
#![allow(missing_docs)]

#[allow(dead_code)]
mod support;

use image::{DynamicImage, RgbImage, imageops};
use qoolr::{
    DecodeOptions, ErrorCorrection, QoolrConfig, decode_all, decode_burst, decode_image,
    encode_image,
};
use support::camera::{Camera, Rng, photograph};
use support::page::sheet;

/// Pixels per square of the images before they are photographed.
const MODULE: u32 = 8;

/// Photographs `image` `count` times by a slightly moving hand, `pixels` per square.
fn burst(image: &RgbImage, pixels: f32, count: u64, camera: &Camera) -> Vec<DynamicImage> {
    (0..count)
        .map(|shot| {
            let mut rng = Rng::new(shot);
            let camera = Camera {
                footprint: pixels * image.width() as f32 / MODULE as f32 * rng.range(0.98, 1.02),
                rotation: 30.0 + rng.range(-2.0, 2.0),
                seed: shot,
                ..camera.clone()
            };
            photograph(image, &camera).into()
        })
        .collect()
}

fn dense(bytes: usize, seed: u64) -> (Vec<u8>, RgbImage) {
    let message = Rng::new(seed).bytes(bytes);
    let config = QoolrConfig::new()
        .with_side(112)
        .with_error_correction(ErrorCorrection::Low)
        .with_compression(false)
        .with_square_pixels(MODULE);
    let image = encode_image(&message, &config).expect("the message fits");
    (message, image)
}

#[test]
fn photos_that_fail_alone_work_together() {
    let poor = Camera::poor();
    for (camera, pixels, bytes) in [(Camera::default(), 1.45, 2300), (poor, 1.75, 1300)] {
        let (message, image) = dense(bytes, 30);
        let (_, other) = dense(bytes, 31);
        let mut photos = burst(&image, pixels, 4, &camera);
        assert!(photos.iter().all(|photo| decode_image(photo).is_err()));
        photos.insert(1, burst(&other, pixels, 1, &camera).swap_remove(0));
        let found = decode_burst(&photos, &DecodeOptions::new());
        let messages = found.codes().iter().map(|code| code.message());
        assert_eq!(messages.collect::<Vec<_>>(), [&message]);
    }
}

#[test]
fn codes_seen_repeatedly_are_reported_once() {
    let (message, image) = dense(1000, 32);
    let photos = burst(&image, 2.4, 2, &Camera::default());
    let found = decode_burst(&photos, &DecodeOptions::new());
    assert_eq!(found.codes().len(), 1);
    assert_eq!(found.codes()[0].message(), message);
    assert_eq!(found.codes()[0].photo(), 0);
    assert!(found.unreadable().is_empty());
}

#[test]
fn one_clear_photo_explains_the_others() {
    let (message, image) = dense(2300, 30);
    let mut photos = burst(&image, 1.42, 2, &Camera::default());
    assert!(photos.iter().all(|photo| decode_image(photo).is_err()));
    photos.extend(burst(&image, 2.6, 1, &Camera::default()));
    let found = decode_burst(&photos, &DecodeOptions::new());
    assert_eq!(found.codes().len(), 1);
    assert_eq!(found.codes()[0].message(), message);
    assert_eq!(found.codes()[0].photo(), 2);
    assert!(found.unreadable().is_empty());
}

#[test]
fn every_photo_keeps_its_own_reading_order() {
    let config = QoolrConfig::new().with_side(58).with_square_pixels(4);
    let draw = |seed| encode_image(Rng::new(seed).bytes(100), &config).expect("it fits");
    let page = sheet(&[draw(1), draw(2), draw(3), draw(4)], 2, 20);
    let large = imageops::resize(&draw(5), 700, 700, imageops::FilterType::Nearest);
    let alone = decode_all(&page.clone().into(), &DecodeOptions::new());
    let found = decode_burst(&[page.into(), large.into()], &DecodeOptions::new());
    assert_eq!(found.codes().len(), 5);
    assert_eq!(found.codes()[..4], *alone.codes());
}

#[test]
fn nothing_comes_from_no_photos() {
    assert_eq!(decode_burst(&[], &DecodeOptions::new()), Default::default());
}
