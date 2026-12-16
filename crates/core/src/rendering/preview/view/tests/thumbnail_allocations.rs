use super::*;
use crate::evaluation::ImageDelivery;
use crate::rendering::OutputTarget;
use crate::rendering::preview::PhotographRequest;

#[test]
fn completed_thumbnails_charge_only_the_allocations_they_still_own() {
    let path = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw/patches.dng");
    let (header, development) = crate::source::Development::read_header(
        &path,
        crate::source::DevelopmentRequest::new(crate::source::DevelopmentWhiteBalance::Unity),
    )
    .unwrap();
    let mut project = crate::project::Project {
        input: Calibration {
            dmin: DVec3::splat(0.8),
        }
        .into(),
        ..Default::default()
    };
    let mut source = crate::project::Source::new(path);
    source.orientation = Some(crate::raw::photo_orientation(&header.metadata()).unwrap());
    let id = project.add_source(source).unwrap();
    project.rendering.grain.enabled = true;
    project.rendering.grain.amount = 0.;
    project.rendering.halation.enabled = true;
    let recipe = Arc::new(project.image_recipe(id, development.into()).unwrap());
    let area: crate::raw::Rect = recipe
        .neutral
        .binding
        .development()
        .layout
        .active_area
        .into();
    let size = [128_u32, 96_u32];
    let proxy = crate::scan::CameraPixels::from_cached(
        size,
        vec![[20000., 30000., 40000., 0.]; (size[0] * size[1]) as usize],
        glam::DMat3::from_cols_array_2d(&recipe.neutral.binding.development().camera_to_ap1),
    )
    .unwrap();
    let mut expected = None;
    for produce in [false, true] {
        let (device, queue, renderer) = crate::photographic::test_support::render_context();
        renderer.evaluation().set_retention_limit(0);
        let kernels = pollster::block_on(ViewKernels::new(&device)).unwrap();
        let camera = UploadedCameraProxy::upload(&device, &proxy, area).unwrap();
        let definition = pollster::block_on(
            crate::photographic::graph::composition::preview::Preview {
                limits: &device.limits(),
                corrections: &Arc::new(
                    crate::photographic::stages::flat_field::resources::Cache::new(&device),
                ),
                looks: renderer.looks(),
                target: renderer.drt(OutputTarget::Srgb),
            }
            .thumbnail(&recipe, &camera.source, &camera.spec),
        )
        .unwrap();
        let capture = PhotographRequest::Recipe(recipe.clone());
        let context = renderer.evaluation();
        let evaluation = PreparedRaster::evaluation(context, definition.clone()).unwrap();
        let (recorded, measurement) = crate::evaluation::diagnostics::record(|| {
            if produce {
                let pixels =
                    crate::photographic::raster::buffer(&device, size, "thumbnail result").unwrap();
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
        let final_bytes = recorded.buffer().size() + u64::from(size[0] * size[1]) * 16;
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
        let image =
            PreparedRaster::recorded_thumbnail(kernels, camera, definition, recorded).unwrap();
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
        assert_eq!(pixels.len(), (size[0] * size[1]) as usize);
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
