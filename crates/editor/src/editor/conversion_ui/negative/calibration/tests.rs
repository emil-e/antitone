use super::*;
use crate::project_fixtures::ProjectFixture;
use crate::{
    application::{UiContext, test_support::with_application},
    editor::{Editor, PickerCase, history::Direction, measurement},
    processing::{Calibration, FilmInterpretation, Material},
    raw::Rect,
};
use std::time::Duration;

impl Editor {
    pub(in crate::editor) fn start_dmin_pick(&mut self, cx: &UiContext<'_, Self>) {
        let cx = self.context(cx);
        self.document.viewer.visit.conversion.start_dmin(&cx);
    }

    pub(in crate::editor) fn start_gamma_pick(&mut self, cx: &UiContext<'_, Self>) {
        let cx = self.context(cx);
        self.document.viewer.visit.conversion.start_gamma(&cx);
    }

    pub(in crate::editor) fn start_film_balance(&mut self, cx: &UiContext<'_, Self>) {
        let cx = self.context(cx);
        self.document.viewer.visit.conversion.start_film(&cx);
    }
}

pub(in crate::editor) fn set_dmin(editor: &mut Editor, value: DVec3) -> Result<(), String> {
    editor
        .document
        .viewer
        .visit
        .conversion
        .set_dmin(value)
        .map_err(|error| error.to_string())?;
    editor.status.set("Dmin measured");
    Ok(())
}

fn setup(path: &str) -> Editor {
    let mut editor = crate::editor::tests::authored_fixture(&[path]);
    editor.load_input(
        Calibration {
            dmin: DVec3::splat(0.2),
        }
        .into(),
    );
    editor.document.view().set_source(false);
    editor
}

fn patch(editor: &Editor) -> crate::coverage::Coverage {
    let area = editor.document.view().loaded().unwrap().area();
    crate::coverage::Coverage::rectangle(Rect {
        x: area.x + 8,
        y: area.y + 8,
        width: 32,
        height: 32,
    })
}

fn measured_reference(editor: &Editor, region: crate::coverage::Coverage) -> query::Reference {
    let context = editor.source_context().unwrap();
    let gpu = measurement::query_gpu(editor.gpu.as_ref()).unwrap();
    let reference = crate::sampling::camera::reference_coverage(
        &context.pixels,
        context.correction.map().map(std::sync::Arc::as_ref),
        region,
        &gpu.evaluation,
        &gpu.queue,
    )
    .unwrap();
    let actual = query::reference(gpu, &context, region, &|| false).unwrap();
    assert!((actual.mean - reference).abs().max_element() / reference.abs().max_element() < 2e-6);
    actual
}

#[test]
fn reference_swatch_rolls_off_headroom_without_clipping_channel_ratios() {
    let rgb = DVec3::new(4., 2., 1.);
    let [r, g, b, _] = egui::Rgba::from(reference_swatch(rgb)).to_array();
    assert!(r > 0.8 && r < 1.);
    // Allow for sRGB byte quantization when recovering linear channel ratios.
    assert!((g / r - 0.5).abs() < 0.01);
    assert!((b / r - 0.25).abs() < 0.01);
    assert!(reference_swatch(rgb / 16.).r() < reference_swatch(rgb).r());
}

#[test]
fn reference_accepts_positive_camera_light_below_one_code_but_not_zero() {
    for code in [0, 1] {
        let file = crate::raw_fixture::bayer_dng_with_rgb([code; 3]);
        let editor = setup(file.path().to_str().unwrap());
        let gpu = editor.gpu.as_ref().unwrap();
        let mut context = editor.source_context().unwrap();
        let area = context.pixels.area();
        let map = crate::flat_field::FlatField::from_nodes(
            [area.x, area.y, area.width, area.height],
            [2, 2],
            vec![DVec3::splat(0.25); 4],
        )
        .unwrap();
        let field = crate::photographic::stages::flat_field::GpuFlatField::new(
            gpu.evaluation.device(),
            std::sync::Arc::new(map),
        )
        .unwrap();
        context.correction = Some(std::sync::Arc::new(field)).into();
        let measured = query::reference(gpu, &context, patch(&editor), &|| false);
        if code == 0 {
            assert!(matches!(measured, Err(crate::Error::UnusableSample(_))));
        } else {
            let expected = DVec3::splat(0.25 / 65535.);
            assert!((measured.unwrap().mean - expected).abs().max_element() < 1e-11);
        }
    }
}

#[test]
fn film_base_pick_enables_negative_and_is_the_only_edit() {
    let file =
        crate::raw_fixture::bayer_dng_with_as_shot_samples([2, 1, 1], |_, _| [350, 600, 450]);
    let mut editor = setup(file.path().to_str().unwrap());
    editor.set_dmin(None);
    editor.document.view().set_source(true);
    editor
        .document
        .view()
        .set_source_white_balance(crate::raw::SourceWhiteBalance::AsShot);
    editor.document.view().set_source_exposure(2.);
    let region = patch(&editor);
    let measured = measured_reference(&editor, region);
    let before = editor.document.accepted().project.clone();
    let mut expected = before.as_ref().clone();
    expected.set_dmin(Some(measured.mean.to_array()));

    with_application(editor, |app| {
        app.enter(|editor, cx| editor.begin_test_picker(PickerCase::Dmin, cx));
        app.pump();
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project, before);
            assert!(editor.calibration().is_none());
            assert!(!editor.interaction_blocked());
        });
        app.enter(|editor, cx| {
            editor.set_test_pick_region(Some(region));
            editor.apply_pick(cx);
        });
        app.run_until(Duration::from_secs(5), |editor| {
            !editor.interaction_blocked()
        });
        app.read(|editor| {
            assert_eq!(*editor.document.accepted().project, expected);
            assert_eq!(
                editor.history_label(Direction::Undo),
                Some("Calibration pick")
            );
            assert!(editor.test_pick().is_none());
            assert!(!editor.document.view().showing_source());
            assert_eq!(
                editor.document.view().viewing().white_balance,
                crate::raw::SourceWhiteBalance::AsShot
            );
            assert_eq!(editor.document.view().viewing().exposure, 2.);
            editor.prepared_positive_recipe().unwrap();
        });
        app.enter(|editor, cx| {
            editor.restore_history(Direction::Undo, cx);
            assert_eq!(editor.document.accepted().project, before);
            assert!(editor.calibration().is_none());
            editor.restore_history(Direction::Redo, cx);
            assert_eq!(*editor.document.accepted().project, expected);
        });
    });
}

#[test]
fn gamma_reference_on_an_ordered_source_uses_the_summed_response() {
    use crate::{
        editor::tests::{authored_fixture, complete_document_operation},
        processing::{CaptureSetup, InputSettings},
        project::{Photo, Project, Save, Source},
    };
    let codes = [5000, 7000, 9000];
    let captures = codes.map(|code| crate::raw_fixture::bayer_dng_with_rgb([code; 3]));
    let inputs = captures
        .each_ref()
        .map(|file| Source::capture(file.path().into()));
    // Forward transmission of the independently fitted APD patch in the
    // camera_response test. Each developed exposure contributes three channels.
    let transmission = DVec3::new(0.32500329307643744, 0.38048905701043784, 0.5205856387104351);
    let sum = DVec3::from_array(codes.map(|code| 3. * f64::from(code) / 65535.));
    let calibration = Calibration {
        dmin: sum / transmission,
    };
    let mut project = Project {
        input: InputSettings::negative(calibration),
        ..Default::default()
    };
    project
        .add_photo(Photo::new(Source::Rgb {
            inputs: Box::new(inputs),
        }))
        .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("ordered.antitone");
    project.save(&path, Save::New).unwrap();
    let editor =
        complete_document_operation(authored_fixture(&[]), Duration::from_secs(30), |e, cx| {
            e.open_project(path, cx);
        });
    let reference = measured_reference(&editor, patch(&editor));
    let spans = DVec3::new(0.57, 0.44, 0.28);
    let expected = spans / (spans.x * spans.y * spans.z).cbrt();
    for setup in [
        CaptureSetup::default(),
        CaptureSetup::CameraRgb {},
        CaptureSetup::ScannerWhite {},
        CaptureSetup::ScannerRgb {},
    ] {
        let balance = reference.span_balance(calibration, setup).unwrap();
        let actual = balance.offsets().unwrap().exp();
        assert!(actual.abs_diff_eq(expected, 2e-5), "{actual:?}");
    }
}

#[test]
fn gamma_picker_uses_film_base_at_submit_and_edits_only_gamma_balance() {
    let file = crate::raw_fixture::bayer_dng_with_as_shot_samples([1; 3], |x, _| {
        if x < 24 {
            [350, 600, 450]
        } else {
            [500, 470, 380]
        }
    });
    let mut editor = setup(file.path().to_str().unwrap());
    let region = patch(&editor);
    let camera = measured_reference(&editor, region).mean;
    let raw = DVec3::new(0.8, 1., 1.25);
    let dmin = camera * raw.exp();
    editor.load_input(Calibration { dmin }.into());
    let setup = crate::processing::CaptureSetup::CameraRgb {};
    editor
        .document
        .fixture()
        .project
        .input
        .scan_mut()
        .unwrap()
        .capture_setup = setup;
    let basis = editor.source_context().unwrap().recipe().scan_basis();
    let spans =
        crate::processing::corrected_densities(camera, Calibration { dmin }, setup, basis).unwrap();
    let expected = spans / (spans.x * spans.y * spans.z).cbrt();
    assert!((expected - raw).abs().max_element() > 0.001);
    editor.set_gamma(0.92);
    {
        let mut fixture = editor.document.fixture();
        let baseline = fixture.project.input.film_baseline_mut().unwrap();
        baseline.exposure = 0.5;
        baseline.wb.warmth = 0.2;
    }
    editor.set_test_photo_settings(|photo| photo.wb.tint = 0.2);
    let before = editor.document.accepted().project.clone();
    let input = editor.input();

    let mut edit = editor.edit_project("Dmin").unwrap();
    let changed = dmin * DVec3::new(1.1, 0.9, 1.);
    edit.update(|project| project.set_dmin(Some(changed.to_array())))
        .unwrap();
    editor.commit_project(edit).unwrap();

    with_application(editor, |app| {
        app.enter(|editor, cx| editor.begin_test_picker(PickerCase::Gamma, cx));
        app.pump();
        app.enter(|editor, cx| {
            editor.set_test_pick_region(Some(region));
            editor.restore_history(Direction::Undo, cx);
            assert_eq!(editor.input(), input);
            assert_eq!(editor.test_pick(), Some(GAMMA));
            assert_eq!(editor.test_pick_region(), Some(region));
            editor.apply_pick(cx);
        });
        app.run_until(Duration::from_secs(5), |editor| {
            !editor.interaction_blocked()
        });
        let after = app.read(|editor| {
            let negative = editor.input().negative_input().unwrap();
            assert!(
                (negative.gamma_balance().offsets().unwrap().exp() - expected)
                    .abs()
                    .max_element()
                    < 1e-12
            );
            let mut expected = before.as_ref().clone();
            let Some(FilmInterpretation::Negative {
                material: Material::Colour { gamma_balance },
                ..
            }) = expected.input.film_interpretation_mut()
            else {
                unreachable!();
            };
            *gamma_balance = negative.gamma_balance();
            assert_eq!(*editor.document.accepted().project, expected);
            assert_eq!(editor.status.get(), "Gamma balance set");
            assert_eq!(
                editor.history_label(Direction::Undo),
                Some("Set gamma balance from patch")
            );
            editor.document.accepted().project.clone()
        });
        app.enter(|editor, cx| {
            editor.restore_history(Direction::Undo, cx);
            assert_eq!(editor.document.accepted().project, before);
            editor.restore_history(Direction::Redo, cx);
            assert_eq!(editor.document.accepted().project, after);
        });
    });
}

#[test]
fn another_edit_supersedes_submitted_calibration_before_resume_or_after_measurement() {
    let file = crate::raw_fixture::bayer_dng_with_rgb([7400, 8000, 8400]);
    for case in [PickerCase::Dmin, PickerCase::Gamma] {
        for after_work in [false, true] {
            let mut editor = setup(file.path().to_str().unwrap());
            let region = patch(&editor);
            if case == PickerCase::Gamma {
                let sample = measured_reference(&editor, region);
                let dmin = sample.mean * DVec3::new(0.8, 1., 1.25).exp();
                editor.set_dmin(Some(dmin));
                let negative = editor.input().negative_input().unwrap();
                let balance = sample
                    .span_balance(negative.calibration, negative.capture_setup().unwrap())
                    .unwrap();
                assert_ne!(balance, editor.gamma_balance());
            } else {
                editor.set_dmin(None);
                editor.document.view().set_source(true);
            }
            let gate = measurement::testing::Gate::after_work();
            editor
                .document
                .viewer
                .visit
                .measurement_gate
                .replace(Some(gate.clone()));
            with_application(editor, |app| {
                app.enter(|editor, cx| {
                    let earlier = editor.edit_project("Earlier").unwrap();
                    editor.begin_test_picker(case, cx);
                    let writer = editor.document.editing.writer();
                    assert!(writer.owns(&earlier));
                    editor.set_test_pick_region(Some(region));
                    editor.apply_pick(cx);
                    assert!(!writer.owns(&earlier));
                });
                let late = after_work.then(|| gate.next(app));
                let changed = app.read(|editor| {
                    editor.commit_project(editor.preview_exposure()).unwrap();
                    editor.history_snapshot()
                });
                if let Some(late) = late {
                    late.run();
                }
                app.run_until(Duration::from_secs(5), |editor| {
                    editor.picker_task(case).unwrap().is_finished()
                });
                app.read(|editor| {
                    assert_eq!(editor.history_snapshot(), changed);
                    assert_eq!(editor.history_label(Direction::Undo), Some("Exposure"));
                    assert_eq!(
                        editor.document.view().showing_source(),
                        case == PickerCase::Dmin
                    );
                });
            });
        }
    }
}

#[test]
fn gamma_picker_rejects_lighter_patches_and_out_of_range_balance_without_editing() {
    let file = crate::raw_fixture::bayer_dng_with_rgb([350, 600, 450]);
    for (spans, reason) in [
        (DVec3::splat(-0.001), "denser than film base"),
        // Keep the corrected spans positive but with a red/blue ratio beyond
        // the balance limit. A more extreme camera cast can erase a span.
        (DVec3::new(0.45, 1.2, 2.4), "outside the supported range"),
    ] {
        let mut editor = setup(file.path().to_str().unwrap());
        let region = patch(&editor);
        let dmin = measured_reference(&editor, region).mean * spans.exp();
        editor.load_input(Calibration { dmin }.into());
        editor
            .document
            .fixture()
            .project
            .input
            .scan_mut()
            .unwrap()
            .capture_setup = crate::processing::CaptureSetup::CameraRgb {};
        editor
            .document
            .fixture()
            .project
            .input
            .film_baseline_mut()
            .unwrap()
            .wb
            .warmth = 0.2;
        let before = editor.document.accepted().project.clone();
        let undo = editor.history_label(Direction::Undo).map(str::to_owned);
        with_application(editor, |app| {
            app.enter(|editor, cx| editor.begin_test_picker(PickerCase::Gamma, cx));
            app.pump();
            app.enter(|editor, cx| {
                editor.set_test_pick_region(Some(region));
                editor.apply_pick(cx);
            });
            app.run_until(Duration::from_secs(5), |editor| {
                !editor.interaction_blocked()
            });
            app.read(|editor| {
                assert!(editor.status.get().contains(reason), "{}", editor.status);
                assert_eq!(editor.document.accepted().project, before);
                assert_eq!(editor.history_label(Direction::Undo), undo.as_deref());
            });
        });
    }
}
