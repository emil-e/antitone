use super::*;
use crate::photographic::graph::view_source::SourceRequest;
use crate::photographic::stages::halation::{HalationSettings, reference};
use crate::photographic::test_inputs::AuthoredPhotograph;

#[test]
fn viewport_and_accepted_crop_edges_do_not_become_filter_boundaries() {
    pollster::block_on(async {
        let (device, queue, renderer, kernels) = context().await;
        let area = [100, 80, 6000, 6000].into();
        let full = Composition::new(area, Default::default(), Default::default()).unwrap();
        let cropped = Composition::with_crop(
            area,
            Default::default(),
            Default::default(),
            Some(crate::crop::Crop {
                center: [3008., 3000.],
                size: [4000, 4000],
                angle: 0.,
            }),
        )
        .unwrap();
        let small = FrameRaster::new(
            cropped,
            FramePoint([0., 0.]),
            FramePoint([64., 64.]),
            [64, 64],
        )
        .unwrap();
        let wide = FrameRaster::new(
            full,
            FramePoint([892., 920.]),
            FramePoint([988., 984.]),
            [96, 64],
        )
        .unwrap();
        let snapshot = AdjustmentLayerSnapshot::new(vec![]).unwrap();
        let grade = Arc::new(
            AuthoredPhotograph::new(
                &device.limits(),
                InputSettings::Digital {},
                Default::default(),
                snapshot.clone(),
                DMat3::IDENTITY,
                area,
            )
            .unwrap(),
        );
        // Resolve sigma directly to isolate boundary handling from crop-relative recipe assembly.
        let input = AuthoredPhotograph::from(grade).with_definition({
            let mtf = crate::photographic::stages::image_mtf::ImageMtfParameters { sigma: 2. };
            let pitch = [Some(mtf.sigma / 0.6)]
                .into_iter()
                .flatten()
                .reduce(f64::min);
            crate::photographic::graph::authoring::Assembly::authored(move |mut image, output| {
                image = mtf.compose(image)?;
                if let Some(output) = output {
                    image = output.compose(image)?;
                }
                Ok(image)
            })
            .with_view_pitch(pitch)
        });
        let make = |frame: FrameRaster, padded: bool| {
            let spec = SourceRequest::new(frame, InputSettings::Digital {}, DMat3::IDENTITY, None)
                .unwrap();
            let spec = if padded {
                spec.with_definition(input.definition()).unwrap()
            } else {
                spec
            };
            let sampled = spec.input_frame().unwrap();
            let mut values: Vec<[f32; 4]> = Vec::new();
            for y in 0..sampled.output[1] {
                for x in 0..sampled.output[0] {
                    let p = sampled.source_point([x as f64 + 0.5, y as f64 + 0.5]).0;
                    values.push([if p[0] >= 1008. { 0.4 } else { -0.03 }, 0.18, 0.05, 8.]);
                }
            }
            let source = Arc::new(PreparedRaster::from_neutral_samples(
                spec,
                renderer.clone(),
                kernels.clone(),
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: None,
                    contents: bytemuck::cast_slice(&values),
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                }),
            ));
            let view = DisplayFrame::new(&device, source, &input, OutputTarget::Srgb, None)?;
            view.ensure_submitted(&device, &queue, &|| {});
            Ok::<_, Error>(read(
                &device,
                &queue,
                view.product.as_ref().unwrap().pixels(),
            ))
        };
        let a = make(small, true).unwrap();
        let b = make(wide, true).unwrap();
        assert!(
            matches!(make(small, false), Err(Error::InvalidParameter(_))),
            "missing neighbours must reject processing rather than turn the viewport into a filter edge"
        );
        let radius = 8;
        let mass: f64 = (-radius..=radius)
            .map(|i| (-0.5 * (i * i) as f64 / 4.).exp())
            .sum();
        for y in 0..64 {
            for x in 0..64 {
                let expected: f64 = (-radius..=radius)
                    .map(|i| {
                        let sample = if 1008 + x as i32 + i >= 1008 {
                            0.4_f32
                        } else {
                            -0.03_f32
                        };
                        (-0.5 * (i * i) as f64 / 4.).exp() * sample as f64 / mass
                    })
                    .sum();
                assert!(
                    (a[y * 64 + x][0] as f64 - expected).abs() < 0.000002,
                    "independent Gaussian at crop/viewport edge x={x}"
                );
                for c in 0..4 {
                    assert!(
                        (a[y * 64 + x][c] - b[y * 96 + x + 16][c]).abs() < 0.000002,
                        "shared source pixel differs after pan/crop, x={x} y={y} c={c}"
                    );
                }
            }
        }
    });
}

fn rotated_frame(pitch: [f64; 2]) -> FrameRaster {
    let composition = Composition::with_crop(
        [100, 80, 6000, 6000].into(),
        Default::default(),
        Default::default(),
        Some(crate::crop::Crop {
            center: [3100., 3080.],
            size: [2000, 2000],
            angle: 0.29,
        }),
    )
    .unwrap();
    FrameRaster::new(
        composition,
        FramePoint([0.25, 1.75]),
        FramePoint([0.25 + 64. * pitch[0], 1.75 + 64. * pitch[1]]),
        [64, 64],
    )
    .unwrap()
}

#[test]
fn rotated_rasters_preserve_declared_pitch_and_finite_dependencies_through_padding() {
    for (pitch, radius) in [
        ([1., 1.], [8, 8]),
        ([0.5, 0.5], [16, 16]),
        ([2., 2.], [4, 4]),
        ([1.5, 3.], [6, 3]),
    ] {
        let frame = rotated_frame(pitch);
        let mtf = crate::photographic::stages::image_mtf::ImageMtfParameters { sigma: 2. };
        let plan = crate::acquisition::Plan::for_graph(
            crate::acquisition::Request {
                output: frame,
                sampling: crate::acquisition::Sampling::NeutralFootprints,
            },
            |input| mtf.compose(input),
        )
        .unwrap();
        let raster = crate::acquisition::raster::Raster::planned(&plan);
        assert_eq!(raster.pitch(), pitch.map(|v| v as f32));
        assert_eq!(plan.output_offset(), Some(radius));
    }
}

#[test]
fn rotated_unit_pitch_gaussian_obeys_declared_radius_at_the_acquisition_boundary() {
    pollster::block_on(async {
        let (device, queue, renderer, kernels) = context().await;
        let frame = rotated_frame([1., 1.]);
        let input = AuthoredPhotograph::from(Arc::new(
            AuthoredPhotograph::new(
                &device.limits(),
                InputSettings::Digital {},
                Default::default(),
                AdjustmentLayerSnapshot::new(vec![]).unwrap(),
                DMat3::IDENTITY,
                frame.composition.area(),
            )
            .unwrap(),
        ))
        .with_definition(
            crate::photographic::graph::authoring::Assembly::emulation(
                crate::photographic::stages::grain::GrainSettings {
                    enabled: true,
                    size: 0.1,
                    image_sigma: 0.1,
                    amount: 0.,
                    colour: 0.5,
                },
                Default::default(),
                frame.composition.crop().size,
                0,
            )
            .unwrap(),
        );
        let spec = SourceRequest::new(frame, InputSettings::Digital {}, DMat3::IDENTITY, None)
            .unwrap()
            .with_definition(input.definition())
            .unwrap();
        assert_eq!(spec.plan().output_offset(), Some([8, 8]));
        let size = spec.input_frame().unwrap().output;
        // A signed/HDR stripe exactly eight cells before the requested left edge.
        // A spurious ninth tap clamps to it instead of reading the absent real neighbour.
        let values: Vec<[f32; 4]> = (0..size[0] * size[1])
            .map(|i| [if i % size[0] == 0 { 16. } else { -0.03 }, 0.18, 1.8, 8.])
            .collect();
        let source = Arc::new(PreparedRaster::from_neutral_samples(
            spec,
            renderer,
            kernels,
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("rotated finite-dependency oracle"),
                contents: bytemuck::cast_slice(&values),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            }),
        ));
        let view = DisplayFrame::new(&device, source, &input, OutputTarget::Srgb, None).unwrap();
        view.ensure_submitted(&device, &queue, &|| {});
        let pixels = read(&device, &queue, view.product.as_ref().unwrap().pixels());
        let weights: Vec<f64> = (-8..=8)
            .map(|x| (-0.5 * f64::from(x * x) / 4.).exp())
            .collect();
        let expected = -0.03 + (16. + 0.03) * weights[0] / weights.iter().sum::<f64>();
        for y in 0..64 {
            let actual = pixels[y * 64][0];
            assert!(
                (f64::from(actual) - expected).abs() < 2e-6,
                "row={y}: actual={actual}, finite-radius convolution={expected}"
            );
        }
    });
}

#[test]
fn independent_halation_acquires_real_neighbours_beyond_a_rotated_physical_view() {
    let (device, queue, renderer, kernels) = pollster::block_on(context());
    let area = [100, 80, 6000, 4000].into();
    let composition = Composition::with_crop(
        area,
        Default::default(),
        Default::default(),
        Some(crate::crop::Crop {
            center: [3000., 2000.],
            size: [200, 160],
            angle: 0.37,
        }),
    )
    .unwrap();
    let frame = FrameRaster::new(
        composition,
        FramePoint([21.5, 30.25]),
        FramePoint([117.5, 102.25]),
        [48, 36],
    )
    .unwrap();
    let halo = HalationSettings {
        enabled: true,
        size: 0.5,
        strength: 0.4,
    };
    let processing = AuthoredPhotograph::new(
        &device.limits(),
        InputSettings::Digital {},
        Default::default(),
        AdjustmentLayerSnapshot::new(vec![]).unwrap(),
        glam::DMat3::IDENTITY,
        area,
    )
    .unwrap()
    .with_definition(
        crate::photographic::graph::authoring::Assembly::emulation(
            Default::default(),
            halo,
            composition.crop().size,
            0,
        )
        .unwrap(),
    );
    let spec = SourceRequest::new(
        frame,
        InputSettings::Digital {},
        glam::DMat3::IDENTITY,
        None,
    )
    .unwrap()
    .with_definition(processing.definition())
    .unwrap();
    let upstream = spec.input_frame().unwrap();
    let offset = spec.plan().output_offset().unwrap();
    let [width, height] = upstream.output;
    assert!(offset[0] > 0 && offset[1] > 0);
    let values: Vec<[f32; 4]> = (0..height)
        .flat_map(|y| (0..width).map(move |x| [x, y]))
        .map(|[x, _]| {
            if x < offset[0] {
                [8., 4., 2., 8.]
            } else {
                [0.18, -0.03, 0.01, 8.]
            }
        })
        .collect();
    let sigma = halo
        .parameters(composition.crop().size)
        .unwrap()
        .unwrap()
        .sigma;
    let pitch = spec.plan().pitch();
    let scale: [f64; 2] = std::array::from_fn(|i| {
        f64::from(spec.plan().output().output[i]) / f64::from(frame.output[i])
    });
    let expected = reference::apply(
        &values.iter().map(|p| p.map(f64::from)).collect::<Vec<_>>(),
        [width as usize, height as usize],
        pitch.map(|p| f64::from(sigma as f32 / p as f32)),
        halo.strength,
        8,
    );
    let source = Arc::new(PreparedRaster::from_neutral_samples(
        spec,
        renderer,
        kernels,
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("padded halation physical input"),
            contents: bytemuck::cast_slice(&values),
            usage: wgpu::BufferUsages::STORAGE,
        }),
    ));
    let view = DisplayFrame::new(&device, source, &processing, OutputTarget::Srgb, None).unwrap();
    view.ensure_submitted(&device, &queue, &|| {});
    let actual = crate::evaluation_gpu::read_rgba32f(
        &device,
        &queue,
        view.product.as_ref().unwrap().pixels(),
    );
    assert_eq!(actual.len(), (frame.output[0] * frame.output[1]) as usize);
    for y in 0..frame.output[1] {
        for x in 0..frame.output[0] {
            let low = [
                f64::from(offset[0]) + f64::from(x) * scale[0],
                f64::from(offset[1]) + f64::from(y) * scale[1],
            ];
            let high: [f64; 2] = std::array::from_fn(|i| low[i] + scale[i]);
            let mut e = [0.; 4];
            for sy in low[1].floor() as u32..high[1].ceil() as u32 {
                for sx in low[0].floor() as u32..high[0].ceil() as u32 {
                    let weight = (high[0].min(f64::from(sx + 1)) - low[0].max(f64::from(sx)))
                        .max(0.)
                        * (high[1].min(f64::from(sy + 1)) - low[1].max(f64::from(sy))).max(0.)
                        / (scale[0] * scale[1]);
                    for c in 0..3 {
                        e[c] += weight * expected[(sy * width + sx) as usize][c];
                    }
                }
            }
            let p = actual[(y * frame.output[0] + x) as usize];
            for c in 0..3 {
                assert!((f64::from(p[c]) - e[c]).abs() < 2e-6);
            }
        }
    }
    assert!(
        actual[0][0] > 0.2,
        "bright light outside the visible frame contributes to its first cell"
    );
}

#[test]
fn a_tighter_crop_reduces_the_source_gaussian_instead_of_magnifying_uncropped_blur() {
    pollster::block_on(async {
        let (device, queue, _, _) = context().await;
        let settings = crate::photographic::stages::grain::GrainSettings {
            enabled: true,
            amount: 0.,
            size: 0.040,
            image_sigma: 0.040,
            colour: 0.5,
        };
        let values: Vec<[f32; 4]> = (0..65)
            .map(|x| [if x >= 32 { 0.4 } else { -0.03 }, 0.18, 1.5, 0.])
            .collect();
        let raster = crate::acquisition::raster::Raster::native([100, 80, 65, 1].into());
        let mut results = Vec::new();
        // Independent expected sigmas: 0.040% of shorter crop side 6000 / 3000.
        for (frame_size, sigma) in [([8000, 6000], 2.4_f64), ([4000, 3000], 1.2)] {
            let pixels = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("crop-scale step control"),
                contents: bytemuck::cast_slice(&values),
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
            });
            let plan =
                crate::photographic::graph::authoring::Assembly::film(settings, frame_size, 17)
                    .unwrap();
            let prepared =
                crate::rendering::recorded_image::Prepared::new(&device, &plan, raster).unwrap();
            let mut encoder = device.create_command_encoder(&Default::default());
            prepared.encode(&device, &mut encoder, &pixels).unwrap();
            queue.submit([encoder.finish()]);
            let output = read(&device, &queue, &pixels);
            let radius = (4. * sigma).ceil() as i32;
            let mass: f64 = (-radius..=radius)
                .map(|i| (-0.5 * f64::from(i * i) / sigma.powi(2)).exp())
                .sum();
            for (x, pixel) in output.iter().enumerate().take(41).skip(24) {
                let expected: f64 = (-radius..=radius)
                    .map(|i| {
                        let value = if x as i32 + i >= 32 {
                            0.4_f32
                        } else {
                            -0.03_f32
                        };
                        f64::from(value) * (-0.5 * f64::from(i * i) / sigma.powi(2)).exp() / mass
                    })
                    .sum();
                assert!(
                    (f64::from(pixel[0]) - expected).abs() < 0.000002,
                    "crop {frame_size:?}, independent Gaussian x={x}"
                );
            }
            results.push(output);
        }
        assert!(
            results[1][33][0] > results[0][33][0] + 0.025,
            "the crop must retain a sharper edge, not the uncropped frame's blur"
        );
    });
}
