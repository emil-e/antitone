use super::*;

#[test]
fn repaired_and_unrepaired_views_remain_drawable_through_revisit_and_eviction() {
    let authored = crate::dng_fixture::Fixture {
        side: 768,
        ramp: true,
        ..Default::default()
    }
    .write();
    for repaired in [false, true] {
        let mut editor =
            crate::editor::tests::authored_fixture(&[authored.path().to_str().unwrap()]);
        editor.set_dmin(Some(DVec3::splat(0.8)));
        editor.set_dmax(Some(DVec3::splat(0.2)));
        let id = editor.document.visit.current_source.unwrap();
        if repaired {
            editor
                .document
                .state
                .project
                .source_mut(id)
                .unwrap()
                .repairs
                .insert(
                    crate::dust_repair::SupportMask::new([90, 30], [2, 2], vec![true; 4]).unwrap(),
                    crate::dust_repair::RepairOrigin::Manual,
                    [-40, 0],
                )
                .unwrap();
        }
        let recipe = Arc::new(
            editor
                .view_recipe(
                    editor.input(),
                    editor.document.project_snapshot().roll,
                    editor.photo_settings(),
                )
                .unwrap(),
        );
        assert_eq!(recipe.repairs.len(), usize::from(repaired));
        let mut frame = FrameRaster::full(recipe.composition).unwrap();
        frame.output = [384, 256];
        let demand = Demand {
            rendering: OnceLock::new(),
            target: OutputTarget::Srgb,
            frame,
            pixels: editor.source_context().unwrap(),
            capture: PhotographRequest::Recipe(recipe),
        };
        let services = editor.source_services.as_ref().unwrap().clone();
        let budget = 128 << 20;
        services.evaluation.set_retention_limit(budget);

        with_application(editor, |app| {
            let mut first_pixels = None;
            let mut old_owner = None;
            for revisit in [false, true] {
                app.enter(|editor, cx| editor.request_working(demand.clone(), cx));
                app.run_until(Duration::from_secs(15), |e| {
                    e.document.visit.working_view.support_ready()
                });
                let (owner, detail, underlay) = app.update(|editor| {
                    let working = &mut editor.document.visit.working_view;
                    let ready = working.frame.as_ref().unwrap().clone();
                    assert!(ready.satisfies(&demand));
                    working.render(&egui::Context::default()).unwrap();
                    (
                        Arc::downgrade(&ready),
                        working.regional().unwrap().clone(),
                        working.underlay_rendered.as_ref().unwrap().clone(),
                    )
                });
                assert_display_capture(&detail, &demand);
                assert_display_capture(&underlay, &demand);
                let read = |view| {
                    crate::preview_readback::frame_pixels(&services.device, &services.queue, view)
                };
                let actual = [read(&detail), read(&underlay)];
                if revisit {
                    assert_eq!(&actual, first_pixels.as_ref().unwrap());
                    assert!(
                        old_owner
                            .as_ref()
                            .is_some_and(|owner: &std::sync::Weak<Frame>| owner
                                .upgrade()
                                .is_none())
                    );
                    services.evaluation.set_retention_limit(0);
                    assert_eq!(
                        [read(&detail), read(&underlay)],
                        actual,
                        "eviction cannot invalidate either held result"
                    );
                    assert_eq!(services.evaluation.retained_bytes(), 0);
                } else {
                    let bytes = services.evaluation.retained_bytes();
                    assert!(0 < bytes && bytes <= budget);
                    old_owner = Some(owner.clone());
                    first_pixels = Some(actual);
                }
                app.update(|editor| {
                    editor.replace_photo_scope(editor.document.visit.current_source)
                });
                assert!(
                    owner.upgrade().is_none(),
                    "retention does not keep a visit alive"
                );
            }
        });
    }
}
