use super::workflow::enter_numeric;
use super::*;

#[test]
fn manual_roll_values_stay_in_range_when_typed_past_the_limits() {
    use crate::{
        color::FILM_WB_LIMIT,
        processing::{MAX_EXPOSURE, MAX_GAMMA},
    };

    editor_harness(|mut h, _| {
        enter_numeric(&mut h, "Gamma", "99");
        let button = egui::accesskit::Role::Button;
        scroll_to_control(&mut h, button, "Calibration");
        h.get_by_role_and_label(button, "Calibration").click();
        h.step();

        scroll_to_control(&mut h, button, "Exposure");
        h.get_by_role_and_label(button, "Exposure").click();
        h.step();

        enter_numeric(&mut h, "Exposure", "-99");
        enter_numeric(&mut h, "Warmth", "99");
        h.read(|editor| {
            assert_eq!(editor.input().gamma(), MAX_GAMMA);
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .project
                    .input
                    .film_baseline()
                    .exposure,
                -MAX_EXPOSURE
            );
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .project
                    .input
                    .film_baseline()
                    .wb
                    .warmth,
                FILM_WB_LIMIT
            );
        });
    });
}

#[test]
fn controls_and_layers_remain_authorable_until_calibration_can_render() {
    tools::calibrated_harness(|mut h| {
        let input = h.read(|editor| editor.input());
        for (size, width, missing, suffix) in [
            (egui::vec2(1100., 800.), 315., true, "missing-normal"),
            (egui::vec2(800., 600.), 270., false, "invalid-narrow"),
        ] {
            set_layout(&mut h, size, width);
            h.update(|editor| {
                editor.document.fixture().project.input = input.clone();
                if let InputSettings::Film {
                    interpretation: crate::processing::FilmInterpretation::Negative { dmin, .. },
                    ..
                } = &mut editor.document.fixture().project.input
                {
                    *dmin = if missing { None } else { Some(DVec3::ZERO) };
                }
                editor.document.view().set_source(missing);
            });
            stage(&mut h, "Conversion");
            if h.query_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure")
                .is_none()
            {
                h.get_by_role_and_label(egui::accesskit::Role::Button, "Exposure")
                    .scroll_to_me();
                h.try_run_realtime().unwrap();
                h.get_by_role_and_label(egui::accesskit::Role::Button, "Exposure")
                    .click();
                h.step();
            }
            let roll_exposure = if missing { 1.25 } else { 1.5 };
            enter_numeric(&mut h, "Exposure", &roll_exposure.to_string());
            enter_numeric(&mut h, "Gamma", "0.9");
            wait_for(&mut h, |e| !e.document.gamma_pivot.calculating());
            h.read(|editor| {
                assert_eq!(
                    editor
                        .document
                        .accepted()
                        .project
                        .input
                        .film_baseline()
                        .exposure,
                    roll_exposure,
                    "{}",
                    editor.status
                );
                assert_eq!(editor.input().gamma(), 0.9, "{}", editor.status);
            });
            adjustment_layers::show_layers(&mut h);
            let count = h.read(|editor| adjustment_layers::layers(editor).records().len());
            let add = h.get_by_label("Add global");
            assert!(!add.accesskit_node().is_disabled());
            adjustment_layers::click(&mut h, "Add global");
            assert_eq!(
                h.read(|editor| adjustment_layers::layers(editor).records().len()),
                count + 1
            );
            enter_numeric(&mut h, "Exposure", "0.75");
            h.read(|editor| {
                assert_eq!(editor.photo_settings().exposure, 0.75, "{}", editor.status)
            });
            if !missing {
                wait_for(&mut h, |editor| {
                    matches!(
                        editor.document.view().preview().working.error(),
                        Some(Error::InvalidCalibration { .. })
                    )
                });
                h.get_by_label_contains("Positive preview unavailable:");
                assert!(
                    h.query_by_role_and_label(
                        egui::accesskit::Role::ProgressIndicator,
                        "Preparing photo view"
                    )
                    .is_none()
                );
            }
            adjustment_layers::show_layers(&mut h);
            adjustment_layers::click(&mut h, "Add linear");
            let image = h.read(|editor| editor.canvas_frame.layout.unwrap().0.image);
            masks::pointer(&mut h, image.center() - egui::vec2(30., 20.), true);
            masks::pointer(&mut h, image.center() + egui::vec2(30., 20.), false);
            h.read(|editor| {
                assert_eq!(editor.document.view().showing_source(), missing);
                assert!(
                    editor.masking() && !editor.creating_mask() && !editor.mask_dragging(),
                    "{}",
                    editor.status
                );
                assert_eq!(adjustment_layers::layers(editor).records().len(), count + 2);
            });
            h.try_run_realtime().unwrap();
            save_capture(&h.render().unwrap(), &format!("control-authoring-{suffix}"));
            h.enter(|editor, _| {
                crate::editor::calibration::set_dmin(editor, input.calibration().unwrap().dmin)
                    .unwrap();
            });
            if h.read(|editor| editor.document.view().showing_source()) {
                h.get_by_label("View source").click();
                h.step();
            }
            workflow::wait_settled(&mut h);
            h.read(|editor| {
                assert_eq!(
                    editor
                        .document
                        .accepted()
                        .project
                        .input
                        .film_baseline()
                        .exposure,
                    roll_exposure
                );
                assert_eq!(editor.input().gamma(), 0.9);
                assert!(!editor.document.view().showing_source());
            });
            assert!(
                h.query_by_label_contains("Positive preview unavailable:")
                    .is_none()
            );
            save_capture(
                &h.render().unwrap(),
                &format!("control-authoring-recovered-{suffix}"),
            );
        }
    });
}
