use super::*;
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
    Render::resolve(format.plan(), || {
        Ok::<_, Error>((renderer.looks().as_ref(), renderer.drt.clone()))
    })
    .unwrap()
}
use crate::{
    dust_repair::{RepairMask, RepairOrigin},
    photographic::test_inputs::AuthoredPhotograph,
    project::{Project, Source, SourceId},
    scan::DevelopedSource,
    source::Development,
};
mod cancellation;
#[cfg(feature = "ocio-reference")]
mod corrected_source;
#[cfg(feature = "ocio-reference")]
mod starting_exposure;

fn fixture(scan: &DevelopedSource) -> (Project, SourceId) {
    let a = scan.area();

    let mut project = Project {
        input: crate::processing::InputSettings::Film {
            interpretation: crate::processing::FilmInterpretation::Negative {
                dmin: Some(DVec3::splat(0.8)),
                response: crate::processing::Response::film(),
                gamma: crate::processing::DEFAULT_GAMMA,
                gamma_balance: Default::default(),
            },
            noise_reduction: Default::default(),
            flat_field: None,
            baseline: Default::default(),
            scan_orientation: Default::default(),
        },
        ..Default::default()
    };
    let id = project
        .add_source(Source {
            starting_ev: None,
            id: SourceId(0),
            path: scan.path().to_owned(),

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
            repairs: Default::default(),
            adjustment_layers: Some(crate::project::AdjustmentLayers::with_default_global()),
        })
        .unwrap();
    (project, id)
}

#[test]
fn prepared_export_needs_display_targets_only_for_display_output() {
    use crate::rendering::preview::PreviewRenderer;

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
    let source = DevelopedSource::open(file.path(), None).unwrap();
    let (project, id) = fixture(&source);
    let recipe = project.image_recipe_for_native(id, &source, None).unwrap();
    let plan = Format::Exr(ExrPrecision::Full).plan();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("scene.exr");
    PreparedExport::new(&renderer, plan)
        .unwrap()
        .write(&source, &recipe, (&path, Overwrite::Refuse), &|| false)
        .unwrap();
    exr::prelude::read_first_flat_layer_from_file(&path).unwrap();
}

#[test]
fn captured_display_export_uses_the_same_process_as_preview_but_scene_linear_never_waits_for_it() {
    use crate::colour_treatments::{
        monochrome,
        reproduction::{Reproduction, Selection},
    };
    use crate::photographic::stages::look::applied_luts;
    use futures_util::FutureExt;

    let (_, queue, resources) = super::super::tests::context();
    let renderer = graph_renderer(&queue, &resources);
    let file = crate::raw::fixture::bayer_dng();
    let source = DevelopedSource::open(file.path(), None).unwrap();
    let (mut project, id) = fixture(&source);
    let selection = Selection::BlackAndWhitePrint(monochrome::Paper::default().into());
    project.rendering.reproduction = Some(selection.record());
    let recipe = project.image_recipe_for_native(id, &source, None).unwrap();
    let target = OutputTarget::Srgb;
    let display = || PreparedExport::new(&renderer, Format::Tiff(target).plan()).unwrap();
    let scene = PreparedExport::new(&renderer, Format::Exr(ExrPrecision::Full).plan()).unwrap();
    let pause = crate::background::testing::pause();
    let linear = scene
        .calculation(&source, &recipe)
        .now_or_never()
        .unwrap()
        .unwrap();
    assert!(applied_luts(&linear.definition).is_empty());
    assert!(PreviewRenderer::display_issue(Some(&renderer), &recipe.luts).is_none());
    let mut export = Box::pin(display().calculation(&source, &recipe));
    assert!(export.as_mut().now_or_never().is_none());
    assert!(PreviewRenderer::display_issue(Some(&renderer), &recipe.luts).is_none());
    project.rendering.reproduction = None;
    let plain = project.image_recipe_for_native(id, &source, None).unwrap();
    let unlooked = display()
        .calculation(&source, &plain)
        .now_or_never()
        .unwrap()
        .unwrap();
    assert!(applied_luts(&unlooked.definition).is_empty());
    drop(pause);
    let rendered = pollster::block_on(export).unwrap();
    let preview = renderer
        .display_output(linear.definition, &recipe.luts, target)
        .now_or_never()
        .unwrap()
        .unwrap();
    let resources = applied_luts(&rendered.definition);
    assert_eq!(resources.len(), 1);
    assert!(Arc::ptr_eq(&resources[0], &applied_luts(&preview)[0]));
    assert!(rendered.definition.same_definition(&preview));

    project.rendering.reproduction = Some(Reproduction::ColourPrint {
        negative: None,
        paper: "retired".into(),
    });
    let missing = project.image_recipe_for_native(id, &source, None).unwrap();
    let issue = PreviewRenderer::display_issue(None, &missing.luts).unwrap();
    let failure = pollster::block_on(display().calculation(&source, &missing))
        .err()
        .unwrap();
    assert_eq!(&failure, issue.cause());
    let fallback = pollster::block_on(renderer.display_output(
        renderer.processed_originals(&source, &missing).unwrap(),
        &missing.luts,
        target,
    ))
    .unwrap();
    assert!(fallback.same_definition(&unlooked.definition));
}

#[test]
fn calibrated_neutral_readout_matches_an_ordinary_finite_source_sample() {
    let (device, queue, renderer) = super::super::tests::context();
    let file = crate::raw::fixture::bayer_dng();
    let scan = DevelopedSource::open(file.path(), None).unwrap();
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
        interpretation: crate::processing::FilmInterpretation::Negative { gamma, .. },
        ..
    } = &mut project.input
    {
        *gamma = 0.1;
    }
    project.input.film_baseline_mut().unwrap().exposure = 0.5;
    let mut recipe = project.image_recipe_for_native(id, &scan, None).unwrap();
    recipe.neutral.correction = scan_field.clone();
    let input = recipe.neutral.input;
    let matrix = input.positive_matrix(scan.camera_to_ap1(), None).unwrap();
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
    let actual_local = crate::scan::ImageSource::new(&scan, input, None, scan_field.clone())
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
    let mut local_source = crate::dust_repair::image_source::Source::from_recipe(
        field,
        renderer.evaluation(),
        &queue,
        &scan,
        &recipe,
    )
    .unwrap();
    let local = crate::dust_repair::BaseImage::read(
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
    scan: &Arc<DevelopedSource>,
    recipe: &crate::image_recipe::ImageRecipe,
    device: &wgpu::Device,
    index: usize,
) -> Vec<crate::evaluation::CellRegion> {
    use crate::evaluation::{CellRegion, Domain, Grid, Tiling};
    recipe.neutral.require_source(scan).unwrap();
    let photo = crate::photographic::graph::authoring::PhotographTaps::from_recipe(
        &device.limits(),
        crate::photographic::camera::camera_source(scan).unwrap(),
        None,
        recipe,
    )
    .unwrap();
    let repair = crate::photographic::stages::healing::operation::healing_image(
        &photo.unrepaired,
        &recipe.repairs[index],
    )
    .unwrap();
    let frame = crate::frame_raster::FrameRaster::full(recipe.composition).unwrap();
    let region = CellRegion::new([0, 0], frame.output);
    let root = crate::reconstruction::reconstruct(
        photo.processed.clone(),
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
    let scan = DevelopedSource::open(
        &Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/roll-0.dng"),
        None,
    )
    .unwrap();
    let area = scan.area();
    let (mut project, id) = fixture(&scan);
    let source = project.source_mut(id).unwrap();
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
    let mut recipe = project.image_recipe_for_native(id, &scan, None).unwrap();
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
    let scan = DevelopedSource::open(
        &Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng"),
        None,
    )
    .unwrap();
    let a = scan.area();
    let (mut project, id) = fixture(&scan);
    project
        .source_mut(id)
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
        .source_mut(id)
        .unwrap()
        .repairs
        .insert(
            RepairMask::new([a.x, a.y], [16, 16], bits).unwrap(),
            RepairOrigin::Manual,
            [64, 0],
        )
        .unwrap();
    let recipe = project.image_recipe_for_native(id, &scan, None).unwrap();
    assert_eq!(recipe.repairs.len(), 2);
    assert!(
        crate::repair_source::evaluate(
            &crate::scan::ImageSource::new(&scan, recipe.neutral.input, None, None).unwrap(),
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
    let mut wrong =
        Development::from_developed(&scan, crate::source::DevelopmentWhiteBalance::Unity).unwrap();
    wrong.white_balance[0] *= 2.;
    let mut stale = project.image_recipe_for_native(id, &scan, None).unwrap();
    stale.neutral.binding = wrong.into();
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
    let scan = DevelopedSource::open(
        &Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng"),
        None,
    )
    .unwrap();
    let (mut project, id) = fixture(&scan);
    let composition = project
        .image_recipe_for_native(id, &scan, None)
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
        .source_mut(id)
        .unwrap()
        .repairs
        .insert(
            RepairMask::new(p, [1, 1], vec![true]).unwrap(),
            RepairOrigin::Manual,
            [32, 0],
        )
        .unwrap();
    let recipe = project.image_recipe_for_native(id, &scan, None).unwrap();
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
        let scan = std::sync::Arc::new(
            DevelopedSource::from_raw(
                crate::raw::RawFile::open_uncorrected(file.path()).unwrap(),
                None,
            )
            .unwrap(),
        );
        assert_eq!(scan.dimensions().unwrap(), (64, 64));
        let mut project = Project {
            input: InputSettings::Digital {},
            ..Default::default()
        };
        let id = project
            .add_source(Source {
                starting_ev: None,

                id: SourceId(0),
                path: file.path().into(),

                adjustment_layers: None,
                repairs: Default::default(),
                orientation: Some(Default::default()),
                crop: None,
            })
            .unwrap();
        project
            .source_mut(id)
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
                .source(id)
                .unwrap()
                .grade_snapshot()
                .layers()
                .iter()
                .all(|layer| layer.grade.exposure == 0.)
        );
        let prepared = crate::photo_preparation::native(
            None,
            &std::sync::OnceLock::new(),
            &project.input,
            &scan,
        )
        .unwrap();
        let recipe = project
            .image_recipe_for_native(id, &scan, prepared.reference)
            .unwrap();
        let healed = crate::repair_source::evaluate(
            &crate::scan::ImageSource::new(&scan, InputSettings::Digital {}, None, None).unwrap(),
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
    let scan = DevelopedSource::open(
        &Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng"),
        Some([1.; 4]),
    )
    .unwrap();
    let (mut project, id) = fixture(&scan);
    let source = project.source_mut(id).unwrap();
    source.crop = None;
    source
        .repairs
        .insert(
            RepairMask::new([scan.area().x, scan.area().y], [3, 3], vec![true; 9]).unwrap(),
            RepairOrigin::Manual,
            [32, 0],
        )
        .unwrap();
    let repaired = project.image_recipe_for_native(id, &scan, None).unwrap();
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
    let reader = crate::dust_repair::image_source::Source::from_recipe(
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
        project.source(id).unwrap().repairs.repairs(),
        repaired.repairs.as_slice()
    );
    assert_eq!(renderer.evaluation().retained_bytes(), 0);
}
