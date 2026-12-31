//! Correction-owned GPU preparation and immutable inputs retained by its consumers.
use super::Editor;
use crate::application::Executor;
use crate::flat_field::FlatFieldSettings;
pub(super) use crate::photographic::stages::flat_field::{
    GpuFlatField,
    resources::{Cache, Resources},
};
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
    sync::Arc,
};

#[cfg(test)]
pub(super) mod testing;

#[derive(Default)]
struct Entry {
    resources: Resources,
    preparation: Option<crate::application::Task<()>>,
    failure_presented: bool,
}

/// A memo, not accepted state: every request resolves against the current map.
#[derive(Default)]
pub(super) struct State(Rc<RefCell<Entry>>);

/// Hand off a prepared map without replacing the service used by live readers.
#[derive(Clone)]
pub(super) struct Publisher(Weak<RefCell<Entry>>);

impl Publisher {
    pub(super) fn publish(&self, resources: Resources) {
        if let Some(entry) = self.0.upgrade() {
            State(entry).replace(resources);
        }
    }
}

/// Read only the failure of the requested map, without starting preparation.
#[derive(Default)]
pub(super) struct Failures(Weak<RefCell<Entry>>);

impl Failures {
    pub(super) fn failed(&self, settings: &FlatFieldSettings) -> bool {
        self.0.upgrade().is_some_and(|entry| {
            let entry = entry.borrow();
            entry.resources.map() == Some(&settings.map) && entry.resources.error().is_some()
        })
    }
}

#[derive(Clone)]
pub(super) struct Handle {
    entry: Weak<RefCell<Entry>>,
    cache: Option<Arc<Cache>>,
}

impl Handle {
    pub(super) fn display(
        &self,
        settings: Option<&FlatFieldSettings>,
        executor: &Executor<'_>,
    ) -> Resources {
        self.entry
            .upgrade()
            .map(|state| State(state).request(settings, self.cache.as_ref(), executor))
            .unwrap_or_default()
    }

    pub(super) fn resolve(
        &self,
        settings: Option<&FlatFieldSettings>,
    ) -> Result<Resources, String> {
        let state = State(self.entry.upgrade().ok_or("Correction service closed")?);
        Ok(state.resolve(settings, self.cache.as_ref()))
    }
}

impl State {
    pub(super) fn failures(&self) -> Failures {
        Failures(Rc::downgrade(&self.0))
    }

    pub(super) fn publisher(&self) -> Publisher {
        Publisher(Rc::downgrade(&self.0))
    }

    pub(super) fn handle(&self, cache: Option<Arc<Cache>>) -> Handle {
        Handle {
            entry: Rc::downgrade(&self.0),
            cache,
        }
    }

    fn resolve(
        &self,
        settings: Option<&FlatFieldSettings>,
        cache: Option<&Arc<Cache>>,
    ) -> Resources {
        if self.0.borrow().resources.map() != settings.map(|settings| &settings.map) {
            self.replace(match (settings, cache) {
                (None, _) => Resources::default(),
                (Some(settings), Some(cache)) => cache.prepare(Some(&settings.map)),
                (Some(settings), None) => Resources::unavailable(settings.map.clone()),
            });
        }
        self.0.borrow().resources.clone()
    }

    fn replace(&self, resources: Resources) {
        let previous = self.0.replace(Entry {
            resources,
            ..Default::default()
        });
        drop(previous);
    }

    /// Display consumers need a repaint when readiness changes. Unlike a
    /// captured input, a display request has no awaiting caller to drive it.
    fn request(
        &self,
        settings: Option<&FlatFieldSettings>,
        cache: Option<&Arc<Cache>>,
        executor: &Executor<'_>,
    ) -> Resources {
        let resources = self.resolve(settings, cache);
        if resources.pending() && self.0.borrow().preparation.is_none() {
            let pending = resources.clone();
            let repaint = executor.clone();
            let task = executor.spawn(async move {
                let _ = pending.wait_until_ready().await;
                repaint.request_repaint();
            });
            self.0.borrow_mut().preparation = task;
        }
        resources
    }

    fn take_failure(
        &self,
        settings: Option<&FlatFieldSettings>,
        cache: Option<&Arc<Cache>>,
    ) -> bool {
        self.resolve(settings, cache).error().is_some()
            && !std::mem::replace(&mut self.0.borrow_mut().failure_presented, true)
    }
}

impl Editor {
    pub(super) fn correction_cache(&self) -> Option<Arc<Cache>> {
        self.display
            .renderer
            .as_ref()
            .map(|renderer| renderer.corrections().clone())
    }

    #[cfg(test)]
    pub(super) fn correction(&self) -> Resources {
        let project = self.document.project_snapshot();
        self.document
            .correction
            .resolve(project.input.flat_field(), self.correction_cache().as_ref())
    }

    #[cfg(test)]
    pub(super) fn display_correction(&self, executor: &Executor<'_>) -> Resources {
        let project = self.document.project_snapshot();
        self.document.correction.request(
            project.input.flat_field(),
            self.correction_cache().as_ref(),
            executor,
        )
    }

    pub(super) fn correction_feedback(&mut self) {
        let project = self.document.project_snapshot();
        if self
            .document
            .correction
            .take_failure(project.input.flat_field(), self.correction_cache().as_ref())
        {
            self.document.view().set_source(true);
            self.preferences
                .sections
                .insert("roll-flat-field".into(), true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{Document, tests::authored_fixture};
    use glam::DVec3;

    fn set_map(document: &mut Document, gain: f64) -> FlatFieldSettings {
        let area = document.fixture_area(document.project.sources[0].id);
        let map = Arc::new(
            crate::flat_field::FlatField::from_nodes(area, [2, 2], vec![DVec3::splat(gain); 4])
                .unwrap(),
        );
        let settings = FlatFieldSettings::new("reference.dng", map);
        *document.project.input.flat_field_mut().unwrap() = Some(settings.clone());
        settings
    }

    #[test]
    fn display_requests_share_preparation_and_repaint_once_without_an_awaiting_caller() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let (device, _) = crate::editor::tests::fixture_gpu();
        let map =
            crate::flat_field::FlatField::from_nodes([0, 0, 64, 64], [2, 2], vec![DVec3::ONE; 4])
                .unwrap();
        let settings = FlatFieldSettings::new("reference.dng", Arc::new(map));

        for cache in [Some(Arc::new(Cache::new(device))), None] {
            let paints = Arc::new(AtomicUsize::new(0));
            let observed = paints.clone();
            let owner = RefCell::new(Some(()));
            let mut app =
                crate::application::test_support::TestApplication::new(&owner, move || {
                    observed.fetch_add(1, Ordering::SeqCst);
                });
            let state = State::default();
            let executor = app.access().executor();
            let request = || state.request(Some(&settings), cache.as_ref(), &executor);
            let first = request();
            let second = request();
            assert!(first.pending() && second.pending());
            assert_eq!(paints.load(Ordering::SeqCst), 0);
            app.run_until(std::time::Duration::from_secs(15), |_| !first.pending());
            assert_eq!(second.prepared().is_some(), cache.is_some());
            assert_eq!(second.error().is_some(), cache.is_none());
            assert_eq!(paints.load(Ordering::SeqCst), 1);
            assert!(!request().pending());
            app.pump();
            assert_eq!(paints.load(Ordering::SeqCst), 1);
        }
    }

    #[test]
    fn accepted_maps_prepare_without_producer_registration_and_old_readers_keep_their_map() {
        let mut editor = authored_fixture(&["patches.dng"]);
        let first = set_map(&mut editor.document.fixture(), 1.1);
        let captured = editor.correction();
        let prepared = pollster::block_on(captured.clone().acquire())
            .unwrap()
            .expect("accepted map has a GPU working copy without a restore hook");
        assert_eq!(prepared.field(), &first.map);

        let second = set_map(&mut editor.document.fixture(), 1.2);
        let current = pollster::block_on(editor.correction().acquire())
            .unwrap()
            .unwrap();
        assert_eq!(current.field(), &second.map);
        assert!(!Arc::ptr_eq(&current, &prepared));
        assert!(Arc::ptr_eq(
            &prepared,
            &pollster::block_on(captured.acquire()).unwrap().unwrap(),
        ));
        assert_eq!(prepared.field(), &first.map);

        editor
            .document
            .fixture()
            .project
            .input
            .film_baseline_mut()
            .unwrap()
            .exposure = 0.5;
        assert!(Arc::ptr_eq(
            &current,
            &pollster::block_on(editor.correction().acquire())
                .unwrap()
                .unwrap(),
        ));
        editor
            .document
            .fixture()
            .project
            .input
            .flat_field_mut()
            .unwrap()
            .as_mut()
            .unwrap()
            .reference_name = "renamed.dng".into();
        assert!(Arc::ptr_eq(
            &current,
            &pollster::block_on(editor.correction().acquire())
                .unwrap()
                .unwrap(),
        ));
        *editor
            .document
            .fixture()
            .project
            .input
            .flat_field_mut()
            .unwrap() = None;
        assert!(
            pollster::block_on(editor.correction().acquire())
                .unwrap()
                .is_none()
        );
        assert_eq!(current.field(), &second.map);
    }

    #[test]
    fn document_install_needs_no_correction_restore_and_replacement_preserves_captured_readers() {
        let mut editor = authored_fixture(&["patches.dng"]);
        let mut document = editor.document.capture();
        let settings = set_map(&mut document, 1.25);
        editor.install_project(document);
        let captured = editor.correction();
        editor.new_project();
        assert!(editor.document.accepted().project.sources.is_empty());
        assert!(
            pollster::block_on(editor.correction().acquire())
                .unwrap()
                .is_none()
        );
        let prepared = pollster::block_on(captured.acquire())
            .unwrap()
            .expect("independent reader retains the installed map after document departure");
        assert_eq!(prepared.field(), &settings.map);
    }
}
