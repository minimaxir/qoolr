//! Image edits that a shared, scanned or damaged code goes through.

use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::imageops::{FilterType, flip_horizontal, rotate90};
use image::{DynamicImage, Rgb, RgbImage};
use imageproc::filter::median_filter;
use imageproc::geometric_transformations::{Interpolation, Projection, rotate_about_center, warp};

use super::camera::Rng;

const WHITE: Rgb<u8> = Rgb([255; 3]);

/// A named edit.
pub(crate) type Transform = (&'static str, fn(&DynamicImage) -> DynamicImage);

/// Everyday edits, alone and combined the way apps combine them.
pub(crate) const EVERYDAY: [Transform; 26] = [
    ("jpeg_round_trip", |image| jpeg(image, 75)),
    ("thumbnail_downscale", |image| resize(image, 67)),
    ("display_upscale", |image| resize(image, 150)),
    ("small_rotation", |image| rotate(image, 5.0)),
    ("exif_rotation", |image| rotate90(&image.to_rgb8()).into()),
    ("selfie_mirror", |image| {
        flip_horizontal(&image.to_rgb8()).into()
    }),
    ("center_crop", |image| crop(image, (80, 80), (50, 50))),
    ("off_center_crop", |image| crop(image, (80, 80), (20, 20))),
    ("document_shear", |image| shear(image, 4.0)),
    ("exposure_increase", |image| image.brighten(16)),
    ("contrast_increase", |image| image.adjust_contrast(15.0)),
    ("social_desaturation", desaturate),
    ("camera_blur", |image| image.blur(1.0)),
    ("caption_occlusion", |image| caption(image, 12)),
    ("social_feed_repost", |image| {
        let cropped = crop(&jpeg(image, 88), (92, 92), (50, 50));
        jpeg(&resize(&cropped, 85), 76)
    }),
    ("square_feed_export", |image| {
        let side = image.width().min(image.height());
        let (x, y) = ((image.width() - side) / 2, (image.height() - side) / 2);
        let mut square = image.crop_imm(x, y, side, side);
        if side > 1080 {
            square = square.resize_exact(1080, 1080, FilterType::CatmullRom);
        }
        jpeg(&square.adjust_contrast(4.0), 84)
    }),
    ("messaging_forward", |image| {
        jpeg(&jpeg(&resize(image, 75), 80), 68)
    }),
    ("screenshot_recrop", |image| {
        crop(&resize(image, 125), (94, 86), (50, 15)).adjust_contrast(6.0)
    }),
    ("phone_quick_edit", |image| {
        jpeg(&rotate(&image.brighten(8).adjust_contrast(8.0), 2.0), 82)
    }),
    ("document_scanner", |image| {
        jpeg(&image.grayscale().adjust_contrast(22.0).blur(0.45), 80)
    }),
    ("cdn_thumbnail", |image| {
        let cropped = crop(image, (88, 82), (70, 25));
        jpeg(&resize(&cropped, 67).unsharpen(0.6, 1), 78)
    }),
    ("retina_resample", |image| {
        jpeg(&resize(&resize(image, 55), 182).blur(0.35), 90)
    }),
    ("selfie_exif_export", |image| {
        let turned = rotate90(&flip_horizontal(&image.to_rgb8()));
        jpeg(&resize(&turned.into(), 90), 82)
    }),
    ("captioned_share", |image| {
        jpeg(&resize(&caption(image, 10), 80), 79)
    }),
    ("photo_filter_export", |image| {
        let filtered = image.huerotate(6).brighten(5).adjust_contrast(10.0);
        jpeg(&filtered, 83)
    }),
    ("print_scan_copy", |image| {
        jpeg(&shear(image, 2.0).blur(0.7).adjust_contrast(12.0), 74)
    }),
];

/// Harsher changes of color, structure and shape.
pub(crate) const HARSH: [Transform; 15] = [
    ("photo_negative", |image| map(image, |v| 255.0 - v)),
    ("channel_swap", |image| {
        edit(image, |_, _, [r, g, b]| [b, g, r])
    }),
    ("hue_half_turn", |image| image.huerotate(180)),
    ("gamma_dark", |image| {
        map(image, |v| 255.0 * (v / 255.0).powi(2))
    }),
    ("gamma_bright", |image| {
        map(image, |v| 255.0 * (v / 255.0).sqrt())
    }),
    ("warm_light", |image| {
        edit(image, |_, _, [r, g, b]| [r, 0.85 * g, 0.55 * b])
    }),
    ("faded_print", |image| map(image, |v| 0.45 * v + 110.0)),
    ("posterize", |image| {
        map(image, |v| (v * 7.0 / 255.0).round() * 255.0 / 7.0)
    }),
    ("salt_and_pepper", |image| {
        let mut rng = Rng::new(5);
        let mut pixels = image.to_rgb8();
        for pixel in pixels.pixels_mut() {
            if rng.range(0.0, 1.0) < 0.05 {
                *pixel = Rgb([255 * (rng.next_u64() & 1) as u8; 3]);
            }
        }
        pixels.into()
    }),
    ("hard_shadow", |image| {
        let limit = 0.8 * image.width() as f32;
        edit(image, |x, y, color| {
            if x + 0.6 * y < limit {
                color.map(|v| 0.45 * v)
            } else {
                color
            }
        })
    }),
    ("sticker", |image| cover(image, 0.3, 7)),
    ("over_sharpen", |image| image.unsharpen(2.0, 2)),
    ("heavy_jpeg", |image| jpeg(image, 30)),
    ("median", |image| {
        median_filter(&image.to_rgb8(), 1, 1).into()
    }),
    ("bottle", |image| {
        let source = image.to_rgb8();
        let radius = source.width() as f32;
        let middle = radius / 2.0;
        let width = 2.0 * radius * 0.5_f32.sin();
        RgbImage::from_fn(width as u32, source.height(), |x, y| {
            let seen = (x as f32 + 0.5 - width / 2.0) / radius;
            let column = (middle + radius * seen.asin()).clamp(0.0, radius - 1.0);
            *source.get_pixel(column as u32, y)
        })
        .into()
    }),
];

/// Saves and reloads `image` as a JPEG.
pub(crate) fn jpeg(image: &DynamicImage, quality: u8) -> DynamicImage {
    let mut bytes = Cursor::new(Vec::new());
    JpegEncoder::new_with_quality(&mut bytes, quality)
        .encode_image(&image.to_rgb8())
        .expect("in-memory JPEG encoding succeeds");
    image::load_from_memory(bytes.get_ref()).expect("the encoder produced a valid JPEG")
}

/// Covers a random square of `share` of the area with one random color.
pub(crate) fn cover(image: &DynamicImage, share: f32, seed: u64) -> DynamicImage {
    let mut rng = Rng::new(seed);
    let mut pixels = image.to_rgb8();
    let area = pixels.width() as f32 * pixels.height() as f32 * share;
    let side = area.sqrt().min(pixels.width().min(pixels.height()) as f32);
    let left = rng.range(0.0, pixels.width() as f32 - side) as u32;
    let top = rng.range(0.0, pixels.height() as f32 - side) as u32;
    let color = Rgb([(); 3].map(|()| rng.next_u64() as u8));
    for y in top..top + side as u32 {
        for x in left..left + side as u32 {
            pixels.put_pixel(x, y, color);
        }
    }
    pixels.into()
}

/// `value * numerator / denominator`, rounded, and at least 1.
fn scaled(value: u32, numerator: u32, denominator: u32) -> u32 {
    ((value * numerator + denominator / 2) / denominator).max(1)
}

fn resize(image: &DynamicImage, percent: u32) -> DynamicImage {
    image.resize_exact(
        scaled(image.width(), percent, 100),
        scaled(image.height(), percent, 100),
        FilterType::CatmullRom,
    )
}

/// Keeps `size` percent of both sides, placed at `bias` percent of the free space.
fn crop(image: &DynamicImage, size: (u32, u32), bias: (u32, u32)) -> DynamicImage {
    let part = |length: u32, size: u32, bias: u32| {
        let kept = scaled(length, size, 100);
        let start = (length - kept) * bias / 100;
        (start, kept)
    };
    let (x, width) = part(image.width(), size.0, bias.0);
    let (y, height) = part(image.height(), size.1, bias.1);
    image.crop_imm(x, y, width, height)
}

fn rotate(image: &DynamicImage, degrees: f32) -> DynamicImage {
    let turn = degrees.to_radians();
    rotate_about_center(&image.to_rgb8(), turn, Interpolation::Bilinear, WHITE).into()
}

fn shear(image: &DynamicImage, degrees: f32) -> DynamicImage {
    let slope = degrees.to_radians().tan();
    let shift = -slope * image.height() as f32 / 2.0;
    let projection = Projection::from_matrix([1.0, slope, shift, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0])
        .expect("a shear is invertible");
    warp(
        &image.to_rgb8(),
        &projection,
        Interpolation::Bilinear,
        WHITE,
    )
    .into()
}

fn desaturate(image: &DynamicImage) -> DynamicImage {
    edit(image, |_, _, [r, g, b]| {
        let luma = (77.0 * r + 150.0 * g + 29.0 * b) / 256.0;
        [r, g, b].map(|value| 0.7 * value + 0.3 * luma)
    })
}

/// Hides the lowest `percent` of the image.
fn caption(image: &DynamicImage, percent: u32) -> DynamicImage {
    let start = image.height() - scaled(image.height(), percent, 100);
    edit(
        image,
        |_, y, color| {
            if y >= start as f32 { [24.0; 3] } else { color }
        },
    )
}

fn map(image: &DynamicImage, change: impl Fn(f32) -> f32) -> DynamicImage {
    edit(image, |_, _, color| color.map(&change))
}

/// Replaces every color by a function of its position and itself, on a scale to 255.
fn edit(image: &DynamicImage, change: impl Fn(f32, f32, [f32; 3]) -> [f32; 3]) -> DynamicImage {
    let mut pixels = image.to_rgb8();
    for (x, y, pixel) in pixels.enumerate_pixels_mut() {
        let color = change(x as f32, y as f32, pixel.0.map(f32::from));
        *pixel = Rgb(color.map(|value| value.round().clamp(0.0, 255.0) as u8));
    }
    pixels.into()
}
