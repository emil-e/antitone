use super::*;
use crate::photographic::parameters::ProcessingParameters;

#[test]
fn authored_roll_runs_the_editor_worker_and_preserves_failure_cancel_and_save_open_state() {
    pollster::block_on(async {
        let root =
            PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../..")).join("tests/fixtures/raw");
        let instance = crate::gpu::instance();
        let adapter = instance
            .request_adapter(&Default::default())
            .await
            .expect("authored worker test requires Metal");
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let mut editor = Editor::new(&device, &queue);
        // Thumbnail scheduling is separate; this worker test must not touch the user's disk cache.
        editor.document.thumbnails =
            (Thumbnails::default()).with_sources(editor.document.cache.clone());
        editor = crate::editor::tests::complete_document_operation(
            editor,
            Duration::from_secs(60),
            |editor, cx| {
                editor.add_raws(vec![root.join("roll-0.dng"), root.join("roll-1.dng")], cx)
            },
        );
        assert!(
            editor.document.visit.canvas.ready.is_some(),
            "{}",
            editor.status
        );
        assert_eq!(editor.document.state.project.sources.len(), 2);
        let selected = editor.document.visit.current_source;
        editor.set_dmin(Some(DVec3::splat(0.8)));
        editor.set_gamma(0.7);
        editor.set_test_photo_settings(|photo| photo.exposure = 0.75);
        editor
            .document
            .project
            .input
            .scan_orientation_mut()
            .unwrap()
            .turn_clockwise();
        editor.photo_orientation_mut().flip_horizontal = true;
        *editor.photo_crop_mut() = Some(crate::crop::Crop {
            center: [256., 256.],
            size: [288, 288],
            angle: 0.05,
        });
        let before = editor.document.state.project.clone();
        editor = click_analyze(editor, Duration::from_secs(60), |editor| {
            testing::AuthoredRebate::Roll.install(editor);
            let review = editor.document.analysis_review_mut().unwrap();
            let picture = Coverage::rectangle(rect([96, 96, 320, 320]));
            for entry in &mut review.approved.entries {
                entry.areas.edit_picture(picture);
            }
        });
        assert!(editor.status.starts_with("Analyzed 2"), "{}", editor.status);
        assert_eq!(editor.document.visit.current_source, selected);
        assert_eq!(editor.gamma(), 0.7);
        assert_eq!(Some(editor.response()), Editor::response_of(&before.input));
        assert_eq!(
            editor.document.state.project.input.scan_orientation(),
            before.input.scan_orientation()
        );
        for (source, prior) in editor
            .document
            .state
            .project
            .sources
            .iter()
            .zip(&before.sources)
        {
            assert_eq!(source.orientation, prior.orientation);
            assert_eq!(source.crop, prior.crop);
            if Some(prior.id) == selected {
                assert_eq!(
                    prior.adjustment_layers.as_ref().unwrap().records()[0]
                        .adjustment
                        .photo
                        .exposure,
                    0.75
                );
            }
            assert_eq!(
                source.adjustment_layers.as_ref().unwrap().records()[0]
                    .adjustment
                    .photo,
                AdjustmentLayerSettings::default()
            );
        }
        let expected = 3000. / 4031.;
        assert!(
            editor
                .document
                .project
                .dmin()
                .unwrap()
                .iter()
                .all(|v| (v - expected).abs() <= 2. / 65535.)
        );
        let accepted = crate::editor::tests::project_for_save(&editor.document.capture());
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("authored-roll.antitone.json");
        editor = crate::editor::tests::complete_document_operation(
            editor,
            Duration::from_secs(60),
            |editor, cx| editor.save_project(path.clone(), crate::project::Save::New, None, cx),
        );
        assert!(!editor.document.dirty(), "{}", editor.status);
        editor = crate::editor::tests::complete_document_operation(
            editor,
            Duration::from_secs(60),
            |editor, cx| editor.open_project(path, cx),
        );
        assert_eq!(editor.document.state.project, accepted);
        let sparse = editor.document.state.project.clone();
        editor = click_analyze(editor, Duration::from_secs(60), |editor| {
            for entry in &mut editor
                .document
                .analysis_review_mut()
                .unwrap()
                .approved
                .entries
            {
                entry
                    .areas
                    .edit_picture(Coverage::rectangle(rect([96, 96, 8, 8])));
            }
        });
        assert!(
            editor.status.contains("picture samples"),
            "{}",
            editor.status
        );
        assert_eq!(editor.document.state.project, sparse);
        let unvisited = editor.document.state.project.sources[1].id;
        let original_path = editor
            .document
            .project
            .source(unvisited)
            .unwrap()
            .path
            .clone();
        editor.document.project.source_mut(unvisited).unwrap().path = "unavailable.dng".into();
        let incompatible = editor.document.state.project.clone();
        editor = wait_with_limit(editor, Duration::from_secs(60), |e, cx| {
            e.begin_analysis(cx);
            assert!(e.interaction_blocked() && e.analysis_fitting());
        });
        assert!(editor.status.contains("failed"), "{}", editor.status);
        assert_eq!(editor.document.state.project, incompatible);
        editor.document.project.source_mut(unvisited).unwrap().path = original_path;
        let before_cancel = editor.document.state.project.clone();
        editor = wait_with_limit(editor, Duration::from_secs(60), |e, cx| {
            e.begin_analysis(cx);
            assert!(e.analysis_fitting() && e.interaction_blocked());
            e.cancel_analysis();
        });
        assert!(!editor.analysis_fitting());
        assert!(!editor.interaction_blocked());
        assert_eq!(editor.status, "Analysis cancelled");
        assert_eq!(editor.document.state.project, before_cancel);
        assert!(editor.document.visit.canvas.ready.is_some());
    });
}

fn state() -> Editor {
    let mut editor = Editor::state();
    let id = editor
        .document
        .register_with_development(
            Source {
                starting_ev: None,

                id: SourceId(0),
                path: "scene.ARW".into(),

                adjustment_layers: Some(crate::project::AdjustmentLayers::with_default_global()),
                repairs: Default::default(),
                orientation: Some(Default::default()),
                crop: None,
            },
            [12, 12, 800, 600],
            [1.; 4],
        )
        .unwrap();
    editor.document.visit.current_source = Some(id);
    editor.set_gamma(0.9);
    editor
        .document
        .project
        .input
        .film_baseline_mut()
        .unwrap()
        .exposure = 0.;
    editor.set_test_photo_settings(|photo| photo.exposure = 1.23456789);
    editor.set_test_photo_settings(|photo| {
        photo.wb = Balance {
            warmth: 0.3,
            tint: -0.2,
        }
    });
    editor.set_test_photo_settings(|photo| photo.contrast = 0.8);
    editor.set_test_photo_settings(|photo| photo.pivot = 0.3);
    editor.set_test_photo_settings(|photo| photo.tone_colour_preservation = 0.4);
    editor.set_test_photo_settings(|photo| photo.saturation = 1.2);
    editor.set_test_photo_settings(|photo| photo.vibrance = 0.6);
    editor
        .document
        .project
        .input
        .film_baseline_mut()
        .unwrap()
        .wb = Balance {
        warmth: 0.2,
        tint: -0.1,
    };
    editor
        .document
        .project
        .input
        .scan_orientation_mut()
        .unwrap()
        .turn_clockwise();
    editor.photo_orientation_mut().flip_horizontal = true;
    *editor.photo_crop_mut() = Some(crate::crop::Crop {
        center: [412., 312.],
        size: [600, 400],
        angle: 0.1,
    });
    editor
}

fn capture_request(editor: &Editor) -> Request {
    testing::reviewed(editor.document.capture(), |_| Areas::default())
}

pub(super) fn outcome(document: &Document) -> Outcome {
    let project = &document.project;
    let layers = project
        .sources
        .iter()
        .enumerate()
        .map(|(index, source)| {
            let mut layers = source.adjustment_layers.clone().unwrap();
            layers
                .edit(layers.records()[0].id, |layer| {
                    layer.photo = AdjustmentLayerSettings {
                        exposure: if index == 0 { 0.4 } else { -0.4 },
                        ..Default::default()
                    }
                })
                .unwrap();
            (source.id, layers)
        })
        .collect();
    Outcome {
        grade: Grade {
            calibration: crate::processing::Calibration {
                dmin: DVec3::new(0.8, 0.4, 0.2),
            },
            gamma_balance: Balance {
                warmth: 0.1,
                tint: -0.05,
            },
            roll_wb: Balance {
                warmth: -0.2,
                tint: 0.1,
            },
            layers,
        },
        frames: project.sources.len(),
        wb_rejections: Vec::new(),
    }
}

#[test]
fn partial_shared_wb_contribution_is_reported_without_omitting_the_photo() {
    let mut editor = state();
    let mut second = editor.document.project.sources[0].clone();
    second.id = SourceId(0);
    second.path = "second.ARW".into();
    editor.document.project.add_source(second).unwrap();
    let request = capture_request(&editor);
    let mut result = outcome(&request.document);
    let rejected = request.document.project.sources[1].id;
    result.wb_rejections.push((
        rejected,
        "WB correction is outside the control range".into(),
    ));
    let expected = result.project(&request.document.project);
    editor.accept_analysis(
        &request,
        Ok(Some(Box::new(result))),
        false,
        &crate::application::UiContext::render_only(),
    );
    assert_eq!(editor.document.project, expected);
    assert!(editor.document.project.contains_source(rejected));
    assert!(editor.status.contains("1/2"), "{}", editor.status);
}

#[test]
fn analysis_publication_and_history_preserve_a_treatment_accepted_after_fit_capture() {
    use crate::looks::{LookAsset, Lut3D, material, monochrome};
    let editor = state();
    let paper_a = monochrome::Paper::default();
    let paper_b = monochrome::Paper::from_id("foma_fomabrom_variant_glossy_filter_2").unwrap();
    let install = |editor: &mut Editor, paper: monochrome::Paper, value| {
        let selection = material::Selection::Monochrome(paper.into());
        let asset = Arc::new(LookAsset::new(
            selection.name(),
            Arc::new(Lut3D::new(2, [0.; 3], [1.; 3], vec![[value; 3]; 8]).unwrap()),
        ));
        let mut edit = editor.edit_document("Film & paper").unwrap();
        edit.update(|document| {
            document
                .project
                .set_film_and_paper(Some((selection.record(), asset.clone())))
        });
        editor.commit_document(edit).unwrap();
        (selection.record(), asset.id())
    };
    crate::application::test_support::with_application(editor, |app| {
        app.update(|e| install(e, paper_a, 0.3));
        let request = app.read(capture_request);
        let fitted = outcome(&request.document);
        let before_fit = request.document.project.input.film_baseline();
        let fitted_roll = crate::processing::FilmBaseline {
            wb: fitted.grade.roll_wb,
            exposure: 0.,
        };
        assert_ne!(before_fit, fitted_roll);
        let (record, lut) = app.update(|e| install(e, paper_b, 0.7));
        app.enter(|e, cx| e.accept_analysis(&request, Ok(Some(Box::new(fitted))), false, cx));
        let assert_treatment = |e: &Editor, roll| {
            assert_eq!(e.document.project.input.film_baseline(), roll);
            assert_eq!(e.document.project.rendering.look.as_ref(), Some(&record));
            assert_eq!(e.document.project.film_and_paper_asset().unwrap().id(), lut);
            assert!(e.document.project.unavailable_film_and_paper().is_none());
        };
        app.read(|e| assert_treatment(e, fitted_roll));
        app.enter(|e, cx| e.restore_history(history::Direction::Undo, cx));
        app.read(|e| assert_treatment(e, before_fit));
        app.enter(|e, cx| e.restore_history(history::Direction::Redo, cx));
        app.read(|e| assert_treatment(e, fitted_roll));
    });
}

#[test]
fn one_complete_reply_reinitializes_all_grades_including_authored_zero_preserving_geometry() {
    let mut editor = state();
    editor
        .document
        .project
        .input
        .film_baseline_mut()
        .unwrap()
        .exposure = 2.1;
    let mut second = editor.document.state.project.sources[0].clone();
    second.id = SourceId(0);
    second.path = "second.ARW".into();
    let layers = second.adjustment_layers.as_mut().unwrap();
    layers
        .edit(layers.records()[0].id, |layer| layer.photo.exposure = 0.)
        .unwrap();
    editor.document.state.project.add_source(second).unwrap();
    let before = editor.document.state.project.clone();
    editor.document.visit.canvas.viewport.zoom = Some(1.7);
    let area = rect([12, 12, 800, 600]);
    let composition = Composition::new(area, Default::default(), Default::default()).unwrap();
    let frame = crate::frame_raster::FrameRaster::full(composition).unwrap();
    let inspection =
        crate::rendering::preview::PhotographRequest::inspection(ProcessingParameters::source())
            .unwrap();
    let target = editor.document.target();
    editor
        .document
        .visit
        .working_view
        .observe(frame, inspection, target);
    assert!(editor.document.visit.working_view.revision().is_some());
    let view = ViewRequest {
        area,
        output: [32, 24],
        frame: None,
    };
    let original_demand = super::super::original_view::Demand {
        capture: crate::rendering::preview::PhotographRequest::Recipe(Arc::new(
            editor
                .positive_recipe(&editor.document.project.input, editor.photo_settings())
                .unwrap(),
        )),
        target,
        view: Some(view),
        composition,
        source: source::Context {
            source: super::super::tests::developed_fixture(),
            reference: None,
            correction: Default::default(),
        },
    };
    editor
        .document
        .visit
        .canvas
        .original
        .observe(original_demand.clone());
    let original_revision = editor.document.visit.canvas.original.continuation();
    editor.document.visit.canvas.original.start_fixture(view);
    let request = capture_request(&editor);
    let result = outcome(&request.document);
    let expected = result.project(&request.document.project);
    editor.accept_analysis(
        &request,
        Ok(Some(Box::new(result))),
        false,
        &crate::application::UiContext::render_only(),
    );
    assert!(!editor.interaction_blocked() && !editor.analysis_fitting());
    assert_eq!(editor.dmin().unwrap(), DVec3::new(0.8, 0.4, 0.2));
    assert_eq!(editor.document.project.input.film_baseline().exposure, 0.);
    assert_eq!(editor.gamma(), before.input.gamma());
    assert_eq!(Some(editor.response()), Editor::response_of(&before.input));
    assert_eq!(
        editor.document.project.input.film_baseline().wb,
        expected.input.film_baseline().wb
    );
    assert_eq!(
        editor.photo_settings(),
        expected.sources[0]
            .adjustment_layers
            .as_ref()
            .unwrap()
            .records()[0]
            .adjustment
            .photo
    );
    assert_ne!(
        editor.photo_settings(),
        before.sources[0]
            .adjustment_layers
            .as_ref()
            .unwrap()
            .records()[0]
            .adjustment
            .photo
    );
    assert_eq!(
        editor.document.state.project.sources[1]
            .adjustment_layers
            .as_ref()
            .unwrap()
            .records()[0]
            .adjustment
            .photo
            .exposure,
        -0.4
    );
    for (mut after, prior) in editor
        .document
        .project
        .sources
        .clone()
        .into_iter()
        .zip(&before.sources)
    {
        assert_eq!(
            after.adjustment_layers.as_ref().unwrap().records()[0]
                .adjustment
                .photo,
            AdjustmentLayerSettings {
                exposure: after.adjustment_layers.as_ref().unwrap().records()[0]
                    .adjustment
                    .photo
                    .exposure,
                ..AdjustmentLayerSettings::default()
            }
        );
        let layers = after.adjustment_layers.as_mut().unwrap();
        layers
            .edit(layers.records()[0].id, |layer| {
                layer.photo = prior.adjustment_layers.as_ref().unwrap().records()[0]
                    .adjustment
                    .photo
            })
            .unwrap();
        assert_eq!(&after, prior);
    }

    assert_eq!(editor.document.visit.canvas.viewport.zoom, Some(1.7));
    assert!(!editor.document.source);
    assert!(editor.document.visit.working_view.revision().is_none());
    assert!(editor.document.visit.working_view.displayed.is_none());
    assert_eq!(
        editor.document.visit.canvas.original.continuation(),
        original_revision
    );
    let original_demand = super::super::original_view::Demand {
        capture: crate::rendering::preview::PhotographRequest::Recipe(Arc::new(
            editor
                .positive_recipe(&editor.document.project.input, editor.photo_settings())
                .unwrap(),
        )),
        ..original_demand
    };
    editor
        .document
        .visit
        .canvas
        .original
        .observe(original_demand);
    assert!(editor.document.visit.canvas.original.wanted.is_some());
    assert!(editor.document.visit.canvas.original.settled().is_none());
    assert_ne!(
        editor.document.visit.canvas.original.continuation(),
        original_revision
    );
    assert!(!editor.document.visit.canvas.original.refining());
    assert!(original_revision.receive(Ok(None)).is_none());
    assert!(
        !editor.document.visit.canvas.original.refining()
            && editor.document.visit.canvas.original.settled().is_none()
    );
    assert!(editor.document.dirty());
    editor
        .document
        .project
        .input
        .film_baseline_mut()
        .unwrap()
        .exposure = 0.;
    editor.set_test_photo_settings(|photo| photo.exposure = 0.);
    editor.set_test_photo_settings(|photo| {
        photo.wb = Balance {
            warmth: 0.25,
            tint: -0.15,
        }
    });
    let manual_photo = editor.photo_settings();
    assert_eq!(editor.document.project.input.film_baseline().exposure, 0.); // Manual zero is not an auto-placement trigger.
    assert_eq!(editor.photo_settings(), manual_photo);
}

#[test]
fn failure_and_cancel_preserve_all_processing_state() {
    for mode in 0..2 {
        let mut editor = state();
        let before = editor.document.state.project.clone();
        let request = capture_request(&editor);
        let result = outcome(&request.document);
        editor.accept_analysis(
            &request,
            if mode == 0 {
                Err("sampling failed".into())
            } else {
                Ok(Some(Box::new(result)))
            },
            mode == 1,
            &crate::application::UiContext::render_only(),
        );
        assert_eq!(editor.document.state.project, before);
        assert_eq!(
            editor.document.project.input.film_baseline(),
            before.input.film_baseline()
        );
        assert_eq!(
            editor.photo_settings(),
            before.sources[0]
                .adjustment_layers
                .as_ref()
                .unwrap()
                .records()[0]
                .adjustment
                .photo
        );
        assert!(!editor.interaction_blocked());
    }
}

#[test]
fn failed_or_cancelled_analysis_preserves_grading_without_requesting_original_view_work() {
    for cancel in [false, true] {
        let mut editor = super::super::tests::authored_fixture(&["patches.dng"]);
        editor.document.project.input = super::super::tests::fixture()
            .document
            .project
            .input
            .clone();
        editor.document.source = false;
        crate::application::test_support::with_application(editor, |app| {
            let context = egui::Context::default();
            app.enter(|editor, cx| {
                for _ in 0..4 {
                    let mut output = context.run_ui(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(1100., 800.),
                            )),
                            ..Default::default()
                        },
                        |ui| editor.draw_ui(ui, cx),
                    );
                    output.textures_delta.clear();
                }
            });
            app.run_until(Duration::from_secs(15), |editor| {
                editor.document.visit.working_view.support_ready()
            });
            let (reply, before) = app.enter(|editor, cx| {
                let before = editor.document.state.project.clone();
                assert!(editor.document.visit.canvas.original.wanted.is_none());
                let reply = analysis::testing::fitting(editor);
                editor.begin_analysis(cx);
                if cancel {
                    editor.cancel_analysis();
                }
                (reply, before)
            });
            app.pump();
            reply
                .result
                .send(if cancel {
                    Ok(None)
                } else {
                    Err("sampling failed".into())
                })
                .ok()
                .unwrap();
            app.run_until(Duration::from_secs(15), |editor| {
                editor.document.analysis_operation().is_none()
            });
            app.read(|editor| {
                assert_eq!(editor.document.state.project, before);
                assert!(editor.document.visit.canvas.original.wanted.is_none());
                assert!(!editor.document.visit.canvas.original.refining());
                assert!(editor.document.visit.canvas.original.task.is_none());
            });
        });
    }
}

#[test]
fn mask_safety_distance_scales_with_the_active_scan() {
    use crate::{scan_regions::FilmSample, spatial_metadata::SamplingAreas};

    let mut stored = serde_json::to_value(SamplingAreas::default()).unwrap();
    stored["film_support"] = serde_json::json!({
        "size": [32, 24],
        "cells": format!("{}{}", "C".repeat(16), "X".repeat(16)).repeat(24),
    });
    let sampling: SamplingAreas = serde_json::from_value(stored).unwrap();
    for [width, height] in [[4320, 2880], [12240, 8160]] {
        let inset = sampling_inset(rect([0, 0, width, height]));
        let expected = 2. * f64::from(width) / 768.;
        assert!((0. ..1.).contains(&(inset - expected)));
        let active = [0, 0, width, height].into();
        let classify = sampling.film_classifier(active, inset).unwrap();
        let probe = |fraction: f64| {
            let x = (f64::from(width) * fraction).round() as u32;
            classify([x, height / 2, 1, 1].into())
        };
        assert_eq!(probe(0.498), FilmSample::Excluded);
        assert_eq!(probe(0.496), FilmSample::Clear);
    }
}

#[test]
fn nominal_picture_without_an_opening_uses_normal_inset_and_masks_film_samples() {
    use crate::spatial_metadata::{Input, Region, SamplingAreas, SourceRegions};
    let editor = state();
    let request = capture_request(&editor);
    let source = &request.document.project.sources[0];
    let active: Rect = request.document.fixture_area(source.id).into();
    let picture = Region::from_picture(
        &crate::scan_regions::PictureGeometry {
            size: [128, 96],
            angle: 0.,
            sides: [Some(12.), Some(116.), Some(12.), Some(84.)],
        },
        active,
        [true; 4],
    )
    .unwrap();
    let regions = SourceRegions {
        input: Input {
            source: source.id,
            source_path: source.path.clone(),
            development: crate::source::Development::synthetic(
                crate::source::DevelopmentWhiteBalance::Unity,
                [1.; 4],
                request.document.fixture_area(source.id),
                glam::DMat3::IDENTITY.to_cols_array_2d(),
            ),
            correction: None,
        },
        picture: Some(picture),
        observation: None,
        film: None,
        holder_opening: None,
        sampling: SamplingAreas::default(),
        material: Some(crate::scan_regions::Material {
            size: [128, 96],
            xs: vec![32, 64, 96],
            ys: vec![48],
            labels: "FFL".into(),
        }),
    };
    let fallback = review_windows(&request.document, &regions).unwrap();
    assert!(fallback.opening.is_none());
    let [w, h] = regions.picture_crop().unwrap().size;
    let margin = sampling_inset(active) as u32;
    let area = Areas::coverage(fallback.picture.unwrap()).unwrap().area();
    assert!((area - f64::from(w - 2 * margin) * f64::from(h - 2 * margin)).abs() < 1e-6);
    let centre = rect([
        active.x + active.width / 2,
        active.y + active.height / 2,
        8,
        8,
    ]);
    let outside = rect([active.x, active.y, 8, 8]);
    let crossing = rect([active.x + active.width * 81 / 128 - 4, centre.y, 8, 8]);
    let unmasked = Areas {
        material: None,
        ..fallback.clone()
    };
    for picture_statistics in [false, true] {
        assert!(fallback.contains_footprint(centre, active, picture_statistics));
        assert!(!fallback.contains_footprint(outside, active, picture_statistics));
        assert!(unmasked.contains_footprint(crossing, active, picture_statistics));
        assert!(!fallback.contains_footprint(crossing, active, picture_statistics));
    }
}

#[test]
fn dense_tail_budget_is_pooled_at_equal_photo_weight() {
    assert_eq!(picture_sample_floor([0, 400, 256, 1]).unwrap(), 256);
    assert_eq!(picture_sample_floor([1024, 100, 0]).unwrap(), 1024);
    assert!(picture_sample_floor([0, 250, 250]).is_err());
}

#[test]
fn sparse_eligibility_is_rejected_before_any_grade_installation() {
    let mut editor = state();
    let before = editor.document.state.project.clone();
    let request = capture_request(&editor);
    let error = require_statistics(&[]).unwrap_err();
    editor.accept_analysis(
        &request,
        Err(error.to_string()),
        false,
        &crate::application::UiContext::render_only(),
    );
    assert_eq!(editor.document.state.project, before);
    let enough = roll_analysis::FrameStatistics {
        film_samples: 0,
        picture_samples: 512,
        balance_eligible: 256,
        balance_samples: 256,
        exposure_samples: 512,
        grayness: None,
    };
    assert!(
        require_statistics(&[roll_analysis::FrameStatistics {
            balance_samples: 1,
            ..enough.clone()
        }])
        .is_err()
    );
    assert!(
        require_statistics(&[roll_analysis::FrameStatistics {
            exposure_samples: 1,
            ..enough.clone()
        }])
        .is_err()
    );
    let partial = roll_analysis::FrameStatistics {
        balance_samples: 128,
        exposure_samples: 256,
        ..enough
    };
    let neither = roll_analysis::FrameStatistics {
        picture_samples: 0,
        balance_eligible: 0,
        balance_samples: 0,
        exposure_samples: 0,
        ..partial.clone()
    };
    assert!(require_statistics(&[partial.clone(), neither, partial]).is_ok());
}

#[test]
#[ignore = "read-only blue-cast feedback roll/Metal; run explicitly in release"]
fn real_ambiguous_first_frame_uses_roll_opening_instead_of_holder() {
    pollster::block_on(async {
        let root = std::env::var_os("ANTITONE_SAMPLES")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../..")).join("samples")
            });
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let mut editor = Editor::new(&device, &queue);
        let mut paths: Vec<_> = [4321, 4322, 4323]
            .iter()
            .map(|n| root.join(format!("DSC0{n}.ARW")))
            .collect();
        paths.extend((4312..=4320).map(|n| root.join(format!("DSC0{n}.ARW"))));
        editor = crate::editor::tests::complete_document_operation(
            editor,
            Duration::from_secs(60),
            |editor, cx| editor.add_raws(paths, cx),
        );
        assert!(
            editor.document.visit.canvas.ready.is_some(),
            "{}",
            editor.status
        );
        let before = editor.document.state.project.clone();
        let active = editor
            .document
            .state
            .fixture_area(before.sources[0].id)
            .into();
        let mut probe = None;
        editor = click_analyze(editor, Duration::from_secs(180), |editor| {
            let review = editor.document.analysis_review().unwrap();
            let areas = &review.approved.entries[0].areas;
            assert!(areas.opening_shared && !areas.opening_edited);
            let coverage =
                Areas::coverage(areas.picture.expect("first photo picture samples")).unwrap();
            let reviewed_bounds = coverage.bounds(active).unwrap();
            let request = Request {
                document: editor.document.capture(),
                areas: review.approved.clone(),
            };
            let resources = fit::Resources {
                correction: editor.correction(),
                hold_correction: None,
                sources: editor.source_provider().unwrap(),
                sampling_inputs: editor.document.sampling_inputs.access(),
                initialization: editor.document.initialization.clone(),
            };
            probe = Some((request, resources, reviewed_bounds));
        });
        assert!(
            editor.status.starts_with("Analyzed 12"),
            "{}",
            editor.status
        );
        assert_eq!(editor.gamma(), before.input.gamma());
        assert_eq!(Some(editor.response()), Editor::response_of(&before.input));
        for (mut after, prior) in editor
            .document
            .project
            .sources
            .clone()
            .into_iter()
            .zip(&before.sources)
        {
            let layers = after.adjustment_layers.as_ref().unwrap().records();
            assert_eq!(layers.len(), 1);
            assert!(
                prior
                    .adjustment_layers
                    .as_ref()
                    .unwrap()
                    .get(layers[0].id)
                    .is_none()
            );
            assert_eq!(
                layers[0].adjustment,
                crate::adjustment_layers::AdjustmentLayer::global(
                    AdjustmentLayerSettings::default()
                )
            );
            after.adjustment_layers = prior.adjustment_layers.clone();
            assert_eq!(&after, prior);
        }
        assert_eq!(editor.document.project.input.film_baseline().exposure, 0.);
        let (request, resources, reviewed_bounds) = probe.unwrap();
        let gpu = editor.gpu.as_ref().unwrap();
        let captured = fit::Fit::acquire(
            gpu.evaluation.clone(),
            gpu.queue.clone(),
            request,
            resources,
            &Cancellation::default(),
        )
        .await
        .unwrap()
        .unwrap();
        captured
            .assert_dense_tail_above(DVec3::new(0.01, 0.003, 0.001))
            .await;
        let Rect {
            x,
            y,
            width,
            height,
        } = reviewed_bounds;
        assert!(
            x > 1600 && y > 300 && width < 5500 && height < 5200,
            "first frame picture covered unexpected bounds: {reviewed_bounds:?}"
        );
        println!(
            "Feedback roll: shared opening recovered from later frame, Dmin={:?} balance={:?} WB={:?}",
            editor.dmin(),
            editor.gamma_balance(),
            editor.document.project.input.film_baseline().wb
        );
    });
}

fn ready_state() -> Editor {
    let mut editor = super::super::tests::fixture();
    super::super::tests::add_ready_fixture(&mut editor);
    editor
}

fn click_label(
    editor: &mut impl crate::editor::tests::UiFixture,
    ctx: &egui::Context,
    label: &str,
) {
    super::super::tests::app_frame(editor, ctx, vec![]);
    let labels = super::super::tests::app_frame(editor, ctx, vec![]);
    let point = labels
        .iter()
        .rfind(|(name, _)| name == label)
        .unwrap_or_else(|| panic!("{label} is visible: {labels:?}"))
        .1
        .center();
    for pressed in [true, false] {
        super::super::tests::app_frame(
            editor,
            ctx,
            vec![
                egui::Event::PointerMoved(point),
                egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
}

pub(super) fn click_analyze(
    mut editor: Editor,
    limit: Duration,
    review: impl FnOnce(&mut Editor),
) -> Editor {
    editor.scopes.visible = false;
    let owner = std::cell::RefCell::new(Some(editor));
    {
        let mut app = crate::application::test_support::TestApplication::new(&owner, || {});
        let ctx = egui::Context::default();
        click_label(&mut app, &ctx, "Analyze roll…");
        app.run_until(Duration::from_secs(60), |e| {
            e.document.spatial_preparing.is_none() && !e.analysis_preparing()
        });
        app.update(|e| {
            assert!(e.document.analysis_review().is_some(), "{}", e.status);
            review(e);
        });
        click_label(&mut app, &ctx, "Analyze roll");
        assert!(app.read(|e| e.analysis_fitting()));
        app.run_until(limit, |e| {
            !e.analysis_fitting() && !e.document.visit.source.pending() && !e.interaction_blocked()
        });
        app.close_execution();
    }
    owner.into_inner().unwrap()
}

mod layers;
mod review_tests;

#[test]
fn analysis_area_preparation_captures_accepted_photo_exposure() {
    let mut editor = super::super::tests::with_document_services(ready_state());
    editor.scopes.visible = false;
    let (reply, receive) = futures_channel::oneshot::channel();
    editor.document.spatial_reply = Some(receive);
    let mut numerical = analysis::testing::preparation(&mut editor);
    let metadata = editor.document.capture().ready_spatial_metadata();
    let hold = crate::background::testing::pause();
    editor.inspector_tab = crate::editor::ui::InspectorTab::Photo;
    for section in ["photo-white-balance", "photo-contrast", "photo-saturation"] {
        editor.preferences.sections.insert(section.into(), false);
    }
    let ctx = egui::Context::default();
    crate::application::test_support::with_application(editor, |app| {
        for _ in 0..4 {
            super::super::tests::app_frame(app, &ctx, vec![]);
        }
        let labels = super::super::tests::app_frame(app, &ctx, vec![]);
        let exposure = labels
            .iter()
            .find(|(label, _)| label == "Exposure")
            .unwrap()
            .1;
        let point = labels
            .iter()
            .filter(|(label, rect)| {
                label.contains("0.00")
                    && rect.min.y >= exposure.min.y
                    && rect.min.x >= exposure.min.x
            })
            .min_by(|(_, a), (_, b)| a.min.y.total_cmp(&b.min.y))
            .unwrap()
            .1
            .center();
        for pressed in [true, false] {
            super::super::tests::app_frame(
                app,
                &ctx,
                vec![
                    egui::Event::PointerMoved(point),
                    egui::Event::PointerButton {
                        pos: point,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        assert!(
            ctx.text_edit_focused(),
            "numeric point {point:?}, labels {labels:?}"
        );
        super::super::tests::app_frame(app, &ctx, vec![egui::Event::Text("0.7654321".into())]);
        super::super::tests::app_frame(
            app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert_eq!(
            app.read(|editor| editor.photo_settings().exposure),
            0.7654321
        );
        click_label(app, &ctx, "Conversion");
        click_label(app, &ctx, "Analyze roll…");
        reply.send(Ok(Some(metadata))).unwrap();
        let snapshot = analysis::testing::request(app, &mut numerical);
        app.read(|e| {
            assert_eq!(
                snapshot
                    .project
                    .source(e.document.visit.current_source.unwrap())
                    .unwrap()
                    .adjustment_layers
                    .as_ref()
                    .unwrap()
                    .records()[0]
                    .adjustment
                    .photo
                    .exposure,
                0.7654321
            );
            assert!(!e.analysis_fitting());
        });
        app.update(Editor::cancel_analysis);
        numerical.result.send(Ok(None)).ok().unwrap();
        app.run_until(Duration::from_secs(10), |e| {
            e.document.analysis_operation().is_none()
        });
        drop(hold);
    });
}

#[test]
fn escape_cancels_preparation_without_changing_grade_or_requesting_original_work() {
    let mut editor = ready_state();
    editor.set_test_photo_settings(|photo| photo.contrast = 1.2);
    editor.document.source = false;
    editor.activities.freeze_time();
    let (reply, receive) = futures_channel::oneshot::channel();
    editor.document.spatial_reply = Some(receive);

    crate::application::test_support::with_application(editor, |app| {
        use super::super::{tests::app_frame, ui::test_support::key};

        let ctx = egui::Context::default();
        app_frame(app, &ctx, vec![]);
        app_frame(app, &ctx, vec![]);
        app.enter(|editor, cx| editor.request_analysis(cx));
        let before = app.read(|editor| {
            assert!(editor.document.spatial_preparing.is_some());
            editor.document.state.project.clone()
        });
        let labels = app_frame(app, &ctx, key(egui::Key::Escape));
        assert!(
            !labels
                .iter()
                .any(|(label, _)| label == "Cancel region preparation")
        );

        // A worker response ready at the next poll must not outrun cancellation.
        reply.send(Err("Late region result".into())).unwrap();
        app.run_until(Duration::from_secs(5), |editor| {
            editor.document.spatial_preparing.is_none()
                && editor.document.analysis_operation().is_none()
        });
        app.read(|editor| {
            assert_eq!(
                editor.status,
                "Region preparation cancelled; accepted edits unchanged"
            );
            assert_eq!(editor.document.state.project, before);
            assert!(editor.document.visit.canvas.original.wanted.is_none());
            assert!(!editor.document.visit.canvas.original.refining());
            assert!(editor.activities.view().is_none());
        });
    });
}

fn wait_with_limit(
    editor: Editor,
    limit: Duration,
    start: impl FnOnce(&mut Editor, &UiContext<'_, Editor>),
) -> Editor {
    crate::editor::tests::complete_analysis_operation(editor, limit, start)
}
