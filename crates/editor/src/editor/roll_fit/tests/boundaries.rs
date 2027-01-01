use super::*;
use crate::application::test_support::with_application;
use std::sync::atomic::Ordering;

fn sampled() -> (
    Fit,
    tempfile::TempDir,
    crate::editor::analysis::preparation_tests::ObservedCaptures,
) {
    let (request, directory, device, queue) = request();
    let (loader, _) = observed();
    let resources = Resources {
        captures: loader.provider(),
        sampling_inputs: Default::default(),
        device: device.clone(),
        queue,
        renderers: Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
    };
    let mut fit = resources.fit(request, None).unwrap();
    for index in 0..fit.capture.frames.len() {
        assert!(
            fit.sample_input(index, fit.capture.frames[index].grid.clone(), || false)
                .unwrap()
        );
    }
    (fit, directory, loader)
}

// Declared estimator output isolates proposal admission from the estimator's search.
fn proposal(fit: &Fit) -> roll_analysis::Proposal {
    roll_analysis::Proposal {
        negative: fit
            .capture
            .request
            .document
            .project
            .input
            .negative_input()
            .unwrap(),
        baseline: Default::default(),
        photos: vec![Default::default(); fit.capture.frames.len()],
        frames: fit
            .owned
            .iter()
            .map(|frame| roll_analysis::FrameStatistics {
                balance_samples: frame.picture.len(),
                exposure_samples: frame.picture.len(),
            })
            .collect(),
    }
}

#[test]
fn reviewed_picture_must_intersect_its_source() {
    let (request, _directory, device, queue) = request();
    let before = request.document.project.clone();
    let (loader, _) = observed();
    let resources = Resources {
        captures: loader.provider(),
        sampling_inputs: Default::default(),
        device: device.clone(),
        queue,
        renderers: Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
    };
    let mut fit = resources.fit(request, None).unwrap();
    assert!(
        fit.sample_input(0, fit.capture.frames[0].grid.clone(), || false)
            .unwrap()
    );
    Arc::make_mut(&mut fit.capture.request).areas.entries[0]
        .areas
        .edit_picture(Coverage::rectangle(rect([600, 600, 64, 64])));
    let error = fit
        .sample_input(0, fit.capture.frames[0].grid.clone(), || false)
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("analysis coverage does not intersect source"),
        "{error}"
    );
    assert_eq!(fit.capture.request.document.project, before);
    loader.close();
}

#[test]
fn malformed_proposals_fail_at_the_fitting_boundary_without_modifying_captured_state() {
    let (fit, _directory, loader) = sampled();
    let before = fit.capture.request.document.project.clone();
    assert!(fit.check_proposal(&proposal(&fit), &|| false).unwrap());
    for case in 0..6 {
        let mut proposal = proposal(&fit);
        match case {
            0 => proposal.negative.set_gamma_balance(crate::color::Balance {
                warmth: f64::NAN,
                tint: 0.,
            }),
            1 => proposal.negative.calibration.dmin = DVec3::ZERO,
            2 => {
                proposal.photos.pop();
            }
            3 => {
                proposal.frames.pop();
            }
            4 => {
                proposal.photos.last_mut().unwrap().tone.contrast = f64::NAN;
            }
            5 => proposal.negative.calibration.dmin = DVec3::splat(f64::NAN),
            _ => unreachable!(),
        }
        assert!(
            fit.check_proposal(&proposal, &|| false).is_err(),
            "malformed proposal {case}"
        );
        assert_eq!(fit.capture.request.document.project, before);
    }
    assert!(!fit.check_proposal(&proposal(&fit), &|| true).unwrap());
    loader.close();
}

#[test]
fn proposed_domain_checks_use_the_captured_matrix_instead_of_the_registered_conversion() {
    let (mut fit, _directory, loader) = sampled();
    let before = fit.capture.request.document.project.clone();
    assert!(fit.check_proposal(&proposal(&fit), &|| false).unwrap());
    // Sensor gains cancel in colour characterization. A large common
    // multiplier need not fit f32: the matrix itself never runs on this input.
    fit.capture.frames[1].scan_basis = (glam::DMat3::IDENTITY * 1e39).into();
    assert!(fit.check_proposal(&proposal(&fit), &|| false).unwrap());

    // This independent matrix has a zero row sum in its inverse. It
    // cannot provide a neutral axis for the colour characterization.
    let matrix = glam::DMat3::from_cols(DVec3::X, DVec3::X + DVec3::Y, DVec3::Z);
    crate::capture::validate_camera_matrix(matrix).unwrap();
    fit.capture.frames[1].scan_basis = matrix.into();
    let mut proposed = proposal(&fit);
    proposed.baseline.exposure = 16.;
    proposed.photos.last_mut().unwrap().exposure = 16.;
    let candidate = proposed_document(&fit.capture.request.document, proposed.clone()).unwrap();
    serde_json::to_value(&candidate.project).unwrap();
    let last = candidate.project.photo_ids().next_back().unwrap();
    crate::editor::processing::source_stages_with_matrix(
        Some(fit.capture.evaluation.device()),
        candidate.project.input.clone(),
        candidate.project.input.film_baseline(),
        candidate.project.photo(last).unwrap(),
        candidate.fixture_area(last),
        glam::DMat3::IDENTITY,
    )
    .expect("the unrelated registered/identity matrix would admit this proposal");
    assert!(
        fit.check_proposal(&proposed, &|| false).is_err(),
        "the captured calculation's domain must be protected"
    );
    proposed.negative =
        crate::processing::NegativeInput::black_and_white(proposed.negative.calibration);
    assert!(fit.check_proposal(&proposed, &|| false).unwrap());
    assert_eq!(fit.capture.request.document.project, before);
    loader.close();
}

#[test]
fn actual_fit_and_acceptance_ignore_unrelated_look_capacity_and_replace_old_grades_cold_or_warm() {
    let (request, directory, _, _) = request();
    let paths: Vec<_> = request
        .document
        .project
        .photo_ids()
        .map(|id| request.document.capture_path(id).unwrap())
        .collect();
    let mut document = Document::default();
    document.project.input = InputSettings::Digital {};
    document.import(&paths).unwrap();
    document.project.input = request.document.project.input.clone();
    let instance = crate::gpu::instance();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(crate::gpu::submission::request_device(
        &adapter,
        &wgpu::DeviceDescriptor {
            required_limits: wgpu::Limits {
                max_storage_buffer_binding_size: 8 * 1024 * 1024,
                ..Default::default()
            },
            ..Default::default()
        },
    ))
    .unwrap();
    let look = Arc::new(crate::colour_treatments::LutAsset::new(
        "Valid look too large for the analysis device".into(),
        Arc::new(
            crate::colour_treatments::Lut3D::new(
                81,
                [0.; 3],
                [1.; 3],
                vec![[0.5; 3]; 81usize.pow(3)],
            )
            .unwrap(),
        ),
    ));
    assert!(
        crate::photographic::stages::look::Lut::require_limits(&device.limits(), look.lut())
            .is_err()
    );
    document.project.rendering.lut = Some(look.clone());
    for source in document.project.photos.iter_mut() {
        let mut layers = crate::project::AdjustmentLayers::default();
        for _ in 0..10 {
            layers
                .add(
                    "Old exposure".into(),
                    crate::adjustment_layers::AdjustmentLayer::global(GradeSettings {
                        exposure: 16.,
                        ..Default::default()
                    }),
                )
                .unwrap();
        }
        source.adjustment_layers = Some(layers);
    }
    let path = directory.path().join("roll.antitone");
    document.save(&path, crate::project::Save::New).unwrap();
    let mut previous = None;
    for warm in [false, true] {
        let (loader, developments) = observed();
        let mut editor = Editor::new(&device, &queue);
        editor.document = Document::open(&path).unwrap().into();
        editor
            .document
            .viewer
            .reset(Some(editor.document.accepted().project.photos[0].id));

        editor.set_capture_backend(Some(loader.provider()), None);
        editor.document.view().preview_mut().working =
            crate::editor::working_view::WorkingView::new(editor.display.renderer.clone().unwrap());
        if warm {
            for id in editor
                .document
                .accepted()
                .project
                .photo_ids()
                .collect::<Vec<_>>()
            {
                assert!(
                    pollster::block_on(editor.document.sampling_inputs.access().acquire(
                        &editor.document.accepted(),
                        id,
                        loader.provider(),
                        &Cancellation::default(),
                    ))
                    .unwrap()
                    .is_some()
                );
            }
            loader.close();
        }
        let before = editor.document.accepted().project.clone();
        let mut captured = request.clone();
        captured.document = editor.document.capture();
        if !warm {
            for id in captured.document.project.photo_ids() {
                captured.document.inspect_fixture(id, loader.provider());
            }
        }
        captured.document.spatial_metadata =
            Arc::new(testing::AuthoredRebate::Roll.metadata(&request.document));
        captured.areas = approved(&captured.document);
        with_application(editor, |app| {
            app.enter(|editor, cx| editor.start_reviewed_fit(captured, cx));
            app.run_until(std::time::Duration::from_secs(45), |editor| {
                !editor.analysis_fitting()
            });
            let accepted = app.read(|editor| {
                assert!(
                    editor.status.get().starts_with("Analyzed 2 frames"),
                    "{}",
                    editor.status
                );
                assert_eq!(
                    editor.history_label(crate::editor::history::Direction::Undo),
                    Some("Analyze roll")
                );
                assert_eq!(
                    editor.document.accepted().project.rendering.lut,
                    Some(look.clone())
                );
                assert!(
                    editor
                        .document
                        .accepted()
                        .project
                        .dmin()
                        .unwrap()
                        .iter()
                        .all(|v| (v - 3000. / 4031.).abs() <= 2. / 65535.)
                );
                assert!(
                    editor.document.accepted().project.photos.iter().all(|s| s
                        .adjustment_layers
                        .as_ref()
                        .unwrap()
                        .records()
                        .len()
                        == 1)
                );
                editor.document.accepted().project.clone()
            });
            if let Some(previous) = &previous {
                assert_eq!(&accepted, previous);
            }
            previous = Some(accepted.clone());
            app.enter(|editor, cx| {
                editor.restore_history(crate::editor::history::Direction::Undo, cx)
            });
            app.read(|editor| assert_eq!(editor.document.accepted().project, before));
            app.enter(|editor, cx| {
                editor.restore_history(crate::editor::history::Direction::Redo, cx)
            });
            app.read(|editor| assert_eq!(editor.document.accepted().project, accepted));
        });
        assert_eq!(developments.load(Ordering::Relaxed), 2);
        loader.close();
    }
}
