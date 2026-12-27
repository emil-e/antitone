use super::*;
use crate::editor::source::provider_fixture::{HeldSource, HeldSources, ProviderFixture};
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) struct HeldPhoto {
    provider: Arc<ProviderFixture>,
    held: HeldSources,
    request: RefCell<Option<HeldSource>>,
}

impl HeldPhoto {
    pub(super) fn new() -> Self {
        let first = AtomicBool::new(true);
        Self::holding(
            source_loading::SourceLoader::new().provider(None),
            move |_, priority| {
                priority == source_loading::Priority::Foreground
                    && first.swap(false, Ordering::AcqRel)
            },
        )
    }

    pub(super) fn revisit(harness: &Harness<'_, Editor>, id: SourceId) -> Self {
        let held = harness.update(|editor| {
            let key = editor.document.accepted().source_key(id).unwrap();
            let cache = &editor.document.cache;
            let proxy = cache
                .get_proxy(&key)
                .expect("fixture has a compatible warm thumbnail");
            // Eviction alone leaves active native leases reusable. Start with only
            // the actual warmed placeholder so the original request reaches the provider.
            let cache = Arc::new(crate::source::PixelCache::new(proxy.retained_bytes()));
            cache.publish_proxy(key.clone(), proxy).unwrap();
            editor.document.cache = cache.clone();
            editor.document.thumbnails.set_sources(cache);
            Self::holding(
                editor.source_backend.clone().unwrap(),
                move |request, priority| {
                    *request == key && priority == source_loading::Priority::Foreground
                },
            )
        });
        held.install(harness);
        held
    }

    fn holding(
        backend: Arc<dyn crate::source::SourceProvider>,
        matches: impl Fn(&crate::source::SourceKey, source_loading::Priority) -> bool
        + Send
        + Sync
        + 'static,
    ) -> Self {
        let (provider, held) = ProviderFixture::holding(backend, matches);
        Self {
            provider,
            held,
            request: RefCell::default(),
        }
    }

    pub(super) fn install(&self, harness: &Harness<'_, Editor>) {
        harness.update(|editor| {
            editor.set_source_backend(Some(self.provider.clone()), None);
        });
    }

    pub(super) fn wait_entered(&self, harness: &mut Harness<'_, Editor>) {
        let request = self
            .held
            .wait_in(&mut harness.application, Duration::from_secs(60));
        assert!(self.request.replace(Some(request)).is_none());
        harness.read(|editor| {
            assert!(editor.document.view().loading());
            assert!(editor.document.view().loaded().is_none());
        });
    }

    pub(super) fn is_retired(&self) -> bool {
        self.request
            .borrow()
            .as_ref()
            .expect("held photo request")
            .is_retired()
    }

    pub(super) fn release(&mut self) {
        self.held.allow_future();
        assert!(
            self.request
                .get_mut()
                .take()
                .expect("held photo request")
                .resume()
        );
    }
}

impl Drop for HeldPhoto {
    fn drop(&mut self) {
        self.held.allow_future();
    }
}

fn saved_roll(directory: &std::path::Path) -> (PathBuf, crate::project::Project) {
    let mut project = crate::project::Project::default();
    for name in ["roll-0.dng", "roll-1.dng"] {
        project
            .add_source(
                document::read_source(
                    &fixture(name),
                    crate::source::DevelopmentRequest::new(
                        crate::source::DevelopmentWhiteBalance::Unity,
                    ),
                )
                .unwrap(),
            )
            .unwrap();
    }
    let path = directory.join("pending-photos.antitone");
    project.save(&path, crate::project::Save::New).unwrap();
    (path, project)
}

#[test]
fn open_fixture_returns_accepted_metadata_before_selected_photo_finishes() {
    let directory = tempfile::tempdir().unwrap();
    let (path, project) = saved_roll(directory.path());
    let held = HeldPhoto::new();
    editor_harness(|mut harness, _| {
        let mut held = held;
        held.install(&harness);
        open_project(&mut harness, path);
        held.wait_entered(&mut harness);
        harness.read(|editor| {
            assert!(!editor.document.files.pending() && !editor.interaction_blocked());
            assert_eq!(editor.document.accepted().project, project);
            assert!(!editor.document.dirty());
        });
        held.release();
        wait_opened_photo(&mut harness);
        harness.read(|editor| {
            assert!(
                editor.document.view().loaded().is_some(),
                "{}",
                editor.status
            )
        });
    });
}

#[test]
fn calibration_picker_can_start_as_soon_as_a_photo_is_selected() {
    use egui::accesskit::Role;

    let directory = tempfile::tempdir().unwrap();
    let (path, _) = saved_roll(directory.path());
    let mut held = HeldPhoto::new();
    editor_harness(|mut harness, _| {
        let picker = "Pick Dmin (film base)";
        assert!(
            harness
                .get_by_role_and_label(Role::Button, picker)
                .accesskit_node()
                .is_disabled()
        );

        held.install(&harness);
        open_project(&mut harness, path);
        held.wait_entered(&mut harness);
        scroll_to_control(&mut harness, Role::Button, picker);
        harness.get_by_role_and_label(Role::Button, picker).click();
        wait_for(&mut harness, |editor| editor.picking());
        harness.read(|editor| {
            assert!(editor.document.view().loading());
            assert!(editor.document.view().loaded().is_none());
        });

        held.release();
        wait_opened_photo(&mut harness);
    });
}

#[test]
fn analyze_shelf_click_starts_its_own_preparation_before_selected_photo_finishes() {
    let directory = tempfile::tempdir().unwrap();
    let (path, _) = saved_roll(directory.path());
    let held = HeldPhoto::new();
    editor_harness(|mut harness, _| {
        let mut held = held;
        held.install(&harness);
        open_project(&mut harness, path);
        held.wait_entered(&mut harness);
        analyze::click_analyze(&mut harness);
        harness.read(|editor| {
            assert!(
                editor.document.analysis_operation().is_some(),
                "{}",
                editor.status
            );
            assert!(editor.document.view().loading());
        });
        held.release();
        wait_for(&mut harness, |editor| {
            assert!(!editor.dialogs.is_open());
            assert!(
                editor.document.analysis_review().is_none(),
                "fresh roll needs no review"
            );
            editor.document.analysis_operation().is_none()
        });
        wait_opened_photo(&mut harness);
        harness.read(|editor| {
            assert!(editor.calibration().is_some(), "{}", editor.status);
            assert!(!editor.document.view().showing_source());
        });
    });
}

#[test]
fn open_fixture_presents_an_actionable_decision_during_independent_photo_loading() {
    let directory = tempfile::tempdir().unwrap();
    let (path, _) = saved_roll(directory.path());
    let held = HeldPhoto::new();
    editor_harness(|mut harness, _| {
        let mut held = held;
        held.install(&harness);
        open_project(&mut harness, path.clone());
        held.wait_entered(&mut harness);
        harness.update(|editor| {
            editor
                .document
                .interpretation
                .negative
                .film_baseline_control(
                    &editor.test_pass(),
                    ui::ControlResponse::action(egui::Id::new("dirty-open"), true),
                    |roll| roll.exposure = 0.25,
                );
        });
        let before = harness.read(|editor| {
            assert!(editor.document.dirty());
            editor.document.accepted().project.clone()
        });
        for size in [egui::vec2(1100., 800.), egui::vec2(800., 600.)] {
            harness.set_size(size);
            open_project(&mut harness, path.clone());
            wait_for(&mut harness, |editor| editor.dialogs.is_open());
            harness.read(|editor| {
                assert!(editor.document.files.pending() && editor.dialogs.is_open());
                assert!(editor.document.view().loading());
            });
            let cancel = harness.get_by_role_and_label(egui::accesskit::Role::Button, "Cancel");
            assert!(!cancel.accesskit_node().is_disabled());
            assert!(harness.ctx.content_rect().contains_rect(cancel.rect()));
            cancel.click();
            harness.step();
            wait_for(&mut harness, |editor| !editor.document.files.pending());
            harness.read(|editor| {
                assert!(!editor.dialogs.is_open());
                assert_eq!(editor.document.accepted().project, before);
                assert!(editor.document.view().loading());
            });
        }
        held.release();
        wait_opened_photo(&mut harness);
    });
}
