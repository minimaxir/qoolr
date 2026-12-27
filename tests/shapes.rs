//! Codes cut into shapes.
#![cfg(feature = "icons")]
#![allow(missing_docs)]

#[allow(dead_code)]
mod support;

use qoolr::image::{DynamicImage, Rgb, RgbImage, Rgba, RgbaImage, imageops};
use qoolr::{
    DecodeOptions, DecodedCode, Drawing, Logo, QoolrConfig, QoolrError, Shape, SquareStyle,
    decode_all, decode_image, encode_bytes,
};
use support::camera::{Camera, Rng, photograph};

/// Icons with wide and narrow parts, holes and thin lines.
const ICONS: [&str; 12] = [
    "heart",
    "star",
    "cat",
    "ghost",
    "cloud",
    "circle",
    "comment",
    "crown",
    "github",
    "apple",
    "gear",
    "face-smile",
];

fn icon(name: &str) -> Shape {
    Shape::from_icon(name).expect("a known icon")
}

/// A ring with a gap at its left, on a transparent background.
fn broken_ring() -> RgbaImage {
    RgbaImage::from_fn(300, 200, |x, y| {
        let (x, y) = (x as f32 - 150.0, y as f32 - 100.0);
        let is_inside = (40.0..90.0).contains(&x.hypot(y)) && (x > 0.0 || y.abs() > 8.0);
        Rgba([20, 90, 200, if is_inside { 255 } else { 0 }])
    })
}

/// Photographs `message` in the shape of every icon and reads it back.
fn assert_icons_survive(message: &[u8], style: SquareStyle, pixels: f32, camera: &Camera) {
    for (index, name) in ICONS.into_iter().enumerate() {
        let config = QoolrConfig::new().with_shape(icon(name));
        let code = encode_bytes(message, &config).expect("the message fits");
        let image = code
            .drawing()
            .with_square_style(style)
            .with_background([255; 3])
            .to_image()
            .expect("every icon is readable");
        let camera = Camera {
            footprint: pixels * code.side() as f32,
            rotation: 25.0 * index as f32,
            tilt: 10.0,
            seed: camera.seed + index as u64,
            ..camera.clone()
        };
        let found = decode_image(&photograph(&image, &camera).into());
        let found = found.unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(found.message(), message, "{name}");
    }
}

#[test]
fn short_messages_survive_photos() {
    let message = Rng::new(1).bytes(300);
    assert_icons_survive(&message, SquareStyle::Solid, 2.2, &Camera::default());
}

#[test]
fn long_messages_survive_photos() {
    for (bytes, style) in [
        (1000, SquareStyle::Dots),
        (2500, SquareStyle::Solid),
        (6000, SquareStyle::Rounded),
    ] {
        let message = Rng::new(bytes as u64).bytes(bytes);
        assert_icons_survive(&message, style, 2.2, &Camera::default());
    }
}

#[test]
fn long_texts_survive_photos() {
    let text = include_str!("../README.md");
    assert!(text.len() > 8000);
    assert_icons_survive(text.as_bytes(), SquareStyle::Fluid, 2.2, &Camera::default());
}

#[test]
fn long_messages_survive_poor_photos() {
    let message = Rng::new(2).bytes(1500);
    assert_icons_survive(&message, SquareStyle::Solid, 2.6, &Camera::poor());
}

#[test]
fn shapes_combine_with_square_shapes_and_palettes() {
    let styles = [
        (SquareStyle::Solid, "viridis8"),
        (SquareStyle::Fluid, "sunset8"),
        (SquareStyle::Dots, "candy4"),
        (SquareStyle::Rounded, "ocean8"),
        (SquareStyle::Diamonds, "neon8"),
    ];
    for (style, palette) in styles {
        let palette = palette.parse().expect("a known name");
        let config = QoolrConfig::new()
            .with_palette(palette)
            .with_shape(icon("heart"));
        let code = encode_bytes("styled", &config).expect("the message fits");
        let image = code.drawing().with_square_style(style).to_image();
        let image = image.unwrap_or_else(|error| panic!("{style:?}: {error}"));
        let found = decode_image(&image.into()).expect("readable");
        assert_eq!(found.message(), b"styled", "{style:?}");
    }
}

#[test]
fn thin_shapes_are_found_beside_others() {
    const CELL: u32 = 720;
    // The last one is too thin for an unbroken lattice of anchors.
    let names = ["heart", "cloud", "github"];
    let mut page = RgbImage::from_pixel(CELL * names.len() as u32, CELL, Rgb([255; 3]));
    for (index, name) in (0..).zip(names) {
        let config = QoolrConfig::new().with_shape(icon(name));
        let code = encode_bytes(name, &config).expect("the message fits");
        let drawing = code.drawing().with_background([255; 3]);
        let image = drawing.with_max_pixels(CELL).to_image().expect("readable");
        imageops::replace(&mut page, &image, i64::from(CELL * index), 0);
    }
    let camera = Camera {
        footprint: 900.0,
        rotation: 8.0,
        ..Camera::default()
    };
    for photo in [photograph(&page, &camera), page] {
        let found = decode_all(&photo.into(), &DecodeOptions::new());
        let texts = found.codes().iter().map(DecodedCode::message_text);
        assert!(texts.eq(names.map(Some)));
        assert!(found.unreadable().is_empty());
    }
}

#[test]
fn silhouettes_are_traced_from_pictures() {
    let message = Rng::new(3).bytes(400);
    let shape = Shape::from_picture(&broken_ring()).expect("there is a silhouette");
    let code = encode_bytes(&message, &QoolrConfig::new().with_shape(shape)).expect("it fits");
    let image = code.drawing().to_transparent_image().expect("readable");
    let opacity = |x: f32, y: f32| {
        let side = image.width() as f32;
        image.get_pixel((x * side) as u32, (y * side) as u32).0[3]
    };
    // The hole, the gap, a corner and the solid right side of the ring.
    assert_eq!(
        [opacity(0.5, 0.5), opacity(0.12, 0.5), opacity(0.02, 0.02)],
        [0; 3]
    );
    assert_eq!(opacity(0.88, 0.5), 255);
    let mut page = RgbaImage::from_pixel(image.width(), image.height(), Rgba([90, 90, 90, 255]));
    imageops::overlay(&mut page, &image, 0, 0);
    let found = decode_image(&page.into()).expect("readable on any background");
    assert_eq!(found.message(), message);
}

#[test]
fn lines_are_drawn_on_request_and_stand_out_from_the_background() {
    let config = QoolrConfig::new().with_shape(icon("heart"));
    let code = encode_bytes("line", &config).expect("it fits");
    for (background, line) in [([255; 3], [0; 3]), ([10, 10, 30], [255; 3])] {
        for style in [SquareStyle::Solid, SquareStyle::Diamonds] {
            let bare = code
                .drawing()
                .with_square_style(style)
                .with_background(background);
            let drawing = bare.with_outline_width(1.0);
            // Past the edge of the line, which is mixed with the background.
            let outermost = |drawing: Drawing| {
                let image = drawing.to_image().expect("readable");
                let row = image.height() / 3;
                let mut pixels = (0..image.width()).map(|x| image.get_pixel(x, row).0);
                pixels.by_ref().find(|&color| color != background)?;
                pixels.nth(4)
            };
            assert_eq!(outermost(drawing), Some(line), "{style:?} {background:?}");
            let red = bare.with_outline_color([200, 0, 0]);
            assert_eq!(outermost(red), Some([200, 0, 0]));
            let image = bare.to_image().expect("readable");
            let found = decode_image(&image.into()).expect("readable without a line");
            assert_eq!(found.message(), b"line");
            let [with, without] =
                [drawing, bare].map(|drawing| drawing.to_transparent_image().expect("readable"));
            let opaque = |image: &RgbaImage| image.pixels().filter(|pixel| pixel.0[3] > 0).count();
            assert!(opaque(&without) < opaque(&with));
        }
    }
}

#[test]
fn transparent_edges_keep_the_color_of_the_line() {
    let shape = Shape::from_picture(&broken_ring()).expect("there is a silhouette");
    let code = encode_bytes("edge", &QoolrConfig::new().with_shape(shape)).expect("it fits");
    let image = code
        .drawing()
        .with_background([255; 3])
        .with_outline_color([0; 3])
        .to_transparent_image()
        .expect("readable");
    let edge = image
        .pixels()
        .filter(|pixel| (100..255).contains(&pixel.0[3]))
        .collect::<Vec<_>>();
    assert!(edge.len() > 100);
    assert!(
        edge.iter()
            .all(|pixel| pixel.0[..3].iter().all(|&value| value < 8))
    );
}

#[test]
fn unusable_shapes_are_errors() {
    let blank = RgbaImage::new(20, 20);
    assert_eq!(Shape::from_picture(&blank), Err(QoolrError::EmptyShape));
    let line = RgbaImage::from_fn(400, 2, |_, _| Rgba([0, 0, 0, 255]));
    let config = QoolrConfig::new().with_shape(Shape::from_picture(&line).expect("a thin bar"));
    assert_eq!(encode_bytes("x", &config), Err(QoolrError::ShapeTooNarrow));
    let small = QoolrConfig::new().with_shape(icon("star")).with_side(58);
    assert_eq!(encode_bytes("x", &small), Err(QoolrError::ShapeTooNarrow));
}

#[test]
fn thin_shapes_are_refused_where_they_cannot_be_read() {
    let mut refused = 0;
    for name in ["opencart", "node-js", "nfc-directional", "salesforce"] {
        let config = QoolrConfig::new().with_shape(icon(name));
        let code = encode_bytes(name, &config).expect("the message fits");
        for pixels in [1, 2, 4, 8] {
            let drawing = code.drawing().with_square_pixels(pixels);
            let images = [
                drawing.to_image().map(DynamicImage::from),
                drawing.to_transparent_image().map(DynamicImage::from),
            ];
            for image in images {
                match image {
                    Ok(image) => {
                        let decoded = decode_image(&image)
                            .unwrap_or_else(|error| panic!("{name} at {pixels}: {error}"));
                        assert_eq!(decoded.message_text(), Some(name));
                    }
                    Err(error) => {
                        assert_eq!(error, QoolrError::UnreadableDrawing);
                        refused += 1;
                    }
                }
            }
        }
    }
    assert!((2..24).contains(&refused), "{refused}");
}

#[test]
fn small_drawings_of_thin_shapes_are_refused() {
    let code = QoolrConfig::new().with_shape(icon("opencart"));
    let single = encode_bytes("opencart", &code).expect("the message fits");
    let refusal = QoolrError::UnreadableDrawing;
    let small = single.drawing().with_square_pixels(1);
    assert_eq!(small.to_image().err(), Some(refusal.clone()));
    let limited = single.drawing().with_max_pixels(single.side() as u32 + 2);
    assert_eq!(limited.to_image().err(), Some(refusal));
    // Vector graphics have no size of their own.
    assert!(small.to_svg(false).is_ok());
}

#[test]
fn compact_shapes_read_at_one_pixel_per_square() {
    for name in ["heart", "cat", "github"] {
        let config = QoolrConfig::new().with_shape(icon(name));
        let code = encode_bytes(name, &config).expect("the message fits");
        let image = code.drawing().with_square_pixels(1).to_image();
        let decoded = decode_image(&image.expect("readable").into()).expect("readable");
        assert_eq!(decoded.message_text(), Some(name));
    }
}

#[test]
fn logos_fit_into_shapes() {
    let logo = broken_ring();
    let config = QoolrConfig::new().with_shape(icon("circle")).with_side(112);
    let code = encode_bytes("with a logo", &config).expect("the message fits");
    let drawing = code.drawing().with_logo(Logo::new(&logo));
    let image = drawing.to_image().expect("readable");
    let found = decode_image(&image.into()).expect("readable");
    assert_eq!(found.message(), b"with a logo");
}

#[test]
fn shapes_cost_capacity_in_proportion() {
    let fits = |bytes: usize, shape: Option<&Shape>| {
        let config = QoolrConfig::new().with_side(148);
        let config = match shape {
            Some(shape) => config.with_shape(shape.clone()),
            None => config,
        };
        encode_bytes(Rng::new(1).bytes(bytes), &config).is_ok()
    };
    let largest = |shape| {
        (100..4000)
            .step_by(50)
            .filter(|&bytes| fits(bytes, shape))
            .count()
    };
    let share = largest(Some(&icon("circle"))) as f32 / largest(None) as f32;
    // A circle covers 79% of its square.
    assert!((0.68..0.80).contains(&share), "{share}");
}
