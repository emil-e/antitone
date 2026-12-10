use super::*;

#[test]
fn region_preparation_blocks_stage_navigation_until_cancelled() {
    editor_harness(|mut harness, _| {
        harness.enter(|editor, cx| editor.add_raws(vec![fixture("patches.dng")], cx));
        wait_opened_photo(&mut harness);
        let before = harness.read(|editor| editor.document.state.project.clone());
        let held = harness.update(|editor| {
            editor.document.cache = Arc::new(crate::source::SourceCache::new(0));
            editor.document.sampling_inputs = Default::default();
            let services = editor.source_services.as_mut().unwrap();
            let (provider, held) =
                crate::editor::source::provider_fixture::ProviderFixture::holding(
                    services.provider(None),
                    |_, _| true,
                );
            services.sources = provider;
            held
        });
        harness.enter(|editor, cx| editor.request_analysis(cx));
        let load = held.wait_in(&mut harness.application, Duration::from_secs(30));
        harness.update(|editor| editor.activities.elapse(Duration::from_secs(1)));
        wait_dialog_layout(&mut harness);
        let loading = harness
            .get_by_role_and_label(egui::accesskit::Role::ProgressIndicator, "Loading photos…");
        assert_eq!(loading.accesskit_node().value().as_deref(), Some("0 of 1"));
        let tab = harness.read(|editor| editor.inspector_tab);
        let photo = harness.get_by_role_and_label(egui::accesskit::Role::Tab, "Photo");
        assert!(photo.accesskit_node().is_disabled());
        photo.click();
        harness.step();
        harness.read(|editor| assert_eq!(editor.inspector_tab, tab));
        harness.get_by_label("Cancel region preparation").click();
        harness.step();
        wait_for(&mut harness, |editor| {
            editor.document.spatial_preparing.is_none() && !editor.interaction_blocked()
        });
        assert!(load.is_retired());
        harness.read(|editor| assert_eq!(editor.document.state.project, before));
        stage(&mut harness, "Photo");
    });
}
