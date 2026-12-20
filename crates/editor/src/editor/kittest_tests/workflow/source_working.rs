use super::*;
use crate::photographic::parameters::ProcessingParameters;
use crate::sony_fixture as sony;
use futures_util::FutureExt;

#[test]
fn opened_missing_photo_keeps_its_card_error_and_another_card_can_be_selected() {
    let directory = tempfile::tempdir().unwrap();
    let missing = directory.path().join("missing.dng");
    let available = directory.path().join("available.dng");
    for path in [&missing, &available] {
        std::fs::copy(fixture("patches.dng"), path).unwrap();
    }
    let mut document = Document::default();
    document
        .import(&[missing.clone(), available.clone()])
        .unwrap();
    let saved = document
        .save(
            &directory.path().join("missing-photo.antitone"),
            crate::project::Save::New,
        )
        .unwrap();
    std::fs::remove_file(missing).unwrap();
    editor_harness_with_thumbnails(true, |mut harness, _| {
        harness.enter(|editor, cx| editor.open_project(saved.path.clone().unwrap(), cx));
        wait_for(&mut harness, |editor| {
            !editor.document.files.opening() && !editor.document.visit.source.pending()
        });
        let deadline = Instant::now() + Duration::from_secs(15);
        while harness.query_by_label("Photo error").is_none() {
            assert!(
                Instant::now() < deadline,
                "missing photo must report an error on its card"
            );
            harness.step();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(harness.output().shapes.iter().any(|shape| matches!(
            &shape.shape, egui::Shape::Text(text) if text.galley.job.text == "Photo unavailable"
        )));
        assert!(
            harness
                .get_by_label("missing.dng")
                .accesskit_node()
                .description()
                .unwrap()
                .contains("Thumbnail unavailable")
        );
        harness.read(|editor| {
            assert_eq!(editor.document.accepted().project, saved.project);
            assert_eq!(
                editor.document.visit.current_source,
                Some(saved.project.sources[0].id)
            );
            assert!(editor.document.visit.source.ready.is_none());
            assert!(!editor.document.dirty() && !editor.dialogs.is_open());
        });
        save_capture(&harness.render().unwrap(), "open-missing-photo-offscreen");
        harness.get_by_label("available.dng").click();
        harness.step();
        wait_for(&mut harness, |editor| {
            !editor.document.visit.source.pending() && editor.document.visit.source.ready.is_some()
        });
        harness.read(|editor| {
            assert_eq!(
                editor.document.visit.current_source,
                Some(saved.project.sources[1].id)
            );
            assert_eq!(editor.document.accepted().project, saved.project);
            assert!(!editor.document.dirty());
        });
    });
}

#[test]
fn digital_source_scale_import_save_open_and_inspection_keep_zero_exposure_controls() {
    let file = sony::source_with_as_shot(sony::Order::Little, vec![], [4, 1, 2]);
    let directory = tempfile::tempdir().unwrap();
    editor_harness_with_thumbnails(true, |mut h, _| {
        h.update(|editor| {
            editor.document.fixture().project.input = crate::processing::InputSettings::Digital {};
        });
        h.enter(|editor, cx| editor.add_raws(vec![file.path().into()], cx));
        wait_for(&mut h, |e| {
            !e.interaction_blocked()
                && e.document.visit.preview.working.support_ready()
                && e.document
                    .thumbnails
                    .ready_count(&e.document.accepted(), e.document.target())
                    == 1
        });
        h.render().unwrap();
        let accepted = h.read(|editor| {
            assert!(!editor.document.source);
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .project
                    .input
                    .film_baseline()
                    .exposure,
                0.
            );
            assert_eq!(editor.photo_settings().exposure, 0.);
            let ready = editor.document.visit.source.ready.as_ref().unwrap();
            assert_eq!(ready.developed.white_balance(), [4., 1., 2., 1.]);
            assert!(!ready.developed.metadata().uses_sdk());
            editor.document.accepted().project.clone()
        });
        h.get_by_label("View source").click();
        h.step();
        wait_for(&mut h, |e| {
            e.document.visit.preview.working.support_ready()
                && e.document
                    .visit
                    .preview
                    .working
                    .displayed
                    .as_ref()
                    .is_some_and(|v| v.capture().is_inspection())
        });
        h.render().unwrap();
        h.read(|editor| {
            assert!(editor.document.source);
            // Inspection retains only its separate +1 EV convention, not another x4.
            assert_eq!(
                bytemuck::bytes_of(&editor.source_parameters(0.).unwrap()),
                bytemuck::bytes_of(&ProcessingParameters::source_inspection(1.).unwrap())
            );

            assert_eq!(editor.document.accepted().project, accepted);
            let saved = editor
                .document
                .accepted()
                .save(
                    &directory.path().join("digital.antitone"),
                    crate::project::Save::New,
                )
                .unwrap();
            let opened =
                crate::editor::document::Document::open(saved.path.as_ref().unwrap()).unwrap();
            assert_eq!(opened.project.input.film_baseline().exposure, 0.);
            assert!(
                opened.project.sources[0]
                    .grade_snapshot()
                    .layers()
                    .iter()
                    .all(|layer| layer.grade.exposure == 0.)
            );
        });
    });
}

#[test]
fn negative_viewing_white_and_exposure_update_canvas_and_source_card_without_redevelopment() {
    use crate::raw::SourceWhiteBalance;
    let authored = crate::raw_fixture::bayer_dng();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("negative.dng");
    std::fs::write(
        &path,
        super::super::tests::dng_with_red_as_shot(&std::fs::read(authored.path()).unwrap()),
    )
    .unwrap();
    editor_harness_with_thumbnails(true, |mut h, capture| {
        h.enter(|editor, cx| editor.add_raws(vec![path], cx));
        wait_for(&mut h, |e| {
            !e.interaction_blocked()
                && e.document.visit.preview.working.support_ready()
                && e.document
                    .thumbnails
                    .ready_count(&e.document.accepted(), e.document.target())
                    == 1
        });
        let accepted = h.read(|editor| editor.document.accepted().project.clone());
        let developed = h.read(|editor| {
            editor
                .document
                .visit
                .source
                .ready
                .as_ref()
                .unwrap()
                .developed
                .clone()
        });
        let support = h.read(|editor| {
            editor
                .document
                .visit
                .preview
                .working
                .regional()
                .unwrap()
                .clone()
        });
        h.read(|editor| assert_eq!(editor.source_white_balance, SourceWhiteBalance::Daylight));
        let mut pixels = vec![];
        for (white, ev) in [
            (SourceWhiteBalance::Daylight, 0.),
            (SourceWhiteBalance::AsShot, 0.),
            (SourceWhiteBalance::AsShot, 1.),
        ] {
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Source inspection")
                .click();
            h.step();
            h.step();
            h.get_by_label(match white {
                SourceWhiteBalance::Daylight => "Daylight",
                SourceWhiteBalance::AsShot => "As shot",
            })
            .click();
            h.step();
            enter_numeric(&mut h, "Exposure", &ev.to_string());
            if white == SourceWhiteBalance::AsShot && ev == 1. {
                h.step();
                workflow::wait_settled(&mut h);
                let png = h.render().unwrap();
                save_capture(&png, "negative-inspection-controls-offscreen");
            }
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Source inspection")
                .click();
            h.step();
            workflow::wait_settled(&mut h);
            h.render().unwrap();
            let canvas = h.read(|editor| editor.canvas_frame.layout.unwrap().0.image.center());
            // The authored frame is spatially uniform. The card's centre is an
            // interior image point, clear of its caption and selection border.
            let card = h.get_by_label("negative.dng").rect().center();
            let output = capture.borrow();
            let sample = |point: egui::Pos2| {
                output.pixels
                    [point.y.floor() as usize * output.size[0] as usize + point.x.floor() as usize]
            };
            let main = sample(canvas);
            let thumbnail = sample(card);
            for c in 0..3 {
                assert!(
                    (main[c] - thumbnail[c]).abs() < 0.003,
                    "{white:?} EV {ev}: {main:?} != {thumbnail:?}"
                );
            }
            pixels.push(main);
            h.read(|editor| {
                assert_eq!(editor.source_white_balance, white);
                assert_eq!(editor.source_exposure, ev);
                assert_eq!(editor.document.accepted().project, accepted);
                assert!(Arc::ptr_eq(
                    &editor
                        .document
                        .visit
                        .source
                        .ready
                        .as_ref()
                        .unwrap()
                        .developed,
                    &developed
                ));
                let view = editor.document.visit.preview.working.regional().unwrap();
                assert!(same_detail(editor, view, &support));
                assert!(
                    view.matches_photograph(
                        editor.document.visit.preview.working.capture().unwrap()
                    )
                );
                assert!(!editor.document.visit.preview.working.preparing());
            });
        }
        for adjacent in pixels.windows(2) {
            assert!(
                (0..3).any(|c| (adjacent[0][c] - adjacent[1][c]).abs() > 0.01),
                "viewing controls must change rendered colour/brightness"
            );
        }
    });
}

#[test]
fn reopened_digital_photo_paints_its_saved_grade_from_disk_before_native_or_card_delivery() {
    use crate::editor::source::provider_fixture::ProviderFixture;
    use crate::thumbnails::disk::DiskCache;

    let directory = tempfile::tempdir().unwrap();
    let disk = DiskCache::at(directory.path().join("previews"));
    let path = fixture("roll-0.dng");
    let project = directory.path().join("photos.antitone");
    let mut document = Document::default();
    document.project.input = crate::processing::InputSettings::Digital {};
    document.import(std::slice::from_ref(&path)).unwrap();
    let id = document.project.sources[0].id;
    let key = crate::thumbnails::SourceKey::for_document(&document.project.sources[0], &document);
    let native =
        crate::scan::DevelopedSource::open_fixture(&path, document.project.acquisition_wb())
            .unwrap();
    disk.store(&key, &native.camera_proxy().unwrap()).unwrap();
    document.project.sources[0].starting_ev = Some(1.75);
    document
        .project
        .save(&project, crate::project::Save::New)
        .unwrap();

    editor_harness(|mut harness, _| {
        let held = harness.update(|editor| {
            let (provider, held) =
                ProviderFixture::holding(editor.source_backend.clone().unwrap(), |_, _| true);
            editor.source_backend = Some(provider);
            editor.document.thumbnails = editor.test_thumbnails(Some(disk));
            // No card work or optional CPU retention can supply a fallback.
            editor.memory_pressure = memory::Pressure::Critical;
            editor.apply_cache_budgets();
            held
        });
        open_project(&mut harness, project);
        wait_for(&mut harness, |editor| {
            editor.document.visit.preview.fallback.rendered().is_some()
        });
        let acquisition = held.wait(Duration::from_secs(5));
        assert_eq!(acquisition.priority, source_loading::Priority::Foreground);
        harness.render().unwrap();
        let proxy = harness.read(|editor| {
            let visit = &editor.document.visit;
            assert!(visit.source.pending() && visit.source.ready.is_none());
            assert!(
                visit
                    .selection_timing
                    .as_ref()
                    .unwrap()
                    .pending_was_painted()
            );
            assert_eq!(
                editor
                    .document
                    .thumbnails
                    .ready_count(&editor.document.accepted(), editor.document.target()),
                0
            );
            let painted = editor.canvas_frame.displayed.as_ref().unwrap();
            let recipe = painted.view().capture().recipe().unwrap();
            assert_eq!(
                recipe.neutral.starting_exposure(),
                Some(&crate::exposure_reference::ReferenceExposure::Recorded(
                    1.75
                ))
            );
            assert_eq!(recipe.as_ref(), &editor.document.photograph().unwrap());
            assert!(
                editor
                    .document
                    .cache
                    .get_proxy(&editor.document.accepted().source_key(id).unwrap())
                    .is_some()
            );
            visit.pending_preview.as_ref().unwrap().proxy.clone()
        });
        assert!(
            held.take().is_none(),
            "a cache lookup cannot request another development"
        );
        assert!(acquisition.resume());
        wait_for(&mut harness, |editor| {
            editor.document.visit.preview.working.displayed.is_some()
        });
        harness.read(|editor| {
            let visit = &editor.document.visit;
            assert!(visit.source.ready.is_some());
            assert!(visit.pending_preview.is_none());
            assert!(visit.preview.developed_proxy().unwrap().same_source(&proxy));
        });
    });
}

#[test]
fn selected_native_pixels_and_primary_view_do_not_wait_for_the_canvas_proxy() {
    editor_harness_with_thumbnails(true, |mut harness, _| {
        let (fail_proxy, gate) = futures_channel::oneshot::channel();
        harness.enter(|editor, cx| {
            editor.add_raws(vec![fixture("roll-0.dng"), fixture("roll-1.dng")], cx);
        });
        wait_opened_photo(&mut harness);
        let selected = harness.enter(|editor, cx| {
            let selected = editor.document.accepted().project.sources[1].id;
            editor.browse_photo(selected, cx);
            editor.document.visit.preview.proxy_gate = Some(gate);
            selected
        });
        harness.run_until(Duration::from_secs(15), |editor| {
            !editor.document.visit.source.pending()
        });
        let native = harness.read(|editor| {
            assert!(
                editor.document.visit.preview.preparing_proxy(),
                "fallback production is still parked"
            );
            let ready = editor
                .document
                .visit
                .source
                .ready
                .as_ref()
                .expect("native source already acquired");
            assert!(editor.document.visit.preview.developed_proxy().is_none());
            let photo = editor
                .capture_output_photo(selected, PathBuf::from("unused.exr"))
                .unwrap();
            let output::Input::Ready(pixels) = photo.input else {
                panic!("output should use the acquired lease while the canvas proxy is pending");
            };
            assert!(Arc::ptr_eq(&pixels, &ready.developed));
            pixels
        });

        wait_for(&mut harness, |editor| {
            editor.document.visit.preview.working.displayed.is_some()
                && editor
                    .document
                    .thumbnails
                    .ready_count(&editor.document.accepted(), editor.document.target())
                    == 2
        });
        harness.read(|editor| assert!(editor.document.visit.preview.preparing_proxy()));
        fail_proxy
            .send(Err(Error::Gpu("test proxy failure".into())))
            .unwrap();
        wait_for(&mut harness, |editor| {
            editor.document.visit.preview.proxy_error().is_some()
                && editor.document.visit.preview.working.displayed.is_some()
        });
        harness.render().unwrap();
        harness.read(|editor| {
            let source = editor
                .source_context()
                .expect("proxy failure did not retire the source");
            assert!(Arc::ptr_eq(&source.source, &native));
            assert!(editor.canvas_frame.displayed.is_some());
            assert!(editor.preview_failure_status().is_none());
        });

        harness.get_by_label("Crop & straighten").click();
        harness.step();
        let cached_size = harness.update(|editor| {
            assert!(editor.cropping());
            assert!(editor.document.visit.preview.developed_proxy().is_none());
            let cached = editor
                .document
                .thumbnails
                .cached_preview(&editor.document.accepted(), selected)
                .now_or_never()
                .expect("a resident preview is immediately usable")
                .unwrap()
                .expect("the independent thumbnail worker supplied a cached fallback");
            let size = cached.proxy.size();
            editor.document.visit.pending_preview = Some(cached);
            editor.document.visit.preview.working.clear();
            size
        });
        let area = native.area();

        let admission = crate::background::testing::pause();
        harness.step();
        harness.read(|editor| {
            let proxy = &editor
                .document
                .visit
                .preview
                .fallback
                .demand()
                .expect("cached Crop fallback requested")
                .proxy;
            assert_eq!(proxy.size(), cached_size);
            assert!(editor.document.visit.preview.working.displayed.is_none());
        });
        drop(admission);
        wait_for(&mut harness, |editor| {
            editor
                .document
                .visit
                .preview
                .working
                .displayed
                .as_ref()
                .is_some_and(|working| {
                    editor
                        .canvas_frame
                        .displayed
                        .as_ref()
                        .is_some_and(|painted| Arc::ptr_eq(working, painted.view()))
                })
        });
        harness.render().unwrap();
        harness.read(|editor| {
            let painted = editor.canvas_frame.displayed.as_ref().unwrap();
            let frame = painted.view().frame();
            assert_ne!(
                painted.size(),
                cached_size,
                "exercise distinct display and proxy grids"
            );
            assert_eq!(
                frame.output,
                painted.size(),
                "Crop resolves the physical view"
            );
            assert_eq!(
                frame.composition,
                Composition::new(area, Default::default(), Default::default()).unwrap(),
            );
        });
    });
}

#[test]
fn selecting_and_zooming_a_calibrated_photo_paints_proxy_while_acquisition_is_pending() {
    selecting_and_zooming_with_blocked_acquisition(false);
}

#[test]
fn grain_navigation_uses_rendered_proxy_scopes_while_acquisition_is_pending() {
    selecting_and_zooming_with_blocked_acquisition(true);
}

fn selecting_and_zooming_with_blocked_acquisition(film: bool) {
    editor_harness(|mut harness, _| {
        let first = fixture("roll-0.dng");
        let large = film.then(|| {
            crate::dng_fixture::Fixture {
                side: 1280,
                ..Default::default()
            }
            .write()
        });
        let second = large
            .as_ref()
            .map_or_else(|| fixture("roll-1.dng"), |file| file.path().to_owned());
        harness.enter(|editor, cx| editor.add_raws(vec![first, second.clone()], cx));
        wait_opened_photo(&mut harness);
        if film {
            harness.enter(|editor, cx| {
                editor.apply_input(crate::processing::InputSettings::Digital {}, cx)
            });
            wait_for(&mut harness, |e| !e.interaction_blocked());
        }
        harness.update(|editor| {
            if film {
                editor.document.fixture().project.rendering.grain =
                    GrainPreset::ThirtyFiveMm.settings();
                editor.scopes.visible = true;
            } else {
                editor.set_dmin(Some(DVec3::splat(0.7)));
            }
            editor.document.source = false;
        });
        wait_for(&mut harness, |e| {
            e.document.visit.preview.working.support_ready()
        });
        let previous = harness.read(|editor| editor.document.visit.current_source.unwrap());
        harness.enter(|editor, cx| {
            editor.browse_photo(editor.document.accepted().project.sources[1].id, cx)
        });
        // Deliver the fallback before parking physical-view acquisition.
        harness.run_until(Duration::from_secs(15), |e| {
            !e.interaction_blocked()
                && !e.document.visit.source.pending()
                && !e.document.visit.preview.preparing_proxy()
        });
        harness.read(|editor| {
            assert_ne!(editor.document.visit.current_source.unwrap(), previous);
            assert!(editor.document.visit.source.ready.is_some());
            if film {
                assert_eq!(
                    editor.document.accepted().project.input,
                    crate::processing::InputSettings::Digital {}
                );
                assert!(editor.document.accepted().project.rendering.grain.enabled);
                let ready = editor.document.visit.source.ready.as_ref().unwrap();
                assert!(
                    editor
                        .document
                        .visit
                        .preview
                        .developed_proxy()
                        .unwrap()
                        .size()[0]
                        < ready.area().width,
                    "fixture must exercise a reduced camera proxy"
                );
            } else {
                assert!(
                    editor.document.accepted().project.input.is_negative()
                        && editor
                            .document
                            .accepted()
                            .project
                            .input
                            .calibration()
                            .is_some()
                );
            }
            assert!(
                !editor.document.source
                    && editor.document.visit.preview.working.displayed.is_none()
            );
        });

        let acquisition = crate::background::testing::pause();
        harness.step();
        harness.read(|editor| {
            assert!(editor.document.visit.preview.working.preparing());
            assert!(!editor.document.visit.preview.working.support_ready());
        });

        harness.get_by_label("100%").click();
        harness.step();
        wait_for(&mut harness, |editor| {
            editor.document.visit.preview.fallback.rendered().is_some()
        });
        harness.render().unwrap();
        harness.read(|editor| {
            assert_eq!(editor.document.visit.viewport.zoom, Some(1.));
            assert!(
                !editor.document.visit.preview.working.support_ready()
                    && editor.document.visit.preview.working.displayed.is_none()
            );
            let scope_binding = editor.scope_request().unwrap();
            let scope = scope_binding.view().clone();
            let preview = &editor.document.visit.preview.fallback;
            let rendered = preview.rendered().expect("available proxy preview");
            assert!(
                Arc::ptr_eq(&scope, rendered),
                "scopes follow the painted fallback even while acquisition is parked"
            );
            assert!(
                preview
                    .demand()
                    .unwrap()
                    .proxy
                    .same_source(editor.document.visit.preview.developed_proxy().unwrap()),
                "preview consumes the selected photo's actual camera value"
            );
            assert!(
                editor
                    .document
                    .visit
                    .selection_timing
                    .as_ref()
                    .unwrap()
                    .ready_was_painted()
            );
        });

        drop(acquisition);
        wait_for(&mut harness, |e| {
            e.document.visit.preview.working.support_ready()
        });
        harness.render().unwrap();
        harness.read(|editor| {
            assert!(editor.document.visit.preview.fallback.demand().is_none());
            let displayed = editor
                .document
                .visit
                .preview
                .working
                .displayed
                .as_ref()
                .unwrap();
            let scope_binding = editor.scope_request().unwrap();
            let view = scope_binding.view().clone();
            assert!(Arc::ptr_eq(&view, displayed));
            if film {
                let recipe = editor.document.photograph().unwrap();
                assert_eq!(view.capture().recipe().unwrap().as_ref(), &recipe);
            }
        });
    });
}

#[test]
fn sony_source_inspection_and_positive_share_automatic_development() {
    let order = sony::Order::Little;
    let mut tags = sony::profile_tags(order);
    tags.push((0x7032, 8, order.signed(&[2, 8192, 8192])));
    let file = sony::source(order, tags, false, false);
    editor_harness(|mut h, _| {
        h.enter(|editor, cx| editor.add_raws(vec![file.path().into()], cx));
        wait_for(&mut h, |e| {
            !e.interaction_blocked() && e.document.visit.preview.working.support_ready()
        });
        h.read(|editor| assert!(editor.document.source));
        h.render().unwrap();
        h.step();
        let accepted = h.read(|editor| editor.document.accepted().project.clone());
        let development = h.read(|editor| {
            editor
                .document
                .visit
                .source
                .ready
                .as_ref()
                .unwrap()
                .key
                .development()
                .clone()
        });
        let original = h.read(|editor| {
            editor
                .document
                .visit
                .preview
                .working
                .regional()
                .unwrap()
                .clone()
        });
        assert!(original.capture().is_inspection());
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Source inspection")
            .click();
        h.step();
        enter_numeric(&mut h, "Exposure", "0.37");
        h.read(|editor| assert_eq!(editor.source_exposure, 0.37));
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Source inspection")
            .click();
        h.step();
        h.render().unwrap();
        h.read(|editor| {
            let view = editor.document.visit.preview.working.regional().unwrap();
            assert!(same_detail(editor, view, &original));
            assert!(!view.matches_photograph(original.capture()));
            assert!(
                view.matches_photograph(editor.document.visit.preview.working.capture().unwrap())
            );
            assert!(!editor.document.visit.preview.working.preparing());
        });
        h.read(|editor| assert_eq!(editor.document.accepted().project, accepted));

        h.update(|editor| editor.set_dmin(Some(DVec3::splat(0.7))));

        let calibrated = h.read(|editor| editor.document.accepted().project.clone());
        for source in [false, true] {
            h.get_by_label("View source").click();
            h.step();
            wait_for(&mut h, |e| {
                e.document.visit.preview.working.support_ready()
                    && e.document
                        .visit
                        .preview
                        .working
                        .displayed
                        .as_ref()
                        .is_some_and(|v| v.capture().is_inspection() == source)
            });
            h.render().unwrap();
            h.read(|editor| assert_eq!(editor.document.source, source));
            h.read(|editor| {
                assert_eq!(
                    editor
                        .document
                        .visit
                        .source
                        .ready
                        .as_ref()
                        .unwrap()
                        .key
                        .development(),
                    &development
                )
            });
            h.read(|editor| assert_eq!(editor.document.accepted().project, calibrated));
        }
        h.read(|editor| assert_eq!(editor.source_exposure, 0.37));
    });
}

#[test]
fn uncalibrated_source_keeps_coherent_detail_and_inspection_through_zero_retention_navigation() {
    editor_harness(|mut harness, _| {
        harness.update(|editor| {
            editor.set_cache_limits(cache_limits::CacheLimits {
                cpu_bytes: 0,
                gpu_bytes: 0,
            })
        });
        harness.enter(|editor, cx| editor.add_raws(vec![fixture("patches.dng")], cx));
        wait_for(&mut harness, |e| {
            !e.interaction_blocked() && e.document.visit.preview.working.support_ready()
        });
        harness.read(|editor| assert!(editor.document.source));
        harness.read(|editor| assert!(editor.calibration().is_none()));
        stage(&mut harness, "Rendering");
        harness.update(|editor| editor.document.visit.viewport.zoom = Some(4.));
        harness.step();
        wait_for(&mut harness, |e| {
            e.document.visit.preview.working.support_ready()
        });
        harness.render().unwrap();
        let retained = harness.read(|editor| {
            editor
                .document
                .visit
                .preview
                .working
                .regional()
                .unwrap()
                .clone()
        });
        assert!(retained.capture().is_inspection());
        let mut project = harness.read(|editor| editor.document.accepted().project.clone());
        for (index, delta) in [egui::vec2(400., 0.), egui::vec2(-800., 100.)]
            .into_iter()
            .enumerate()
        {
            let layout = harness.read(|editor| editor.canvas_frame.layout.unwrap().0);
            harness.update(|editor| editor.document.visit.viewport.pan(layout, 1., delta));
            harness.step();
            harness.step();
            harness
                .get_by_role_and_label(egui::accesskit::Role::Button, "Source inspection")
                .click();
            harness.step();
            enter_numeric(
                &mut harness,
                "Exposure",
                if index == 0 { "0.37" } else { "1.2" },
            );
            harness.read(|editor| {
                assert_eq!(editor.source_exposure, if index == 0 { 0.37 } else { 1.2 })
            });
            harness
                .get_by_role_and_label(egui::accesskit::Role::Button, "Source inspection")
                .click();
            harness.step();
            if index == 1 {
                select_target(&mut harness, OutputTarget::Srgb);
                project.rendering.display_target = OutputTarget::Srgb;
            }
            wait_for(&mut harness, |e| {
                e.document.visit.preview.working.support_ready()
                    && e.document
                        .visit
                        .preview
                        .working
                        .displayed
                        .as_ref()
                        .is_some_and(|v| {
                            v.frame() == e.document.visit.preview.working.current_frame().unwrap()
                                && v.matches_photograph(
                                    e.document.visit.preview.working.capture().unwrap(),
                                )
                                && v.target() == e.document.target()
                        })
            });
            harness.render().unwrap();
            harness.read(|editor| assert!(editor.document.visit.preview.working.support_ready()));
            harness.read(|editor| {
                let current = editor.document.visit.preview.working.regional().unwrap();
                assert_ne!(current.frame(), retained.frame());
                assert!(
                    current.matches_camera(
                        &editor
                            .document
                            .visit
                            .source
                            .ready
                            .as_ref()
                            .unwrap()
                            .developed
                    )
                );
            });
            harness.read(|editor| {
                assert!(
                    editor
                        .document
                        .visit
                        .preview
                        .working
                        .displayed
                        .as_ref()
                        .unwrap()
                        .capture()
                        .is_inspection()
                )
            });
            harness.read(|editor| {
                let scope_binding = editor.scope_request().unwrap();
                let scope = scope_binding.view().clone();
                assert!(scope.capture().is_inspection());
                assert!(Arc::ptr_eq(
                    &scope,
                    editor.canvas_frame.displayed.as_ref().unwrap().view()
                ));
            });

            harness.read(|editor| {
                assert_eq!(
                    editor.document.accepted().project,
                    project,
                    "inspection EV and navigation do not alter the document"
                )
            });
            harness.read(|editor| {
                assert!(
                    Arc::ptr_eq(
                        editor
                            .document
                            .visit
                            .preview
                            .working
                            .displayed
                            .as_ref()
                            .unwrap(),
                        editor.document.visit.preview.working.regional().unwrap()
                    ),
                    "the completed current view replaces the transformed fallback"
                )
            });
            let held = harness.read(|editor| {
                editor
                    .document
                    .visit
                    .preview
                    .working
                    .displayed
                    .as_ref()
                    .unwrap()
                    .clone()
            });
            for _ in 0..5 {
                harness.step();
            }
            harness.render().unwrap();
            harness.read(|editor| {
                assert!(
                    Arc::ptr_eq(
                        &held,
                        editor
                            .document
                            .visit
                            .preview
                            .working
                            .displayed
                            .as_ref()
                            .unwrap()
                    ),
                    "idle does not replace source detail"
                )
            });
            harness.read(|editor| assert!(!editor.document.visit.preview.working.preparing()));
        }
        wait_for(&mut harness, |e| {
            e.document.visit.preview.working.support_ready()
        });
        harness.render().unwrap();
        harness.read(|editor| {
            let current = editor.document.visit.preview.working.regional().unwrap();
            assert_ne!(current.frame(), retained.frame());
            assert!(
                current.matches_camera(
                    &editor
                        .document
                        .visit
                        .source
                        .ready
                        .as_ref()
                        .unwrap()
                        .developed
                )
            );
        });
        harness.read(|editor| {
            assert!(Arc::ptr_eq(
                editor
                    .document
                    .visit
                    .preview
                    .working
                    .displayed
                    .as_ref()
                    .unwrap(),
                editor.document.visit.preview.working.regional().unwrap()
            ))
        });
    });
}
