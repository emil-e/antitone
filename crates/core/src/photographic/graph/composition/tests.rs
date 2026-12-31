use super::*;
use crate::evaluation;
use crate::photographic::stages::interpretation::InspectionView;
#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
use crate::photographic::test_inputs::AuthoredPhotograph;
use crate::project::{Photo, PhotoId, Project};
use crate::recipe_fixture::RecipeFixture;
use glam::{DMat3, DVec3};

#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod reuse;
#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod routing;

fn original_grid_from_light(
    limits: &wgpu::Limits,
    light: Value,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
) -> Result<Value, Error> {
    let image = graded(
        limits,
        Measurements::Original(recipe.neutral.source.developed(light, field.clone())?),
        field,
        recipe,
        Finish::SampleGrid,
    )?;
    film_texture(image, recipe, Finish::SampleGrid)
}

#[cfg(feature = "raw")]
fn physical_view(
    limits: &wgpu::Limits,
    light: Value,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
    frame: FrameRaster,
) -> Result<Value, Error> {
    let finish = Finish::View(frame);
    let light = recipe.neutral.source.developed(light, field.clone())?;
    let image = graded(limits, Measurements::Original(light), field, recipe, finish)?;
    film_texture(image, recipe, finish)
}

#[test]
fn unused_film_controls_do_not_gate_a_calculation() {
    use crate::photographic::stages::{grain::GrainSettings, halation::HalationSettings};

    let grain = GrainSettings {
        enabled: false,
        size: 0.,
        ..Default::default()
    };
    assert!(grain.parameters([8, 8]).unwrap().is_none());
    assert!(
        GrainSettings {
            enabled: true,
            ..grain
        }
        .parameters([8, 8])
        .is_err()
    );

    let halation = HalationSettings {
        enabled: false,
        size: 0.,
        ..Default::default()
    };
    assert!(halation.parameters([8, 8]).unwrap().is_none());
    assert!(
        HalationSettings {
            enabled: true,
            strength: 0.,
            ..halation
        }
        .parameters([8, 8])
        .unwrap()
        .is_none()
    );
    assert!(
        HalationSettings {
            enabled: true,
            ..halation
        }
        .parameters([8, 8])
        .is_err()
    );
}

#[derive(Clone, Debug, PartialEq, Hash)]
struct CameraLight;
impl evaluation::Source for CameraLight {
    fn identity(&self) -> Option<evaluation::RetainedKey> {
        Some(evaluation::RetainedKey::new(self.clone()))
    }

    fn domain(&self) -> Domain {
        Domain {
            bounds: Some(CellRegion::new([0, 0], [3, 1])),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        }
    }

    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
        Ok(vec![[0.25, 0.5, 0.75, 0.]; region.width as usize])
    }
}

fn project(input: crate::processing::InputSettings) -> (Project, PhotoId) {
    let mut project = Project {
        input,
        ..Default::default()
    };
    let id = project
        .add_photo(Photo {
            orientation: Some(Default::default()),
            adjustment_layers: None,
            ..Photo::from_capture("graph-input.dng".into())
        })
        .unwrap();
    (project, id)
}

fn silver_negative() -> crate::processing::InputSettings {
    use crate::processing::{Calibration, Characteristic, NegativeInput, NegativeKind};

    NegativeInput {
        calibration: Calibration { dmin: DVec3::ONE },
        characteristic: Characteristic {
            gamma: 1.,
            toe: 1.,
            shoulder: 0.,
        },
        kind: NegativeKind::BlackAndWhite,
    }
    .into()
}

#[test]
fn a_gamma_question_is_an_independent_intent_evaluated_by_the_same_graph() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let (project, id) = project(silver_negative());
    let captured = Arc::new(fixture_recipe(&project, id));
    let mut question = (*captured).clone();
    let crate::image_recipe::Interpretation::Negative(interpretation) =
        &mut question.neutral.interpretation
    else {
        panic!("expected a negative scan");
    };
    interpretation.characteristic.gamma = 2.;
    assert_eq!(captured.neutral.input().gamma(), 1.);
    let light = evaluation::source(Arc::new(CameraLight));
    let graph =
        |recipe| original_grid_from_light(&device.limits(), light.clone(), None, recipe).unwrap();
    let first = graph(&captured);
    let second = graph(&question);
    assert!(!first.same_definition(&second));
    for (image, gamma) in [(first, 1_f64), (second, 2_f64)] {
        let divisor = crate::photographic::test_inputs::silver_divisor(gamma);
        // The three channels together transmit half the film-base light.
        let expected = (2_f64.powf(1. / gamma) - 1.) / divisor;
        near(&read(&renderer, &queue, image), DVec3::splat(expected));
    }
}

#[test]
fn a_film_baseline_prefix_does_not_admit_or_author_later_layers() {
    use crate::{
        adjustment_layers::AdjustmentLayer,
        grade::{GradeSettings, GradingSnapshot},
    };
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let (mut project, id) = project(silver_negative());
    project.input.film_baseline_mut().unwrap().exposure = 1.;
    let mut recipe = fixture_recipe(&project, id);
    recipe.grade = GradingSnapshot::new(vec![AdjustmentLayer::global(GradeSettings {
        exposure: 2.,
        ..Default::default()
    })])
    .unwrap();
    let light = evaluation::source(Arc::new(CameraLight));
    let roll = measured_baseline(light.clone(), None, &recipe).unwrap();
    let mut constrained = device.limits();
    constrained.max_storage_buffer_binding_size = 16;
    assert!(
        measured_grade(&constrained, light.clone(), None, &recipe).is_err(),
        "the control must expose layer admission"
    );
    // Half transmission gives unit light before normalization. Baseline adds one stop.
    let divisor = crate::photographic::test_inputs::silver_divisor(1.);
    let baseline = DVec3::splat(2. / divisor);
    near(&read(&renderer, &queue, roll.clone()), baseline);
    let graded = measured_grade(&device.limits(), light, None, &recipe).unwrap();
    assert!(
        graded.ancestors().any(|node| roll.same_definition(node)),
        "the baseline retains its identity in the complete stack"
    );
    near(&read(&renderer, &queue, graded), baseline * 4.);
}

fn fixture_recipe(project: &Project, id: PhotoId) -> ImageRecipe {
    fixture_recipe_in(project, id, [0, 0, 3, 1])
}

fn fixture_recipe_in(project: &Project, id: PhotoId, area: [u32; 4]) -> ImageRecipe {
    let mut recipe = project.fixture_recipe(id, area.into()).unwrap();
    let matrix = DMat3::from_diagonal(DVec3::new(1.2, 0.8, 0.4));
    let development = crate::capture::CaptureInfo::synthetic(area, matrix.to_cols_array_2d());
    recipe.neutral.source = crate::source_recipe::SourceRecipe::capture(
        development.into(),
        recipe.neutral.source.correction().cloned(),
    );
    recipe
}

fn recipe() -> ImageRecipe {
    let (project, id) = project(Default::default());
    fixture_recipe(&project, id)
}

fn read(
    renderer: &crate::render_fixture::RenderFixture,
    queue: &crate::gpu::submission::Queue,
    image: Value,
) -> Vec<[f32; 4]> {
    let domain = image.domain();
    let request = renderer
        .evaluation()
        .request(
            image,
            Region {
                bounds: domain.finite().unwrap(),
                grid: domain.grid,
            },
            Tiling { tile: [3, 1] },
        )
        .unwrap();
    let mut pixels = Vec::new();
    renderer
        .evaluation()
        .read(
            queue,
            &request,
            || false,
            |_, block| {
                pixels.extend_from_slice(block);
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
    pixels
}

struct PatternLight(crate::geometry::SourceRegion);

impl evaluation::Source for PatternLight {
    fn domain(&self) -> Domain {
        Domain {
            bounds: Some(crate::geometry::cell_region(self.0).unwrap()),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        }
    }

    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
        Ok((region.y..region.bottom())
            .flat_map(|y| {
                (region.x..region.right()).map(move |x| {
                    if (x / 11 + y / 7) % 2 == 0 {
                        [0.18, 0.06, 0.35, 0.]
                    } else {
                        [1.15, 0.64, 0.14, 0.]
                    }
                })
            })
            .collect())
    }
}

fn near(pixels: &[[f32; 4]], expected: DVec3) {
    assert_eq!(pixels.len(), 3);
    for pixel in pixels {
        let actual = DVec3::new(pixel[0].into(), pixel[1].into(), pixel[2].into());
        assert!(
            (actual - expected).abs().max_element() < 2e-6,
            "{actual:?} != {expected:?}"
        );
    }
}

#[test]
fn camera_light_does_not_require_resources_for_a_later_corrected_prefix() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let (project, id) = project(Default::default());
    let correction = Arc::new(
        crate::flat_field::FlatField::from_nodes(
            [0, 0, 3, 1],
            [2, 2],
            vec![DVec3::new(2., 0.5, 1.25); 4],
        )
        .unwrap(),
    );
    let mut recipe = fixture_recipe(&project, id);
    recipe
        .neutral
        .source
        .set_correction(Some(correction.clone()));
    let light = evaluation::source(Arc::new(CameraLight));
    assert_eq!(
        read(&renderer, &queue, light.clone()),
        vec![[0.25, 0.5, 0.75, 0.]; 3]
    );
    assert!(
        recipe
            .neutral
            .source
            .developed(light.clone(), None)
            .is_err()
    );
    let field = Arc::new(GpuFlatField::new(&device, correction).unwrap());
    let corrected = recipe.neutral.source.developed(light, Some(field)).unwrap();
    near(
        &read(&renderer, &queue, corrected),
        DVec3::new(0.5, 0.25, 0.9375),
    );
}

#[test]
fn a_reduced_proxy_must_still_cover_the_original_source_frame() {
    let (device, _, _) = crate::photographic::test_support::render_context();
    let (project, id) = project(silver_negative());
    let recipe = fixture_recipe_in(&project, id, [11, 17, 64, 48]);
    let source = &recipe.neutral.source;
    let sample = |area| {
        let proxy = ProcessingSource::new_continuous(
            &device,
            &[[0.25, 0.5, 0.75, 0.]; 12],
            source.transforms().unity,
            Some(crate::photographic::camera::SourceGeometry::new(area, [4, 3]).unwrap()),
        )
        .unwrap();
        source.sampled(&proxy, [4, 3], None)
    };
    assert!(sample([11, 17, 64, 48]).is_ok());
    assert!(matches!(sample([12, 17, 64, 48]), Err(Error::Gpu(_))));
    assert!(matches!(sample([11, 17, 63, 48]), Err(Error::Gpu(_))));
}

#[test]
fn a_silver_proxy_needs_no_invertible_colour_basis_but_inspection_does() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let (project, id) = project(silver_negative());
    let mut recipe = fixture_recipe(&project, id);
    let area = [0, 0, 3, 1];
    recipe.neutral.source = crate::source_recipe::SourceRecipe::capture(
        crate::capture::CaptureInfo::synthetic(area, DMat3::ZERO.to_cols_array_2d()).into(),
        recipe.neutral.source.correction().cloned(),
    );
    let proxy = ProcessingSource::new_continuous(
        &device,
        &[[0.25, 0.5, 0.75, 0.]; 3],
        DMat3::ZERO,
        Some(crate::photographic::camera::SourceGeometry::new(area, [3, 1]).unwrap()),
    )
    .unwrap();
    let image = pollster::block_on(photograph(
        &device.limits(),
        recipe.neutral.source.sampled(&proxy, [3, 1], None).unwrap(),
        None,
        &recipe,
        Finish::SampleGrid,
        renderer.looks(),
        Fidelity::AllowOmissions,
    ))
    .unwrap();
    for p in read(&renderer, &queue, image) {
        assert!(p[0] > 0. && p[0] == p[1] && p[1] == p[2], "{p:?}");
    }
    let view = InspectionView::new(DMat3::IDENTITY, 0.).unwrap();
    let light = resident::camera_light(&proxy, resident::raster(&proxy, [3, 1])).unwrap();
    assert!(resident::inspection(light, &proxy, None, view).is_err());
}

#[test]
fn matrix_range_is_required_only_for_paths_that_apply_it_to_camera_light() {
    let (device, _, _) = crate::photographic::test_support::render_context();
    let (mut project, id) = project(crate::processing::InputSettings::negative(
        crate::processing::Calibration { dmin: DVec3::ONE },
    ));
    let light = evaluation::source(Arc::new(CameraLight));

    let correction = |project: &mut Project, gain| {
        let map = Arc::new(
            crate::flat_field::FlatField::from_nodes(
                [0, 0, 3, 1],
                [2, 2],
                vec![DVec3::splat(gain); 4],
            )
            .unwrap(),
        );
        let field = Arc::new(GpuFlatField::new(&device, map.clone()).unwrap());
        *project.input.flat_field_mut().unwrap() = Some(crate::flat_field::FlatFieldSettings::new(
            "reference.dng",
            map,
        ));
        Some(field)
    };

    let recipe = |project: &Project, gain: f64| {
        let mut recipe = project.fixture_recipe(id, [0, 0, 3, 1].into()).unwrap();
        recipe.neutral.source = crate::source_recipe::SourceRecipe::capture(
            crate::capture::CaptureInfo::synthetic(
                [0, 0, 3, 1],
                (DMat3::IDENTITY * gain).to_cols_array_2d(),
            )
            .into(),
            recipe.neutral.source.correction().cloned(),
        );
        recipe
    };
    let large = correction(&mut project, 1e30);
    let scan = recipe(&project, 1e15);
    assert!(
        scan.neutral
            .source
            .developed(light.clone(), large.clone())
            .is_ok()
    );
    assert!(original_unrepaired(light.clone(), large.clone(), &scan).is_ok());
    let view = InspectionView::new(DMat3::IDENTITY, 0.).unwrap();
    assert!(matches!(
        inspection_original(
            light.clone(),
            large.clone(),
            scan.neutral.source.transforms().unity,
            view
        ),
        Err(Error::Gpu(_))
    ));
    assert!(inspection_original(light.clone(), large, DMat3::IDENTITY, view).is_ok());

    // Correction itself still runs in f32, even with no matrix multiplication.
    let excessive = correction(&mut project, 1e37);
    let scan = recipe(&project, 1.);
    assert!(matches!(
        original_unrepaired(light, excessive, &scan),
        Err(Error::Gpu(_))
    ));
}

#[test]
fn an_uncalibrated_negative_has_camera_and_inspection_endpoints_but_no_positive() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let recipe = recipe();
    assert!(!recipe.neutral.input().ready());
    let source = evaluation::source(Arc::new(CameraLight));
    let camera = recipe
        .neutral
        .source
        .developed(source.clone(), None)
        .unwrap();
    near(
        &read(&renderer, &queue, camera),
        DVec3::new(0.25, 0.5, 0.75),
    );
    let inspection = inspection_original(
        source.clone(),
        None,
        recipe.neutral.source.transforms().unity,
        InspectionView::new(DMat3::from_diagonal(DVec3::new(0.5, 1.1, 1.4)), 1.).unwrap(),
    )
    .unwrap();
    // Normalization, camera-to-working conversion, then this viewer's WB/exposure.
    near(
        &read(&renderer, &queue, inspection),
        DVec3::new(0.3, 0.88, 0.84),
    );
    assert!(
        original_unrepaired(source.clone(), None, &recipe).is_err(),
        "positive interpretation needs calibration"
    );
    assert!(
        original_grid_from_light(&device.limits(), source, None, &recipe).is_err(),
        "the complete positive needs calibration"
    );
}

#[test]
fn recorded_digital_exposure_applies_only_to_the_positive() {
    let (_, queue, renderer) = crate::photographic::test_support::render_context();
    let (mut project, id) = project(crate::processing::InputSettings::Digital {});
    let crate::project::Source::Capture(capture) = &mut project.photo_mut(id).unwrap().source;
    capture.starting_ev = Some(1.);
    let recipe = fixture_recipe(&project, id);
    let source = evaluation::source(Arc::new(CameraLight));
    let positive = original_unrepaired(source.clone(), None, &recipe).unwrap();
    let inspection = inspection_original(
        source,
        None,
        recipe.neutral.source.transforms().unity,
        InspectionView::new(DMat3::IDENTITY, 0.).unwrap(),
    )
    .unwrap();
    near(
        &read(&renderer, &queue, positive),
        DVec3::new(0.6, 0.8, 0.6),
    );
    near(
        &read(&renderer, &queue, inspection),
        DVec3::new(0.3, 0.4, 0.3),
    );
}

#[test]
fn scan_correction_is_shared_upstream_of_positive_and_inspection() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let (project, id) = project(silver_negative());
    let correction = Arc::new(
        crate::flat_field::FlatField::from_nodes(
            [0, 0, 3, 1],
            [2, 2],
            vec![DVec3::new(2., 0.5, 1.25); 4],
        )
        .unwrap(),
    );
    let mut recipe = fixture_recipe(&project, id);
    recipe
        .neutral
        .source
        .set_correction(Some(correction.clone()));
    let field = Arc::new(GpuFlatField::new(&device, correction).unwrap());
    let source = evaluation::source(Arc::new(CameraLight));
    let camera = recipe
        .neutral
        .source
        .developed(source.clone(), Some(field.clone()))
        .unwrap();
    let positive = original_unrepaired(source.clone(), Some(field.clone()), &recipe).unwrap();
    let inspection = inspection_original(
        source.clone(),
        Some(field),
        recipe.neutral.source.transforms().unity,
        InspectionView::new(DMat3::IDENTITY, 0.).unwrap(),
    )
    .unwrap();
    near(
        &read(&renderer, &queue, camera.clone()),
        DVec3::new(0.5, 0.25, 0.9375),
    );
    let divisor = crate::photographic::test_inputs::silver_divisor(1.);
    near(
        &read(&renderer, &queue, positive.clone()),
        DVec3::splat((3. / (0.5 + 0.25 + 0.9375) - 1.) / divisor),
    );
    near(
        &read(&renderer, &queue, inspection.clone()),
        DVec3::new(0.6, 0.2, 0.375),
    );
    let grading = Grading::new(
        &device.limits(),
        recipe.baseline,
        recipe.grade.clone(),
        [0, 0, 3, 1].into(),
    )
    .unwrap();
    assert_eq!(
        grading.baseline(positive.clone()).domain(),
        positive.domain()
    );
    #[cfg(all(
        feature = "gpu",
        feature = "raw",
        feature = "project",
        feature = "render"
    ))]
    {
        let frame = crate::frame_raster::FrameRaster::full(recipe.composition).unwrap();
        assert!(
            view_grading(
                &device.limits(),
                &recipe,
                frame,
                positive.domain().grid.coverage
            )
            .is_ok()
        );
    }
    for branch in [positive, inspection] {
        assert!(
            branch.ancestors().any(|node| node.same_definition(&camera)),
            "view choices cannot redefine camera correction"
        );
    }
    assert!(
        original_repaired(source, None, &recipe).is_err(),
        "an accepted correction cannot silently disappear"
    );
}

#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
#[test]
fn native_canvas_builds_an_8k_graph_before_device_admission() {
    let (project, id) = project(crate::processing::InputSettings::Digital {});
    let area = [0, 0, 1600, 900];
    let recipe = fixture_recipe_in(&project, id, area);
    let light = evaluation::source(Arc::new(PatternLight(area.into())));
    let frame = FrameRaster {
        output: [7680, 4320],
        ..FrameRaster::full(recipe.composition).unwrap()
    };
    let view = physical_view(&wgpu::Limits::default(), light, None, &recipe, frame).unwrap();
    assert_eq!(view.domain(), view_domain(frame, 8));
}

#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
#[test]
fn recipe_quality_preserves_the_direct_operations_and_pixels_for_original_and_physical_views() {
    use crate::grade::GradeSettings;
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let (mut project, id) = project(crate::processing::InputSettings::Digital {});
    let source = project.photo_mut(id).unwrap();

    source.adjustment_layers = Some(
        crate::project::AdjustmentLayers::with_global(GradeSettings {
            exposure: 0.1,
            tone: crate::grade::ToneSettings {
                contrast: 1.15,
                ..Default::default()
            },
            saturation: crate::grade::SaturationSettings {
                amount: 0.9,
                ..Default::default()
            },
            ..Default::default()
        })
        .unwrap(),
    );
    project.rendering.grain = crate::photographic::stages::grain::GrainSettings {
        enabled: true,
        size: 0.1,
        image_sigma: 0.1,
        amount: 0.13,
        colour: 0.65,
    };
    project.rendering.halation.enabled = true;
    let recipe = fixture_recipe_in(&project, id, [0, 0, 1000, 800]);
    assert!(
        recipe
            .grain
            .parameters(recipe.composition.crop().size)
            .unwrap()
            .is_some()
    );
    assert!(
        recipe
            .halation
            .parameters(recipe.composition.crop().size)
            .unwrap()
            .is_some()
    );
    let light = evaluation::source(Arc::new(PatternLight([0, 0, 1000, 800].into())));
    let direct = AuthoredPhotograph::from_recipe(&device.limits(), &recipe).unwrap();
    let complete = |recipe: &ImageRecipe, finish| {
        pollster::block_on(photograph(
            &device.limits(),
            Measurements::Original(light.clone()),
            None,
            recipe,
            finish,
            renderer.looks(),
            Fidelity::RequireAll,
        ))
        .unwrap()
    };
    let original = complete(&recipe, Finish::SampleGrid);
    let original_direct = authoring::PhotographTaps::authored(
        light.clone(),
        None,
        &direct,
        direct.source_transform().unwrap().matrix(),
        &direct.definition(),
    )
    .unwrap();
    // Migration consistency with the direct-operation API, not a second photographic oracle.
    assert!(original.same_definition(&original_direct.processed));
    let probe = CellRegion::new([395, 300], [3, 1]);
    let original_pixels = read(&renderer, &queue, window(original, probe).unwrap());
    assert_eq!(
        original_pixels,
        read(
            &renderer,
            &queue,
            window(original_direct.processed, probe).unwrap()
        )
    );
    let mut clean = project.clone();
    clean.rendering.grain.enabled = false;
    clean.rendering.halation.enabled = false;
    let clean = fixture_recipe_in(&clean, id, [0, 0, 1000, 800]);
    let clean = complete(&clean, Finish::SampleGrid);
    let clean_pixels = read(&renderer, &queue, window(clean, probe).unwrap());
    assert!(
        original_pixels
            .iter()
            .zip(clean_pixels)
            .any(|(a, b)| (0..3).any(|channel| (a[channel] - b[channel]).abs() > 1e-4)),
        "control: the fixture must distinguish active texture from a clean plate"
    );

    let mut frame = crate::frame_raster::FrameRaster::full(recipe.composition).unwrap();
    frame.output = [29, 23];
    let view = complete(&recipe, Finish::View(frame));
    let view_direct =
        authoring::PhotographTaps::preview_with_input(light, None, &direct, frame).unwrap();
    assert_eq!(view.domain(), view_domain(frame, 8));
    let originals = Grid::axis_aligned([0.; 2], [1.; 2]);
    assert!(
        view.ancestors().all(|node| {
            let grid = node.domain().grid;
            grid == originals || grid == view.domain().grid
        }),
        "a zoomed-out canvas must not introduce a third grid for film effects"
    );
    assert!(view.same_definition(&view_direct.processed));
    let probe = CellRegion::new([12, 9], [3, 1]);
    assert_eq!(
        read(&renderer, &queue, window(view, probe).unwrap()),
        read(
            &renderer,
            &queue,
            window(view_direct.processed, probe).unwrap()
        )
    );
}

#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
#[test]
fn proxy_and_measurement_omit_repairs_without_stripping_the_captured_intent() {
    use crate::{
        photographic::camera::SourceGeometry,
        repair::{RepairMask, RepairOrigin},
    };
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let (mut project, id) = project(crate::processing::InputSettings::Digital {});
    let source = project.photo_mut(id).unwrap();

    source
        .repairs
        .insert(
            RepairMask::new([16, 16], [2, 2], vec![true; 4]).unwrap(),
            RepairOrigin::Manual,
            [24, 0],
        )
        .unwrap();
    let recipe = fixture_recipe_in(&project, id, [0, 0, 64, 48]);
    let area = recipe.composition.area();
    assert_eq!(recipe.repairs.len(), 1);
    struct DefectiveLight(crate::geometry::SourceRegion);
    impl evaluation::Source for DefectiveLight {
        fn domain(&self) -> Domain {
            PatternLight(self.0).domain()
        }
        fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
            let mut pixels = PatternLight(self.0).read(region)?;
            for y in region.y..region.bottom() {
                for x in region.x..region.right() {
                    if (16..18).contains(&x) && (16..18).contains(&y) {
                        pixels[region.index([x, y])] = [0.; 4];
                    }
                }
            }
            Ok(pixels)
        }
    }
    let light = evaluation::source(Arc::new(DefectiveLight(area)));
    let measured = measured_grade(&device.limits(), light.clone(), None, &recipe).unwrap();
    let unrepaired = original_unrepaired(light.clone(), None, &recipe).unwrap();
    let repaired = original_repaired(light, None, &recipe).unwrap();
    let probe = CellRegion::new([16, 16], [1, 1]);
    let damaged = read(&renderer, &queue, window(unrepaired, probe).unwrap());
    assert_eq!(
        &damaged[0][..3],
        &[0.; 3],
        "the source fixture must contain an actual defect"
    );
    let patch = read(&renderer, &queue, window(repaired, probe).unwrap());
    assert!(
        patch[0][..3].iter().all(|value| value.is_finite())
            && patch[0][..3].iter().any(|value| value.abs() > 1e-3),
        "control: the authored repair must change original working pixels"
    );
    let measured = read(&renderer, &queue, window(measured, probe).unwrap());
    assert_eq!(
        &measured[0][..3],
        &damaged[0][..3],
        "measurements must bypass repairs"
    );

    let matrix = recipe.neutral.source.transforms().unity;
    let camera = ProcessingSource::new_continuous(
        &device,
        &vec![[0.25, 0.5, 0.75, 0.]; 32 * 24],
        matrix,
        Some(SourceGeometry::new([area.x, area.y, area.width, area.height], [32, 24]).unwrap()),
    )
    .unwrap();
    let mut frame = crate::frame_raster::FrameRaster::full(recipe.composition).unwrap();
    frame.output = [32, 24];
    let request = super::super::request::PhotographRequest::Recipe(Arc::new(recipe.clone()));
    let baseline = request.proxy_prefix(&camera, None, frame).unwrap();
    let view = |camera: &ProcessingSource, recipe: &ImageRecipe| {
        pollster::block_on(photograph(
            &device.limits(),
            recipe
                .neutral
                .source
                .sampled(camera, [32, 24], None)
                .unwrap(),
            None,
            recipe,
            Finish::View(frame),
            renderer.looks(),
            Fidelity::AllowOmissions,
        ))
        .unwrap()
    };
    let processed = view(&camera, &recipe);
    assert_eq!(request.recipe().unwrap().repairs, recipe.repairs);
    let pixels = read(
        &renderer,
        &queue,
        window(processed.clone(), CellRegion::new([8, 8], [3, 1])).unwrap(),
    );
    for pixel in pixels {
        let actual = DVec3::from_array([pixel[0].into(), pixel[1].into(), pixel[2].into()]);
        assert!((actual - DVec3::new(0.3, 0.4, 0.3)).abs().max_element() < 2e-6);
    }
    project.photo_mut(id).unwrap().repairs.clear();
    let clean = fixture_recipe_in(&project, id, [0, 0, 64, 48]);
    assert_ne!(recipe, clean);
    let clean_request = super::super::request::PhotographRequest::Recipe(Arc::new(clean));
    let clean = view(&camera, clean_request.recipe().unwrap());
    let clean_prefix = clean_request.proxy_prefix(&camera, None, frame).unwrap();
    assert!(baseline.same_definition(&clean_prefix));
    assert!(processed.same_definition(&clean));
    renderer.evaluation().set_retention_limit(0);
    let scope = renderer.evaluation().materializations();
    let bounds = CellRegion::new([8, 8], [3, 1]);
    let repaired_proxy = reuse::materialize(&renderer, &queue, &scope, processed, bounds);
    let clean_proxy = reuse::materialize(&renderer, &queue, &scope, clean, bounds);
    assert!(Arc::ptr_eq(&repaired_proxy.image, &clean_proxy.image));
    let source_lifetime = Arc::downgrade(&camera.identity);
    drop(camera);
    assert!(
        source_lifetime.upgrade().is_none(),
        "cached keys do not own the uploaded source"
    );

    let changed_camera = ProcessingSource::new_continuous(
        &device,
        &vec![[0.5, 0.25, 0.125, 0.]; 32 * 24],
        matrix,
        Some(SourceGeometry::new([area.x, area.y, area.width, area.height], [32, 24]).unwrap()),
    )
    .unwrap();
    let changed = view(&changed_camera, clean_request.recipe().unwrap());
    let changed = reuse::materialize(&renderer, &queue, &scope, changed, bounds);
    assert!(!Arc::ptr_eq(&repaired_proxy.image, &changed.image));
    for pixel in crate::evaluation_gpu::read_rgba32f(&device, &queue, changed.as_buffer().unwrap())
    {
        let actual = DVec3::from_array([pixel[0].into(), pixel[1].into(), pixel[2].into()]);
        assert!((actual - DVec3::new(0.6, 0.2, 0.05)).abs().max_element() < 2e-6);
    }
}

#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
#[test]
fn display_grid_grading_preserves_the_photographs_mask_extent() {
    use crate::geometry::{Composition, SourcePoint};
    use crate::{
        adjustment_layers::{AdjustmentLayer, AdjustmentLayerCoverage},
        grade::GradeSettings,
    };

    let (device, _queue, _renderer) = crate::photographic::test_support::render_context();
    let (mut project, id) = project(crate::processing::InputSettings::Digital {});
    let mut layer = AdjustmentLayer::global(GradeSettings {
        exposure: 1.,
        ..Default::default()
    });
    layer.mask = AdjustmentLayerCoverage::Radial {
        center: SourcePoint([1.5, 0.5]),
        radii: [1., 1.],
        angle: 0.,
        feather: 0.,
    };
    let mut layers = crate::project::AdjustmentLayers::default();
    layers.add("Radial".into(), layer).unwrap();
    project.photo_mut(id).unwrap().adjustment_layers = Some(layers);
    let recipe = fixture_recipe(&project, id);
    let light = evaluation::source(Arc::new(CameraLight));
    let neutral = original_unrepaired(light, None, &recipe).unwrap();
    let full = crate::frame_raster::FrameRaster::full(recipe.composition).unwrap();
    assert!(
        view_grading(
            &device.limits(),
            &recipe,
            full,
            neutral.domain().grid.coverage
        )
        .is_ok()
    );
    let other_extent = crate::frame_raster::FrameRaster::full(
        Composition::new([1, 0, 1, 1].into(), Default::default(), Default::default()).unwrap(),
    )
    .unwrap();
    assert!(
        view_grading(
            &device.limits(),
            &recipe,
            other_extent,
            neutral.domain().grid.coverage
        )
        .is_err()
    );
}
