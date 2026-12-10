use super::*;

#[test]
#[ignore = "Explicit complete private roll, native RAW development and Metal; read-only sources"]
fn complete_private_roll_prepares_reviews_analyzes_and_round_trips() {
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
            editor.document.visit.canvas.ready.is_some(),
            "{}",
            editor.status
        );

        let before = editor.document.state.project.clone();
        let first = editor.document.visit.current_source;
        let count = before.sources.len();
        assert_eq!(count, paths.len());
        editor = crate::editor::tests::complete_analysis_preparation(
            editor,
            Duration::from_secs(240),
            |editor, cx| editor.request_analysis(cx),
        );
        assert!(
            editor.document.analysis_review().is_some(),
            "{}",
            editor.status
        );
        assert_eq!(editor.document.state.project, before);
        let approved = editor
            .document
            .analysis_review()
            .unwrap()
            .approved
            .entries
            .clone();
        assert_eq!(approved.len(), count);
        assert!(
            approved.iter().all(|e| e.areas.ready()),
            "{name}: missing support"
        );
        let common: Vec<_> = approved
            .iter()
            .filter(|e| {
                e.areas.opening_shared && !e.areas.opening_exception && !e.areas.opening_edited
            })
            .collect();
        if let Some(first) = common.first() {
            assert!(
                common
                    .iter()
                    .all(|e| e.areas.opening == first.areas.opening),
                "{name}: shared opening differs between normal photos"
            );
        }
        editor = wait_with_limit(editor, Duration::from_secs(240), |e, cx| {
            e.select_roll_photo(before.sources.len() - 1, egui::Modifiers::NONE, cx)
        });
        assert_eq!(editor.document.state.project, before);
        editor = wait_with_limit(editor, Duration::from_secs(240), |e, cx| {
            e.confirm_analysis_review(cx);
            assert!(e.analysis_fitting(), "{}", e.status);
        });
        assert!(editor.status.starts_with("Analyzed"), "{}", editor.status);
        assert_eq!(editor.document.visit.current_source, first);
        let accepted = editor.document.state.project.clone();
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
        assert_eq!(editor.document.state.project, accepted);
        editor = crate::editor::tests::complete_analysis_preparation(
            editor,
            Duration::from_secs(240),
            |editor, cx| editor.request_analysis(cx),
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
        assert_eq!(editor.document.state.project, accepted);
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
