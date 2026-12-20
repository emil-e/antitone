use super::*;

#[test]
#[ignore = "Explicit complete private roll, native RAW development and Metal; read-only sources"]
fn complete_private_roll_analyzes_without_review_and_round_trips() {
    let evidence = PathBuf::from(
        std::env::var_os("ANTITONE_REGION_EVIDENCE").expect("ANTITONE_REGION_EVIDENCE"),
    );
    let raw_root = PathBuf::from(std::env::var_os("ANTITONE_RAW_ROOT").expect("ANTITONE_RAW_ROOT"));
    let name = std::env::var("ANTITONE_REGION_ROLL").expect("explicit ANTITONE_REGION_ROLL");
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(evidence.join("roll-input/rolls.json")).unwrap())
            .unwrap();
    let roll = manifest["rolls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == name)
        .expect("complete retained roll");
    let paths: Vec<_> = roll["photos"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| raw_root.join(p.as_str().unwrap()))
        .collect();
    let revisions: Vec<_> = paths.iter().map(|p| thumbnails::FileKey::new(p)).collect();
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let mut editor = Editor::new(&device, &queue);
        editor.document.thumbnails =
            (Thumbnails::default()).with_sources(editor.document.cache.clone());
        editor = crate::editor::tests::complete_document_operation(
            editor,
            Duration::from_secs(240),
            |editor, cx| editor.add_raws(paths.clone(), cx),
        );
        assert!(
            editor.document.visit.source.ready.is_some(),
            "{}",
            editor.status
        );

        let before = editor.document.accepted().project.clone();
        let first = editor.document.visit.current_source;
        let count = before.sources.len();
        assert_eq!(count, paths.len());
        editor = crate::editor::tests::complete_analysis_preparation(
            editor,
            Duration::from_secs(240),
            |editor, cx| editor.request_analysis(cx),
        );
        assert!(
            editor.status.get().starts_with("Analyzed"),
            "{}",
            editor.status
        );
        let document = editor.document.capture();
        let approved = assemble_review(&document, || false, |_, _| {})
            .unwrap()
            .unwrap()
            .entries;
        assert_eq!(approved.len(), count);
        assert!(
            approved.iter().all(|e| e.areas.ready()),
            "{name}: missing support"
        );
        let inputs = document.spatial_inputs();
        assert_eq!(inputs.len(), count);
        for (entry, input) in approved.iter().zip(&inputs) {
            let active: Rect = input.development.layout.active_area.into();
            assert_eq!(entry.source, input.source);
            assert_eq!(entry.active, active);
            entry.areas.validate(active).unwrap();
            // The holder can move. Both windows must cover this photo's own raster.
            for quad in [entry.areas.opening, entry.areas.picture] {
                let coverage = Areas::coverage(quad.unwrap()).unwrap();
                assert!(
                    coverage.intersection_area(active) > 0.,
                    "{name}: sampling outside source {:?}",
                    entry.source
                );
            }
        }
        assert_eq!(editor.document.visit.current_source, first);
        // Save materializes acquired orientations even for photos we never visited.
        let accepted = crate::editor::tests::project_for_save(&editor.document.capture());
        assert_eq!(
            accepted.source_ids().collect::<Vec<_>>(),
            before.source_ids().collect::<Vec<_>>()
        );
        assert!(editor.document.analysis_review().is_none());
        assert_eq!(
            accepted.input.scan_orientation(),
            before.input.scan_orientation()
        );
        assert_eq!(accepted.input.flat_field(), before.input.flat_field());
        eprintln!(
            "{name}: {} photos; Dmin {:?}; Roll EV {}",
            count,
            accepted.dmin(),
            accepted.input.film_baseline().exposure
        );
        let temp = tempfile::tempdir_in(
            PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../..")).join(".cache"),
        )
        .unwrap();
        let path = temp.path().join("review.antitone.json");
        editor = crate::editor::tests::complete_document_operation(
            editor,
            Duration::from_secs(240),
            |editor, cx| editor.save_project(path.clone(), crate::project::Save::New, None, cx),
        );
        assert!(!editor.document.dirty(), "{}", editor.status);
        editor = crate::editor::tests::complete_document_operation(
            editor,
            Duration::from_secs(240),
            |editor, cx| editor.open_project(path, cx),
        );
        assert_eq!(editor.document.accepted().project, accepted);
        editor = crate::editor::tests::complete_analysis_preparation(
            editor,
            Duration::from_secs(240),
            |editor, cx| editor.request_manual_analysis(cx),
        );
        assert_eq!(
            editor
                .document
                .analysis_review()
                .unwrap()
                .approved
                .entries
                .iter()
                .map(|entry| entry.source)
                .collect::<Vec<_>>(),
            accepted.source_ids().collect::<Vec<_>>(),
        );
        editor.finish_pick(&crate::application::UiContext::render_only());
        assert_eq!(editor.document.accepted().project, accepted);
        assert!(!editor.document.dirty());
    });
    assert_eq!(
        paths
            .iter()
            .map(|p| thumbnails::FileKey::new(p))
            .collect::<Vec<_>>(),
        revisions
    );
}
