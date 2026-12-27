//! Photos with several symbols, bent symbols, or none at all.
#![allow(missing_docs)]

#[allow(dead_code)]
mod support;

use qoolr::image::{DynamicImage, Rgb, RgbImage, Rgba, RgbaImage, imageops};
use qoolr::{
    DecodeOptions, DecodedImage, DecodedSymbol, Logo, ModuleShape, Palette, QoolrConfig,
    QoolrError, Redundancy, UnreadableSymbol, colorous, decode_all, decode_image, encode_bytes,
    encode_image,
};
use support::camera::{Camera, Rng, jpeg_round_trip, photograph};
use support::page::{bend, busy_scene, paste, sheet};

/// Name, map from a photo to the flat paper, and tilt in degrees.
type Surface<'a> = (&'a str, &'a dyn Fn(f32, f32) -> (f32, f32), f32);
/// Name and color of every pixel.
type Scene<'a> = (&'a str, &'a dyn Fn(u32, u32) -> [u8; 3]);

/// Pixels per module of the pages before they are photographed.
const MODULE: u32 = 6;

fn symbol(seed: u64, side: usize, palette: Palette, bytes: usize) -> (Vec<u8>, RgbImage) {
    let payload = Rng::new(300 + seed).bytes(bytes);
    let config = QoolrConfig::new()
        .with_side_modules(side)
        .with_palette(palette)
        .with_redundancy(Redundancy::Extreme)
        .with_module_pixels(MODULE)
        .with_margin_modules(0);
    let image = encode_image(&payload, &config).expect("the payload fits");
    (payload, image)
}

fn gradient(gradient: colorous::Gradient, bits: usize) -> Palette {
    Palette::gradient(gradient, bits).expect("a valid palette")
}

/// Photographs `page` at `pixels` camera pixels per module.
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

fn messages(found: &DecodedImage) -> Vec<&[u8]> {
    found.symbols().iter().map(DecodedSymbol::message).collect()
}

#[test]
fn a_page_may_mix_sizes_colors_and_angles() {
    let mut page = RgbImage::from_pixel(250 * MODULE, 270 * MODULE, Rgb([235; 3]));
    let mut payloads = Vec::new();
    for (seed, (side, palette, angle, (x, y))) in [
        (58, Palette::rgb8(), 0.0, (45.0, 62.0)),
        (94, gradient(colorous::VIRIDIS, 2), 25.0, (170.0, 68.0)),
        (112, gradient(colorous::INFERNO, 3), 90.0, (60.0, 200.0)),
        (130, gradient(colorous::CIVIDIS, 3), 200.0, (182.0, 197.0)),
    ]
    .into_iter()
    .enumerate()
    {
        let (payload, image) = symbol(seed as u64, side, palette, 3 * side);
        let center = (x * MODULE as f32, y * MODULE as f32);
        paste(&mut page, &image, center, angle);
        payloads.push(payload);
    }
    let photo = shoot(&page, 2.4, Camera::default());
    let found = decode_all(&photo, &DecodeOptions::new());
    assert_eq!(messages(&found), payloads);
    assert!(found.unreadable().is_empty());
}

#[test]
fn logos_do_not_hide_small_symbols_from_others() {
    const SIDE: u32 = 480;
    let logo = RgbaImage::from_fn(60, 60, |x, y| Rgba([4 * x as u8, 90, 4 * y as u8, 255]));
    let sides = [22, 28, 34, 40];
    for shape in [
        ModuleShape::Square,
        ModuleShape::Dots,
        ModuleShape::Diamonds,
    ] {
        let mut page = RgbImage::new(SIDE * sides.len() as u32, SIDE);
        for (index, side) in (0..).zip(sides) {
            let config = QoolrConfig::new().with_side_modules(side);
            let symbol = encode_bytes(&side.to_string(), &config).expect("the message is short");
            let drawing = symbol
                .drawing()
                .with_shape(shape)
                .with_module_pixels(SIDE / (side as u32 + 2))
                .with_logo(Logo::new(&logo));
            let image = drawing.to_image().expect("drawable");
            imageops::replace(&mut page, &image, i64::from(index * SIDE), 0);
        }
        let found = decode_all(&page.into(), &DecodeOptions::new());
        assert_eq!(
            messages(&found),
            sides.map(|side| side.to_string().into_bytes())
        );
    }
}

/// A page with two rows of three unlike symbols above a dense sheet of nine equal ones, and
/// all messages in reading order.
fn crowded_page(seed: u64) -> (RgbImage, Vec<Vec<u8>>) {
    /// Pixels per side of the area around each symbol.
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
    let mut payloads = Vec::new();
    for cell in 0..6 {
        let payload = Rng::new(10 * seed + u64::from(cell)).bytes(12 + pick(30) as usize);
        let side = [58, 76, 94][pick(3) as usize];
        let config = QoolrConfig::new()
            .with_side_modules(side)
            .with_palette(palettes[pick(4) as usize])
            .with_module_pixels(3 + pick(if side == 94 { 3 } else { 4 }) as u32);
        let image = encode_image(&payload, &config).expect("the payload fits");
        // Symbols turned by a quarter, a half or freely.
        let angle = 90 * pick(4) + pick(2) * pick(20);
        let free = u64::from(CELL.saturating_sub(image.width() * 5 / 4)).max(1);
        let mut center =
            |start: u32| (start + CELL / 2) as f32 + (pick(free) as f32) / 2.0 - free as f32 / 4.0;
        let center = (center(cell % 3 * CELL), center(cell / 3 * CELL));
        paste(&mut page, &image, center, angle as f32);
        payloads.push(payload);
    }
    let config = QoolrConfig::new()
        .with_side_modules(76)
        .with_module_pixels(3)
        .with_margin_modules(0);
    let (equal, images): (Vec<_>, Vec<_>) = (0..9)
        .map(|index| {
            let payload = Rng::new(1000 + 10 * seed + index).bytes(170);
            let image = encode_image(&payload, &config).expect("the payload fits");
            (payload, image)
        })
        .unzip();
    payloads.extend(equal);
    // Symbols with the default margin are this close if they are cut out and put together.
    let sheet = sheet(&images, 3, 2 * 3);
    let left = pick(u64::from(page.width() - sheet.width())) as i64;
    imageops::replace(&mut page, &sheet, left, i64::from(2 * CELL + 20));
    (page, payloads)
}

#[test]
fn unlike_symbols_and_a_sheet_do_not_disturb_each_other() {
    for seed in 0..6 {
        let (page, payloads) = crowded_page(seed);
        let found = decode_all(&page.into(), &DecodeOptions::new());
        assert!(found.unreadable().is_empty(), "page {seed}");
        assert_eq!(messages(&found), payloads, "page {seed}");
    }
}

#[test]
fn sheets_are_read_in_order_at_any_spacing() {
    // A gap of 14 modules continues the lattice of anchors from one symbol to the next.
    for gap in [1, 5, 14] {
        let (payloads, images): (Vec<_>, Vec<_>) = (0..6)
            .map(|seed| symbol(10 + seed, 58, Palette::rgb8(), 100))
            .unzip();
        let page = sheet(&images, 3, gap * MODULE);
        let found = decode_all(&shoot(&page, 2.4, tilted()), &DecodeOptions::new());
        assert_eq!(messages(&found), payloads, "gap {gap}");
        assert!(found.unreadable().is_empty(), "gap {gap}");
    }
}

#[test]
fn small_symbols_are_found_in_large_busy_photos() {
    let config = QoolrConfig::new()
        .with_side_modules(58)
        .with_redundancy(Redundancy::Low);
    for seed in 0..4_u64 {
        let payload = Rng::new(80 + seed).bytes(200);
        let camera = Camera {
            footprint: 140.0,
            rotation: 29.0 * seed as f32,
            surround: 0.02,
            jpeg_quality: None,
            seed,
            ..Camera::default()
        };
        let image = encode_image(&payload, &config).expect("the payload fits");
        let symbol = photograph(&image, &camera);
        let mut photo = busy_scene(3200, 2400, seed);
        let mut rng = Rng::new(90 + seed);
        let mut place = |free: u32| rng.range(0.0, free as f32) as i64;
        let (x, y) = (
            place(photo.width() - symbol.width()),
            place(photo.height() - symbol.height()),
        );
        imageops::overlay(&mut photo, &symbol, x, y);
        let photo = jpeg_round_trip(&photo, 88).into();
        let found = decode_all(&photo, &DecodeOptions::new());
        assert_eq!(messages(&found), [&payload], "seed {seed} at {x}, {y}");
        assert!(found.unreadable().is_empty(), "seed {seed}");
        let single = decode_image(&photo).expect("a symbol is in the photo");
        assert_eq!(single.message(), payload, "seed {seed}");
    }
}

#[test]
fn a_covered_symbol_is_listed_and_hides_no_other() {
    let (payloads, mut images): (Vec<_>, Vec<_>) = (0..4)
        .map(|seed| symbol(20 + seed, 94, Palette::rgb8(), 900))
        .unzip();
    let side = images[1].width();
    let cover = RgbImage::from_pixel(side, side * 7 / 10, Rgb([200, 160, 120]));
    imageops::replace(&mut images[1], &cover, 0, 0);
    let page = sheet(&images, 2, 8 * MODULE);
    let photo = shoot(&page, 2.4, tilted());
    let found = decode_all(&photo, &DecodeOptions::new());
    let expected = [&payloads[0], &payloads[2], &payloads[3]];
    assert_eq!(messages(&found), expected);
    assert_eq!(found.unreadable().len(), 1);
}

/// A page of `count` symbols whose anchors all lie on one lattice.
fn shared_lattice(count: u64, draw: impl Fn(u64) -> RgbImage) -> DynamicImage {
    let images = (0..count).map(draw).collect::<Vec<_>>();
    sheet(&images, 3, 14 * MODULE).into()
}

#[test]
fn unusable_messages_hide_no_others() {
    let photo = shared_lattice(6, |index| {
        let bytes = if index % 3 == 0 { 200 } else { 50 };
        symbol(80 + index, 58, Palette::rgb8(), bytes).1
    });
    let found = decode_all(&photo, &DecodeOptions::new().with_max_message_bytes(100));
    assert_eq!(found.symbols().len(), 4);
    let errors = found.unreadable().iter().map(UnreadableSymbol::error);
    assert_eq!(
        errors.collect::<Vec<_>>(),
        [&QoolrError::MessageTooLarge { limit: 100 }; 2]
    );
}

#[test]
fn damaged_symbols_hide_no_others() {
    let photo = shared_lattice(9, |index| {
        let draw = |seed| symbol(seed, 58, Palette::rgb8(), 200).1;
        let image = draw(90 + index);
        if index % 3 != 1 {
            return image;
        }
        // Neighboring modules come from four different symbols.
        let sources = [190, 290, 390, 490].map(|seed| draw(seed + index));
        RgbImage::from_fn(image.width(), image.height(), |x, y| {
            let source = (x / MODULE + 2 * (y / MODULE)) % 4;
            *sources[source as usize].get_pixel(x, y)
        })
    });
    let found = decode_all(&photo, &DecodeOptions::new());
    assert_eq!(found.symbols().len(), 6);
    assert!(!found.unreadable().is_empty());
}

#[test]
fn symbols_beyond_the_limit_do_not_count_as_damaged() {
    let photo = shared_lattice(4, |index| symbol(70 + index, 58, Palette::rgb8(), 100).1);
    for limit in 1..=4 {
        let found = decode_all(&photo, &DecodeOptions::new().with_max_symbols(limit));
        assert_eq!(found.symbols().len(), limit);
        assert!(found.unreadable().is_empty(), "limit {limit}");
    }
}

#[test]
fn copies_and_symbols_at_the_very_edge_are_all_found() {
    let (payload, image) = symbol(30, 76, Palette::rgb8(), 200);
    let side = image.width();
    let mut page = RgbImage::from_pixel(3 * side, side, Rgb([230; 3]));
    imageops::replace(&mut page, &image, 0, 0);
    imageops::replace(&mut page, &image, i64::from(2 * side), 0);
    let photo = DynamicImage::from(page).resize(570, 190, imageops::FilterType::Triangle);
    let found = decode_all(&photo, &DecodeOptions::new());
    assert_eq!(messages(&found), [&payload, &payload]);
}

#[test]
fn the_thread_count_does_not_matter() {
    let images = (0..4)
        .map(|seed| symbol(40 + seed, 58, Palette::rgb8(), 100).1)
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
    assert_eq!(single.symbols().len(), 4);
    assert_eq!(single, read(4));
}

#[test]
fn bent_and_steeply_tilted_symbols_are_followed() {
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
    let (payload, image) = symbol(50, 112, Palette::rgb8(), 400);
    for (name, flatten, tilt) in surfaces {
        let camera = Camera {
            rotation: 17.0,
            tilt,
            ..Camera::default()
        };
        let photo = shoot(&bend(&image, flatten), 3.6, camera);
        let decoded = decode_image(&photo).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(decoded.message(), payload, "{name}");
    }
}

#[test]
fn busy_scenes_without_a_symbol_contain_nothing() {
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
