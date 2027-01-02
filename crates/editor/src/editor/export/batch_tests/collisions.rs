use super::*;
use crate::editor::tests::authored_fixture;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[test]
fn competing_destination_after_planning_is_preserved_for_skip_and_keep_both() {
    for collision in [Collision::Skip, Collision::KeepBoth] {
        let mut editor = authored_fixture(&["patches.dng"]);
        editor.set_dmin(Some(glam::DVec3::splat(0.8)));
        *editor.photo_crop_mut() = Some(crate::crop::Crop {
            center: [120., 100.],
            size: [16, 16],
            angle: 0.,
        });

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("patches.exr");
        let mut settings = Draft::new(OutputTarget::Srgb, directory.path().to_owned());
        settings.kind = Kind::Exr;
        settings.collision = collision;
        let request = editor.capture_export(&settings).unwrap();
        let competing = path.clone();
        let armed = AtomicBool::new(true);
        let mut services = editor.output_services().unwrap();
        services.before_write = Some(Arc::new(move |_| {
            if armed.swap(false, Ordering::Relaxed) {
                std::fs::write(&competing, b"competing writer").unwrap();
            }
            Ok(())
        }));
        drop(editor);
        let summary =
            pollster::block_on(services.export_batch(request, Cancellation::default(), |_, _| {}));
        assert_eq!(std::fs::read(path).unwrap(), b"competing writer");
        assert_eq!(summary.failed(), 0);
        if collision == Collision::KeepBoth {
            assert_eq!(summary.exported(), 1);
            assert_eq!(
                exr_size(&directory.path().join("patches (2).exr")),
                [16, 16]
            );
        } else {
            assert_eq!(summary.skipped(), 1);
            assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
        }
    }
}

#[test]
fn a_photo_specific_numerical_rejection_does_not_abort_later_exports() {
    let editor = fixture();
    let directory = tempfile::tempdir().unwrap();
    let mut request = editor.capture_export(&draft(directory.path())).unwrap();
    request.photos[0].set_test_dmin(glam::DVec3::ZERO);
    let services = editor.output_services().unwrap();
    drop(editor);
    let summary =
        pollster::block_on(services.export_batch(request, Cancellation::default(), |_, _| {}));
    assert_eq!(
        (summary.failed(), summary.exported(), summary.unattempted()),
        (1, 1, 0)
    );
    assert!(!summary.stopped);
    assert_eq!(exr_size(&directory.path().join("roll-1.exr")), [24, 12]);
}

#[test]
fn completed_photos_release_their_originals_before_the_batch_finishes() {
    let editor = fixture();
    let directory = tempfile::tempdir().unwrap();
    let request = editor.capture_export(&draft(directory.path())).unwrap();
    let Some(first) = request.photos[0].input.lease() else {
        panic!("first photo must have a captured ready lease");
    };
    let first = Arc::downgrade(first.inputs().first().raw());
    let services = editor.output_services().unwrap();
    drop(editor);
    let mut checked = false;
    let summary =
        pollster::block_on(
            services.export_batch(request, Cancellation::default(), |done, _| {
                if done == 2 {
                    assert!(
                        first.upgrade().is_none(),
                        "completed photos must not accumulate mandatory native leases"
                    );
                    checked = true;
                }
            }),
        );
    assert_eq!(summary.exported(), 2);
    assert!(checked);
}

#[test]
#[cfg(unix)]
fn dangling_symlinks_are_existing_destinations_for_keep_both_and_skip() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("frame.tif");
    std::os::unix::fs::symlink(directory.path().join("missing"), &path).unwrap();
    assert_eq!(destination(&path, Collision::Skip, &[], &[]).unwrap(), None);
    assert_eq!(
        destination(&path, Collision::KeepBoth, &[], &[]).unwrap(),
        Some(directory.path().join("frame (2).tif"))
    );
    assert!(
        std::fs::symlink_metadata(path)
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[test]
#[cfg(unix)]
fn protected_destinations_are_never_replaced_or_followed_through_symlinks() {
    let directory = tempfile::tempdir().unwrap();
    let raw = directory.path().join("original.dng");
    let project = directory.path().join("grade.antitone");
    std::fs::write(&raw, b"raw").unwrap();
    std::fs::write(&project, b"project").unwrap();
    let link = directory.path().join("output.tif");
    std::os::unix::fs::symlink(&raw, &link).unwrap();
    for path in [&raw, &project, &link] {
        assert!(
            destination(
                path,
                Collision::Replace,
                &[raw.clone(), project.clone()],
                &[]
            )
            .is_err()
        );
    }
    assert_eq!(std::fs::read(raw).unwrap(), b"raw");
    assert_eq!(std::fs::read(project).unwrap(), b"project");
}

#[cfg(unix)]
#[test]
fn export_protects_the_registered_original_after_a_link_is_removed() {
    let mut editor = fixture();
    let directory = tempfile::tempdir().unwrap();
    let original = directory.path().join("frame.exr");
    let link = directory.path().join("frame.dng");
    std::fs::write(&original, b"source").unwrap();
    std::os::unix::fs::symlink(&original, &link).unwrap();
    editor
        .document
        .fixture()
        .register(crate::project::Photo::from_capture(link.clone()))
        .unwrap();
    std::fs::remove_file(link).unwrap();
    let mut settings = draft(directory.path());
    settings.collision = Collision::Replace;
    assert!(
        matches!(editor.capture_export(&settings), Err(Error::Export(message)) if message.contains("source file"))
    );
}

#[test]
fn filesystem_equivalent_unicode_names_never_replace_an_earlier_batch_output() {
    let mut editor = fixture();
    let directory = tempfile::tempdir().unwrap();
    let ids = editor
        .document
        .accepted()
        .project
        .photo_ids()
        .collect::<Vec<_>>();
    for (index, stem) in ["Café", "Cafe\u{301}"].into_iter().enumerate() {
        let folder = directory.path().join(format!("source-{index}"));
        std::fs::create_dir(&folder).unwrap();
        let original = editor.document.accepted().capture_path(ids[index]).unwrap();
        let copy = folder.join(format!("{stem}.dng"));
        std::fs::copy(original, &copy).unwrap();
        editor
            .document
            .fixture()
            .project
            .photo_mut(ids[index])
            .unwrap()
            .source = crate::project::Source::capture(copy);
    }
    editor.document.fixture().register_photos();
    let mut settings = draft(directory.path());
    settings.collision = Collision::Replace;
    let request = editor.capture_export(&settings).unwrap();
    let services = editor.output_services().unwrap();
    drop(editor);
    let summary =
        pollster::block_on(services.export_batch(request, Cancellation::default(), |_, _| {}));
    assert_eq!((summary.exported(), summary.failed()), (2, 0));
    let paths = summary
        .outcomes
        .iter()
        .filter_map(|outcome| match outcome {
            Outcome::Exported(path) => Some(path),
            _ => None,
        })
        .collect::<Vec<_>>();
    // Works on both normalization-sensitive and insensitive filesystems: each
    // reported file must still contain its own photograph after the whole batch.
    assert_eq!(exr_size(paths[0]), [16, 16]);
    assert_eq!(exr_size(paths[1]), [24, 12]);
}

#[test]
fn duplicate_basenames_are_disambiguated_even_when_replace_is_confirmed() {
    let mut editor = fixture();
    let directory = tempfile::tempdir().unwrap();
    let ids = editor
        .document
        .accepted()
        .project
        .photo_ids()
        .collect::<Vec<_>>();
    // Distinct sources retain their interpretation/grades but have equal basenames.
    for (index, id) in ids.iter().enumerate() {
        let folder = directory.path().join(format!("input-{index}"));
        std::fs::create_dir(&folder).unwrap();
        let original = editor.document.accepted().capture_path(*id).unwrap();
        let copy = folder.join("frame.dng");
        std::fs::copy(original, &copy).unwrap();
        editor
            .document
            .fixture()
            .project
            .photo_mut(*id)
            .unwrap()
            .source = crate::project::Source::capture(copy);
    }
    editor.document.fixture().register_photos();
    let mut settings = draft(directory.path());
    settings.collision = Collision::Replace;
    let request = editor.capture_export(&settings).unwrap();
    assert_eq!(request.photos[0].path, directory.path().join("frame.exr"));
    assert_eq!(
        request.photos[1].path,
        directory.path().join("frame (2).exr")
    );
    let services = editor.output_services().unwrap();
    drop(editor);
    let summary =
        pollster::block_on(services.export_batch(request, Cancellation::default(), |_, _| {}));
    assert_eq!((summary.exported(), summary.failed()), (2, 0));
    let paths = summary
        .outcomes
        .iter()
        .filter_map(|outcome| match outcome {
            Outcome::Exported(path) => Some(path),
            _ => None,
        })
        .collect::<Vec<_>>();
    // Replace confirmation never collapses equal basenames: each reported file
    // must still contain its own photograph after the whole batch.
    assert_eq!(exr_size(paths[0]), [16, 16]);
    assert_eq!(exr_size(paths[1]), [24, 12]);
}
