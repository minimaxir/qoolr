//! Speed of encoding, drawing and decoding.
#![allow(missing_docs)]

#[allow(dead_code)]
#[path = "../tests/support/mod.rs"]
mod support;

use std::hint::black_box;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use qoolr::image::DynamicImage;
use qoolr::{Code, Palette, QoolrConfig, decode_image, encode_bytes};
use support::camera::{Camera, Rng, photograph};

const MESSAGE_BYTES: usize = 2048;

fn code(palette: Palette) -> Code {
    let config = QoolrConfig::new().with_side(112).with_palette(palette);
    encode_bytes(Rng::new(1).bytes(MESSAGE_BYTES), &config).expect("the message fits")
}

fn photo(code: &Code, camera: &Camera) -> DynamicImage {
    let image = code.drawing().to_image().expect("drawable");
    photograph(&image, camera).into()
}

fn encode(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("encode");
    group.throughput(Throughput::Bytes(MESSAGE_BYTES as u64));
    let random = Rng::new(1).bytes(MESSAGE_BYTES);
    let mut words = "the quick brown fox jumps over a lazy dog while heavy rain falls on old stone"
        .split(' ')
        .collect::<Vec<_>>();
    let mut rng = Rng::new(3);
    let mut text = String::new();
    while text.len() < MESSAGE_BYTES {
        let count = words.len();
        words.swap(0, rng.next_u64() as usize % count);
        text.extend([words[0], " "]);
    }
    let text = &text[..MESSAGE_BYTES];
    let config = QoolrConfig::new().with_side(112);
    group.bench_function("random bytes, stored", |bencher| {
        let config = config.clone().with_compression(false);
        bencher.iter(|| encode_bytes(black_box(&random), &config));
    });
    group.bench_function("text, compressed", |bencher| {
        bencher.iter(|| encode_bytes(black_box(text), &config));
    });
    group.finish();

    let code = code(Palette::rgb8());
    criterion.bench_function("draw/32 pixels per square", |bencher| {
        bencher.iter(|| black_box(&code).drawing().to_image());
    });
}

fn decode(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("decode");
    group.sample_size(20);
    let poor = Camera::poor();
    let gradient = "viridis8".parse().expect("a known palette");
    for (name, palette, camera) in [
        ("ordinary photo, rgb8", Palette::rgb8(), Camera::default()),
        ("ordinary photo, viridis8", gradient, Camera::default()),
        ("poor photo, rgb8", Palette::rgb8(), poor),
    ] {
        let photo = photo(&code(palette), &camera);
        assert!(decode_image(&photo).is_ok(), "{name} must be readable");
        group.bench_function(name, |bencher| {
            bencher.iter(|| decode_image(black_box(&photo)));
        });
    }
    let drawing: DynamicImage = code(Palette::rgb8())
        .drawing()
        .to_image()
        .expect("drawable")
        .into();
    group.bench_function("screenshot, rgb8", |bencher| {
        bencher.iter(|| decode_image(black_box(&drawing)));
    });
    group.finish();
}

criterion_group!(benches, encode, decode);
criterion_main!(benches);
