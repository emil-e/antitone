use super::*;
use crate::photographic::graph::request::PhotographRequest;
use crate::photographic::graph::view_source::SourceRequest;
use crate::recipe_fixture::RecipeFixture;
use crate::rendering::OutputTarget;
use crate::{
    processing::{FilmNoiseReduction, InputSettings},
    repair::{RepairMask, RepairOrigin},
};

#[derive(Debug, PartialEq)]
struct Suffix;
impl Suffix {
    fn compose(&self, input: Value) -> Result<Value, Error> {
        evaluation::value::pointwise(
            input,
            evaluation::value::Operation::new(
                "purpose routing suffix",
                (),
                "fn pixel(cell:vec2i,position:vec2f,a:vec4f)->vec4f { return vec4f(0.5*a.rgb*a.rgb+vec3f(0.08,-0.04,0.02),a.w); }",
                "pixel",
                evaluation::value::Access::Pointwise,
            ),
        ).map_err(Into::into)
    }
}

struct Pixels(Domain, Vec<[f32; 4]>);
impl evaluation::Source for Pixels {
    fn domain(&self) -> Domain {
        self.0
    }
    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
        let bounds = self.0.finite()?;
        Ok((region.y..region.bottom())
            .flat_map(|y| (region.x..region.right()).map(move |x| self.1[bounds.index([x, y])]))
            .collect())
    }
}

fn pixels(
    renderer: &crate::render_fixture::RenderFixture,
    queue: &crate::gpu::submission::Queue,
    image: Value,
) -> Vec<[f32; 4]> {
    let domain = image.domain();
    let bounds = domain.finite().unwrap();
    let request = renderer
        .evaluation()
        .request(
            image,
            Region {
                bounds,
                grid: domain.grid,
            },
            Tiling { tile: [64, 64] },
        )
        .unwrap();
    let mut pixels = Vec::new();
    renderer
        .evaluation()
        .read(
            queue,
            &request,
            || false,
            |_, values| {
                pixels.extend_from_slice(values);
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
    pixels
}

#[test]
fn graded_native_and_proxy_views_return_ap1_without_display_targets() {
    use crate::{
        flat_field::FlatField,
        geometry::FramePoint,
        rendering::preview::{GpuCaptureProxy, PreviewEndpoint, PreviewRenderer},
    };

    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let failure = Error::Gpu("display unavailable".into());
    let preview = PreviewRenderer::new(
        renderer.evaluation().clone(),
        queue.clone(),
        renderer.looks().clone(),
    )
    .with_target_failure(failure.clone());

    let rgb = [2949, 11796, 5898];
    let file = crate::raw::fixture::bayer_dng_with_as_shot(rgb, [4, 1, 2]);
    let raw = crate::scan::LoadedCapture::open(file.path()).unwrap();
    let transforms = raw.info().transforms;
    let (mut project, id) = project(InputSettings::Digital {});
    let photo = project.photo_mut(id).unwrap();
    photo.source = crate::project::Source::Capture(crate::project::Capture {
        path: file.path().into(),
        starting_ev: Some(0.),
    });
    photo.adjustment_layers = Some(
        crate::project::AdjustmentLayers::with_global(crate::grade::GradeSettings {
            exposure: 1.,
            ..Default::default()
        })
        .unwrap(),
    );
    project.grade.exposure = 2.;
    let recipe = project.image_recipe_for_capture(id, &raw, None).unwrap();
    let frame = FrameRaster::new(
        recipe.composition,
        FramePoint([16., 12.]),
        FramePoint([48., 36.]),
        [16, 12],
    )
    .unwrap();

    // Deliberately different, exactly representable proxy samples exercise signed AP1.
    let samples = crate::scan::CaptureProxy::from_cached(
        [8, 8],
        vec![[-0.25, 0.125, 0.125, 0.]; 64],
        transforms.unity,
    )
    .unwrap();
    let proxy = GpuCaptureProxy::fixture(&device, &queue, &samples, raw.info().area).unwrap();
    let light = [
        DVec3::from_array(rgb.map(f64::from)) / 65535.,
        DVec3::new(-0.25, 0.125, 0.125),
    ];
    let check = |capture: &PhotographRequest, expected: [DVec3; 2]| {
        let images = |endpoint| {
            [
                pollster::block_on(preview.working_image(&raw, capture, frame, endpoint)),
                pollster::block_on(preview.proxy_image(&proxy, capture, frame, endpoint)),
            ]
        };
        for result in images(PreviewEndpoint::Display(OutputTarget::Srgb)) {
            assert!(matches!(result, Err(error) if error == failure));
        }
        for (result, expected) in images(PreviewEndpoint::Graded).into_iter().zip(expected) {
            let image = result.unwrap();
            assert_eq!(image.domain(), view_domain(frame, 8));
            for pixel in pixels(&renderer, &queue, image) {
                let rgb = DVec3::from_array([pixel[0], pixel[1], pixel[2]].map(f64::from));
                assert!(
                    (rgb - expected).abs().max_element() < 5e-5,
                    "{rgb} vs {expected}"
                );
                assert_ne!(pixel[3] as u32 & 8, 0);
            }
        }
    };

    let graded = light.map(|rgb| transforms.as_shot.unwrap() * rgb * 8.);
    assert!(graded[0].max_element() > 1. && graded[1].min_element() < 0.);
    check(&PhotographRequest::Recipe(Arc::new(recipe)), graded);

    let gain = DVec3::new(1.5, 0.75, 1.);
    let field = FlatField::from_nodes(raw.info().area, [2, 2], vec![gain; 4]).unwrap();
    let white = DMat3::from_diagonal(DVec3::new(0.75, 1., 1.25));
    let corrected =
        PhotographRequest::inspection(ProcessingParameters::source_preview(1., white).unwrap())
            .unwrap()
            .with_inspection_correction(Some(Arc::new(field)));
    // The inspection baseline and the manual stop each double the ungraded exposure.
    check(
        &corrected,
        light.map(|rgb| white * (transforms.unity * (rgb * gain)) * 4.),
    );
}

#[test]
fn an_effect_reaches_every_photograph_before_the_lut_without_changing_measurements() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let file = crate::raw::fixture::bayer_dng_with_rgb([2949, 11796, 5898]);
    let scan = crate::scan::LoadedCapture::open(file.path()).unwrap();
    let mut project = Project {
        input: crate::processing::InputSettings::Digital {},
        ..Default::default()
    };
    project.rendering.grain.enabled = false;
    project.rendering.halation.enabled = false;
    // Swapping red and blue does not commute with the channel offsets in Suffix.
    let nodes = (0..8)
        .map(|i| [(i >> 2) as f32, ((i >> 1) & 1) as f32, (i & 1) as f32])
        .collect();
    let swap = crate::colour_treatments::Lut3D::new(2, [0.; 3], [1.; 3], nodes).unwrap();
    let lut = Arc::new(crate::colour_treatments::LutAsset::new(
        "Swap red and blue".into(),
        Arc::new(swap),
    ));
    project.rendering.lut = Some(lut.clone());
    let id = project
        .add_photo(Photo {
            orientation: Some(Default::default()),
            adjustment_layers: None,
            ..Photo::new(crate::project::Source::Capture(crate::project::Capture {
                path: file.path().into(),
                starting_ev: Some(0.),
            }))
        })
        .unwrap();
    project.photo_mut(id).unwrap().adjustment_layers = Some(
        crate::project::AdjustmentLayers::with_global(crate::grade::GradeSettings {
            exposure: 1.,
            ..Default::default()
        })
        .unwrap(),
    );
    let recipe = project.image_recipe_for_capture(id, &scan, None).unwrap();
    recipe.neutral.source.require_capture(&scan).unwrap();
    let recipe = Arc::new(recipe);
    let capture = PhotographRequest::Recipe(recipe.clone());
    let light = crate::photographic::camera::camera_source(&scan).unwrap();
    let limits = device.limits();
    let proxy = crate::photographic::camera::proxy(renderer.evaluation(), &queue, &scan).unwrap();
    let camera = crate::rendering::preview::GpuCaptureProxy::fixture(
        &device,
        &queue,
        &proxy,
        scan.info().area,
    )
    .unwrap();
    let mut frame = crate::frame_raster::FrameRaster::full(recipe.composition).unwrap();
    frame.output = proxy.dimensions();
    let mut view = frame;
    view.output = [32, 24];
    let spatial = SourceRequest::for_frame(view).unwrap();
    let roll = || measured_baseline(light.clone(), None, &recipe);
    let roll_before = roll().unwrap();
    let mut plain = recipe.as_ref().clone();
    plain.treatments = Default::default();
    let baseline = |camera, finish| {
        pollster::block_on(photograph(
            &limits,
            camera,
            None,
            &plain,
            finish,
            renderer.looks(),
            Fidelity::RequireAll,
        ))
        .unwrap()
    };
    let original = baseline(Measurements::Original(light.clone()), Finish::SampleGrid);
    let corrections =
        Arc::new(crate::photographic::stages::flat_field::resources::Cache::new(&device));
    let physical = baseline(Measurements::Original(light.clone()), Finish::View(view));
    let sampled = || {
        recipe
            .neutral
            .source
            .sampled(&camera.source, proxy.dimensions(), None)
            .unwrap()
    };
    let thumbnail = baseline(sampled(), Finish::View(frame));
    let navigation = baseline(sampled(), Finish::View(view));
    let resident = baseline(sampled(), Finish::SampleGrid);
    let target = OutputTarget::Srgb;
    let display = Some(target);
    let output = super::super::preview::Preview {
        limits: &limits,
        corrections: &corrections,
        display: Some((renderer.looks(), renderer.drt(target))),
    };
    let authored = crate::photographic::graph::authoring::with_suffix(
        |image| Suffix.compose(image),
        || {
            assert!(roll_before.same_definition(&roll().unwrap()));
            let scene = pollster::block_on(photograph(
                &limits,
                Measurements::Original(light.clone()),
                None,
                &recipe,
                Finish::SampleGrid,
                renderer.looks(),
                Fidelity::RequireAll,
            ))
            .unwrap();
            vec![
                ("scene export", original.clone(), scene.clone(), None),
                (
                    "display export",
                    original,
                    renderer.drt.get(target).apply(scene).unwrap(),
                    display,
                ),
                (
                    "working",
                    physical,
                    pollster::block_on(output.working(
                        &capture,
                        &scan,
                        &SourceRequest::for_frame(view).unwrap(),
                    ))
                    .unwrap(),
                    display,
                ),
                (
                    "thumbnail",
                    thumbnail,
                    pollster::block_on(output.thumbnail(
                        &recipe,
                        &camera.source,
                        &camera.thumbnail_request().unwrap(),
                    ))
                    .unwrap(),
                    display,
                ),
                (
                    "proxy",
                    navigation,
                    pollster::block_on(output.proxy(&capture, &camera.source, &spatial)).unwrap(),
                    display,
                ),
                (
                    "resident",
                    resident,
                    pollster::block_on(output.resident(
                        &capture,
                        &camera.source,
                        proxy.dimensions(),
                        None,
                    ))
                    .unwrap(),
                    display,
                ),
            ]
        },
    );
    // Check placement between grading and the LUT, not interpolation or DRT accuracy.
    let chain = Some(lut).into();
    for (name, baseline, actual, reference) in authored {
        let before = pixels(&renderer, &queue, baseline.clone());
        let changed = before
            .iter()
            .map(|p| {
                [
                    0.5 * p[0] * p[0] + 0.08,
                    0.5 * p[1] * p[1] - 0.04,
                    0.5 * p[2] * p[2] + 0.02,
                    p[3],
                ]
            })
            .collect();
        let changed = evaluation::source(Arc::new(Pixels(baseline.domain(), changed)));
        let expected = renderer.looks.apply(changed, &chain).unwrap();
        let baseline = renderer.looks.apply(baseline, &chain).unwrap();
        let (expected, plain) = match reference {
            Some(target) => {
                let drt = renderer.drt.get(target);
                (drt.apply(expected).unwrap(), drt.apply(baseline).unwrap())
            }
            None => (expected, baseline),
        };
        let expected = pixels(&renderer, &queue, expected);
        let plain = pixels(&renderer, &queue, plain);
        let actual = pixels(&renderer, &queue, actual);
        assert_eq!(actual.len(), expected.len(), "{name}");
        assert!(
            expected.iter().zip(&plain).any(|(a, b)| a[..3]
                .iter()
                .zip(&b[..3])
                .any(|(a, b)| (a - b).abs() > 1e-3)),
            "{name}: contrasting effect control"
        );
        for (a, b) in actual.iter().zip(&expected) {
            assert!(
                a.iter().zip(b).all(|(a, b)| (a - b).abs() < 3e-5),
                "{name}: {a:?} != {b:?}"
            );
        }
    }
}

struct NoisyLight(evaluation::CellRegion);

impl evaluation::Source for NoisyLight {
    fn identity(&self) -> Option<evaluation::RetainedKey> {
        Some(evaluation::RetainedKey::new((
            "denoise routing fixture",
            self.0,
        )))
    }

    fn domain(&self) -> Domain {
        Domain {
            bounds: Some(self.0),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        }
    }

    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
        Ok((region.y..region.bottom())
            .flat_map(|y| {
                (region.x..region.right()).map(move |x| {
                    let light = 0.365 + 0.0025 * crate::photographic::test_inputs::noise(x, y);
                    let stain = if (5..10).contains(&x) && (4..9).contains(&y) {
                        0.03
                    } else {
                        0.
                    };
                    [light + stain, light + stain, light + stain, 0.]
                })
            })
            .collect())
    }
}

// Neither aperture alone produces this scale's correction.
const INTERPOLATED: FilmNoiseReduction = FilmNoiseReduction {
    scale: 2.17,
    luminance: 0.35,
    chroma: 0.65,
};

fn noisy_negative() -> (Value, ImageRecipe) {
    let area = [0, 0, 320, 128];
    let (mut project, id) = project(InputSettings::negative(crate::processing::Calibration {
        dmin: DVec3::splat(0.8),
    }));
    project.grade.exposure = 0.37;
    let mut recipe = fixture_recipe_in(&project, id, area);
    recipe.denoise = Some(INTERPOLATED);
    let light = evaluation::source(Arc::new(NoisyLight(area.try_into().unwrap())));
    (light, recipe)
}

#[test]
fn measurements_keep_the_photographic_grade_but_skip_denoise_and_film_effects() {
    let (light, mut recipe) = noisy_negative();
    let limits = wgpu::Limits::default();
    recipe.baseline.exposure = 1.;
    recipe.halation.enabled = true;
    recipe.halation.strength = 0.4;
    let baseline = measured_baseline(light.clone(), None, &recipe).unwrap();
    let graded = measured_grade(&limits, light.clone(), None, &recipe).unwrap();
    assert!(!baseline.same_definition(&graded), "active Project grade");

    let finished = original_grid_from_light(&limits, light.clone(), None, &recipe).unwrap();
    recipe.denoise = None;
    let noisy = original_grid_from_light(&limits, light.clone(), None, &recipe).unwrap();
    assert!(!finished.same_definition(&noisy), "active noise reduction");
    assert!(!graded.same_definition(&noisy), "active film effects");
    assert!(noisy.ancestors().any(|node| node.same_definition(&graded)));
    assert!(
        graded
            .ancestors()
            .any(|node| node.same_definition(&baseline))
    );

    // Invalid downstream settings must not gate either measurement.
    recipe.halation.size = 0.;
    assert!(original_grid_from_light(&limits, light.clone(), None, &recipe).is_err());
    assert!(
        graded.same_definition(&measured_grade(&limits, light.clone(), None, &recipe).unwrap())
    );
    assert!(baseline.same_definition(&measured_baseline(light, None, &recipe).unwrap()));
}

fn check_denoise_reuse<const N: usize>(
    renderer: &crate::render_fixture::RenderFixture,
    queue: &crate::gpu::submission::Queue,
    input: Value,
    result: Value,
    render: impl Fn(&str, Value) -> Vec<[f32; N]>,
) {
    let filtered = denoise::apply(input.clone(), INTERPOLATED).unwrap();
    assert!(result.ancestors().any(|v| v.same_definition(&filtered)));

    let context = renderer.evaluation();
    context.set_retention_limit(0);
    let expected = render("disabled", result.clone());
    assert_eq!(context.retained_bytes(), 0);
    assert!(!expected.is_empty() && expected.iter().flatten().all(|v| v.is_finite()));
    let check = |state| {
        let actual = render(state, result.clone());
        assert_eq!(actual.len(), expected.len());
        for (i, (a, b)) in actual.iter().zip(&expected).enumerate() {
            assert_eq!(
                a.map(f32::to_bits),
                b.map(f32::to_bits),
                "{state} pixel {i}"
            );
        }
    };

    context.set_retention_limit(32 << 20);
    check("cold");
    assert!(context.retained_bytes() > 0);
    check("warm");

    // An input hit can remove upstream work, but must not change the
    // arithmetic grouped into the denoise shader.
    context.evict_optional();
    let bounds = input.domain().finite().unwrap();
    let scope = context.materializations();
    let output = input.output(bounds).unwrap();
    drop(reuse::materialize(renderer, queue, &scope, input, bounds));
    let key = output.identity().unwrap();
    assert!(
        scope
            .find_ready::<evaluation::ImageLayout>(key, |layout| layout.region == bounds)
            .is_some()
    );
    check("denoise input cached");
}

#[test]
fn denoised_view_pixels_are_independent_of_cache_state() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let (light, recipe) = noisy_negative();
    let frame = FrameRaster::full(recipe.composition).unwrap();
    let neutral = original_repaired(light.clone(), None, &recipe).unwrap();
    let input = reconstruct_for_denoise(neutral, frame).unwrap();
    let view = physical_view(&device.limits(), light, None, &recipe, frame).unwrap();
    let scope = renderer.evaluation().materializations();
    let bounds = view.domain().finite().unwrap();
    check_denoise_reuse(&renderer, &queue, input, view, |_, view| {
        let image = reuse::materialize(&renderer, &queue, &scope, view, bounds);
        crate::evaluation_gpu::read_rgba32f(&device, &queue, image.as_buffer().unwrap())
    });
}

#[cfg(all(feature = "export", target_os = "macos"))]
#[test]
fn denoised_exr_samples_are_independent_of_cache_state() {
    use crate::export::{FileFormat, FloatPrecision, Overwrite, Plan, RenderTarget};
    use crate::gpu_export::{self, Request};

    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let (light, recipe) = noisy_negative();
    let input = original_repaired(light.clone(), None, &recipe).unwrap();
    let definition = original_grid_from_light(&device.limits(), light, None, &recipe).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let plan = Plan::new(
        RenderTarget::SceneLinearAp0,
        FileFormat::Exr(FloatPrecision::Full),
    )
    .unwrap();
    check_denoise_reuse(&renderer, &queue, input, definition, |state, definition| {
        let path = directory.path().join(format!("{state}.exr"));
        let request = Request {
            definition,
            composition: recipe.composition,
            plan,
        };
        gpu_export::write(
            renderer.evaluation(),
            &queue,
            request,
            &path,
            Overwrite::Refuse,
        )
        .unwrap();
        gpu_export::tests::exr_pixels(&path)
    });
}

#[test]
fn reduced_negative_detail_denoises_after_reconstruction_and_export_before_it() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let limits = device.limits();
    let (mut project, id) = project(InputSettings::Digital {});
    let record = project.photo_mut(id).unwrap();
    let area = [0, 0, 96, 32];
    record
        .repairs
        .insert(
            RepairMask::new([5, 4], [5, 5], vec![true; 25]).unwrap(),
            RepairOrigin::Manual,
            [48, 0],
        )
        .unwrap();
    let light = evaluation::source(Arc::new(NoisyLight(area.try_into().unwrap())));
    let recipe = |project: &Project| {
        let mut recipe = project.fixture_recipe(id, area.into()).unwrap();
        recipe.neutral.source = crate::source_recipe::SourceRecipe::capture(
            crate::capture::CaptureInfo::synthetic(area, DMat3::IDENTITY.to_cols_array_2d()).into(),
            recipe.neutral.source.correction().cloned(),
        );
        recipe
    };
    for input in [
        InputSettings::Digital {},
        InputSettings::negative(crate::processing::Calibration {
            dmin: DVec3::splat(0.8),
        }),
    ] {
        project.input = input;
        if let Some(baseline) = project.input.film_baseline_mut() {
            baseline.exposure = 1.;
        }

        let off = recipe(&project);
        let settings = FilmNoiseReduction {
            scale: 0.5,
            luminance: 1.,
            chroma: 0.,
        };
        let mut frame = FrameRaster::full(off.composition).unwrap();
        frame.output = [48, 16];
        let view = |recipe| physical_view(&limits, light.clone(), None, recipe, frame).unwrap();
        let export =
            |recipe| original_grid_from_light(&limits, light.clone(), None, recipe).unwrap();
        let InputSettings::Film {
            noise_reduction, ..
        } = &mut project.input
        else {
            assert!(off.noise_reduction().is_none());
            let with_film_settings = ImageRecipe {
                denoise: Some(settings),
                ..off.clone()
            };
            assert!(export(&off).same_definition(&export(&with_film_settings)));
            assert!(view(&off).same_definition(&view(&with_film_settings)));
            continue;
        };
        *noise_reduction = settings;
        let on = recipe(&project);
        let repaired = original_repaired(light.clone(), None, &on).unwrap();
        let denoised = denoise::apply(repaired.clone(), settings).unwrap();
        assert!(repaired.same_definition(&original_repaired(light.clone(), None, &off).unwrap()));
        let sharp_originals = export(&on);
        assert!(
            sharp_originals
                .ancestors()
                .any(|value| value.same_definition(&denoised))
        );
        let noisy = read(&renderer, &queue, export(&off));
        let clean = read(&renderer, &queue, sharp_originals);
        let contrast = |pixels: &[[f32; 4]]| {
            // Equal camera codes need not be achromatic in AP1. Measure the
            // luminance this control filters, not one channel's residual colour.
            let y = pixels
                .iter()
                .map(|p| 0.27222872 * p[0] + 0.67408177 * p[1] + 0.05368951 * p[2]);
            let mean = y.clone().sum::<f32>() / pixels.len() as f32;
            (y.map(|v| (v - mean).powi(2)).sum::<f32>() / pixels.len() as f32).sqrt()
        };
        assert!(contrast(&noisy) > 1e-4);
        assert!(contrast(&clean) < 0.5 * contrast(&noisy));

        let reconstructed = reconstruct_for_denoise(repaired, frame).unwrap();
        let view_denoise = denoise::apply(reconstructed, settings).unwrap();
        let sharp_view = view(&on);
        assert!(
            sharp_view
                .ancestors()
                .any(|value| value.same_definition(&view_denoise))
        );
        assert!(
            sharp_view
                .ancestors()
                .all(|value| !value.same_definition(&denoised))
        );
        let reduced = pixels(&renderer, &queue, sharp_view.clone());
        let unfiltered = pixels(&renderer, &queue, view(&off));
        assert!(contrast(&reduced) < 0.5 * contrast(&unfiltered));
        let full = physical_view(
            &limits,
            light.clone(),
            None,
            &on,
            FrameRaster::full(on.composition).unwrap(),
        )
        .unwrap();
        let unity = read(&renderer, &queue, full);
        assert_eq!(unity.len(), clean.len());
        for (preview, original) in unity.iter().zip(&clean) {
            assert!((preview[0] - original[0]).abs() < 1e-6);
        }
        assert!(!view(&off).same_definition(&sharp_view));
    }
}

#[test]
fn magnified_detail_enlarges_the_denoised_source_pixels() {
    use crate::geometry::FramePoint;

    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let limits = device.limits();
    let (project, id) = project(InputSettings::negative(crate::processing::Calibration {
        dmin: DVec3::splat(0.8),
    }));
    let area = [0, 0, 96, 32];
    let light = evaluation::source(Arc::new(NoisyLight(area.try_into().unwrap())));
    let off = project.fixture_recipe(id, area.into()).unwrap();
    let on = ImageRecipe {
        denoise: Some(FilmNoiseReduction {
            luminance: 1.,
            chroma: 1.,
            ..Default::default()
        }),
        ..off.clone()
    };
    let originals = original_grid_from_light(&limits, light.clone(), None, &on).unwrap();
    for side in [32, 16, 12] {
        let frame = FrameRaster::new(
            on.composition,
            FramePoint([48., 12.]),
            FramePoint([56., 20.]),
            [side; 2],
        )
        .unwrap();
        let render = |v| {
            pixels(
                &renderer,
                &queue,
                window(v, CellRegion::new([0; 2], [side; 2])).unwrap(),
            )
        };
        let preview =
            |recipe| render(physical_view(&limits, light.clone(), None, recipe, frame).unwrap());
        // With neutral grading, magnification should agree with enlarging
        // the original-grid export, including fractional pixel footprints.
        let expected = render(reconstruct_neutral(originals.clone(), frame).unwrap());
        let error = |actual: Vec<[f32; 4]>| {
            assert_eq!(actual.len(), expected.len());
            actual
                .iter()
                .zip(&expected)
                .flat_map(|(a, b)| (0..3).map(move |i| (a[i] - b[i]).powi(2)))
                .sum::<f32>()
                .sqrt()
        };
        let untreated = error(preview(&off));
        let residual = error(preview(&on));
        assert!(untreated > 1e-4);
        assert!(
            residual < 0.001 * untreated,
            "{}×: remaining error {}",
            f64::from(side) / 8.,
            residual / untreated
        );
    }
}

#[test]
fn detail_denoise_keeps_its_source_lattice_across_effect_edits_and_integer_pans() {
    use crate::{evaluation::CellRegion, geometry::FramePoint};

    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let (mut project, id) = project(InputSettings::negative(crate::processing::Calibration {
        dmin: DVec3::splat(0.8),
    }));
    let InputSettings::Film {
        noise_reduction, ..
    } = &mut project.input
    else {
        unreachable!();
    };
    let settings = FilmNoiseReduction {
        scale: 2.,
        luminance: 0.65,
        chroma: 0.8,
    };
    *noise_reduction = settings;
    let area = [0, 0, 96, 32];
    let recipe = project.fixture_recipe(id, area.into()).unwrap();
    let light = evaluation::source(Arc::new(NoisyLight(area.try_into().unwrap())));
    let at = |offset: f64| {
        FrameRaster::new(
            recipe.composition,
            FramePoint([offset; 2]),
            FramePoint([32. + offset, 20. + offset]),
            [32, 20],
        )
        .unwrap()
    };
    let view = |recipe, frame| {
        physical_view(&device.limits(), light.clone(), None, recipe, frame).unwrap()
    };
    let repaired = original_repaired(light.clone(), None, &recipe).unwrap();
    let reconstructed = reconstruct_for_denoise(repaired.clone(), at(0.)).unwrap();
    assert_eq!(
        reconstructed.domain().finite().unwrap(),
        CellRegion::new([0; 2], [96, 32])
    );
    let corrected = denoise::apply(reconstructed, settings).unwrap();
    let normal = view(&recipe, at(0.));
    let mut effects = recipe.clone();
    effects.halation.enabled = true;
    effects.grain.enabled = true;
    effects.grain.amount = 0.;
    let with_effects = view(&effects, at(0.));
    assert!(!with_effects.same_definition(&normal));
    assert!(
        with_effects
            .ancestors()
            .any(|v| v.same_definition(&corrected))
    );

    let panned = reconstruct_for_denoise(repaired, at(1.)).unwrap();
    assert_eq!(
        panned.domain().finite().unwrap(),
        CellRegion::new([-1; 2], [96, 32])
    );
    let before = pixels(
        &renderer,
        &queue,
        window(normal, CellRegion::new([1; 2], [30, 18])).unwrap(),
    );
    let after = pixels(
        &renderer,
        &queue,
        window(view(&recipe, at(1.)), CellRegion::new([0; 2], [30, 18])).unwrap(),
    );
    for (a, b) in before.into_iter().zip(after) {
        assert!(a.into_iter().zip(b).all(|(a, b)| (a - b).abs() < 5e-7));
    }
}
