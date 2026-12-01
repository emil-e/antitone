use super::*;
use crate::photographic::parameters::ProcessingParameters;
use crate::project::Development;

mod correction;

fn controlled() -> (Thumbnails, mpsc::Receiver<Submission>) {
    let (commands, requests) = mpsc::channel();
    let mut thumbnails = Thumbnails::default();
    thumbnails.processed.services = Some(Services::Controlled(commands));
    (thumbnails, requests)
}

pub(super) type ServiceResults = Vec<Result<Outcome, Stopped>>;

// Standalone service input: no Editor command, continuation ownership or admission claim.
pub(super) fn service_job(
    thumbnails: &Thumbnails,
    key: ImageKey,
    path: PathBuf,
    source: Source,
    correction: Option<Arc<Correction>>,
    render: bool,
) -> Job {
    let previous = render
        .then(|| {
            thumbnails
                .processed
                .source_product(&key)
                .map(|(_, product)| product.clone())
        })
        .flatten();
    let reference = Arc::new(
        key.recipe
            .as_ref()
            .ok()
            .and_then(|recipe| recipe.as_ref())
            .and_then(|recipe| recipe.neutral.reference.clone())
            .map_or_else(std::sync::OnceLock::new, std::sync::OnceLock::from),
    );
    let input = key
        .recipe
        .as_ref()
        .ok()
        .and_then(|recipe| recipe.as_ref())
        .map_or_else(crate::processing::InputInterpretation::default, |recipe| {
            recipe.neutral.input
        });
    let physical = crate::source::Input::photo(
        path.clone(),
        key.source.file.clone(),
        input,
        reference.clone(),
        crate::source::input::Photograph {
            record: source.clone(),
            development: key.source.development.clone(),
        },
    );
    Job {
        physical,
        generation: thumbnails.processed.generation.clone(),
        cancelled: crate::cancellation::Cancellation::default(),
        reference,
        ticket: thumbnails
            .processed
            .generation
            .load(std::sync::atomic::Ordering::Relaxed),
        key,
        correction: correction.into(),
        render,
        priority: if render {
            source_loading::Priority::Visible
        } else {
            source_loading::Priority::Eager
        },
        previous,
    }
}

pub(super) fn start_service_request<'a>(
    thumbnails: &Thumbnails,
    job: Job,
    cx: &UiContext<'a, ServiceResults>,
) -> async_executor::Task<()> {
    let services = thumbnails
        .processed
        .services
        .clone()
        .expect("thumbnail service");
    let cache = thumbnails.sources.clone();
    let sources = thumbnails.acquisition();
    cx.spawn(move |cx| async move {
        let mut outcome = services.process(job, sources).await;
        if let Ok(outcome) = &mut outcome
            && let Some(proxy) = outcome.proxy.take()
            && let Some(key) = outcome.key.source.store_key()
        {
            cache.publish_proxy(key, proxy).unwrap();
        }
        cx.update(|results| results.push(outcome));
    })
    .unwrap()
}

pub(super) fn run_service_request(thumbnails: &Thumbnails, job: Job) -> Result<Outcome, Stopped> {
    crate::application::test_support::with_application(Vec::new(), |app| {
        let _task = start_service_request(thumbnails, job, &app.access());
        app.run_until(Duration::from_secs(30), |results| !results.is_empty());
        app.update(|results| results.pop().unwrap())
    })
}

// Real service computation, then a typed controller proposal; not command-initiation coverage.
pub(super) fn complete_service_request(thumbnails: &mut Thumbnails, document: &Document, job: Job) {
    let ticket = job.ticket;
    let key = job.key.clone();
    thumbnails.processed.pending = Some((ticket, key.clone()));
    match run_service_request(thumbnails, job) {
        Ok(outcome) => {
            thumbnails.complete(outcome, document);
        }
        Err(_) => thumbnails.processed.stopped(ticket, key),
    }
}

// Controller-only authority fixture. No producer is scheduled by this transition.
fn typed_ticket(thumbnails: &mut Thumbnails, key: ImageKey) -> (u64, ImageKey) {
    let ticket = thumbnails
        .processed
        .generation
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        + 1;
    thumbnails.processed.pending = Some((ticket, key.clone()));
    (ticket, key)
}

pub(super) fn fixture() -> Document {
    let directory = Arc::new(tempfile::tempdir().unwrap());
    let mut document = Document::default();
    document.fixture_directory = Some(directory.clone());
    for index in 0..40 {
        let path = directory.path().join(format!("photo-{index}.ARW"));
        std::fs::write(&path, b"locator-only CPU/GPU fixture").unwrap();
        document
            .register_with_development(
                Source {
                    capture_time: None,
                    development_mode: crate::project::DevelopmentMode::Unity,
                    id: SourceId(0),
                    path,
                    development: SourceDevelopment {
                        decode: Development::new([1.; 4]),
                        dimensions: [900, 600],
                        active_area: [0, 0, 900, 600],
                        camera_model: "test-camera".into(),
                        camera_to_ap1: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                    },
                    adjustment_layers: Some(crate::project::AdjustmentLayers::with_global(
                        AdjustmentLayerSettings::default(),
                    )),
                    repairs: Default::default(),
                    orientation: Default::default(),
                    crop: None,
                },
                Development::new([1.; 4]),
            )
            .unwrap();
    }
    document
}

pub(super) fn key(document: &Document, id: SourceId) -> ImageKey {
    ImageKey {
        recipe: if document.project.input.ready() {
            document
                .image_recipe(id)
                .map(|recipe| Some(Arc::new(recipe)))
                .map_err(|error| error.to_string())
        } else {
            Ok(None)
        },
        source: SourceKey::for_document(
            document.project.source(id).unwrap(),
            document.file_key(&document.source_path(id).unwrap()),
            document,
        ),
        target: OutputTarget::DisplayP3,
        field: document
            .project
            .active_flat_field()
            .map(|f| FieldKey(f.map.clone())),
    }
}

#[test]
fn transient_reference_with_the_same_development_cannot_seed_the_working_photo() {
    let mut editor = super::super::tests::fixture();
    super::super::tests::add_ready_fixture(&mut editor);
    let ready = editor.document.visit.canvas.ready.as_mut().unwrap();
    ready.record.path = "different-reference.ARW".into();
    ready.thumbnail = Some((
        FileKey::new(&ready.record.path),
        Arc::new(Proxy {
            identity: None,
            width: 1,
            height: 1,
            pixels: vec![[0.; 4]].into(),
            matrix: glam::DMat3::IDENTITY,
        }),
    ));
    editor.seed_thumbnail();
    assert_eq!(editor.document.thumbnails.sources.proxy_count(), 0);
}

#[test]
fn file_stats_and_resolved_locators_keep_cache_revisions_separate() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("photo.ARW");
    std::fs::write(&path, b"original").unwrap();
    let original = FileKey::new(&path);
    assert!(original.revision.is_some());
    std::fs::create_dir(directory.path().join("other-card")).unwrap();
    let other = directory.path().join("other-card/photo.ARW");
    std::fs::copy(&path, &other).unwrap();
    assert_ne!(FileKey::new(&other), original);
    #[cfg(unix)]
    {
        let alias = directory.path().join("alias.ARW");
        std::os::unix::fs::symlink(&path, &alias).unwrap();
        assert_eq!(FileKey::new(&alias), original);
    }
    #[cfg(unix)]
    {
        std::fs::write(&path, b"modified").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(
                std::fs::FileTimes::new()
                    .set_modified(original.revision.as_ref().unwrap().modified),
            )
            .unwrap();
        let edited = FileKey::new(&path);
        assert_eq!(
            edited.revision.as_ref().unwrap().bytes,
            original.revision.as_ref().unwrap().bytes
        );
        assert_eq!(
            edited.revision.as_ref().unwrap().modified,
            original.revision.as_ref().unwrap().modified
        );
        assert_ne!(edited, original);
    }
    std::fs::write(&path, b"intentionally edited source").unwrap();
    assert_ne!(FileKey::new(&path), original);
    let edited = FileKey::new(&path);
    std::fs::remove_file(&path).unwrap();
    std::fs::copy(&other, &path).unwrap();
    assert_ne!(FileKey::new(&path), edited);
    std::fs::remove_file(&path).unwrap();
    assert!(FileKey::new(&path).revision.is_none());
}

#[test]
fn queued_thumbnail_results_do_not_install_after_source_development_changes() {
    let mut document = fixture();
    let id = document.project.order[0];
    let (mut thumbnails, _requests) = controlled();
    let (ticket, key) = typed_ticket(&mut thumbnails, key(&document, id));
    document
        .project
        .source_mut(id)
        .unwrap()
        .development
        .decode
        .white_balance[0] = 2.;
    thumbnails.complete(
        Outcome {
            proxy: None,
            ticket,
            key,
            image: Err("old outcome".into()),
            proper: false,
        },
        &document,
    );
    assert!(thumbnails.processed.cache.entries.is_empty());
    assert!(thumbnails.processed.attempted_sources.is_empty());
}

#[test]
fn cache_is_bounded_lru_and_replacement_does_not_grow_it() {
    const CAPACITY: usize = 16;
    let mut cache = Cache::new(CAPACITY, |_, _| 1);
    for index in 0..CAPACITY {
        cache.insert(index, index);
    }
    assert_eq!(cache.get(&0), Some(&0));
    cache.insert(CAPACITY, CAPACITY);
    assert!(cache.get(&1).is_none());
    assert_eq!(cache.get(&0), Some(&0));
    cache.insert(0, 42);
    assert_eq!(cache.get(&0), Some(&42));
    assert_eq!(cache.entries.len(), CAPACITY);
}

#[test]
fn source_cache_key_excludes_grading_but_includes_locator_revision_matrix_wb_and_id() {
    let mut document = fixture();
    let id = document.project.order[0];
    let original = key(&document, id);
    document
        .project
        .source_mut(id)
        .unwrap()
        .adjustment_layers
        .as_mut()
        .unwrap()
        .layers[0]
        .adjustment
        .photo
        .exposure = 7.12345;
    document.project.roll.exposure = 1.5;
    document.project.orientation.horizontal = true;
    document.project.orientation.turn_clockwise();
    document
        .project
        .source_mut(id)
        .unwrap()
        .orientation
        .turn_clockwise();
    document.project.source_mut(id).unwrap().crop = Some(Crop::from_region(Rect {
        x: 30,
        y: 20,
        width: 401,
        height: 203,
    }));
    // Composition is applied on paint, so source/processed textures remain reusable.
    assert_eq!(key(&document, id).source, original.source);
    document.project.source_mut(id).unwrap().path = "moved.ARW".into();
    assert_ne!(key(&document, id), original);
    let mut candidate = original.clone();
    candidate.source.source.camera_to_ap1[0][0] += 0.1;
    assert_ne!(candidate, original);
    candidate = original.clone();
    candidate.source.source.decode.white_balance = [2., 1., 1., 1.];
    assert_ne!(candidate, original);
    candidate = original.clone();
    candidate.source.id = SourceId(42);
    assert_ne!(candidate, original);
    candidate = original.clone();
    candidate.target = OutputTarget::Srgb;
    assert_ne!(candidate, original);
}

#[test]
fn failed_thumbnail_entries_charge_owned_diagnostics_to_the_optional_cache() {
    let document = fixture();
    let mut thumbnails = Thumbnails::default();
    thumbnails.processed.cache.set_budget(8192);
    thumbnails.processed.cache.insert(
        key(&document, document.project.order[0]),
        Err("failure ".repeat(2048)),
    );
    assert!(
        thumbnails.processed.cache.entries.is_empty(),
        "failure payload must be included in retention"
    );
}

#[test]
fn correction_changes_image_identity_without_invalidating_unconverted_raw_proxies() {
    let mut document = fixture();
    let id = document.project.order[0];
    let plain = key(&document, id);
    let source = document.project.source(id).unwrap();
    let a = source.development.active_area;
    let map = Arc::new(
        crate::flat_field::FlatField::from_nodes(a, [2, 2], vec![DVec3::splat(1.1); 4]).unwrap(),
    );
    let settings = crate::project::FlatFieldSettings::new(source.path.clone(), map);
    document.project.set_flat_field(Some(settings));
    let corrected = key(&document, id);
    assert_ne!(corrected, plain);
    assert_eq!(corrected.source, plain.source);
    let mut recreated = corrected.clone();
    recreated.field = Some(FieldKey(Arc::new(
        (*corrected.field.as_ref().unwrap().0).clone(),
    )));
    assert_eq!(corrected, recreated);
    document.project.flat_field_mut().unwrap().enabled = false;
    assert_eq!(key(&document, id), plain);
    document.project.set_flat_field(None);
    assert_eq!(key(&document, id), plain);
}

#[test]
fn cancelled_gpu_ticket_retires_logical_authority_and_stale_results_do_not_install() {
    let document = fixture();
    let id = document.project.order[0];
    let (mut thumbnails, _requests) = controlled();
    let image_key = key(&document, id);
    let (old, old_key) = typed_ticket(&mut thumbnails, image_key.clone());
    thumbnails.processed.cancel();
    assert!(thumbnails.processed.pending.is_none());
    let (replacement, replacement_key) = typed_ticket(&mut thumbnails, image_key);
    thumbnails.complete(
        Outcome {
            proxy: None,
            ticket: old,
            key: old_key,
            image: Err("stale failure".into()),
            proper: false,
        },
        &document,
    );
    assert_eq!(
        thumbnails.processed.pending.as_ref().map(|p| p.0),
        Some(replacement)
    );
    assert!(thumbnails.processed.cache.entries.is_empty());
    thumbnails.complete(
        Outcome {
            proxy: None,
            ticket: replacement,
            key: replacement_key,
            image: Ok(None),
            proper: true,
        },
        &document,
    );
    assert!(thumbnails.processed.pending.is_none());
}

#[test]
fn changed_document_identity_rejects_result_and_typed_worker_stop_clears_pending() {
    let mut document = fixture();
    let id = document.project.order[0];
    let (mut thumbnails, _requests) = controlled();
    let (ticket, old_key) = typed_ticket(&mut thumbnails, key(&document, id));
    document.project.development_mut().unwrap().white_balance[0] = 2.;
    thumbnails.complete(
        Outcome {
            proxy: None,
            ticket,
            key: old_key,
            image: Err("old development".into()),
            proper: false,
        },
        &document,
    );
    assert!(thumbnails.processed.cache.entries.is_empty());
    let (ticket, current) = typed_ticket(&mut thumbnails, key(&document, id));
    thumbnails.processed.stopped(ticket, current);
    assert!(thumbnails.processed.pending.is_none());
    assert!(thumbnails.processed.services.is_none());
    assert!(
        thumbnails
            .processed
            .cache
            .get(&key(&document, id))
            .unwrap()
            .is_err()
    );
}

#[test]
fn filmstrip_resize_and_selection_preserve_project_state_and_loading_placeholders() {
    let editor = Editor::state();
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| {
            *editor.document = fixture();
            let before = editor.document.state.project.clone();
            let context = egui::Context::default();
            let mut run = |events| {
                let mut source_positions = Vec::new();
                let mut output = context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1100., 800.),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| editor.filmstrip(ui, cx),
                );
                output.textures_delta.clear();
                for shape in output.shapes {
                    if let egui::Shape::Text(text) = shape.shape
                        && text.galley.job.text.starts_with("photo-")
                    {
                        source_positions.push(text.pos);
                    }
                }
                let demanded = &editor.document.thumbnails.visible;
                assert_eq!(demanded.len(), source_positions.len());
                assert_eq!(
                    demanded
                        .iter()
                        .collect::<std::collections::HashSet<_>>()
                        .len(),
                    demanded.len()
                );
                source_positions
            };
            let positions = run(vec![]);
            assert!(!positions.is_empty());
            assert!(positions.len() < 40);
            let initial = egui::containers::panel::PanelState::load(
                &context,
                egui::Id::new("thumbnail-filmstrip"),
            )
            .unwrap()
            .outer_rect;
            assert!(
                (initial.height() - 140.).abs() < 1.,
                "initial strip height: {}",
                initial.height()
            );
            let edge = initial.center_top();
            run(vec![
                egui::Event::PointerMoved(edge),
                egui::Event::PointerButton {
                    pos: edge,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
            run(vec![egui::Event::PointerMoved(edge - egui::vec2(0., 50.))]);
            run(vec![egui::Event::PointerButton {
                pos: edge - egui::vec2(0., 50.),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }]);
            let resized = egui::containers::panel::PanelState::load(
                &context,
                egui::Id::new("thumbnail-filmstrip"),
            )
            .unwrap()
            .outer_rect;
            assert!(resized.height() > initial.height() + 40.);
            for _ in 0..20 {
                run(vec![]);
                let idle = egui::containers::panel::PanelState::load(
                    &context,
                    egui::Id::new("thumbnail-filmstrip"),
                )
                .unwrap()
                .outer_rect;
                assert!(
                    (idle.height() - resized.height()).abs() < 1.,
                    "filmstrip shrank after release: {} -> {}",
                    resized.height(),
                    idle.height()
                );
            }
            let positions = run(vec![]);
            let point = positions[0] + egui::vec2(10., -20.);
            for pressed in [true, false] {
                run(vec![
                    egui::Event::PointerMoved(point),
                    egui::Event::PointerButton {
                        pos: point,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]);
            }
            drop(run);
            assert!(editor.document.visit.source.pending());
            assert!((editor.preferences.filmstrip_height - resized.height()).abs() < 1.);
            assert_eq!(editor.document.state.project, before);
        });
    });
}

#[test]
fn restored_filmstrip_height_survives_window_constraints_and_a_fresh_context() {
    let mut editor = crate::editor::tests::fixture();
    editor.preferences.filmstrip_height = 210.;
    let before = editor.document.state.project.clone();
    for context in [egui::Context::default(), egui::Context::default()] {
        for height in [800., 300., 20., 800.] {
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1100., height),
                    )),
                    ..Default::default()
                },
                |ui| editor.filmstrip(ui, &crate::application::UiContext::render_only()),
            );
            output.textures_delta.clear();
            let panel = egui::containers::panel::PanelState::load(
                &context,
                egui::Id::new("thumbnail-filmstrip"),
            )
            .unwrap();
            let expected = if height == 300. {
                105.
            } else if height == 20. {
                20.
            } else {
                210.
            };
            assert!((panel.outer_rect.height() - expected).abs() < 1.);
            assert_eq!(editor.preferences.filmstrip_height, 210.);
        }
    }
    assert_eq!(editor.document.state.project, before);
}

#[test]
fn unavailable_source_parameters_cannot_fall_back_to_a_calibrated_positive() {
    let mut editor = Editor::state();
    *editor.document = fixture();
    editor.set_dmin(Some(DVec3::new(0.2, 0.15, 0.1)));
    editor.set_dmax(Some(DVec3::new(0.008, 0.005, 0.002)));

    let source = editor
        .document
        .project
        .source(editor.document.project.order[0])
        .unwrap()
        .clone();
    assert!(
        editor.thumbnail_recipe(source.id).unwrap().is_some(),
        "ordinary calibrated cards must have a positive recipe"
    );
    assert!(
        editor
            .thumbnail_parameters(&source)
            .unwrap()
            .grade()
            .is_some()
    );
    let parameters = editor
        .source_parameters_for(&source, f64::NAN)
        .map_err(|error| error.to_string());
    let failure = parameters.as_ref().unwrap_err().clone();
    editor
        .document
        .thumbnails
        .preview
        .sources
        .push((source.id, parameters));
    assert!(editor.thumbnail_recipe(source.id).unwrap().is_none());
    assert_eq!(editor.thumbnail_parameters(&source).unwrap_err(), failure);
    editor.document.thumbnails.preview = Preview::default();
    assert!(editor.thumbnail_recipe(source.id).unwrap().is_some());
}

#[test]
fn thumbnail_grades_follow_roll_and_layers_without_inspection_gain_or_redecode() {
    let mut editor = Editor::state();
    *editor.document = fixture();
    let instance = crate::gpu::instance();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(crate::gpu::submission::request_device(
        &adapter,
        &Default::default(),
    ))
    .unwrap();
    editor.initialize_viewer(&device, &queue);
    let id = editor.document.state.project.order[0];
    let other = editor.document.state.project.order[1];
    editor.document.visit.current_source = Some(id);
    editor.source_exposure = 3.;
    let source = editor.document.state.project.source(id).unwrap().clone();
    assert_eq!(
        bytemuck::bytes_of(&editor.thumbnail_parameters(&source).unwrap().parameters()),
        bytemuck::bytes_of(&editor.source_parameters(editor.source_exposure).unwrap())
    );
    editor.set_dmin(Some(DVec3::new(0.2, 0.15, 0.1)));
    editor.set_dmax(Some(DVec3::new(0.008, 0.005, 0.002)));
    let first = editor.thumbnail_parameters(&source).unwrap();
    let other_before = editor
        .thumbnail_parameters(editor.document.state.project.source(other).unwrap())
        .unwrap()
        .clone();
    assert_eq!(
        first.grade().unwrap().snapshot(),
        &source.grade_snapshot().unwrap()
    );
    let unchanged_key = key(&editor.document, id);
    editor.source_white_balance = crate::raw::SourceWhiteBalance::AsShot;
    editor.source_exposure = -2.;
    assert_eq!(
        editor.thumbnail_parameters(&source).unwrap().clone(),
        first.clone()
    );
    assert_eq!(key(&editor.document, id), unchanged_key);
    let record = &editor
        .document
        .project
        .source(id)
        .unwrap()
        .adjustment_layers
        .as_ref()
        .unwrap()
        .layers[0];
    assert_eq!(
        editor.adjustment_layer_target(),
        super::super::adjustment_layers::Target::Layer(record.id)
    );
    let mut adjustment = record.adjustment;
    adjustment.photo = AdjustmentLayerSettings {
        exposure: 1.25,
        contrast: 1.2,
        pivot: 0.25,
        contrast_colour_mix: 0.75,
        saturation: 1.3,
        vibrance: 0.25,
        ..Default::default()
    };
    editor.photo_control(
        ui::ControlResponse {
            active: true,
            ..ui::ControlResponse::action(egui::Id::new("test-photo-field"), true)
        },
        move |v| *v = adjustment,
    );
    let adjusted = editor.thumbnail_parameters(&source).unwrap();
    assert_eq!(
        adjusted.grade().unwrap().snapshot().layers()[0].photo,
        editor.photo_settings()
    );
    assert_ne!(adjusted.clone(), first.clone());
    assert_eq!(
        editor
            .thumbnail_parameters(editor.document.state.project.source(other).unwrap())
            .unwrap()
            .clone(),
        other_before
    );
    let accepted_key = key(&editor.document, id);
    assert_ne!(accepted_key, unchanged_key, "the control value is accepted");
    let mut document_draft = editor.edit_project("Rendering settings").unwrap();
    let mut values = document_draft.values();
    values.roll.exposure = 0.5;
    document_draft.replace(values);
    assert_ne!(
        editor
            .thumbnail_parameters(editor.document.state.project.source(other).unwrap())
            .unwrap()
            .clone(),
        other_before
    );
    assert_eq!(key(&editor.document, id), accepted_key);
    drop(document_draft);
    editor
        .document
        .project
        .source_mut(other)
        .unwrap()
        .adjustment_layers
        .as_mut()
        .unwrap()
        .layers[0]
        .adjustment
        .photo
        .exposure = -1.25;
    let other_input = editor
        .thumbnail_parameters(editor.document.state.project.source(other).unwrap())
        .unwrap();
    assert_eq!(
        other_input.grade().unwrap().snapshot().layers()[0]
            .photo
            .exposure,
        -1.25
    );
    assert_eq!(
        other_input.grade().unwrap().snapshot(),
        &editor
            .document
            .project
            .source(other)
            .unwrap()
            .grade_snapshot()
            .unwrap()
    );
}

#[test]
fn uncalibrated_thumbnails_share_inspection_ev_without_changing_grade_or_cache_identity() {
    let mut editor = super::super::tests::fixture();
    *editor.document = fixture();
    editor.set_dmin(None);
    editor.set_dmax(None);
    let id = editor.document.state.project.order[0];
    let other = editor.document.state.project.order[1];
    editor.document.visit.current_source = Some(id);
    let before = editor.document.state.project.clone();
    let original_key = key(&editor.document, id);
    for ev in [-16.0_f64, 0., 2., 16.] {
        editor.source_exposure = ev;
        let expected =
            ProcessingParameters::source_with_matrix(glam::DMat3::IDENTITY * (2. * ev.exp2()))
                .unwrap();
        for id in [id, other] {
            let thumbnail = editor
                .thumbnail_parameters(editor.document.state.project.source(id).unwrap())
                .unwrap()
                .parameters();
            assert_eq!(
                bytemuck::bytes_of(&thumbnail),
                bytemuck::bytes_of(&expected)
            );
        }
    }
    assert_eq!(editor.document.state.project, before);
    assert_eq!(key(&editor.document, id), original_key);
}

#[test]
fn source_thumbnails_use_each_photos_viewing_white_and_share_canvas_exposure() {
    use crate::raw::SourceWhiteBalance;
    let directory = tempfile::tempdir().unwrap();
    let original = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/raw/patches.dng"),
    )
    .unwrap();
    let neutral = directory.path().join("neutral.dng");
    let red = directory.path().join("red.dng");
    std::fs::write(&neutral, &original).unwrap();
    std::fs::write(&red, super::super::tests::dng_with_red_as_shot(&original)).unwrap();
    let mut editor = super::super::tests::complete_document_operation(
        Editor::state(),
        Duration::from_secs(15),
        |editor, cx| editor.add_raws(vec![neutral, red], cx),
    );
    let ids = editor.document.state.project.order.clone();
    let before = editor.document.state.project.clone();
    let keys = ids
        .iter()
        .map(|id| key(&editor.document, *id))
        .collect::<Vec<_>>();
    let parameters = |editor: &Editor, id| {
        editor
            .thumbnail_parameters(editor.document.state.project.source(id).unwrap())
            .unwrap()
            .parameters()
    };
    editor.source_exposure = 0.75;
    let daylight = parameters(&editor, ids[0]);
    assert_eq!(
        bytemuck::bytes_of(&daylight),
        bytemuck::bytes_of(&parameters(&editor, ids[1]))
    );
    editor.source_white_balance = SourceWhiteBalance::AsShot;
    let neutral = parameters(&editor, ids[0]);
    let red = parameters(&editor, ids[1]);
    assert_ne!(bytemuck::bytes_of(&neutral), bytemuck::bytes_of(&red));
    for id in &ids {
        editor.document.visit.current_source = Some(*id);
        let selected = editor.source_parameters(editor.source_exposure).unwrap();
        assert_eq!(
            bytemuck::bytes_of(&selected),
            bytemuck::bytes_of(&parameters(&editor, *id))
        );
        assert_eq!(
            bytemuck::bytes_of(&neutral),
            bytemuck::bytes_of(&parameters(&editor, ids[0]))
        );
    }
    editor.source_exposure = -1.;
    assert_ne!(
        bytemuck::bytes_of(&red),
        bytemuck::bytes_of(&parameters(&editor, ids[1]))
    );
    assert_eq!(editor.document.state.project, before);
    assert_eq!(
        ids.iter()
            .map(|id| key(&editor.document, *id))
            .collect::<Vec<_>>(),
        keys
    );
}

#[test]
fn negative_source_preview_routes_libraw_and_sdk_viewing_white_to_canvas_and_cards() {
    use crate::raw::{SourceWhiteBalance, fixture, sony_fixture};
    use glam::DMat3;

    let sdk = fixture::bayer_dng_with_as_shot([1800, 2200, 2800], [2, 1, 3]);
    let native = sony_fixture::source_with_as_shot(sony_fixture::Order::Little, vec![], [4, 1, 2]);
    let ev = 0.5_f64;
    let display_gain = 2. * ev.exp2();
    for (path, uses_sdk) in [(native.path(), false), (sdk.path(), true)] {
        let editor = super::super::tests::authored_fixture(&[]);
        let mut editor = super::super::tests::complete_document_operation(
            editor,
            Duration::from_secs(15),
            |editor, cx| editor.add_raws(vec![path.into()], cx),
        );
        editor.source_exposure = ev;
        editor.source_white_balance = SourceWhiteBalance::AsShot;
        let ready = editor.document.visit.canvas.ready.as_ref().unwrap();
        assert!(editor.input().is_negative() && !editor.input().ready());
        assert_eq!(ready.record.development.decode.uses_sdk(), uses_sdk);
        assert_eq!(ready.developed.white_balance(), crate::project::UNITY_WB);

        // Use a separate as-shot development as the reference, not SourcePreview.
        let balanced = DevelopedSource::open(path, None).unwrap();
        assert_ne!(balanced.white_balance(), crate::project::UNITY_WB);
        let source_ap1 = ready.developed.camera_to_ap1() * ready.developed.pixel(32, 32).unwrap();
        let balanced_ap1 = balanced.camera_to_ap1() * balanced.pixel(32, 32).unwrap();
        assert!((balanced_ap1 - source_ap1).abs().max_element() > 0.01);
        let source = editor.document.project.source(ready.record.id).unwrap();
        let canvas = editor.source_parameters(ev).unwrap();
        let card = editor.thumbnail_parameters(source).unwrap().parameters();
        for (consumer, parameters) in [("canvas", canvas), ("card", card)] {
            let post = DMat3::from_cols_array_2d(
                &parameters
                    .post
                    .map(|column| column.truncate().as_dvec3().to_array()),
            );
            let actual = post * source_ap1;
            let expected = balanced_ap1 * display_gain;
            // Separate development can quantize at different WB scales.
            assert!(
                (actual - expected).abs().max_element() <= 8. * display_gain / 65535.,
                "{path:?} {consumer}: {actual:?} != {expected:?}"
            );
        }
    }
}

#[test]
fn digital_source_inspection_does_not_balance_as_shot_development_twice() {
    use crate::raw::SourceWhiteBalance;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("digital.dng");
    let original = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/raw/patches.dng"),
    )
    .unwrap();
    std::fs::write(&path, super::super::tests::dng_with_red_as_shot(&original)).unwrap();
    let native = crate::raw::sony_fixture::source_with_as_shot(
        crate::raw::sony_fixture::Order::Little,
        vec![],
        [4, 1, 2],
    );
    let (device, queue) = pollster::block_on(async {
        let adapter = crate::gpu::instance()
            .request_adapter(&Default::default())
            .await
            .unwrap();
        crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap()
    });
    for (path, uses_sdk) in [(path, true), (native.path().to_owned(), false)] {
        let mut editor = Editor::state();
        editor.initialize_viewer(&device, &queue);
        editor.document.state.project.input = InputSettings::Digital;
        editor.document.import(&[path]).unwrap();
        editor.document.project.input = InputSettings::Digital;
        editor.document.source = true;
        editor.source_exposure = 0.37;
        let id = editor.document.state.project.order[0];
        let source = editor.document.state.project.source(id).unwrap().clone();
        assert_eq!(source.development.decode.uses_sdk(), uses_sdk);
        assert_ne!(
            source.development.decode.white_balance,
            crate::project::UNITY_WB
        );
        let expected = ProcessingParameters::source_inspection(1.37).unwrap();
        let positive = ProcessingParameters::digital(
            editor.document.project.roll,
            glam::DMat3::from_cols_array_2d(&source.development.camera_to_ap1),
        )
        .unwrap();
        for white in [SourceWhiteBalance::Daylight, SourceWhiteBalance::AsShot] {
            editor.source_white_balance = white;
            let actual = editor.source_parameters_for(&source, 0.37).unwrap();
            assert_eq!(bytemuck::bytes_of(&actual), bytemuck::bytes_of(&expected));
            assert_eq!(
                bytemuck::bytes_of(&editor.thumbnail_parameters(&source).unwrap().parameters()),
                bytemuck::bytes_of(&positive)
            );
        }
    }
}

#[test]
fn critical_pressure_retires_gpu_ticket_once_and_drops_optional_images() {
    let document = fixture();
    let id = document.project.order[0];
    let (mut thumbnails, _requests) = controlled();
    thumbnails.apply_test_budgets(memory::CacheBudgets::for_memory(
        48 << 30,
        memory::Pressure::Normal,
    ));
    thumbnails
        .processed
        .cache
        .insert(key(&document, id), Err("cached error".into()));
    typed_ticket(&mut thumbnails, key(&document, document.project.order[1]));
    let generation = thumbnails
        .processed
        .generation
        .load(std::sync::atomic::Ordering::Relaxed);
    let critical = memory::CacheBudgets::for_memory(48 << 30, memory::Pressure::Critical);
    thumbnails.apply_test_budgets(critical);
    assert!(thumbnails.processed.cache.entries.is_empty());
    assert_eq!(
        thumbnails
            .processed
            .generation
            .load(std::sync::atomic::Ordering::Relaxed),
        generation + 1
    );
    thumbnails.apply_test_budgets(critical);
    assert_eq!(
        thumbnails
            .processed
            .generation
            .load(std::sync::atomic::Ordering::Relaxed),
        generation + 1
    );
}

#[test]
fn visible_then_eager_rendering_does_not_wait_for_refinement_or_grading_idle() {
    let mut editor = Editor::state();
    *editor.document = fixture();
    editor.memory_pressure = memory::Pressure::Normal;
    editor.apply_cache_budgets();
    let first = editor.document.state.project.order[0];
    let last = *editor.document.state.project.order.last().unwrap();
    for id in editor
        .document
        .project
        .order
        .clone()
        .into_iter()
        .filter(|id| *id != first && *id != last)
    {
        editor
            .document
            .thumbnails
            .processed
            .cache
            .insert(key(&editor.document, id), Err("already visited".into()));
    }
    let (commands, requests) = mpsc::channel();
    editor.document.thumbnails.processed.services = Some(Services::Controlled(commands));
    // Only original-policy state is involved here, not an original producer.
    editor
        .document
        .visit
        .canvas
        .original
        .start_fixture(crate::refinement::ViewRequest {
            area: [0, 0, 1, 1].into(),
            output: [1, 1],
            frame: None,
        });
    let context = egui::Context::default();
    let budgets = memory::CacheBudgets::for_memory(48 << 30, memory::Pressure::Normal);
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|e, cx| filmstrip_frame(e, &context, budgets, cx));
        let visible = take_submission(app, &requests);
        assert_eq!(visible.job.key.source.id, first);
        assert_eq!(visible.job.priority, source_loading::Priority::Visible);
        app.enter(|e, cx| filmstrip_frame(e, &context, budgets, cx));
        app.pump();
        assert!(matches!(
            requests.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        finish_submission(visible, Err("fixture completed".into()), false);
        let eager = take_submission(app, &requests);
        assert_eq!(eager.job.key.source.id, last);
        assert!(
            eager.job.render,
            "offscreen rendering does not wait for unrelated original refinement"
        );
        assert_eq!(eager.job.priority, source_loading::Priority::Eager);
    });
}

#[test]
fn eager_zero_budget_pass_completes_unvisited_work_without_idle_or_eviction_loops() {
    let mut editor = Editor::state();
    *editor.document = fixture();
    editor.memory_pressure = memory::Pressure::Normal;
    editor.apply_cache_budgets();
    editor.set_cache_limits(cache_limits::CacheLimits {
        cpu_bytes: 0,
        gpu_bytes: 0,
    });
    let count = editor.document.state.project.order.len();
    let (commands, requests) = mpsc::channel();
    editor.document.thumbnails.processed.services = Some(Services::Controlled(commands));
    let context = egui::Context::default();
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|e, cx| {
            filmstrip_frame(
                e,
                &context,
                memory::CacheBudgets::new(e.cache_limits(), memory::Pressure::Normal),
                cx,
            )
        });
        let mut finished = Vec::new();
        let mut cpu_only = 0;
        for _ in 0..count {
            let submitted = take_submission(app, &requests);
            let job = &submitted.job;
            assert!(!finished.contains(&job.key.source.id));
            finished.push(job.key.source.id);
            cpu_only += usize::from(!job.render);
            let image = if job.render {
                Err("fixture processed".into())
            } else {
                Ok(None)
            };
            finish_submission(submitted, image, true);
        }
        app.pump();
        assert!(cpu_only > 0);
        assert_eq!(finished.len(), count);
        app.read(|e| {
            assert_eq!(e.document.thumbnails.sources.charges().retained, 0);
            assert!(
                e.document.thumbnails.processed.pending.is_none()
                    && !e.document.thumbnails.processed.work.pending()
            );
        });
        for _ in 0..4 {
            app.enter(|e, cx| {
                filmstrip_frame(
                    e,
                    &context,
                    memory::CacheBudgets::new(e.cache_limits(), memory::Pressure::Normal),
                    cx,
                )
            });
            app.pump();
            assert!(matches!(
                requests.try_recv(),
                Err(mpsc::TryRecvError::Empty)
            ));
        }
    });
}

#[test]
fn visible_work_advances_while_modal_input_remains_reserved() {
    let mut editor = Editor::state();
    *editor.document = fixture();
    editor.memory_pressure = memory::Pressure::Warning;
    editor.apply_cache_budgets();
    let ids = editor.document.state.project.order[..2].to_vec();
    let (commands, requests) = mpsc::channel();
    editor.document.thumbnails.processed.services = Some(Services::Controlled(commands));
    let modal = editor
        .activities
        .start(crate::editor::ActivityOptions::new("Independent foreground operation").modal());
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|e, cx| {
            e.apply_cache_budgets();
            e.document.thumbnails.visible = ids.clone();
            e.advance_thumbnail_demand(cx);
        });
        for id in &ids {
            let submitted = take_submission(app, &requests);
            assert_eq!(submitted.job.key.source.id, *id);
            assert_eq!(submitted.job.priority, source_loading::Priority::Visible);
            assert!(submitted.job.render);
            app.read(|e| assert!(e.interaction_blocked() && e.workspace_input.is_blocked()));
            finish_submission(submitted, Err("controlled card completed".into()), true);
        }
        app.run_until(Duration::from_secs(5), |e| {
            !e.document.thumbnails.processed.work.pending()
        });
        app.read(|e| {
            assert!(e.document.thumbnails.processed.pending.is_none());
            for id in &ids {
                assert!(
                    e.document
                        .thumbnails
                        .processed
                        .cache
                        .contains(&key(&e.document, *id))
                );
            }
            assert!(e.workspace_input.is_blocked());
        });
        drop(modal);
        app.read(|e| assert!(!e.workspace_input.is_blocked()));
    });
}

#[test]
fn worker_completion_wakes_an_awaiting_service_consumer_without_frame_polling() {
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let renderers = Arc::new(crate::editor::display::DisplayFixture::for_device(&device));
        let mut thumbnails = Thumbnails::with_disk(device, queue, renderers, None);
        let document = fixture();
        let id = document.project.order[0];
        let job = service_job(
            &thumbnails,
            key(&document, id),
            document.source_path(id).unwrap(),
            document.project.source(id).unwrap().clone(),
            None,
            true,
        );
        complete_service_request(&mut thumbnails, &document, job);
        assert!(thumbnails.processed.pending.is_none());
        assert!(matches!(
            thumbnails.processed.cache.get(&key(&document, id)),
            Some(Err(_))
        ));
    });
}

fn eager_prefetch_fixture() -> (Editor, mpsc::Receiver<Submission>) {
    let mut editor = Editor::state();
    *editor.document = fixture();
    let last = *editor.document.state.project.order.last().unwrap();
    for id in editor
        .document
        .project
        .order
        .clone()
        .into_iter()
        .filter(|id| *id != last)
    {
        editor
            .document
            .thumbnails
            .processed
            .cache
            .insert(key(&editor.document, id), Err("already visited".into()));
    }
    let (commands, requests) = mpsc::channel();
    editor.document.thumbnails.processed.services = Some(Services::Controlled(commands));
    (editor, requests)
}

impl Editor {
    fn filmstrip_with_budgets(
        &mut self,
        ui: &mut egui::Ui,
        budgets: memory::CacheBudgets,
        cx: &UiContext<'_, Self>,
    ) {
        self.memory_pressure = budgets.pressure;
        if budgets.pressure == memory::Pressure::Normal {
            self.set_cache_limits(cache_limits::CacheLimits {
                cpu_bytes: budgets.sources as u64,
                gpu_bytes: budgets.images as u64,
            });
        }
        self.filmstrip(ui, cx);
    }
}

fn filmstrip_frame(
    editor: &mut Editor,
    context: &egui::Context,
    budgets: memory::CacheBudgets,
    cx: &UiContext<'_, Editor>,
) {
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1100., 800.),
            )),
            ..Default::default()
        },
        |ui| {
            editor.disable_blocked_workspace(ui);
            editor.filmstrip_with_budgets(ui, budgets, cx);
        },
    );
    output.textures_delta.clear();
}

// These fixtures exercise real command registration and service submission, not native production.
fn take_submission(
    app: &mut crate::application::test_support::TestApplication<'_, Editor>,
    requests: &mpsc::Receiver<Submission>,
) -> Submission {
    app.pump();
    requests.try_recv().unwrap_or_else(|error| {
        let state = app.read(|e| {
            (
                e.document
                    .thumbnails
                    .processed
                    .pending
                    .as_ref()
                    .map(|(ticket, key)| (*ticket, key.source.id)),
                e.document.thumbnails.processed.services.is_some(),
                e.document.thumbnails.budgets,
                e.document.thumbnails.processed.attempted_sources.len(),
                e.document.thumbnails.processed.work.pending(),
                e.document.thumbnails.visible.is_empty(),
            )
        });
        panic!("live thumbnail command did not submit: {error:?}; {state:?}");
    })
}

fn finish_submission(
    submission: Submission,
    image: Result<Option<Arc<Product>>, String>,
    proper: bool,
) {
    assert!(
        submission
            .reply
            .send(Outcome {
                proxy: None,
                ticket: submission.job.ticket,
                key: submission.job.key,
                image,
                proper,
            })
            .is_ok()
    );
}

#[test]
fn offscreen_positive_demand_stays_cpu_only_without_space_for_its_complete_product() {
    let (mut editor, requests) = eager_prefetch_fixture();
    editor.document.state.project.set_dmin(Some([0.8; 3]));
    editor.document.state.project.set_dmax(Some([0.02; 3]));
    editor
        .document
        .thumbnails
        .processed
        .cache
        .retain(|_, _| false);
    let last = *editor.document.state.project.order.last().unwrap();
    for &id in &editor.document.state.project.order {
        if id != last {
            editor
                .document
                .thumbnails
                .processed
                .cache
                .insert(key(&editor.document, id), Err("already visited".into()));
        }
    }
    let budgets = memory::CacheBudgets::new(
        cache_limits::CacheLimits {
            cpu_bytes: 0,
            gpu_bytes: 3 << 20,
        },
        memory::Pressure::Normal,
    );
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|e, cx| filmstrip_frame(e, &egui::Context::default(), budgets, cx));
        let submitted = take_submission(app, &requests);
        assert_eq!(submitted.job.key.source.id, last);
        assert!(matches!(submitted.job.key.recipe, Ok(Some(_))));
        assert!(
            !submitted.job.render,
            "positive forecast includes the complete retained product"
        );
    });
}

#[test]
fn offscreen_card_renders_after_its_cpu_pass_when_retention_space_returns() {
    let (mut editor, requests) = eager_prefetch_fixture();
    editor.document.state.project.set_dmin(Some([0.8; 3]));
    editor.document.state.project.set_dmax(Some([0.02; 3]));
    editor
        .document
        .thumbnails
        .processed
        .cache
        .retain(|_, _| false);
    let last = *editor.document.state.project.order.last().unwrap();
    for &id in &editor.document.state.project.order {
        if id != last {
            editor
                .document
                .thumbnails
                .processed
                .cache
                .insert(key(&editor.document, id), Err("already visited".into()));
        }
    }
    let context = egui::Context::default();
    editor.set_cache_limits(cache_limits::CacheLimits {
        cpu_bytes: 0,
        gpu_bytes: 3 << 20,
    });
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|e, cx| filmstrip_frame(e, &context, e.document.thumbnails.budgets, cx));
        let cpu = take_submission(app, &requests);
        assert_eq!(cpu.job.key.source.id, last);
        assert!(!cpu.job.render);
        finish_submission(cpu, Ok(None), true);
        app.run_until(Duration::from_secs(5), |e| {
            !e.document.thumbnails.processed.work.pending()
        });
        app.enter(|e, cx| {
            e.document.visit.canvas.original.last_edit = std::time::Instant::now();
            e.set_cache_limits(cache_limits::CacheLimits {
                cpu_bytes: 0,
                gpu_bytes: 64 << 20,
            });
            filmstrip_frame(e, &context, e.document.thumbnails.budgets, cx);
        });
        let image = take_submission(app, &requests);
        assert_eq!(image.job.key.source.id, last);
        assert!(
            image.job.render,
            "CPU completion must not suppress a later GPU card"
        );
    });
}

#[test]
fn view_activity_preserves_offscreen_work_but_a_visible_miss_takes_priority() {
    let (editor, requests) = eager_prefetch_fixture();
    let last = *editor.document.state.project.order.last().unwrap();
    let context = egui::Context::default();
    let budgets = memory::CacheBudgets::for_memory(48 << 30, memory::Pressure::Normal);
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|e, cx| filmstrip_frame(e, &context, budgets, cx));
        let offscreen = take_submission(app, &requests);
        assert_eq!(offscreen.job.key.source.id, last);
        assert!(offscreen.job.render);
        let ticket = offscreen.job.ticket;
        app.enter(|e, cx| {
            e.document.visit.canvas.original.last_edit = std::time::Instant::now();
            filmstrip_frame(e, &context, budgets, cx);
        });
        app.pump();
        assert!(matches!(
            requests.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        app.read(|e| {
            assert_eq!(
                e.document
                    .thumbnails
                    .processed
                    .pending
                    .as_ref()
                    .map(|p| p.0),
                Some(ticket),
                "view activity does not retire unrelated thumbnail demand",
            )
        });
        let first = app.read(|e| e.document.state.project.order[0]);
        app.enter(|e, cx| {
            e.document
                .thumbnails
                .processed
                .cache
                .retain(|key, _| key.source.id != first);
            filmstrip_frame(e, &context, budgets, cx);
        });
        let visible = take_submission(app, &requests);
        assert_ne!(ticket, visible.job.ticket);
        assert_eq!(visible.job.key.source.id, first);
        assert_eq!(visible.job.priority, source_loading::Priority::Visible);
        assert!(visible.job.render);
        let current = visible.job.ticket;
        finish_submission(offscreen, Ok(None), true);
        app.pump();
        app.read(|e| {
            assert_eq!(
                e.document
                    .thumbnails
                    .processed
                    .pending
                    .as_ref()
                    .map(|p| p.0),
                Some(current),
                "retired GPU work cannot replace the current visible ticket",
            )
        });
        finish_submission(visible, Err("visible card completed".into()), true);
        let resumed = take_submission(app, &requests);
        assert_eq!(resumed.job.key.source.id, last);
        assert!(resumed.job.render);
        assert_eq!(resumed.job.priority, source_loading::Priority::Eager);
    });
}

#[test]
fn memory_pressure_suspends_eager_prefetch_without_blocking_visible_work() {
    for pressure in [
        memory::Pressure::Normal,
        memory::Pressure::Warning,
        memory::Pressure::Critical,
    ] {
        let (mut editor, requests) = eager_prefetch_fixture();
        if pressure != memory::Pressure::Normal {
            let first = editor.document.project.order[0];
            editor
                .document
                .thumbnails
                .processed
                .cache
                .retain(|key, _| key.source.id != first);
        }
        let context = egui::Context::default();
        let budgets = memory::CacheBudgets::for_memory(48 << 30, pressure);
        crate::application::test_support::with_application(editor, |app| {
            app.enter(|e, cx| filmstrip_frame(e, &context, budgets, cx));
            if pressure == memory::Pressure::Critical {
                app.pump();
                assert!(matches!(
                    requests.try_recv(),
                    Err(mpsc::TryRecvError::Empty)
                ));
                app.read(|e| {
                    assert!(
                        e.document.thumbnails.processed.pending.is_none()
                            && !e.document.thumbnails.processed.work.pending()
                    )
                });
                return;
            }
            let submitted = take_submission(app, &requests);
            let expected = app.read(|e| {
                if pressure == memory::Pressure::Normal {
                    *e.document.state.project.order.last().unwrap()
                } else {
                    e.document.state.project.order[0]
                }
            });
            assert_eq!(submitted.job.key.source.id, expected);
            assert_eq!(
                submitted.job.priority,
                if pressure == memory::Pressure::Normal {
                    source_loading::Priority::Eager
                } else {
                    source_loading::Priority::Visible
                }
            );
            app.enter(|e, cx| filmstrip_frame(e, &context, budgets, cx));
            app.pump();
            assert!(matches!(
                requests.try_recv(),
                Err(mpsc::TryRecvError::Empty)
            ));
        });
    }
}

#[test]
fn hidden_filmstrip_requests_rendered_thumbnails_and_keeps_resource_backoff() {
    let (mut editor, requests) = eager_prefetch_fixture();
    editor
        .document
        .thumbnails
        .processed
        .cache
        .retain(|_, _| false);
    let ids = editor.document.state.project.order.clone();
    let context = egui::Context::default();
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|e, cx| {
            let mut output = context.run_ui(Default::default(), |ui| e.hidden_filmstrip(ui, cx));
            output.textures_delta.clear();
        });
        for id in ids {
            let submitted = take_submission(app, &requests);
            assert_eq!(submitted.job.key.source.id, id);
            assert!(submitted.job.render);
            assert_eq!(submitted.job.priority, source_loading::Priority::Eager);
            finish_submission(submitted, Err("finished hidden card".into()), true);
        }
        app.pump();
        assert!(matches!(
            requests.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        app.update(|e| {
            e.document.thumbnails.processed.cache.retain(|_, _| false);
            e.document.thumbnails.processed.attempted_sources.clear();
        });
        for pressure in [memory::Pressure::Warning, memory::Pressure::Critical] {
            app.enter(|e, cx| {
                e.memory_pressure = pressure;
                e.apply_cache_budgets();
                let mut output =
                    context.run_ui(Default::default(), |ui| e.hidden_filmstrip(ui, cx));
                output.textures_delta.clear();
            });
            app.pump();
            assert!(matches!(
                requests.try_recv(),
                Err(mpsc::TryRecvError::Empty)
            ));
        }
    });
}

#[test]
fn fullscreen_and_photo_switches_keep_document_owned_thumbnail_work() {
    let (mut editor, requests) = eager_prefetch_fixture();
    let target = *editor.document.state.project.order.last().unwrap();
    super::super::tests::add_ready_fixture(&mut editor);
    editor
        .document
        .thumbnails
        .processed
        .cache
        .retain(|_, _| false);
    for id in editor.document.state.project.order.clone() {
        if id != target {
            editor
                .document
                .thumbnails
                .processed
                .cache
                .insert(key(&editor.document, id), Err("already prepared".into()));
        }
    }
    let context = egui::Context::default();
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| editor.advance_thumbnail_demand(cx));
        let submitted = take_submission(app, &requests);
        assert_eq!(submitted.job.key.source.id, target);
        assert!(submitted.job.render);
        let ticket = submitted.job.ticket;
        app.update(|editor| {
            editor.toggle_fullscreen(&context);
            assert!(
                editor.fullscreen.is_some(),
                "real fullscreen entry was admitted"
            );
            assert_eq!(
                editor
                    .document
                    .thumbnails
                    .processed
                    .pending
                    .as_ref()
                    .unwrap()
                    .0,
                ticket
            );
        });
        app.enter(|editor, cx| {
            let mut output =
                context.run_ui(Default::default(), |ui| editor.hidden_filmstrip(ui, cx));
            output.textures_delta.clear();
            assert_eq!(
                editor
                    .document
                    .thumbnails
                    .processed
                    .pending
                    .as_ref()
                    .unwrap()
                    .0,
                ticket
            );
            let visit = editor.visit_lifetime();
            editor.select_roll_photo(1, egui::Modifiers::NONE, cx);
            assert!(
                visit.upgrade().is_none(),
                "fixture must replace the active photo visit"
            );
            assert_eq!(
                editor
                    .document
                    .thumbnails
                    .processed
                    .pending
                    .as_ref()
                    .unwrap()
                    .0,
                ticket
            );
        });
        finish_submission(submitted, Err("prepared across departure".into()), true);
        app.run_until(Duration::from_secs(5), |editor| {
            !editor.document.thumbnails.processed.work.pending()
        });
        app.read(|editor| {
            assert!(
                editor
                    .document
                    .thumbnails
                    .processed
                    .cache
                    .contains(&key(&editor.document, target))
            );
        });
        assert!(
            requests.try_recv().is_err(),
            "no replacement or duplicate thumbnail request"
        );
    });
}

#[test]
fn modal_input_preserves_the_existing_current_visible_ticket() {
    let mut editor = super::super::tests::fixture();
    editor.document = editor.document.replacement(fixture());
    let id = editor.document.state.project.order[0];
    let (thumbnails, requests) = controlled();
    editor.document.thumbnails = thumbnails.with_sources(editor.document.cache.clone());
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|e, cx| {
            e.document.thumbnails.visible = vec![id];
            e.advance_thumbnail_demand(cx);
        });
        let submitted = take_submission(app, &requests);
        let modal = app.read(|e| {
            e.activities.start(
                crate::editor::ActivityOptions::new("Independent foreground operation").modal(),
            )
        });
        app.enter(|e, cx| e.advance_thumbnail_demand(cx));
        app.pump();
        assert!(matches!(
            requests.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        app.read(|e| {
            assert_eq!(
                e.document
                    .thumbnails
                    .processed
                    .pending
                    .as_ref()
                    .map(|p| p.0),
                Some(submitted.job.ticket)
            )
        });
        drop(modal);
        app.read(|e| assert!(!e.workspace_input.is_blocked()));
    });
}

#[test]
fn crop_draft_preserves_offscreen_rendering_and_its_completion() {
    let (mut editor, requests) = eager_prefetch_fixture();
    super::super::tests::add_ready_fixture(&mut editor);
    let last = *editor.document.state.project.order.last().unwrap();
    let image_key = key(&editor.document, last);
    for &id in &editor.document.state.project.order {
        if id != last {
            editor
                .document
                .thumbnails
                .processed
                .cache
                .insert(key(&editor.document, id), Err("already visited".into()));
        }
    }
    let context = egui::Context::default();
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|e, cx| {
            e.request_thumbnail(image_key.clone(), true, source_loading::Priority::Eager, cx)
        });
        let pending = take_submission(app, &requests);
        let ticket = pending.job.ticket;
        app.enter(|e, cx| {
            e.begin_crop();
            assert!(e.document.crop_edit().is_some());
            e.document.visit.canvas.original.last_edit = std::time::Instant::now();
            filmstrip_frame(e, &context, e.document.thumbnails.budgets, cx);
            assert_eq!(
                e.document
                    .thumbnails
                    .processed
                    .pending
                    .as_ref()
                    .map(|p| p.0),
                Some(ticket)
            );
        });
        app.pump();
        assert!(matches!(
            requests.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        finish_submission(pending, Err("controlled card completed".into()), true);
        app.run_until(Duration::from_secs(5), |e| {
            !e.document.thumbnails.processed.work.pending()
        });
        app.read(|e| {
            assert!(e.cropping());
            assert!(e.document.thumbnails.processed.cache.contains(&image_key));
            assert!(e.document.thumbnails.processed.pending.is_none());
        });
    });
}

#[test]
fn camera_product_forecast_bounds_a_square_continuous_source() {
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let renderer = crate::render_fixture::RenderFixture::new(&device, &queue)
            .await
            .unwrap();
        let mut document = fixture();
        let id = document.project.order[0];
        let development = &mut document.project.source_mut(id).unwrap().development;
        development.dimensions = [256, 256];
        development.active_area = [0, 0, 256, 256];
        let image = CameraCalculation::new_continuous_shared(
            renderer.evaluation().clone(),
            renderer.looks().clone(),
            renderer.drt(OutputTarget::DisplayP3),
            [256, 256],
            &vec![[1000.25, 2000.5, 3000.75, 0.]; 256 * 256],
            glam::DMat3::IDENTITY,
            None,
        )
        .await
        .unwrap();
        let product = Product::camera(Arc::new(image));
        assert!(key(&document, id).estimated_product_bytes().unwrap() >= product.byte_len());
    });
}

#[test]
fn warm_normal_roll_survives_rapid_forward_and_reverse_scrolling() {
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let renderer = crate::render_fixture::RenderFixture::new(&device, &queue)
            .await
            .unwrap();
        let mut editor = Editor::state();
        editor.presentation = Ok(Presentation::new(&device).await.unwrap());
        *editor.document = fixture();
        editor.document.thumbnails.processed.gpu = Some(ThumbnailGpu::fixture(
            &device,
            &queue,
            &crate::editor::display::DisplayFixture::for_device(&device),
        ));
        editor.document.state.project.order.truncate(36);
        editor.set_cache_limits(cache_limits::CacheLimits {
            cpu_bytes: 0,
            gpu_bytes: 256 << 20,
        });
        for id in editor.document.state.project.order.clone() {
            let image = Arc::new(
                CameraCalculation::new_shared(
                    renderer.evaluation().clone(),
                    renderer.looks().clone(),
                    renderer.drt(OutputTarget::DisplayP3),
                    [256, 256],
                    &vec![[0; 4]; 256 * 256],
                    glam::DMat3::IDENTITY,
                    None,
                )
                .await
                .unwrap(),
            );
            editor
                .document
                .thumbnails
                .processed
                .cache
                .insert(key(&editor.document, id), Ok(Product::camera(image)));
        }
        let context = egui::Context::default();
        let mut names = std::collections::HashSet::new();
        for delta in [0., -4000., -4000., 4000., 4000., -4000., 4000.] {
            for frame in 0..12 {
                let mut output = context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1100., 800.),
                        )),
                        events: if frame == 0 {
                            vec![
                                egui::Event::PointerMoved(egui::pos2(550., 750.)),
                                egui::Event::MouseWheel {
                                    unit: egui::MouseWheelUnit::Point,
                                    phase: egui::TouchPhase::Move,
                                    delta: egui::vec2(delta, 0.),
                                    modifiers: egui::Modifiers::NONE,
                                },
                            ]
                        } else {
                            vec![]
                        },
                        ..Default::default()
                    },
                    |ui| editor.filmstrip(ui, &crate::application::UiContext::render_only()),
                );
                output.textures_delta.clear();
                if frame == 11 {
                    assert!(
                        output
                            .shapes
                            .iter()
                            .any(|shape| matches!(shape.shape, egui::Shape::Callback(_))),
                        "settled warm filmstrip must emit thumbnail draws after scrolling by {delta}",
                    );
                }
                for shape in output.shapes {
                    if let egui::Shape::Text(text) = shape.shape {
                        assert_ne!(text.galley.job.text, "…", "warm thumbnail was evicted");
                        if text.galley.job.text.starts_with("photo-") {
                            names.insert(text.galley.job.text.clone());
                        }
                    }
                }
            }
        }
        assert!(names.contains("photo-0.ARW") && names.contains("photo-35.ARW"));
        assert_eq!(editor.document.thumbnails.processed.cache.entries.len(), 36);
    });
}

#[test]
fn critical_pressure_releases_the_seed_when_the_working_source_is_gone() {
    let document: crate::editor::document_scope::DocumentScope = fixture().into();
    let source = document.project.source(document.project.order[0]).unwrap();
    let mut thumbnails = Thumbnails::default();
    thumbnails = thumbnails.with_sources(document.cache.clone());
    thumbnails.sources.set_budget(0);
    thumbnails.seed(
        source,
        FileKey::new(&document.source_path(source.id).unwrap()),
        Arc::new(Proxy {
            identity: None,
            width: 1,
            height: 1,
            pixels: vec![[0.; 4]].into(),
            matrix: glam::DMat3::IDENTITY,
        }),
    );
    assert_eq!(thumbnails.sources.proxy_count(), 1);
    thumbnails.release_selected();
    assert_eq!(thumbnails.sources.proxy_count(), 0);
}

#[test]
fn obsolete_scroll_work_is_replaced_once_without_dropping_valid_source_seeds() {
    let document = fixture();
    let id = document.project.order[0];
    let next = document.project.order[1];
    let mut editor = super::super::tests::fixture();
    editor.document = editor.document.replacement(document);
    let (thumbnails, requests) = controlled();
    editor.document.thumbnails = thumbnails.with_sources(editor.document.cache.clone());
    editor.document.thumbnails.seed(
        editor.document.state.project.source(id).unwrap(),
        FileKey::new(&editor.document.source_path(id).unwrap()),
        Arc::new(Proxy {
            identity: None,
            width: 1,
            height: 1,
            pixels: vec![[1.; 4]].into(),
            matrix: glam::DMat3::IDENTITY,
        }),
    );
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|e, cx| {
            e.document.thumbnails.visible = vec![id];
            e.advance_thumbnail_demand(cx);
        });
        let old = take_submission(app, &requests);
        app.enter(|e, cx| {
            e.document.thumbnails.visible = vec![next];
            e.advance_thumbnail_demand(cx);
        });
        let replacement = take_submission(app, &requests);
        assert_ne!(old.job.ticket, replacement.job.ticket);
        assert_eq!(replacement.job.key.source.id, next);
        app.enter(|e, cx| e.advance_thumbnail_demand(cx));
        app.pump();
        assert!(matches!(
            requests.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        app.read(|e| {
            assert_eq!(
                e.document
                    .thumbnails
                    .processed
                    .pending
                    .as_ref()
                    .map(|p| p.0),
                Some(replacement.job.ticket)
            );
            assert_eq!(e.document.thumbnails.sources.proxy_count(), 1);
        });
    });
}

#[test]
fn disk_worker_reuses_camera_pixels_and_reopening_uses_a_new_identity() {
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("not-a-raw.ARW");
        std::fs::write(&path, b"These bytes cannot be developed by LibRaw").unwrap();
        let mut document = Document::default();
        let mut source = fixture().project.sources.remove(0);
        source.path = path.clone();
        source.development.dimensions = [2, 1];
        source.development.active_area = [0, 0, 2, 1];
        let development = Development::new([1.; 4]);
        let id = document
            .register_with_development(source, development.clone())
            .unwrap();
        document.project.input = crate::processing::InputSettings::Film {
            interpretation: crate::processing::FilmInterpretation::Negative {
                dmin: None,
                dmax: None,
                response: crate::processing::Response::film(),
                gamma: crate::processing::DEFAULT_GAMMA,
                balance: Default::default(),
            },
            noise_reduction: Default::default(),
        };
        let source = document.project.source(id).unwrap().clone();
        let disk = disk::DiskCache::at(directory.path().join("cache"));
        disk.store(
            &SourceKey::new(&source, FileKey::new(&path)),
            &Proxy {
                identity: None,
                width: 2,
                height: 1,
                pixels: vec![[1., 2., 3., 0.]; 2].into(),
                matrix: glam::DMat3::IDENTITY,
            },
        )
        .unwrap();
        let renderers = Arc::new(crate::editor::display::DisplayFixture::for_device(&device));
        let mut thumbnails =
            Thumbnails::with_disk(device.clone(), queue.clone(), renderers.clone(), Some(disk));
        let job = service_job(
            &thumbnails,
            key(&document, id),
            path.clone(),
            source.clone(),
            None,
            true,
        );
        complete_service_request(&mut thumbnails, &document, job);
        assert_eq!(
            thumbnails.ready_count(&document, OutputTarget::DisplayP3),
            1
        );
        document.project.set_dmin(Some([0.8; 3]));
        document.project.set_dmax(Some([0.02; 3]));
        let mut positive = Thumbnails::with_disk(
            device.clone(),
            queue.clone(),
            renderers.clone(),
            Some(disk::DiskCache::at(directory.path().join("cache"))),
        );
        let job = service_job(
            &positive,
            key(&document, id),
            path.clone(),
            source.clone(),
            None,
            true,
        );
        complete_service_request(&mut positive, &document, job);
        assert!(
            positive
                .processed
                .cache
                .get(&key(&document, id))
                .unwrap()
                .as_ref()
                .unwrap()
                .positive()
                .is_some(),
            "a fresh session must grade its disk camera proxy without reopening the RAW"
        );
        std::fs::write(&path, b"changed").unwrap();
        document.capture_source_files().unwrap();
        let mut restarted = Thumbnails::with_disk(
            device,
            queue,
            renderers,
            Some(disk::DiskCache::at(directory.path().join("cache"))),
        );
        let job = service_job(&restarted, key(&document, id), path, source, None, true);
        complete_service_request(&mut restarted, &document, job);
        assert!(
            matches!(restarted.processed.cache.get(&key(&document, id)).unwrap(), Err(error) if !error.contains("content changed"))
        );
        assert!(
            disk::DiskCache::at(directory.path().join("cache"))
                .load(&key(&document, id).source)
                .unwrap()
                .is_none()
        );
    });
}

#[test]
fn replacing_a_document_releases_thumbnail_images_even_for_identical_project_data() {
    pollster::block_on(async {
        let (mut editor, _, _) = crate::editor::processing::tests::fixture().await;
        let id = editor.document.visit.current_source.unwrap();
        let image = editor
            .document
            .visit
            .canvas
            .ready
            .as_ref()
            .unwrap()
            .proxy
            .image(editor.document.target())
            .unwrap();
        let pixels = Arc::downgrade(&image);
        let product = Product::camera(image);
        let retained = Arc::downgrade(&product);
        editor
            .document
            .thumbnails
            .processed
            .cache
            .insert(key(&editor.document, id), Ok(product));
        assert!(
            retained.upgrade().is_some(),
            "the fixture must actually retain an image"
        );
        let cache = Arc::downgrade(&editor.document.cache);
        let kernels = editor.document.visit.working_view.kernels.clone();
        let captured = editor.document.capture();
        let accepted = captured.project.clone();
        editor.document = editor.document.replacement(captured);
        assert_eq!(editor.document.state.project, accepted);
        assert!(
            retained.upgrade().is_none(),
            "the old document's thumbnail product survived"
        );
        assert!(
            pixels.upgrade().is_none(),
            "rendered pixels survived their document owners"
        );
        assert!(
            cache.upgrade().is_none(),
            "shared infrastructure must not retain document caches"
        );
        assert!(
            editor
                .document
                .thumbnails
                .processed
                .cache
                .entries
                .is_empty()
        );
        assert!(Arc::ptr_eq(
            &kernels,
            &editor.document.visit.working_view.kernels
        ));
        assert!(Arc::ptr_eq(
            &editor.document.cache,
            &editor.document.thumbnails.sources
        ));
    });
}
