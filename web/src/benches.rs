//! Criterion benchmarks of what the page does for every change and every photo, measured as
//! WebAssembly.

use std::hint::black_box;
use std::time::Duration;

use wasm_bindgen_test::{Criterion, wasm_bindgen_bench};

use crate::{Condition, Encoder, Severity, StressTest, decode};

const SHORT: &str = "https://github.com/minimaxir/icon-to-image";
const LONG: &str = include_str!("../../README.md");

fn encoder(text: &str) -> Encoder {
    let mut encoder = Encoder::new();
    let is_ready = encoder.set_palette("retro8").is_ok()
        && encoder.encode(text.as_bytes()).is_ok()
        && encoder.draw().is_ok();
    assert!(is_ready);
    encoder
}

#[wasm_bindgen_bench]
fn page(criterion: &mut Criterion) {
    let mut criterion = std::mem::take(criterion)
        .sample_size(30)
        .warm_up_time(Duration::from_millis(500))
        .measurement_time(Duration::from_secs(1));
    for (size, text) in [("link", SHORT), ("read-me", LONG)] {
        let mut encoder = encoder(text);
        criterion.bench_function(&format!("encode/{size}"), |bencher| {
            bencher.iter(|| encoder.encode(black_box(text.as_bytes())).is_ok());
        });
        criterion.bench_function(&format!("draw/{size}"), |bencher| {
            bencher.iter(|| encoder.draw().is_ok());
        });
        criterion.bench_function(&format!("check/{size}"), |bencher| {
            bencher.iter(|| encoder.check(black_box(text.as_bytes())).is_ok());
        });
        criterion.bench_function(&format!("save PNG/{size}"), |bencher| {
            bencher.iter(|| encoder.png().is_ok());
        });
        criterion.bench_function(&format!("save SVG/{size}"), |bencher| {
            bencher.iter(|| encoder.svg().is_ok());
        });
        let file = encoder.png().unwrap_or_default();
        criterion.bench_function(&format!("decode/{size}"), |bencher| {
            bencher.iter(|| decode(black_box(&file), None).is_ok());
        });
    }

    let file = encoder(SHORT).png().unwrap_or_default();
    let Ok(test) = StressTest::new(&file) else {
        panic!("the image shows a code");
    };
    for condition in [Condition::HardShadow, Condition::Crumpled] {
        criterion.bench_function(&format!("stress test/{condition:?}"), |bencher| {
            bencher.iter(|| test.run(black_box(condition), Severity::Rough).is_ok());
        });
    }

    let mut encoder = encoder(SHORT);
    let outline = include_bytes!("../outlines/cat.webp");
    let is_ready = encoder.set_outline(Some(outline[..].into())).is_ok()
        && encoder.encode(SHORT.as_bytes()).is_ok();
    assert!(is_ready);
    criterion.bench_function("draw/link in the outline of a cat", |bencher| {
        bencher.iter(|| encoder.draw().is_ok());
    });
}
