use super::*;
use crate::rendering::OutputTarget;
use crate::rendering::preview::{PhotographRequest, ThumbnailSource};

#[test]
fn deferred_and_worker_rasters_release_pending_inputs_and_produce_identical_pixels() {
    let uncorrected = compare_thumbnail_delivery(false);
    let corrected = compare_thumbnail_delivery(true);
    assert!(
        uncorrected != corrected,
        "flat-field correction must reach the thumbnail"
    );
}

fn compare_thumbnail_delivery(corrected: bool) -> Vec<[f32; 4]> {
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
    let mut recipe = project.image_recipe(id, development.into()).unwrap();
    let area = recipe.neutral.binding.development().layout.active_area;
    if corrected {
        let field = crate::flat_field::FlatField::from_nodes(
            area,
            [2, 2],
            vec![DVec3::new(1.15, 0.9, 1.05); 4],
        )
        .unwrap();
        recipe.neutral.set_correction(Some(Arc::new(field)));
    }
    let recipe = Arc::new(recipe);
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

        let camera = ThumbnailSource::upload(&device, &queue, &proxy, area.into()).unwrap();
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
                let mut images =
                    pollster::block_on(context.request_images(&queue, vec![evaluation])).unwrap();
                assert!(
                    images[0].has_pending_work(),
                    "control: exercise deferred recording"
                );
                images.remove(0)
            }
        });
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
            PreparedRaster::from_recorded(camera.spec.clone(), definition, region, recorded)
                .unwrap();
        let view =
            DisplayFrame::from_image(&device, image.clone(), capture, OutputTarget::Srgb).unwrap();
        view.ensure_submitted(&device, &queue, &|| {});
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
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
    expected.unwrap()
}
