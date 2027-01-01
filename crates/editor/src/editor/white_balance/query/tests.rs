use super::*;
use crate::{
    adjustment_layers::AdjustmentLayerCoverage,
    geometry::{SourcePoint, SourceRegion},
};
use glam::DVec3;

#[test]
fn layer_picks_ignore_weight_but_grading_applies_it_at_original_pixel_centres() {
    let file = crate::raw_fixture::bayer_dng_with_rgb([350, 600, 450]);
    let editor = crate::editor::tests::accepted_input(
        crate::editor::tests::authored_fixture(&[file.path().to_str().unwrap()]),
        InputSettings::Digital {},
    );
    let gpu = measurement::query_gpu(editor.gpu.as_ref()).unwrap();
    let ready = editor.document.view().loaded().unwrap();
    let document = editor.document.accepted();
    let id = editor.document.view().id().unwrap();
    let patch = SourceRegion {
        x: ready.area().x + 8,
        y: ready.area().y + 8,
        width: 32,
        height: 32,
    };
    let coverage = Coverage::rectangle(patch);
    let mut recipe = editor.document.photograph().unwrap();
    let source = &recipe.neutral.source;
    let samples = Samples::new(gpu, source, coverage, &|| false).unwrap();
    let light = source.original(&ready, None).unwrap();
    let pick = |recipe: &ImageRecipe| {
        layer(
            gpu,
            &ready,
            document.exposure_slot(id).get(),
            None,
            coverage,
            LayerInput::new(recipe.clone(), 0),
            &|| false,
        )
        .unwrap()
    };
    let global = pick(&recipe);
    let baseline = graph::measured_baseline(light.clone(), None, &recipe).unwrap();
    let input = samples.mean(baseline, &|| false).unwrap();
    let chroma = |rgb: DVec3| (rgb - DVec3::splat(rgb.y)).abs().max_element() / rgb.y;
    assert!(chroma(input) > 0.01);
    assert!(chroma(crate::color::wb_matrix(global).unwrap() * input) < 2e-6);

    let center = [
        f64::from(patch.x) + f64::from(patch.width) / 2.,
        f64::from(patch.y) + f64::from(patch.height) / 2.,
    ];
    let linear = AdjustmentLayerCoverage::Linear {
        start: SourcePoint([f64::from(patch.x), center[1]]),
        end: SourcePoint([f64::from(patch.x + patch.width), center[1]]),
    };
    let radial = AdjustmentLayerCoverage::Radial {
        center: SourcePoint(center),
        radii: [24., 16.],
        angle: 0.3,
        feather: 1.,
    };
    for (mask, invert, strength, enabled) in [
        (AdjustmentLayerCoverage::Global {}, false, 1., true),
        (AdjustmentLayerCoverage::Global {}, false, 0.2, true),
        (linear, true, 0.7, true),
        (radial, false, 0.65, true),
        (radial, true, 0.8, false),
        (AdjustmentLayerCoverage::Global {}, true, 0.8, true),
        (linear, false, 0., true),
    ] {
        let mut selected = AdjustmentLayer {
            mask,
            invert,
            strength,
            enabled,
            grade: GradeSettings::default(),
        };
        recipe.grade = GradingSnapshot::new(vec![selected]).unwrap();
        selected.grade.wb = pick(&recipe);
        assert_eq!(selected.grade.wb, global, "{selected:?}");

        recipe.grade = GradingSnapshot::new(vec![selected]).unwrap();
        let image = graph::measured_grade(
            &gpu.evaluation.device().limits(),
            light.clone(),
            None,
            &recipe,
        )
        .unwrap();
        let mut count = 0;
        let mut range = [1_f64, 0_f64];
        samples
            .read(image, &|| false, |point, pixel, _| {
                let weight = selected
                    .weight(SourcePoint(point.map(|v| f64::from(v) + 0.5)))
                    .unwrap();
                range[0] = range[0].min(weight);
                range[1] = range[1].max(weight);

                // The uniform patch receives a fraction of the WB controls, not a
                // blend of corrected and uncorrected pixels.
                let weighted = Balance {
                    warmth: global.warmth * weight,
                    tint: global.tint * weight,
                };
                let expected = crate::color::wb_matrix(weighted).unwrap() * input;
                let actual = DVec3::new(pixel[0].into(), pixel[1].into(), pixel[2].into());
                assert!(
                    (actual - expected).abs().max_element() / input.max_element() < 2e-6,
                    "{selected:?} {point:?}: {actual:?} != {expected:?}"
                );
                count += 1;
                Ok(())
            })
            .unwrap();
        assert_eq!(count, patch.width * patch.height);
        if !enabled || strength == 0. {
            assert_eq!(range, [0.; 2]);
        } else if matches!(mask, AdjustmentLayerCoverage::Global {}) {
            assert_eq!(range, [if invert { 0. } else { strength }; 2]);
        } else {
            assert!(range[1] - range[0] > 0.1, "gradient must vary across patch");
        }
    }
}

#[test]
fn film_and_layer_picks_apply_the_scan_correction_once() {
    let file = crate::raw_fixture::bayer_dng_with_rgb([16000; 3]);
    let mut editor = crate::editor::tests::authored_fixture(&[file.path().to_str().unwrap()]);
    let gain = DVec3::new(0.9375, 1., 1.);
    let map =
        crate::flat_field::FlatField::from_nodes([0, 0, 64, 64], [2, 2], vec![gain; 4]).unwrap();
    let correction = crate::flat_field::FlatFieldSettings::new("reference.dng", Arc::new(map));

    let mut pick = |dmin, correction| {
        let mut input = InputSettings::negative(crate::processing::Calibration { dmin });
        *input.flat_field_mut().unwrap() = correction;
        editor.load_input(input);
        let context = pollster::block_on(editor.capture_source_context().unwrap()).unwrap();
        let field = context.correction.gpu().unwrap();
        let recipe = editor.document.photograph().unwrap();
        let coverage = Coverage::rectangle(recipe.neutral.source.area());
        let gpu = editor.gpu.as_ref().unwrap();
        let film = baseline(
            gpu,
            &context.pixels,
            None,
            field.clone(),
            coverage,
            recipe.clone(),
            &|| false,
        )
        .unwrap();
        let photo = layer(
            gpu,
            &context.pixels,
            None,
            field,
            coverage,
            LayerInput::new(recipe, 0),
            &|| false,
        )
        .unwrap_or_else(|error| panic!("Dmin {dmin:?}, Film {film:?}: {error}"));
        [film, photo]
    };

    // The same red gain on light and film base preserves their density ratio.
    let dmin = DVec3::splat(0.5);
    let original = pick(dmin, None);
    let changed_base = pick(dmin * gain, None);
    let corrected = pick(dmin * gain, Some(correction));
    for ((before, changed), after) in original.into_iter().zip(changed_base).zip(corrected) {
        let difference = |pick: Balance| {
            (before.warmth - pick.warmth)
                .abs()
                .max((before.tint - pick.tint).abs())
        };
        assert!(difference(changed) > 0.001);
        assert!(difference(after) < 2e-6, "{before:?} vs {after:?}");
    }
}

#[test]
fn layer_queries_cancel_without_poisoning_later_queries() {
    let editor = crate::editor::tests::accepted_input(
        crate::editor::tests::authored_fixture(&["patches.dng"]),
        InputSettings::Digital {},
    );
    let gpu = measurement::query_gpu(editor.gpu.as_ref()).unwrap();
    let ready = editor.document.view().loaded().unwrap();
    let document = editor.document.accepted();
    let id = editor.document.view().id().unwrap();
    let area = ready.area();
    let coverage = Coverage::rectangle(SourceRegion {
        x: area.x + area.width / 3,
        y: area.y + area.height / 3,
        width: area.width / 3,
        height: area.height / 3,
    });
    let pick = |cancelled: &dyn Fn() -> bool| {
        layer(
            gpu,
            &ready,
            document.exposure_slot(id).get(),
            None,
            coverage,
            LayerInput::capture(&editor).unwrap(),
            cancelled,
        )
    };
    assert!(matches!(pick(&|| true), Err(Error::Cancelled)));
    let checks = std::cell::Cell::new(0);
    assert!(matches!(
        pick(&|| {
            checks.set(checks.get() + 1);
            checks.get() > 5
        }),
        Err(Error::Cancelled)
    ));
    assert_ne!(pick(&|| false).unwrap(), Balance::default());
}

#[test]
fn white_balance_queries_include_black_camera_samples_in_a_usable_patch() {
    let file = crate::raw_fixture::bayer_dng_with_as_shot_samples([1; 3], |x, y| {
        if (20..36).contains(&x) && (20..36).contains(&y) {
            [0; 3]
        } else {
            [1800, 2000, 2200]
        }
    });
    let path = file.path().to_str().unwrap();
    let dmin = DVec3::splat(0.5);
    let negative = InputSettings::negative(crate::processing::Calibration { dmin });

    for input in [InputSettings::Digital {}, negative] {
        let editor = crate::editor::tests::authored_fixture(&[path]);
        let editor = if input.is_negative() {
            let mut editor = editor;
            editor.load_input(input.clone());
            editor
        } else {
            crate::editor::tests::accepted_input(editor, input.clone())
        };
        let gpu = measurement::query_gpu(editor.gpu.as_ref()).unwrap();
        let context = editor.source_context().unwrap();
        let scan = context.pixels;
        let available = context.reference.as_ref();
        let coverage = Coverage::rectangle(scan.area());
        let sampled = crate::scan::ImageSource::new(
            &scan,
            &input,
            available.map(|reference| reference.ev()),
            None,
            &gpu.evaluation,
            &gpu.queue,
        )
        .unwrap();
        let camera = crate::scan::CameraReference::new(&scan, &gpu.evaluation, &gpu.queue).unwrap();
        let mut working_sum = DVec3::ZERO;
        let mut lit_sum = DVec3::ZERO;
        let mut black = false;
        for (point, area) in coverage.pixels(scan.area()).unwrap() {
            let rgb = sampled.sample(point).unwrap() * area;
            working_sum += rgb;
            if camera.sample(point).unwrap() == DVec3::ZERO {
                black = true;
            } else {
                lit_sum += rgb;
            }
        }
        assert!(black && lit_sum.max_element() > 0.);
        let recipe = editor.document.photograph().unwrap();
        let roll_balance = baseline(
            gpu,
            &scan,
            available,
            None,
            coverage,
            recipe.clone(),
            &|| false,
        )
        .unwrap();
        let layer_balance = layer(
            gpu,
            &scan,
            available,
            None,
            coverage,
            LayerInput::new(recipe, 0),
            &|| false,
        )
        .unwrap();

        for actual in [roll_balance, layer_balance] {
            let wb = crate::color::wb_matrix(actual).unwrap();
            let relative_chroma =
                |rgb: DVec3| (rgb - DVec3::splat(rgb.y)).abs().max_element() / rgb.y;
            assert!(
                relative_chroma(wb * working_sum) < 2e-6,
                "{input:?}: {actual:?}"
            );
            if input.is_negative() {
                assert!(
                    relative_chroma(wb * lit_sum) > 2e-6,
                    "negative inversion maps black sites to light that changes the fit"
                );
            }
        }
    }
}

#[test]
fn white_balance_queries_keep_signed_working_light_and_recorded_hdr_exposure() {
    let file = crate::raw_fixture::bayer_dng_with_camera(
        [260, 1000, 600],
        glam::DMat3::IDENTITY.to_cols_array(),
    );
    let editor = crate::editor::tests::accepted_input(
        crate::editor::tests::authored_fixture(&[file.path().to_str().unwrap()]),
        InputSettings::Digital {},
    );
    let gpu = measurement::query_gpu(editor.gpu.as_ref()).unwrap();
    let area = editor.document.view().loaded().unwrap().area();
    let coverage = Coverage::rectangle(SourceRegion {
        x: area.x + 8,
        y: area.y + 8,
        width: 32,
        height: 32,
    });

    for ev in [0., 8.] {
        let scan = editor.source_context().unwrap().pixels;
        let scan_reference = Some(crate::exposure_reference::ReferenceExposure::Matched(
            crate::exposure_reference::StartingExposure {
                ev,
                samples: 1024,
                spread: 0.,
            },
        ));
        let working = crate::scan::ImageSource::new(
            &scan,
            InputSettings::Digital {},
            scan_reference.as_ref().map(|reference| reference.ev()),
            None,
            &gpu.evaluation,
            &gpu.queue,
        )
        .unwrap()
        .sample([area.x + 16, area.y + 16])
        .unwrap();
        assert!(
            working.min_element() < 0.,
            "the fixture must exercise signed working RGB: {working:?}"
        );
        if ev != 0. {
            assert!(
                working.max_element() > 1.,
                "the recorded exposure must exercise HDR light: {working:?}"
            );
        }
        let mut recipe = editor.document.photograph().unwrap();
        recipe.neutral.interpretation = crate::image_recipe::Interpretation::Digital {
            reference: scan_reference.clone(),
        };
        let roll_balance = baseline(
            gpu,
            &scan,
            scan_reference.as_ref(),
            None,
            coverage,
            recipe.clone(),
            &|| false,
        )
        .unwrap();
        let layer_balance = layer(
            gpu,
            &scan,
            scan_reference.as_ref(),
            None,
            coverage,
            LayerInput::new(recipe, 0),
            &|| false,
        )
        .unwrap();

        for actual in [roll_balance, layer_balance] {
            let neutral = crate::color::wb_matrix(actual).unwrap() * working;
            assert!(
                (neutral - DVec3::splat(neutral.y)).abs().max_element()
                    / neutral.abs().max_element()
                    < 2e-6,
                "{actual:?} {neutral:?}"
            );
        }
    }
}
