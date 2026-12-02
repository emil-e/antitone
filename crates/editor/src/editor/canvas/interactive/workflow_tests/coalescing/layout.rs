use super::*;

mod preparation;

fn pane(base: &Demand, min: [f64; 2], max: [f64; 2]) -> Demand {
    let mut next = base.clone();
    next.frame = FrameRaster::new(
        base.frame.composition,
        FramePoint(min),
        FramePoint(max),
        [64, 48],
    )
    .unwrap();
    next
}

#[test]
fn superseded_layouts_cannot_publish_in_cold_or_warm_visits() {
    for warm in [false, true] {
        let (editor, base) = fixture();
        let first = pane(&base, [16., 16.], [112., 88.]);
        let latest = pane(&base, [24., 20.], [120., 92.]);
        assert!(first.same_source(&latest) && first.frame != latest.frame);
        let services = editor.source_services.as_ref().unwrap().clone();
        let budget = 8 << 20;
        services.evaluation.set_retention_limit(budget);
        let gate = (!warm).then(|| park_production(&editor));
        with_application(editor, |app| {
            if warm {
                app.enter(|editor, cx| editor.request_working(base.clone(), cx));
                app.run_until(Duration::from_secs(15), |e| {
                    e.document.visit.working_view.support_ready()
                });
                let base_frame = app.read(|e| {
                    e.document
                        .visit
                        .working_view
                        .frame
                        .as_ref()
                        .unwrap()
                        .clone()
                });
                complete_frame(&base_frame, &services);
                assert!(services.evaluation.retained_bytes() > 0);
            }
            app.enter(|editor, cx| editor.request_working(first.clone(), cx));
            let release = if let Some((entered, release)) = gate {
                let installed = app
                    .access()
                    .spawn(move |_| async move { entered.await.unwrap() })
                    .unwrap();
                app.run_until(Duration::from_secs(15), |_| installed.is_finished());
                Some(release)
            } else {
                app.run_until(Duration::from_secs(15), |e| {
                    e.document.visit.working_view.support_ready()
                });
                None
            };
            app.read(|editor| {
                assert_eq!(
                    editor.document.visit.working_view.current_frame(),
                    Some(first.frame)
                )
            });
            app.enter(|editor, cx| editor.request_working(latest.clone(), cx));
            if let Some(release) = release {
                release.send(()).unwrap();
            }
            app.run_until(Duration::from_secs(15), |editor| {
                let working = &editor.document.visit.working_view;
                if !warm {
                    assert!(
                        working
                            .frame
                            .as_ref()
                            .is_none_or(|frame| frame.source.frame() != first.frame),
                        "a superseded layout cannot publish even temporarily"
                    );
                }
                working.support_ready()
            });
            app.update(|editor| {
                let shown = assert_coherent(editor, &latest);
                assert_eq!(shown.frame(), latest.frame);
            });
            assert!(services.evaluation.retained_bytes() <= budget);
        });
    }
}
