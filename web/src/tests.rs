//! Tests of the page's module. They run natively and, through wasm-pack, as WebAssembly.

use qoolr::image::{DynamicImage, GenericImageView, Rgba, RgbaImage, codecs::png::FilterType};
use qoolr::{QoolrError, open_image};
use wasm_bindgen_test::wasm_bindgen_test;

use crate::encoder::predict_limit;
use crate::{
    Condition, DecodedCode, Encoder, Severity, StressTest, decode, decode_pixels, explain,
    palette_samples, picture,
};

const TEXT: &str = "Meet at the clock, 7 pm. \u{1f550} Zürich, 東京";

/// Text that hardly gets shorter by compression.
fn noise(length: usize) -> String {
    let mut state = 1_u64;
    let letters = std::iter::repeat_with(|| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        char::from(b'!' + (state % 94) as u8)
    });
    letters.take(length).collect()
}

fn encoder(palette: &str) -> Encoder {
    let mut encoder = Encoder::new();
    assert!(encoder.set_palette(palette).is_ok(), "{palette}");
    encoder
}

/// Encodes, draws and checks `text`.
fn make(encoder: &mut Encoder, text: &str) {
    let message = text.as_bytes();
    assert!(encoder.encode(message).is_ok());
    assert!(encoder.draw().is_ok());
    assert_eq!(encoder.flaw(message), None);
}

/// Image file with a filled circle, dark on white.
fn disc() -> Box<[u8]> {
    let image = RgbaImage::from_fn(200, 200, |x, y| {
        let is_inside = (x as f32 - 99.5).hypot(y as f32 - 99.5) < 90.0;
        Rgba(if is_inside {
            [20, 40, 90, 255]
        } else {
            [255; 4]
        })
    });
    picture::png(&image, FilterType::NoFilter)
        .expect("a small image")
        .into()
}

#[wasm_bindgen_test]
fn png_files_keep_every_pixel_and_store_opacity_only_if_needed() {
    for (alpha, channels) in [(255, 3), (90, 4)] {
        let image = RgbaImage::from_fn(60, 40, |x, y| Rgba([x as u8, y as u8, 7, alpha]));
        let file = picture::png(&image, FilterType::NoFilter).expect("a small image");
        let decoded = open_image(&file).expect("a PNG file");
        assert_eq!(decoded.color().channel_count(), channels);
        assert_eq!(decoded.into_rgba8(), image);
    }
}

fn all_texts(codes: &[DecodedCode]) -> Vec<String> {
    codes.iter().filter_map(DecodedCode::text).collect()
}

fn texts(file: &[u8]) -> Vec<String> {
    let codes = decode(file, None).map(|mut reading| reading.take_codes());
    codes.map(|codes| all_texts(&codes)).unwrap_or_default()
}

#[wasm_bindgen_test(unsupported = test)]
fn files_give_the_text_back() {
    for palette in [
        "rgb8",
        "retro4",
        "viridis16",
        "#14183c,#c8285a,#ff8c5a,#fff0dc",
    ] {
        let mut encoder = encoder(palette);
        make(&mut encoder, TEXT);
        assert_eq!(
            texts(&encoder.png().unwrap_or_default()),
            [TEXT],
            "{palette}"
        );
        assert!(encoder.svg().is_ok_and(|svg| svg.starts_with("<svg")));
    }
}

#[wasm_bindgen_test(unsupported = test)]
fn every_square_style_and_background_can_be_read() {
    for style in ["solid", "fluid", "dots", "rounded", "diamonds"] {
        for background in [None, Some("#000000"), Some("#8a9396")] {
            let mut encoder = encoder("retro8");
            assert!(encoder.set_square_style(style).is_ok());
            assert!(
                encoder
                    .set_background(background.map(str::to_owned))
                    .is_ok()
            );
            make(&mut encoder, TEXT);
        }
    }
}

#[wasm_bindgen_test(unsupported = test)]
fn transparent_images_show_only_the_code() {
    let mut encoder = encoder("retro8");
    encoder.set_transparent(true);
    make(&mut encoder, TEXT);
    let image = open_image(&encoder.png().unwrap_or_default()).expect("a PNG file");
    assert_eq!(image.get_pixel(0, 0).0[3], 0);
    let center = encoder.pixels() / 2;
    assert_eq!(image.get_pixel(center, center).0[3], 255);
}

#[wasm_bindgen_test(unsupported = test)]
fn own_images_work_as_shape_picture_and_logo() {
    let mut shaped = encoder("sunset8");
    assert!(shaped.set_shape(Some(disc())).is_ok());
    make(&mut shaped, TEXT);
    assert_eq!(texts(&shaped.png().unwrap_or_default()), [TEXT]);

    for (picture, logo) in [(Some(disc()), None), (None, Some(disc()))] {
        for palette in ["sunset8", "picture8"] {
            let mut encoder = encoder(palette);
            assert!(encoder.set_picture(picture.clone()).is_ok());
            assert!(encoder.set_logo(logo.clone()).is_ok());
            make(&mut encoder, TEXT);
        }
    }
    let mut removed = encoder("sunset8");
    assert!(removed.set_shape(Some(disc())).is_ok());
    assert!(removed.set_shape(None).is_ok());
    make(&mut removed, TEXT);
    assert_eq!(removed.side(), 22);
}

#[wasm_bindgen_test(unsupported = test)]
fn shapes_have_a_line_only_if_asked_for() {
    let mut encoder = encoder("retro8");
    assert!(encoder.set_shape(Some(disc())).is_ok());
    for (color, squares, width) in [
        (None, None, "0"),
        (Some("#c8285a"), None, "2"),
        (Some("#c8285a"), Some(0.5), "1"),
        (None, Some(5.0), "2"),
    ] {
        assert!(encoder.set_outline_color(color.map(str::to_owned)).is_ok());
        if let Some(squares) = squares {
            encoder.set_outline_width(squares);
        }
        make(&mut encoder, TEXT);
        let svg = encoder.svg().unwrap_or_default();
        assert!(svg.contains(&format!("stroke-width=\"{width}\"")));
        assert_eq!(svg.contains("stroke=\"#c8285a\""), color.is_some());
        assert_eq!(texts(&encoder.png().unwrap_or_default()), [TEXT]);
    }
}

#[wasm_bindgen_test(unsupported = test)]
fn supplied_shapes_can_be_read() {
    for file in [
        &include_bytes!("../shapes/apple.webp")[..],
        include_bytes!("../shapes/cat.webp"),
        include_bytes!("../shapes/cloud.webp"),
        include_bytes!("../shapes/dove.webp"),
        include_bytes!("../shapes/frog.webp"),
        include_bytes!("../shapes/github.webp"),
        include_bytes!("../shapes/heart.webp"),
        include_bytes!("../shapes/house.webp"),
        include_bytes!("../shapes/key.webp"),
        include_bytes!("../shapes/leaf.webp"),
        include_bytes!("../shapes/moon.webp"),
        include_bytes!("../shapes/star.webp"),
    ] {
        let mut encoder = encoder("retro8");
        assert!(encoder.set_shape(Some(file.into())).is_ok());
        make(&mut encoder, TEXT);
    }
}

#[wasm_bindgen_test(unsupported = test)]
fn invalid_images_are_noticed_and_explained() {
    let mut encoder = encoder("retro8");
    make(&mut encoder, TEXT);
    let flaw = encoder.flaw(b"another text").expect("the texts differ");
    assert_eq!(
        explain::invalid(flaw, &encoder.remedies()),
        "This image is not a valid code: reading it back gives something else. Try more error \
         correction or solid squares."
    );
    assert!(
        Encoder::new().flaw(TEXT.as_bytes()).is_some(),
        "nothing was drawn"
    );

    encoder.set_square_pixels(1);
    assert!(encoder.set_background(Some("#000000".into())).is_ok());
    let remedies = encoder.remedies();
    assert!(remedies.contains(&"more pixels per square"));
    encoder.set_image_pixels(24);
    assert!(encoder.remedies().contains(&"a larger image size"));
    assert!(remedies.contains(&"another background"));
}

#[wasm_bindgen_test(unsupported = test)]
fn more_error_correction_repairs_pictures() {
    let mut encoder = encoder("retro8");
    assert!(encoder.set_picture(Some(disc())).is_ok());
    assert!(encoder.set_error_correction("low").is_ok());
    assert_eq!(encoder.store(TEXT.as_bytes()), Ok(()));
    assert_eq!(encoder.drawn().err(), Some(QoolrError::UnreadableDrawing));
    assert_eq!(encoder.remedies(), ["more error correction", "no picture"]);

    assert!(encoder.set_error_correction("medium").is_ok());
    make(&mut encoder, TEXT);
}

#[wasm_bindgen_test(unsupported = test)]
fn text_that_does_not_fit_is_explained() {
    let mut encoder = encoder("rgb8");
    encoder.set_side(Some(58));
    let error = encoder.store(noise(5000).as_bytes());
    let Err(QoolrError::MessageTooLong { length, capacity }) = error else {
        panic!("{error:?}");
    };
    let message = explain::too_long(length, capacity, &encoder.enlargements());
    assert!(
        message.starts_with("This is too long: it takes 4"),
        "{message}"
    );
    assert!(message.contains("and 562 fit"), "{message}");
    let advice = "choose a larger code size, less error correction or more colors.";
    assert!(message.ends_with(advice), "{message}");
}

#[wasm_bindgen_test(unsupported = test)]
fn the_longest_text_is_predicted() {
    // Texts that fit are never longer than the prediction, and others always are.
    assert_eq!(predict_limit(900, 562, 562), 900);
    assert!(predict_limit(2000, 563, 562) < 2000);
    assert_eq!(predict_limit(0, 0, 562), 3 * 562);

    let prose = include_str!("../../README.md");
    for (palette, side) in [("retro4", 148), ("rgb8", 112), ("viridis16", 148)] {
        let mut encoder = encoder(palette);
        encoder.set_side(Some(side));
        let mut fits = |length: usize| {
            let text = &prose[..prose.floor_char_boundary(length)];
            let result = encoder.store(text.as_bytes());
            let limit = encoder.limit().expect("a valid text");
            assert_eq!(result.is_ok(), limit >= text.len(), "{palette} {length}");
            (result.is_ok(), limit)
        };
        let (_, early) = fits(300);
        let lengths = (0..prose.len()).step_by(100).collect::<Vec<_>>();
        let most = 100 * lengths.partition_point(|&length| fits(length).0);
        let error = early as f32 / most as f32 - 1.0;
        assert!(error.abs() < 0.25, "{palette}: {early} instead of {most}");
    }
}

#[wasm_bindgen_test(unsupported = test)]
fn images_stay_within_the_limit_of_canvases() {
    let mut encoder = encoder("rgb8");
    make(&mut encoder, TEXT);
    assert_eq!((encoder.square_pixels(), encoder.pixels()), (32, 24 * 32));
    encoder.set_side(Some(580));
    make(&mut encoder, TEXT);
    assert_eq!((encoder.square_pixels(), encoder.pixels()), (7, 582 * 7));
}

#[wasm_bindgen_test(unsupported = test)]
fn squares_fill_the_requested_image_size() {
    let mut encoder = encoder("rgb8");
    for (side, pixels, square) in [
        (22, 2048, 85),
        (22, 640, 26),
        (580, 2048, 3),
        (580, 640, 1),
        (580, 100, 1),
        (22, 100_000, 170),
    ] {
        encoder.set_side(Some(side));
        encoder.set_image_pixels(pixels);
        make(&mut encoder, TEXT);
        let size = (encoder.square_pixels(), encoder.pixels());
        assert_eq!(
            size,
            (square, (side as u32 + 2) * square),
            "{side}, {pixels}"
        );
    }
}

#[wasm_bindgen_test(unsupported = test)]
fn colors_follow_the_gradient() {
    let mut gradient = encoder("viridis4");
    make(&mut gradient, TEXT);
    let colors = gradient.colors();
    assert_eq!(colors.len(), 4);
    // From violet to yellow, so red rises from the first to the last color.
    assert!(colors[0][1..3] < colors[3][1..3], "{colors:?}");
    assert!(Encoder::new().colors().is_empty());

    assert_eq!(palette_samples("sunset", 8).len(), 8);
    assert_eq!(palette_samples("sunset", 8)[0], "#1b0b3b");
    let inks = ["#ffffff", "#000000", "#00aeef", "#ec008c"];
    assert_eq!(palette_samples("cmyk", 4), inks);
    assert!(palette_samples("no such palette", 8).is_empty());
}

#[wasm_bindgen_test(unsupported = test)]
fn settings_change_the_longest_text() {
    let limit = |encoder: &mut Encoder| {
        let _ = encoder.store(TEXT.as_bytes());
        encoder.limit()
    };
    let mut encoder = encoder("retro8");
    encoder.set_side(Some(184));
    let first = limit(&mut encoder);

    assert!(encoder.set_palette("retro16").is_ok());
    let more_colors = limit(&mut encoder);
    assert!(more_colors > first);
    assert!(encoder.set_error_correction("low").is_ok());
    let less_correction = limit(&mut encoder);
    assert!(less_correction > more_colors);
    encoder.set_side(Some(220));
    let larger = limit(&mut encoder);
    assert!(larger > less_correction);
    assert!(encoder.set_shape(Some(disc())).is_ok());
    let cut = limit(&mut encoder);
    assert!(cut.is_some() && cut < larger);

    encoder.set_side(Some(59));
    assert_eq!(limit(&mut encoder), None, "no code has this size");
}

#[wasm_bindgen_test(unsupported = test)]
fn the_longest_text_is_for_the_size_of_the_code() {
    let mut encoder = encoder("retro8");
    let mut limit = |text: &str, side| {
        encoder.set_side(side);
        assert!(encoder.store(text.as_bytes()).is_ok());
        encoder.limit()
    };
    let short = limit(TEXT, None);
    assert_eq!(short, limit(TEXT, Some(22)));
    assert!(short < limit(TEXT, Some(28)));

    let long: String = (0..2000).map(|number| format!("{number} ")).collect();
    assert!(short < limit(&long, None));
}

/// Photo with codes for `texts` side by side, 440 pixels apart.
fn photo_of(texts: &[&str]) -> RgbaImage {
    let width = 440 * texts.len() as u32;
    let mut photo = RgbaImage::from_pixel(width, 420, Rgba([200, 205, 210, 255]));
    for (text, left) in texts.iter().zip((20..).step_by(440)) {
        let mut encoder = encoder("rgb8");
        encoder.set_square_pixels(4);
        make(&mut encoder, text);
        let code = open_image(&encoder.png().unwrap_or_default()).expect("a PNG file");
        qoolr::image::imageops::overlay(&mut photo, &code, left, 30);
    }
    photo
}

#[wasm_bindgen_test(unsupported = test)]
fn several_codes_in_one_photo_are_numbered_in_order() {
    let photo = photo_of(&["left", "same", "same"]);
    let Ok(mut reading) = decode(
        &picture::png(&photo, FilterType::NoFilter).expect("a small image"),
        None,
    ) else {
        panic!("the photo is an image");
    };
    let codes = reading.take_codes();
    assert_eq!(all_texts(&codes), ["left", "same", "same"]);
    assert_eq!((reading.width(), reading.height()), (1320, 420));
    for (code, left) in codes.iter().zip([0.0, 440.0, 880.0]) {
        let corners = code.corners();
        assert_eq!(corners.len(), 8);
        assert!(
            corners
                .iter()
                .step_by(2)
                .all(|x| (left..left + 440.0).contains(x))
        );
    }
    assert!(reading.errors().is_empty() && reading.unreadable_corners().is_empty());
}

#[wasm_bindgen_test(unsupported = test)]
fn a_damaged_code_does_not_hide_the_others() {
    let mut photo = photo_of(&[&noise(1500), "intact"]);
    let mut state = 7_u32;
    for (x, y, pixel) in photo.enumerate_pixels_mut() {
        if (90..400).contains(&x) && (160..410).contains(&y) {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let [red, green, blue, _] = state.to_le_bytes();
            *pixel = Rgba([red, green, blue, 255]);
        }
    }
    let Ok(mut reading) = decode(
        &picture::png(&photo, FilterType::NoFilter).expect("a small image"),
        None,
    ) else {
        panic!("the photo is an image");
    };
    assert_eq!(all_texts(&reading.take_codes()), ["intact"]);
    assert_eq!(reading.unreadable_corners().len(), 8);
    assert_eq!(
        reading.errors(),
        ["Code 2: Too much of this code is damaged or blurred. Take a closer, sharper photo."]
    );
}

#[wasm_bindgen_test(unsupported = test)]
fn files_come_back_from_pixels() {
    let file = [0, 159, 146, 150];
    for picture in [None, Some(disc())] {
        let mut encoder = encoder("rgb8");
        encoder.set_file_name(Some("data.bin".into()));
        encoder.set_media_type(Some("application/octet-stream".into()));
        assert!(encoder.set_picture(picture.clone()).is_ok());
        assert!(encoder.encode(&file).is_ok() && encoder.draw().is_ok());
        assert_eq!(encoder.flaw(&file), None);

        let side = encoder.pixels();
        let Ok(mut reading) = decode_pixels(encoder.rgba().0, side, side, Some(picture.is_none()))
        else {
            panic!("the size is right");
        };
        let codes = reading.take_codes();
        assert_eq!(codes.len(), 1);
        assert_eq!((codes[0].message(), codes[0].text()), (file.to_vec(), None));
        assert_eq!(codes[0].file_name().as_deref(), Some("data.bin"));
        let media_type = codes[0].media_type();
        assert_eq!(media_type.as_deref(), Some("application/octet-stream"));
    }
    let mut encoder = encoder("rgb8");
    encoder.set_file_name(Some("../a".into()));
    assert_eq!(encoder.store(&file), Err(QoolrError::InvalidFileName));
}

#[wasm_bindgen_test(unsupported = test)]
fn unusable_files_are_explained() {
    let message = |file: &[u8]| explain::picture(&open_image(file).expect_err("no image"));
    let not_an_image = "This file is not a PNG, JPEG or WebP image. Choose one of these.";
    assert_eq!(message(b"plain text"), not_an_image);
    assert_eq!(message(b""), not_an_image);
    let file = disc();
    assert_eq!(
        message(&file[..file.len() / 2]),
        "The image file is damaged or incomplete. Save it again, or choose another."
    );
    let blank = RgbaImage::from_pixel(300, 300, Rgba([90, 120, 60, 255]));
    let blank = picture::png(&blank, FilterType::NoFilter);
    let Ok(mut reading) = decode(&blank.expect("a small image"), None) else {
        panic!("a blank image is an image");
    };
    assert!(reading.take_codes().is_empty() && reading.errors().is_empty());
}

/// Every condition with whether `text` was read under it.
fn trials(palette: &str, text: &str, severity: Severity) -> Vec<(Condition, bool)> {
    let mut encoder = encoder(palette);
    make(&mut encoder, text);
    let image = open_image(&encoder.png().unwrap_or_default()).expect("a PNG");
    let test = StressTest::of(&image).expect("a code to test");
    let result = |condition| {
        let trial = test.trial(condition, severity).expect("a photo");
        let is_read = trial.missed().is_empty();
        assert_eq!(is_read, trial.problem().is_none());
        assert_eq!(
            texts(&trial.photo()).len(),
            usize::from(is_read),
            "{condition:?}"
        );
        (condition, is_read)
    };
    CONDITIONS.map(result).to_vec()
}

const CONDITIONS: [Condition; 15] = [
    Condition::DimRoom,
    Condition::HardShadow,
    Condition::SteepAngle,
    Condition::FarAway,
    Condition::VeryFarAway,
    Condition::OutOfFocus,
    Condition::ShakyHand,
    Condition::Crumpled,
    Condition::Bottle,
    Condition::Coffee,
    Condition::Torn,
    Condition::Faded,
    Condition::Marker,
    Condition::Screen,
    Condition::ChatApp,
];

#[wasm_bindgen_test(unsupported = test)]
fn short_texts_survive_everyday_conditions() {
    for (condition, is_read) in trials("retro8", TEXT, Severity::Everyday) {
        assert!(is_read, "{condition:?}");
    }
}

// Failed readings take long, so this runs only natively.
#[test]
fn dense_codes_fail_some_extreme_conditions() {
    let results = trials("viridis16", &noise(2500), Severity::Extreme);
    let read = results.iter().filter(|(_, is_read)| *is_read).count();
    assert!((1..results.len()).contains(&read), "{results:?}");
}

#[wasm_bindgen_test(unsupported = test)]
fn trials_repeat_and_need_a_code() {
    let mut encoder = encoder("rgb4");
    make(&mut encoder, TEXT);
    let image = open_image(&encoder.png().unwrap_or_default()).expect("a PNG");
    let test = StressTest::of(&image).expect("a code to test");
    let photo = || {
        let trial = test.trial(Condition::Crumpled, Severity::Rough);
        trial.expect("a photo").photo()
    };
    assert_eq!(photo(), photo());
    assert!(StressTest::of(&DynamicImage::new_rgb8(200, 200)).is_none());
}

#[wasm_bindgen_test(unsupported = test)]
fn trials_know_where_every_code_is() {
    let test = StressTest::of(&photo_of(&["same", "same"]).into()).expect("two codes to test");
    for condition in CONDITIONS {
        let trial = test.trial(condition, Severity::Everyday).expect("a photo");
        let Ok(mut reading) = decode(&trial.photo(), None) else {
            panic!("the photo is an image");
        };
        let codes = reading.take_codes();
        assert_eq!(codes.len() + trial.missed().len(), 2, "{condition:?}");

        let places = trial.corners();
        let (places, _) = places.as_chunks::<8>();
        let side = (places[0][0] - places[0][2]).hypot(places[0][1] - places[0][3]);
        for code in &codes {
            let corners = code.corners();
            let error = |place: &[f32; 8]| {
                let errors = place.iter().zip(&corners).map(|(a, b)| (a - b).abs());
                errors.fold(0.0, f32::max) / side
            };
            let error = places.iter().map(error).fold(f32::MAX, f32::min);
            assert!(error < 0.06, "{condition:?}: {error}");
        }
    }
}

#[wasm_bindgen_test(unsupported = test)]
fn trials_tell_equal_codes_apart() {
    let test = StressTest::of(&photo_of(&["same", "same", "same"]).into()).expect("three codes");
    let trial = test.trial(Condition::Torn, Severity::Extreme);
    // The lower right corner is torn off.
    assert_eq!(trial.expect("a photo").missed(), [2]);
}
