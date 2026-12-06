use super::*;
use crate::acquisition::camera::{ProcessingSource, SourceGeometry};
use crate::evaluation::ImageDelivery;
use crate::rendering::OutputTarget;
use crate::rendering::preview::PhotographRequest;

#[test]
fn completed_thumbnails_charge_only_the_allocations_they_still_own() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/raw/patches.dng");
    let (source, _) = crate::photo_acquisition::open_source(&path, Some([1.; 4])).unwrap();
    let mut project = crate::project::Project {
        input: Calibration {
            dmin: DVec3::splat(0.8),
            dmax: DVec3::splat(0.02),
        }
        .into(),
        ..Default::default()
    };
    let development = source.development.clone();
    let id = project.add_source(source.source).unwrap();
    project.rendering.grain.enabled = true;
    project.rendering.grain.amount = 0.;
    project.rendering.halation.enabled = true;
    let recipe = Arc::new(
        project
            .image_recipe_with_source(project.source(id).unwrap(), development.into(), None)
            .unwrap(),
    );
    let area: crate::raw::Rect = recipe
        .neutral
        .source_development
        .resolved()
        .unwrap()
        .layout
        .active_area
        .into();
    let size = [128, 96];
    let mut expected = None;
    for produce in [false, true] {
        let (device, queue, renderer) = crate::photographic::test_support::render_context();
        renderer.evaluation().set_retention_limit(0);
        let kernels = pollster::block_on(ViewKernels::new(&device)).unwrap();
        let camera = ProcessingSource::new_continuous(
            &device,
            &vec![[20000., 30000., 40000., 0.]; size[0] * size[1]],
            glam::DMat3::from_cols_array_2d(
                &recipe
                    .neutral
                    .source_development
                    .resolved()
                    .unwrap()
                    .camera_to_ap1,
            ),
            Some(
                SourceGeometry::new(
                    [area.x, area.y, area.width, area.height],
                    size.map(|v| v as u32),
                )
                .unwrap(),
            ),
        )
        .unwrap();
        let mut frame = crate::frame_raster::FrameRaster::full(
            Composition::new(area, Default::default(), Default::default()).unwrap(),
        )
        .unwrap();
        frame.output = size.map(|v| v as u32);
        let capture = PhotographRequest::Recipe(recipe.clone());
        let spec = capture
            .plan_sampling(
                SourceRequest::for_frame(frame).unwrap(),
                crate::acquisition::Sampling::CameraCells {
                    region: area,
                    size: frame.output,
                },
            )
            .unwrap();
        let (definition, spec) = capture
            .sampled_output(
                &device.limits(),
                &camera,
                None,
                spec,
                renderer.looks(),
                renderer.drt(OutputTarget::Srgb),
            )
            .unwrap();
        let context = renderer.evaluation();
        let evaluation = PreparedRaster::evaluation(context, definition.clone()).unwrap();
        let (recorded, measurement) = crate::evaluation::diagnostics::record(|| {
            if produce {
                let pixels =
                    crate::acquisition::raster::buffer(&device, frame.output, "thumbnail result")
                        .unwrap();
                assert!(
                    context
                        .produce_into(&queue, &evaluation, &pixels, || false)
                        .unwrap()
                        .is_some()
                );
                context.import_buffer(pixels).unwrap()
            } else {
                let ImageDelivery::Drawable(mut images) =
                    context.request_images(vec![evaluation]).unwrap()
                else {
                    panic!("control: exercise deferred recording");
                };
                images.remove(0)
            }
        });
        let final_bytes = recorded.buffer().size() + camera.input.size();
        let dependencies = recorded.pending_image_inputs();
        if produce {
            assert!(
                measurement.buffer_allocations().bytes > 0,
                "control: the worker allocated evaluation scratch"
            );
        } else {
            assert!(
                !dependencies.is_empty(),
                "control: recording owns GPU dependencies"
            );
        }
        let region = definition.domain().finite().unwrap();
        let image =
            PreparedRaster::from_recorded(kernels, spec, definition, region, recorded).unwrap();
        if produce {
            assert_eq!(image.byte_len(), final_bytes);
        } else {
            assert!(
                image.byte_len() > final_bytes,
                "recording owns pending work"
            );
        }
        let view =
            DisplayFrame::from_image(&device, image.clone(), capture, OutputTarget::Srgb).unwrap();
        view.ensure_submitted(&device, &queue, &|| {});
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        assert_eq!(image.byte_len(), final_bytes);
        assert!(dependencies.iter().all(|input| input.upgrade().is_none()));
        let pixels =
            crate::rendering::preview::readback::image_pixels(&device, &queue, &view.image);
        assert_eq!(pixels.len(), size[0] * size[1]);
        assert!(
            pixels
                .iter()
                .all(|p| p[3] == 1. && p[..3].iter().all(|v| v.is_finite()))
        );
        if let Some(expected) = &expected {
            assert_eq!(expected, &pixels);
        } else {
            expected = Some(pixels);
        }
        assert_eq!(renderer.evaluation().retained_bytes(), 0);
    }
}
