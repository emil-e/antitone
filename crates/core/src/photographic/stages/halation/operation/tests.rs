use super::*;
use crate::evaluation::{
    CachePolicy, CellRegion as Rect, Context, Grid, Region, Source, source, writable_input,
};
use crate::photographic::stages::halation::reference;
use wgpu::util::DeviceExt;

#[derive(Clone)]
struct Authored {
    domain: Domain,
    pixels: Vec<[f32; 4]>,
}
impl Source for Authored {
    fn domain(&self) -> Domain {
        self.domain
    }
    fn read(&self, r: Rect) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
        let a = self.domain.finite().unwrap();
        assert!(a.contains_region(r));
        Ok((r.y..r.bottom())
            .flat_map(|y| (r.x..r.right()).map(move |x| self.pixels[a.index([x, y])]))
            .collect())
    }
}
fn context() -> (wgpu::Device, crate::gpu::submission::Queue) {
    pollster::block_on(async {
        let adapter = crate::gpu::instance()
            .request_adapter(&Default::default())
            .await
            .unwrap();
        crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap()
    })
}
fn fixture(size: [u32; 2], pitch: [f64; 2], coverage: u32, pixels: Vec<[f32; 4]>) -> Authored {
    let mut grid = Grid::axis_aligned([37.25, -20.5], pitch);
    // Rotation and origin must not be mistaken for scale or raster bounds.
    grid.axes = [[0., pitch[0]], [-pitch[1], 0.]];
    grid.coverage = coverage;
    Authored {
        domain: Domain {
            bounds: Some(crate::evaluation::CellRegion::new([11, 17], size)),
            grid,
        },
        pixels,
    }
}
fn render(
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
    root: Value,
    tile: [u32; 2],
) -> Vec<[f32; 4]> {
    let context = Context::new(device, CachePolicy { generated_bytes: 0 });
    let grid = root.domain().grid;
    let bounds = root.domain().finite().unwrap();
    let request = context
        .request(root, Region { bounds, grid }, Tiling { tile })
        .unwrap();
    let mut pixels = vec![[0.; 4]; bounds.width as usize * bounds.height as usize];
    context
        .read(
            queue,
            &request,
            || false,
            |block, values| {
                for (row, values) in values.chunks_exact(block.width as usize).enumerate() {
                    let start = bounds.index([block.x, block.y + row as i32]);
                    pixels[start..start + values.len()].copy_from_slice(values);
                }
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
    pixels
}
fn assert_reference(actual: &[[f32; 4]], data: &Authored, parameters: HalationParameters) {
    let sigma = data
        .domain
        .grid
        .pitch
        .map(|p| f64::from(parameters.sigma as f32 / p as f32));
    let expected = reference::apply(
        &data
            .pixels
            .iter()
            .map(|p| p.map(f64::from))
            .collect::<Vec<_>>(),
        [
            data.domain.finite().unwrap().width as usize,
            data.domain.finite().unwrap().height as usize,
        ],
        sigma,
        parameters.strength,
        data.domain.grid.coverage,
    );
    for (index, (a, b)) in actual.iter().zip(expected).enumerate() {
        for c in 0..3 {
            assert!(
                (f64::from(a[c]) - b[c]).abs() < 3e-6 * b[c].abs().max(1.),
                "pixel {index} channel {c}: {} != {}",
                a[c],
                b[c]
            );
        }
        assert_eq!(
            a[2], data.pixels[index][2],
            "blue light is not redistributed at {index}"
        );
        assert_eq!(a[3], b[3] as f32, "metadata {index}");
    }
}

#[test]
fn tuned_default_impulse_matches_oracle_across_tile_boundaries() {
    let (device, queue) = context();
    let size = [41, 41];
    let mut pixels = vec![[0.; 4]; 41 * 41];
    pixels[20 * 41 + 20] = [2.88, 2.88, 2.88, 7.];
    let data = fixture(size, [1.; 2], 0, pixels);
    let parameters = crate::photographic::stages::halation::HalationSettings {
        enabled: true,
        ..Default::default()
    }
    .parameters([3840, 2160])
    .unwrap()
    .unwrap();
    let root = parameters.compose(source(Arc::new(data.clone()))).unwrap();
    let tiled = render(&device, &queue, root.clone(), [7, 5]);
    assert_reference(&tiled, &data, parameters);
    // At 2160 cells per 24 mm, 14 cells is about 156 µm, past the core's 10-cell radius.
    let fringe = tiled[20 * 41 + 34];
    assert!(fringe[0] > fringe[1] && fringe[1] > 0.);
    assert_eq!(tiled, render(&device, &queue, root, size));
}

#[test]
fn maximum_size_redistributes_a_bright_line_through_the_last_tail_tap() {
    let (device, queue) = context();
    // A one-row raster extends vertically as a constant stripe. At 5756 cells
    // per short side the widest core ends at 116 and the tail at 661.
    let mut pixels = vec![[0.; 4]; 1325];
    pixels[662] = [1024., 0., 0., 0.];
    let data = fixture([1325, 1], [1.; 2], 0, pixels);
    let params = HalationParameters {
        sigma: 5756. * 0.005,
        strength: 1.,
    };
    let root = params.compose(source(Arc::new(data))).unwrap();
    let result = render(&device, &queue, root.clone(), [127, 1]);
    assert_eq!(result, render(&device, &queue, root, [1325, 1]));
    let sigma = 5756. * 0.005 * 150. / 26.16;
    let tap = |d: i32| (-0.5 * (f64::from(d) / sigma).powi(2)).exp();
    let mass = (-661..=661).map(tap).sum::<f64>();
    for d in [117, 165, 660, 661] {
        let expected = 1024. * 0.5 * 0.02 * tap(d) / mass;
        for i in [662 - d, 662 + d] {
            let red = f64::from(result[i as usize][0]);
            assert!(
                (red - expected).abs() < 3e-6 * expected,
                "{d}: {red} vs {expected}"
            );
        }
    }
    assert_eq!(result[0][0], 0.);
    assert_eq!(result[1324][0], 0.);
    let total = result.iter().map(|p| f64::from(p[0])).sum::<f64>();
    assert!((total / 1024. - 1.).abs() < 3e-6);
}

#[test]
fn completed_signed_mtf_precedes_positive_light_extraction() {
    let (device, queue) = context();
    let size = [23, 19];
    let pixels = (0..size[0] * size[1])
        .map(|i| {
            let x = i % size[0];
            let y = i / size[0];
            [
                if x < 11 { -4. } else { 8. },
                if y < 9 { 2. } else { -3. },
                0.18,
                3.,
            ]
        })
        .collect();
    let data = fixture(size, [1.; 2], 0, pixels);
    let frame = [3840, 2160];
    let mtf_sigma = crate::photographic::stages::grain::GrainPreset::ThirtyFiveMm
        .settings()
        .parameters(frame)
        .unwrap()
        .unwrap()
        .image_mtf_sigma;
    let parameters = crate::photographic::stages::halation::HalationSettings {
        enabled: true,
        ..Default::default()
    }
    .parameters(frame)
    .unwrap()
    .unwrap();
    let radius = (4. * mtf_sigma).ceil() as i32;
    let normalization: f64 = (-radius..=radius)
        .map(|i| (-0.5 * (f64::from(i) / mtf_sigma).powi(2)).exp())
        .sum();
    let blur = |values: &[[f64; 4]]| -> Vec<[f64; 4]> {
        (0..size[0] * size[1])
            .map(|index| {
                let x = (index % size[0]) as i32;
                let y = (index / size[0]) as i32;
                let mut result = [0.; 4];
                for dy in -radius..=radius {
                    for dx in -radius..=radius {
                        let xx = (x + dx).clamp(0, size[0] as i32 - 1) as u32;
                        let yy = (y + dy).clamp(0, size[1] as i32 - 1) as u32;
                        let w = (-0.5 * f64::from(dx * dx + dy * dy) / mtf_sigma.powi(2)).exp()
                            / normalization.powi(2);
                        for c in 0..3 {
                            result[c] += values[(yy * size[0] + xx) as usize][c] * w;
                        }
                    }
                }
                result[3] = values[index as usize][3];
                result
            })
            .collect()
    };
    let original: Vec<_> = data.pixels.iter().map(|p| p.map(f64::from)).collect();
    let mtf = blur(&original);
    let expected = reference::apply(
        &mtf,
        [size[0] as usize, size[1] as usize],
        [parameters.sigma; 2],
        parameters.strength,
        0,
    );
    let wrong = blur(&reference::apply(
        &original,
        [size[0] as usize, size[1] as usize],
        [parameters.sigma; 2],
        parameters.strength,
        0,
    ));
    assert!(
        expected
            .iter()
            .zip(wrong)
            .any(|(a, b)| (a[0] - b[0]).abs() > 0.01),
        "signed fixture distinguishes otherwise commuting Gaussians"
    );
    let input = crate::gaussian::operation::blur(source(Arc::new(data)), mtf_sigma).unwrap();
    let actual = render(&device, &queue, parameters.compose(input).unwrap(), [11, 9]);
    for (a, b) in actual.iter().zip(expected) {
        for c in 0..3 {
            assert!((f64::from(a[c]) - b[c]).abs() < 3e-6);
        }
    }
}

#[test]
fn signed_hdr_and_declared_pitch_match_independent_reference_across_tiles_and_edges() {
    let (device, queue) = context();
    let size = [43, 37];
    let pixels: Vec<_> = (0..size[0] * size[1])
        .map(|i| {
            let x = i % size[0];
            let y = i / size[0];
            let base = if (x == 21 || x == 0) && y == 18 {
                64.
            } else {
                0.18
            };
            [
                base,
                if x < 19 { -0.3 } else { base * 0.5 },
                if y < 16 { -1. } else { base * 2. },
                (i % 8) as f32,
            ]
        })
        .collect();
    for (pitch, coverage) in [([1.; 2], 0), ([2.25, 3.5], 0), ([2.25, 3.5], 4)] {
        let data = fixture(size, pitch, coverage, pixels.clone());
        for (sigma, strength) in [
            (0.08, 0.2),
            (0.8493218002880191, 0.2),
            (2.5, 0.05),
            (7.5, 0.4),
        ] {
            let p = HalationParameters { sigma, strength };
            let root = p.compose(source(Arc::new(data.clone()))).unwrap();
            let whole = render(&device, &queue, root.clone(), size);
            assert_reference(&whole, &data, p);
            let tiled = render(&device, &queue, root, [13, 11]);
            assert_eq!(
                whole, tiled,
                "real neighbours across tiles, sigma {sigma} pitch {pitch:?} coverage {coverage}"
            );
        }
    }
}

#[test]
fn constants_negative_sources_and_coverage_have_distinct_contracts() {
    let (device, queue) = context();
    let size = [17, 13];
    let parameters = HalationParameters {
        sigma: 2.,
        strength: 0.2,
    };
    for value in [
        [0.; 3],
        [0.18, 64., 2.],
        [-4., -2., -1.],
        [-1., 0., 4.],
        [f32::MAX * 0.5; 3],
    ] {
        let data = fixture(
            size,
            [1.; 2],
            0,
            vec![[value[0], value[1], value[2], 7.]; (size[0] * size[1]) as usize],
        );
        let actual = render(
            &device,
            &queue,
            parameters.compose(source(Arc::new(data.clone()))).unwrap(),
            size,
        );
        assert_eq!(actual, data.pixels);
    }
    let pixels = (0..size[0] * size[1])
        .map(|i| {
            let x = i % size[0];
            let y = i / size[0];
            if x + y < 6 || x + y > 22 {
                [1000., 3000., 2000., 0.]
            } else {
                [0.18, 0.18, 0.18, 8.]
            }
        })
        .collect();
    let data = fixture(size, [1.; 2], 8, pixels);
    let output = render(
        &device,
        &queue,
        parameters.compose(source(Arc::new(data.clone()))).unwrap(),
        size,
    );
    assert_reference(&output, &data, parameters);
    for (i, p) in output.iter().enumerate().filter(|(_, p)| p[3] == 8.) {
        assert_eq!(p, &data.pixels[i], "uncovered cells must not seed a halo");
    }
}

#[test]
fn exposure_homogeneity_and_negative_only_identity_hold_in_production() {
    let (device, queue) = context();
    let size = [21, 19];
    let pixels = (0..399)
        .map(|i| {
            [
                if i % 7 == 0 { 8. } else { -0.2 },
                if i % 11 == 0 { 4. } else { 0.18 },
                -1.,
                3.,
            ]
        })
        .collect();
    let data = fixture(size, [1.; 2], 0, pixels);
    let p = HalationParameters {
        sigma: 1.3,
        strength: 0.2,
    };
    let baseline = render(
        &device,
        &queue,
        p.compose(source(Arc::new(data.clone()))).unwrap(),
        size,
    );
    for gain in [0.125, 2., 64.] {
        let mut scaled = data.clone();
        for pixel in &mut scaled.pixels {
            for v in &mut pixel[..3] {
                *v *= gain;
            }
        }
        let actual = render(
            &device,
            &queue,
            p.compose(source(Arc::new(scaled))).unwrap(),
            size,
        );
        for (a, b) in actual.iter().zip(&baseline) {
            for c in 0..3 {
                assert!((a[c] - b[c] * gain).abs() < 1e-6 * gain);
            }
        }
    }
    let mut negative = data;
    for pixel in &mut negative.pixels {
        for v in &mut pixel[..3] {
            *v = -v.abs();
        }
    }
    let actual = render(
        &device,
        &queue,
        p.compose(source(Arc::new(negative.clone()))).unwrap(),
        size,
    );
    assert_eq!(actual, negative.pixels);
}

#[test]
fn zero_strength_bypasses_and_abandoned_recordings_leave_input_unchanged() {
    let (device, queue) = context();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let mut data = fixture([19, 17], [1.; 2], 0, vec![[2., -0.2, 4., 3.]; 323]);
    data.pixels[161][0] = 8.;
    let input = writable_input(data.domain);
    let bypass = HalationParameters {
        sigma: 2.,
        strength: 0.,
    }
    .compose(input.clone())
    .unwrap();
    assert!(input.same_definition(&bypass));

    let parameters = HalationParameters {
        sigma: 2.,
        strength: 0.2,
    };
    let root = parameters.compose(input).unwrap();
    let bounds = data.domain.finite().unwrap();
    let request = context
        .request(
            root,
            Region {
                bounds,
                grid: data.domain.grid,
            },
            Tiling { tile: [19, 17] },
        )
        .unwrap();
    let pixels = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("halation input and output"),
        contents: bytemuck::cast_slice(&data.pixels),
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST,
    });
    let recording = context
        .record(request, context.materializations(), vec![])
        .unwrap();
    let read = || crate::evaluation_gpu::read_rgba32f(&device, &queue, &pixels);

    let mut abandoned = device.create_command_encoder(&Default::default());
    recording
        .encode_into(&device, &mut abandoned, &pixels, &pixels)
        .unwrap();
    drop(abandoned);
    assert_eq!(read(), data.pixels);

    let mut encoder = device.create_command_encoder(&Default::default());
    recording
        .encode_into(&device, &mut encoder, &pixels, &pixels)
        .unwrap();
    queue.submit([encoder.finish()]);
    let actual = read();
    assert!(actual[161][0] < data.pixels[161][0]);
    assert_reference(&actual, &data, parameters);
}

struct Plane;
impl Source for Plane {
    fn domain(&self) -> Domain {
        Domain {
            // Both the MTF and the wide halo must see an uninterrupted plane.
            bounds: Some([-32, 0, 128, 112].into()),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        }
    }
    fn identity(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("shared regional plane"))
    }
    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
        Ok((region.y..region.bottom())
            .flat_map(|y| {
                (region.x..region.right())
                    .map(move |x| [x as f32 / 8. - 3., y as f32 / 4. + 2., -2., 8.])
            })
            .collect())
    }
}

#[test]
fn upstream_mtf_and_halation_preserve_signed_light_through_a_shared_graph() {
    let (device, queue) = crate::gpu::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let input = source(Arc::new(Plane));
    let mtf = crate::gaussian::operation::blur(input, 1.).unwrap();
    let root = HalationParameters {
        sigma: 1.5,
        strength: 0.5,
    }
    .compose(mtf)
    .unwrap();
    let region = CellRegion::new([24, 48], [8, 8]);
    let evaluation = context
        .request(
            root,
            Region {
                bounds: region,
                grid: Grid::axis_aligned([0.; 2], [1.; 2]),
            },
            Tiling { tile: [8, 8] },
        )
        .unwrap()
        .without_retention();
    let mut pixels = Vec::new();
    context
        .read(
            &queue,
            &evaluation,
            || false,
            |bounds, block| {
                assert_eq!(bounds, region);
                assert!(pixels.is_empty());
                pixels.extend_from_slice(block);
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(pixels.len(), (region.width * region.height) as usize);
    // An affine input is unchanged by MTF. Only the red ramp crosses zero
    // within the neighbourhood, so its halo reduces to two 1D sums.
    let red_mean = |x: i32, sigma: f64| {
        let radius = (4. * sigma).ceil() as i32;
        let weight = |i: i32| (-0.5 * (f64::from(i) / sigma).powi(2)).exp();
        (-radius..=radius)
            .map(|i| (f64::from(x + i) / 8. - 3.).max(0.) * weight(i))
            .sum::<f64>()
            / (-radius..=radius).map(weight).sum::<f64>()
    };
    for (index, pixel) in pixels.iter().enumerate() {
        let x = region.x + (index % 8) as i32;
        let y = region.y + (index / 8) as i32;
        let red = f64::from(x) / 8. - 3.;
        let positive = 0.98 * red_mean(x, 1.5) + 0.02 * red_mean(x, 1.5 * 150. / 26.16);
        let expected = [
            red + (positive - red.max(0.)) / 3.,
            f64::from(y) / 4. + 2.,
            -2.,
            8.,
        ];
        for (actual, expected) in pixel.iter().zip(expected) {
            assert!(
                (f64::from(*actual) - expected).abs() < 2e-5,
                "signed input plus positive-light redistribution: {pixel:?} {expected}"
            );
        }
    }
}
