//! Behavior of the command line.
#![cfg(feature = "cli")]
#![allow(missing_docs)]

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

#[allow(dead_code)]
mod support;

use qoolr::image::codecs::jpeg::JpegEncoder;
use qoolr::image::imageops::replace;
use qoolr::image::{ImageEncoder, Rgb, RgbImage};
use qoolr::{ErrorCorrection, QoolrConfig, SIDES, encode_image};
use support::camera::{Camera, Rng, photograph};

/// An empty directory for one test.
fn directory(name: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    if path.exists() {
        fs::remove_dir_all(&path).expect("old files can be removed");
    }
    fs::create_dir_all(&path).expect("a directory can be created");
    path
}

/// Runs `qoolr` in `directory`, with `input` on standard input.
fn run(directory: &Path, arguments: &str, input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_qoolr"))
        .args(arguments.split_whitespace())
        .current_dir(directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the program starts");
    // The program may exit without reading its input.
    let _ = child.stdin.take().expect("piped").write_all(input);
    child.wait_with_output().expect("the program ends")
}

fn succeed(directory: &Path, arguments: &str, input: &[u8]) -> Vec<u8> {
    let output = run(directory, arguments, input);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{arguments}: {errors}");
    output.stdout
}

/// Runs a command that must fail and returns what it reports.
fn fail(directory: &Path, arguments: &str, code: i32) -> String {
    let output = run(directory, arguments, b"");
    let errors = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(output.status.code(), Some(code), "{arguments}: {errors}");
    errors
}

/// Text that does not compress well.
fn message(bytes: usize) -> Vec<u8> {
    let mut state = 1_u64;
    let mut next = || {
        state = state.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(11);
        b' ' + (state >> 58) as u8
    };
    (0..bytes).map(|_| next()).collect()
}

#[test]
fn messages_pass_through_pipes() {
    let directory = directory("pipes");
    let image = succeed(&directory, "encode - -o -", b"from a pipe\n");
    assert_eq!(succeed(&directory, "decode -", &image), b"from a pipe\n");
}

#[test]
fn every_lossless_format_and_style_reads_back() {
    let directory = directory("formats");
    for options in [
        "-o a.png --palette viridis8 --square-style fluid",
        "-o a.webp --palette #14183c,#c8285a,#ff8c5a,#fff0dc --max-pixels 500",
        "-o a.png --square-style dots --background #000000 --margin 3 --footprint 300",
        "-o a.jpg --error-correction extreme --no-compression",
        "-o a.png --shape heart --square-style rounded --outline-color #c8285a --outline-width 0.5",
        "-o a.webp --shape fa-cat --palette sunset --transparent",
    ] {
        succeed(&directory, &format!("encode --text hello {options}"), b"");
        let file = options.split_whitespace().nth(1).expect("a file name");
        assert_eq!(
            succeed(&directory, &format!("decode {file}"), b""),
            b"hello"
        );
    }
    succeed(&directory, "encode --text hello -o a.svg", b"");
    let svg = fs::read_to_string(directory.join("a.svg")).expect("written");
    assert!(svg.starts_with("<svg") && svg.ends_with("</svg>"));
    // Without a terminal, the default is an image too.
    let image = succeed(&directory, "encode --text hello", b"");
    assert_eq!(succeed(&directory, "decode -", &image), b"hello");
}

#[test]
fn pictures_are_loaded_from_files() {
    let directory = directory("pictures");
    RgbImage::from_pixel(30, 20, Rgb([200, 30, 60]))
        .save(directory.join("logo.png"))
        .expect("writable");
    let logo = "--logo logo.png --logo-position top-left --logo-percent 8";
    let arguments = format!("encode -t hi {logo} --watermark logo.png --watermark-percent 20");
    succeed(&directory, &format!("{arguments} -o a.png"), b"");
    assert_eq!(succeed(&directory, "decode a.png", b""), b"hi");
    succeed(&directory, &format!("{arguments} -o a.svg"), b"");
    let svg = fs::read_to_string(directory.join("a.svg")).expect("written");
    assert_eq!(svg.matches("<image ").count(), 2);
    succeed(&directory, "encode -t hi --shape logo.png -o a.png", b"");
    assert_eq!(succeed(&directory, "decode a.png", b""), b"hi");
    let picture = "encode -t hi --picture logo.png --palette picture --picture-percent 30";
    succeed(&directory, &format!("{picture} -o a.png"), b"");
    assert_eq!(succeed(&directory, "decode a.png", b""), b"hi");
    let errors = fail(
        &directory,
        "encode -t hi --logo logo.png --logo-percent 70 -o b.png",
        1,
    );
    assert!(
        errors.contains("too large") && !directory.join("b.png").exists(),
        "{errors}"
    );
}

#[test]
fn several_messages_do_not_go_into_one_file() {
    let directory = directory("several");
    for name in ["one", "two"] {
        succeed(&directory, &format!("encode -t {name} -o {name}.png"), b"");
    }
    // Repeated photos of a code count once.
    succeed(&directory, "decode one.png one.png -o out.txt", b"");
    let errors = fail(&directory, "decode one.png two.png -o out.txt", 1);
    assert!(errors.contains("2 messages") && errors.contains("--directory"));
    let names = fs::read_dir(&directory).expect("a directory").count();
    assert_eq!(names, 3, "nothing but the images and the first message");
    let read = fs::read_to_string(directory.join("out.txt")).expect("written");
    assert_eq!(read, "one");
    for output in ["", "-o -"] {
        let errors = fail(&directory, &format!("decode one.png two.png {output}"), 1);
        assert!(errors.contains("--directory") && errors.contains("--json"));
    }
}

#[test]
fn files_keep_their_name_and_type() {
    let directory = directory("names");
    fs::create_dir_all(directory.join("saved")).expect("writable");
    let png = b"\x89PNG\r\n\x1a\n\0\xff";
    fs::write(directory.join("dot.png"), png).expect("writable");
    succeed(&directory, "encode dot.png -o code.png", b"");
    let output = run(&directory, "decode code.png", b"");
    assert_eq!(output.stdout, png);
    let hint = String::from_utf8_lossy(&output.stderr);
    assert!(hint.contains("a file named dot.png; use --directory"));
    let saved = |name: &str| fs::read(directory.join("saved").join(name)).ok();
    for copy in ["dot.png", "dot_1.png", "dot_2.png"] {
        assert_eq!(saved(copy), None);
        succeed(&directory, "decode code.png -d saved", b"");
        assert_eq!(saved(copy).as_deref(), Some(&png[..]));
    }

    let encode = "encode - -o code.png --file-name .profile --media-type text/x-shellscript";
    succeed(&directory, encode, b"evil");
    let report = succeed(&directory, "decode code.png -d saved --json", b"");
    let report: serde_json::Value = serde_json::from_slice(&report).expect("valid JSON");
    let message = &report["messages"][0];
    assert_eq!(message["file_name"], ".profile");
    assert_eq!(message["media_type"], "text/x-shellscript");
    assert_eq!(message["file"], "saved/_profile");
    assert_eq!(saved("_profile").as_deref(), Some(&b"evil"[..]));

    succeed(&directory, "encode dot.png --no-file-name -o code.png", b"");
    succeed(&directory, "decode code.png -d saved", b"");
    assert_eq!(saved("message.bin").as_deref(), Some(&png[..]));
    fail(&directory, "encode -t a --file-name ../a -o b.png", 1);
    fail(&directory, "decode code.png -d missing", 1);
}

#[cfg(unix)]
#[test]
fn names_that_cannot_be_stored_are_left_out() {
    let directory = directory("odd_names");
    fs::write(directory.join("a:b.txt"), "text").expect("writable");
    let output = run(&directory, "encode a:b.txt -o code.png", b"");
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot be stored"));
    assert_eq!(succeed(&directory, "decode code.png", b""), b"text");
}

#[test]
fn photos_without_a_code_are_named_and_fail() {
    let directory = directory("blank");
    succeed(&directory, "encode --text fine -o fine.png", b"");
    RgbImage::from_pixel(300, 200, Rgb([255; 3]))
        .save(directory.join("blank.png"))
        .expect("writable");
    let output = run(&directory, "decode fine.png blank.png", b"");
    let errors = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.stdout, b"fine");
    assert_eq!(output.status.code(), Some(3));
    assert!(
        errors.contains("blank.png") && !errors.contains("fine.png"),
        "{errors}"
    );
    succeed(&directory, "decode --burst fine.png blank.png", b"");
}

#[test]
fn an_input_is_not_replaced_by_its_code() {
    let directory = directory("same");
    fs::write(directory.join("a.png"), b"mine").expect("writable");
    fail(&directory, "encode a.png -o ./a.png", 1);
    assert_eq!(fs::read(directory.join("a.png")).expect("kept"), b"mine");
    succeed(&directory, "encode -t hi -o b.png", b"");
    let photo = fs::read(directory.join("b.png")).expect("written");
    for arguments in [
        "decode b.png -o b.png",
        "encode -t hi --logo b.png -o b.png",
        "encode -t hi --picture b.png -o ./b.png",
    ] {
        let errors = fail(&directory, arguments, 1);
        assert!(errors.contains("is an input"), "{arguments}: {errors}");
    }
    assert_eq!(fs::read(directory.join("b.png")).expect("kept"), photo);
}

#[test]
fn existing_files_are_replaced_without_leftovers() {
    let directory = directory("replaced");
    succeed(&directory, "encode -t new -o a.png", b"");
    fs::write(directory.join("out.txt"), b"something longer").expect("writable");
    succeed(&directory, "decode a.png -o out.txt", b"");
    let read = fs::read_to_string(directory.join("out.txt")).expect("written");
    assert_eq!(read, "new");
    assert_eq!(fs::read_dir(&directory).expect("a directory").count(), 2);
}

#[cfg(unix)]
#[test]
fn files_in_read_only_folders_can_be_replaced() {
    use std::os::unix::fs::PermissionsExt;

    let directory = directory("read_only");
    let folder = directory.join("folder");
    fs::create_dir(&folder).expect("writable");
    fs::write(folder.join("out.txt"), b"something longer").expect("writable");
    succeed(&directory, "encode -t new -o a.png", b"");
    let allow = |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode));
    allow(0o555).expect("own folder");
    let output = run(&directory, "decode a.png -o folder/out.txt", b"");
    allow(0o755).expect("own folder");
    assert!(output.status.success());
    let read = fs::read(folder.join("out.txt")).expect("written");
    assert_eq!(read, b"new");
}

/// A photo that is stored sideways, like those of phones.
#[test]
fn photos_from_phones_are_turned_upright() {
    let directory = directory("rotation");
    // Yellow on the left, which is the top once the photo is turned clockwise.
    let photo = RgbImage::from_fn(300, 300, |x, _| {
        Rgb(if x < 100 {
            [255, 210, 60]
        } else {
            [30, 70, 180]
        })
    });
    let mut file = fs::File::create(directory.join("phone.jpg")).expect("writable");
    let mut encoder = JpegEncoder::new_with_quality(&mut file, 95);
    let exif = b"MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0";
    encoder
        .set_exif_metadata(exif.to_vec())
        .expect("supported by JPEG");
    encoder.encode_image(&photo).expect("a small image");
    let arguments = "encode -t hi --side 148 --picture phone.jpg --picture-percent 90 -o code.png";
    succeed(&directory, arguments, b"");
    let code = qoolr::image::open(directory.join("code.png")).expect("an image");
    let small = code.thumbnail_exact(3, 3).into_rgb8();
    for x in 0..3 {
        let [top, bottom] = [0, 2].map(|y| small.get_pixel(x, y).0);
        assert!(
            top[0] > top[2] && bottom[2] > bottom[0],
            "{top:?} {bottom:?}"
        );
    }
}

#[test]
fn json_describes_codes_and_messages() {
    let directory = directory("json");
    succeed(
        &directory,
        "encode -t hello -o a.png --palette viridis4",
        b"",
    );
    let output = succeed(&directory, "decode --json a.png", b"");
    let report: serde_json::Value = serde_json::from_slice(&output).expect("valid JSON");
    let code = &report["photos"][0]["codes"][0];
    assert_eq!(
        (code["side"].as_u64(), code["colors"].as_u64()),
        (Some(22), Some(4))
    );
    assert_eq!(report["messages"][0]["text"], "hello");
    assert_eq!(report["messages"][0].get("base64"), None);

    let image = succeed(&directory, "encode -", b"\xff\0");
    let report = succeed(&directory, "decode --json -", &image);
    let report: serde_json::Value = serde_json::from_slice(&report).expect("valid JSON");
    assert_eq!(report["messages"][0]["base64"], "/wA=");
}

#[test]
fn failures_have_helpful_messages_and_codes() {
    let directory = directory("failures");
    fs::write(directory.join("big.txt"), message(4000)).expect("writable");
    fs::write(directory.join("huge.txt"), Rng::new(1).bytes(200_000)).expect("writable");
    fs::write(directory.join("broken.png"), b"not an image").expect("writable");
    RgbImage::new(200, 200)
        .save(directory.join("black.png"))
        .expect("writable");
    for (arguments, code, hint) in [
        ("encode big.txt --side 76 -o a.png", 1, "more squares"),
        ("encode -t a --side 41 -o a.png", 1, "58 to 580"),
        ("encode -t a -o a.xyz", 1, "a.xyz"),
        ("encode -t a -o a.gif", 1, ".png"),
        (
            "encode -t a -o a.png --square-pixels 4000000000",
            1,
            "too large",
        ),
        ("encode -t a --palette viridis5", 2, "2, 4, 8 or 16"),
        (
            "encode -t a --palette virdis8",
            2,
            "mean viridis8? `qoolr pal",
        ),
        ("encode -t a --palette RBG", 2, "mean rgb?"),
        ("encode -t a --palette q", 2, "colors; `qoolr palettes`"),
        ("encode -t a --palette accent16", 2, "fewer colors"),
        ("encode -t a --shape haert", 1, "mean heart? `qoolr icons`"),
        ("encode -t a --shape qzqzqz", 1, "qzqzqz; `qoolr icons`"),
        ("icons haert", 1, "mean heart?"),
        ("palettes plsma", 1, "mean plasma?"),
        ("encode -t a --shape gone.png", 1, "cannot read gone.png"),
        ("encode huge.txt -o a.png", 1, "split"),
        ("decode broken.png", 1, "PNG, JPEG or WebP"),
        ("encode -t a --palette picture", 1, "--picture"),
        ("encode missing.txt", 1, "missing.txt"),
        ("decode broken.png", 1, "broken.png"),
        ("decode black.png", 3, "no code"),
        ("decode", 2, "Usage"),
        ("decode black.png --json -o -", 1, "standard output"),
        (
            "encode -t a --logo black.png --logo-percent NaN",
            2,
            "0 to 100",
        ),
    ] {
        let errors = fail(&directory, arguments, code);
        assert!(errors.contains(hint), "{arguments}: {errors}");
    }
}

#[test]
fn unreadable_drawings_are_not_saved() {
    let directory = directory("unreadable");
    let command = "encode --text thin --shape opencart -o thin.png --square-pixels";
    let errors = fail(&directory, &format!("{command} 1"), 1);
    assert!(errors.contains("more pixels per square"), "{errors}");
    assert!(!directory.join("thin.png").exists());
}

#[test]
fn icons_are_listed_by_name() {
    let directory = directory("icons");
    let names = succeed(&directory, "icons Heart", b"");
    let names = String::from_utf8(names).expect("text");
    assert!(names.lines().any(|name| name == "heart"));
    assert!(names.lines().all(|name| name.contains("heart")));
    fail(&directory, "icons no-such-icon", 1);
    let errors = fail(&directory, "encode -t hi --shape no-such-icon -o a.png", 1);
    assert!(errors.contains("no icon named no-such-icon"), "{errors}");
}

#[test]
fn palettes_are_listed_by_name() {
    let directory = directory("palettes");
    let names = succeed(&directory, "palettes viri", b"");
    assert_eq!(names, b"viridis\n");
    fail(&directory, "palettes no-such-palette", 1);
}

#[test]
fn other_colors_than_listed_are_mentioned() {
    let directory = directory("colors");
    let warns = |colors: &str| {
        let output = run(
            &directory,
            &format!("encode -t a --palette {colors} -o a.png"),
            b"",
        );
        String::from_utf8_lossy(&output.stderr).contains("not exactly your colors")
    };
    assert!(warns("#000000,#ffffff,#ff0000"));
    assert!(!warns("#14183c,#c8285a,#ff8c5a,#fff0dc"));
}

#[test]
fn capacity_lists_every_size() {
    let table = succeed(&directory("capacity"), "capacity --palette viridis4", b"");
    let table = String::from_utf8(table).expect("text");
    assert_eq!(table.lines().count(), 2 + SIDES.len());
}

/// A good code to the left of one that mixes the squares of two messages.
#[test]
fn a_damaged_code_next_to_a_good_one_is_a_failure() {
    let directory = directory("damaged");
    let config = QoolrConfig::new()
        .with_side(94)
        .with_error_correction(ErrorCorrection::Low)
        .with_compression(false)
        .with_square_pixels(8);
    let [good, other] =
        [1, 2].map(|seed| encode_image(Rng::new(seed).bytes(2500), &config).expect("it fits"));
    let (width, height) = good.dimensions();
    let mixed = RgbImage::from_fn(width, height, |x, y| {
        let source = if (x / 8 + y / 8) % 2 == 0 {
            &good
        } else {
            &other
        };
        *source.get_pixel(x, y)
    });
    let mut photo = RgbImage::from_pixel(2 * width + 60, height, Rgb([255; 3]));
    replace(&mut photo, &good, 0, 0);
    replace(&mut photo, &mixed, i64::from(width) + 60, 0);
    photo.save(directory.join("two.png")).expect("writable");
    let output = run(&directory, "decode two.png", b"");
    assert_eq!(output.stdout, Rng::new(1).bytes(2500));
    let report = run(&directory, "decode two.png --json", b"");
    let report: serde_json::Value = serde_json::from_slice(&report.stdout).expect("valid JSON");
    let unreadable = report["photos"][0]["unreadable"]
        .as_array()
        .expect("a list");
    assert_eq!(unreadable.len(), 1);
    assert_eq!(output.status.code(), Some(4));
}

#[test]
fn bursts_reveal_what_single_photos_do_not() {
    let directory = directory("burst");
    let message = Rng::new(30).bytes(2000);
    let config = QoolrConfig::new()
        .with_side(112)
        .with_error_correction(ErrorCorrection::Low)
        .with_square_pixels(8);
    let code = encode_image(&message, &config).expect("the message fits");
    for shot in 0..4 {
        let camera = Camera {
            footprint: 1.42 * code.width() as f32 / 8.0,
            rotation: 30.0 + shot as f32,
            seed: shot,
            ..Camera::default()
        };
        let photo = photograph(&code, &camera);
        let file = directory.join(format!("{shot}.png"));
        photo.save(file).expect("the photo can be saved");
    }
    let photos = "0.png 1.png 2.png 3.png";
    fail(&directory, &format!("decode {photos}"), 4);
    let output = succeed(&directory, &format!("decode --burst {photos} -o out"), b"");
    assert!(output.is_empty());
    let read = fs::read(directory.join("out")).expect("the message was written");
    assert_eq!(read, message);
}

#[test]
fn broken_files_do_not_hide_the_others() {
    let directory = directory("broken");
    succeed(&directory, "encode --text fine -o fine.png", b"");
    fs::write(directory.join("broken.png"), b"not an image").expect("writable");
    let output = run(&directory, "decode broken.png fine.png", b"");
    assert_eq!(output.stdout, b"fine");
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("broken.png"));
}
