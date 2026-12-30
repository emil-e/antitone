use super::*;
use crate::photographic::camera::SourceGeometry;
use crate::render_fixture::RenderFixture;
use glam::DMat3;
use std::sync::Arc;

#[test]
fn pixel_processing_requires_declared_geometry_not_a_particular_preceding_representation() {
    use crate::{
        frame_raster::FrameRaster, geometry::Composition, gpu_scopes::display_trace,
        grade::GradingSnapshot, grain::GrainPreset, photographic::test_inputs::AuthoredPhotograph,
        processing::InputSettings,
    };
    pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let renderer = RenderFixture::new(&device, &queue).await.unwrap();
        let area = [120, 73, 1200, 1200];
        let image = CameraCalculation::new_shared(
            renderer.evaluation().clone(),
            renderer.looks().clone(),
            renderer.drt(OutputTarget::Srgb),
            [2, 2],
            &[[12000, 16000, 18000, 0]; 4],
            DMat3::IDENTITY,
            None,
        )
        .unwrap();
        let grade = AuthoredPhotograph::new(
            &device.limits(),
            InputSettings::Digital {},
            Default::default(),
            GradingSnapshot::new(vec![]).unwrap(),
            DMat3::IDENTITY,
            area.into(),
        )
        .unwrap();
        let clean = AuthoredPhotograph::from(Arc::new(grade));
        let film = clean.clone().with_definition(
            crate::photographic::graph::authoring::Assembly::emulation(
                GrainPreset::ThirtyFiveMm.settings(),
                Default::default(),
                [1200; 2],
                17,
            )
            .unwrap(),
        );
        image.require_processing(&clean).unwrap();
        assert!(
            image.require_processing(&film).is_err(),
            "coordinate-dependent stages require geometry"
        );
        let composition =
            Composition::new(area.into(), Default::default(), Default::default()).unwrap();
        let frame = FrameRaster {
            output: [2, 2],
            ..FrameRaster::full(composition).unwrap()
        };
        let scope_request = async |image: &CameraCalculation, input: &AuthoredPhotograph| {
            let root = image.legacy_calculation(input)?;
            let mapping = composition.texture_mapping(frame.min, frame.max, composition.area());
            let settings = crate::scopes::Settings {
                target: OutputTarget::Srgb,
                ..Default::default()
            };
            let trace = display_trace(root, frame.output, mapping, settings)?;
            let context = renderer.evaluation();
            let job = context.request_full(trace)?;
            context
                .request_images(&queue, vec![job])
                .await
                .map_err(Error::from)
        };
        assert!(image.latest_texture().is_none());
        let root = image.legacy_calculation(&clean).unwrap();
        let texture = image.request_calculation(&queue, root).await.unwrap();
        scope_request(&image, &clean).await.unwrap();
        assert!(scope_request(&image, &film).await.is_err());

        let root = image.legacy_calculation(&clean).unwrap();
        let repeated = image.request_calculation(&queue, root).await.unwrap();
        assert!(
            Arc::ptr_eq(&texture, &repeated),
            "rejected processing must leave the previous result available"
        );
        drop(image);
        for region in [[120, 73, 8, 8], [120, 73, 2, 2]] {
            let image = CameraCalculation::new_shared(
                renderer.evaluation().clone(),
                renderer.looks().clone(),
                renderer.drt(OutputTarget::Srgb),
                [2, 2],
                &[[12000, 16000, 18000, 0]; 4],
                DMat3::IDENTITY,
                Some(SourceGeometry::new(region, [2, 2]).unwrap()),
            )
            .unwrap();
            image.require_processing(&film).unwrap();
            scope_request(&image, &film).await.unwrap();
            let root = image.legacy_calculation(&film).unwrap();
            let texture = image.request_calculation(&queue, root).await.unwrap();
            assert!(
                crate::rendering::preview::readback::image_pixels(&device, &queue, &texture)
                    .iter()
                    .flatten()
                    .all(|v| v.is_finite())
            );
        }
    });
}

#[test]
fn cropped_frame_not_grade_source_or_tile_dimensions_controls_film_scale() {
    use crate::adjustment_layers::AdjustmentLayer;
    use crate::grade::GradeSettings;
    use crate::grade::GradingSnapshot;
    use crate::photographic::stages::grading::Grading;
    use crate::photographic::stages::interpretation::InputTransform;
    use crate::photographic::test_inputs::AuthoredPhotograph;
    use crate::processing::FilmBaseline;
    use crate::processing::InputSettings;
    pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let renderer = RenderFixture::new(&device, &queue).await.unwrap();
        let small = [0, 0, 6000, 3000].into();
        let large = [0, 0, 6000, 6000].into();
        let roll = FilmBaseline {
            exposure: 0.5,
            ..Default::default()
        };
        let snapshot = GradingSnapshot::new(vec![AdjustmentLayer::global(GradeSettings {
            exposure: 0.25,
            ..Default::default()
        })])
        .unwrap();
        let shared =
            Arc::new(Grading::new(&device.limits(), roll, snapshot.clone(), small).unwrap());
        let fresh = Arc::new(Grading::new(&device.limits(), roll, snapshot, large).unwrap());
        let image = CameraCalculation::new_continuous_shared(
            renderer.evaluation().clone(),
            renderer.looks().clone(),
            renderer.drt(OutputTarget::Srgb),
            [64, 64],
            &vec![[0.09, 0.15, 0.21, 0.]; 64 * 64],
            DMat3::IDENTITY,
            Some(SourceGeometry::new([0, 0, 64, 64], [64, 64]).unwrap()),
        )
        .unwrap();
        let render = async |grade, area, frame_size| {
            let pipeline = AuthoredPhotograph::compose(
                InputTransform::new(InputSettings::Digital {}, DMat3::IDENTITY).unwrap(),
                grade,
                area,
            )
            .unwrap();
            let input = AuthoredPhotograph::from(Arc::new(pipeline)).with_definition(
                crate::photographic::graph::authoring::Assembly::emulation(
                    crate::photographic::stages::grain::GrainSettings {
                        enabled: true,
                        size: 0.065,
                        image_sigma: 0.065,
                        amount: 0.065,
                        ..Default::default()
                    },
                    Default::default(),
                    frame_size,
                    17,
                )
                .unwrap(),
            );
            let root = image.legacy_calculation(&input).unwrap();
            let (texture, _) = image.render_calculation(&queue, root).await.unwrap();
            crate::rendering::preview::readback::image_pixels(&device, &queue, &texture)
        };
        let expected = render(fresh, large, [3200, 2400]).await;
        let actual = render(shared.clone(), large, [3200, 2400]).await;
        let other_source = render(shared.clone(), small, [3200, 2400]).await;
        let other_frame = render(shared, large, [3200, 1200]).await;
        let difference = |a: &[[f32; 4]], b: &[[f32; 4]]| {
            a.iter()
                .zip(b)
                .flat_map(|(a, b)| (0..3).map(move |c| (a[c] - b[c]).abs()))
                .fold(0_f32, f32::max)
        };
        assert!(
            difference(&expected, &actual) < 1e-5,
            "reusing a global grade must retain the captured crop's film scale"
        );
        assert!(
            difference(&expected, &other_source) < 1e-5,
            "uncropped source dimensions must not redefine a captured crop's film scale"
        );
        assert!(
            difference(&expected, &other_frame) > 0.001,
            "the image must distinguish the two source-frame grain scales"
        );
    });
}
