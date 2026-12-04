use super::*;
use crate::{
    application::test_support::{TestApplication, with_application},
    editor::crop_editor::tests::request_auto_crop,
    project::SourceAnalysis,
    scan_regions::{Areas, PictureGeometry},
    spatial_metadata::{Boundary, CommonSize, Metadata, Region, SourceRegions},
};

// Domain fixtures supply static proposals; composed tests exercise discovery and input.
fn apply(editor: &mut Editor) {
    editor.finish_auto_crop(true);
}

fn suggest_photo_crop(app: &mut TestApplication<'_, Editor>) {
    app.enter(|editor, cx| {
        request_auto_crop(editor.document.visit.current_source.unwrap(), editor, cx);
        assert!(editor.document.crop_auto_crop_pending());
    });
    app.run_until(Duration::from_secs(5), |editor| {
        !editor.document.crop_auto_crop_pending()
    });
}

fn measured_areas() -> Areas {
    Areas {
        picture_geometry: Some(PictureGeometry {
            size: [768, 512],
            angle: 0.75,
            sides: [Some(80.), Some(680.), Some(60.), Some(450.)],
        }),
        picture_observed: [true; 4],
        opening: Some(
            Coverage::rectangle(Rect {
                x: 12,
                y: 7,
                width: 864,
                height: 576,
            })
            .corners()
            .map(|p| p.0),
        ),
        picture: Some(
            Coverage::rectangle(Rect {
                x: 100,
                y: 80,
                width: 650,
                height: 450,
            })
            .corners()
            .map(|p| p.0),
        ),
        ..Default::default()
    }
}

fn prepared_crop(editor: &Editor, source: SourceId) -> Crop {
    editor
        .document
        .spatial
        .ready()
        .groups
        .iter()
        .flat_map(|group| &group.sources)
        .find(|row| row.input.source == source)
        .unwrap()
        .picture_crop()
        .unwrap()
}

fn default_crop(active: Rect, proposal: Crop) -> Crop {
    framing::inward_margin(proposal, active, framing::DEFAULT_MARGIN_PERCENT).unwrap()
}

fn declared_regions(document: &Document) -> Metadata {
    let geometry = PictureGeometry {
        size: [768, 512],
        angle: 0.75,
        sides: [Some(100.), Some(660.), Some(80.), Some(430.)],
    };
    declared_picture_regions(document, &geometry)
}

pub(super) fn hold_preparation(
    editor: &mut Editor,
) -> (
    futures_channel::oneshot::Sender<Result<Option<Metadata>, String>>,
    Metadata,
) {
    let metadata = declared_regions(&editor.document);
    editor.document.spatial = Default::default();
    let (reply, receive) = futures_channel::oneshot::channel();
    editor.document.spatial_reply = Some(receive);
    (reply, metadata)
}

fn publish_regions(editor: &mut Editor, metadata: Metadata) {
    let inputs = editor.document.spatial_inputs();
    let request = editor.document.spatial.begin().unwrap();
    assert!(
        editor
            .document
            .spatial
            .publish(request, metadata, &editor.document.state.project, &inputs)
            .unwrap()
    );
}

fn edit_regions(editor: &mut Editor, edit: impl FnOnce(&mut Vec<SourceRegions>)) {
    let mut metadata = (*editor.document.spatial.ready()).clone();
    let group = &mut metadata.groups[0];
    edit(&mut group.sources);
    group.common_size = CommonSize::fit(&group.sources);
    publish_regions(editor, metadata);
}

fn retain_analyze_evidence(editor: &mut Editor) {
    editor.document.state.project.analysis_regions = editor
        .document
        .project
        .source_ids()
        .map(|source| SourceAnalysis {
            source,
            areas: measured_areas(),
        })
        .collect();
}

pub(super) fn fixture() -> (Editor, tempfile::TempDir) {
    let (mut editor, directory) = unprepared_fixture();
    let metadata = declared_regions(&editor.document);
    publish_regions(&mut editor, metadata);

    (editor, directory)
}

pub(super) fn unprepared_fixture() -> (Editor, tempfile::TempDir) {
    let mut editor = crate::editor::tests::fixture();
    crate::editor::tests::add_ready_fixture(&mut editor);
    let directory = tempfile::tempdir().unwrap();
    let id = editor.document.visit.current_source.unwrap();
    let path = directory.path().join("photo-0.ARW");
    std::fs::write(&path, b"metadata-only source fixture").unwrap();
    editor.document.state.project.source_mut(id).unwrap().path = path.clone();
    let ready = editor.document.visit.canvas.ready.as_mut().unwrap();
    ready.path = path.clone();
    ready.record.path = path.clone();
    ready.file = thumbnails::FileKey::new(&path);
    for i in 1..4 {
        let mut s = editor.document.state.project.source(id).unwrap().clone();
        s.id = SourceId(0);
        s.path = directory.path().join(format!("photo-{i}.ARW"));
        s.adjustment_layers.as_mut().unwrap().layers[0]
            .adjustment
            .photo
            .exposure = i as f64 / 10.;
        std::fs::write(&s.path, b"metadata-only source fixture").unwrap();
        editor.document.register(s).unwrap();
    }
    editor.document.capture_source_files().unwrap();

    (editor, directory)
}

fn small() -> Crop {
    Crop::from_region(Rect {
        x: 200,
        y: 150,
        width: 100,
        height: 90,
    })
}

fn preview(editor: &Editor, id: SourceId) -> Option<Crop> {
    editor.auto_crop_preview(id).expect("fixed proposal member")
}

fn browse(editor: &mut Editor, index: usize, cx: &UiContext<'_, Editor>) {
    // Exercise production selection/load state, then deliver compatible metadata without RAW decoding.
    let mut ready = editor.document.visit.canvas.ready.take().unwrap();
    editor.select_roll_photo(index, egui::Modifiers::NONE, cx);
    let id = editor.document.visit.current_source.unwrap();
    let source = editor.document.state.project.source(id).unwrap();
    ready.record = source.clone();
    ready.path = editor.document.source_path(id).unwrap();
    ready.file = thumbnails::FileKey::new(&ready.path);
    ready.area = source.development.active_area.into();
    crate::editor::source::testing::complete(editor, Ok(Box::new(ready)));
}

#[test]
fn batch_crop_closes_local_editing_and_preserves_masks_on_apply_and_cancel() {
    for apply in [false, true] {
        let (mut e, _directory) = fixture();
        e.tab = 1;
        e.document.source = false;
        let id = e.document.visit.current_source.unwrap();
        let mut layers = crate::project::AdjustmentLayers::default();
        let local = layers
            .add(
                "Sky".into(),
                crate::adjustment_layers::AdjustmentLayer {
                    mask: crate::adjustment_layers::AdjustmentLayerCoverage::Linear {
                        start: crate::geometry::SourcePoint([100., 80.]),
                        end: crate::geometry::SourcePoint([650., 450.]),
                    },
                    photo: AdjustmentLayerSettings {
                        exposure: 0.25,
                        ..Default::default()
                    },
                    enabled: true,
                    invert: false,
                    strength: 1.,
                },
            )
            .unwrap();
        e.document
            .state
            .project
            .source_mut(id)
            .unwrap()
            .adjustment_layers = Some(layers.clone());
        e.select_adjustment_layer(adjustment_layers::Target::Layer(local));
        e.begin_linear_mask(Some(local));
        assert!(e.masking());
        let before = e.document.state.project.clone();
        e.begin_auto_crop_review(
            e.document.project.source_ids().collect::<Vec<_>>(),
            "Whole roll",
        );
        assert!(e.auto_crop_valid());
        assert!(!e.masking());
        assert_eq!(
            e.adjustment_layer_target(),
            adjustment_layers::Target::Layer(local)
        );
        assert_eq!(e.document.state.project, before);

        // Starting a gradient replaces the batch without accepting either draft.
        e.reveal_adjustment_layers();
        assert!(!e.masking());
        e.begin_linear_mask(None);
        e.begin_radial_mask(None);
        assert_eq!(
            e.adjustment_layer_target(),
            adjustment_layers::Target::Layer(local)
        );
        assert!(e.creating_mask());
        assert!(!e.document.auto_crop.reviewing());
        assert!(!e.dialogs.is_open());
        assert_eq!(e.document.state.project, before);
        e.begin_auto_crop_review(
            e.document.project.source_ids().collect::<Vec<_>>(),
            "Whole roll",
        );

        if apply {
            e.finish_auto_crop(true);
        } else {
            e.finish_auto_crop(false);
        }
        assert!(!e.document.auto_crop.reviewing(), "{}", e.status);
        assert_eq!(
            e.document
                .state
                .project
                .source(id)
                .unwrap()
                .adjustment_layers,
            Some(layers)
        );
        let mut expected = before;
        if apply {
            for source in &mut expected.sources {
                source.crop = Some(default_crop(
                    source.development.active_area.into(),
                    prepared_crop(&e, source.id),
                ));
            }
        }
        assert_eq!(e.document.state.project, expected);
    }
}

#[test]
fn partial_proposals_keep_source_reasons_without_warning_about_uncaptured_photos() {
    let (e, _directory) = fixture();
    crate::application::test_support::with_application(e, |app| {
        app.enter(|e, cx| {
            let ids = e.document.state.project.source_ids().collect::<Vec<_>>();
            e.select_roll_photo(1, egui::Modifiers::COMMAND, cx);
            e.select_roll_photo(2, egui::Modifiers::COMMAND, cx);
            edit_regions(e, |rows| {
                rows[2].picture = None;
                rows.retain(|row| row.input.source != ids[1]);
            });
            let before = e.document.state.project.clone();
            e.begin_auto_crop_review(
                e.document
                    .project
                    .source_ids()
                    .filter(|id| e.document.roll_selection.contains(*id))
                    .collect(),
                "Entry selection",
            );
            assert!(e.auto_crop_valid());
            assert!(e.auto_crop_problem(ids[0]).is_none());
            assert!(
                e.auto_crop_problem(ids[1])
                    .unwrap()
                    .contains("no prepared picture regions")
            );
            assert!(
                e.auto_crop_problem(ids[2])
                    .unwrap()
                    .contains("picture region is unavailable")
            );
            assert!(
                e.auto_crop_problem(ids[3]).is_none(),
                "not captured is not a failed proposal"
            );
            browse(e, 1, cx);
            let reason = e.auto_crop_problem(ids[1]).unwrap().to_owned();
            e.select_active_photo_only();
            e.adjust_auto_crop_margin(2.);
            assert_eq!(e.auto_crop_problem(ids[1]), Some(reason));
            assert!(e.auto_crop_problem(ids[3]).is_none());
            assert_eq!(e.document.state.project, before);
            e.finish_auto_crop(false);
            assert!(ids.iter().all(|&id| e.auto_crop_problem(id).is_none()));
            assert_eq!(e.document.state.project, before);
        });
    });
}

#[test]
fn all_failed_attempts_stay_selected_with_reasons_but_cannot_apply_or_edit_crops() {
    let (mut e, _directory) = fixture();
    edit_regions(&mut e, |rows| {
        for row in rows {
            row.picture = None;
        }
    });
    let before = e.document.state.project.clone();
    let serialized = serde_json::to_string(&before).unwrap();
    e.begin_auto_crop_review(
        e.document.project.source_ids().collect::<Vec<_>>(),
        "Whole roll",
    );
    assert!(e.document.auto_crop.reviewing() && e.auto_crop_context());
    assert!(!e.auto_crop_valid());
    assert!(
        !e.current_tool()
            .unwrap()
            .presentation()
            .actions
            .primary()
            .unwrap()
            .enabled
    );
    for id in before.source_ids() {
        assert!(
            e.auto_crop_problem(id)
                .unwrap()
                .contains("No crop proposal")
        );
    }
    e.adjust_auto_crop_margin(2.);
    apply(&mut e);
    assert!(e.document.auto_crop.reviewing());
    assert_eq!(
        serde_json::to_string(&e.document.state.project).unwrap(),
        serialized
    );
    assert!(!e.analysis_preparing() && !e.analysis_fitting());
    e.finish_auto_crop(false);
    assert!(!e.document.auto_crop.reviewing());
    assert_eq!(e.document.state.project, before);
}

#[test]
fn applying_prepared_crops_preserves_saved_analyze_support() {
    let (mut editor, directory) = fixture();
    retain_analyze_evidence(&mut editor);
    let prior = [1000, 1000, 64, 64];
    editor.document.state.project.analysis_area = Some(prior);
    let mut expected = editor.document.state.project.clone();
    let ids = expected.source_ids().collect::<Vec<_>>();
    editor.begin_auto_crop_review(ids.clone(), "Whole roll");
    for id in ids {
        let crop = preview(&editor, id).expect("measured proposal");
        let source = expected.source_mut(id).unwrap();
        crop.region(source.development.active_area.into()).unwrap();
        source.crop = Some(crop);
    }
    apply(&mut editor);
    assert_eq!(editor.document.state.project, expected, "{}", editor.status);
    assert_eq!(editor.document.state.project.analysis_area, Some(prior));
    let saved = editor
        .document
        .capture()
        .save(
            &directory.path().join("measured-crops.antitone"),
            crate::project::Save::New,
        )
        .unwrap();
    assert_eq!(
        Document::open(saved.path.as_deref().unwrap())
            .unwrap()
            .project,
        expected
    );
}

#[test]
fn scopes_capture_drafts_and_apply_only_their_fixed_successful_sources() {
    let (e, _directory) = fixture();
    with_application(e, |app| {
        let (mut expected, active) = app.update(|e| {
            *e.photo_crop_mut() = Some(small());
            e.begin_crop();
            (
                e.document.state.project.clone(),
                e.document.visit.canvas.ready.as_ref().unwrap().area,
            )
        });
        let ids = expected.source_ids().collect::<Vec<_>>();
        let nominal = app.read(|e| prepared_crop(e, ids[0]));
        let proposed = default_crop(active, nominal);
        assert!(proposed.angle.abs() > 0.);
        suggest_photo_crop(app);
        app.enter(|e, cx| {
            assert_eq!(e.document.state.project, expected);
            assert_eq!(e.photo_crop(), Some(small()));
            assert_eq!(e.document.crop_edit().unwrap().draft, proposed);
            assert!(!e.document.auto_crop.reviewing());
            e.hosted_action(tool::Action::Primary);
            expected.source_mut(ids[0]).unwrap().crop = Some(proposed);
            assert_eq!(e.document.state.project, expected);
            assert_eq!(e.photo_crop(), Some(proposed));
            assert!(!e.document.auto_crop.reviewing());
            e.select_roll_photo(2, egui::Modifiers::COMMAND, cx);
            e.begin_auto_crop_review(
                e.document
                    .project
                    .source_ids()
                    .filter(|id| e.document.roll_selection.contains(*id))
                    .collect(),
                "Entry selection",
            );
            e.select_roll_photo(3, egui::Modifiers::COMMAND, cx);
            e.adjust_auto_crop_margin(1.25);
            let margin = framing::inward_margin(nominal, active, 1.25).unwrap();
            assert_eq!(e.document.state.project, expected);
            assert!(e.auto_crop_preview(ids[1]).is_none() && e.auto_crop_preview(ids[3]).is_none());
            apply(e);
            for &id in &[ids[0], ids[2]] {
                expected.source_mut(id).unwrap().crop = Some(margin);
            }
            assert_eq!(e.document.state.project, expected);
            e.begin_auto_crop_review(
                e.document.project.source_ids().collect::<Vec<_>>(),
                "Whole roll",
            );
            assert!(ids.iter().all(|&id| e.auto_crop_preview(id).is_some()));
            assert_eq!(e.document.state.project, expected);
            apply(e);
            for id in ids {
                expected.source_mut(id).unwrap().crop = Some(margin);
            }
            assert_eq!(e.document.state.project, expected);
            assert_eq!(
                e.document.visit.current_source,
                Some(expected.sources[0].id)
            );
            assert!(
                !e.analysis_preparing()
                    && !e.analysis_fitting()
                    && !e.document.visit.source.pending()
                    && e.document.visit.canvas.original.task.is_none(),
                "no hidden Analyze, RAW reload or grading work"
            );
        });
    });
}

#[test]
fn batch_skips_missing_and_unresolved_regions_even_with_saved_analyze_evidence() {
    let (mut e, _directory) = fixture();
    retain_analyze_evidence(&mut e);
    let ids = e.document.state.project.source_ids().collect::<Vec<_>>();
    let active = e.document.visit.canvas.ready.as_ref().unwrap().area;
    assert!(e.document.project.analysis_regions.iter().all(|evidence| {
        framing::propose(active, &evidence.areas).is_ok_and(|proposal| proposal != small())
    }));
    for &id in &ids {
        e.document.state.project.source_mut(id).unwrap().crop = Some(small());
    }
    *e.photo_crop_mut() = Some(small());
    edit_regions(&mut e, |rows| {
        rows[1].picture = None;
        rows[2].picture.as_mut().unwrap().boundaries[0] = Boundary::Unknown;
        rows.retain(|row| row.input.source != ids[3]);
    });
    let before = e.document.state.project.clone();
    e.begin_auto_crop_review(
        e.document.project.source_ids().collect::<Vec<_>>(),
        "Whole roll",
    );
    assert!(e.status.contains("1 proposed, 3 skipped"), "{}", e.status);
    assert_eq!(e.document.state.project, before);
    assert!(ids[1..].iter().all(|&id| e.auto_crop_preview(id).is_none()));
    let draft = preview(&e, ids[0]);
    apply(&mut e);
    let mut expected = before;
    expected.source_mut(ids[0]).unwrap().crop = draft;
    assert_eq!(e.document.state.project, expected);
    assert!(!e.document.auto_crop.reviewing(), "{}", e.status);
}

#[test]
fn margin_uses_originals_and_target_identity_across_browsing_and_reselection() {
    let (e, _directory) = fixture();
    crate::application::test_support::with_application(e, |app| {
        app.enter(|e, cx| {
            let ids = e.document.state.project.source_ids().collect::<Vec<_>>();
            e.document.source = true;
            e.select_roll_photo(2, egui::Modifiers::COMMAND, cx);
            let before = e.document.state.project.clone();
            e.begin_auto_crop_review(
                e.document
                    .project
                    .source_ids()
                    .filter(|id| e.document.roll_selection.contains(*id))
                    .collect(),
                "Entry selection",
            );
            let proposals = e
                .document
                .auto_crop
                .snapshot()
                .unwrap()
                .entries
                .iter()
                .map(|r| r.proposal)
                .collect::<Vec<_>>();
            browse(e, 1, cx);
            assert!(!e.document.source && e.auto_crop_context());
            assert!(e.auto_crop_preview(ids[1]).is_none());
            e.select_active_photo_only();
            let viewport = e.document.visit.canvas.viewport;
            for percent in [2., 1.25, 0., 5., 0.] {
                e.adjust_auto_crop_margin(percent);
                assert_eq!(e.auto_crop_margin, percent);
                assert_eq!(e.document.state.project, before);
                assert_eq!(e.document.visit.canvas.viewport, viewport);
                for (&id, &original) in [ids[0], ids[2]].iter().zip(&proposals) {
                    let active = e
                        .document
                        .project
                        .source(id)
                        .unwrap()
                        .development
                        .active_area
                        .into();
                    assert_eq!(
                        preview(e, id),
                        Some(framing::inward_margin(original, active, percent).unwrap())
                    );
                }
                assert!(
                    e.auto_crop_preview(ids[1]).is_none() && e.auto_crop_preview(ids[3]).is_none()
                );
            }
            assert!(
                e.document
                    .auto_crop
                    .snapshot()
                    .unwrap()
                    .entries
                    .iter()
                    .map(|r| r.proposal)
                    .eq(proposals)
            );
            e.finish_auto_crop(false);
            assert_eq!(e.document.visit.current_source, Some(ids[1]));
            assert_eq!(e.document.state.project, before);
            assert!(!e.document.source);
            assert_eq!(
                e.auto_crop_margin, 0.,
                "transient preference is reused, not persisted crop data"
            );
        });
    });
}

#[test]
fn cancel_restores_entry_view_and_never_installs_preview_crops() {
    let (mut e, _directory) = fixture();
    *e.photo_crop_mut() = Some(small());
    e.document.visit.canvas.viewport.zoom = Some(1.5);
    let viewport = e.document.visit.canvas.viewport;
    let before = e.document.state.project.clone();
    let serialized = serde_json::to_string(&before).unwrap();
    e.begin_auto_crop_review(
        e.document.project.source_ids().collect::<Vec<_>>(),
        "Whole roll",
    );
    e.adjust_auto_crop_margin(3.5);
    assert_eq!(
        serde_json::to_string(&e.document.state.project).unwrap(),
        serialized
    );
    assert_eq!(e.photo_crop(), Some(small()));
    assert_ne!(preview(&e, before.sources[0].id), e.photo_crop());
    let composition = Composition::with_crop(
        e.document.visit.canvas.ready.as_ref().unwrap().area,
        e.document.project.orientation,
        e.photo_orientation(),
        e.photo_crop(),
    )
    .unwrap();
    assert_eq!(
        composition.crop(),
        small(),
        "accepted output authority is unchanged"
    );
    e.finish_auto_crop(false);
    assert_eq!(e.document.state.project, before);
    assert_eq!(e.photo_crop(), Some(small()));
    assert_eq!(e.document.visit.canvas.viewport, viewport);
    assert!(!e.document.auto_crop.reviewing() && !e.auto_crop_context());
}

#[test]
fn stale_evidence_authored_crops_membership_and_document_cannot_be_promoted() {
    for case in 0..7 {
        let (mut e, directory) = fixture();
        let ids = e.document.state.project.source_ids().collect::<Vec<_>>();
        e.begin_auto_crop_review(
            e.document.project.source_ids().collect::<Vec<_>>(),
            "Whole roll",
        );
        match case {
            0 => edit_regions(&mut e, |rows| rows[1].picture = None),
            // A new publication also retires the draft when it has equal geometry.
            1 => edit_regions(&mut e, |_| {}),
            2 => {
                e.document
                    .state
                    .project
                    .source_mut(ids[1])
                    .unwrap()
                    .development
                    .active_area[2] -= 1
            }
            3 => e.document.state.project.source_mut(ids[1]).unwrap().crop = Some(small()),
            4 => e
                .document
                .state
                .project
                .remove_from_filmstrip(ids[1])
                .unwrap(),
            5 => {
                let replacement = directory.path().join("replacement.ARW");
                std::fs::write(&replacement, b"metadata-only source fixture").unwrap();
                e.document.state.project.source_mut(ids[1]).unwrap().path = replacement;
            }
            6 => *e.document = document::Document::default(),
            _ => unreachable!(),
        }
        let before = e.document.state.project.clone();
        e.adjust_auto_crop_margin(3.);
        apply(&mut e);
        assert_eq!(e.document.state.project, before, "case {case}");
        assert!(
            e.document.auto_crop.reviewing(),
            "case {case}: {}",
            e.status
        );
        assert!(
            e.status.contains("not applied"),
            "case {case}: {}",
            e.status
        );
        e.finish_auto_crop(false);
        assert_eq!(e.document.state.project, before);
    }
}

#[test]
fn development_change_and_invalid_margins_do_not_mutate_the_draft_or_document() {
    let (mut e, _directory) = fixture();
    e.begin_auto_crop_review(
        e.document.project.source_ids().collect::<Vec<_>>(),
        "Whole roll",
    );
    let before = e.document.state.project.clone();
    let id = before.sources[0].id;
    let draft = preview(&e, id);
    for percent in [f64::NAN, -0.1, 5.01] {
        e.adjust_auto_crop_margin(percent);
        assert_eq!(preview(&e, id), draft);
        assert_eq!(e.auto_crop_margin, framing::DEFAULT_MARGIN_PERCENT);
        assert_eq!(e.document.state.project, before);
    }
    e.document
        .state
        .project
        .development_mut()
        .unwrap()
        .white_balance[0] = 2.;
    let changed = e.document.state.project.clone();
    e.adjust_auto_crop_margin(2.);
    apply(&mut e);
    assert_eq!(e.document.state.project, changed);
    assert!(e.document.auto_crop.reviewing());
    e.finish_auto_crop(false);
    assert_eq!(e.document.state.project, changed);
}

#[test]
fn a_whole_source_proposal_is_an_explicit_draft_reset_not_an_absent_override() {
    let (mut e, _directory) = fixture();
    let id = e.document.visit.current_source.unwrap();
    let active = e.document.visit.canvas.ready.as_ref().unwrap().area;
    edit_regions(&mut e, |rows| {
        let geometry = PictureGeometry {
            size: [768, 512],
            angle: 0.,
            sides: [Some(0.), Some(768.), Some(0.), Some(512.)],
        };
        rows[0].picture = Some(Region::from_picture(&geometry, active, [true; 4]).unwrap());
    });
    *e.photo_crop_mut() = Some(small());
    e.auto_crop_margin = 0.;
    let before = e.document.state.project.clone();
    e.select_active_photo_only();
    e.begin_auto_crop_review(
        e.document
            .project
            .source_ids()
            .filter(|id| e.document.roll_selection.contains(*id))
            .collect(),
        "Entry selection",
    );
    assert_eq!(e.auto_crop_preview(id), Some(None));
    assert_eq!(e.auto_crop_preview(id).unwrap_or(e.photo_crop()), None);
    assert_eq!(e.document.state.project, before);
    apply(&mut e);
    assert_eq!(e.photo_crop(), None);
    assert_eq!(e.document.state.project.source(id).unwrap().crop, None);
}

#[test]
fn cancelling_new_preserves_batch_proposals_and_discarding_retires_them_without_applying() {
    let (editor, _directory) = fixture();
    crate::application::test_support::with_application(editor, |app| {
        let (before, review) = app.enter(|editor, _| {
            editor.begin_auto_crop_review(
                editor.document.project.source_ids().collect::<Vec<_>>(),
                "Whole roll",
            );
            editor.adjust_auto_crop_margin(4.);
            assert!(!editor.editing());
            let state = editor.document.auto_crop.current().unwrap();
            (editor.document.state.project.clone(), Rc::downgrade(&state))
        });
        app.enter(|editor, cx| editor.file_action(FileAction::New, cx));
        app.run_until(Duration::from_secs(5), |editor| editor.dialogs.is_open());
        assert!(review.upgrade().is_some());
        app.update(|editor| editor.dialogs.answer_for_test("Cancel"));
        app.run_until(Duration::from_secs(5), |editor| {
            !editor.document.files.pending()
        });
        app.read(|editor| {
            assert!(editor.document.auto_crop.reviewing());
            assert_eq!(editor.document.state.project, before);
        });
        app.enter(|editor, cx| editor.file_action(FileAction::New, cx));
        app.run_until(Duration::from_secs(5), |editor| editor.dialogs.is_open());
        app.update(|editor| editor.dialogs.answer_for_test("Discard changes"));
        app.run_until(Duration::from_secs(5), |editor| {
            !editor.document.files.pending()
        });
        assert!(review.upgrade().is_none());
        app.read(|editor| {
            assert!(!editor.has_hosted_tool());
            assert!(editor.document.project.sources.is_empty());
            assert_eq!(editor.history_label(history::Direction::Undo), None);
        });
    });
}

#[test]
fn batch_review_allows_import_and_removal_without_applying_or_ending_its_proposals() {
    let (e, _directory) = fixture();
    crate::application::test_support::with_application(e, |app| {
        app.enter(|e, cx| {
            let before = e.document.state.project.clone();
            e.begin_auto_crop_review(
                e.document.project.source_ids().collect::<Vec<_>>(),
                "Whole roll",
            );
            assert!(
                e.application_menu_state()
                    .enabled(crate::platform::menu::Action::AddScans)
            );
            e.request_removal(cx);
            assert!(e.dialogs.is_open());
            e.dialogs.answer_for_test("Cancel");
            assert!(
                e.document.crop_edit().is_none()
                    && e.test_pick().is_none()
                    && e.document.flat_edit().is_none()
                    && !e.dusting()
                    && !e.dialogs.is_open()
            );
            assert!(e.document.auto_crop.reviewing());
            assert!(e.document.export.operation.is_none());
            assert_eq!(e.document.state.project, before);
            assert!(
                !e.analysis_preparing()
                    && !e.analysis_fitting()
                    && e.document.export.operation.is_none()
            );
            e.new_project();
            assert!(!e.document.auto_crop.reviewing());
            assert!(e.document.state.project.sources.is_empty());
            assert!(!e.interaction_blocked());
        });
    });
}

#[test]
fn confirmed_removal_preserves_the_batch_owner_but_its_old_targets_cannot_be_applied() {
    let (mut editor, _directory) = fixture();
    let removed = editor.document.visit.current_source.unwrap();
    editor.begin_auto_crop_review(
        editor.document.project.source_ids().collect::<Vec<_>>(),
        "Whole roll",
    );
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_removal(cx));
        app.update(|editor| editor.dialogs.answer_for_test("Remove photos"));
        app.run_until(Duration::from_secs(5), |editor| {
            editor.document.project.source(removed).is_err()
        });
        let after = app.read(|editor| {
            assert!(editor.document.auto_crop.reviewing());
            assert!(!editor.auto_crop_valid());
            editor.document.state.project.clone()
        });
        app.update(|editor| editor.finish_auto_crop(true));
        app.read(|editor| {
            assert!(editor.document.auto_crop.reviewing());
            assert_eq!(editor.document.state.project, after);
            assert_eq!(
                editor.history_label(history::Direction::Undo),
                Some("Remove photos")
            );
            assert!(editor.status.contains("not applied"), "{}", editor.status);
        });
    });
}

#[test]
fn photo_initialization_stays_in_manual_crop_and_keeps_its_cancel_baseline() {
    let (mut e, _directory) = fixture();
    *e.photo_crop_mut() = Some(small());
    e.document.visit.canvas.viewport.zoom = Some(1.5);
    let viewport = e.document.visit.canvas.viewport;
    let before = e.document.state.project.clone();
    let active = e.document.visit.canvas.ready.as_ref().unwrap().area;
    let expected = default_crop(active, prepared_crop(&e, before.sources[0].id));
    e.begin_crop();
    e.document.crop_edit_mut().unwrap().draft = Crop::from_region(active);
    with_application(e, |app| {
        suggest_photo_crop(app);
        app.update(|e| {
            assert!(!e.document.auto_crop.reviewing());
            assert_eq!(e.document.crop_edit().unwrap().draft, expected);
            assert_eq!(e.photo_crop(), Some(small()));
            assert_eq!(e.document.state.project, before);
            e.hosted_action(tool::Action::Dismiss);
            assert_eq!(e.document.visit.canvas.viewport, viewport);
            assert_eq!(e.document.state.project, before);
            e.begin_crop();
        });
        suggest_photo_crop(app);
        app.update(|e| {
            e.hosted_action(tool::Action::Primary);
            let mut accepted = before;
            accepted
                .source_mut(e.document.visit.current_source.unwrap())
                .unwrap()
                .crop = Some(expected);
            assert_eq!(e.document.state.project, accepted);
            assert!(!e.analysis_preparing() && !e.analysis_fitting());
        });
    });
}

#[test]
fn unavailable_photo_proposal_does_not_replace_a_manual_draft() {
    let (mut e, directory) = fixture();
    e.begin_crop();
    e.document.crop_edit_mut().unwrap().draft = small();
    let before = e.document.state.project.clone();
    let viewport = e.document.visit.canvas.viewport;
    e.document
        .visit
        .canvas
        .ready
        .as_mut()
        .unwrap()
        .record
        .development
        .camera_model
        .push_str(" incompatible");
    with_application(e, |app| {
        suggest_photo_crop(app);
        app.update(|e| {
            let photo = e.document.visit.current_source.unwrap();
            assert_eq!(e.document.crop_edit().unwrap().draft, small());
            assert!(!e.document.auto_crop.reviewing());
            assert_eq!(e.document.state.project, before);
            assert_eq!(e.document.visit.canvas.viewport, viewport);
            assert!(e.status.contains("Crop unchanged"));
            assert!(
                e.source_tool_warning(photo)
                    .unwrap()
                    .contains("Automatic crop unavailable")
            );

            let path = directory.path().join("photo-0.ARW");
            let file = e.document.file_key(&path);
            let development = e
                .document
                .project
                .source(photo)
                .unwrap()
                .development
                .clone();
            let ready = e.document.visit.canvas.ready.as_mut().unwrap();
            ready.record.development = development;
            ready.file = file;
        });
        suggest_photo_crop(app);
        app.update(|e| {
            let photo = e.document.visit.current_source.unwrap();
            assert_ne!(e.document.crop_edit().unwrap().draft, small());
            assert!(
                e.source_tool_warning(photo).is_none(),
                "successful retry retires the cue"
            );
            e.hosted_action(tool::Action::Dismiss);
            assert!(e.source_tool_warning(photo).is_none());
        });
    });
}

#[test]
fn photo_keeps_its_manual_draft_when_preparation_cannot_offer_a_crop() {
    for missing in [true, false] {
        let (mut e, _directory) = unprepared_fixture();
        retain_analyze_evidence(&mut e);
        let active = e.document.visit.canvas.ready.as_ref().unwrap().area;
        let saved = &e.document.project.analysis_regions[0].areas;
        assert_ne!(framing::propose(active, saved).unwrap(), small());
        let before = e.document.state.project.clone();
        let mut metadata = declared_regions(&e.document);
        let group = &mut metadata.groups[0];
        if missing {
            group.sources.remove(0);
            group.common_size = CommonSize::fit(&group.sources);
        } else {
            group.sources[0].picture = None;
        }
        e.begin_crop();
        e.document.crop_edit_mut().unwrap().draft = small();

        with_application(e, |app| {
            let reply = app.enter(|e, cx| {
                let (reply, receive) = futures_channel::oneshot::channel();
                e.document.spatial_reply = Some(receive);
                request_auto_crop(before.sources[0].id, e, cx);
                assert!(e.document.crop_auto_crop_pending());
                reply
            });
            reply.send(Ok(Some(metadata))).unwrap();
            app.run_until(Duration::from_secs(5), |e| {
                !e.document.crop_auto_crop_pending()
            });
            app.read(|e| {
                let reason = if missing {
                    "no prepared picture regions"
                } else {
                    "picture region is unavailable"
                };
                assert!(e.status.contains(reason), "{}", e.status);
                assert_eq!(e.document.crop_edit().unwrap().draft, small());
                assert_eq!(e.document.state.project, before);
            });
        });
    }
}

#[test]
fn batch_entry_respects_working_modals_and_pending_decisions() {
    for case in [0, 5] {
        let (mut e, _directory) = fixture();
        let before = e.document.state.project.clone();
        match case {
            0 => e.set_test_busy(true),
            5 => e.block_with_decision(),
            _ => unreachable!(),
        }
        e.begin_auto_crop_review(
            e.document.project.source_ids().collect::<Vec<_>>(),
            "Whole roll",
        );
        assert!(!e.document.auto_crop.reviewing(), "case {case}");
        assert_eq!(e.document.state.project, before);
    }
}
