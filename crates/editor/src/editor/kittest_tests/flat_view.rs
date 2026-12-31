use super::*;

#[test]
fn reference_viewing_white_follows_the_scanning_pixels_not_the_photo_input() {
    let file = crate::raw_fixture::bayer_dng_with_as_shot([8000, 16000, 24000], [2, 1, 3]);
    editor_harness(|mut harness, _| {
        harness.update(|e| {
            e.document.fixture().project.input = InputSettings::Digital {};
        });
        harness.enter(|e, cx| e.begin_flat_edit(file.path().into(), None, cx));
        wait_for(&mut harness, |e| !e.interaction_blocked());
        workflow::wait_settled(&mut harness);
        harness.update(|e| {
            e.document.view().set_source_exposure(0.75);
            e.document
                .view()
                .set_source_white_balance(crate::capture::SourceWhiteBalance::AsShot);
        });
        harness.step();
        workflow::wait_settled(&mut harness);
        harness.read(|e| {
            let state = e.document.flat_edit().unwrap();
            let state = state.borrow();
            let source = &state.reference.as_ref().unwrap().capture;
            let transform = source
                .info()
                .transforms
                .viewing()
                .transform(crate::capture::SourceWhiteBalance::AsShot);
            assert_ne!(transform, glam::DMat3::IDENTITY);
            let parameters = crate::photographic::parameters::ProcessingParameters::source_preview(
                0.75, transform,
            )
            .unwrap();
            let expected =
                crate::rendering::preview::PhotographRequest::inspection(parameters).unwrap();
            assert!(
                e.displayed_frame()
                    .unwrap()
                    .view()
                    .matches_photograph(&expected)
            );
        });
    });
}

#[test]
fn a_uniform_cached_proxy_can_paint_but_cannot_supply_flat_scopes_or_measurements() {
    editor_harness(|mut harness, _| {
        let path = fixture("bare-light.dng");
        let source = LoadedCapture::open(&path).unwrap();
        let key = crate::capture::CaptureKey::for_load(&path, source.file().clone(), source.info());
        // The real reference has opposing red and green gradients.
        let uniform = crate::scan::CaptureProxy::from_cached(
            [1, 1],
            vec![[0.25, 0.25, 0.25, 1.]],
            source.info().transforms.unity,
        )
        .unwrap();
        let _lease = harness.update(|editor| {
            editor.scopes.visible = true;
            editor.preferences.scopes_visible = true;
            editor.document.view().preview_mut().working.proxy_only = true;
            editor
                .document
                .cache
                .publish_proxy(key, Arc::new(uniform))
                .unwrap()
        });
        harness.enter(|editor, cx| editor.begin_flat_edit(path, None, cx));
        wait_for(&mut harness, |editor| editor.displayed_frame().is_some());
        scope_binding::wait_scope(&mut harness);
        let region = harness.read(|editor| {
            let state = editor.document.flat_edit().unwrap();
            let state = state.borrow();
            let reference = state.reference.as_ref().unwrap();
            assert!(Arc::ptr_eq(
                reference.preview.fallback.rendered().unwrap(),
                editor.displayed_frame().unwrap().view()
            ));
            let input = editor.scope_request().unwrap();
            let crate::editor::canvas::ImageSource::Native(native) = input.source() else {
                panic!("scope demand followed the provisional proxy");
            };
            assert!(Arc::ptr_eq(native, &reference.capture));
            let trace = scope_binding::read_trace(editor);
            assert_eq!(
                editor.scopes.settings(input.target()).plot,
                crate::scopes::Plot::Vector
            );
            let occupied = trace.iter().filter(|pixel| **pixel != trace[0]).count();
            assert!(
                occupied > 1,
                "the uniform proxy would produce only one chroma bin"
            );
            state
                .region
                .unwrap()
                .exact_rectangle(source.area())
                .unwrap()
        });
        workflow::select_scope(&mut harness, crate::scopes::Plot::SceneVector);
        scope_binding::wait_scope(&mut harness);
        harness.read(|editor| {
            let input = editor.scope_request().unwrap();
            assert!(input.capture().is_inspection() && !input.is_proxy());
            let trace = scope_binding::read_trace(editor);
            assert!(trace.iter().filter(|pixel| **pixel != trace[0]).count() > 1);
        });
        harness.update(|editor| {
            editor.document.set_flat_zoom(4.);
            editor.document.view().set_source_exposure(1.5);
        });
        harness.step();
        scope_binding::wait_scope(&mut harness);
        harness.read(|editor| {
            let frame = editor.scope_request().unwrap().frame();
            assert_ne!(frame.bounds().unwrap(), source.area());
            assert_eq!(
                editor
                    .test_pick_region()
                    .unwrap()
                    .exact_rectangle(source.area()),
                Some(region)
            );
        });
        harness.get_by_label("Apply").click();
        harness.step();
        wait_for(&mut harness, |editor| !editor.interaction_blocked());
        harness.read(|editor| {
            let document = editor.document.accepted();
            let field = &document.project.input.flat_field().unwrap().map;
            assert_eq!(
                field.area(),
                [region.x, region.y, region.width, region.height]
            );
            let left = field.gain([96., 160.]).unwrap();
            let right = field.gain([288., 160.]).unwrap();
            assert!(left.x > right.x && left.y < right.y && left.z > right.z);
        });
    });
}

#[test]
fn standalone_reference_supplies_the_painted_canvas_and_scopes_at_both_layouts() {
    editor_harness(|mut harness, _| {
        harness.update(|editor| {
            assert!(editor.document.view().loaded().is_none());
            assert!(editor.document.accepted().project.photos.is_empty());
            editor
                .document
                .fixture()
                .project
                .input
                .scan_orientation_mut()
                .unwrap()
                .turn_clockwise();

            editor.scopes.visible = true;
            editor.preferences.scopes_visible = true;
        });
        let before = harness.read(|editor| editor.document.accepted().project.clone());
        harness.enter(|editor, cx| editor.begin_flat_edit(fixture("bare-light.dng"), None, cx));
        wait_for(&mut harness, |editor| !editor.interaction_blocked());
        for (name, size, width) in [
            ("normal", egui::vec2(1100., 800.), 315.),
            ("narrow", egui::vec2(800., 600.), 270.),
        ] {
            set_layout(&mut harness, size, width);
            workflow::wait_settled(&mut harness);
            scope_binding::wait_scope(&mut harness);
            harness.read(|editor| {
                assert!(
                    editor.document.view().loaded().is_none(),
                    "reference is not installed into the photograph"
                );
                let state = editor.document.flat_edit().unwrap();
                let state = state.borrow();
                let ready = state.reference.as_ref().unwrap();
                let reference = &ready.capture;
                let layout = editor.canvas_layout().unwrap().0;
                assert_eq!(
                    layout.composition,
                    Composition::new(reference.area(), Default::default(), Default::default())
                        .unwrap()
                );
                let painted = editor.displayed_frame().expect("reference paint product");
                let view = painted.view();
                let input = editor.scope_request().unwrap();
                let crate::editor::canvas::ImageSource::Native(source) = input.source() else {
                    panic!("Flat scopes must follow the native reference request");
                };
                assert!(Arc::ptr_eq(source, reference));
                assert_eq!(Some(input.frame()), ready.preview.working.current_frame());
                scope_binding::assert_trace(editor);
                assert_eq!(input.mapping(), painted.mapping());
                assert_eq!(input.frame(), view.frame());
                assert_eq!(input.visible(), painted.size());
                assert_eq!(input.target(), view.target());
                let preview = reference.info().transforms.viewing();
                let expected =
                    crate::photographic::parameters::ProcessingParameters::source_preview(
                        editor.document.view().viewing().exposure,
                        preview.transform(editor.document.view().viewing().white_balance),
                    )
                    .unwrap();
                let expected =
                    crate::rendering::preview::PhotographRequest::inspection(expected).unwrap();
                assert!(input.capture() == &expected);
                assert!(view.matches_photograph(&expected));
                assert!(view.matches_camera(reference));
                assert!(view.capture().correction_map().is_none());
                assert!(view.capture().is_inspection());
                assert_eq!(editor.document.accepted().project, before);
            });
            let timing = harness.read(|editor| {
                Arc::new(SelectionTiming::new(
                    editor.document.view().id(),
                    Instant::now(),
                ))
            });
            harness.update(|editor| {
                editor
                    .document
                    .flat_edit()
                    .unwrap()
                    .borrow_mut()
                    .observe_paint(timing.clone())
            });
            harness.step();
            let image = harness.render().unwrap();
            assert!(
                timing.ready_was_painted(),
                "the reference GPU callback must run"
            );
            assert_eq!(image.dimensions(), (size.x as u32, size.y as u32));
            save_capture(&image, &format!("flat-standalone-{name}-offscreen"));
        }
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Cancel")
            .click();
        harness.step();
        harness.read(|editor| {
            assert!(!editor.has_hosted_tool());
            assert!(editor.displayed_frame().is_none());
            assert!(editor.scope_request().is_none());
            assert_eq!(editor.document.accepted().project, before);
        });
    });
}
