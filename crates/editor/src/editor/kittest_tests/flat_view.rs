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
            e.document.viewer.set_source_exposure(0.75);
            e.document
                .viewer
                .set_source_white_balance(crate::raw::SourceWhiteBalance::AsShot);
        });
        harness.step();
        workflow::wait_settled(&mut harness);
        harness.read(|e| {
            let state = e.document.flat_edit().unwrap();
            let state = state.borrow();
            let source = &state.view.ready.as_ref().unwrap().source;
            let transform = source
                .metadata()
                .source_preview(crate::source::UNITY_WB)
                .transform(crate::raw::SourceWhiteBalance::AsShot);
            assert_ne!(transform, glam::DMat3::IDENTITY);
            let parameters = crate::photographic::parameters::ProcessingParameters::source_preview(
                0.75, transform,
            )
            .unwrap();
            let expected =
                crate::rendering::preview::PhotographRequest::inspection(parameters).unwrap();
            assert!(
                e.canvas_frame
                    .displayed
                    .as_ref()
                    .unwrap()
                    .view()
                    .matches_photograph(&expected)
            );
        });
    });
}

#[test]
fn standalone_reference_supplies_the_painted_canvas_and_scopes_at_both_layouts() {
    editor_harness(|mut harness, _| {
        harness.update(|editor| {
            assert!(editor.document.viewer.loaded().is_none());
            assert!(editor.document.accepted().project.sources.is_empty());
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
            harness.read(|editor| {
                assert!(
                    editor.document.viewer.loaded().is_none(),
                    "reference is not installed into the photograph"
                );
                let state = editor.document.flat_edit().unwrap();
                let state = state.borrow();
                let reference = &state.view.ready.as_ref().unwrap().source;
                let layout = editor.canvas_frame.layout.unwrap().0;
                assert_eq!(
                    layout.composition,
                    Composition::new(reference.area(), Default::default(), Default::default())
                        .unwrap()
                );
                let painted = editor
                    .canvas_frame
                    .displayed
                    .as_ref()
                    .expect("reference paint product");
                let scope_binding = editor.scope_request().unwrap();
                let view = scope_binding.view().clone();
                let mapping = scope_binding.mapping();
                let frame = scope_binding.frame();
                assert!(Arc::ptr_eq(&view, painted.view()));
                assert_eq!(mapping, painted.mapping());
                assert!(frame.output.into_iter().all(|edge| edge <= 1024));
                let preview = reference
                    .metadata()
                    .source_preview(reference.white_balance());
                let expected =
                    crate::photographic::parameters::ProcessingParameters::source_preview(
                        editor.document.viewer.viewing().exposure,
                        preview.transform(editor.document.viewer.viewing().white_balance),
                    )
                    .unwrap();
                let expected =
                    crate::rendering::preview::PhotographRequest::inspection(expected).unwrap();
                assert!(view.matches_photograph(&expected));
                assert!(view.matches_camera(reference));
                assert!(view.capture().correction_map().is_none());
                assert!(view.capture().is_inspection());
                assert_eq!(editor.document.accepted().project, before);
            });
            let timing = harness.read(|editor| {
                Arc::new(SelectionTiming::new(
                    editor.document.viewer.id(),
                    Instant::now(),
                ))
            });
            harness.update(|editor| {
                editor
                    .document
                    .flat_edit()
                    .unwrap()
                    .borrow_mut()
                    .view
                    .paint_observer = Some(timing.clone())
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
            assert!(editor.canvas_frame.displayed.is_none());
            assert!(editor.scope_request().is_none());
            assert_eq!(editor.document.accepted().project, before);
        });
    });
}
