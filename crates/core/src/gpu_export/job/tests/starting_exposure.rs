use super::*;
use crate::{ocio::CpuRenderer, processing::InputSettings};

use crate::exposure_fixture;

#[test]
fn cold_digital_view_export_and_thumbnail_share_metering_and_the_captured_project_grade() {
    use crate::{
        frame_raster::FrameRaster,
        rendering::preview::{GpuCaptureProxy, PhotographRequest, readback::image_pixels},
    };

    let file = exposure_fixture::neutral_dng(1.3);
    let source = LoadedCapture::open(file.path()).unwrap();
    let (mut project, id) = fixture(&source);
    project.input = InputSettings::Digital {};

    project.photo_mut(id).unwrap().crop = None;
    project.rendering.grain.enabled = false;
    project.rendering.halation.enabled = false;
    project.grade.exposure = -1.;

    let unresolved = project.image_recipe_for_capture(id, &source, None).unwrap();
    let (device, queue, resources) = super::super::super::tests::context();
    let reference =
        crate::photo_acquisition::digital_reference(&source, resources.evaluation(), &queue);
    let recipe = Arc::new(
        project
            .image_recipe_for_capture(id, &source, Some(reference))
            .unwrap(),
    );
    // Once bound, all consumers must work from the capture without reopening the RAW.
    std::fs::remove_file(file.path()).unwrap();
    let samples =
        crate::photographic::camera::proxy(resources.evaluation(), &queue, &source).unwrap();
    let renderer = graph_renderer(&queue, &resources);
    let target = OutputTarget::Srgb;

    let frame = FrameRaster {
        output: [16, 16],
        ..FrameRaster::full(recipe.composition).unwrap()
    };
    let view = pollster::block_on(renderer.working_view(
        &source,
        &PhotographRequest::Recipe(recipe.clone()),
        frame,
        target,
        frame.output,
    ))
    .unwrap();
    let detail = pollster::block_on(view).unwrap().detail;
    assert!(renderer.finish_frame(&detail, &|| false).unwrap());
    let ev = recipe.neutral.starting_exposure().unwrap().ev();
    assert!((ev - 1.3).abs() < 0.07);
    let scene = 6000. / 65535. * ev.exp2() * 0.5;
    let expected = CpuRenderer::new(target)
        .unwrap()
        .render(&[DVec3::splat(scene)])
        .unwrap()[0];
    let check_display = |frame: &crate::rendering::preview::DisplayTexture| {
        let pixels = image_pixels(&device, &queue, frame);
        let [w, h] = frame.size().map(|n| n as usize);
        for (actual, expected) in pixels[w * (h / 2) + w / 2][..3]
            .iter()
            .zip(expected.to_array())
        {
            assert!((actual - expected).abs() < 2e-4, "{actual} vs {expected}");
        }
    };
    check_display(detail.texture());

    // Later edits must not change the already-bound photograph.
    project.grade.exposure = 1.;
    project.photo_mut(id).unwrap().adjustment_layers = Some(
        crate::project::AdjustmentLayers::with_global(crate::grade::GradeSettings {
            exposure: 3.,
            ..Default::default()
        })
        .unwrap(),
    );
    let proxy = GpuCaptureProxy::fixture(&device, &queue, &samples, source.info().area).unwrap();
    let thumbnail = renderer
        .render_thumbnail(
            pollster::block_on(renderer.thumbnail(proxy, recipe.clone(), target)).unwrap(),
            &|| false,
        )
        .unwrap();
    check_display(&thumbnail.unwrap().texture);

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
        project
            .photo(id)
            .unwrap()
            .source
            .captures()
            .all(|capture| capture.starting_ev.is_none()),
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
        let preview = graph_renderer(&queue, &renderer);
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
            let scan = LoadedCapture::open(path.path()).unwrap();
            let (mut project, id) = fixture(&scan);
            project.input = InputSettings::Digital {};

            project.photo_mut(id).unwrap().crop = None;
            if repaired {
                project
                    .photo_mut(id)
                    .unwrap()
                    .repairs
                    .insert(
                        crate::repair::RepairMask::new([10, 10], [13, 13], vec![true; 13 * 13])
                            .unwrap(),
                        crate::repair::RepairOrigin::Manual,
                        [31, 31],
                    )
                    .unwrap();
            }
            if matches!(format, Format::Exr(_)) {
                use crate::colour_treatments::{Lut3D, LutAsset};

                // All expected samples, including the healed defect, lie on the
                // logarithmic branch of ACEScct. A +1/17.52 offset adds one stop.
                let nodes = (0..8)
                    .map(|corner| std::array::from_fn(|c| ((corner >> c) & 1) as f32 + 1. / 17.52))
                    .collect();
                let lut = Lut3D::new(2, [0.; 3], [1.; 3], nodes).unwrap();
                project.rendering.lut =
                    Some(Arc::new(LutAsset::new("One stop".into(), Arc::new(lut))));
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
            let read = || {
                crate::scan::CameraReference::new(&scan, renderer.evaluation(), &queue)
                    .unwrap()
                    .sample(point)
                    .unwrap()
            };
            let camera = read();
            let starting_exposure = known.clone().unwrap_or_else(|| {
                crate::photo_acquisition::digital_reference(&scan, renderer.evaluation(), &queue)
            });
            let recipe = project
                .image_recipe_for_capture(id, &scan, Some(starting_exposure))
                .unwrap();
            PreparedExport::new(&preview, format.plan())
                .unwrap()
                .write(&scan, &recipe, (&output, Overwrite::Refuse), &|| false)
                .unwrap();
            assert_eq!(read(), camera, "export must not change camera light");
            assert_eq!(project, before);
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
                    let expected = 2. * scene;
                    let image = exr::prelude::read_first_flat_layer_from_file(&output).unwrap();
                    assert_eq!(image.layer_data.channel_data.list.len(), 3);
                    for channel in &image.layer_data.channel_data.list {
                        let exr::prelude::FlatSamples::F32(data) = &channel.sample_data else {
                            panic!("full precision EXR expected");
                        };
                        for point in [[16, 16], [32, 32], [48, 48]] {
                            let actual = f64::from(data[point[0] + point[1] * 64]);
                            assert!(
                                (actual / expected - 1.).abs()
                                    < if known.is_some() { 1e-5 } else { 0.03 },
                                "{actual} vs {expected}"
                            );
                        }
                    }
                }
            }
        }
    }
}
