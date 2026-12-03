//! GPU comparisons for photographic stage composition, including the native OCIO reference.

use super::block_readback;
use super::evaluation_reference::{grade, interpret};
use super::pixel_comparison::max_error;
use crate::evaluation::{
    CachePolicy, CellRegion as Rect, Context, Domain, Error, Function, Grid, ImageBacking,
    ImageFormat, Region, RetainedKey, Source, Tiling, Value, pointwise, source, value,
};
use crate::geometry::SourcePoint;
use crate::gpu::submission::Queue;
use crate::photographic::graph::test_support::{matrix, settings};
use crate::photographic::stages::grading::Grading;
use crate::processing::RollPipeline;
use crate::reconstruction::integration_tests::evaluation_boundaries::{
    reconstruct_scalar, reduced,
};
use crate::rendering::OutputTarget;
use glam::DVec3;
use std::sync::Arc;

#[derive(Clone)]
struct Authored {
    domain: Domain,
    pixels: Arc<Vec<[f32; 4]>>,
}

impl Source for Authored {
    fn domain(&self) -> Domain {
        self.domain
    }

    fn read(&self, rect: Rect) -> Result<Vec<[f32; 4]>, Error> {
        assert!(self.domain.finite().unwrap().contains_region(rect));
        let area = self.domain.finite().unwrap();
        Ok((rect.y..rect.bottom())
            .flat_map(|y| (rect.x..rect.right()).map(move |x| self.pixels[area.index([x, y])]))
            .collect())
    }
}

fn fixture() -> Authored {
    let area = Rect {
        x: 11,
        y: 17,
        width: 81,
        height: 67,
    };
    let pixels = (0..area.height)
        .flat_map(|y| {
            (0..area.width).map(move |x| {
                let base = [0.002, 0.03, 0.18, 0.7, 2.0, 4.0][((x * 3 + y * 5) % 6) as usize];
                let mark = if x == 37 && y == 29 { 1.7 } else { 0. };
                if x < 18 && y < 25 {
                    return [1.8, 0.003, 0.001, 0.];
                }
                [
                    base + mark,
                    base * 0.7 + (x as f32 * 0.003),
                    base * 0.5 + y as f32 * 0.002,
                    0.,
                ]
            })
        })
        .collect();
    Authored {
        domain: Domain {
            bounds: Some(area),
            grid: Grid::axis_aligned([0., 0.], [1., 1.]),
        },
        pixels: Arc::new(pixels),
    }
}

fn chain(
    device: &wgpu::Device,
    renderer: &crate::render_fixture::RenderFixture,
    data: Arc<dyn Source>,
    physical: bool,
    target: Option<OutputTarget>,
    sigma: f64,
    mut checkpoint: impl FnMut(Value) -> Value,
) -> Value {
    let domain = data.domain();
    let mut node = checkpoint(interpret(device, source(data), matrix()).unwrap());
    if physical {
        node = crate::reconstruction::reconstruct(node.clone(), reduced(node.domain(), [41, 35]))
            .unwrap();
    }
    let (roll, snapshot) = settings(domain.finite().unwrap());
    node = checkpoint(
        grade(
            node,
            Arc::new(
                Grading::new(
                    &device.limits(),
                    roll,
                    snapshot,
                    crate::geometry::SourceRegion::try_from(domain.finite().unwrap()).unwrap(),
                )
                .unwrap(),
            ),
        )
        .unwrap(),
    );
    if sigma > 0. {
        node = checkpoint(crate::gaussian::operation::blur(node, sigma).unwrap());
    }
    if let Some(target) = target {
        node = checkpoint(renderer.drt.get(target).apply(node).unwrap());
    }
    if !physical {
        node = crate::reconstruction::reconstruct(node.clone(), reduced(node.domain(), [41, 35]))
            .unwrap();
    }
    node
}

fn grade_scalar(values: Vec<DVec3>, domain: Domain, source_area: Rect) -> Vec<DVec3> {
    let (roll, snapshot) = settings(source_area);
    let roll = RollPipeline::new(roll).unwrap();
    let layers =
        crate::adjustment_layers::AdjustmentLayerStack::new(snapshot.layers().to_vec()).unwrap();
    values
        .into_iter()
        .enumerate()
        .map(|(i, p)| {
            let xy = [
                f64::from(domain.finite().unwrap().x)
                    + (i % domain.finite().unwrap().width as usize) as f64
                    + 0.5,
                f64::from(domain.finite().unwrap().y)
                    + (i / domain.finite().unwrap().width as usize) as f64
                    + 0.5,
            ];
            layers
                .apply_rgb(roll.apply(p).unwrap(), SourcePoint(domain.point(xy)))
                .unwrap()
        })
        .collect()
}

fn blur_scalar(values: &[DVec3], domain: Domain, sigma: f64) -> Vec<DVec3> {
    if sigma == 0. {
        return values.to_vec();
    }
    let [width, height] = [
        domain.finite().unwrap().width as usize,
        domain.finite().unwrap().height as usize,
    ];
    let mut image = values.to_vec();
    for axis in 0..2 {
        let s = sigma / domain.grid.pitch[axis];
        let radius = (4. * s).ceil() as isize;
        let norm: f64 = (-radius..=radius)
            .map(|d| (-0.5 * (d * d) as f64 / (s * s)).exp())
            .sum();
        image = (0..image.len())
            .map(|index| {
                (-radius..=radius).fold(DVec3::ZERO, |sum, d| {
                    let x = (index % width) as isize + if axis == 0 { d } else { 0 };
                    let y = (index / width) as isize + if axis == 1 { d } else { 0 };
                    let sample = image[y.clamp(0, height as isize - 1) as usize * width
                        + x.clamp(0, width as isize - 1) as usize];
                    sum + sample * ((-0.5 * (d * d) as f64 / (s * s)).exp() / norm)
                })
            })
            .collect();
    }
    image
}

fn scalar(data: &Authored, physical: bool, target: Option<OutputTarget>, sigma: f64) -> Vec<DVec3> {
    let mut domain = data.domain;
    let mut pixels = data
        .pixels
        .iter()
        .map(|p| matrix() * DVec3::new(p[0] as f64, p[1] as f64, p[2] as f64))
        .collect::<Vec<_>>();
    if physical {
        let next = reduced(domain, [41, 35]);
        pixels = reconstruct_scalar(&pixels, domain, next);
        domain = next;
    }
    pixels = grade_scalar(pixels, domain, data.domain.finite().unwrap());
    pixels = blur_scalar(&pixels, domain, sigma);
    #[cfg(feature = "ocio-reference")]
    if let Some(target) = target {
        pixels = crate::ocio::CpuRenderer::new(target)
            .unwrap()
            .render(&pixels)
            .unwrap()
            .into_iter()
            .map(|p| p.as_dvec3())
            .collect();
    }
    #[cfg(not(feature = "ocio-reference"))]
    assert!(target.is_none());
    if !physical {
        pixels = reconstruct_scalar(&pixels, domain, reduced(domain, [41, 35]));
    }
    pixels
}

fn read(context: &Context, queue: &Queue, root: Value, tile: [u32; 2]) -> Vec<[f32; 4]> {
    let area = root.domain().finite().unwrap();
    block_readback::read(context, queue, root, area, tile)
}

#[test]
fn composed_real_grade_and_multi_pass_fragment_match_independent_signed_hdr_edges_and_seams() {
    let (device, queue, renderer) = super::render_context();
    let context = renderer.evaluation();
    let data = fixture();
    let make = |sigma| {
        chain(
            &device,
            &renderer,
            Arc::new(data.clone()),
            false,
            None,
            sigma,
            |root| root,
        )
    };

    let actual = read(context, &queue, make(0.9), [13, 11]);
    let expected = scalar(&data, false, None, 0.9);
    let error = max_error(&expected, &actual);
    assert!(error < 2e-5, "independent signed/HDR model error {error}");
    assert!(expected.iter().any(|v| v.min_element() < 0.));
    assert!(expected.iter().any(|v| v.max_element() > 1.));
    let control = scalar(&data, false, None, 0.);
    assert!(
        control
            .iter()
            .zip(&expected)
            .any(|(a, b)| (*a - *b).abs().max_element() > 1e-3),
        "fixture must detect omitted Gaussian"
    );

    let whole = chain(
        &device,
        &renderer,
        Arc::new(data.clone()),
        false,
        None,
        0.9,
        |root| block_readback::checkpoint(context, &queue, root, [81, 67]),
    );
    let whole = read(context, &queue, whole, [41, 35]);
    let omitted = read(context, &queue, make(0.), [13, 11]);
    assert!(
        max_error(&expected, &omitted) > 8. * 2e-5,
        "actual dispatch-omission control"
    );
    assert_eq!(whole.len(), actual.len());
    assert!(
        whole
            .iter()
            .zip(&actual)
            .all(|(a, b)| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 2e-5))
    );
}

#[cfg(feature = "ocio-reference")]
#[test]
fn both_sampling_orders_are_compositions_with_independent_ocio_expectations() {
    let (device, queue, renderer) = super::render_context();
    let context = renderer.evaluation();
    let data = fixture();
    let tile = [13, 11];
    for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
        let mut results = Vec::new();
        for physical in [false, true] {
            let expected = scalar(&data, physical, Some(target), 0.9);
            let mut captures = Vec::new();
            for separated in [false, true] {
                let root = chain(
                    &device,
                    &renderer,
                    Arc::new(data.clone()),
                    physical,
                    Some(target),
                    0.9,
                    |root| {
                        if separated {
                            block_readback::checkpoint(context, &queue, root, tile)
                        } else {
                            root
                        }
                    },
                );
                let actual = read(context, &queue, root, tile);
                let error = max_error(&expected, &actual);
                assert!(
                    error < 2e-5,
                    "physical={physical} target={target:?} separated={separated} error={error}"
                );
                captures.push(actual);
            }
            assert!(
                captures[0].iter().zip(&captures[1]).all(|(a, b)| {
                    a[..3]
                        .iter()
                        .zip(&b[..3])
                        .all(|(a, b)| (a - b).abs() < 2e-5)
                }),
                "materialized boundaries preserve target-linear RGB"
            );
            results.push(expected);
        }
        assert!(
            results[0]
                .iter()
                .zip(&results[1])
                .any(|(a, b)| (*a - *b).abs().max_element() > 1e-3),
            "fixture must distinguish noncommuting sampling orders"
        );
    }
}

#[test]
fn display_does_not_hide_invalid_working_pixels_across_a_checkpoint_or_in_composition() {
    use std::sync::atomic::{AtomicBool, Ordering};

    struct WorkingSource {
        plate: Authored,
        allowed: AtomicBool,
    }

    impl Source for WorkingSource {
        fn domain(&self) -> Domain {
            self.plate.domain()
        }

        fn identity(&self) -> Option<RetainedKey> {
            Some(RetainedKey::new("DRT validation plate"))
        }

        fn read(&self, region: Rect) -> Result<Vec<[f32; 4]>, Error> {
            assert!(
                self.allowed.load(Ordering::Relaxed),
                "display bypassed its held GPU input"
            );
            self.plate.read(region)
        }
    }

    let (device, queue, renderer) = super::render_context();
    let tile = [41, 35];
    for separated in [false, true] {
        for body in [
            "return p;",
            "let high = p.rgb * 1e30;\n    return vec4f(high * high, p.w);",
            "return vec4f(p.rgb, -2.0);",
        ] {
            let data = Arc::new(WorkingSource {
                plate: fixture(),
                allowed: AtomicBool::new(true),
            });
            let input = value::pointwise(
                source(data.clone()),
                value::Operation::new(
                    "DRT validation input",
                    body,
                    format!(
                        r#"
fn working_pixel(cell: vec2i, position: vec2f, p: vec4f) -> vec4f {{
    {body}
}}
"#
                    ),
                    "working_pixel",
                    value::Access::Pointwise,
                ),
            )
            .unwrap();
            let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
            let checkpoint = separated.then(|| {
                // Re-importing host pixels would reject the deliberately nonfinite working RGB
                // at source admission. Retain the actual GPU producer result instead.
                let domain = input.domain();
                let request = context
                    .request(
                        input.clone(),
                        Region {
                            bounds: domain.finite().unwrap(),
                            grid: domain.grid,
                        },
                        Tiling { tile },
                    )
                    .unwrap();
                let checkpoint = pollster::block_on(
                    context
                        .materialize(
                            &queue,
                            &context.materializations(),
                            request,
                            ImageFormat::Rgba32Float,
                            ImageBacking::Buffer,
                        )
                        .unwrap(),
                )
                .unwrap();
                let buffer = checkpoint.image.as_buffer().unwrap();
                let pixels = crate::evaluation_gpu::read_rgba32f(&device, &queue, buffer);
                if body.starts_with("let high") {
                    assert!(pixels.iter().all(|p| !p[0].is_finite()));
                }
                data.allowed.store(false, Ordering::Relaxed);
                checkpoint
            });
            let root = renderer.drt.get(OutputTarget::Srgb).apply(input).unwrap();
            let pixels = read(&context, &queue, root, tile);
            drop(checkpoint);
            assert!(pixels.iter().flatten().all(|v| v.is_finite()));
            if body == "return p;" {
                assert!(
                    pixels.iter().all(|p| p[3] >= 0.),
                    "valid input is a control for failure propagation"
                );
                assert!(pixels.iter().any(|p| p[0] > 0.));
            } else {
                assert!(
                    pixels.iter().all(|p| p[3] < 0.),
                    "display clipping must not turn an invalid working value into valid output"
                );
            }
        }
    }
}

#[test]
fn operation_constants_must_fit_their_gpu_representation() {
    let (device, _, _) = super::render_context();
    let camera = source(Arc::new(fixture()));
    assert!(
        interpret(
            &device,
            camera.clone(),
            glam::DMat3::from_diagonal(glam::DVec3::splat(1e100))
        )
        .is_err()
    );
    let graded = pointwise(
        camera,
        Function {
            code: r#"
fn identity(p: vec4f, xy: vec2f) -> vec4f {
    return p;
}
"#
            .into(),
            symbol: "identity",
            bindings: vec![],
        },
    );
    assert!(crate::gaussian::operation::blur(graded.clone(), 1e100).is_err());
    assert!(crate::gaussian::operation::blur(graded, 1e20).is_err());
}
