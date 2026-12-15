use super::*;
use crate::adjustment_layers::AdjustmentLayer;
use crate::photographic::graph::view_source::SourceRequest;
use crate::photographic::test_inputs::AuthoredPhotograph;
use crate::processing::InvertedPixel;

const N: usize = 96;

mod cache;
mod model;
mod reference;

pub(super) fn cached_field(
    view: &DisplayFrame,
) -> Option<crate::evaluation::Image<crate::evaluation::ImageLayout>> {
    view.product
        .as_ref()
        .unwrap()
        .image
        .pending_generated_input(crate::photographic::stages::grain::operation::is_field_key)
}

pub(super) fn field_is_ready(
    view: &DisplayFrame,
    field: &crate::evaluation::Image<crate::evaluation::ImageLayout>,
) -> bool {
    view.product
        .as_ref()
        .unwrap()
        .context()
        .materializations()
        .find_ready::<crate::evaluation::ImageLayout>(&field.identity, |layout| {
            layout == field.descriptor.as_ref()
        })
        .is_some_and(|ready| Arc::ptr_eq(&ready.image, &field.image))
}

pub(super) fn reject_view_submission(queue: &crate::gpu::submission::Queue, view: &DisplayFrame) {
    let product = view.product.as_ref().unwrap();
    let rejected = product.image.submit(
        queue,
        |_| {
            Err(crate::evaluation::Error::InvalidParameter(
                "fixture rejects downstream encoding",
            ))
        },
        || || {},
    );
    assert!(rejected.is_err());
}

#[derive(Clone, Copy)]
struct ProbeConfig {
    side: usize,
    frame_extent: u32,
    origin: [f64; 2],
    scale: f64,
    subdivision: u32,
    footprint: f64,
    amount: f64,
    colour: f64,
    enabled: bool,
    impulse: bool,
}

impl Default for ProbeConfig {
    fn default() -> Self {
        Self {
            side: N,
            frame_extent: 6000,
            origin: [1000.; 2],
            scale: 2.,
            subdivision: 1,
            footprint: 1.,
            amount: 0.055,
            colour: 0.,
            enabled: true,
            impulse: false,
        }
    }
}

// Monochrome mode cancels grain in green/red, isolating the image PSF.
fn probe_view(
    device: &wgpu::Device,
    _queue: &crate::gpu::submission::Queue,
    renderer: &Arc<crate::render_fixture::RenderFixture>,
    kernels: &Arc<ViewKernels>,
    [scale, footprint]: [f64; 2],
    enabled: bool,
    seed: u64,
) -> Arc<DisplayFrame> {
    configured_probe(
        device,
        renderer,
        kernels,
        ProbeConfig {
            scale,
            footprint,
            enabled,
            impulse: true,
            ..Default::default()
        },
        seed,
    )
}

fn configured_probe(
    device: &wgpu::Device,
    renderer: &Arc<crate::render_fixture::RenderFixture>,
    kernels: &Arc<ViewKernels>,
    config: ProbeConfig,
    seed: u64,
) -> Arc<DisplayFrame> {
    let composition = Composition::new(
        crate::raw::Rect {
            x: 0,
            y: 0,
            width: config.frame_extent,
            height: config.frame_extent,
        },
        Default::default(),
        Default::default(),
    )
    .unwrap();
    let frame = FrameRaster::new(
        composition,
        FramePoint(config.origin),
        FramePoint(
            config
                .origin
                .map(|p| p + config.side as f64 * config.footprint),
        ),
        [config.side as u32; 2],
    )
    .unwrap();
    let settings = GrainSettings {
        enabled: config.enabled,
        size: config.scale * (100. / f64::from(config.frame_extent)),
        image_sigma: config.scale * (100. / f64::from(config.frame_extent)),
        amount: config.amount,
        colour: config.colour,
    };
    // The test inputs include a fixed border for both the initial grain/MTF
    // response and later effect edits; it is not part of the output grid.
    let margin = 32;
    let spec = SourceRequest::new(frame, InputSettings::Digital {}, DMat3::IDENTITY, None)
        .unwrap()
        .with_working_size(frame.output.map(|n| n * config.subdivision))
        .with_margin(margin);
    let size = spec.input_frame().unwrap().output;
    let offset = [margin; 2];
    let mut values = vec![[0.18_f32, 0.18, 0.18, 8.]; (size[0] * size[1]) as usize];
    if config.impulse {
        // A destination-cell box impulse has unit area at every acquisition pitch.
        // Injecting a single finer cell would shrink its energy under reconstruction.
        let ratio: [f64; 2] =
            std::array::from_fn(|i| f64::from(spec.working_frame().output[i]) / config.side as f64);
        let low: [f64; 2] =
            std::array::from_fn(|i| f64::from(offset[i]) + (config.side / 2) as f64 * ratio[i]);
        let high: [f64; 2] = std::array::from_fn(|i| low[i] + ratio[i]);
        for y in low[1].floor() as u32..high[1].ceil() as u32 {
            for x in low[0].floor() as u32..high[0].ceil() as u32 {
                let mass = (high[0].min(f64::from(x + 1)) - low[0].max(f64::from(x))).max(0.)
                    * (high[1].min(f64::from(y + 1)) - low[1].max(f64::from(y))).max(0.);
                values[(y * size[0] + x) as usize][1] += 0.18 * mass as f32;
            }
        }
    }
    let source = Arc::new(PreparedRaster::from_neutral_samples(
        spec,
        renderer.clone(),
        kernels.clone(),
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("flat field and impulse"),
            contents: bytemuck::cast_slice(&values),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        }),
    ));
    let snapshot = GradingSnapshot::new(vec![]).unwrap();
    let grade = Arc::new(
        AuthoredPhotograph::new(
            &device.limits(),
            InputSettings::Digital {},
            FilmBaseline::default(),
            snapshot.clone(),
            DMat3::IDENTITY,
            composition.area(),
        )
        .unwrap(),
    );
    let input = AuthoredPhotograph::from(grade).with_definition(
        crate::photographic::graph::authoring::Assembly::emulation(
            settings,
            Default::default(),
            composition.crop().size,
            seed,
        )
        .unwrap(),
    );
    DisplayFrame::new(device, source, &input, OutputTarget::Srgb, None).unwrap()
}

fn render_probe(
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
    renderer: &Arc<crate::render_fixture::RenderFixture>,
    kernels: &Arc<ViewKernels>,
    scale_and_footprint: [f64; 2],
    enabled: bool,
    seed: u64,
) -> Vec<[f32; 4]> {
    let rendered = probe_view(
        device,
        queue,
        renderer,
        kernels,
        scale_and_footprint,
        enabled,
        seed,
    );
    rendered.ensure_submitted(device, queue, &|| {});
    read(device, queue, rendered.product.as_ref().unwrap().pixels())
}

#[test]
fn grain_amount_and_colour_render_at_endpoints_with_image_mtf_retained() {
    pollster::block_on(async {
        let (device, queue, renderer, kernels) = context().await;
        let base = ProbeConfig {
            side: 24,
            impulse: true,
            ..Default::default()
        };
        let render = |enabled, amount, colour, has_grain| {
            let view = configured_probe(
                &device,
                &renderer,
                &kernels,
                ProbeConfig {
                    enabled,
                    amount,
                    colour,
                    ..base
                },
                17,
            );
            assert_eq!(cached_field(&view).is_some(), has_grain);
            view.ensure_submitted(&device, &queue, &|| {});
            read(&device, &queue, view.product.as_ref().unwrap().pixels())
        };

        let clean = render(false, 0., 0., false);
        let mtf = render(true, 0., 0., false);
        let center = base.side / 2 * (base.side + 1);
        assert!(mtf[center][1] < clean[center][1]);
        assert!(mtf[center + 1][1] > clean[center + 1][1]);
        assert_eq!(render(true, -1., 0.5, false), mtf);
        assert_eq!(render(true, f64::NAN, 1., false), mtf);

        let monochrome = render(true, 0.20, 0., true);
        let colour = render(true, 0.20, 1., true);
        assert_ne!(monochrome, mtf);
        assert_ne!(monochrome, colour);
        assert_eq!(render(true, f64::MAX, -1., true), monochrome);
        assert_eq!(render(true, 0.20, f64::INFINITY, true), monochrome);
        assert_eq!(render(true, f64::MAX, f64::MAX, true), colour);
    });
}

fn gradient_bandwidth(values: &[f64]) -> f64 {
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    let mut energy = 0.;
    let mut gradients = 0.;
    for y in 0..N {
        for x in 0..N {
            let v = values[y * N + x];
            energy += (v - mean).powi(2);
            gradients += (v - values[y * N + (x + 1) % N]).powi(2)
                + (v - values[((y + 1) % N) * N + x]).powi(2);
        }
    }
    (gradients / energy).sqrt()
}

fn spectrum(values: &[f64], window: bool) -> Vec<(f64, f64)> {
    // Small independent separable DFT; no radix-size assumptions or production filter reuse.
    let weights: Vec<_> = (0..N)
        .map(|i| {
            if window {
                (std::f64::consts::PI * i as f64 / (N - 1) as f64)
                    .sin()
                    .powi(2)
            } else {
                1.
            }
        })
        .collect();
    let mean = if window {
        values.iter().sum::<f64>() / values.len() as f64
    } else {
        0.
    };
    let twiddle: Vec<_> = (0..N * N)
        .map(|i| {
            let phase = -std::f64::consts::TAU * (i / N * (i % N)) as f64 / N as f64;
            glam::DVec2::new(phase.cos(), phase.sin())
        })
        .collect();
    let mut rows = vec![glam::DVec2::ZERO; N * N];
    for y in 0..N {
        for k in 0..N {
            for x in 0..N {
                rows[y * N + k] +=
                    twiddle[k * N + x] * ((values[y * N + x] - mean) * weights[x] * weights[y]);
            }
        }
    }
    let mut energy = Vec::with_capacity(N * N);
    for ky in 0..N {
        for kx in 0..N {
            let mut re = 0.;
            let mut im = 0.;
            for y in 0..N {
                let v = rows[y * N + kx];
                let w = twiddle[ky * N + y];
                re += v.x * w.x - v.y * w.y;
                im += v.x * w.y + v.y * w.x;
            }
            let fx = kx.min(N - kx) as f64 / N as f64;
            let fy = ky.min(N - ky) as f64 / N as f64;
            energy.push(((fx * fx + fy * fy).sqrt(), re * re + im * im));
        }
    }
    energy
}

#[test]
fn diagnostic_dft_recovers_a_declared_sinusoid() {
    let cycles = 3.;
    let values: Vec<_> = (0..N * N)
        .map(|i| (std::f64::consts::TAU * cycles * (i % N) as f64 / N as f64).cos())
        .collect();
    let energy = spectrum(&values, false);
    let total = energy.iter().map(|(_, e)| e).sum::<f64>();
    let peaks = energy[3].1 + energy[N - 3].1;
    assert!((peaks / total - 1.).abs() < 1e-12);
    assert!((total / (N as f64).powi(4) - 0.5).abs() < 1e-12);
}

// Independent one-dimensional box impulse → finite Gaussian → cell-area integral.
fn reconstructed_impulse(view: &DisplayFrame, sigma: f64) -> Vec<f64> {
    let spec = &view.product.as_ref().unwrap().spec;
    let pitch = spec.working_frame().cell_pitch()[0];
    let ratio = f64::from(spec.working_frame().output[0]) / N as f64;
    let offset = -f64::from(spec.input_region().unwrap().x);
    let low = offset + (N / 2) as f64 * ratio;
    let high = low + ratio;
    let sigma = sigma / pitch;
    let radius = (4. * sigma).ceil() as i32;
    let mass: f64 = (-radius..=radius)
        .map(|i| (-0.5 * (f64::from(i) / sigma).powi(2)).exp())
        .sum();
    (0..N)
        .map(|x| {
            let start = offset + x as f64 * ratio;
            let end = start + ratio;
            (start.floor() as i32..end.ceil() as i32)
                .map(|cell| {
                    let area =
                        (end.min(f64::from(cell + 1)) - start.max(f64::from(cell))).max(0.) / ratio;
                    let blurred: f64 = (-radius..=radius)
                        .map(|tap| {
                            let source = f64::from(cell + tap);
                            let impulse = (high.min(source + 1.) - low.max(source)).max(0.);
                            impulse * (-0.5 * (f64::from(tap) / sigma).powi(2)).exp() / mass
                        })
                        .sum();
                    area * blurred
                })
                .sum()
        })
        .collect()
}

#[test]
fn grain_gpu_bandwidth_and_zoom_scaling() {
    pollster::block_on(async {
        let (device, queue, renderer, kernels) = context().await;
        for scale in [1., 2., 3.5] {
            let mut previous_variance = f64::INFINITY;
            // Hold the original-cell pitch at one for the two reduced outputs.
            for (footprint, subdivision) in [(0.5, 1), (1., 1), (2., 2), (4., 4)] {
                let view = configured_probe(
                    &device,
                    &renderer,
                    &kernels,
                    ProbeConfig {
                        scale,
                        footprint,
                        subdivision,
                        impulse: true,
                        ..Default::default()
                    },
                    17,
                );
                view.ensure_submitted(&device, &queue, &|| {});
                let pixels = read(&device, &queue, view.product.as_ref().unwrap().pixels());
                let expected = reconstructed_impulse(&view, scale);
                assert!(pixels.iter().flatten().all(|v| v.is_finite()));
                assert!(
                    pixels.iter().all(|p| p[0] > 0.),
                    "nonpositive probe pixels: {:?}",
                    &pixels[..4]
                );
                let psf: Vec<_> = pixels.iter().map(|p| f64::from(p[1] / p[0] - 1.)).collect();
                let grain: Vec<_> = pixels
                    .iter()
                    .map(|p| (f64::from(p[0]) / 0.18).ln())
                    .collect();
                let sum = psf.iter().sum::<f64>();
                assert!((sum - 1.).abs() < 0.002, "PSF integral {sum}");
                let second_moment: f64 = psf
                    .iter()
                    .enumerate()
                    .map(|(i, v)| {
                        let dx = (i % N) as f64 - (N / 2) as f64;
                        v * dx * dx
                    })
                    .sum::<f64>()
                    / sum;
                let sigma_source = second_moment.max(0.).sqrt() * footprint;
                let image_bandwidth = gradient_bandwidth(&psf);
                let grain_bandwidth = gradient_bandwidth(&grain);
                let mean = grain.iter().sum::<f64>() / grain.len() as f64;
                let variance =
                    grain.iter().map(|g| (g - mean).powi(2)).sum::<f64>() / grain.len() as f64;
                eprintln!(
                    "film_probe L={scale} footprint={footprint} sigma_source={sigma_source:.4} image_bw={image_bandwidth:.4} grain_bw={grain_bandwidth:.4} log_variance={variance:.6}"
                );
                // The source-cell and destination apertures contribute to measured width
                // during reduction. Check those composed losses against a scalar box/tap
                // integral instead of treating the destination second moment as Gaussian sigma.
                let expected_moment: f64 = expected
                    .iter()
                    .enumerate()
                    .map(|(x, v)| v * (x as f64 - (N / 2) as f64).powi(2))
                    .sum();
                assert!(
                    (second_moment - expected_moment).abs() < 0.0005 * expected_moment.max(1.),
                    "composed aperture moment L={scale} p={footprint}: {second_moment} vs {expected_moment}"
                );
                for (i, value) in psf.iter().enumerate() {
                    assert!(
                        (value - expected[i % N] * expected[i / N]).abs() < 3e-6,
                        "box/tap/area response L={scale} p={footprint} at {i}"
                    );
                }
                if footprint <= 1. {
                    assert!((sigma_source / scale - 1.).abs() < 0.08);
                }
                if scale / footprint >= 0.5 {
                    assert!(
                        grain_bandwidth > image_bandwidth,
                        "grain is not sharper: L={scale}, p={footprint}"
                    );
                }
                let image_spectrum = spectrum(&psf, false);
                let grain_spectrum = spectrum(&grain, true);
                let tail = |spectrum: &[(f64, f64)], cutoff: f64| {
                    spectrum
                        .iter()
                        .filter(|(f, _)| *f >= cutoff)
                        .map(|(_, e)| e)
                        .sum::<f64>()
                        / spectrum.iter().map(|(_, e)| e).sum::<f64>()
                };
                for source_cutoff in [0.1, 0.2, 0.3].map(|f| f / scale) {
                    let cutoff = source_cutoff * footprint;
                    if cutoff > 0.4 || scale / footprint < 0.5 {
                        continue;
                    }
                    let image_tail = tail(&image_spectrum, cutoff);
                    let grain_tail = tail(&grain_spectrum, cutoff);
                    assert!(
                        grain_tail > image_tail,
                        "spectral ordering at L={scale}, p={footprint}, f={source_cutoff}: grain={grain_tail}, image={image_tail}"
                    );
                }
                if footprint > 1. {
                    assert!(
                        variance < previous_variance,
                        "reduction must lose grain variance"
                    );
                }
                // Native RMS uses large source ensembles in the model test; this fixed
                // view covers progressively smaller source regions when magnifying.
                previous_variance = variance;
            }
        }
        let clean = render_probe(&device, &queue, &renderer, &kernels, [2., 1.], false, 17);
        assert!(clean.iter().enumerate().all(|(i, p)| {
            let green = if i == (N / 2) * N + N / 2 { 0.36 } else { 0.18 };
            (p[0] - 0.18).abs() < 1e-6 && (p[1] - green).abs() < 1e-6
        }));
    });
}

#[test]
fn complete_ordered_grade_precedes_image_mtf_and_unblurred_grain() {
    pollster::block_on(async {
        let (device, queue, renderer, kernels) = context().await;
        let base = probe_view(&device, &queue, &renderer, &kernels, [1.8, 1.], true, 17);
        let source = base.product.as_ref().unwrap().fixture_input();
        let layers = vec![
            AdjustmentLayer::global(GradeSettings {
                exposure: 0.7,
                ..Default::default()
            }),
            AdjustmentLayer::global(GradeSettings {
                tone: crate::grade::ToneSettings {
                    contrast: 1.4,
                    ..Default::default()
                },
                saturation: crate::grade::SaturationSettings {
                    amount: 1.1,
                    ..Default::default()
                },
                ..Default::default()
            }),
        ];
        let snapshot = GradingSnapshot::new(layers).unwrap();
        let settings = GrainSettings {
            enabled: true,
            size: 1.8 / 6000. * 100.,
            image_sigma: 1.8 / 6000. * 100.,
            amount: 0.055,
            colour: 0.5,
        };
        let input = AuthoredPhotograph::from(Arc::new(
            AuthoredPhotograph::new(
                &device.limits(),
                InputSettings::Digital {},
                Default::default(),
                snapshot.clone(),
                DMat3::IDENTITY,
                source.spec.area,
            )
            .unwrap(),
        ))
        .with_definition(
            crate::photographic::graph::authoring::Assembly::emulation(
                settings,
                Default::default(),
                source.spec.frame().composition.crop().size,
                17,
            )
            .unwrap(),
        );
        let view = DisplayFrame::new(&device, source, &input, OutputTarget::Srgb, None).unwrap();
        let field = cached_field(&view).unwrap().as_buffer().unwrap().clone();
        view.ensure_submitted(&device, &queue, &|| {});
        let graded = view.product.as_ref().unwrap();
        let actual = read(&device, &queue, graded.pixels());
        let field = read(&device, &queue, &field);
        assert_eq!(
            field.len(),
            actual.len(),
            "grain uses the destination footprint"
        );
        let grade = |rgb: [f32; 3]| {
            snapshot
                .apply(
                    InvertedPixel {
                        rgb: DVec3::from_array(rgb.map(f64::from)),
                    },
                    crate::geometry::SourcePoint([1000.5; 2]),
                )
                .unwrap()
                .rgb
        };
        let flat = grade([0.18; 3]);
        let impulse = grade([0.18, 0.36, 0.18]);
        let sigma = 1.8_f64;
        let mass: f64 = (-8..=8)
            .map(|i| (-0.5 * f64::from(i * i) / (sigma * sigma)).exp())
            .sum();
        let variance = settings
            .parameters([6000; 2])
            .unwrap()
            .unwrap()
            .channel_variance(1.);
        let mut distinguishes_early_filter = false;
        for dy in -3..=3 {
            for dx in -3..=3 {
                let weight =
                    (-0.5 * f64::from(dx * dx + dy * dy) / (sigma * sigma)).exp() / (mass * mass);
                let expected_mtf = flat + weight * (impulse - flat);
                let early_filter = grade([0.18, 0.18 + 0.18 * weight as f32, 0.18]);
                distinguishes_early_filter |=
                    (expected_mtf - early_filter).abs().max_element() > 0.0001;
                let point = [(N as i32 / 2 + dx) as u32, (N as i32 / 2 + dy) as u32];
                let at = (point[1] * N as u32 + point[0]) as usize;
                let field_at = at;
                for c in 0..3 {
                    let expected = expected_mtf[c]
                        * (settings.amount * f64::from(field[field_at][c])
                            - 0.5 * settings.amount.powi(2) * variance[c])
                            .exp();
                    assert!(
                        (f64::from(actual[at][c]) - expected).abs() < 0.000005,
                        "ordered grade → independent Gaussian → pointwise grain ({dx},{dy}), channel {c}"
                    );
                }
            }
        }
        assert!(
            distinguishes_early_filter,
            "fixture must distinguish MTF before the nonlinear finishing layer"
        );
    });
}
