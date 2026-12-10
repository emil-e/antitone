use super::*;
use crate::photographic::camera::{ProcessingSource, SourceGeometry};
use crate::photographic::graph::request::PhotographRequest;
use crate::photographic::graph::view_source::SourceRequest;
use crate::recipe_fixture::RecipeFixture;
use crate::rendering::OutputTarget;
use crate::{
    dust_repair::{RepairMask, RepairOrigin},
    processing::{FilmNoiseReduction, InputSettings},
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
fn one_central_effect_addition_reaches_complete_purpose_endpoints_without_changing_prefixes() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let file = crate::raw::fixture::bayer_dng_with_rgb([2949, 11796, 5898]);
    let scan = crate::scan::DevelopedSource::open(file.path(), None).unwrap();
    let mut project = Project {
        input: crate::processing::InputSettings::Digital {},
        ..Default::default()
    };
    project.rendering.grain.enabled = false;
    project.rendering.halation.enabled = false;
    let id = project
        .add_source(Source {
            id: SourceId(0),
            path: file.path().into(),
            starting_ev: Some(0.),
            orientation: Some(Default::default()),
            crop: None,
            repairs: Default::default(),
            adjustment_layers: None,
        })
        .unwrap();
    project.source_mut(id).unwrap().adjustment_layers = Some(
        crate::project::AdjustmentLayers::with_global(
            crate::adjustment_layers::AdjustmentLayerSettings {
                exposure: 1.,
                ..Default::default()
            },
        )
        .unwrap(),
    );
    let recipe = project.image_recipe_for_native(id, &scan, None).unwrap();
    recipe.neutral.require_source(&scan).unwrap();
    let recipe = Arc::new(recipe);
    let capture = PhotographRequest::Recipe(recipe.clone());
    let codes = crate::photographic::camera::camera_source(&scan).unwrap();
    let limits = device.limits();
    let proxy = crate::scan::CameraPixels::from_source(&scan).unwrap();
    let camera = ProcessingSource::new_continuous(
        &device,
        proxy.pixels(),
        proxy.camera_to_ap1(),
        Some(
            SourceGeometry::new(
                [
                    scan.area().x,
                    scan.area().y,
                    scan.area().width,
                    scan.area().height,
                ],
                proxy.dimensions(),
            )
            .unwrap(),
        ),
    )
    .unwrap();
    let mut frame = crate::frame_raster::FrameRaster::full(recipe.composition).unwrap();
    frame.output = proxy.dimensions();
    let thumbnail_camera =
        crate::rendering::preview::view::UploadedCameraProxy::upload(&device, &proxy, scan.area())
            .unwrap();
    let mut view = frame;
    view.output = [32, 24];
    let spatial = SourceRequest::for_frame(view).unwrap();
    let roll = || {
        Grading::baseline_image(
            original_neutral(codes.clone(), None, &recipe)?,
            recipe.baseline,
        )
    };
    let roll_before = roll().unwrap();
    let native = processed_originals(&limits, codes.clone(), None, &recipe).unwrap();
    let corrections = crate::photographic::stages::flat_field::resources::Cache::new(&device);
    let physical = preview(
        &limits,
        &corrections,
        &scan,
        &recipe,
        (view, PreviewQuality::Detail),
    )
    .unwrap();
    let thumbnail = thumbnail(&limits, &camera, None, &recipe, frame).unwrap();
    let navigation = capture
        .proxy_processed(&limits, &camera, None, view)
        .unwrap();
    let resident = capture
        .resident_processed(&device.limits(), &camera, proxy.dimensions(), None)
        .unwrap();
    let target = OutputTarget::Srgb;
    let display = Some(target);
    let authored = crate::photographic::graph::authoring::with_suffix(
        |image| Suffix.compose(image),
        || {
            assert!(roll_before.same_definition(&roll().unwrap()));
            let processed = processed_originals(&limits, codes.clone(), None, &recipe).unwrap();
            vec![
                ("scene export", native.clone(), processed.clone(), None),
                (
                    "display export",
                    native,
                    display_output(
                        processed,
                        &recipe.luts,
                        &renderer.looks,
                        renderer.drt.get(target),
                    )
                    .unwrap(),
                    display,
                ),
                (
                    "working",
                    physical,
                    crate::rendering::preview::view::rendering::photograph(
                        &device,
                        &crate::photographic::stages::flat_field::resources::Cache::new(&device),
                        &scan,
                        &capture,
                        (
                            SourceRequest::for_frame(view).unwrap(),
                            PreviewQuality::Detail,
                        ),
                        renderer.looks(),
                        renderer.drt(target),
                    )
                    .unwrap()
                    .definition,
                    display,
                ),
                (
                    "thumbnail",
                    thumbnail,
                    thumbnail_camera
                        .definition(
                            &device,
                            &corrections,
                            &recipe,
                            renderer.looks(),
                            renderer.drt(target),
                        )
                        .unwrap(),
                    display,
                ),
                (
                    "proxy",
                    navigation,
                    capture
                        .proxy_output(
                            &device.limits(),
                            &camera,
                            None,
                            &spatial,
                            renderer.looks(),
                            renderer.drt(target),
                        )
                        .unwrap(),
                    display,
                ),
                (
                    "resident",
                    resident,
                    capture
                        .resident_output(
                            &device.limits(),
                            &camera,
                            proxy.dimensions(),
                            &corrections,
                            renderer.looks(),
                            renderer.drt(target),
                        )
                        .unwrap(),
                    display,
                ),
            ]
        },
    );
    // This checks routing and placement relative to grading, not the DRT's numerical accuracy.
    // Expected photographic input is the unmodified purpose's output; the added arithmetic is independent.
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
        let expected = evaluation::source(Arc::new(Pixels(baseline.domain(), changed)));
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

struct Alternating(evaluation::CellRegion);

impl evaluation::Source for Alternating {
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
                    let code = 24000. + if x % 2 == 0 { 100. } else { -100. };
                    let stain = if (5..10).contains(&x) && (4..9).contains(&y) {
                        2000.
                    } else {
                        0.
                    };
                    [code + stain, code + stain, code + stain, 0.]
                })
            })
            .collect())
    }
}

#[test]
fn negative_detail_denoises_after_reconstruction_and_export_before_it() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let limits = device.limits();
    let (mut project, id) = project(InputSettings::Digital {});
    let record = project.source_mut(id).unwrap();
    let area = [0, 0, 96, 32];
    record
        .repairs
        .insert(
            RepairMask::new([5, 4], [5, 5], vec![true; 25]).unwrap(),
            RepairOrigin::Manual,
            [48, 0],
        )
        .unwrap();
    let codes = evaluation::source(Arc::new(Alternating(area.try_into().unwrap())));
    let recipe = |project: &Project| {
        let mut recipe = project.fixture_recipe(id, area.into()).unwrap();
        recipe.neutral.binding = crate::source::Development::synthetic(
            crate::photo_acquisition::development_request(&project.input).mode,
            [1.; 4],
            area,
            DMat3::IDENTITY.to_cols_array_2d(),
        )
        .into();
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
            grain_size: 1.,
            luminance: 1.,
            chroma: 0.,
        };
        let mut frame = FrameRaster::full(off.composition).unwrap();
        frame.output = [48, 16];
        let view = |recipe, quality| {
            physical_view(&limits, codes.clone(), None, recipe, (frame, quality)).unwrap()
        };
        let export = |recipe| processed_originals(&limits, codes.clone(), None, recipe).unwrap();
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
            assert!(
                view(&off, PreviewQuality::Detail)
                    .same_definition(&view(&with_film_settings, PreviewQuality::Detail))
            );
            continue;
        };
        *noise_reduction = settings;
        let on = recipe(&project);
        let repaired = original_neutral(codes.clone(), None, &on).unwrap();
        let denoised = denoise::apply(repaired.clone(), settings).unwrap();
        assert!(repaired.same_definition(&original_neutral(codes.clone(), None, &off).unwrap()));
        let sharp_originals = export(&on);
        assert!(
            sharp_originals
                .ancestors()
                .any(|value| value.same_definition(&denoised))
        );
        let noisy = read(&renderer, &queue, export(&off));
        let clean = read(&renderer, &queue, sharp_originals);
        let contrast = |pixels: &[[f32; 4]]| (pixels[53][0] - pixels[54][0]).abs();
        assert!(contrast(&noisy) > 1e-4);
        assert!(contrast(&clean) < 0.5 * contrast(&noisy));

        let reconstructed = reconstruct_for_denoise(repaired, frame).unwrap();
        let view_denoise = denoise::apply(reconstructed, settings).unwrap();
        let sharp_view = view(&on, PreviewQuality::Detail);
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
        let navigation = view(&on, PreviewQuality::Navigation);
        assert!(navigation.same_definition(&view(&off, PreviewQuality::Detail)));
        assert!(!navigation.same_definition(&sharp_view));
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
        grain_size: 4.,
        luminance: 0.65,
        chroma: 0.8,
    };
    *noise_reduction = settings;
    let area = [0, 0, 96, 32];
    let recipe = project.fixture_recipe(id, area.into()).unwrap();
    let codes = evaluation::source(Arc::new(Alternating(area.try_into().unwrap())));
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
        physical_view(
            &device.limits(),
            codes.clone(),
            None,
            recipe,
            (frame, PreviewQuality::Detail),
        )
        .unwrap()
    };
    let repaired = original_neutral(codes.clone(), None, &recipe).unwrap();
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
