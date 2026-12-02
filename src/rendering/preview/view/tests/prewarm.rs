use super::*;
use crate::paint::ImagePaint;
use crate::photographic::graph::view_source::SourceRequest;
use crate::photographic::parameters::ProcessingParameters;
use crate::photographic::test_inputs::AuthoredPhotograph;
use crate::rendering::preview::CameraCalculation;

#[test]
fn fallible_paint_admission_rejects_uncaptured_photos_but_accepts_inspection() {
    pollster::block_on(async {
        let (device, _queue, renderer, _kernels) = context().await;
        let image = Arc::new(
            CameraCalculation::new_shared(
                renderer.evaluation().clone(),
                renderer.looks().clone(),
                renderer.drt(OutputTarget::Srgb),
                [2, 2],
                &[[32000, 20000, 10000, 0]; 4],
                DMat3::IDENTITY,
                None,
            )
            .await
            .unwrap(),
        );
        let presentation = crate::rendering::preview::Presentation::new(&device)
            .await
            .unwrap();
        let packed = ProcessingParameters::interpret(
            InputSettings::Digital,
            Default::default(),
            DMat3::IDENTITY,
        )
        .unwrap();
        let paint = |input: AuthoredPhotograph| {
            let root = image.legacy_calculation(&input)?;
            ImagePaint::camera_calculation(
                &presentation,
                image.clone(),
                root,
                input.luts().clone(),
                [0., 0., 1., 1.],
            )
        };
        assert!(matches!(
            paint(packed.into()),
            Err(Error::InvalidParameter(
                "photographic input requires captured interpretation and grading"
            ))
        ));
        assert!(paint(ProcessingParameters::source().into()).is_ok());
    });
}

#[test]
fn fresh_resident_camera_reuses_warm_programs_after_the_startup_handles_retire() {
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let evaluation = crate::evaluation::Context::new(&device, Default::default());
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
        .await
        .unwrap();
        drop(targets);
        let compiled = evaluation.programs.len();
        for input in [
            AuthoredPhotograph::from(ProcessingParameters::source()),
            AuthoredPhotograph::new(
                &device.limits(),
                InputSettings::Digital,
                Default::default(),
                AdjustmentLayerSnapshot::new(vec![]).unwrap(),
                DMat3::IDENTITY,
                [0, 0, 4, 2].into(),
            )
            .unwrap(),
        ] {
            let mut encoder = device.create_command_encoder(&Default::default());
            image
                .encode_processing(&device, &mut encoder, &input)
                .unwrap();
            assert_eq!(
                evaluation.programs.len(),
                compiled,
                "camera paint must use the warmed endpoint (positive: {})",
                input.is_positive()
            );
            queue.submit([encoder.finish()]);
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
        let kernels = ViewKernels::new(&device).await.unwrap();
        let scan = scan();
        let frame = frame(&scan);
        let source = PreparedRaster::prefix(
            &device,
            &queue,
            renderer.clone(),
            kernels.clone(),
            &scan,
            None,
            SourceRequest::new(frame, calibration(), scan.camera_to_ap1(), None).unwrap(),
            || false,
        )
        .unwrap()
        .unwrap();
        let inspection = PreparedRaster::prefix(
            &device,
            &queue,
            renderer.clone(),
            kernels,
            &scan,
            None,
            SourceRequest::inspection_fixture(frame, scan.camera_to_ap1(), None).unwrap(),
            || false,
        )
        .unwrap()
        .unwrap();
        // This renderer/device has never prepared thumbnails or photographic views.
        let compiled = renderer.evaluation.programs.len();
        let complete = |source: Arc<PreparedRaster>, input: &AuthoredPhotograph, target| {
            let capture =
                crate::photographic::graph::request::PhotographRequest::Fixture(input.clone());
            let (prefix, plan) = capture
                .filtered(&device.limits(), &source.spec, source.definition.clone())
                .unwrap();
            let endpoint = capture
                .display(prefix, renderer.looks(), renderer.drt(target))
                .unwrap();
            let evaluation =
                PreparedRaster::evaluation(renderer.evaluation(), endpoint.clone()).unwrap();
            let recorded = renderer
                .evaluation()
                .record_supplied(evaluation, vec![source.supplied().unwrap()])
                .unwrap();
            let spec = source.spec.clone().with_plan(plan);
            let region = endpoint.domain().finite().unwrap();
            let image = PreparedRaster::from_recorded(
                renderer.evaluation().clone(),
                source.kernels().clone(),
                spec,
                endpoint,
                region,
                recorded,
            )
            .unwrap();
            DisplayFrame::from_image(&device, image, capture, target).unwrap()
        };
        for photo in [
            AdjustmentLayerSettings::default(),
            AdjustmentLayerSettings {
                exposure: 0.75,
                ..Default::default()
            },
        ] {
            let input = processing_input(&device, calibration(), Default::default(), photo, &scan);
            let view = complete(source.clone(), &input, OutputTarget::Srgb);
            view.ensure_submitted(&device, &queue, &|| {});
            assert_eq!(
                renderer.evaluation.programs.len(),
                compiled,
                "paint must reuse the warmed component programs"
            );
        }
        let input = AuthoredPhotograph::from(ProcessingParameters::source_inspection(1.2).unwrap());
        let view = complete(inspection, &input, OutputTarget::DisplayP3);
        view.ensure_submitted(&device, &queue, &|| {});
        assert_eq!(
            renderer.evaluation.programs.len(),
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
