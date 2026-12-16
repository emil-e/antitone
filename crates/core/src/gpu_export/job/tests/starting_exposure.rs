use super::*;
use crate::{ocio::CpuRenderer, processing::InputSettings};

use crate::exposure_fixture;

#[test]
fn cold_digital_view_export_and_thumbnail_share_metering_and_the_captured_project_grade() {
    use crate::{
        frame_raster::FrameRaster,
        rendering::preview::{PhotographRequest, ViewKernels, ViewWork, readback::image_pixels},
        scan::CameraPixels,
    };

    let file = exposure_fixture::neutral_dng(1.3);
    let source = DevelopedSource::open(file.path(), None).unwrap();
    let (mut project, id) = fixture(&source);
    project.input = InputSettings::Digital {};

    project.source_mut(id).unwrap().crop = None;
    project.rendering.grain.enabled = false;
    project.rendering.halation.enabled = false;
    project.grade.exposure = -1.;

    let unresolved = project.image_recipe_for_native(id, &source, None).unwrap();
    let prepared =
        crate::photo_preparation::native(None, &Default::default(), &project.input, &source)
            .unwrap();
    let recipe = Arc::new(
        project
            .image_recipe_for_native(id, &source, prepared.reference)
            .unwrap(),
    );
    // Once bound, all consumers must work with pixels alone.
    std::fs::remove_file(file.path()).unwrap();
    let samples = CameraPixels::from_source(&source).unwrap();
    let (device, queue, resources) = super::super::super::tests::context();
    let renderer = graph_renderer(&queue, &resources);
    let target = OutputTarget::Srgb;
    let targets = renderer.targets().unwrap();
    let frame = FrameRaster {
        output: [16, 16],
        ..FrameRaster::full(recipe.composition).unwrap()
    };
    let view = pollster::block_on(ViewWork::new(
        &renderer,
        pollster::block_on(ViewKernels::new(&device)).unwrap(),
        &source,
        &PhotographRequest::Recipe(recipe.clone()),
        frame,
        targets.get(target),
        None,
    ))
    .unwrap();
    let detail = pollster::block_on(view.fill().produce(&queue, || false))
        .unwrap()
        .unwrap()
        .detail
        .display()
        .unwrap();
    assert!(renderer.finish_frame(&detail, &|| false).unwrap());
    let ev = recipe.neutral.starting_exposure().unwrap().ev();
    assert!((ev - 1.3).abs() < 0.07);
    let scene = 6000. / 65535. * ev.exp2() * 0.5;
    let expected = CpuRenderer::new(target)
        .unwrap()
        .render(&[DVec3::splat(scene)])
        .unwrap()[0];
    let check_display = |frame: &crate::rendering::preview::DisplayFrame| {
        let pixels = image_pixels(&device, &queue, frame.texture());
        let [w, h] = frame.size().map(|n| n as usize);
        for (actual, expected) in pixels[w * (h / 2) + w / 2][..3]
            .iter()
            .zip(expected.to_array())
        {
            assert!((actual - expected).abs() < 2e-4, "{actual} vs {expected}");
        }
    };
    check_display(&detail);

    // Later edits must not change the already-bound photograph.
    project.grade.exposure = 1.;
    project.source_mut(id).unwrap().adjustment_layers = Some(
        crate::project::AdjustmentLayers::with_global(crate::grade::GradeSettings {
            exposure: 3.,
            ..Default::default()
        })
        .unwrap(),
    );
    let thumbnail = renderer
        .render_thumbnail(
            pollster::block_on(renderer.camera_thumbnail(&samples, recipe.clone(), target))
                .unwrap(),
            &|| false,
        )
        .unwrap();
    assert!(renderer.finish_frame(&thumbnail, &|| false).unwrap());
    check_display(&thumbnail);

    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("captured.exr");
    let export = || PreparedExport::new(&renderer, Format::Exr(ExrPrecision::Full).plan()).unwrap();
    assert!(matches!(
        export().write(&source, &unresolved, (&output, Overwrite::Refuse), &|| {
            false
        }),
        Err(Error::UnusableSample(
            "Digital source is still awaiting its starting exposure"
        ))
    ));
    assert!(!output.exists());
    export()
        .write(&source, &recipe, (&output, Overwrite::Refuse), &|| false)
        .unwrap();
    let image = exr::prelude::read_first_flat_layer_from_file(output).unwrap();
    assert_eq!(image.layer_data.size.0, 64);
    assert_eq!(image.layer_data.channel_data.list.len(), 3);
    for channel in &image.layer_data.channel_data.list {
        let exr::prelude::FlatSamples::F32(data) = &channel.sample_data else {
            panic!("full precision EXR expected");
        };
        assert!((f64::from(data[32 * 64 + 32]) - scene).abs() < 5e-6);
    }
    assert!(
        project.source(id).unwrap().starting_ev.is_none(),
        "metering does not rewrite accepted settings"
    );
}

#[test]
fn prepared_tiff_and_exr_use_resolved_starting_exposure_without_changing_manual_controls() {
    let exposure = |ev| {
        crate::exposure_reference::ReferenceExposure::Matched(
            crate::exposure_reference::StartingExposure {
                ev,
                samples: 1024,
                spread: 0.,
            },
        )
    };
    use crate::exposure_reference::{ReferenceExposure, UnavailableReference};

    for (repaired, known, expected_ev) in [
        (false, None, 1.3),
        (true, None, 1.3),
        (false, Some(exposure(2.75)), 2.75),
        (
            false,
            Some(ReferenceExposure::Unavailable(
                UnavailableReference::NoUsablePreview,
            )),
            0.,
        ),
    ] {
        let path = if repaired {
            exposure_fixture::neutral_dng_with_defect(1.3)
        } else {
            exposure_fixture::neutral_dng(1.3)
        };
        let (_device, queue, renderer) = super::super::super::tests::context();
        let directory = tempfile::tempdir().unwrap();
        let scene = 6000. / 65535. * 2_f64.powf(expected_ev);
        let reference = CpuRenderer::new(OutputTarget::Srgb)
            .unwrap()
            .render(&[DVec3::splat(scene)])
            .unwrap()[0];
        for format in [
            Format::Tiff(OutputTarget::Srgb),
            Format::Exr(crate::export::ExrPrecision::Full),
        ] {
            let scan = DevelopedSource::open(path.path(), None).unwrap();
            let (mut project, id) = fixture(&scan);
            project.input = InputSettings::Digital {};

            project.source_mut(id).unwrap().crop = None;
            if repaired {
                project
                    .source_mut(id)
                    .unwrap()
                    .repairs
                    .insert(
                        crate::dust_repair::RepairMask::new(
                            [10, 10],
                            [13, 13],
                            vec![true; 13 * 13],
                        )
                        .unwrap(),
                        crate::dust_repair::RepairOrigin::Manual,
                        [31, 31],
                    )
                    .unwrap();
            }
            // A contrasting look must neither affect scene EXR pixels nor allocate a GPU LUT.
            if matches!(format, Format::Exr(_)) {
                use crate::colour_treatments::{Lut3D, LutAsset};

                let lut = Lut3D::new(2, [0.; 3], [1.; 3], vec![[0.; 3]; 8]).unwrap();
                project.rendering.lut = Some(Arc::new(LutAsset::new(
                    "EXR bypass control".into(),
                    Arc::new(lut),
                )));
            }
            let before = project.clone();
            let output = directory.path().join(match format {
                Format::Tiff(_) => "cold.tif",
                Format::Exr(_) => "cold.exr",
            });
            let point = [
                scan.area().x + scan.area().width / 2,
                scan.area().y + scan.area().height / 2,
            ];
            let camera = scan.pixel(point[0], point[1]).unwrap();
            let starting_exposure = crate::photo_preparation::native(
                None,
                &known
                    .clone()
                    .map_or_else(std::sync::OnceLock::new, std::sync::OnceLock::from),
                &project.input,
                &scan,
            )
            .unwrap()
            .reference;
            let recipe = project
                .image_recipe_for_native(id, &scan, starting_exposure)
                .unwrap();
            write(
                &graph_renderer(&queue, &renderer),
                &scan,
                &recipe,
                fixture_render(format, &renderer),
                (&output, Overwrite::Refuse),
                &mut Execution::default(),
                || Ok(()),
            )
            .unwrap();
            assert_eq!(
                scan.pixel(point[0], point[1]).unwrap(),
                camera,
                "export must not change camera light"
            );
            assert_eq!(project, before);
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
            match format {
                Format::Tiff(_) => {
                    let mut decoder =
                        tiff::decoder::Decoder::new(std::fs::File::open(&output).unwrap()).unwrap();
                    assert_eq!(decoder.dimensions().unwrap(), (64, 64));
                    let tiff::decoder::DecodingResult::U16(data) = decoder.read_image().unwrap()
                    else {
                        panic!("RGB16 TIFF expected");
                    };
                    let expected = reference.to_array().map(|v| {
                        (OutputTarget::Srgb.encode(f64::from(v)).unwrap() * 65535.).round() as u16
                    });
                    // Fresh estimates include JPEG quantization; a recorded gain is exact.
                    for point in [[16, 16], [32, 32], [48, 48]] {
                        let offset = (point[0] + point[1] * 64) * 3;
                        for channel in 0..3 {
                            assert!(
                                data[offset + channel].abs_diff(expected[channel])
                                    <= if known.is_some() { 2 } else { 160 },
                                "{} vs {}",
                                data[offset + channel],
                                expected[channel]
                            );
                        }
                    }
                }
                Format::Exr(_) => {
                    assert_eq!(renderer.looks.uploads(), 0);
                    let image = exr::prelude::read_first_flat_layer_from_file(&output).unwrap();
                    assert_eq!(image.layer_data.channel_data.list.len(), 3);
                    for channel in &image.layer_data.channel_data.list {
                        let exr::prelude::FlatSamples::F32(data) = &channel.sample_data else {
                            panic!("full precision EXR expected");
                        };
                        for point in [[16, 16], [32, 32], [48, 48]] {
                            let actual = f64::from(data[point[0] + point[1] * 64]);
                            assert!(
                                (actual / scene - 1.).abs()
                                    < if known.is_some() { 1e-5 } else { 0.03 },
                                "{actual} vs {scene}"
                            );
                        }
                    }
                }
            }
        }
    }
}
