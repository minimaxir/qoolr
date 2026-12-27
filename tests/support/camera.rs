//! Deterministic phone-camera simulation shared by the tests and benchmarks.
//!
//! Order follows the physical path: ink or screen colors, perspective, lighting, lens
//! blur, Bayer sensor with shot and read noise, demosaicing, tone curve, 4:2:0 JPEG.
//! It is a repeatable stress model, not a calibrated camera.

use image::{Rgb, RgbImage};
use jpeg_encoder::{ColorType, Encoder, SamplingFactor};

/// Supersampling per output pixel along each axis.
const OVERSAMPLE: usize = 4;

/// Capture conditions for one simulated photo.
#[derive(Debug, Clone)]
pub(crate) struct Camera {
    /// Camera pixels spanned by the source image's width when it is viewed head-on.
    pub(crate) footprint: f32,
    /// In-plane rotation in degrees.
    pub(crate) rotation: f32,
    /// Tilt away from the camera in degrees, about an axis at `tilt_axis` degrees.
    pub(crate) tilt: f32,
    pub(crate) tilt_axis: f32,
    /// Gaussian lens blur in output pixels.
    pub(crate) blur: f32,
    /// Straight-line hand shake in output pixels, and its direction in degrees.
    pub(crate) shake: f32,
    pub(crate) shake_angle: f32,
    /// Read-noise standard deviation in linear units of full scale.
    pub(crate) noise: f32,
    /// Per-channel light color; 1.0 is neutral.
    pub(crate) light: [f32; 3],
    /// Brightness lost across the frame, from 0 (even) to 1.
    pub(crate) falloff: f32,
    /// Overall exposure; values above 1 clip highlights.
    pub(crate) exposure: f32,
    /// JPEG quality, or `None` for a lossless capture.
    pub(crate) jpeg_quality: Option<u8>,
    /// Barrel distortion as a fraction of the half-diagonal.
    pub(crate) barrel: f32,
    /// Extra border around the source, as a fraction of its size.
    pub(crate) surround: f32,
    /// Seed for noise.
    pub(crate) seed: u64,
}

impl Default for Camera {
    /// An ordinary handheld shot in room light.
    fn default() -> Self {
        Self {
            footprint: 270.0,
            rotation: 0.0,
            tilt: 0.0,
            tilt_axis: 0.0,
            blur: 0.8,
            shake: 0.0,
            shake_angle: 0.0,
            noise: 0.012,
            light: [1.0, 0.95, 0.85],
            falloff: 0.15,
            exposure: 0.9,
            jpeg_quality: Some(85),
            barrel: 0.0,
            surround: 0.12,
            seed: 0,
        }
    }
}

impl Camera {
    /// A blurry, noisy and strongly compressed shot.
    pub(crate) fn poor() -> Self {
        Self {
            blur: 1.2,
            noise: 0.03,
            jpeg_quality: Some(70),
            ..Self::default()
        }
    }
}

/// Small deterministic generator for noise and random test cases.
#[derive(Debug, Clone)]
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x51_7c_c1_b7_27_22_0a_95)
    }

    pub(crate) fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^ (value >> 31)
    }

    pub(crate) fn range(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * ((self.next_u64() >> 40) as f32 / (1_u32 << 24) as f32)
    }

    pub(crate) fn normal(&mut self) -> f32 {
        let radius = (-2.0 * (1.0 - self.range(0.0, 1.0)).max(1e-9).ln()).sqrt();
        radius * (std::f32::consts::TAU * self.range(0.0, 1.0)).cos()
    }

    pub(crate) fn bytes(&mut self, count: usize) -> Vec<u8> {
        (0..count).map(|_| self.next_u64() as u8).collect()
    }
}

pub(crate) fn to_linear(value: u8) -> f32 {
    let value = f32::from(value) / 255.0;
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

pub(crate) fn to_srgb(value: f32) -> u8 {
    let value = value.clamp(0.0, 1.0);
    let encoded = if value <= 0.003_130_8 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    };
    (encoded * 255.0).round() as u8
}

/// Photographs `source` and returns the image a phone would save.
pub(crate) fn photograph(source: &RgbImage, camera: &Camera) -> RgbImage {
    let mut rng = Rng::new(camera.seed);
    let linear = std::array::from_fn::<f32, 256, _>(|value| to_linear(value as u8));
    let (source_w, source_h) = (source.width() as f32, source.height() as f32);
    let half_w = camera.footprint / 2.0;
    let half_h = half_w * source_h / source_w;

    // Camera at distance `depth` looking at a plane tilted about an in-plane axis.
    let depth = 3.0 * camera.footprint;
    let (tilt_sin, tilt_cos) = camera.tilt.to_radians().sin_cos();
    let (axis_sin, axis_cos) = camera.tilt_axis.to_radians().sin_cos();
    let (turn_sin, turn_cos) = camera.rotation.to_radians().sin_cos();
    let project = |x: f32, y: f32| {
        let (x, y) = (x * turn_cos - y * turn_sin, x * turn_sin + y * turn_cos);
        let along = x * axis_cos + y * axis_sin;
        let across = -x * axis_sin + y * axis_cos;
        let scale = depth / (depth + across * tilt_sin);
        let across = across * tilt_cos * scale;
        let along = along * scale;
        (
            along * axis_cos - across * axis_sin,
            along * axis_sin + across * axis_cos,
        )
    };
    let unproject = |x: f32, y: f32| {
        let along = x * axis_cos + y * axis_sin;
        let across = -x * axis_sin + y * axis_cos;
        // Solve across = a*cos*depth / (depth + a*sin) for a.
        let flat = across * depth / (depth * tilt_cos - across * tilt_sin);
        let along = along * (depth + flat * tilt_sin) / depth;
        let (x, y) = (
            along * axis_cos - flat * axis_sin,
            along * axis_sin + flat * axis_cos,
        );
        (x * turn_cos + y * turn_sin, -x * turn_sin + y * turn_cos)
    };

    let reach = 1.0 + 2.0 * camera.surround;
    let corners = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
        .map(|(x, y)| project(x * half_w * reach, y * half_h * reach));
    let extent_x = corners
        .iter()
        .map(|corner| corner.0.abs())
        .fold(0.0, f32::max);
    let extent_y = corners
        .iter()
        .map(|corner| corner.1.abs())
        .fold(0.0, f32::max);
    let width = ((2.0 * extent_x).ceil() as usize).next_multiple_of(2);
    let height = ((2.0 * extent_y).ceil() as usize).next_multiple_of(2);
    let half_diagonal = (extent_x * extent_x + extent_y * extent_y).sqrt();

    // Scene radiance at the supersampled resolution.
    let fine_w = width * OVERSAMPLE;
    let fine_h = height * OVERSAMPLE;
    let jitter = (rng.range(-0.5, 0.5), rng.range(-0.5, 0.5));
    let mut scene = vec![[0.0_f32; 3]; fine_w * fine_h];
    for (index, pixel) in scene.iter_mut().enumerate() {
        let x = ((index % fine_w) as f32 + 0.5) / OVERSAMPLE as f32 - width as f32 / 2.0;
        let y = ((index / fine_w) as f32 + 0.5) / OVERSAMPLE as f32 - height as f32 / 2.0;
        let bend = 1.0 + camera.barrel * (x * x + y * y) / (half_diagonal * half_diagonal);
        let (u, v) = unproject(x * bend + jitter.0, y * bend + jitter.1);
        let u = (u / (2.0 * half_w) + 0.5) * source_w;
        let v = (v / (2.0 * half_h) + 0.5) * source_h;
        *pixel = if u >= 0.0 && v >= 0.0 && u < source_w && v < source_h {
            source
                .get_pixel(u as u32, v as u32)
                .0
                .map(|c| linear[usize::from(c)])
        } else {
            [0.35; 3]
        };
    }
    let fine = OVERSAMPLE as f32;
    blur_axis(&mut scene, fine_w, camera.blur * fine, true);
    blur_axis(&mut scene, fine_w, camera.blur * fine, false);
    if camera.shake > 0.0 {
        scene = shake(&scene, fine_w, camera.shake * fine, camera.shake_angle);
    }

    // Integrate each photosite, light it, and add noise on the Bayer mosaic (RGGB).
    let mut mosaic = vec![0.0_f32; width * height];
    for y in 0..height {
        for x in 0..width {
            let channel = (x & 1) + (y & 1);
            let mut sum = 0.0;
            for row in 0..OVERSAMPLE {
                let start = (y * OVERSAMPLE + row) * fine_w + x * OVERSAMPLE;
                sum += scene[start..start + OVERSAMPLE]
                    .iter()
                    .map(|p| p[channel])
                    .sum::<f32>();
            }
            let across = (x as f32 / width as f32 + y as f32 / height as f32) / 2.0;
            let light = camera.light[channel] * camera.exposure * (1.0 - camera.falloff * across);
            let signal = sum / (OVERSAMPLE * OVERSAMPLE) as f32 * light;
            let deviation = (camera.noise * camera.noise + 0.0004 * signal.max(0.0)).sqrt();
            mosaic[y * width + x] = (signal + deviation * rng.normal()).clamp(0.0, 1.0);
        }
    }
    let pixels = demosaic(&mosaic, width, height);
    let mut image = RgbImage::from_fn(width as u32, height as u32, |x, y| {
        Rgb(pixels[y as usize * width + x as usize].map(to_srgb))
    });
    if let Some(quality) = camera.jpeg_quality {
        image = jpeg_round_trip(&image, quality);
    }
    image
}

/// Saves and reloads `image` as a 4:2:0 JPEG.
pub(crate) fn jpeg_round_trip(image: &RgbImage, quality: u8) -> RgbImage {
    let mut bytes = Vec::new();
    let mut encoder = Encoder::new(&mut bytes, quality);
    encoder.set_sampling_factor(SamplingFactor::F_2_2);
    encoder
        .encode(
            image,
            image.width() as u16,
            image.height() as u16,
            ColorType::Rgb,
        )
        .expect("in-memory JPEG encoding succeeds");
    image::load_from_memory(&bytes)
        .expect("the encoder produced a valid JPEG")
        .to_rgb8()
}

fn blur_axis(pixels: &mut [[f32; 3]], width: usize, sigma: f32, horizontal: bool) {
    if sigma < 0.1 {
        return;
    }
    let radius = (3.0 * sigma).ceil() as isize;
    let weights = (-radius..=radius)
        .map(|offset| (-(offset * offset) as f32 / (2.0 * sigma * sigma)).exp())
        .collect::<Vec<_>>();
    let total = weights.iter().sum::<f32>();
    let height = pixels.len() / width;
    let source = pixels.to_vec();
    for y in 0..height {
        for x in 0..width {
            let mut sum = [0.0_f32; 3];
            for (weight, offset) in weights.iter().zip(-radius..=radius) {
                let index = if horizontal {
                    y * width + (x as isize + offset).clamp(0, width as isize - 1) as usize
                } else {
                    (y as isize + offset).clamp(0, height as isize - 1) as usize * width + x
                };
                for channel in 0..3 {
                    sum[channel] += weight * source[index][channel];
                }
            }
            pixels[y * width + x] = sum.map(|value| value / total);
        }
    }
}

fn shake(scene: &[[f32; 3]], width: usize, length: f32, angle: f32) -> Vec<[f32; 3]> {
    let height = scene.len() / width;
    let (sin, cos) = angle.to_radians().sin_cos();
    let steps = (length.ceil() as usize).max(1);
    let mut moved = vec![[0.0_f32; 3]; scene.len()];
    for step in 0..=steps {
        let distance = (step as f32 / steps as f32 - 0.5) * length;
        let (dx, dy) = (
            (distance * cos).round() as isize,
            (distance * sin).round() as isize,
        );
        for y in 0..height {
            for x in 0..width {
                let from_x = (x as isize + dx).clamp(0, width as isize - 1) as usize;
                let from_y = (y as isize + dy).clamp(0, height as isize - 1) as usize;
                for channel in 0..3 {
                    moved[y * width + x][channel] +=
                        scene[from_y * width + from_x][channel] / (steps + 1) as f32;
                }
            }
        }
    }
    moved
}

/// Bilinear demosaicing of an RGGB mosaic.
fn demosaic(mosaic: &[f32], width: usize, height: usize) -> Vec<[f32; 3]> {
    let at = |x: isize, y: isize| {
        // Reflect by two so the border keeps the same filter color.
        let reflect = |v: isize, n: isize| {
            if v < 0 {
                -v
            } else if v >= n {
                2 * n - 2 - v
            } else {
                v
            }
        };
        mosaic[reflect(y, height as isize) as usize * width + reflect(x, width as isize) as usize]
    };
    (0..width * height)
        .map(|index| {
            let (x, y) = ((index % width) as isize, (index / width) as isize);
            let own = at(x, y);
            let sides = (at(x - 1, y) + at(x + 1, y)) / 2.0;
            let stack = (at(x, y - 1) + at(x, y + 1)) / 2.0;
            let diagonal =
                (at(x - 1, y - 1) + at(x + 1, y - 1) + at(x - 1, y + 1) + at(x + 1, y + 1)) / 4.0;
            match (x & 1, y & 1) {
                (0, 0) => [own, (sides + stack) / 2.0, diagonal],
                (1, 1) => [diagonal, (sides + stack) / 2.0, own],
                (1, 0) => [sides, own, stack],
                _ => [stack, own, sides],
            }
        })
        .collect()
}
