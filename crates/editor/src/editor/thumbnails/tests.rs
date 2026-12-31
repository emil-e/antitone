use super::*;
use crate::photographic::parameters::ProcessingParameters;

mod correction;

impl Thumbnails {
    pub(in crate::editor) fn visible_order(&self) -> Vec<SourceId> {
        self.images.borrow().visible.clone()
    }

    pub(in crate::editor) fn preview(&self) -> std::cell::Ref<'_, Preview> {
        std::cell::Ref::map(self.images.borrow(), |images| &images.preview)
    }

    pub(in crate::editor) fn ready_count(
        &self,
        document: &Document,
        target: OutputTarget,
    ) -> usize {
        self.images.borrow().ready_count(document, target)
    }

    pub(super) fn finish_visible_draws(&self) {
        self.images.borrow().finish_visible_draws();
    }
}

impl Editor {
    pub(in crate::editor) fn thumbnail_images(&self) -> std::cell::Ref<'_, ThumbnailImages> {
        self.document.thumbnails.images.borrow()
    }

    pub(in crate::editor) fn thumbnail_images_mut(&self) -> std::cell::RefMut<'_, ThumbnailImages> {
        self.document.thumbnails.images.borrow_mut()
    }

    pub(in crate::editor) fn disable_thumbnails(&self) {
        *self.document.thumbnails.images.borrow_mut() =
            ThumbnailImages::default().with_sources(self.document.cache.clone());
    }

    pub(in crate::editor) fn use_test_thumbnails(&self, disk: Option<disk::DiskCache>) {
        *self.document.thumbnails.images.borrow_mut() = self.test_thumbnails(disk);
    }

    pub(super) fn thumbnail_roll(&self) -> Roll {
        Roll::read(&self.document.editing.reader(), &self.display.output).unwrap()
    }

    pub(super) fn thumbnail_key(&self, source: &Source) -> ImageKey {
        self.thumbnail_roll()
            .key(source, &self.document.thumbnails.preview())
    }

    pub(super) fn thumbnail_recipe(
        &self,
        id: SourceId,
    ) -> Result<Option<Arc<crate::image_recipe::ImageRecipe>>, String> {
        self.thumbnail_roll()
            .recipe(id, &self.document.thumbnails.preview())
    }

    pub(super) fn thumbnail_request(&self, source: &Source) -> Result<PhotographRequest, String> {
        self.thumbnail_roll().request(
            &self.thumbnail_key(source),
            true,
            self.document.view().viewing(),
        )
    }

    pub(in crate::editor) fn thumbnails_without_disk(&self) -> ThumbnailImages {
        self.test_thumbnails(None)
    }

    fn test_thumbnails(&self, disk: Option<disk::DiskCache>) -> ThumbnailImages {
        let renderer = self.display.renderer.as_ref().unwrap();
        let backend = self.source_backend.clone().unwrap();
        let mut state = ThumbnailImages::with_gpu(
            renderer.clone(),
            disk,
            backend,
            self.document.thumbnails.images.borrow().card_limit,
        );
        state.set_limits(state.default_limits());
        state.with_sources(self.document.cache.clone())
    }
}

fn controlled() -> (ThumbnailImages, mpsc::Receiver<Submission>) {
    let (commands, requests) = mpsc::channel();
    let mut thumbnails = ThumbnailImages::default();
    thumbnails.processed.services = Some(Services::Controlled(commands));
    (thumbnails, requests)
}

pub(super) type ServiceResults = Vec<Result<Outcome, Stopped>>;

// Standalone service input: no Editor command, continuation ownership or admission claim.
pub(super) fn service_job(key: ImageKey, locator: PathBuf, render: bool) -> Job {
    Job {
        locator,
        cancelled: crate::cancellation::Cancellation::default(),
        ticket: Default::default(),
        key,
        render,
        priority: if render {
            source_loading::Priority::Visible
        } else {
            source_loading::Priority::Eager
        },
    }
}

pub(super) fn start_service_request<'a>(
    thumbnails: &ThumbnailImages,
    job: Job,
    cx: &UiContext<'a, ServiceResults>,
) -> crate::application::Task<()> {
    let services = thumbnails
        .processed
        .services
        .clone()
        .expect("thumbnail service");
    let acquisition = thumbnails.acquisition.clone();
    cx.spawn(move |cx| async move {
        let outcome = services.process(job, acquisition).await;
        cx.update(|results| results.push(outcome));
    })
    .unwrap()
}

pub(super) fn run_service_request(
    thumbnails: &ThumbnailImages,
    job: Job,
) -> Result<Outcome, Stopped> {
    crate::application::test_support::with_application(Vec::new(), |app| {
        let _task = start_service_request(thumbnails, job, &app.access());
        app.run_until(Duration::from_secs(30), |results| !results.is_empty());
        app.update(|results| results.pop().unwrap())
    })
}

// Real service computation, then a typed controller proposal; not command-initiation coverage.
pub(super) fn complete_service_request(
    thumbnails: &mut ThumbnailImages,
    document: &Document,
    job: Job,
) {
    let ticket = job.ticket.clone();
    let key = job.key.clone();
    thumbnails.processed.pending = Some((ticket.clone(), key.clone()));
    match run_service_request(thumbnails, job) {
        Ok(outcome) => {
            thumbnails.complete(outcome, document, key.target);
        }
        Err(_) => thumbnails.processed.stopped(ticket, key),
    }
}

// Controller-only authority fixture. No producer is scheduled by this transition.
fn typed_ticket(
    thumbnails: &mut ThumbnailImages,
    key: ImageKey,
) -> (crate::thumbnails::Ticket, ImageKey) {
    let ticket = crate::thumbnails::Ticket::default();
    thumbnails.processed.pending = Some((ticket.clone(), key.clone()));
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
            .register_fixture(
                Source {
                    starting_ev: None,
                    id: SourceId(0),
                    path,
                    adjustment_layers: Some(
                        crate::project::AdjustmentLayers::with_default_global(),
                    ),
                    repairs: Default::default(),
                    orientation: Some(Default::default()),
                    crop: None,
                },
                [0, 0, 900, 600],
            )
            .unwrap();
    }
    document
}

pub(super) fn key(document: &Document, id: SourceId) -> ImageKey {
    ImageKey {
        version: if document.project.input.ready() {
            match document.image_recipe(id) {
                Ok(recipe) => Version::Graded(Arc::new(recipe)),
                Err(error) => Version::Unavailable(error.to_string()),
            }
        } else {
            Version::Camera
        },
        source: ThumbnailSourceKey::for_document(document.project.source(id).unwrap(), document),
        target: OutputTarget::DisplayP3,
    }
}

#[test]
fn captured_locators_distinguish_sources_and_share_aliases() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("photo.ARW");
    std::fs::write(&path, b"source").unwrap();
    let original = FileKey::new(&path);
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
}

#[test]
fn queued_thumbnail_results_do_not_install_after_the_source_file_changes() {
    let mut document = fixture();
    let id = document.project.sources[0].id;
    let (mut thumbnails, _requests) = controlled();
    let (ticket, key) = typed_ticket(&mut thumbnails, key(&document, id));
    document.project.source_mut(id).unwrap().path = "replacement.ARW".into();
    thumbnails.complete(
        Outcome {
            ticket,
            key,
            image: Err("old outcome".into()),
            proper: false,
        },
        &document,
        OutputTarget::DisplayP3,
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
fn thumbnail_source_key_excludes_grading_but_checks_source_facts_for_pixel_reuse() {
    let mut document = fixture();
    let id = document.project.sources[0].id;
    let original = key(&document, id);
    let layers = document
        .project
        .source_mut(id)
        .unwrap()
        .adjustment_layers
        .as_mut()
        .unwrap();
    layers
        .edit(layers.records()[0].id, |layer| {
            layer.grade.exposure = 7.12345
        })
        .unwrap();
    document.project.input.film_baseline_mut().unwrap().exposure = 1.5;
    document
        .project
        .input
        .scan_orientation_mut()
        .unwrap()
        .flip_horizontal = true;
    document
        .project
        .input
        .scan_orientation_mut()
        .unwrap()
        .turn_clockwise();
    document
        .project
        .source_mut(id)
        .unwrap()
        .orientation
        .get_or_insert_default()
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
    let mut info = original.source.facts.info().unwrap().clone();
    info.transforms.unity.x_axis.x += 0.1;
    candidate.source.set_test_info(info);
    assert_ne!(candidate.source.store_key(), original.source.store_key());
    candidate = original.clone();
    let mut info = original.source.facts.info().unwrap().clone();
    info.transforms.as_shot = None;
    candidate.source.set_test_info(info);
    assert_ne!(candidate.source.store_key(), original.source.store_key());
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
    let mut thumbnails = ThumbnailImages::default();
    thumbnails.processed.cache.set_budget(8192);
    thumbnails.processed.cache.insert(
        key(&document, document.project.sources[0].id),
        Err("failure ".repeat(2048)),
    );
    assert!(
        thumbnails.processed.cache.entries.is_empty(),
        "failure payload must be included in retention"
    );
}

#[test]
fn repeated_failures_do_not_keep_obsolete_edits_alive() {
    let mut document = fixture();
    document.project.set_dmin(Some([0.8; 3]));
    let id = document.project.sources[0].id;
    let (mut thumbnails, _) = controlled();
    let mut previous = std::sync::Weak::new();
    for exposure in [0., 0.5, 1.] {
        document.project.grade.exposure = exposure;
        let (ticket, key) = typed_ticket(&mut thumbnails, key(&document, id));
        let current = Arc::downgrade(key.version.recipe().unwrap());
        thumbnails.complete(
            Outcome {
                ticket,
                key,
                image: Err("failed grade".into()),
                proper: true,
            },
            &document,
            OutputTarget::DisplayP3,
        );
        assert!(previous.upgrade().is_none());
        assert!(current.upgrade().is_some());
        previous = current;
    }
}

#[test]
fn correction_changes_image_identity_without_invalidating_unconverted_raw_proxies() {
    let mut document = fixture();
    document.project.set_dmin(Some([0.8; 3]));
    let id = document.project.sources[0].id;
    let plain = key(&document, id);
    let source = document.project.source(id).unwrap();
    let a = document.fixture_area(id);
    let map = Arc::new(
        crate::flat_field::FlatField::from_nodes(a, [2, 2], vec![DVec3::splat(1.1); 4]).unwrap(),
    );
    let settings = crate::flat_field::FlatFieldSettings::new(source.path.clone(), map);
    *document.project.input.flat_field_mut().unwrap() = Some(settings);
    let corrected = key(&document, id);
    assert_ne!(corrected, plain);
    assert_eq!(corrected.source, plain.source);
    let mut recreated = corrected.clone();
    Arc::make_mut(recreated.version.recipe_mut().unwrap())
        .neutral
        .set_correction(Some(Arc::new((**corrected.field().unwrap()).clone())));
    assert_eq!(corrected, recreated);
    *document.project.input.flat_field_mut().unwrap() = None;
    assert_eq!(key(&document, id), plain);
}

#[test]
fn cancelled_gpu_ticket_retires_logical_authority_and_stale_results_do_not_install() {
    let document = fixture();
    let id = document.project.sources[0].id;
    let (mut thumbnails, _requests) = controlled();
    let image_key = key(&document, id);
    let (old, old_key) = typed_ticket(&mut thumbnails, image_key.clone());
    thumbnails.processed.cancel();
    assert!(thumbnails.processed.pending.is_none());
    let (replacement, replacement_key) = typed_ticket(&mut thumbnails, image_key);
    thumbnails.complete(
        Outcome {
            ticket: old,
            key: old_key,
            image: Err("stale failure".into()),
            proper: false,
        },
        &document,
        OutputTarget::DisplayP3,
    );
    assert_eq!(
        thumbnails.processed.pending.as_ref().map(|p| p.0.clone()),
        Some(replacement.clone())
    );
    assert!(thumbnails.processed.cache.entries.is_empty());
    thumbnails.complete(
        Outcome {
            ticket: replacement,
            key: replacement_key,
            image: Ok(None),
            proper: true,
        },
        &document,
        OutputTarget::DisplayP3,
    );
    assert!(thumbnails.processed.pending.is_none());
}

#[test]
fn interpretation_edits_retire_only_the_grade_and_worker_stop_clears_pending() {
    let mut document = fixture();
    document.project.set_dmin(Some([0.8; 3]));
    let id = document.project.sources[0].id;
    let (mut thumbnails, _requests) = controlled();
    let (ticket, old_key) = typed_ticket(&mut thumbnails, key(&document, id));
    assert!(matches!(old_key.version, Version::Graded(_)));
    document.project.input = InputSettings::Digital {};
    assert_eq!(key(&document, id).source, old_key.source);
    thumbnails.complete(
        Outcome {
            ticket,
            key: old_key,
            image: Err("old grade".into()),
            proper: true,
        },
        &document,
        OutputTarget::DisplayP3,
    );
    assert!(thumbnails.processed.cache.entries.is_empty());
    let (ticket, current) = typed_ticket(&mut thumbnails, key(&document, id));
    assert_eq!(
        thumbnails.processed.attempted_sources,
        std::slice::from_ref(&current.source)
    );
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
            editor.document.install(fixture());
            let before = editor.document.accepted().project.clone();
            let context = egui::Context::default();
            context.enable_accesskit();
            let mut first_frame = true;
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
                let mut loading = 0;
                for shape in output.shapes {
                    if let egui::Shape::Text(text) = shape.shape {
                        if text.galley.job.text.starts_with("photo-") {
                            source_positions.push(text.pos);
                        } else if text.galley.job.text == "…" {
                            loading += 1;
                        }
                    }
                }
                if std::mem::take(&mut first_frame) {
                    assert_eq!(loading, source_positions.len());
                    let nodes = &output
                        .platform_output
                        .accesskit_update
                        .as_ref()
                        .unwrap()
                        .nodes;
                    assert!(nodes.iter().any(|(_, node)| {
                        node.label() == Some("photo-0.ARW")
                            && node
                                .description()
                                .is_some_and(|text| text.contains("Preparing preview."))
                    }));
                    assert!(
                        !nodes
                            .iter()
                            .any(|(_, node)| node.label() == Some("Photo updating"))
                    );
                }
                let demanded = &editor.thumbnail_images().visible;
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
            assert!(editor.document.view().loading());
            assert!((editor.preferences.filmstrip_height - resized.height()).abs() < 1.);
            assert_eq!(editor.document.accepted().project, before);
        });
    });
}

#[test]
fn restored_filmstrip_height_survives_window_constraints_and_a_fresh_context() {
    let mut editor = crate::editor::tests::fixture();
    editor.preferences.filmstrip_height = 210.;
    let before = editor.document.accepted().project.clone();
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
    assert_eq!(editor.document.accepted().project, before);
}

#[test]
fn a_tool_photograph_applies_only_to_its_card_and_only_for_that_pass() {
    let mut editor = Editor::state();
    editor.document.install(fixture());
    editor.set_dmin(Some(DVec3::new(0.2, 0.15, 0.1)));
    let selected = editor.document.accepted().project.sources[0].id;
    let other = editor.document.accepted().project.sources[1].id;
    let accepted = editor.document.photograph_for(selected).unwrap();
    let mut draft = accepted.clone();
    draft.baseline.exposure += 0.25;
    let draft = Arc::new(draft);
    let context = egui::Context::default();
    let preview = Preview {
        photograph: Some((selected, draft.clone())),
        ..Default::default()
    };
    editor.thumbnail_pass(&context, preview, &UiContext::render_only());
    assert_eq!(editor.thumbnail_recipe(selected).unwrap(), Some(draft));
    assert_eq!(
        *editor.thumbnail_recipe(other).unwrap().unwrap(),
        editor.document.photograph_for(other).unwrap()
    );
    let snapshot = editor.document.capture();
    let key = editor.thumbnail_key(snapshot.project.source(selected).unwrap());
    let request = |thumbnails: &mut ThumbnailImages, message: &str| {
        let (ticket, key) = typed_ticket(thumbnails, key.clone());
        Outcome {
            ticket,
            key,
            image: Err(message.into()),
            proper: true,
        }
    };
    let target = editor.preview_target();
    let mut thumbnails = editor.thumbnail_images_mut();
    let current = request(&mut thumbnails, "current draft");
    thumbnails.complete(current, &snapshot, target);
    assert!(thumbnails.processed.cache.contains(&key));

    let late = request(&mut thumbnails, "retired draft");
    drop(thumbnails);
    editor.thumbnail_pass(&context, Preview::default(), &UiContext::render_only());
    assert_eq!(
        *editor.thumbnail_recipe(selected).unwrap().unwrap(),
        accepted
    );
    editor
        .thumbnail_images_mut()
        .complete(late, &snapshot, target);
    assert!(matches!(
        editor.thumbnail_images_mut().processed.cache.get(&key),
        Some(Err(message)) if message == "current draft"
    ));
}

#[test]
fn unavailable_source_parameters_cannot_fall_back_to_a_calibrated_positive() {
    let mut editor = Editor::state();
    editor.document.install(fixture());
    editor.set_dmin(Some(DVec3::new(0.2, 0.15, 0.1)));

    let source = editor.document.accepted().project.sources[0].clone();
    assert!(
        editor.thumbnail_recipe(source.id).unwrap().is_some(),
        "ordinary calibrated cards must have a positive recipe"
    );
    assert!(
        editor
            .thumbnail_request(&source)
            .unwrap()
            .recipe()
            .is_some()
    );
    editor
        .thumbnail_images_mut()
        .preview
        .sources
        .push(source.id);
    assert!(editor.thumbnail_recipe(source.id).unwrap().is_none());
    assert!(editor.thumbnail_request(&source).unwrap().is_inspection());

    editor.document.view().set_source_exposure(f64::NAN);
    let failure = editor
        .source_parameters_for(&source, editor.document.view().viewing().exposure)
        .unwrap_err()
        .to_string();
    assert_eq!(editor.thumbnail_request(&source).err().unwrap(), failure);
    editor.thumbnail_images_mut().preview = Preview::default();
    assert!(editor.thumbnail_recipe(source.id).unwrap().is_some());
}

#[test]
fn thumbnail_grades_follow_roll_and_layers_without_inspection_gain_or_redecode() {
    let mut editor = Editor::state();
    editor.document.install(fixture());
    let instance = crate::gpu::instance();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(crate::gpu::submission::request_device(
        &adapter,
        &Default::default(),
    ))
    .unwrap();
    editor.initialize_viewer(
        crate::editor::display::DisplayFixture::for_device(&device).renderer(&queue),
    );
    let id = editor.document.accepted().project.sources[0].id;
    let other = editor.document.accepted().project.sources[1].id;
    editor.document.viewer.reset(Some(id));
    editor.document.view().set_source_exposure(3.);
    let source = editor
        .document
        .accepted()
        .project
        .source(id)
        .unwrap()
        .clone();
    let canvas = PhotographRequest::inspection(
        editor
            .source_parameters(editor.document.view().viewing().exposure)
            .unwrap(),
    )
    .unwrap();
    assert!(editor.thumbnail_request(&source).unwrap() == canvas);
    editor.set_dmin(Some(DVec3::new(0.2, 0.15, 0.1)));
    let recipe = |editor: &Editor, id| {
        editor
            .thumbnail_recipe(id)
            .unwrap()
            .expect("calibrated card")
    };
    let first = recipe(&editor, id);
    let other_before = recipe(&editor, other);
    assert_eq!(first.grade, source.grade_snapshot());
    let unchanged_key = key(&editor.document.accepted(), id);
    editor
        .document
        .view()
        .set_source_white_balance(crate::source::SourceWhiteBalance::AsShot);
    editor.document.view().set_source_exposure(-2.);
    assert_eq!(recipe(&editor, id), first);
    assert_eq!(key(&editor.document.accepted(), id), unchanged_key);
    let document = editor.document.accepted();
    let record = &document
        .project
        .source(id)
        .unwrap()
        .adjustment_layers
        .as_ref()
        .unwrap()
        .records()[0];
    assert_eq!(
        editor.adjustment_layer_target(),
        super::super::adjustment_layers::Target::Layer(record.id)
    );
    let mut adjustment = record.adjustment;
    adjustment.grade = GradeSettings {
        exposure: 1.25,
        tone: crate::grade::ToneSettings {
            contrast: 1.2,
            pivot: 0.25,
            preserve_colour: 0.75,
            ..Default::default()
        },
        saturation: crate::grade::SaturationSettings {
            amount: 1.3,
            vibrance: 0.25,
        },
        ..Default::default()
    };
    editor.photo_control(
        ui::ControlResponse {
            active: true,
            ..ui::ControlResponse::action(egui::Id::new("test-photo-field"), true)
        },
        move |v| *v = adjustment,
    );
    let adjusted = recipe(&editor, id);
    assert_eq!(adjusted.grade.layers()[0].grade, editor.photo_settings());
    assert_ne!(adjusted, first);
    assert_eq!(recipe(&editor, other), other_before);
    assert_eq!(key(&editor.document.accepted(), id), unchanged_key);
    editor.photo_control(
        ui::ControlResponse::action(egui::Id::new("test-photo-field"), false),
        |_| unreachable!("release did not change the value"),
    );
    let accepted_key = key(&editor.document.accepted(), id);
    assert_ne!(
        accepted_key, unchanged_key,
        "release accepts the control value"
    );
    assert_eq!(recipe(&editor, id), adjusted);
    let mut document_draft = editor.edit_project("Rendering settings").unwrap();
    let mut values = document_draft.values();
    values.input.film_baseline_mut().unwrap().exposure = 0.5;
    document_draft.replace(values);
    assert_ne!(recipe(&editor, other), other_before);
    assert_eq!(key(&editor.document.accepted(), id), accepted_key);
    drop(document_draft);
    {
        let mut document = editor.document.fixture();
        let layers = document
            .project
            .source_mut(other)
            .unwrap()
            .adjustment_layers
            .as_mut()
            .unwrap();
        layers
            .edit(layers.records()[0].id, |layer| layer.grade.exposure = -1.25)
            .unwrap();
    }
    let other_input = recipe(&editor, other);
    assert_eq!(other_input.grade.layers()[0].grade.exposure, -1.25);
    assert_eq!(
        other_input.grade,
        editor
            .document
            .accepted()
            .project
            .source(other)
            .unwrap()
            .grade_snapshot()
    );

    let mut edit = editor.edit_project("Project grade").unwrap();
    edit.update(|project| project.grade.exposure = 0.75)
        .unwrap();
    editor.commit_project(edit).unwrap();
    for (source, prior) in [(id, adjusted), (other, other_input)] {
        let thumbnail = recipe(&editor, source);
        let document = editor.document.capture().image_recipe(source).unwrap();
        assert_eq!(thumbnail.grade, document.grade);
        assert_ne!(thumbnail.grade, prior.grade);
        assert_eq!(thumbnail.grade.layers(), prior.grade.layers());
        assert_eq!(thumbnail.neutral, prior.neutral);
    }
    assert_ne!(key(&editor.document.accepted(), id), accepted_key);
}

#[test]
fn uncalibrated_thumbnails_share_inspection_ev_without_changing_grade_or_cache_identity() {
    let mut editor = super::super::tests::fixture();
    editor.document.install(fixture());
    editor.set_dmin(None);
    let id = editor.document.accepted().project.sources[0].id;
    let other = editor.document.accepted().project.sources[1].id;
    editor.document.viewer.reset(Some(id));
    let before = editor.document.accepted().project.clone();
    let original_key = key(&editor.document.accepted(), id);
    for ev in [-16.0_f64, 0., 2., 16.] {
        editor.document.view().set_source_exposure(ev);
        let expected = PhotographRequest::Inspection(
            crate::photographic::stages::interpretation::InspectionView::new(
                glam::DMat3::IDENTITY * 2.,
                ev,
            )
            .unwrap(),
            None,
        );
        for id in [id, other] {
            let thumbnail = editor
                .thumbnail_request(editor.document.accepted().project.source(id).unwrap())
                .unwrap();
            assert!(thumbnail == expected, "source exposure {ev} for {id:?}");
        }
    }
    assert_eq!(editor.document.accepted().project, before);
    assert_eq!(key(&editor.document.accepted(), id), original_key);
}

#[test]
fn source_thumbnails_use_each_photos_viewing_white_and_share_canvas_exposure() {
    use crate::source::SourceWhiteBalance;
    let directory = tempfile::tempdir().unwrap();
    let original = std::fs::read(
        std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng"),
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
    let ids = editor
        .document
        .accepted()
        .project
        .source_ids()
        .collect::<Vec<_>>();
    editor.set_source_backend(
        Some(crate::source::SourceLoader::new().provider(None)),
        None,
    );
    let sources = editor.source_provider().unwrap();
    for &id in &ids {
        editor
            .document
            .accepted()
            .inspect_fixture(id, sources.clone());
    }
    let before = editor.document.accepted().project.clone();
    let keys = ids
        .iter()
        .map(|id| key(&editor.document.accepted(), *id))
        .collect::<Vec<_>>();
    let request = |editor: &Editor, id| {
        editor
            .thumbnail_request(editor.document.accepted().project.source(id).unwrap())
            .unwrap()
    };
    editor.document.view().set_source_exposure(0.75);
    let daylight = request(&editor, ids[0]);
    assert!(daylight == request(&editor, ids[1]));
    editor
        .document
        .view()
        .set_source_white_balance(SourceWhiteBalance::AsShot);
    let neutral = request(&editor, ids[0]);
    let red = request(&editor, ids[1]);
    assert!(neutral != red);
    for id in &ids {
        editor.document.viewer.reset(Some(*id));
        let selected = PhotographRequest::inspection(
            editor
                .source_parameters(editor.document.view().viewing().exposure)
                .unwrap(),
        )
        .unwrap();
        assert!(selected == request(&editor, *id));
        assert!(neutral == request(&editor, ids[0]));
    }
    editor.document.view().set_source_exposure(-1.);
    assert!(red != request(&editor, ids[1]));
    assert_eq!(editor.document.accepted().project, before);
    assert_eq!(
        ids.iter()
            .map(|id| key(&editor.document.accepted(), *id))
            .collect::<Vec<_>>(),
        keys
    );
}

#[test]
fn negative_source_preview_routes_libraw_and_sdk_viewing_white_to_canvas_and_cards() {
    use crate::{raw_fixture, sony_fixture, source::SourceWhiteBalance};

    let sdk = raw_fixture::bayer_dng_with_as_shot([1800, 2200, 2800], [2, 1, 3]);
    let native = sony_fixture::source_with_as_shot(sony_fixture::Order::Little, vec![], [4, 1, 2]);
    let ev = 0.5_f64;
    let display_gain = 2. * ev.exp2();
    for (path, uses_sdk) in [(native.path(), false), (sdk.path(), true)] {
        let editor = super::super::tests::authored_fixture(&[]);
        let editor = super::super::tests::complete_document_operation(
            editor,
            Duration::from_secs(15),
            |editor, cx| editor.add_raws(vec![path.into()], cx),
        );
        editor.document.view().set_source_exposure(ev);
        editor
            .document
            .view()
            .set_source_white_balance(SourceWhiteBalance::AsShot);
        let ready = editor.document.view().loaded().unwrap();
        assert!(editor.input().is_negative() && !editor.input().ready());
        let header = ready.capture.capture().header();
        assert_eq!(
            matches!(header.colour, crate::raw::capture::Colour::Profile(_)),
            uses_sdk
        );
        let info = ready.capture.info();
        let transforms = info.transforms;
        let balanced = transforms.as_shot.unwrap();
        // Both views start with the same camera light. Apply the display white
        // in AP1 and compare to the direct as-shot camera transform.
        let camera = DVec3::new(0.13, 0.2, 0.1);
        let unbalanced = transforms.unity * camera;
        let expected = balanced * camera * display_gain;
        assert!((expected - unbalanced * display_gain).abs().max_element() > 0.01);
        let document = editor.document.accepted();
        let source = document
            .project
            .source(editor.document.view().id().unwrap())
            .unwrap();
        let as_shot = info.viewing().transform(SourceWhiteBalance::AsShot);
        let actual = as_shot * unbalanced * display_gain;
        assert!(
            (actual - expected).abs().max_element() < 1e-12,
            "{path:?}: {actual:?} != {expected:?}"
        );
        let expected = PhotographRequest::inspection(
            ProcessingParameters::source_preview(ev, as_shot).unwrap(),
        )
        .unwrap();
        let canvas = PhotographRequest::inspection(editor.source_parameters(ev).unwrap()).unwrap();
        assert!(canvas == expected, "{path:?}: canvas must use As Shot");
        assert!(
            editor.thumbnail_request(source).unwrap() == expected,
            "{path:?}: card must use As Shot"
        );
    }
}

#[test]
fn digital_source_inspection_and_positive_apply_as_shot_exactly_once() {
    use crate::source::SourceWhiteBalance;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("digital.dng");
    let original = std::fs::read(
        std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng"),
    )
    .unwrap();
    std::fs::write(&path, super::super::tests::dng_with_red_as_shot(&original)).unwrap();
    let native = crate::sony_fixture::source_with_as_shot(
        crate::sony_fixture::Order::Little,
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
        editor.initialize_viewer(
            crate::editor::display::DisplayFixture::for_device(&device).renderer(&queue),
        );
        {
            let mut document = editor.document.fixture();
            document.project.input = InputSettings::Digital {};
            document.import(&[path]).unwrap();
            document.project.input = InputSettings::Digital {};
        }
        editor.document.view().set_source(true);
        editor.document.view().set_source_exposure(0.37);
        let document = editor.document.accepted();
        let id = document.project.sources[0].id;
        document
            .exposure_slot(id)
            .set(crate::exposure_reference::ReferenceExposure::Recorded(0.))
            .unwrap();
        let source = document.project.source(id).unwrap().clone();
        let header = crate::raw::capture::inspect(&source.path).unwrap();
        assert_eq!(
            matches!(header.colour, crate::raw::capture::Colour::Profile(_)),
            uses_sdk
        );
        let transforms = crate::source::SourceInfo::from(&header).transforms;
        let as_shot = transforms.as_shot.unwrap();
        assert_ne!(as_shot, transforms.unity);
        let expected =
            ProcessingParameters::source_preview(0.37, as_shot * transforms.unity.inverse())
                .unwrap();
        let positive = editor.thumbnail_recipe(id).unwrap().unwrap();
        assert_eq!(
            positive.neutral.processing_transform().unwrap(),
            (crate::processing::InputInterpretation::Digital, as_shot),
            "the graded card must apply the camera's as-shot white once"
        );
        for white in [SourceWhiteBalance::Daylight, SourceWhiteBalance::AsShot] {
            editor.document.view().set_source_white_balance(white);
            let actual = editor.source_parameters_for(&source, 0.37).unwrap();
            assert_eq!(bytemuck::bytes_of(&actual), bytemuck::bytes_of(&expected));
            assert_eq!(editor.thumbnail_recipe(id).unwrap().unwrap(), positive);
        }
    }
}

#[test]
fn critical_pressure_retires_gpu_ticket_once_and_drops_optional_images() {
    let document = fixture();
    let id = document.project.sources[0].id;
    let (mut thumbnails, _requests) = controlled();
    thumbnails.apply_test_budgets(memory::CacheBudgets::for_memory(
        48 << 30,
        memory::Pressure::Normal,
    ));
    thumbnails
        .processed
        .cache
        .insert(key(&document, id), Err("cached error".into()));
    let (ticket, _) = typed_ticket(
        &mut thumbnails,
        key(&document, document.project.sources[1].id),
    );

    let critical = memory::CacheBudgets::for_memory(48 << 30, memory::Pressure::Critical);
    thumbnails.apply_test_budgets(critical);
    assert!(thumbnails.processed.cache.entries.is_empty());
    assert!(!thumbnails.processed.has_pending());
    assert!(ticket.retired());
    thumbnails.apply_test_budgets(critical);
    assert!(!thumbnails.processed.has_pending());
    assert!(ticket.retired());
}

#[test]
fn visible_then_eager_rendering_does_not_wait_for_working_view_preparation() {
    let mut editor = Editor::state();
    editor.document.install(fixture());
    editor.memory_pressure = memory::Pressure::Normal;
    editor.apply_cache_budgets();
    let first = editor.document.accepted().project.sources[0].id;
    let last = editor
        .document
        .accepted()
        .project
        .source_ids()
        .next_back()
        .unwrap();
    for id in editor
        .document
        .accepted()
        .project
        .source_ids()
        .collect::<Vec<_>>()
        .into_iter()
        .filter(|id| *id != first && *id != last)
    {
        editor.thumbnail_images_mut().processed.cache.insert(
            key(&editor.document.accepted(), id),
            Err("already visited".into()),
        );
    }
    let (commands, requests) = mpsc::channel();
    editor.thumbnail_images_mut().processed.services = Some(Services::Controlled(commands));
    let context = egui::Context::default();
    let budgets = memory::CacheBudgets::for_memory(48 << 30, memory::Pressure::Normal);
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|e, cx| {
            e.document.view().preview_mut().working.task = cx.spawn(|_| std::future::pending());
            assert!(e.document.view().preview().working.preparing());
            filmstrip_frame(e, &context, budgets, cx);
        });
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
            "offscreen rendering does not wait for working view preparation"
        );
        assert_eq!(eager.job.priority, source_loading::Priority::Eager);
    });
}

#[test]
fn eager_zero_budget_pass_completes_unvisited_work_without_idle_or_eviction_loops() {
    let mut editor = Editor::state();
    editor.document.install(fixture());
    editor.memory_pressure = memory::Pressure::Normal;
    editor.apply_cache_budgets();
    editor.set_cache_limits(cache_limits::CacheLimits {
        cpu_bytes: 0,
        gpu_bytes: 0,
    });
    editor.thumbnail_images_mut().card_limit = 0;
    let count = editor.document.accepted().project.sources.len();
    let (commands, requests) = mpsc::channel();
    editor.thumbnail_images_mut().processed.services = Some(Services::Controlled(commands));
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
        let mut samples_only = 0;
        for _ in 0..count {
            let submitted = take_submission(app, &requests);
            let job = &submitted.job;
            assert!(!finished.contains(&job.key.source.id));
            finished.push(job.key.source.id);
            samples_only += usize::from(!job.render);
            let image = if job.render {
                Err("fixture processed".into())
            } else {
                Ok(None)
            };
            finish_submission(submitted, image, true);
        }
        app.pump();
        assert!(samples_only > 0);
        assert_eq!(finished.len(), count);
        app.read(|e| {
            assert_eq!(e.thumbnail_images().sources.charges().retained, 0);
            assert!(
                e.thumbnail_images().processed.pending.is_none()
                    && !e.thumbnail_images().work.pending()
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
    editor.document.install(fixture());
    editor.memory_pressure = memory::Pressure::Warning;
    editor.apply_cache_budgets();
    let ids = editor
        .document
        .accepted()
        .project
        .source_ids()
        .take(2)
        .collect::<Vec<_>>();
    let (commands, requests) = mpsc::channel();
    editor.thumbnail_images_mut().processed.services = Some(Services::Controlled(commands));
    let modal = editor
        .activities
        .start(crate::editor::ActivityOptions::new("Independent foreground operation").modal());
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|e, cx| {
            e.apply_cache_budgets();
            e.thumbnail_images_mut().visible = ids.clone();
            e.document
                .thumbnails
                .advance(&cx.executor(), &e.display.output);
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
            !e.thumbnail_images().work.pending()
        });
        app.read(|e| {
            assert!(e.thumbnail_images().processed.pending.is_none());
            for id in &ids {
                assert!(
                    e.thumbnail_images()
                        .processed
                        .cache
                        .contains(&key(&e.document.accepted(), *id))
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
        let mut thumbnails = ThumbnailImages::with_disk(device, queue, renderers, None);
        let document = fixture();
        let id = document.project.sources[0].id;
        let job = service_job(key(&document, id), document.source_path(id).unwrap(), true);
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
    editor.document.install(fixture());
    let last = editor
        .document
        .accepted()
        .project
        .source_ids()
        .next_back()
        .unwrap();
    for id in editor
        .document
        .accepted()
        .project
        .source_ids()
        .collect::<Vec<_>>()
        .into_iter()
        .filter(|id| *id != last)
    {
        editor.thumbnail_images_mut().processed.cache.insert(
            key(&editor.document.accepted(), id),
            Err("already visited".into()),
        );
    }
    let (commands, requests) = mpsc::channel();
    editor.thumbnail_images_mut().processed.services = Some(Services::Controlled(commands));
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
        } else {
            self.apply_cache_budgets();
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
fn take_submission<T>(
    app: &mut crate::application::test_support::TestApplication<'_, T>,
    requests: &mpsc::Receiver<Submission>,
) -> Submission {
    app.pump();
    requests
        .try_recv()
        .expect("live thumbnail command did not submit")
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
                ticket: submission.job.ticket,
                key: submission.job.key,
                image,
                proper,
            })
            .is_ok()
    );
}

#[test]
fn card_completion_follows_the_working_grade_and_display_target_before_the_next_paint() {
    let mut document = fixture();
    document.project.sources.truncate(1);
    document.project.set_dmin(Some([0.8; 3]));
    document.project.rendering.display_target = OutputTarget::DisplayP3;
    let id = document.project.sources[0].id;
    let accepted = key(&document, id);
    let editing = editing::session::Editing::new(document).unwrap();
    let (images, requests) = controlled();
    let thumbnails = Thumbnails::new(editing.reader(), images);
    let cached = |key: &ImageKey| thumbnails.images.borrow().processed.cache.contains(key);
    let mut edit = editing.writer().edit("Film baseline").unwrap();
    let mut display = canvas::preview::Display::default();
    let correction = crate::editor::correction::State::default();
    crate::application::test_support::with_application((), |app| {
        {
            let mut view = thumbnails.pass(
                Default::default(),
                &display,
                View {
                    active: None,
                    viewing: Default::default(),
                    correction: correction.handle(None),
                },
                &egui::Context::default(),
                app.access().executor(),
            );
            assert!(
                view.lookup(editing.accepted().project.source(id).unwrap())
                    .thumbnail
                    .is_none()
            );
            // The inspector runs after Filmstrip but before this pass ends.
            edit.update(|project| project.input.film_baseline_mut().unwrap().exposure = 0.25)
                .unwrap();
        }
        let initial = take_submission(app, &requests);
        let initial_key = initial.job.key.clone();
        assert_eq!(initial_key.source, accepted.source);
        assert_eq!(initial_key.target, accepted.target);
        assert_eq!(
            initial_key.version.recipe().unwrap().baseline.exposure,
            0.25
        );
        assert_eq!(initial.job.priority, source_loading::Priority::Visible);

        edit.update(|project| project.input.film_baseline_mut().unwrap().exposure = 0.5)
            .unwrap();
        finish_submission(initial, Err("superseded grade".into()), true);
        let graded = take_submission(app, &requests);
        let graded_key = graded.job.key.clone();
        assert_eq!(graded_key.version.recipe().unwrap().baseline.exposure, 0.5);
        assert!(!cached(&initial_key));
        assert!(!cached(&accepted));

        edit.update(|project| project.rendering.display_target = OutputTarget::Srgb)
            .unwrap();
        finish_submission(graded, Err("superseded project target".into()), true);
        let requested = take_submission(app, &requests);
        let requested_key = requested.job.key.clone();
        assert_eq!(requested_key.target, OutputTarget::Srgb);
        assert_eq!(requested_key.version, graded_key.version);
        assert!(!cached(&graded_key));

        display.set_output(OutputTarget::DisplayP3, glam::DMat3::IDENTITY);
        finish_submission(requested, Err("superseded window target".into()), true);
        let current = take_submission(app, &requests);
        assert_eq!(current.job.key, graded_key);
        assert!(!cached(&requested_key));
        finish_submission(current, Err("current working card".into()), true);
        app.run_until(Duration::from_secs(5), |_| {
            !thumbnails.images.borrow().work.pending()
        });
        assert!(cached(&graded_key));
        assert_eq!(key(&editing.accepted(), id), accepted);
    });
}

#[test]
fn offscreen_positive_demand_stays_samples_only_without_space_for_its_complete_product() {
    let (mut editor, requests) = eager_prefetch_fixture();
    editor.document.fixture().project.set_dmin(Some([0.8; 3]));
    editor
        .thumbnail_images_mut()
        .processed
        .cache
        .retain(|_, _| false);
    let last = editor
        .document
        .accepted()
        .project
        .source_ids()
        .next_back()
        .unwrap();
    for id in editor.document.accepted().project.source_ids() {
        if id != last {
            editor.thumbnail_images_mut().processed.cache.insert(
                key(&editor.document.accepted(), id),
                Err("already visited".into()),
            );
        }
    }
    editor.thumbnail_images_mut().card_limit = 256 << 10;
    let budgets = memory::CacheBudgets::new(editor.cache_limits(), memory::Pressure::Normal);
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|e, cx| filmstrip_frame(e, &egui::Context::default(), budgets, cx));
        let submitted = take_submission(app, &requests);
        assert_eq!(submitted.job.key.source.id, last);
        assert!(matches!(submitted.job.key.version, Version::Graded(_)));
        assert!(
            !submitted.job.render,
            "positive forecast includes the complete retained product"
        );
    });
}

#[test]
fn offscreen_card_renders_after_sampling_when_retention_space_returns() {
    let (mut editor, requests) = eager_prefetch_fixture();
    editor.document.fixture().project.set_dmin(Some([0.8; 3]));
    editor
        .thumbnail_images_mut()
        .processed
        .cache
        .retain(|_, _| false);
    let last = editor
        .document
        .accepted()
        .project
        .source_ids()
        .next_back()
        .unwrap();
    for id in editor.document.accepted().project.source_ids() {
        if id != last {
            editor.thumbnail_images_mut().processed.cache.insert(
                key(&editor.document.accepted(), id),
                Err("already visited".into()),
            );
        }
    }
    let context = egui::Context::default();
    editor.thumbnail_images_mut().card_limit = 256 << 10;
    editor.apply_cache_budgets();
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|e, cx| filmstrip_frame(e, &context, e.cache_budgets(), cx));
        let samples = take_submission(app, &requests);
        assert_eq!(samples.job.key.source.id, last);
        assert!(!samples.job.render);
        finish_submission(samples, Ok(None), true);
        app.run_until(Duration::from_secs(5), |e| {
            !e.thumbnail_images().work.pending()
        });
        app.enter(|e, cx| {
            e.thumbnail_images_mut().card_limit = 64 << 20;
            filmstrip_frame(e, &context, e.cache_budgets(), cx);
        });
        let image = take_submission(app, &requests);
        assert_eq!(image.job.key.source.id, last);
        assert!(
            image.job.render,
            "sampling must not suppress a later rendered card"
        );
    });
}

#[test]
fn view_activity_preserves_offscreen_work_but_a_visible_miss_takes_priority() {
    let (editor, requests) = eager_prefetch_fixture();
    let last = editor
        .document
        .accepted()
        .project
        .source_ids()
        .next_back()
        .unwrap();
    let context = egui::Context::default();
    let budgets = memory::CacheBudgets::for_memory(48 << 30, memory::Pressure::Normal);
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|e, cx| filmstrip_frame(e, &context, budgets, cx));
        let offscreen = take_submission(app, &requests);
        assert_eq!(offscreen.job.key.source.id, last);
        assert!(offscreen.job.render);
        let ticket = offscreen.job.ticket.clone();
        app.enter(|e, cx| {
            filmstrip_frame(e, &context, budgets, cx);
        });
        app.pump();
        assert!(matches!(
            requests.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        app.read(|e| {
            assert_eq!(
                e.thumbnail_images()
                    .processed
                    .pending
                    .as_ref()
                    .map(|p| p.0.clone()),
                Some(ticket.clone()),
                "view activity does not retire unrelated thumbnail demand",
            )
        });
        let first = app.read(|e| e.document.accepted().project.sources[0].id);
        app.enter(|e, cx| {
            e.thumbnail_images_mut()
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
        let current = visible.job.ticket.clone();
        finish_submission(offscreen, Ok(None), true);
        app.pump();
        app.read(|e| {
            assert_eq!(
                e.thumbnail_images()
                    .processed
                    .pending
                    .as_ref()
                    .map(|p| p.0.clone()),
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
        let (editor, requests) = eager_prefetch_fixture();
        if pressure != memory::Pressure::Normal {
            let first = editor.document.accepted().project.sources[0].id;
            editor
                .thumbnail_images_mut()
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
                        e.thumbnail_images().processed.pending.is_none()
                            && !e.thumbnail_images().work.pending()
                    )
                });
                return;
            }
            let submitted = take_submission(app, &requests);
            let expected = app.read(|e| {
                if pressure == memory::Pressure::Normal {
                    e.document
                        .accepted()
                        .project
                        .source_ids()
                        .next_back()
                        .unwrap()
                } else {
                    e.document.accepted().project.sources[0].id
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
    let (editor, requests) = eager_prefetch_fixture();
    editor
        .thumbnail_images_mut()
        .processed
        .cache
        .retain(|_, _| false);
    let ids = editor
        .document
        .accepted()
        .project
        .source_ids()
        .collect::<Vec<_>>();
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
            e.thumbnail_images_mut()
                .processed
                .cache
                .retain(|_, _| false);
            e.thumbnail_images_mut().processed.attempted_sources.clear();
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
    let target = editor
        .document
        .accepted()
        .project
        .source_ids()
        .next_back()
        .unwrap();
    super::super::tests::add_ready_fixture(&mut editor);
    editor
        .thumbnail_images_mut()
        .processed
        .cache
        .retain(|_, _| false);
    for id in editor
        .document
        .accepted()
        .project
        .source_ids()
        .collect::<Vec<_>>()
    {
        if id != target {
            editor.thumbnail_images_mut().processed.cache.insert(
                key(&editor.document.accepted(), id),
                Err("already prepared".into()),
            );
        }
    }
    let context = egui::Context::default();
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor
                .document
                .thumbnails
                .advance(&cx.executor(), &editor.display.output)
        });
        let submitted = take_submission(app, &requests);
        assert_eq!(submitted.job.key.source.id, target);
        assert!(submitted.job.render);
        let ticket = submitted.job.ticket.clone();
        app.update(|editor| {
            editor.toggle_fullscreen(&context);
            assert!(
                editor.fullscreen.is_some(),
                "real fullscreen entry was admitted"
            );
            assert_eq!(
                editor
                    .thumbnail_images()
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
                    .thumbnail_images()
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
                !visit.is_live(),
                "fixture must replace the active photo visit"
            );
            assert_eq!(
                editor
                    .thumbnail_images()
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
            !editor.thumbnail_images().work.pending()
        });
        app.read(|editor| {
            assert!(
                editor
                    .thumbnail_images()
                    .processed
                    .cache
                    .contains(&key(&editor.document.accepted(), target))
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
    editor.document = editor.replacement(fixture());
    let id = editor.document.accepted().project.sources[0].id;
    let (thumbnails, requests) = controlled();
    *editor.thumbnail_images_mut() = thumbnails.with_sources(editor.document.cache.clone());
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|e, cx| {
            e.thumbnail_images_mut().visible = vec![id];
            e.document
                .thumbnails
                .advance(&cx.executor(), &e.display.output);
        });
        let submitted = take_submission(app, &requests);
        let modal = app.read(|e| {
            e.activities.start(
                crate::editor::ActivityOptions::new("Independent foreground operation").modal(),
            )
        });
        app.enter(|e, cx| {
            e.document
                .thumbnails
                .advance(&cx.executor(), &e.display.output)
        });
        app.pump();
        assert!(matches!(
            requests.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        app.read(|e| {
            assert_eq!(
                e.thumbnail_images()
                    .processed
                    .pending
                    .as_ref()
                    .map(|p| p.0.clone()),
                Some(submitted.job.ticket.clone())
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
    let last = editor
        .document
        .accepted()
        .project
        .source_ids()
        .next_back()
        .unwrap();
    let image_key = key(&editor.document.accepted(), last);
    for id in editor.document.accepted().project.source_ids() {
        if id != last {
            editor.thumbnail_images_mut().processed.cache.insert(
                key(&editor.document.accepted(), id),
                Err("already visited".into()),
            );
        }
    }
    let context = egui::Context::default();
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|e, cx| {
            e.document.thumbnails.request(
                image_key.clone(),
                true,
                source_loading::Priority::Eager,
                &cx.executor(),
                &e.display.output,
            )
        });
        let pending = take_submission(app, &requests);
        let ticket = pending.job.ticket.clone();
        app.enter(|e, cx| {
            e.begin_crop();
            assert!(e.document.crop_edit().is_some());
            filmstrip_frame(e, &context, e.cache_budgets(), cx);
            assert_eq!(
                e.thumbnail_images()
                    .processed
                    .pending
                    .as_ref()
                    .map(|p| p.0.clone()),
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
            !e.thumbnail_images().work.pending()
        });
        app.read(|e| {
            assert!(e.cropping());
            assert!(e.thumbnail_images().processed.cache.contains(&image_key));
            assert!(e.thumbnail_images().processed.pending.is_none());
        });
    });
}

#[test]
fn camera_product_budgets_the_continuous_source_and_one_display_texture() {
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
        let id = document.project.sources[0].id;
        let mut info = document.known_info(id).unwrap();
        info.area = [0, 0, 256, 256];
        document.record_info(id, info);
        let image = CameraCalculation::new_continuous_shared(
            renderer.evaluation().clone(),
            renderer.looks().clone(),
            renderer.drt(OutputTarget::DisplayP3),
            [256, 256],
            &vec![[0.015, 0.03, 0.045, 0.]; 256 * 256],
            glam::DMat3::IDENTITY,
            None,
        )
        .unwrap();
        let product = Product::camera(Arc::new(image));
        let key = key(&document, id);
        let mut processed = Processed::new(key.estimated_product_bytes());
        assert_eq!(product.byte_len(), 2 * 256 * 256 * size_of::<[f32; 4]>());
        processed.cache.insert(key.clone(), Ok(product));
        assert_eq!(
            processed.cache.measured_bytes(),
            key.estimated_product_bytes()
        );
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
        editor.display.presentation = Ok(Presentation::new(&device).await.unwrap());
        editor.document.install(fixture());
        editor.thumbnail_images_mut().processed.gpu = Some(thumbnail_renderer(
            &device,
            &queue,
            &crate::editor::display::DisplayFixture::for_device(&device),
        ));
        editor.document.fixture().project.sources.truncate(36);
        editor.set_cache_limits(cache_limits::CacheLimits {
            cpu_bytes: 0,
            gpu_bytes: 256 << 20,
        });
        for id in editor
            .document
            .accepted()
            .project
            .source_ids()
            .collect::<Vec<_>>()
        {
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
                .unwrap(),
            );
            editor.thumbnail_images_mut().processed.cache.insert(
                key(&editor.document.accepted(), id),
                Ok(Product::camera(image)),
            );
        }
        let context = egui::Context::default();
        // Warm the actual inspection programs before measuring uninterrupted scrolling.
        context
            .run_ui(Default::default(), |ui| {
                editor.filmstrip(ui, &crate::application::UiContext::render_only());
            })
            .textures_delta
            .clear();
        editor.document.thumbnails.finish_visible_draws();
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
        assert_eq!(editor.thumbnail_images().processed.cache.entries.len(), 36);
    });
}

#[test]
fn critical_pressure_releases_the_seed_when_the_working_source_is_gone() {
    let document = fixture();
    let source = document
        .project
        .source(document.project.sources[0].id)
        .unwrap();
    let mut thumbnails = ThumbnailImages::default();
    thumbnails.sources.set_budget(0);
    thumbnails.seed(
        document.source_key(source.id).unwrap().info(),
        FileKey::new(&document.source_path(source.id).unwrap()),
        Arc::new(Proxy::from_cached([1, 1], vec![[0.; 4]], glam::DMat3::IDENTITY).unwrap()),
    );
    let key = key(&document, source.id).source.store_key().unwrap();
    assert!(thumbnails.sources.get_proxy(&key).is_some());
    thumbnails.release_seed();
    assert!(thumbnails.sources.get_proxy(&key).is_none());
}

#[test]
fn obsolete_scroll_work_is_replaced_once_without_dropping_valid_source_seeds() {
    let document = fixture();
    let id = document.project.sources[0].id;
    let next = document.project.sources[1].id;
    let mut editor = super::super::tests::fixture();
    editor.document = editor.replacement(document);
    let (thumbnails, requests) = controlled();
    *editor.thumbnail_images_mut() = thumbnails.with_sources(editor.document.cache.clone());
    editor.thumbnail_images_mut().seed(
        editor.document.accepted().source_key(id).unwrap().info(),
        FileKey::new(&editor.document.accepted().source_path(id).unwrap()),
        Arc::new(Proxy::from_cached([1, 1], vec![[1.; 4]], glam::DMat3::IDENTITY).unwrap()),
    );
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|e, cx| {
            e.thumbnail_images_mut().visible = vec![id];
            e.document
                .thumbnails
                .advance(&cx.executor(), &e.display.output);
        });
        let old = take_submission(app, &requests);
        app.enter(|e, cx| {
            e.thumbnail_images_mut().visible = vec![next];
            e.document
                .thumbnails
                .advance(&cx.executor(), &e.display.output);
        });
        let replacement = take_submission(app, &requests);
        assert_ne!(old.job.ticket, replacement.job.ticket);
        assert_eq!(replacement.job.key.source.id, next);
        app.enter(|e, cx| {
            e.document
                .thumbnails
                .advance(&cx.executor(), &e.display.output)
        });
        app.pump();
        assert!(matches!(
            requests.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        app.read(|e| {
            assert_eq!(
                e.thumbnail_images()
                    .processed
                    .pending
                    .as_ref()
                    .map(|p| p.0.clone()),
                Some(replacement.job.ticket.clone())
            );
            let key = key(&e.document.accepted(), id).source.store_key().unwrap();
            assert!(e.thumbnail_images().sources.get_proxy(&key).is_some());
        });
    });
}

#[test]
fn disk_worker_reuses_camera_pixels_for_resident_and_graded_cards() {
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("not-a-raw.ARW");
        std::fs::write(&path, b"These bytes cannot be decoded by LibRaw").unwrap();
        let mut document = Document::default();
        let mut source = fixture().project.sources.remove(0);
        source.path = path.clone();

        let id = document.register_fixture(source, [0, 0, 2, 1]).unwrap();
        document.project.input = crate::processing::InputSettings::default();
        let disk = disk::DiskCache::at(directory.path().join("cache"));
        disk.store(
            &document.source_key(id).unwrap(),
            &Proxy::from_cached([2, 1], vec![[1., 2., 3., 0.]; 2], glam::DMat3::IDENTITY).unwrap(),
        )
        .unwrap();
        let renderers = Arc::new(crate::editor::display::DisplayFixture::for_device(&device));
        let mut thumbnails = ThumbnailImages::with_disk(
            device.clone(),
            queue.clone(),
            renderers.clone(),
            Some(disk),
        );
        let job = service_job(key(&document, id), path.clone(), true);
        complete_service_request(&mut thumbnails, &document, job);
        assert_eq!(
            thumbnails.ready_count(&document, OutputTarget::DisplayP3),
            1
        );
        document.project.set_dmin(Some([0.8; 3]));
        let mut positive = ThumbnailImages::with_disk(
            device.clone(),
            queue.clone(),
            renderers.clone(),
            Some(disk::DiskCache::at(directory.path().join("cache"))),
        );
        let job = service_job(key(&document, id), path.clone(), true);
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
    });
}

#[test]
fn replacing_a_document_releases_thumbnail_images_even_for_identical_project_data() {
    pollster::block_on(async {
        let (mut editor, _, _) = crate::editor::processing::tests::fixture().await;
        let id = editor.document.view().id().unwrap();
        let renderer = editor
            .document
            .view()
            .preview()
            .working
            .renderer
            .clone()
            .unwrap();
        let proxy = editor
            .document
            .view()
            .preview()
            .developed_proxy()
            .cloned()
            .unwrap();
        let image = renderer
            .resident_proxy(proxy, editor.document.target())
            .unwrap();
        let pixels = Arc::downgrade(&image);
        let product = Product::camera(image);
        let retained = Arc::downgrade(&product);
        editor
            .thumbnail_images_mut()
            .processed
            .cache
            .insert(key(&editor.document.accepted(), id), Ok(product));
        assert!(
            retained.upgrade().is_some(),
            "the fixture must actually retain an image"
        );
        let cache = Arc::downgrade(&editor.document.cache);

        let captured = editor.document.capture();
        let accepted = captured.project.clone();
        editor.document = editor.replacement(captured);
        assert_eq!(editor.document.accepted().project, accepted);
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
        assert!(editor.thumbnail_images().processed.cache.entries.is_empty());
        assert!(Arc::ptr_eq(
            &renderer,
            editor
                .document
                .view()
                .preview()
                .working
                .renderer
                .as_ref()
                .unwrap()
        ));
        assert!(Arc::ptr_eq(
            &editor.document.cache,
            &editor.thumbnail_images().sources
        ));
    });
}
