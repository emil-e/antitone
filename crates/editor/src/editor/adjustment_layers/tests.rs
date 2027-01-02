use super::{
    Target,
    list::{DropPosition, OrderKey},
};
use crate::{
    adjustment_layers::{AdjustmentLayer, AdjustmentLayerCoverage},
    application::UiContext,
    editor::{Editor, PickerCase, history, processing, ui},
    grade::GradeSettings,
    image_recipe::ImageRecipe,
    processing::FilmBaseline,
    project::{AdjustmentLayerId, AdjustmentLayers, PhotoId},
    viewport::Viewport,
};

impl Editor {
    pub(in crate::editor) fn photo_control(
        &mut self,
        response: ui::ControlResponse,
        write: impl FnOnce(&mut AdjustmentLayer),
    ) {
        let selected = self
            .document
            .viewer
            .visit
            .panel
            .layers
            .selected()
            .expect("selected layer");
        let pass = self.test_pass();
        selected.edit(&pass, response, write);
    }

    pub(in crate::editor) fn selected_adjustment_layer_settings(&self) -> Option<GradeSettings> {
        let Target::Layer(id) = self.adjustment_layer_target() else {
            return None;
        };
        self.document
            .accepted()
            .project
            .photo(self.document.view().id()?)
            .ok()?
            .adjustment_layers
            .as_ref()?
            .get(id)
            .map(|record| record.adjustment.grade)
    }

    pub(in crate::editor) fn adjustment_layer_target(&self) -> Target {
        self.document.viewer.visit.panel.layers.target()
    }

    pub(in crate::editor) fn select_adjustment_layer(&mut self, target: Target) {
        self.document.viewer.visit.panel.layers.select(target);
    }

    pub(in crate::editor) fn reveal_adjustment_layers(&mut self) {
        self.inspector_tab = ui::InspectorTab::Photo;
        self.document
            .viewer
            .visit
            .panel
            .layers
            .stack
            .reveal
            .set(true);
    }

    pub(super) fn begin_layer_mask(
        &mut self,
        kind: super::mask::Kind,
        id: Option<AdjustmentLayerId>,
    ) {
        if self.tool_start_available() {
            self.document
                .viewer
                .visit
                .panel
                .layers
                .begin_mask(kind, id, &self.status.handle());
        }
    }

    pub(in crate::editor) fn edit_adjustment_layers(
        &mut self,
        edit: impl FnOnce(&mut AdjustmentLayers) -> Result<(), crate::Error>,
    ) -> Result<(), crate::Error> {
        self.edit_adjustment_layers_named("Adjustment layers", edit)
    }

    pub(in crate::editor) fn edit_adjustment_layers_named(
        &mut self,
        label: &'static str,
        edit: impl FnOnce(&mut AdjustmentLayers) -> Result<(), crate::Error>,
    ) -> Result<(), crate::Error> {
        self.document
            .viewer
            .visit
            .panel
            .layers
            .stack
            .edit(label, edit)
    }

    fn layer_list_active(&self) -> bool {
        self.document
            .viewer
            .visit
            .panel
            .layers
            .list_available(&self.workspace_input)
    }

    pub(in crate::editor) fn select_layer_from_list(&mut self, target: Target) {
        if self.layer_list_active() {
            self.document.viewer.visit.panel.layers.select(target);
        }
    }

    fn set_layer_enabled(&mut self, id: AdjustmentLayerId, enabled: bool) {
        if self.layer_list_active() {
            self.document.viewer.visit.panel.layers.set_layer_enabled(
                id,
                enabled,
                &self.status.handle(),
            );
        }
    }

    fn delete_layer(&mut self, id: AdjustmentLayerId, cx: &UiContext<'_, Self>) {
        if self.layer_list_active() {
            let context = self.context(cx);
            self.document
                .viewer
                .visit
                .panel
                .layers
                .delete_layer(id, &context);
        }
    }
}

fn apply_drop(editor: &mut Editor, key: OrderKey, position: DropPosition) {
    if editor.layer_list_active() {
        editor.document.viewer.visit.panel.layers.apply_drop(
            key,
            position,
            &editor.status.handle(),
        );
    } else {
        editor.document.viewer.visit.panel.layers.reorder.0 = None;
    }
}

fn reinterpret_fixture(editor: &mut Editor) {
    let ready = editor.document.view().take_loaded();
    editor.reinterpret_photo();
    if let Some(ready) = ready {
        crate::editor::source::testing::complete(editor, Ok(ready));
    }
}

fn begin_reorder(editor: &mut Editor, id: AdjustmentLayerId) -> OrderKey {
    let key = OrderKey(id);
    editor.document.viewer.visit.panel.layers.reorder.0 = Some(key);
    key
}

fn reorder_layer(editor: &mut Editor, id: AdjustmentLayerId, position: DropPosition) {
    let key = begin_reorder(editor, id);
    apply_drop(editor, key, position);
}

#[test]
fn film_seed_routing_uses_source_identity_not_visit_identity() {
    pollster::block_on(async {
        let (mut editor, _, _) = processing::tests::fixture().await;
        editor.document.fixture().project.rendering.grain.enabled = true;
        let seed = |recipe: &ImageRecipe| {
            assert!(recipe.grain.enabled && recipe.grain.amount > 0.);
            recipe.grain_seed
        };
        let source = editor.document.view().id().unwrap();
        let first = editor.prepared_positive_recipe().unwrap();
        assert_eq!(seed(&first), source.0);
        reinterpret_fixture(&mut editor);
        let reacquired = editor.prepared_positive_recipe().unwrap();
        assert_eq!(seed(&first), seed(&reacquired));
        let mut other = editor
            .document
            .accepted()
            .project
            .photo(source)
            .unwrap()
            .clone();
        other.id = PhotoId(0);
        other.source = crate::project::Source::capture("another-film-seed.ARW".into());
        let development = editor
            .document
            .view()
            .loaded()
            .unwrap()
            .key()
            .capture_info()
            .unwrap()
            .clone();
        let other = editor
            .document
            .fixture()
            .register_resolved(other, development)
            .unwrap();
        editor.document.viewer.reset(Some(other));
        let changed = editor.prepared_positive_recipe().unwrap();
        assert_eq!(seed(&changed), other.0);
        assert_ne!(seed(&first), seed(&changed));
    });
}

fn next_layer_id(editor: &Editor) -> u64 {
    let document = editor.document.accepted();
    let source = document
        .project
        .photo(editor.document.view().id().unwrap())
        .unwrap();
    document.ids.next_layer(source)
}

fn ids(editor: &Editor) -> Vec<AdjustmentLayerId> {
    editor
        .document
        .accepted()
        .project
        .photo(editor.document.view().id().unwrap())
        .unwrap()
        .adjustment_layers
        .as_ref()
        .unwrap()
        .records()
        .iter()
        .map(|record| record.id)
        .collect()
}

#[test]
fn list_actions_keep_identity_and_reject_candidates_without_mutating_accepted_resources() {
    pollster::block_on(async {
        let (mut editor, _, _) = processing::tests::fixture().await;
        let id = editor.document.view().id().unwrap();
        let order = ids(&editor);
        editor.reveal_adjustment_layers();
        editor.select_layer_from_list(Target::Layer(order[0]));
        assert_eq!(editor.adjustment_layer_target(), Target::Layer(order[0]));
        let accepted = editor.prepared_positive_recipe().unwrap();
        let demand = editor.document.view().revision();
        editor.document.viewer.visit.panel.layers.rename_layer(
            order[0],
            "Sky".into(),
            &editor.status.handle(),
        );
        assert!(
            editor.document.view().revision() == demand,
            "metadata must not change the preview revision"
        );
        let renamed = editor.prepared_positive_recipe().unwrap();
        assert_eq!(accepted.clone(), renamed.clone());
        reorder_layer(&mut editor, order[0], DropPosition::Above(order[1]));
        assert_eq!(ids(&editor), vec![order[1], order[0]]);
        assert_eq!(editor.adjustment_layer_target(), Target::Layer(order[0]));
        assert_ne!(
            editor.prepared_positive_recipe().unwrap().clone(),
            accepted.clone()
        );
        editor.set_layer_enabled(order[0], false);
        let document = editor.document.accepted();
        let source = document.project.photo(id).unwrap();
        assert!(
            !source.adjustment_layers.as_ref().unwrap().records()[1]
                .adjustment
                .enabled
        );
        let before = editor.document.accepted().project.clone();
        let demand = editor.document.view().revision();
        assert!(
            editor
                .edit_adjustment_layers(|layers| {
                    layers.edit(order[0], |layer| layer.grade.contrast.amount = f64::NAN)
                })
                .is_err()
        );
        assert_eq!(editor.document.accepted().project, before);
        assert!(editor.document.view().revision() == demand);
        reorder_layer(
            &mut editor,
            order[0],
            DropPosition::Below(AdjustmentLayerId(u64::MAX)),
        );
        assert_eq!(editor.document.accepted().project, before);
        editor.set_test_busy(true);
        editor.select_layer_from_list(Target::None);
        editor.set_layer_enabled(order[0], true);
        assert_eq!(editor.document.accepted().project, before);
        assert_eq!(editor.adjustment_layer_target(), Target::Layer(order[0]));
        editor.document.viewer.reset(None);
        assert_eq!(editor.adjustment_layer_target(), Target::None);
    });
}

#[test]
fn drop_uses_current_order_and_preserves_edits_made_during_the_drag() {
    pollster::block_on(async {
        let (mut editor, _, _) = processing::tests::fixture().await;
        editor.reveal_adjustment_layers();
        let order = ids(&editor);
        let key = begin_reorder(&mut editor, order[0]);
        editor
            .edit_adjustment_layers(|layers| {
                layers
                    .rename(layers.records()[0].id, "Renamed".into())
                    .unwrap();
                layers
                    .edit(layers.records()[0].id, |layer| layer.strength = 0.5)
                    .unwrap();
                let mut extra = layers.records()[0].adjustment;
                extra.grade = GradeSettings::default();
                let new = layers.add("Unrelated".into(), extra)?;
                layers.move_relative(new, order[0], false)
            })
            .unwrap();

        let mut expected = editor.document.accepted().project.clone();
        let source = expected
            .photo_mut(editor.document.view().id().unwrap())
            .unwrap();
        source
            .adjustment_layers
            .as_mut()
            .unwrap()
            .move_relative(order[0], order[1], true)
            .unwrap();
        apply_drop(&mut editor, key, DropPosition::Above(order[1]));
        assert_eq!(editor.document.accepted().project, expected);
        assert!(
            editor
                .document
                .viewer
                .visit
                .panel
                .layers
                .reorder
                .0
                .is_none()
        );
    });
}

#[test]
fn undo_during_layer_drag_only_blocks_drop_if_the_destination_disappears() {
    pollster::block_on(async {
        for added_destination in [false, true] {
            let (mut editor, _, _) = processing::tests::fixture().await;
            editor.reveal_adjustment_layers();
            let order = ids(&editor);
            let source = editor.document.view().id().unwrap();
            let mut edit = editor.edit_photo("Before drag").unwrap();
            let mut destination = order[1];
            edit.update(|project| {
                if added_destination {
                    let layers = project
                        .photo_mut(source)
                        .unwrap()
                        .adjustment_layers
                        .as_mut()
                        .unwrap();
                    let mut adjustment = layers.records()[0].adjustment;
                    adjustment.grade = GradeSettings::default();
                    destination = layers.add("New destination".into(), adjustment).unwrap();
                } else {
                    project.input.film_baseline_mut().unwrap().exposure = 0.75;
                }
            })
            .unwrap();
            editor.commit_project(edit).unwrap();
            let cx = UiContext::render_only();
            let key = begin_reorder(&mut editor, order[0]);
            assert!(
                editor
                    .document
                    .viewer
                    .visit
                    .panel
                    .layers
                    .reorder
                    .0
                    .is_some()
            );
            editor.restore_history(history::Direction::Undo, &cx);
            let restored = editor.document.accepted().project.clone();
            assert!(
                editor
                    .document
                    .viewer
                    .visit
                    .panel
                    .layers
                    .reorder
                    .0
                    .is_some()
            );
            apply_drop(&mut editor, key, DropPosition::Above(destination));
            if added_destination {
                assert!(
                    editor
                        .status
                        .get()
                        .contains("destination adjustment layer no longer exists")
                );
                assert_eq!(editor.document.accepted().project, restored);
                assert_eq!(ids(&editor), order);
                assert_eq!(
                    editor.history_label(history::Direction::Redo),
                    Some("Before drag")
                );
            } else {
                assert_eq!(ids(&editor), vec![order[1], order[0]]);
                assert_eq!(
                    editor.document.accepted().project.input.film_baseline(),
                    restored.input.film_baseline()
                );
                assert_eq!(
                    editor.history_label(history::Direction::Undo),
                    Some("Adjustment layers")
                );
            }
        }
    });
}

#[test]
fn drop_positions_insert_without_swapping_neighbours_or_consuming_ids() {
    pollster::block_on(async {
        let (mut editor, _, _) = processing::tests::fixture().await;
        editor
            .edit_adjustment_layers(|layers| {
                let mut adjustment = layers.records()[0].adjustment;
                adjustment.grade = GradeSettings::default();
                layers.add("Identity".into(), adjustment)?;
                Ok(())
            })
            .unwrap();
        let order = ids(&editor);
        editor.select_adjustment_layer(Target::Layer(order[0]));
        let input = editor.prepared_positive_recipe().unwrap();
        let snapshot = input.grade.clone();
        let next_id = next_layer_id(&editor);
        editor.reveal_adjustment_layers();
        reorder_layer(&mut editor, order[0], DropPosition::Above(order[2]));
        assert_eq!(ids(&editor), vec![order[1], order[2], order[0]]);
        reorder_layer(&mut editor, order[0], DropPosition::Below(order[1]));
        assert_eq!(ids(&editor), order);
        assert_eq!(editor.adjustment_layer_target(), Target::Layer(order[0]));
        assert_eq!(next_layer_id(&editor), next_id);
        assert_eq!(&input.grade, &snapshot);
    });
}

#[test]
fn layer_drop_preserves_accepted_values_after_layer_removal_or_scope_retirement() {
    pollster::block_on(async {
        for removed_layer in [false, true] {
            let (mut editor, _, _) = processing::tests::fixture().await;
            editor.reveal_adjustment_layers();
            let order = ids(&editor);
            let id = order[0];
            editor.select_adjustment_layer(Target::Layer(id));
            let key = begin_reorder(&mut editor, id);
            assert!(
                editor
                    .document
                    .viewer
                    .visit
                    .panel
                    .layers
                    .reorder
                    .0
                    .is_some()
            );
            if removed_layer {
                editor
                    .edit_adjustment_layers(|layers| layers.remove(id))
                    .unwrap();
            } else {
                let departed = editor.visit_lifetime();
                reinterpret_fixture(&mut editor);
                assert!(!departed.is_live());
                assert!(
                    editor
                        .document
                        .viewer
                        .visit
                        .panel
                        .layers
                        .reorder
                        .0
                        .is_none()
                );
            }
            let before = editor.document.accepted().project.clone();
            let target = editor.adjustment_layer_target();
            let demand = editor.document.view().revision();
            let input = editor.prepared_positive_recipe().unwrap();
            apply_drop(&mut editor, key, DropPosition::Above(order[1]));
            if removed_layer {
                assert!(
                    editor
                        .status
                        .get()
                        .contains("dragged adjustment layer no longer exists")
                );
            }
            assert!(
                editor
                    .document
                    .viewer
                    .visit
                    .panel
                    .layers
                    .reorder
                    .0
                    .is_none()
            );
            assert_eq!(editor.document.accepted().project, before);
            assert!(editor.document.view().revision() == demand);
            assert_eq!(editor.adjustment_layer_target(), target);
            let current = editor.prepared_positive_recipe().unwrap();
            assert_eq!(input.clone(), current.clone());
        }
    });
}

#[test]
fn selection_makes_itself_valid_after_arbitrary_stack_changes_without_resurrecting_a_removed_target()
 {
    pollster::block_on(async {
        let (mut editor, _, _) = processing::tests::fixture().await;
        let source = editor.document.view().id().unwrap();
        let order = ids(&editor);
        editor.select_adjustment_layer(Target::Layer(order[1]));
        let original = editor.document.accepted().project.clone();
        editor
            .document
            .fixture()
            .project
            .photo_mut(source)
            .unwrap()
            .adjustment_layers
            .as_mut()
            .unwrap()
            .remove(order[1])
            .unwrap();
        assert_eq!(editor.adjustment_layer_target(), Target::Layer(order[0]));
        assert_eq!(
            editor.photo_settings(),
            editor.selected_adjustment_layer_settings().unwrap()
        );
        editor.document.fixture().project = original.clone();
        assert_eq!(editor.adjustment_layer_target(), Target::Layer(order[0]));
        editor
            .document
            .fixture()
            .project
            .photo_mut(source)
            .unwrap()
            .adjustment_layers
            .as_mut()
            .unwrap()
            .clear();
        assert_eq!(editor.adjustment_layer_target(), Target::None);
        editor.document.fixture().project = original;
        assert_eq!(editor.adjustment_layer_target(), Target::Layer(order[1]));
        editor.select_adjustment_layer(Target::Layer(order[0]));
        editor.document.viewer.reset(None);
        assert_eq!(editor.adjustment_layer_target(), Target::None);
        editor.document.viewer.reset(Some(source));
        assert_eq!(editor.adjustment_layer_target(), Target::Layer(order[1]));
    });
}

#[test]
fn independent_tool_start_preserves_layer_workspace() {
    pollster::block_on(async {
        for repairing in [false, true] {
            let (mut editor, _, _) = processing::tests::fixture().await;
            let id = ids(&editor)[1];
            let source = editor.document.view().id().unwrap();
            let rename = (source, id, "Private layer name".to_owned());
            {
                let layers = &mut editor.document.viewer.visit.panel.layers;
                layers.begin_layer_rename(id);
                layers.stack.rename.replace(Some(rename.clone()));
                layers.set_show_coverage(true);
            }
            let before = editor.document.accepted().project.clone();

            if repairing {
                editor.begin_repair();
                assert!(editor.repairing());
            } else {
                editor.begin_crop();
                assert!(editor.cropping());
            }

            assert_eq!(editor.adjustment_layer_target(), Target::Layer(id));
            let layers = &editor.document.viewer.visit.panel.layers;
            assert_eq!(*layers.stack.rename.borrow(), Some(rename));
            assert!(layers.show_coverage());
            assert_eq!(editor.document.accepted().project, before);
        }
    });
}

#[test]
fn starting_crop_preserves_the_selected_layer_and_accepted_grade() {
    pollster::block_on(async {
        let (mut editor, _, _) = processing::tests::fixture().await;

        let order = ids(&editor);
        editor.select_adjustment_layer(Target::Layer(order[1]));
        let before = editor.document.accepted().project.clone();
        let processing = editor.prepared_positive_recipe().unwrap();
        editor.begin_crop();
        assert!(editor.cropping());
        assert_eq!(editor.adjustment_layer_target(), Target::Layer(order[1]));
        assert_eq!(editor.document.accepted().project, before);
        assert_eq!(
            processing.clone(),
            editor.prepared_positive_recipe().unwrap().clone()
        );
        editor
            .edit_adjustment_layers(|layers| layers.remove(order[1]))
            .unwrap();
        assert_eq!(editor.adjustment_layer_target(), Target::Layer(order[0]));
        assert_eq!(
            editor.photo_settings(),
            editor.selected_adjustment_layer_settings().unwrap()
        );
        editor
            .edit_adjustment_layers(|layers| layers.remove(order[0]))
            .unwrap();
        assert_eq!(editor.adjustment_layer_target(), Target::None);
        assert!(editor.selected_adjustment_layer_settings().is_none());
    });
}

#[test]
fn input_switch_keeps_the_photo_and_accepted_layers_but_resets_its_workspace() {
    pollster::block_on(async {
        let (editor, _, _) = processing::tests::fixture().await;
        crate::application::test_support::with_application(editor, |app| {
            let (fallback, accepted, source, drag) = app.enter(|editor, cx| {
                let layers = ids(editor);
                editor.select_adjustment_layer(Target::Layer(layers[0]));
                assert_eq!(editor.adjustment_layer_target(), Target::Layer(layers[0]));
                editor
                    .document
                    .viewer
                    .visit
                    .panel
                    .layers
                    .set_show_coverage(true);
                editor.document.view().viewport_mut().zoom = Some(2.);
                let accepted = editor.document.accepted().project.photos.clone();
                let source = editor.document.view().id();
                let drag = begin_reorder(editor, layers[0]);
                editor.request_input(crate::processing::InputSettings::Digital {}, cx);
                if editor.dialogs.is_open() {
                    editor.dialogs.answer_for_test("Switch stage");
                }
                (layers[1], accepted, source, drag)
            });
            app.run_until(std::time::Duration::from_secs(5), |editor| {
                editor.document.input_change.is_none()
            });
            app.enter(|editor, _| {
                assert_eq!(
                    editor.document.accepted().project.input,
                    crate::processing::InputSettings::Digital {}
                );
                assert_eq!(editor.document.view().id(), source);
                assert_eq!(editor.document.view().viewport(), Viewport::default());
                assert_eq!(editor.adjustment_layer_target(), Target::Layer(fallback));
                assert_eq!(editor.inspector_tab, crate::editor::ui::InspectorTab::Photo);
                apply_drop(editor, drag, DropPosition::Above(fallback));
                assert!(!editor.document.viewer.visit.panel.layers.show_coverage());
                assert_eq!(editor.document.accepted().project.photos, accepted);
            });
        });
    });
}

#[test]

fn deletion_confirmation_belongs_to_the_visit_that_opened_it() {
    let mut editor = Editor::state();
    crate::editor::tests::with_registered_photo(&mut editor);
    let document = editor.document.accepted();
    let source = document.project.photo_ids().next().unwrap();
    editor.replace_photo_scope(Some(source));
    editor.reveal_adjustment_layers();
    let layer = ids(&editor)[0];

    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| editor.delete_layer(layer, cx));
        app.pump();
        app.update(|editor| {
            editor.dialogs.answer_for_test("Delete layer");
            // Retire the visit before its continuation can consume the answer.
            editor.reinterpret_photo();
        });
        app.pump();
        app.read(|editor| {
            assert_eq!(editor.document.view().id(), Some(source));
            assert_eq!(ids(editor), [layer]);
            assert_eq!(editor.history_label(history::Direction::Undo), None);
        });

        app.enter(|editor, cx| {
            editor.delete_layer(layer, cx);
            editor.dialogs.answer_for_test("Delete layer");
        });
        app.run_until(std::time::Duration::from_secs(5), |editor| {
            ids(editor).is_empty()
        });
        app.read(|editor| {
            assert_eq!(editor.adjustment_layer_target(), Target::None);
            assert_eq!(
                editor.history_label(history::Direction::Undo),
                Some("Adjustment layers")
            );
        });
    });
}

#[test]
fn ending_a_roll_pick_preserves_the_selected_layer() {
    pollster::block_on(async {
        let (mut editor, _, _) = processing::tests::fixture().await;
        let id = ids(&editor)[0];
        editor.select_adjustment_layer(Target::Layer(id));
        editor.preview_picker(PickerCase::Dmin);
        assert_eq!(editor.test_pick(), Some(PickerCase::Dmin.display()));
        let before = editor.document.accepted().project.clone();
        editor.finish_pick(&crate::application::UiContext::render_only());
        assert_eq!(editor.adjustment_layer_target(), Target::Layer(id));
        assert_eq!(editor.inspector_tab, crate::editor::ui::InspectorTab::Photo);
        assert_eq!(editor.document.accepted().project, before);
    });
}

#[test]
fn source_calibration_picking_does_not_lock_unrelated_layer_selection() {
    let mut editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    editor
        .edit_adjustment_layers(|layers| {
            layers.add("Other".into(), AdjustmentLayer::global(Default::default()))?;
            Ok(())
        })
        .unwrap();
    let layers = ids(&editor);
    let first = layers[0];
    let second = *layers.last().unwrap();
    assert_ne!(first, second);
    editor.select_adjustment_layer(Target::Layer(first));
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| editor.begin_test_picker(PickerCase::Dmin, cx));
        app.pump();
        app.update(|editor| {
            assert_eq!(editor.test_pick(), Some(PickerCase::Dmin.display()));
            editor.select_adjustment_layer(Target::Layer(second));
            assert_eq!(editor.adjustment_layer_target(), Target::Layer(second));
        });
        app.enter(|editor, cx| editor.finish_pick(cx));
    });
}

#[test]
fn malformed_mask_edit_preserves_grade_view_revision_and_allocator() {
    pollster::block_on(async {
        let (mut editor, _, _) = processing::tests::fixture().await;
        let accepted = editor.prepared_positive_recipe().unwrap();
        let before = editor.document.accepted().project.clone();
        let demand = editor.document.view().revision();
        let viewport = editor.document.view().viewport();
        let result = editor.edit_adjustment_layers(|layers| {
            let mut adjustment = layers.records()[0].adjustment;
            adjustment.grade.exposure = 16.;
            adjustment.grade.contrast.amount = 1.6;
            adjustment.strength = 1.;
            for _ in 0..16 {
                layers.add("Exposure".into(), adjustment)?;
            }
            adjustment.mask = AdjustmentLayerCoverage::Radial {
                center: crate::geometry::SourcePoint([0., 0.]),
                radii: [0., 1.],
                angle: 0.,
                feather: 0.5,
            };
            layers.add("Zero-radius mask".into(), adjustment)?;
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(editor.document.accepted().project, before);
        assert!(editor.document.view().revision() == demand);
        assert_eq!(editor.document.view().viewport(), viewport);
        let current = editor.prepared_positive_recipe().unwrap();
        assert_eq!(accepted.clone(), current.clone());
    });
}

#[test]
fn deep_stack_reorder_and_reenable_preserve_selection_allocator_and_viewport() {
    pollster::block_on(async {
        for reorder in [false, true] {
            let (mut editor, _, _) = processing::tests::fixture().await;
            *editor
                .document
                .fixture()
                .project
                .input
                .film_baseline_mut()
                .unwrap() = FilmBaseline::default();
            editor.set_test_photo_settings(|photo| *photo = GradeSettings::default());
            assert_eq!(editor.gamma(), 0.6);
            let id = editor.document.view().id().unwrap();
            let document = editor.document.accepted();
            let source = document.project.photo(id).unwrap();
            let base = source.adjustment_layers.as_ref().unwrap().records()[0].adjustment;
            let photos = if reorder {
                let mut photos = vec![
                    GradeSettings {
                        contrast: crate::grade::ContrastSettings {
                            amount: 1.4,
                            ..Default::default()
                        },
                        ..Default::default()
                    };
                    4
                ];
                photos.extend(
                    [GradeSettings {
                        exposure: 16.,
                        ..Default::default()
                    }; 2],
                );
                photos
            } else {
                vec![
                    GradeSettings {
                        exposure: 16.,
                        ..Default::default()
                    };
                    7
                ]
            };
            let last = photos.len() - 1;
            let mut layers = AdjustmentLayers::default();
            for (index, photo) in photos.into_iter().enumerate() {
                layers
                    .add(
                        "Range boundary".into(),
                        AdjustmentLayer {
                            grade: photo,
                            enabled: reorder || index < last,
                            strength: 1.,
                            ..base
                        },
                    )
                    .unwrap();
            }
            let subject = layers.records()[last].id;
            editor
                .document
                .fixture()
                .project
                .photo_mut(id)
                .unwrap()
                .adjustment_layers = Some(layers);
            let next_id = next_layer_id(&editor);

            editor.select_adjustment_layer(Target::Layer(subject));
            let accepted = editor
                .prepared_positive_recipe()
                .unwrap_or_else(|error| panic!("accepted fixture reorder={reorder}: {error}"));
            let before = editor.document.accepted().project.clone();
            let viewport = editor.document.view().viewport();
            if reorder {
                let first = ids(&editor)[0];
                reorder_layer(&mut editor, subject, DropPosition::Below(first));
            } else {
                editor.set_layer_enabled(subject, true);
            }
            assert_ne!(editor.document.accepted().project, before);
            assert_eq!(editor.adjustment_layer_target(), Target::Layer(subject));
            let document = editor.document.accepted();
            let source = document.project.photo(id).unwrap();
            let updated = source.adjustment_layers.as_ref().unwrap();
            assert_eq!(document.ids.next_layer(source), next_id);
            if reorder {
                assert_eq!(updated.records()[0].id, subject);
            } else {
                assert!(
                    updated
                        .records()
                        .iter()
                        .find(|layer| layer.id == subject)
                        .unwrap()
                        .adjustment
                        .enabled
                );
            }
            assert_eq!(editor.document.view().viewport(), viewport);
            let current = editor.prepared_positive_recipe().unwrap();
            assert_ne!(accepted, current);
        }
    });
}

#[test]
fn reenabling_a_finite_stack_is_not_blocked_by_a_precision_budget() {
    pollster::block_on(async {
        let (mut editor, _, _) = processing::tests::fixture().await;
        *editor
            .document
            .fixture()
            .project
            .input
            .film_baseline_mut()
            .unwrap() = FilmBaseline::default();
        editor.set_test_photo_settings(|photo| *photo = GradeSettings::default());
        let id = editor.document.view().id().unwrap();
        let document = editor.document.accepted();
        let source = document.project.photo(id).unwrap();
        let base = source.adjustment_layers.as_ref().unwrap().records()[0].adjustment;
        let mut layers = AdjustmentLayers::default();
        for index in 0..4 {
            layers
                .add(
                    "Exposure".into(),
                    AdjustmentLayer {
                        grade: GradeSettings {
                            exposure: 16.,
                            ..Default::default()
                        },
                        enabled: index < 3,
                        strength: 1.,
                        ..base
                    },
                )
                .unwrap();
        }
        let subject = layers.records()[3].id;
        editor
            .document
            .fixture()
            .project
            .photo_mut(id)
            .unwrap()
            .adjustment_layers = Some(layers);
        let allocator = next_layer_id(&editor);
        editor.select_adjustment_layer(Target::Layer(subject));
        let before = editor.prepared_positive_recipe().unwrap();
        let viewport = editor.document.view().viewport();
        editor.set_layer_enabled(subject, true);
        let document = editor.document.accepted();
        let source = document.project.photo(id).unwrap();
        let layers = source.adjustment_layers.as_ref().unwrap();
        assert!(layers.records()[3].adjustment.enabled);
        assert!(
            layers
                .records()
                .iter()
                .all(|record| record.adjustment.grade.exposure == 16.)
        );
        assert_eq!(document.ids.next_layer(source), allocator);
        assert_eq!(editor.adjustment_layer_target(), Target::Layer(subject));
        assert_eq!(editor.document.view().viewport(), viewport);
        let current = editor.prepared_positive_recipe().unwrap();
        assert_ne!(before.clone(), current.clone());
    });
}

#[test]
fn disabling_and_editing_an_inactive_record_does_not_drop_its_mask_or_controls() {
    pollster::block_on(async {
        let (mut editor, _, _) = processing::tests::fixture().await;
        let id = ids(&editor)[0];
        let mask = editor
            .document
            .accepted()
            .project
            .photo(editor.document.view().id().unwrap())
            .unwrap()
            .adjustment_layers
            .as_ref()
            .unwrap()
            .records()[0]
            .adjustment
            .mask;
        editor.reveal_adjustment_layers();
        editor.set_layer_enabled(id, false);
        editor
            .edit_adjustment_layers(|layers| layers.edit(id, |layer| layer.grade.exposure = 1.25))
            .unwrap();
        let adjustment = editor
            .document
            .accepted()
            .project
            .photo(editor.document.view().id().unwrap())
            .unwrap()
            .adjustment_layers
            .as_ref()
            .unwrap()
            .records()[0]
            .adjustment;
        assert_eq!(adjustment.mask, mask);
        assert_eq!(adjustment.grade.exposure, 1.25);
        assert!(!adjustment.enabled);
        assert!(matches!(mask, AdjustmentLayerCoverage::Linear { .. }));
        editor.set_layer_enabled(id, true);
        assert!(
            editor
                .document
                .accepted()
                .project
                .photo(editor.document.view().id().unwrap())
                .unwrap()
                .adjustment_layers
                .as_ref()
                .unwrap()
                .records()[0]
                .adjustment
                .enabled
        );
    });
}
