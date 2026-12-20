use super::*;

#[test]
fn gradient_layers_then_global_finish_survive_save_open_source_return_and_gpu_exports() {
    workflow::calibrated_workflow(|mut harness, _, directory| {
        stage(&mut harness, "Conversion");
        workflow::enter_numeric(&mut harness, "Gamma", "0.6");
        wait_for(&mut harness, |e| !e.document.gamma_pivot.calculating());
        harness.read(|editor| assert_eq!(editor.gamma(), 0.6, "{}", editor.status));
        stage(&mut harness, "Photo");
        let selected = harness.read(|editor| editor.document.visit.current_source.unwrap());
        for (radial, exposure) in [(false, "0.35"), (true, "-0.125")] {
            arm(&mut harness, radial);
            let geometry = harness.read(|editor| editor.canvas_frame.layout.unwrap().0);
            drag(
                &mut harness,
                geometry.image.min + egui::vec2(30., 40.),
                geometry.image.max - egui::vec2(30., 40.),
            );
            harness.read(|editor| {
                assert!(
                    editor.masking() && !editor.creating_mask() && !editor.mask_dragging(),
                    "{}",
                    editor.status
                )
            });
            workflow::enter_numeric(&mut harness, "Exposure", exposure);
        }
        click(&mut harness, "Add global");
        workflow::enter_numeric(&mut harness, "Contrast", "0.75");
        harness.update(|editor| {
            let area = editor.document.visit.source.ready.as_ref().unwrap().area();
            *editor.photo_crop_mut() =
                Some(Crop::from_region(area).straightened(area, 0.11).unwrap());
            editor.photo_orientation_mut().turn_clockwise();
        });
        harness.step();
        workflow::wait_settled(&mut harness);
        let snapshot = harness.read(|editor| {
            editor
                .document
                .accepted()
                .project
                .source(selected)
                .unwrap()
                .grade_snapshot()
        });
        assert_eq!(snapshot.layers().len(), 4);
        assert_eq!(
            snapshot.layers()[3].mask,
            AdjustmentLayerCoverage::Global {}
        );
        assert_eq!(snapshot.layers()[3].grade.tone.contrast, 0.75);
        assert_eq!(snapshot.layers()[1].grade.exposure, 0.35);
        assert_eq!(snapshot.layers()[2].grade.exposure, -0.125);
        assert!(matches!(
            snapshot.layers()[1].mask,
            AdjustmentLayerCoverage::Linear { .. }
        ));
        assert!(matches!(
            snapshot.layers()[2].mask,
            AdjustmentLayerCoverage::Radial { .. }
        ));
        let path = directory.path().join("local-tools.json");
        harness.enter(|editor, cx| {
            editor.save_project(path.clone(), crate::project::Save::New, None, cx)
        });
        wait_for(&mut harness, |editor| !editor.interaction_blocked());
        harness.read(|editor| assert!(!editor.document.dirty(), "{}", editor.status));
        let saved = harness
            .read(|editor| crate::editor::tests::project_for_save(&editor.document.capture()));
        assert_eq!(crate::project::Project::load(&path).unwrap(), saved);
        harness.enter(|editor, cx| editor.open_project(path, cx));
        wait_for(&mut harness, |editor| !editor.interaction_blocked());
        harness.read(|editor| {
            assert_eq!(
                editor.document.accepted().project,
                saved,
                "{}",
                editor.status
            )
        });
        harness.get_by_label("working-photo.dng").click();
        harness.step();
        wait_for(&mut harness, |editor| !editor.interaction_blocked());
        harness.read(|editor| assert_eq!(editor.document.visit.current_source, Some(selected)));
        harness.read(|editor| {
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .project
                    .source(selected)
                    .unwrap()
                    .grade_snapshot(),
                snapshot
            )
        });
        harness.get_by_label("patches.dng").click();
        harness.step();
        wait_for(&mut harness, |editor| !editor.interaction_blocked());
        harness.get_by_label("working-photo.dng").click();
        harness.step();
        wait_for(&mut harness, |editor| !editor.interaction_blocked());
        harness.read(|editor| {
            assert_eq!(
                editor.adjustment_layer_target(),
                super::super::super::adjustment_layers::Target::Layer(
                    crate::project::AdjustmentLayerId(4)
                )
            )
        });
        harness.read(|editor| assert_eq!(editor.document.accepted().project, saved));
        workflow::wait_settled(&mut harness);
        let size = harness.read(|editor| {
            Composition::with_crop(
                editor.document.visit.source.ready.as_ref().unwrap().area(),
                editor.document.accepted().project.input.scan_orientation(),
                editor.photo_orientation(),
                editor.photo_crop(),
            )
            .unwrap()
            .size()
        });
        for (name, format) in [
            ("layers-srgb.tif", OutputFormat::Tiff(OutputTarget::Srgb)),
            ("layers-p3.tif", OutputFormat::Tiff(OutputTarget::DisplayP3)),
            ("layers.exr", OutputFormat::Exr(ExrPrecision::Full)),
        ] {
            let destination = directory.path().join(name);
            harness.enter(|editor, cx| {
                editor.export(
                    destination.clone(),
                    format,
                    crate::export::Overwrite::Refuse,
                    cx,
                )
            });
            harness.read(|editor| {
                assert!(
                    editor.document.export.operation.is_some(),
                    "{}",
                    editor.status
                )
            });
            wait_for(&mut harness, |editor| {
                !editor.interaction_blocked() && editor.document.export.operation.is_none()
            });
            harness.read(|editor| assert!(destination.exists(), "{}", editor.status));
            match format {
                OutputFormat::Tiff(_) => {
                    let mut image =
                        tiff::decoder::Decoder::new(std::fs::File::open(destination).unwrap())
                            .unwrap();
                    assert_eq!(image.dimensions().unwrap(), (size[0], size[1]));
                }
                OutputFormat::Exr(_) => {
                    let image = exr::prelude::read_first_flat_layer_from_file(destination).unwrap();
                    assert_eq!(
                        (image.layer_data.size.0, image.layer_data.size.1),
                        (size[0] as usize, size[1] as usize)
                    );
                }
            }
            harness.read(|editor| assert_eq!(editor.document.accepted().project, saved));
            harness.read(|editor| {
                assert_eq!(
                    editor
                        .document
                        .accepted()
                        .project
                        .source(selected)
                        .unwrap()
                        .grade_snapshot(),
                    snapshot
                )
            });
        }
    });
}
