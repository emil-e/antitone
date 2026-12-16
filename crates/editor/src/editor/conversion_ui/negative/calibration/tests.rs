use super::*;
use crate::project_fixtures::ProjectFixture;
use crate::{
    application::test_support::with_application,
    editor::{PickerCase, history::Direction},
    processing::Calibration,
    raw::Rect,
};
use std::time::Duration;

fn setup(path: &str) -> Editor {
    let mut editor = crate::editor::tests::authored_fixture(&[path]);
    editor.load_input(
        Calibration {
            dmin: DVec3::splat(0.2),
        }
        .into(),
    );
    editor.document.source = false;
    editor
}

fn patch(editor: &Editor) -> crate::coverage::Coverage {
    let area = editor.document.visit.canvas.ready.as_ref().unwrap().area();
    crate::coverage::Coverage::rectangle(Rect {
        x: area.x + 8,
        y: area.y + 8,
        width: 32,
        height: 32,
    })
}

fn measured_reference(editor: &Editor, region: crate::coverage::Coverage) -> DVec3 {
    let context = editor.source_context().unwrap();
    let reference = crate::sampling::camera::reference_coverage(
        &context.source,
        context.correction.map().map(std::sync::Arc::as_ref),
        region,
    )
    .unwrap();
    let actual = query::reference(
        measurement::query_gpu(editor.gpu.as_ref()).unwrap(),
        &editor
            .document
            .visit
            .canvas
            .ready
            .as_ref()
            .unwrap()
            .developed,
        None,
        region,
        &|| false,
    )
    .unwrap();
    assert!((actual - reference).abs().max_element() / reference.abs().max_element() < 2e-6);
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
        let source = &editor
            .document
            .visit
            .canvas
            .ready
            .as_ref()
            .unwrap()
            .developed;
        let area = source.area();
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
        let measured = query::reference(
            gpu,
            source,
            Some(std::sync::Arc::new(field)),
            patch(&editor),
            &|| false,
        );
        if code == 0 {
            assert!(matches!(measured, Err(crate::Error::UnusableSample(_))));
        } else {
            let expected = DVec3::splat(0.25 / 65535.);
            assert!((measured.unwrap() - expected).abs().max_element() < 1e-11);
        }
    }
}

#[test]
fn film_base_pick_enables_negative_and_is_the_only_edit() {
    let file =
        crate::raw_fixture::bayer_dng_with_as_shot_samples([2, 1, 1], |_, _| [350, 600, 450]);
    let mut editor = setup(file.path().to_str().unwrap());
    editor.set_dmin(None);
    editor.document.source = true;
    editor.source_white_balance = crate::raw::SourceWhiteBalance::AsShot;
    editor.source_exposure = 2.;
    let region = patch(&editor);
    let measured = measured_reference(&editor, region);
    let before = editor.document.state.project.clone();
    let mut expected = before.as_ref().clone();
    expected.set_dmin(Some(measured.to_array()));

    with_application(editor, |app| {
        app.enter(|editor, cx| editor.begin_test_picker(PickerCase::Dmin, cx));
        app.pump();
        app.read(|editor| {
            assert_eq!(editor.document.state.project, before);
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
            assert_eq!(*editor.document.state.project, expected);
            assert_eq!(
                editor.history_label(Direction::Undo),
                Some("Calibration pick")
            );
            assert!(editor.test_pick().is_none());
            assert!(!editor.document.source);
            assert_eq!(
                editor.source_white_balance,
                crate::raw::SourceWhiteBalance::AsShot
            );
            assert_eq!(editor.source_exposure, 2.);
            editor
                .prepared_positive_recipe(editor.input(), editor.photo_settings())
                .unwrap();
        });
        app.enter(|editor, cx| {
            editor.restore_history(Direction::Undo, cx);
            assert_eq!(editor.document.state.project, before);
            assert!(editor.calibration().is_none());
            editor.restore_history(Direction::Redo, cx);
            assert_eq!(*editor.document.state.project, expected);
        });
    });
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
    let camera = measured_reference(&editor, region);
    // Geometric mean of these density spans is one. Balanced channel gammas
    // are therefore the authored common gamma multiplied by the spans.
    let spans = DVec3::new(0.8, 1., 1.25);
    let dmin = camera * spans.exp();
    editor.load_input(Calibration { dmin }.into());
    editor.set_gamma(0.92);
    editor
        .document
        .project
        .input
        .film_baseline_mut()
        .unwrap()
        .exposure = 0.5;
    editor
        .document
        .project
        .input
        .film_baseline_mut()
        .unwrap()
        .wb
        .warmth = 0.2;
    editor.set_test_photo_settings(|photo| photo.wb.tint = 0.2);
    let before = editor.document.state.project.clone();
    let input = editor.input();

    let mut edit = editor.edit_project("Dmin").unwrap();
    let changed = dmin * DVec3::new(1.1, 0.9, 1.);
    edit.update(|project| project.set_dmin(Some(changed.to_array())));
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
                (negative.channel_gammas().unwrap() - spans * 0.92)
                    .abs()
                    .max_element()
                    < 1e-12
            );
            let mut expected = before.as_ref().clone();
            let Some(FilmInterpretation::Negative { gamma_balance, .. }) =
                expected.input.film_interpretation_mut()
            else {
                unreachable!();
            };
            *gamma_balance = negative.gamma_balance;
            assert_eq!(*editor.document.state.project, expected);
            assert_eq!(editor.status, "Gamma balance set");
            assert_eq!(
                editor.history_label(Direction::Undo),
                Some("Set gamma balance from patch")
            );
            editor.document.state.project.clone()
        });
        app.enter(|editor, cx| {
            editor.restore_history(Direction::Undo, cx);
            assert_eq!(editor.document.state.project, before);
            editor.restore_history(Direction::Redo, cx);
            assert_eq!(editor.document.state.project, after);
        });
    });
}

#[test]
fn gamma_picker_rejects_lighter_patches_and_out_of_range_balance_without_editing() {
    let file = crate::raw_fixture::bayer_dng_with_rgb([350, 600, 450]);
    for (spans, reason) in [
        (DVec3::splat(-0.001), "denser than film base"),
        (DVec3::new(0.1, 1., 4.), "outside the supported range"),
    ] {
        let mut editor = setup(file.path().to_str().unwrap());
        let region = patch(&editor);
        let dmin = measured_reference(&editor, region) * spans.exp();
        editor.load_input(Calibration { dmin }.into());
        editor
            .document
            .project
            .input
            .film_baseline_mut()
            .unwrap()
            .wb
            .warmth = 0.2;
        let before = editor.document.state.project.clone();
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
                assert!(editor.status.contains(reason), "{}", editor.status);
                assert_eq!(editor.document.state.project, before);
                assert_eq!(editor.history_label(Direction::Undo), undo.as_deref());
            });
        });
    }
}
