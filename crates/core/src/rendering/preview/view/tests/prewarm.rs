use super::*;
use crate::photographic::graph::view_source::SourceRequest;
use crate::photographic::parameters::ProcessingParameters;
use crate::photographic::test_inputs::AuthoredPhotograph;
use crate::rendering::preview::CameraCalculation;

#[test]
fn fresh_resident_camera_reuses_warm_programs_after_the_startup_handles_retire() {
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let evaluation = crate::evaluation::Context::new(
            &device,
            crate::evaluation::CachePolicy {
                generated_bytes: 1 << 20,
            },
        );
        let looks = Arc::new(crate::photographic::stages::look::Looks::new(&device));
        let targets = crate::photographic::stages::display_rendering::Targets::new(&device, &queue)
            .await
            .unwrap();
        let previews =
            [OutputTarget::Srgb, OutputTarget::DisplayP3].map(|target| targets.get(target));
        crate::photographic::graph::prewarm::output(&evaluation, &previews).unwrap();
        crate::photographic::graph::prewarm::resident_camera(&evaluation, &previews).unwrap();
        let image = CameraCalculation::new_shared(
            evaluation.clone(),
            looks,
            targets.get(OutputTarget::Srgb),
            [4, 2],
            &[[32000, 20000, 10000, 0]; 8],
            DMat3::IDENTITY,
            None,
        )
        .unwrap();
        drop(targets);
        let compiled = evaluation.compiled_program_count();
        for input in [
            AuthoredPhotograph::from(ProcessingParameters::source()),
            AuthoredPhotograph::new(
                &device.limits(),
                InputSettings::Digital {},
                Default::default(),
                GradingSnapshot::new(vec![]).unwrap(),
                DMat3::IDENTITY,
                [0, 0, 4, 2].into(),
            )
            .unwrap(),
        ] {
            let root = image.legacy_calculation(&input).unwrap();
            image.request_calculation(&queue, root).await.unwrap();
            assert_eq!(
                evaluation.retained_bytes(),
                0,
                "resident cards must not keep an optional copy of the output buffer"
            );
            assert_eq!(
                evaluation.compiled_program_count(),
                compiled,
                "camera request must use the warmed endpoint (positive: {})",
                input.is_positive()
            );
        }
        device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(std::time::Duration::from_secs(10)),
            })
            .unwrap();
    });
}

#[test]
fn fresh_context_support_can_paint_default_grading_inspection_and_first_active_layer_without_compiling()
 {
    pollster::block_on(async {
        let (device, queue) = test_device().await;
        let renderer = crate::render_fixture::RenderFixture::new(&device, &queue)
            .await
            .unwrap();

        let scan = scan();
        let frame = frame(&scan);
        let source = PreparedRaster::prefix(
            &device,
            &queue,
            renderer.clone(),
            &scan,
            None,
            SourceRequest::new(frame, calibration(), scan.info().transforms.unity, None).unwrap(),
            || false,
        )
        .unwrap()
        .unwrap();
        let inspection = PreparedRaster::prefix(
            &device,
            &queue,
            renderer.clone(),
            &scan,
            None,
            SourceRequest::inspection_fixture(frame, scan.info().transforms.unity, None).unwrap(),
            || false,
        )
        .unwrap()
        .unwrap();
        // This renderer/device has never prepared thumbnails or photographic views.
        let compiled = renderer.evaluation.compiled_program_count();
        let complete = async |source: Arc<PreparedRaster>, input: &AuthoredPhotograph, target| {
            let capture =
                crate::photographic::graph::request::PhotographRequest::Fixture(input.clone());
            let prefix =
                PhotographRequest::filtered_fixture(&source.spec, source.definition.clone(), input)
                    .unwrap();
            let scene = renderer.looks().apply(prefix, input.luts()).unwrap();
            let endpoint = renderer.drt(target).apply(scene).unwrap();
            let context = renderer.evaluation();
            let evaluation = PreparedRaster::evaluation(context, endpoint.clone()).unwrap();
            let recorded = context
                .record_image(evaluation, vec![source.supplied().unwrap()])
                .unwrap();
            let spec = source.spec.clone();
            let region = endpoint.domain().finite().unwrap();
            let image = PreparedRaster::from_recorded(spec, endpoint, region, recorded).unwrap();
            DisplayFrame::from_image(&device, image, capture, target).unwrap()
        };
        for photo in [
            GradeSettings::default(),
            GradeSettings {
                exposure: 0.75,
                ..Default::default()
            },
        ] {
            let input = processing_input(&device, calibration(), Default::default(), photo, &scan);
            let view = complete(source.clone(), &input, OutputTarget::Srgb).await;
            view.ensure_submitted(&device, &queue, &|| {});
            assert_eq!(
                renderer.evaluation.compiled_program_count(),
                compiled,
                "paint must reuse the warmed component programs"
            );
        }
        let input = AuthoredPhotograph::from(ProcessingParameters::source_inspection(1.2).unwrap());
        let view = complete(inspection, &input, OutputTarget::DisplayP3).await;
        view.ensure_submitted(&device, &queue, &|| {});
        assert_eq!(
            renderer.evaluation.compiled_program_count(),
            compiled,
            "first inspection paint must not compile"
        );
        device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(std::time::Duration::from_secs(10)),
            })
            .unwrap();
    });
}
