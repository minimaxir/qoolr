//! Speed of encoding, drawing and decoding.
#![allow(missing_docs)]

#[allow(dead_code)]
#[path = "../tests/support/mod.rs"]
mod support;

use std::hint::black_box;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use qoolr::image::DynamicImage;
use qoolr::{Palette, QoolrConfig, Symbol, decode_image, encode_bytes};
use support::camera::{Camera, Rng, photograph};

const PAYLOAD_BYTES: usize = 2048;

fn symbol(palette: Palette) -> Symbol {
    let config = QoolrConfig::new()
        .with_side_modules(112)
        .with_palette(palette);
    encode_bytes(Rng::new(1).bytes(PAYLOAD_BYTES), &config).expect("the payload fits")
}

fn photo(symbol: &Symbol, camera: &Camera) -> DynamicImage {
    let image = symbol.drawing().to_image().expect("drawable");
    photograph(&image, camera).into()
}

fn encode(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("encode");
    group.throughput(Throughput::Bytes(PAYLOAD_BYTES as u64));
    let random = Rng::new(1).bytes(PAYLOAD_BYTES);
    let mut words = "the quick brown fox jumps over a lazy dog while heavy rain falls on old stone"
        .split(' ')
        .collect::<Vec<_>>();
    let mut rng = Rng::new(3);
    let mut text = String::new();
    while text.len() < PAYLOAD_BYTES {
        let count = words.len();
        words.swap(0, rng.next_u64() as usize % count);
        text.extend([words[0], " "]);
    }
    let text = &text[..PAYLOAD_BYTES];
    let config = QoolrConfig::new().with_side_modules(112);
    group.bench_function("random bytes, stored", |bencher| {
        let config = config.clone().with_compression(false);
        bencher.iter(|| encode_bytes(black_box(&random), &config));
    });
    group.bench_function("text, compressed", |bencher| {
        bencher.iter(|| encode_bytes(black_box(text), &config));
    });
    group.finish();

    let symbol = symbol(Palette::rgb8());
    criterion.bench_function("draw/32 pixels per module", |bencher| {
        bencher.iter(|| black_box(&symbol).drawing().to_image());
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
        let photo = photo(&symbol(palette), &camera);
        assert!(decode_image(&photo).is_ok(), "{name} must be readable");
        group.bench_function(name, |bencher| {
            bencher.iter(|| decode_image(black_box(&photo)));
        });
    }
    let drawing: DynamicImage = symbol(Palette::rgb8())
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
