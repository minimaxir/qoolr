//! Photos with several codes, bent codes, or none at all.
#![allow(missing_docs)]

#[allow(dead_code)]
mod support;

use qoolr::image::{DynamicImage, Rgb, RgbImage, Rgba, RgbaImage, imageops};
use qoolr::{
    DecodeOptions, DecodedCode, DecodedImage, ErrorCorrection, Logo, Palette, QoolrConfig,
    QoolrError, SquareStyle, UnreadableCode, colorous, decode_all, decode_image, encode_bytes,
    encode_image,
};
use support::camera::{Camera, Rng, jpeg_round_trip, photograph};
use support::page::{bend, busy_scene, paste, sheet};

/// Name, map from a photo to the flat paper, and tilt in degrees.
type Surface<'a> = (&'a str, &'a dyn Fn(f32, f32) -> (f32, f32), f32);
/// Name and color of every pixel.
type Scene<'a> = (&'a str, &'a dyn Fn(u32, u32) -> [u8; 3]);

/// Pixels per square of the pages before they are photographed.
const MODULE: u32 = 6;

fn code(seed: u64, side: usize, palette: Palette, bytes: usize) -> (Vec<u8>, RgbImage) {
    let message = Rng::new(300 + seed).bytes(bytes);
    let config = QoolrConfig::new()
        .with_side(side)
        .with_palette(palette)
        .with_error_correction(ErrorCorrection::Extreme)
        .with_square_pixels(MODULE)
        .with_margin(0);
    let image = encode_image(&message, &config).expect("the message fits");
    (message, image)
}

fn gradient(gradient: colorous::Gradient, bits: usize) -> Palette {
    Palette::gradient(gradient, bits).expect("a valid palette")
}

/// Photographs `page` at `pixels` camera pixels per square.
fn shoot(page: &RgbImage, pixels: f32, camera: Camera) -> DynamicImage {
    let footprint = page.width() as f32 / MODULE as f32 * pixels;
    photograph(
        page,
        &Camera {
            footprint,
            ..camera
        },
    )
    .into()
}

fn tilted() -> Camera {
    Camera {
        rotation: 6.0,
        tilt: 8.0,
        tilt_axis: 50.0,
        ..Camera::default()
    }
}

fn read_messages(found: &DecodedImage) -> Vec<&[u8]> {
    found.codes().iter().map(DecodedCode::message).collect()
}

#[test]
fn a_page_may_mix_sizes_colors_and_angles() {
    let mut page = RgbImage::from_pixel(250 * MODULE, 270 * MODULE, Rgb([235; 3]));
    let mut messages = Vec::new();
    for (seed, (side, palette, angle, (x, y))) in [
        (58, Palette::rgb8(), 0.0, (45.0, 62.0)),
        (94, gradient(colorous::VIRIDIS, 2), 25.0, (170.0, 68.0)),
        (112, gradient(colorous::INFERNO, 3), 90.0, (60.0, 200.0)),
        (130, gradient(colorous::CIVIDIS, 3), 200.0, (182.0, 197.0)),
    ]
    .into_iter()
    .enumerate()
    {
        let (message, image) = code(seed as u64, side, palette, 3 * side);
        let center = (x * MODULE as f32, y * MODULE as f32);
        paste(&mut page, &image, center, angle);
        messages.push(message);
    }
    let photo = shoot(&page, 2.4, Camera::default());
    let found = decode_all(&photo, &DecodeOptions::new());
    assert_eq!(read_messages(&found), messages);
    assert!(found.unreadable().is_empty());
}

#[test]
fn logos_do_not_hide_small_codes_from_others() {
    const SIDE: u32 = 480;
    let logo = RgbaImage::from_fn(60, 60, |x, y| Rgba([4 * x as u8, 90, 4 * y as u8, 255]));
    let sides = [22, 28, 34, 40];
    for shape in [SquareStyle::Solid, SquareStyle::Dots, SquareStyle::Diamonds] {
        let mut page = RgbImage::new(SIDE * sides.len() as u32, SIDE);
        for (index, side) in (0..).zip(sides) {
            let config = QoolrConfig::new().with_side(side);
            let code = encode_bytes(&side.to_string(), &config).expect("the message is short");
            let drawing = code
                .drawing()
                .with_square_style(shape)
                .with_square_pixels(SIDE / (side as u32 + 2))
                .with_logo(Logo::new(&logo));
            let image = drawing.to_image().expect("drawable");
            imageops::replace(&mut page, &image, i64::from(index * SIDE), 0);
        }
        let found = decode_all(&page.into(), &DecodeOptions::new());
        assert_eq!(
            read_messages(&found),
            sides.map(|side| side.to_string().into_bytes())
        );
    }
}

/// People hold their phones at an angle, and the frames of a camera are only searched quickly.
#[test]
fn quick_searches_read_tilted_codes() {
    let code = encode_bytes("hello", &QoolrConfig::new()).expect("the message is short");
    let logo = RgbaImage::from_pixel(60, 60, Rgba([20, 60, 140, 255]));
    let diamonds = code.drawing().with_square_style(SquareStyle::Diamonds);
    let options = DecodeOptions::new().with_quick_search();
    for (drawing, steepest) in [
        (code.drawing(), 40.0),
        (diamonds.with_logo(Logo::new(&logo)), 35.0),
    ] {
        let page = drawing.to_image().expect("drawable");
        for tilt in [0.0, 15.0, 30.0, steepest] {
            for tilt_axis in [0.0, 90.0] {
                let camera = Camera {
                    footprint: 450.0,
                    tilt,
                    tilt_axis,
                    ..Camera::default()
                };
                let found = decode_all(&photograph(&page, &camera).into(), &options);
                assert_eq!(read_messages(&found), [b"hello"], "{tilt} {tilt_axis}");
            }
        }
    }
}

/// The anchors around a logo are hard to predict from an angle, and touching tiles resemble them.
#[test]
fn logos_and_diamonds_are_found_beside_others_from_any_angle() {
    let logo = RgbaImage::from_pixel(60, 60, Rgba([20, 60, 140, 255]));
    let texts = ["left", "right"];
    for (shape, logo) in [
        (SquareStyle::Solid, Some(&logo)),
        (SquareStyle::Diamonds, None),
        (SquareStyle::Diamonds, Some(&logo)),
    ] {
        let mut page = RgbImage::from_pixel(900, 500, Rgb([222, 218, 210]));
        for (index, text) in (0..).zip(texts) {
            let code = encode_bytes(text, &QoolrConfig::new()).expect("the message is short");
            let mut drawing = code
                .drawing()
                .with_square_style(shape)
                .with_square_pixels(12);
            if let Some(logo) = logo {
                drawing = drawing.with_logo(Logo::new(logo));
            }
            let image = drawing.to_image().expect("drawable");
            imageops::replace(&mut page, &image, 80 + index * 440, 100);
        }
        for footprint in [300.0, 420.0, 540.0, 700.0, 900.0] {
            for tilt_axis in [0.0, 60.0, 120.0] {
                let camera = Camera {
                    footprint,
                    tilt: 20.0,
                    tilt_axis,
                    ..Camera::default()
                };
                let photo = photograph(&page, &camera).into();
                let found = decode_all(&photo, &DecodeOptions::new());
                assert_eq!(
                    read_messages(&found),
                    texts.map(str::as_bytes),
                    "{shape:?} {footprint} {tilt_axis}"
                );
            }
        }
    }
}

/// At some distances the anchors of neighbors are in line, as if they belonged to one code.
#[test]
fn small_neighbors_are_told_apart_at_any_distance() {
    for side in [22, 28, 34, 40] {
        let config = QoolrConfig::new().with_side(side).with_square_pixels(8);
        let images = ["a", "b", "c"].map(|text| encode_image(text, &config).expect("fits"));
        let width = images[0].width();
        for gap in 0..=20 {
            let step = width + 8 * gap;
            let mut row = RgbImage::from_pixel(3 * step + 80, width + 80, Rgb([238; 3]));
            for (index, image) in (0..).zip(&images) {
                imageops::replace(&mut row, image, i64::from(40 + index * step), 40);
            }
            let column = imageops::rotate90(&row);
            for page in [row, column] {
                let found = decode_all(&page.into(), &DecodeOptions::new());
                let messages = read_messages(&found);
                assert_eq!(
                    messages.len(),
                    3,
                    "{side} squares, {gap} apart: {messages:?}"
                );
            }
        }
    }
}

/// A page with two rows of three unlike codes above a dense sheet of nine equal ones, and
/// all messages in reading order.
fn crowded_page(seed: u64) -> (RgbImage, Vec<Vec<u8>>) {
    /// Pixels per side of the area around each code.
    const CELL: u32 = 640;
    let mut rng = Rng::new(seed);
    let mut pick = |count: u64| rng.next_u64() % count;
    let palettes = [
        Palette::rgb8(),
        gradient(colorous::VIRIDIS, 3),
        gradient(colorous::MAGMA, 2),
        gradient(colorous::CIVIDIS, 1),
    ];
    let mut page = RgbImage::from_pixel(3 * CELL, 3 * CELL + 200, Rgb([245; 3]));
    let mut messages = Vec::new();
    for cell in 0..6 {
        let message = Rng::new(10 * seed + u64::from(cell)).bytes(12 + pick(30) as usize);
        let side = [58, 76, 94][pick(3) as usize];
        let config = QoolrConfig::new()
            .with_side(side)
            .with_palette(palettes[pick(4) as usize])
            .with_square_pixels(3 + pick(if side == 94 { 3 } else { 4 }) as u32);
        let image = encode_image(&message, &config).expect("the message fits");
        // Codes turned by a quarter, a half or freely.
        let angle = 90 * pick(4) + pick(2) * pick(20);
        let free = u64::from(CELL.saturating_sub(image.width() * 5 / 4)).max(1);
        let mut center =
            |start: u32| (start + CELL / 2) as f32 + (pick(free) as f32) / 2.0 - free as f32 / 4.0;
        let center = (center(cell % 3 * CELL), center(cell / 3 * CELL));
        paste(&mut page, &image, center, angle as f32);
        messages.push(message);
    }
    let config = QoolrConfig::new()
        .with_side(76)
        .with_square_pixels(3)
        .with_margin(0);
    let (equal, images): (Vec<_>, Vec<_>) = (0..9)
        .map(|index| {
            let message = Rng::new(1000 + 10 * seed + index).bytes(170);
            let image = encode_image(&message, &config).expect("the message fits");
            (message, image)
        })
        .unzip();
    messages.extend(equal);
    // Codes with the default margin are this close if they are cut out and put together.
    let sheet = sheet(&images, 3, 2 * 3);
    let left = pick(u64::from(page.width() - sheet.width())) as i64;
    imageops::replace(&mut page, &sheet, left, i64::from(2 * CELL + 20));
    (page, messages)
}

#[test]
fn unlike_codes_and_a_sheet_do_not_disturb_each_other() {
    for seed in 0..6 {
        let (page, messages) = crowded_page(seed);
        let found = decode_all(&page.into(), &DecodeOptions::new());
        assert!(found.unreadable().is_empty(), "page {seed}");
        assert_eq!(read_messages(&found), messages, "page {seed}");
    }
}

#[test]
fn sheets_are_read_in_order_at_any_spacing() {
    // A gap of 14 squares continues the lattice of anchors from one code to the next.
    for gap in [1, 5, 14] {
        let (messages, images): (Vec<_>, Vec<_>) = (0..6)
            .map(|seed| code(10 + seed, 58, Palette::rgb8(), 100))
            .unzip();
        let page = sheet(&images, 3, gap * MODULE);
        let found = decode_all(&shoot(&page, 2.4, tilted()), &DecodeOptions::new());
        assert_eq!(read_messages(&found), messages, "gap {gap}");
        assert!(found.unreadable().is_empty(), "gap {gap}");
    }
}

#[test]
fn small_codes_are_found_in_large_busy_photos() {
    let config = QoolrConfig::new()
        .with_side(58)
        .with_error_correction(ErrorCorrection::Low);
    for seed in 0..4_u64 {
        let message = Rng::new(80 + seed).bytes(200);
        let camera = Camera {
            footprint: 140.0,
            rotation: 29.0 * seed as f32,
            surround: 0.02,
            jpeg_quality: None,
            seed,
            ..Camera::default()
        };
        let image = encode_image(&message, &config).expect("the message fits");
        let code = photograph(&image, &camera);
        let mut photo = busy_scene(3200, 2400, seed);
        let mut rng = Rng::new(90 + seed);
        let mut place = |free: u32| rng.range(0.0, free as f32) as i64;
        let (x, y) = (
            place(photo.width() - code.width()),
            place(photo.height() - code.height()),
        );
        imageops::overlay(&mut photo, &code, x, y);
        let photo = jpeg_round_trip(&photo, 88).into();
        let found = decode_all(&photo, &DecodeOptions::new());
        assert_eq!(read_messages(&found), [&message], "seed {seed} at {x}, {y}");
        assert!(found.unreadable().is_empty(), "seed {seed}");
        let single = decode_image(&photo).expect("a code is in the photo");
        assert_eq!(single.message(), message, "seed {seed}");
    }
}

#[test]
fn a_covered_code_is_listed_and_hides_no_other() {
    let (messages, mut images): (Vec<_>, Vec<_>) = (0..4)
        .map(|seed| code(20 + seed, 94, Palette::rgb8(), 900))
        .unzip();
    let side = images[1].width();
    let cover = RgbImage::from_pixel(side, side * 7 / 10, Rgb([200, 160, 120]));
    imageops::replace(&mut images[1], &cover, 0, 0);
    let page = sheet(&images, 2, 8 * MODULE);
    let photo = shoot(&page, 2.4, tilted());
    let found = decode_all(&photo, &DecodeOptions::new());
    let expected = [&messages[0], &messages[2], &messages[3]];
    assert_eq!(read_messages(&found), expected);
    assert_eq!(found.unreadable().len(), 1);
}

/// A page of `count` codes whose anchors all lie on one lattice.
fn shared_lattice(count: u64, draw: impl Fn(u64) -> RgbImage) -> DynamicImage {
    let images = (0..count).map(draw).collect::<Vec<_>>();
    sheet(&images, 3, 14 * MODULE).into()
}

#[test]
fn unusable_messages_hide_no_others() {
    let photo = shared_lattice(6, |index| {
        let bytes = if index % 3 == 0 { 200 } else { 50 };
        code(80 + index, 58, Palette::rgb8(), bytes).1
    });
    let found = decode_all(&photo, &DecodeOptions::new().with_max_message_bytes(100));
    assert_eq!(found.codes().len(), 4);
    let errors = found.unreadable().iter().map(UnreadableCode::error);
    assert_eq!(
        errors.collect::<Vec<_>>(),
        [&QoolrError::LimitExceeded { limit: 100 }; 2]
    );
}

#[test]
fn damaged_codes_hide_no_others() {
    let photo = shared_lattice(9, |index| {
        let draw = |seed| code(seed, 58, Palette::rgb8(), 200).1;
        let image = draw(90 + index);
        if index % 3 != 1 {
            return image;
        }
        // Neighboring squares come from four different codes.
        let sources = [190, 290, 390, 490].map(|seed| draw(seed + index));
        RgbImage::from_fn(image.width(), image.height(), |x, y| {
            let source = (x / MODULE + 2 * (y / MODULE)) % 4;
            *sources[source as usize].get_pixel(x, y)
        })
    });
    let found = decode_all(&photo, &DecodeOptions::new());
    assert_eq!(found.codes().len(), 6);
    assert!(!found.unreadable().is_empty());
}

#[test]
fn codes_beyond_the_limit_do_not_count_as_damaged() {
    let photo = shared_lattice(4, |index| code(70 + index, 58, Palette::rgb8(), 100).1);
    for limit in 1..=4 {
        let found = decode_all(&photo, &DecodeOptions::new().with_max_codes(limit));
        assert_eq!(found.codes().len(), limit);
        assert!(found.unreadable().is_empty(), "limit {limit}");
    }
}

#[test]
fn copies_and_codes_at_the_very_edge_are_all_found() {
    let (message, image) = code(30, 76, Palette::rgb8(), 200);
    let side = image.width();
    let mut page = RgbImage::from_pixel(3 * side, side, Rgb([230; 3]));
    imageops::replace(&mut page, &image, 0, 0);
    imageops::replace(&mut page, &image, i64::from(2 * side), 0);
    let photo = DynamicImage::from(page).resize(570, 190, imageops::FilterType::Triangle);
    let found = decode_all(&photo, &DecodeOptions::new());
    assert_eq!(read_messages(&found), [&message, &message]);
}

#[test]
fn the_thread_count_does_not_matter() {
    let images = (0..4)
        .map(|seed| code(40 + seed, 58, Palette::rgb8(), 100).1)
        .collect::<Vec<_>>();
    let photo = shoot(&sheet(&images, 2, 14 * MODULE), 2.4, tilted());
    let read = |threads: usize| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .expect("a thread pool")
            .install(|| decode_all(&photo, &DecodeOptions::new()))
    };
    let single = read(1);
    assert_eq!(single.codes().len(), 4);
    assert_eq!(single, read(4));
}

#[test]
fn bent_and_steeply_tilted_codes_are_followed() {
    let half_angle = 60.0_f32.to_radians();
    let cylinder = |x: f32, y: f32| ((x * half_angle.sin()).asin() / half_angle, y);
    let wavy = |x: f32, y: f32| {
        (
            1.1 * x + 0.035 * (4.0 * y + x).sin(),
            1.1 * y + 0.035 * (4.0 * x).cos(),
        )
    };
    let folded = |x: f32, y: f32| (x, if y > 0.1 { 0.1 + (y - 0.1) / 0.75 } else { y });
    let skewed = |x: f32, y: f32| (1.5 * x - 0.5 * y, y);
    let surfaces: [Surface; 5] = [
        ("cylinder", &cylinder, 0.0),
        ("wavy", &wavy, 0.0),
        ("folded", &folded, 0.0),
        ("skewed", &skewed, 0.0),
        ("tilted", &|x, y| (x, y), 60.0),
    ];
    let (message, image) = code(50, 112, Palette::rgb8(), 400);
    for (name, flatten, tilt) in surfaces {
        let camera = Camera {
            rotation: 17.0,
            tilt,
            ..Camera::default()
        };
        let photo = shoot(&bend(&image, flatten), 3.6, camera);
        let decoded = decode_image(&photo).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(decoded.message(), message, "{name}");
    }
}

#[test]
fn busy_scenes_without_a_code_contain_nothing() {
    let mut rng = Rng::new(60);
    let blocks = (0..60 * 45).map(|_| rng.next_u64()).collect::<Vec<_>>();
    let block = |x: u32, y: u32| blocks[(y / 10 * 60 + x / 10) as usize];
    let wave = |x: u32, y: u32| {
        let (x, y) = (x as f32, y as f32);
        let sum = (0.31 * x + 0.11 * y).sin() + (0.17 * x - 0.35 * y).sin() + (0.05 * x).cos();
        (128.0 + 40.0 * sum) as u8
    };
    let scenes: [Scene; 5] = [
        ("blocks", &|x, y| [(block(x, y) & 1) as u8 * 215 + 20; 3]),
        ("colorful blocks", &|x, y| {
            [0, 1, 2].map(|bit| (block(x, y) >> bit & 1) as u8 * 255)
        }),
        ("waves", &|x, y| [wave(x, y), wave(x, y) / 2 + 60, 90]),
        ("halftone", &|x, y| {
            let level = (x as f32 * 0.6).sin() * (y as f32 * 0.6).sin() + x as f32 / 300.0;
            [if level > 1.0 { 255 } else { 0 }; 3]
        }),
        ("bricks", &|x, y| {
            let is_joint = y % 18 < 3 || (x + y / 18 % 2 * 20) % 40 < 3;
            [if is_joint { 200 } else { 90 } + (block(x, y) % 9) as u8; 3]
        }),
    ];
    for (name, color) in scenes {
        let image = DynamicImage::from(RgbImage::from_fn(600, 450, |x, y| Rgb(color(x, y))));
        assert_eq!(
            decode_all(&image, &DecodeOptions::new()),
            DecodedImage::default(),
            "{name}"
        );
        assert_eq!(decode_image(&image), Err(QoolrError::NotFound), "{name}");
    }
}
