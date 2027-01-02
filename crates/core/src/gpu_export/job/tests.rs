use super::*;
use crate::photographic::stages::look::Looks;
use crate::rendering::preview::PreviewRenderer;

fn graph_renderer(
    queue: &crate::gpu::submission::Queue,
    resources: &crate::render_fixture::RenderFixture,
) -> Arc<PreviewRenderer> {
    PreviewRenderer::new(
        resources.evaluation().clone(),
        queue.clone(),
        resources.looks().clone(),
    )
}

fn fixture_render(format: Format, renderer: &crate::render_fixture::RenderFixture) -> Render<'_> {
    Render::resolve(format.plan(), || Ok::<_, Error>(renderer.drt.as_ref())).unwrap()
}
use crate::{
    photographic::test_inputs::AuthoredPhotograph,
    project::{Photo, PhotoId, Project},
    repair::{RepairMask, RepairOrigin},
    scan::LoadedCapture,
};
mod cancellation;
#[cfg(feature = "ocio-reference")]
mod corrected_source;
#[cfg(feature = "ocio-reference")]
mod starting_exposure;

fn fixture(scan: &LoadedCapture) -> (Project, PhotoId) {
    let a = scan.area();

    let mut project = Project {
        input: crate::processing::InputSettings::negative(crate::processing::Calibration {
            dmin: DVec3::splat(0.8),
        }),
        ..Default::default()
    };
    let id = project
        .add_photo(Photo {
            orientation: Some(Default::default()),
            crop: Some(crate::crop::Crop {
                center: [
                    f64::from(a.x) + f64::from(a.width) / 2.,
                    f64::from(a.y) + f64::from(a.height) / 2.,
                ],
                size: [
                    a.width - if a.width > 128 { 96 } else { 16 },
                    a.height - if a.height > 128 { 96 } else { 16 },
                ],
                angle: 0.13,
            }),
            ..Photo::from_capture(scan.path().to_owned())
        })
        .unwrap();
    (project, id)
}

#[test]
fn prepared_export_needs_display_targets_only_for_display_output() {
    use crate::colour_treatments::{Lut3D, LutAsset};

    let (_, queue, resources) = super::super::tests::context();
    let renderer = PreviewRenderer::new(
        resources.evaluation().clone(),
        queue,
        resources.looks().clone(),
    );
    let failure = Error::Gpu("controlled display initialization failure".into());
    let renderer = renderer.with_target_failure(failure.clone());
    let tiff = Plan::new(
        RenderTarget::Display(OutputTarget::Srgb),
        export::FileFormat::Tiff,
    )
    .unwrap();
    assert_eq!(PreparedExport::new(&renderer, tiff).err(), Some(failure));

    let file = crate::raw::fixture::bayer_dng();
    let source = LoadedCapture::open(file.path()).unwrap();
    let (mut project, id) = fixture(&source);
    let lut = Arc::new(Lut3D::new(2, [0.; 3], [1.; 3], vec![[0.4; 3]; 8]).unwrap());
    project.rendering.grain =
        crate::photographic::stages::grain::GrainPreset::ThirtyFiveMm.settings();
    project.rendering.lut = Some(Arc::new(LutAsset::new("Flat grey".into(), lut.clone())));
    let recipe = project.image_recipe_for_capture(id, &source, None).unwrap();
    let plan = Format::Exr(ExrPrecision::Full).plan();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("scene.exr");
    PreparedExport::new(&renderer, plan)
        .unwrap()
        .write(&source, &recipe, (&path, Overwrite::Refuse), &|| false)
        .unwrap();
    // A constant neutral is unchanged by the AP1 to AP0 basis conversion.
    let grey = lut.apply(DVec3::ZERO).unwrap().x;
    let pixels = super::super::tests::exr_pixels(&path);
    assert!(!pixels.is_empty());
    assert!(
        pixels
            .iter()
            .flatten()
            .all(|v| (f64::from(*v) - grey).abs() < 1e-6)
    );
}

#[test]
fn scene_and_display_exports_share_the_captured_treatments_with_preview() {
    use crate::colour_treatments::{
        Lut3D, LutAsset, monochrome,
        reproduction::{Reproduction, Selection},
    };
    use crate::photographic::stages::look::applied_luts;
    use futures_util::FutureExt;

    let (_, queue, resources) = super::super::tests::context();
    let renderer = graph_renderer(&queue, &resources);
    let file = crate::raw::fixture::bayer_dng();
    let source = LoadedCapture::open(file.path()).unwrap();
    let (mut project, id) = fixture(&source);
    let lut = Arc::new(LutAsset::new(
        "First operation".into(),
        Arc::new(Lut3D::new(2, [0.; 3], [1.; 3], vec![[0.4, 0.3, 0.2]; 8]).unwrap()),
    ));
    project.rendering.lut = Some(lut.clone());
    let selection = Selection::BlackAndWhitePrint(monochrome::Paper::default().into());
    project.rendering.reproduction = Some(selection.record());
    let recipe = project.image_recipe_for_capture(id, &source, None).unwrap();
    let target = OutputTarget::Srgb;
    let display = || PreparedExport::new(&renderer, Format::Tiff(target).plan()).unwrap();
    let scene = || PreparedExport::new(&renderer, Format::Exr(ExrPrecision::Full).plan()).unwrap();
    let pause = crate::background::testing::pause();
    let mut linear = Box::pin(scene().calculation(&source, &recipe));
    let mut export = Box::pin(display().calculation(&source, &recipe));
    assert!(linear.as_mut().now_or_never().is_none());
    assert!(export.as_mut().now_or_never().is_none());
    assert_eq!(resources.looks().uploads(), 0);
    // Drive both exports past the imported LUT to the pending Reproduction.
    assert!(linear.as_mut().now_or_never().is_none());
    assert!(export.as_mut().now_or_never().is_none());
    assert_eq!(resources.looks().uploads(), 1);
    assert!(PreviewRenderer::treatment_issue(Some(&renderer), &recipe.treatments).is_none());

    project.rendering.reproduction = None;
    let lut_only = project.image_recipe_for_capture(id, &source, None).unwrap();
    let without_print = scene()
        .calculation(&source, &lut_only)
        .now_or_never()
        .unwrap()
        .unwrap();
    assert_eq!(applied_luts(&without_print.definition).len(), 1);
    drop(pause);

    let linear = pollster::block_on(linear).unwrap();
    let rendered = pollster::block_on(export).unwrap();
    let print = resources
        .looks()
        .cached_reproduction(selection)
        .unwrap()
        .unwrap();
    let luts = applied_luts(&linear.definition);
    assert_eq!(luts.len(), 2);
    assert_eq!(luts[0].id(), lut.id());
    assert!(Arc::ptr_eq(&luts[1], &print));
    let drt = renderer.targets().unwrap().get(target);
    assert!(
        drt.apply(linear.definition)
            .unwrap()
            .same_definition(&rendered.definition)
    );
    // With no film effects, the original-grid grade is the input to both
    // the diagnostic preview and the export's colour treatments.
    let graded = renderer.graded_positive(&source, &recipe).unwrap();
    let preview = renderer
        .preview_scene(graded.clone(), &recipe.treatments)
        .now_or_never()
        .unwrap()
        .unwrap();
    assert!(Arc::ptr_eq(&luts[1], &applied_luts(&preview)[1]));
    assert!(
        rendered
            .definition
            .same_definition(&drt.apply(preview).unwrap())
    );

    project.rendering.reproduction = Some(Reproduction::ColourPrint {
        negative: None,
        paper: "retired".into(),
    });
    let missing = project.image_recipe_for_capture(id, &source, None).unwrap();
    let issue = PreviewRenderer::treatment_issue(None, &missing.treatments).unwrap();
    for plan in [scene(), display()] {
        let failure = pollster::block_on(plan.calculation(&source, &missing))
            .err()
            .unwrap();
        assert_eq!(&failure, issue.cause());
    }
    let fallback = pollster::block_on(renderer.preview_scene(graded, &missing.treatments)).unwrap();
    assert!(fallback.same_definition(&without_print.definition));
}

#[test]
fn calibrated_neutral_readout_matches_an_ordinary_finite_source_sample() {
    let (device, queue, renderer) = super::super::tests::context();
    let file = crate::raw::fixture::bayer_dng();
    let scan = LoadedCapture::open(file.path()).unwrap();
    let area = scan.area();
    let scan_field = Some(Arc::new(
        crate::flat_field::FlatField::from_nodes(
            [area.x, area.y, area.width, area.height],
            [2, 2],
            vec![DVec3::splat(0.065535); 4],
        )
        .unwrap(),
    ));
    let (mut project, id) = fixture(&scan);
    project.input = InputSettings::negative(crate::processing::Calibration {
        dmin: DVec3::splat(0.7),
    });
    if let InputSettings::Film {
        interpretation:
            crate::processing::FilmInterpretation::Negative {
                characteristic: crate::processing::Characteristic { gamma, .. },
                ..
            },
        ..
    } = &mut project.input
    {
        *gamma = 0.1;
    }
    project.input.film_baseline_mut().unwrap().exposure = 0.5;
    let mut recipe = project.image_recipe_for_capture(id, &scan, None).unwrap();
    recipe.neutral.source.set_correction(scan_field.clone());
    let input = recipe.neutral.input();
    let matrix = input.camera_matrix(&scan.info().transforms, None).unwrap();
    assert!(
        AuthoredPhotograph::new(
            &device.limits(),
            input,
            FilmBaseline::default(),
            recipe.grade.clone(),
            matrix,
            area
        )
        .is_ok(),
        "valid photographic controls must not require a parameter-wide neutral range proof"
    );
    let actual_local = crate::scan::ImageSource::from_recipe(
        &scan,
        &recipe.neutral,
        renderer.evaluation(),
        &queue,
    )
    .unwrap()
    .sample([area.x + 16, area.y + 16])
    .unwrap();
    assert!(
        actual_local.as_vec3().is_finite(),
        "this local sample exercises ordinary HDR, not arithmetic saturation"
    );

    let field = scan_field.clone().map(|map| {
        Arc::new(crate::photographic::stages::flat_field::GpuFlatField::new(&device, map).unwrap())
    });
    let mut local_source = crate::repair::image_source::Source::from_recipe(
        field,
        renderer.evaluation(),
        &queue,
        &scan,
        &recipe,
    )
    .unwrap();
    let local = crate::repair::BaseImage::read(
        &mut local_source,
        crate::geometry::SourceRegion::from([area.x + 16, area.y + 16, 1, 1]),
        None,
        &|| false,
    )
    .unwrap()
    .unwrap();
    for channel in 0..3 {
        assert!((f64::from(local[0][channel]) / actual_local[channel] - 1.).abs() < 2e-5);
    }
}

fn repair_demand(
    scan: &Arc<LoadedCapture>,
    recipe: &crate::image_recipe::ImageRecipe,
    device: &wgpu::Device,
    index: usize,
) -> Vec<crate::evaluation::CellRegion> {
    use crate::evaluation::{CellRegion, Domain, Grid, Tiling};
    use crate::photographic::graph::composition::{
        Fidelity, Finish, Measurements, original_positive, photograph,
    };
    let light = recipe.neutral.source.original(scan, None).unwrap();
    let unrepaired = original_positive(light.clone(), None, recipe).unwrap();
    let scene = pollster::block_on(photograph(
        &device.limits(),
        Measurements::Original(light),
        None,
        recipe,
        Finish::SampleGrid,
        &crate::photographic::stages::look::Looks::new(device),
        Fidelity::RequireAll,
    ))
    .unwrap();
    let repair = crate::photographic::stages::healing::operation::healing_image(
        &unrepaired,
        &recipe.repairs[index],
    )
    .unwrap();
    let frame = crate::frame_raster::FrameRaster::full(recipe.composition).unwrap();
    let region = CellRegion::new([0, 0], frame.output);
    let root = crate::reconstruction::reconstruct(
        scene,
        Domain {
            bounds: Some(region),
            grid: Grid::from(frame),
        },
    )
    .unwrap();
    root.regions_for(&repair, region, Tiling { tile: [512, 128] })
        .unwrap()
}

#[test]
fn film_mtf_requests_a_failed_repair_outside_the_crop() {
    let (device, _, _) = super::super::tests::context();
    let scan = LoadedCapture::open(
        &Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/roll-0.dng"),
    )
    .unwrap();
    let area = scan.area();
    let (mut project, id) = fixture(&scan);
    let source = project.photo_mut(id).unwrap();
    source
        .repairs
        .insert(
            RepairMask::new([area.x, area.y], [16, 16], vec![true; 256]).unwrap(),
            RepairOrigin::Manual,
            [30, 0],
        )
        .unwrap();
    source.crop = Some(crate::crop::Crop {
        center: [f64::from(area.x) + 25., f64::from(area.y) + 32.],
        size: [32, 32],
        angle: 0.,
    });
    let mut recipe = project.image_recipe_for_capture(id, &scan, None).unwrap();
    assert!(repair_demand(&scan, &recipe, &device, 0).is_empty());
    use crate::photographic::stages::grain::{GrainSettings, MAX_SIZE};
    recipe.grain = GrainSettings {
        enabled: true,
        amount: 0.,
        size: MAX_SIZE,
        image_sigma: MAX_SIZE,
        ..Default::default()
    };
    assert!(!repair_demand(&scan, &recipe, &device, 0).is_empty());
}

#[test]
fn immutable_worker_job_resolves_cold_repairs_skips_irrelevant_failures_and_honours_stops() {
    let (device, queue, renderer) = super::super::tests::context();
    let scan = LoadedCapture::open(
        &Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng"),
    )
    .unwrap();
    let a = scan.area();
    let (mut project, id) = fixture(&scan);
    project
        .photo_mut(id)
        .unwrap()
        .repairs
        .insert(
            RepairMask::new(
                [a.x + a.width / 2, a.y + a.height / 2],
                [3, 3],
                vec![true; 9],
            )
            .unwrap(),
            RepairOrigin::Manual,
            [-32, 0],
        )
        .unwrap();
    let bits = vec![true; 16 * 16];
    project
        .photo_mut(id)
        .unwrap()
        .repairs
        .insert(
            RepairMask::new([a.x, a.y], [16, 16], bits).unwrap(),
            RepairOrigin::Manual,
            [64, 0],
        )
        .unwrap();
    let recipe = project.image_recipe_for_capture(id, &scan, None).unwrap();
    assert_eq!(recipe.repairs.len(), 2);
    assert!(
        crate::repair_source::evaluate(
            &crate::scan::ImageSource::from_recipe(
                &scan,
                &recipe.neutral,
                renderer.evaluation(),
                &queue
            )
            .unwrap(),
            &recipe.repairs[1]
        )
        .is_err(),
        "an irrelevant source-edge repair would actually fail if prepared"
    );
    assert!(
        !repair_demand(&scan, &recipe, &device, 0).is_empty(),
        "the common graph requires the cropped-in repair"
    );
    assert!(
        repair_demand(&scan, &recipe, &device, 1).is_empty(),
        "the common graph omits the invalid cropped-out repair"
    );
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("result.tif");
    let before = project.clone();
    {
        let (result, pixels) = crate::export_timing::pixels::capture(|| {
            write(
                &graph_renderer(&queue, &renderer),
                &scan,
                &recipe,
                fixture_render(Format::Tiff(OutputTarget::Srgb), &renderer),
                (&path, Overwrite::Refuse),
                &mut Execution::default(),
                || Ok(()),
            )
        });
        result.unwrap();
        let codes = pixels.unwrap().codes;
        assert!(
            codes.iter().any(|pixel| pixel != &codes[0]),
            "cold repaired fixture must retain rendered variation"
        );
        assert_eq!(project, before);
    }
    std::fs::write(&path, b"keep existing output").unwrap();
    {
        let stopped = || true;
        assert!(matches!(
            write(
                &graph_renderer(&queue, &renderer),
                &scan,
                &recipe,
                fixture_render(Format::Tiff(OutputTarget::Srgb), &renderer),
                (&path, Overwrite::Confirmed),
                &mut Execution {
                    cancelled: &stopped
                },
                || Ok(())
            ),
            Err(Error::Cancelled)
        ));
        assert_eq!(std::fs::read(&path).unwrap(), b"keep existing output");
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }
    let mut wrong = scan.info();
    wrong.transforms.unity.x_axis *= 2.;
    let mut stale = project.image_recipe_for_capture(id, &scan, None).unwrap();
    let correction = stale.neutral.source.correction().cloned();
    stale.neutral.source = crate::source_recipe::SourceRecipe::from_key(
        &crate::capture::CaptureKey::from_file(scan.file().clone(), wrong).into(),
    );
    stale.neutral.source.set_correction(correction);
    assert!(
        write(
            &graph_renderer(&queue, &renderer),
            &scan,
            &stale,
            fixture_render(Format::Tiff(OutputTarget::Srgb), &renderer),
            (&path, Overwrite::Confirmed),
            &mut Execution::default(),
            || Ok(())
        )
        .is_err()
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"keep existing output");
}

#[test]
fn cold_frame_edge_repairs_use_the_common_engine_for_tiff_and_exr() {
    let scan = LoadedCapture::open(
        &Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng"),
    )
    .unwrap();
    let (mut project, id) = fixture(&scan);
    let composition = project
        .image_recipe_for_capture(id, &scan, None)
        .unwrap()
        .composition;
    let p = composition
        .frame_to_source(crate::geometry::FramePoint([
            0.,
            f64::from(composition.size()[1]) / 2.,
        ]))
        .0
        .map(|v| v.floor() as u32);
    project
        .photo_mut(id)
        .unwrap()
        .repairs
        .insert(
            RepairMask::new(p, [1, 1], vec![true]).unwrap(),
            RepairOrigin::Manual,
            [32, 0],
        )
        .unwrap();
    let recipe = project.image_recipe_for_capture(id, &scan, None).unwrap();
    let (device, queue, renderer) = super::super::tests::context();
    assert!(
        !repair_demand(&scan, &recipe, &device, 0).is_empty(),
        "a cell at the crop edge contributes real area"
    );
    let before = project.clone();
    let directory = tempfile::tempdir().unwrap();
    for (name, format) in [
        ("edge.tif", Format::Tiff(OutputTarget::Srgb)),
        ("edge.exr", Format::Exr(ExrPrecision::Full)),
    ] {
        write(
            &graph_renderer(&queue, &renderer),
            &scan,
            &recipe,
            fixture_render(format, &renderer),
            (&directory.path().join(name), Overwrite::Refuse),
            &mut Execution::default(),
            || Ok(()),
        )
        .unwrap();
        assert!(directory.path().join(name).is_file());
    }
    assert_eq!(project, before);
}

#[cfg(feature = "dng-sdk")]
#[test]
fn scene_export_preserves_signed_camera_light_at_the_original_dng_crop_origin() {
    // All channels carry the same stored ramp. Raising black by 512 codes places
    // it below zero; a single marker is 512 codes above nominal white.
    let file = crate::dng_fixture::Fixture {
        linear_rgb: true,
        ramp: true,
        signal: [0; 3],
        marker: Some((24, 32, 5184)),
        extra: vec![
            (50714, 4, 576_u32.to_le_bytes().repeat(3)),
            (50717, 4, 4672_u32.to_le_bytes().repeat(3)),
        ],
        ..Default::default()
    }
    .write();
    let source = LoadedCapture::open(file.path()).unwrap();
    assert_eq!(source.info().area, [3, 5, 48, 46]);
    let (mut project, id) = fixture(&source);
    project.input = InputSettings::Digital {};
    project.photo_mut(id).unwrap().crop = None;
    let recipe = project
        .image_recipe_for_capture(
            id,
            &source,
            Some(crate::exposure_reference::ReferenceExposure::Recorded(0.)),
        )
        .unwrap();
    let (_, queue, resources) = super::super::tests::context();
    let renderer = graph_renderer(&queue, &resources);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("signed.exr");
    PreparedExport::new(&renderer, Format::Exr(ExrPrecision::Full).plan())
        .unwrap()
        .write(&source, &recipe, (&path, Overwrite::Refuse), &|| false)
        .unwrap();

    let pixels = super::super::tests::exr_pixels(&path);
    assert_eq!(pixels.len(), 48 * 46);
    let to_ap0 = crate::color::ap1_to_ap0() * source.info().transforms.as_shot.unwrap();
    for (index, actual) in pixels.into_iter().enumerate() {
        // The default crop starts at (3,5) relative to active origin (6,4).
        let x = index % 48 + 9;
        let y = index / 48 + 9;
        let signal = if (x, y) == (24, 32) {
            4608.
        } else {
            (4 * x + 2 * y) as f64 - 512.
        };
        let expected = to_ap0 * DVec3::splat(signal / 4096.);
        let actual = DVec3::from_array(actual.map(f64::from));
        assert!(
            (actual - expected).abs().max_element() < 2e-6,
            "stored ({x},{y}): {actual} vs {expected}"
        );
    }
}

#[test]
fn digital_source_scale_reaches_neutral_repairs_and_scene_linear_exports_at_zero_ev() {
    let (device, queue) = pollster::block_on(async {
        let adapter = crate::gpu::instance()
            .request_adapter(&Default::default())
            .await
            .unwrap();
        crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap()
    });
    let context = evaluation::Context::new(&device, Default::default());
    let directory = tempfile::tempdir().unwrap();
    for (rgb, expected) in [
        ([2949, 11796, 5898], 0.18_f32),
        ([5898, 23592, 11796], 0.36_f32),
    ] {
        let file = crate::raw::fixture::bayer_dng_with_as_shot(rgb, [4, 1, 2]);
        let scan = LoadedCapture::open(file.path()).unwrap();
        assert_eq!(scan.info().area, [0, 0, 64, 64]);
        let mut project = Project {
            input: InputSettings::Digital {},
            ..Default::default()
        };
        let id = project
            .add_photo(Photo {
                adjustment_layers: None,
                orientation: Some(Default::default()),
                ..Photo::from_capture(file.path().into())
            })
            .unwrap();
        project
            .photo_mut(id)
            .unwrap()
            .repairs
            .insert(
                RepairMask::new([31, 31], [3, 3], vec![true; 9]).unwrap(),
                RepairOrigin::Manual,
                [-16, 0],
            )
            .unwrap();
        assert_eq!(project.input.film_baseline().exposure, 0.);
        assert!(
            project
                .photo(id)
                .unwrap()
                .grade_snapshot()
                .layers()
                .iter()
                .all(|layer| layer.grade.exposure == 0.)
        );
        let reference = crate::photo_acquisition::digital_reference(&scan, &context, &queue);
        let recipe = project
            .image_recipe_for_capture(id, &scan, Some(reference))
            .unwrap();
        let healed = crate::repair_source::evaluate(
            &crate::scan::ImageSource::from_recipe(&scan, &recipe.neutral, &context, &queue)
                .unwrap(),
            &recipe.repairs[0],
        )
        .unwrap();
        assert_eq!(healed.pixels().count(), 9);
        for (_, pixel) in healed.pixels() {
            for channel in pixel {
                assert!((channel - expected).abs() < 5e-5, "{pixel:?}");
            }
        }
        let path = directory.path().join(format!("{expected}.exr"));
        write(
            &PreviewRenderer::new(
                context.clone(),
                queue.clone(),
                Arc::new(Looks::new(&device)),
            ),
            &scan,
            &recipe,
            Render::resolve::<Error>(Format::Exr(ExrPrecision::Full).plan(), || {
                panic!("scene rendering must not acquire display resources")
            })
            .unwrap(),
            (&path, Overwrite::Refuse),
            &mut Execution::default(),
            || Ok(()),
        )
        .unwrap();
        let image = exr::prelude::read_first_flat_layer_from_file(&path).unwrap();
        assert_eq!(image.layer_data.channel_data.list.len(), 3);
        for channel in &image.layer_data.channel_data.list {
            let exr::prelude::FlatSamples::F32(values) = &channel.sample_data else {
                panic!("full precision EXR expected")
            };
            for point in [[16, 16], [32, 32], [48, 48]] {
                let value = values[point[0] + point[1] * 64];
                assert!((value - expected).abs() < 5e-5, "{value} vs {expected}");
            }
        }
    }
}

#[test]
fn cold_exports_with_a_failed_heal_match_unrepaired_tiff_and_exr_pixels() {
    let scan = LoadedCapture::open(
        &Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng"),
    )
    .unwrap();
    let (mut project, id) = fixture(&scan);
    let source = project.photo_mut(id).unwrap();
    source.crop = None;
    source
        .repairs
        .insert(
            RepairMask::new([scan.area().x, scan.area().y], [3, 3], vec![true; 9]).unwrap(),
            RepairOrigin::Manual,
            [32, 0],
        )
        .unwrap();
    let repaired = project.image_recipe_for_capture(id, &scan, None).unwrap();
    let mut original = repaired.clone();
    original.repairs.clear();
    let (device, queue, _) = crate::gpu_export::tests::context();
    let renderer = pollster::block_on(crate::render_fixture::RenderFixture::new_with_cache_policy(
        &device,
        &queue,
        crate::evaluation::CachePolicy { generated_bytes: 0 },
    ))
    .unwrap();
    let directory = tempfile::tempdir().unwrap();
    for (name, format) in [
        ("srgb.tif", Format::Tiff(OutputTarget::Srgb)),
        ("p3.tif", Format::Tiff(OutputTarget::DisplayP3)),
        ("scene.exr", Format::Exr(ExrPrecision::Full)),
    ] {
        let expected = directory.path().join(format!("original-{name}"));
        let actual = directory.path().join(format!("failed-{name}"));
        for (path, recipe) in [(&expected, &original), (&actual, &repaired)] {
            write(
                &graph_renderer(&queue, &renderer),
                &scan,
                recipe,
                fixture_render(format, &renderer),
                (path, Overwrite::Refuse),
                &mut Execution::default(),
                || Ok(()),
            )
            .unwrap();
        }
        match format {
            Format::Tiff(_) => {
                let decode = |path: &Path| {
                    let mut decoder =
                        tiff::decoder::Decoder::new(std::fs::File::open(path).unwrap()).unwrap();
                    assert_eq!(
                        decoder.dimensions().unwrap(),
                        (scan.area().width, scan.area().height)
                    );
                    let tiff::decoder::DecodingResult::U16(pixels) = decoder.read_image().unwrap()
                    else {
                        panic!("expected RGB16 TIFF");
                    };
                    pixels
                };
                assert_eq!(decode(&actual), decode(&expected), "{name}");
            }
            Format::Exr(_) => {
                let decode = |path: &Path| {
                    let image = exr::prelude::read_first_flat_layer_from_file(path).unwrap();
                    assert_eq!(image.layer_data.channel_data.list.len(), 3);
                    image
                        .layer_data
                        .channel_data
                        .list
                        .into_iter()
                        .map(|channel| {
                            let exr::prelude::FlatSamples::F32(pixels) = channel.sample_data else {
                                panic!("expected float32 EXR");
                            };
                            pixels
                        })
                        .collect::<Vec<_>>()
                };
                assert_eq!(decode(&actual), decode(&expected));
            }
        }
    }
    let field = None.map(|map| {
        Arc::new(crate::photographic::stages::flat_field::GpuFlatField::new(&device, map).unwrap())
    });
    let reader = crate::repair::image_source::Source::from_recipe(
        field,
        renderer.evaluation(),
        &queue,
        &scan,
        &repaired,
    )
    .unwrap();
    assert_eq!(
        reader
            .repair_succeeded(&repaired.repairs[0], &|| false)
            .unwrap(),
        Some(false),
        "the export fixture must actually fail healing"
    );
    assert_eq!(
        project.photo(id).unwrap().repairs.repairs(),
        repaired.repairs.as_slice()
    );
    assert_eq!(renderer.evaluation().retained_bytes(), 0);
}
