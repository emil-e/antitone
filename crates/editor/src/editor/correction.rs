//! Correction-owned GPU preparation and immutable inputs retained by its consumers.
use super::{Editor, UiContext};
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
    observation: Option<crate::application::Task<()>>,
    failure_presented: bool,
}

/// A memo, not accepted state: every request resolves against the current map.
#[derive(Default)]
pub(super) struct State(Rc<RefCell<Entry>>);

pub(super) struct Handle {
    entry: Weak<RefCell<Entry>>,
    cache: Option<Arc<Cache>>,
}

impl Handle {
    pub(super) fn resolve(
        &self,
        settings: Option<&FlatFieldSettings>,
    ) -> Result<Resources, String> {
        let state = State(self.entry.upgrade().ok_or("Correction service closed")?);
        Ok(state.resolve(settings, self.cache.as_ref()))
    }
}

impl From<Option<Arc<GpuFlatField>>> for State {
    fn from(correction: Option<Arc<GpuFlatField>>) -> Self {
        Resources::from(correction).into()
    }
}

impl From<Resources> for State {
    fn from(resources: Resources) -> Self {
        Self(Rc::new(RefCell::new(Entry {
            resources,
            ..Default::default()
        })))
    }
}

impl State {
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
        let mut entry = self.0.borrow_mut();
        if entry.resources.map() != settings.map(|settings| &settings.map) {
            *entry = Entry {
                resources: match (settings, cache) {
                    (None, _) => Resources::default(),
                    (Some(settings), Some(cache)) => cache.prepare(Some(&settings.map)),
                    (Some(settings), None) => Resources::unavailable(settings.map.clone()),
                },
                ..Default::default()
            };
        }
        entry.resources.clone()
    }

    pub(super) fn observe(&self, cx: &UiContext<'_, Editor>) {
        let mut entry = self.0.borrow_mut();
        if !entry.resources.pending() || entry.observation.is_some() {
            return;
        }
        let resources = entry.resources.clone();
        entry.observation = cx.spawn(move |cx| async move {
            let _ = resources.acquire().await;
            cx.update(|_| {});
        });
    }

    fn take_failure(&self) -> bool {
        let mut entry = self.0.borrow_mut();
        if entry.failure_presented || entry.resources.error().is_none() {
            return false;
        }
        entry.failure_presented = true;
        true
    }
}

impl Editor {
    pub(super) fn correction_cache(&self) -> Option<Arc<Cache>> {
        self.display
            .renderer
            .as_ref()
            .map(|renderer| renderer.corrections().clone())
    }

    pub(super) fn correction(&self) -> Resources {
        let project = self.document.project_snapshot();
        self.document
            .correction
            .resolve(project.input.flat_field(), self.correction_cache().as_ref())
    }

    pub(super) fn correction_feedback(&mut self) {
        let _ = self.correction();
        if self.document.correction.take_failure() {
            self.document.source = true;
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
