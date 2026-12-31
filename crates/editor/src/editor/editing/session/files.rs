//! File workflows consume an editing reservation. Only data and the write
//! reservation go to a worker; publication stays on the owning thread.
use super::{Document, Import, Save};
use crate::{Error, background, project};
use std::path::PathBuf;

impl Import {
    pub(in crate::editor) async fn add(
        self,
        paths: Vec<PathBuf>,
        progress: impl FnMut(usize, usize) + Send + 'static,
    ) -> Result<bool, Error> {
        let Self { owner, mut edit } = self;
        if owner.strong_count() == 0 {
            return Err(super::RETIRED);
        }
        let mut candidate = (*edit.initial()).clone();
        let imported = background::run(move |stop| {
            candidate.import_with_progress(&paths, &stop, progress)?;
            Ok::<_, Error>(candidate)
        })
        .await
        .map_err(|_| Error::Project("The import worker stopped unexpectedly".into()))??;
        let owner = owner.upgrade().ok_or(super::RETIRED)?;
        let mut state = owner.borrow_mut();
        if imported.project == state.accepted.project {
            return Ok(false);
        }
        edit.replace_document(imported);
        state.commit_document(edit)?;
        Ok(true)
    }
}

impl Save {
    // The document workflow owns this future, not the command waiting for a result.
    pub(in crate::editor) async fn write<R: Send + 'static>(
        self,
        path: PathBuf,
        policy: project::Save,
        notify: impl FnOnce(&Document) -> R + Send + 'static,
    ) -> Result<R, Error> {
        let Self {
            owner,
            snapshot,
            reservation,
        } = self;
        if owner.strong_count() == 0 {
            return Err(super::RETIRED);
        }
        let (result, _reservation) = background::run(move |_| {
            let result = snapshot.save(&path, policy).map(|written| {
                let notification = notify(&written);
                (written, notification)
            });
            (result, reservation)
        })
        .await
        .map_err(|_| Error::Project("Document write worker panicked".into()))?;
        let (written, notification) = result?;
        // Closing the session withdraws publication, not a successful write.
        if let Some(owner) = owner.upgrade() {
            owner.borrow_mut().accept_written(written);
        }
        Ok(notification)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        editor::{
            document::Document,
            editing::session::Editing,
            history::Direction::{Redo, Undo},
        },
        exposure_reference::ReferenceExposure,
        project::{Photo, Project, Save as Policy},
    };
    use pollster::block_on;
    use std::{path::Path, sync::Arc};

    fn add(editing: &Editing, paths: &[PathBuf]) -> Result<(), Error> {
        block_on(editing.begin_import()?.add(paths.to_vec(), |_, _| {})).map(|_| ())
    }

    fn expose(editing: &Editing, ev: f64) {
        let mut edit = editing.writer().edit("Exposure").unwrap();
        edit.try_update(|project| {
            project.grade.exposure = ev;
            Ok(())
        })
        .unwrap();
        editing.writer().commit(edit).unwrap();
    }

    #[test]
    fn registration_is_atomic_and_undo_preserves_identity_without_recycling_it() {
        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("unavailable.dng");
        let other = dir.path().join("another.dng");
        let editing = Editing::new(Document::default()).unwrap();
        let reader = editing.reader();
        let pending = editing.begin_import().unwrap();
        assert!(editing.writer().edit("Other edit").is_err());
        assert!(editing.begin_save(Default::default()).is_err());
        assert!(editing.restore(Undo).is_err());
        drop(pending);
        assert!(add(&editing, &[raw.clone(), dir.path().into()]).is_err());
        assert!(reader.accepted().unwrap().project.photos.is_empty());
        assert_eq!(editing.label(Undo), None);
        add(&editing, &[raw.clone(), other.clone(), raw.clone()]).unwrap();
        let imported = reader.accepted().unwrap();
        assert_eq!(imported.project.photos.len(), 2);
        let first = &imported.project.photos[0];
        let first_facts = imported.photo_facts(first);
        assert_eq!(first_facts.file.path(), raw);
        assert!(imported.dirty());
        assert_eq!(editing.label(Undo), Some("Import photos"));
        add(&editing, &[raw.clone(), other]).unwrap();
        assert!(editing.restore(Undo).unwrap().is_some());
        assert!(!reader.accepted().unwrap().dirty());
        assert!(editing.restore(Undo).unwrap().is_none());
        first_facts
            .reference
            .set(ReferenceExposure::Recorded(1.25))
            .unwrap();
        assert!(editing.restore(Redo).unwrap().is_some());
        let restored = reader.accepted().unwrap();
        assert!(Arc::ptr_eq(
            &restored.photo_facts(restored.project.photo(first.id).unwrap()),
            &first_facts
        ));
        assert!(editing.restore(Undo).unwrap().is_some());
        add(&editing, &[raw]).unwrap();
        let fresh = reader.accepted().unwrap();
        assert!(!imported.project.contains_photo(fresh.project.photos[0].id));
        assert!(
            fresh
                .photo_facts(&fresh.project.photos[0])
                .reference
                .get()
                .is_none()
        );
        assert!(editing.restore(Redo).unwrap().is_none());
    }

    #[test]
    fn an_ordinary_writer_cannot_install_an_unregistered_or_retargeted_photo() {
        let mut document = Document::default();
        document
            .project
            .add_photo(Photo::from_capture("not-registered.dng".into()))
            .unwrap();
        assert!(Editing::new(document).is_err());
        let dir = tempfile::tempdir().unwrap();
        let editing = Editing::new(Document::default()).unwrap();
        add(&editing, &[dir.path().join("one.dng")]).unwrap();
        let reader = editing.reader();
        let initial = reader.accepted().unwrap();
        let mut edit = editing.writer().edit("Bad edit").unwrap();
        assert!(
            edit.try_update(|project| {
                project.photos[0].source =
                    crate::project::Source::capture("replacement.dng".into());
                Ok(())
            })
            .is_err()
        );
        assert!(
            edit.try_update(|project| {
                let crate::project::Source::Capture(capture) = &mut project.photos[0].source;
                capture.starting_ev = Some(0.);
                Ok(())
            })
            .is_err()
        );
        assert!(
            edit.try_update(|project| {
                project.photos.push(project.photos[0].clone());
                Ok(())
            })
            .is_err()
        );
        assert!(
            edit.try_update(|project| {
                project.add_photo(Photo::from_capture("sneaked-in.dng".into()))?;
                Ok(())
            })
            .is_err()
        );
        assert_eq!(*reader.effective().unwrap(), *initial.project);
        editing.writer().commit(edit).unwrap();
        assert_eq!(editing.label(Undo), Some("Import photos"));
    }

    #[test]
    fn a_document_edit_cannot_discard_registrations_needed_only_by_redo() {
        let dir = tempfile::tempdir().unwrap();
        let editing = Editing::new(Document::default()).unwrap();
        add(&editing, &[dir.path().join("one.dng")]).unwrap();
        let registered = editing.accepted();
        let photo = &registered.project.photos[0];
        editing.restore(Undo).unwrap().unwrap();
        let mut edit = editing.edit_document("Replace").unwrap();
        edit.replace_document(Document::default());
        assert!(editing.commit_document(edit).is_err());
        editing.restore(Redo).unwrap().unwrap();
        assert!(Arc::ptr_eq(
            &editing.accepted().photo_facts(photo),
            &registered.photo_facts(photo)
        ));
    }

    #[test]
    fn retiring_a_document_with_unpolled_file_commands_never_starts_the_write() {
        let dir = tempfile::tempdir().unwrap();
        let editing = Editing::new(Document::default()).unwrap();
        let import = editing.begin_import().unwrap();
        drop(editing);
        let replacement = Editing::new(Document::default()).unwrap();
        assert!(block_on(import.add(vec![dir.path().join("one.dng")], |_, _| {})).is_err());

        let editing = Editing::new(Document::default()).unwrap();
        expose(&editing, 1.);
        let save = editing.begin_save(Default::default()).unwrap();
        let path = dir.path().join("previous.antitone");
        drop(editing);
        assert!(block_on(save.write(path.clone(), Policy::New, |_| ())).is_err());
        assert!(!path.exists());
        let current = replacement.reader().accepted().unwrap();
        assert!(current.project.photos.is_empty());
        assert_eq!(current.project.grade.exposure, 0.);
        assert!(current.path.is_none());
        assert_eq!(replacement.label(Undo), None);
    }

    #[test]
    fn published_save_follows_the_document_not_the_waiting_command() {
        use crate::application::test_support::with_application;
        use crate::editor::save::WritePhase;
        use std::{sync::mpsc, time::Duration};

        for retire in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("written.antitone");
            // Rendezvous after the first executor turn, before the worker can return.
            let (published, observed) = mpsc::sync_channel(0);
            let mut document = Document::default();
            document.write_observer = Some(Arc::new(move |phase| {
                if phase == WritePhase::Published {
                    published.send(()).unwrap();
                }
            }));
            let mut editing = Editing::new(document).unwrap();
            expose(&editing, 1.);
            let save = editing.begin_save(Default::default()).unwrap();
            with_application((), |app| {
                let (done, waiter) = futures_channel::oneshot::channel();
                let destination = path.clone();
                let task = app
                    .access()
                    .spawn(move |_| async move {
                        let result = save.write(destination, Policy::New, |_| ()).await;
                        let _ = done.send(());
                        result
                    })
                    .unwrap();
                app.pump();
                observed.recv_timeout(Duration::from_secs(10)).unwrap();
                // Only the worker has run since dispatch. The initiating command
                // disappears before the document gets its publication turn.
                drop(waiter);
                assert!(editing.begin_save(Default::default()).is_err());
                if retire {
                    editing = Editing::new(Document::default()).unwrap();
                }
                app.run_until(Duration::from_secs(10), |_| task.is_finished());
                task.get().unwrap().as_ref().unwrap();
            });
            assert_eq!(Project::load(&path).unwrap().grade.exposure, 1.);
            let live = editing.reader().accepted().unwrap();
            assert!(!live.dirty());
            if retire {
                assert!(live.path.is_none());
                assert_eq!(live.project.grade.exposure, 0.);
            } else {
                assert_eq!(live.path.as_ref(), Some(&path));
                assert_eq!(live.project.grade.exposure, 1.);
            }
        }
    }

    fn opened(dir: &Path) -> Editing {
        let path = dir.join("original.antitone");
        let mut project = Project::default();
        for name in ["one.dng", "two.dng"] {
            project.add_photo(Photo::from_capture(name.into())).unwrap();
        }
        project.save(&path, Policy::New).unwrap();
        Editing::new(Document::open(&path).unwrap()).unwrap()
    }

    #[test]
    fn save_as_updates_an_edit_that_has_not_previewed_yet() {
        let dir = tempfile::tempdir().unwrap();
        let editing = opened(dir.path());
        let destination = dir.path().join("nested/next.antitone");
        std::fs::create_dir(destination.parent().unwrap()).unwrap();
        let writer = editing.writer();
        let mut edit = writer.edit("Measurement").unwrap();
        let save = editing.begin_save(Default::default()).unwrap();
        block_on(save.write(destination, Policy::New, |_| ())).unwrap();
        assert!(!editing.busy());
        edit.update(|p| p.grade.exposure = 0.75).unwrap();
        writer.commit(edit).unwrap();
        let accepted = editing.accepted();
        assert_eq!(
            accepted.project.photos[0].source,
            crate::project::Source::capture("../one.dng".into())
        );
        assert_eq!(accepted.project.grade.exposure, 0.75);
    }

    #[test]
    fn save_as_moves_the_written_baseline_history_and_live_edit_but_not_held_snapshots() {
        let dir = tempfile::tempdir().unwrap();
        let editing = opened(dir.path());
        let reader = editing.reader();
        let destination = dir.path().join("nested/next.antitone");
        expose(&editing, 0.25);
        let before = reader.accepted().unwrap();
        let first = &before.project.photos[0];
        let facts = before.photo_facts(first);
        assert!(
            block_on(editing.begin_save(Default::default()).unwrap().write(
                destination.clone(),
                Policy::New,
                |_| ()
            ))
            .is_err()
        );
        assert!(Arc::ptr_eq(&reader.accepted().unwrap(), &before));
        assert!(before.dirty());
        assert!(editing.restore(Undo).unwrap().is_some());
        assert!(!reader.accepted().unwrap().dirty());
        assert!(editing.restore(Redo).unwrap().is_some());
        std::fs::create_dir(destination.parent().unwrap()).unwrap();
        let save = editing.begin_save(Default::default()).unwrap();
        assert!(editing.begin_save(Default::default()).is_err());
        assert!(editing.begin_import().is_err());

        facts
            .reference
            .set(ReferenceExposure::Recorded(1.5))
            .unwrap();
        expose(&editing, 0.5);
        let mut live = editing.writer().edit("Unreleased").unwrap();
        live.try_update(|p| {
            p.grade.exposure = 0.75;
            Ok(())
        })
        .unwrap();
        let held = reader.effective().unwrap();
        block_on(save.write(destination.clone(), Policy::New, |_| ())).unwrap();

        let written = Project::load(&destination).unwrap();
        assert_eq!(written.grade.exposure, 0.25);
        assert_eq!(
            written.photos[0].source,
            crate::project::Source::capture("../one.dng".into())
        );
        assert_eq!(
            held.photos[0].source,
            crate::project::Source::capture("one.dng".into())
        );
        let accepted = reader.accepted().unwrap();
        assert_eq!(accepted.path.as_ref(), Some(&destination));
        assert_eq!(accepted.project.grade.exposure, 0.5);
        assert!(accepted.dirty());
        assert!(Arc::ptr_eq(
            &facts,
            &accepted.photo_facts(&accepted.project.photos[0])
        ));
        assert_eq!(
            reader.effective().unwrap().photos[0].source,
            written.photos[0].source
        );
        assert_eq!(reader.effective().unwrap().grade.exposure, 0.75);
        editing.writer().commit(live).unwrap();
        for ev in [0.5, 0.25, 0.] {
            assert!(editing.restore(Undo).unwrap().is_some());
            let current = reader.accepted().unwrap();
            assert_eq!(current.project.grade.exposure, ev);
            assert_eq!(current.dirty(), ev != 0.25);
            assert_eq!(current.project.photos[0].source, written.photos[0].source);
        }
        assert!(editing.restore(Redo).unwrap().is_some());
        assert!(!reader.accepted().unwrap().dirty());
        block_on(editing.begin_save(Default::default()).unwrap().write(
            destination.clone(),
            Policy::Replace,
            |_| (),
        ))
        .unwrap();
        let saved = Project::load(&destination).unwrap();
        let crate::project::Source::Capture(capture) = &saved.photos[0].source;
        assert_eq!(capture.starting_ev, Some(1.5));
        assert!(!reader.accepted().unwrap().dirty());
    }

    #[test]
    fn save_as_also_moves_removed_photos_and_both_branches_of_history() {
        let dir = tempfile::tempdir().unwrap();
        let editing = opened(dir.path());
        let reader = editing.reader();
        let before = reader.accepted().unwrap();
        let second = &before.project.photos[1];
        let facts = before.photo_facts(second);
        let mut remove = editing.writer().edit("Remove").unwrap();
        remove
            .try_update(|p| p.remove_from_filmstrip(second.id))
            .unwrap();
        editing.writer().commit(remove).unwrap();
        expose(&editing, 1.);
        assert!(editing.restore(Undo).unwrap().is_some());
        let destination = dir.path().join("next/grade.antitone");
        std::fs::create_dir(destination.parent().unwrap()).unwrap();
        block_on(editing.begin_save(Default::default()).unwrap().write(
            destination.clone(),
            Policy::New,
            |_| (),
        ))
        .unwrap();
        assert_eq!(Project::load(&destination).unwrap().photos.len(), 1);
        assert!(editing.restore(Redo).unwrap().is_some());
        assert_eq!(
            reader.accepted().unwrap().project.photos[0].source,
            crate::project::Source::capture("../one.dng".into())
        );
        assert!(editing.restore(Undo).unwrap().is_some());
        assert!(!reader.accepted().unwrap().dirty());
        assert!(editing.restore(Undo).unwrap().is_some());
        let restored = reader.accepted().unwrap();
        assert_eq!(
            restored.project.photos[1].source,
            crate::project::Source::capture("../two.dng".into())
        );
        assert!(Arc::ptr_eq(
            &restored.photo_facts(&restored.project.photos[1]),
            &facts
        ));
        assert_eq!(restored.path.as_ref(), Some(&destination));
    }
}
