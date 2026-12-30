use super::*;
use crate::photographic::graph::view_source::SourceRequest;
use crate::photographic::test_inputs::AuthoredPhotograph;

use crate::photographic::{
    graph::authoring::Assembly,
    stages::{halation::HalationParameters, image_mtf::ImageMtfParameters},
};

fn digital_samples(frame: FrameRaster) -> SourceRequest {
    SourceRequest::new(frame, InputSettings::Digital {}, DMat3::IDENTITY, None).unwrap()
}

fn input(device: &wgpu::Device, frame: FrameRaster, pipeline: Assembly) -> AuthoredPhotograph {
    AuthoredPhotograph::new(
        &device.limits(),
        InputSettings::Digital {},
        FilmBaseline::default(),
        GradingSnapshot::new(vec![]).unwrap(),
        DMat3::IDENTITY,
        frame.composition.area(),
    )
    .unwrap()
    .with_definition(pipeline)
}

fn ready_source(
    device: &wgpu::Device,
    renderer: &Arc<crate::render_fixture::RenderFixture>,

    spec: SourceRequest,
    frequency: f64,
) -> Arc<PreparedRaster> {
    let frame = spec.frame();
    let upstream = spec.input_frame().unwrap();
    let width = frame.max.0[0] - frame.min.0[0];
    let pitch = spec.working_frame().cell_pitch()[0];
    let phase = std::f64::consts::PI * frequency * pitch / width;
    let aperture = if phase == 0. { 1. } else { phase.sin() / phase };
    let reference = frame.source_point([0.; 2]).0;
    let x_axis = crate::evaluation::Grid::from(frame).axes[0];
    let length2 = x_axis.iter().map(|v| v * v).sum::<f64>();
    let size = upstream.output;
    let values: Vec<_> = (0..size[1])
        .flat_map(|y| (0..size[0]).map(move |x| [x, y]))
        .map(|p| {
            let point = upstream.source_point(p.map(|v| f64::from(v) + 0.5)).0;
            let local = (0..2)
                .map(|i| (point[i] - reference[i]) * x_axis[i])
                .sum::<f64>()
                / length2;
            let value = 0.5
                + 0.2
                    * aperture
                    * (std::f64::consts::TAU * frequency * local / f64::from(frame.output[0]))
                        .cos();
            [value as f32, value as f32, value as f32, 8.]
        })
        .collect();
    Arc::new(PreparedRaster::from_neutral_samples(
        spec,
        renderer.clone(),
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("independently integrated sinusoidal neutral cells"),
            contents: bytemuck::cast_slice(&values),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        }),
    ))
}

fn render(
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
    source: Arc<PreparedRaster>,
    pipeline: Assembly,
) -> Vec<[f32; 4]> {
    let input = input(device, source.spec.frame(), pipeline);
    let view = DisplayFrame::new(device, source, &input, OutputTarget::Srgb, None).unwrap();
    view.ensure_submitted(device, queue, &|| {});
    read(device, queue, view.product.as_ref().unwrap().pixels())
}

fn modulation(pixels: &[[f32; 4]], size: [u32; 2], frequency: f64) -> [f64; 3] {
    std::array::from_fn(|c| {
        let sum = pixels
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let x = i as u32 % size[0];
                (f64::from(p[c]) - 0.5)
                    * (std::f64::consts::TAU * frequency * (f64::from(x) + 0.5)
                        / f64::from(size[0]))
                    .cos()
            })
            .sum::<f64>();
        2. * sum / f64::from(size[0] * size[1])
    })
}

// Independent original-cell, finite-tap frequency response. This expectation never calls
// the GPU kernels or the reconstruction implementation.
fn native_gaussian(sigma: f64, angular_frequency: f64) -> f64 {
    let radius = (4. * sigma).ceil() as i32;
    let weights: Vec<_> = (-radius..=radius)
        .map(|i| {
            let weight = (-0.5 * (f64::from(i) / sigma).powi(2)).exp();
            (weight, weight * (angular_frequency * f64::from(i)).cos())
        })
        .collect();
    weights.iter().map(|(_, v)| v).sum::<f64>() / weights.iter().map(|(w, _)| w).sum::<f64>()
}

#[test]
fn padded_f32_grids_near_zero_origins_preserve_valid_composed_mappings() {
    let (device, queue, renderer) = pollster::block_on(context());
    let composition = Composition::new(
        [0, 0, 240, 240].into(),
        Default::default(),
        Default::default(),
    )
    .unwrap();
    let pipeline = {
        let mtf = ImageMtfParameters { sigma: 1.44 };
        let halo = HalationParameters {
            sigma: 3.6,
            strength: 0.54,
        };
        crate::photographic::graph::authoring::Assembly::authored(move |mut image, output| {
            image = mtf.compose(image)?;
            image = halo.compose(image)?;
            if let Some(output) = output {
                image = output.compose(image)?;
            }
            Ok(image)
        })
    };
    for start in [0., 1e-5, 2.4] {
        let frame = FrameRaster::new(
            composition,
            FramePoint([start; 2]),
            FramePoint([240.; 2]),
            [50; 2],
        )
        .unwrap();
        let margin = 24;
        let spec = digital_samples(frame)
            .with_working_size([200; 2])
            .with_margin(margin);
        let source = ready_source(&device, &renderer, spec, 3.);
        let padded = source.spec.input_frame().unwrap();
        let domain = crate::evaluation::Domain {
            bounds: Some(crate::evaluation::CellRegion::new([0, 0], padded.output)),
            grid: crate::evaluation::Grid::from(crate::photographic::raster::Raster::frame(padded)),
        };
        let output = crate::evaluation::Domain {
            bounds: Some([0, 0, 50, 50].into()),
            grid: crate::evaluation::Grid::from(crate::photographic::raster::Raster::frame(frame)),
        };
        let offset = [f64::from(margin); 2];
        let scale = [4.; 2];
        assert!(
            crate::reconstruction::reconstruct_cells(
                crate::evaluation::borrowed_input(domain),
                output,
                [offset[0] + 0.25, offset[1]],
                scale,
            )
            .is_err(),
            "roundoff admission must still reject a genuinely displaced grid"
        );
        let pixels = render(&device, &queue, source, pipeline.clone());
        assert_eq!(pixels.len(), 2500);
        assert!(
            pixels
                .iter()
                .all(|p| p[3] == 8. && p[..3].iter().all(|v| v.is_finite()))
        );
    }
}

#[test]
fn refined_views_preserve_grain_pixels_when_field_retention_is_unavailable() {
    let (device, queue, renderer) = pollster::block_on(context());
    let composition = Composition::new(
        [0, 0, 6000, 6000].into(),
        Default::default(),
        Default::default(),
    )
    .unwrap();
    let frame = FrameRaster::new(
        composition,
        FramePoint([1000.; 2]),
        FramePoint([1384.; 2]),
        [64; 2],
    )
    .unwrap();
    let film = crate::photographic::stages::grain::GrainPreset::ThirtyFiveMm.settings();
    let pipeline = |amount, colour, strength| {
        Assembly::emulation(
            GrainSettings {
                amount,
                colour,
                ..film
            },
            crate::photographic::stages::halation::HalationSettings {
                enabled: true,
                strength,
                ..Default::default()
            },
            composition.crop().size,
            17,
        )
        .unwrap()
    };
    let mut expected = None;
    let mut uncached_scratch = None;
    for budget in [256u64 << 20, 0, 1] {
        let renderer = if budget == 256 << 20 {
            renderer.clone()
        } else {
            pollster::block_on(crate::render_fixture::RenderFixture::new_with_cache_policy(
                &device,
                &queue,
                crate::evaluation::CachePolicy {
                    generated_bytes: budget,
                },
            ))
            .unwrap()
        };
        let p = pipeline(film.amount, film.colour, 0.2);
        let spec = digital_samples(frame)
            .with_working_size([128; 2])
            .with_margin(20);
        let source = ready_source(&device, &renderer, spec, 5.);
        let view = DisplayFrame::new(
            &device,
            source.clone(),
            &input(&device, frame, p),
            OutputTarget::Srgb,
            None,
        )
        .unwrap();
        let field = super::grain::cached_field(&view).unwrap();
        let first_field = field.as_buffer().unwrap().clone();
        if budget > 1 {
            assert!(!super::grain::field_is_ready(&view, &field));
            assert_eq!(
                first_field.size(),
                u64::from(frame.output[0] * frame.output[1]) * 16
            );
            super::grain::reject_view_submission(&queue, &view);
            assert!(
                !super::grain::field_is_ready(&view, &field),
                "recording alone must not initialize a generated value"
            );
        }
        drop(field);
        view.ensure_submitted(&device, &queue, &|| {});
        let initial = read(&device, &queue, view.product.as_ref().unwrap().pixels());
        let p = pipeline(0.09, 0.8, 0.8);
        let edited = DisplayFrame::new(
            &device,
            source,
            &input(&device, frame, p),
            OutputTarget::Srgb,
            Some(&view),
        )
        .unwrap();
        let scratch = edited
            .product
            .as_ref()
            .unwrap()
            .image
            .pending_work_bytes()
            .expect("an edit needs new GPU work");
        if budget <= 1 {
            if let Some(expected) = uncached_scratch {
                assert_eq!(scratch, expected, "both budgets reject the field");
            } else {
                uncached_scratch = Some(scratch);
            }
        }
        let edited_field = super::grain::cached_field(&edited).unwrap();
        if budget > 1 {
            assert_eq!(&first_field, edited_field.as_buffer().unwrap());
            assert!(super::grain::field_is_ready(&edited, &edited_field));
        } else {
            assert_ne!(&first_field, edited_field.as_buffer().unwrap());
            assert!(!super::grain::field_is_ready(&edited, &edited_field));
        }
        edited.ensure_submitted(&device, &queue, &|| {});
        let pixels = read(&device, &queue, edited.product.as_ref().unwrap().pixels());
        assert!(
            pixels
                .iter()
                .zip(initial)
                .any(|(a, b)| (a[0] - b[0]).abs() > 0.001)
        );
        assert!(
            pixels
                .iter()
                .all(|p| p[3] == 8. && p[..3].iter().all(|v| v.is_finite()))
        );
        if let Some(expected) = &expected {
            assert_eq!(&pixels, expected);
        } else {
            expected = Some(pixels);
        }
        if budget <= 1 {
            assert_eq!(renderer.evaluation().retained_bytes(), 0);
        }
    }
}

#[test]
fn display_grid_filtering_agrees_across_viewport_seams() {
    let (device, queue, renderer) = pollster::block_on(context());
    let fixture = crate::dng_fixture::Fixture {
        side: 1024,
        ramp: true,
        marker: Some((503, 503, 60000)),
        ..Default::default()
    }
    .write();
    let scan = CapturedSource::open(fixture.path()).unwrap();
    let matrix = InputSettings::Digital {}
        .interpretation()
        .camera_matrix(&scan.info().transforms, None)
        .unwrap();
    for rotated in [false, true] {
        let composition = Composition::with_crop(
            scan.area(),
            crate::geometry::Orientation {
                turns: if rotated {
                    crate::geometry::QuarterTurns::One
                } else {
                    Default::default()
                },
                flip_horizontal: rotated,
                flip_vertical: false,
            },
            Default::default(),
            rotated.then_some(crate::crop::Crop {
                center: [
                    f64::from(scan.area().x) + 512.,
                    f64::from(scan.area().y) + 512.,
                ],
                size: [768, 640],
                angle: 0.19,
            }),
        )
        .unwrap();
        let mut frame = FrameRaster::full(composition).unwrap();
        frame.output = if rotated { [96, 80] } else { [64, 64] };
        if !rotated {
            // The authored DNG has an active-area border. Use an integral native/output
            // ratio established from that actual area, retaining its left/top source edges.
            frame.max.0 = composition.size().map(|n| f64::from(n / 64 * 64));
        }
        // Use source-unit sigmas large enough to reach neighbouring display cells
        // in both grids, independently of the default photographic effect sizes.
        let mtf = ImageMtfParameters { sigma: 16. };
        let halo = HalationParameters {
            sigma: 12.,
            strength: 0.54,
        };
        let pipeline = Assembly::authored(move |image, output| {
            let image = mtf.compose(image)?;
            let image = halo.compose(image)?;
            match output {
                Some(output) => output.compose(image),
                None => Ok(image),
            }
        });
        let make_input = |pipeline| {
            AuthoredPhotograph::new(
                &device.limits(),
                InputSettings::Digital {},
                Default::default(),
                GradingSnapshot::new(vec![]).unwrap(),
                matrix,
                scan.area(),
            )
            .unwrap()
            .with_definition(pipeline)
        };
        let acquire = |frame: FrameRaster| {
            let pitch = frame.cell_pitch();
            let [mx, my] = mtf.support(pitch).0;
            let [hx, hy] = halo.support(pitch).0;
            PreparedRaster::prefix(
                &device,
                &queue,
                renderer.clone(),
                &scan,
                None,
                SourceRequest::new(frame, InputSettings::Digital {}, matrix, None)
                    .unwrap()
                    .with_margin((mx + hx).max(my + hy)),
                || false,
            )
            .unwrap()
            .unwrap()
        };
        let render = |source, pipeline| {
            let view = DisplayFrame::new(
                &device,
                source,
                &make_input(pipeline),
                OutputTarget::Srgb,
                None,
            )
            .unwrap();
            view.ensure_submitted(&device, &queue, &|| {});
            read(&device, &queue, view.product.as_ref().unwrap().pixels())
        };
        let source = acquire(frame);
        let whole = render(source.clone(), pipeline.clone());
        let clean = render(source, Assembly::default());
        let [width, height] = frame.output;
        assert!(
            (0..height).any(|y| {
                (width / 2 - 1..=width / 2 + 1).any(|x| {
                    let i = (y * width + x) as usize;
                    (0..3).any(|c| (whole[i][c] - clean[i][c]).abs() > 0.0001)
                })
            }),
            "fixture must exercise filtering at the seam (rotated={rotated})"
        );
        for right in [false, true] {
            let middle = (frame.min.0[0] + frame.max.0[0]) * 0.5;
            let mut tile = frame;
            tile.output[0] /= 2;
            if right {
                tile.min.0[0] = middle;
            } else {
                tile.max.0[0] = middle;
            }
            let part = render(acquire(tile), pipeline.clone());
            for y in 0..tile.output[1] {
                for x in 0..tile.output[0] {
                    let at =
                        (y * frame.output[0] + x + if right { tile.output[0] } else { 0 }) as usize;
                    let actual = part[(y * tile.output[0] + x) as usize];
                    for c in 0..3 {
                        assert!(
                            (actual[c] - whole[at][c]).abs() < 2e-5,
                            "real-neighbour seam right={right} rotated={rotated} ({x},{y}) c={c}: part {} whole {} delta {}",
                            actual[c],
                            whole[at][c],
                            (actual[c] - whole[at][c]).abs()
                        );
                    }
                    assert_eq!(actual[3], whole[at][3]);
                }
            }
        }
    }
}

#[test]
fn explicit_finer_grid_resolves_subpixel_mtf_and_halation_toward_native_response() {
    let (device, queue, renderer) = pollster::block_on(context());
    for side in [4096, 8192] {
        for output in [257, 512] {
            let composition = Composition::new(
                [37, 29, side, side].into(),
                Default::default(),
                Default::default(),
            )
            .unwrap();
            let frame = FrameRaster::new(
                composition,
                FramePoint([128., 100.]),
                FramePoint([f64::from(side) - 128., 116.]),
                [output, 5],
            )
            .unwrap();
            let mtf = ImageMtfParameters {
                sigma: f64::from(side) * 0.0004,
            };
            let halo = HalationParameters {
                sigma: f64::from(side) * 0.00109,
                strength: 0.54,
            };
            for frequency in [32., (0.45 * f64::from(output)).floor()] {
                for name in ["mtf", "halo", "both"] {
                    let pipeline = Assembly::authored(move |mut image, output| {
                        if name != "halo" {
                            image = mtf.compose(image)?;
                        }
                        if name != "mtf" {
                            image = halo.compose(image)?;
                        }
                        match output {
                            Some(output) => output.compose(image),
                            None => Ok(image),
                        }
                    });
                    let fine = digital_samples(frame).with_working_size([output * 8, 10]);
                    let pitch = fine.working_frame().cell_pitch();
                    let fine = fine.with_margin(mtf.support(pitch).0[0] + halo.support(pitch).0[0]);
                    let source = ready_source(&device, &renderer, fine, frequency);
                    let clean = modulation(
                        &render(&device, &queue, source.clone(), Assembly::default()),
                        frame.output,
                        frequency,
                    );
                    let actual = modulation(
                        &render(&device, &queue, source, pipeline.clone()),
                        frame.output,
                        frequency,
                    );
                    let old_source = ready_source(
                        &device,
                        &renderer,
                        digital_samples(frame).with_margin(16),
                        frequency,
                    );
                    let old_clean = modulation(
                        &render(&device, &queue, old_source.clone(), Assembly::default()),
                        frame.output,
                        frequency,
                    );
                    let old_actual = modulation(
                        &render(&device, &queue, old_source, pipeline),
                        frame.output,
                        frequency,
                    );
                    let phase = std::f64::consts::PI * frequency / f64::from(output);
                    let aperture = 0.2 * phase.sin() / phase;
                    // Integral subdivisions must preserve the destination aperture. Isolate
                    // that control from effect response rather than hiding an extra pixel blur.
                    assert!(
                        clean.iter().all(|v| (*v - aperture).abs() < 2e-5),
                        "clean {side} {output} {frequency}: {clean:?} / {aperture}"
                    );
                    assert!(old_clean.iter().all(|v| (*v - aperture).abs() < 2e-5));
                    let angular = std::f64::consts::TAU * frequency / (f64::from(side) - 256.);
                    let expected: [f64; 3] = std::array::from_fn(|c| {
                        let m = if name != "halo" {
                            native_gaussian(mtf.sigma, angular)
                        } else {
                            1.
                        };
                        let h = if name != "mtf" {
                            let core = native_gaussian(halo.sigma, angular);
                            let tail = native_gaussian(f64::from(side) * 0.00625, angular);
                            1. + halo.fractions()[c] * (0.98 * core + 0.02 * tail - 1.)
                        } else {
                            1.
                        };
                        m * h
                    });
                    for c in 0..3 {
                        let response = actual[c] / clean[c];
                        let old_response = old_actual[c] / old_clean[c];
                        let error = (response - expected[c]).abs();
                        assert!(
                            error < 0.012,
                            "{name} side={side} output={output} f={frequency} c={c}: new {response}, native {}, old {old_response}",
                            expected[c]
                        );
                        if name != "halo" && frequency > 100. {
                            assert!(
                                error < (old_response - expected[c]).abs() * 0.2,
                                "refinement must materially improve MTF"
                            );
                        }
                    }
                    println!(
                        "sampling {name} side={side} output={output} f={frequency}: native={expected:?} new={:?} old={:?}",
                        std::array::from_fn::<_, 3, _>(|c| actual[c] / clean[c]),
                        std::array::from_fn::<_, 3, _>(|c| old_actual[c] / old_clean[c])
                    );
                }
            }
        }
    }
}
