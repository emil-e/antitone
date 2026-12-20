use super::*;

use std::{cell::Cell, rc::Rc};

mod navigation;

#[derive(Clone, Copy)]
enum Placement {
    Document,
    Photo,
}

impl Editor {
    fn activate_tool(
        &mut self,
        placement: Placement,
        tool: impl WorkspaceTool,
    ) -> Option<Installation> {
        if !self.prepare_tool() {
            return None;
        }
        let owner = match placement {
            Placement::Document => &self.document.tools,
            Placement::Photo => &self.document.visit.tools,
        };
        Some(owner.install(tool))
    }
}

struct Probe {
    dropped: Rc<Cell<usize>>,
    actions: Rc<Cell<usize>>,
    first_config: Rc<Cell<Option<usize>>>,
    show_drawer: bool,
    reset: Option<bool>,
    activity: Option<Activity>,
}
impl Probe {
    fn new(dropped: &Rc<Cell<usize>>, actions: &Rc<Cell<usize>>) -> Self {
        Self {
            dropped: dropped.clone(),
            actions: actions.clone(),
            first_config: Rc::new(Cell::new(None)),
            show_drawer: true,
            reset: None,
            activity: None,
        }
    }
}
impl Drop for Probe {
    fn drop(&mut self) {
        self.dropped.set(self.dropped.get() + 1);
    }
}
impl WorkspaceTool for Probe {
    fn presentation(&self, _editor: &Editor) -> Presentation {
        if self.first_config.get().is_none() {
            self.first_config.set(Some(self.dropped.get()));
        }
        Presentation {
            identity: ui::ToolIdentity {
                icon: ui::icons::Icon::Crop,
                title: "Probe",
            },
            actions: Actions::Done,
            fit_label: "Fit",
            inspection: Default::default(),
            warning: None,
            guidance: None,
            help: "",
            navigation_help: None,
        }
    }

    fn drawer(
        &mut self,
        body: &mut ui::DrawerBody<'_>,
        editor: &mut Editor,
        _cx: &UiContext<'_, Editor>,
    ) {
        if !self.show_drawer {
            return;
        }
        let reset = if let Some(enabled) = self.reset {
            let (_, reset) = body.with_tool(
                ui::SectionTool {
                    icon: ui::Icon::Reset,
                    enabled,
                    name: "Reset reference bounds",
                    help: "Reset reference bounds.",
                },
                |row| row.status("4 regions"),
            );
            reset.clicked()
        } else {
            body.status("4 regions");
            false
        };
        body.guidance("Probe body");
        if reset {
            self.actions.set(self.actions.get() + 1);
            editor.status.set("Probe draft reset");
        }
    }

    fn action(&mut self, _action: Action, editor: &mut Editor, _cx: &UiContext<'_, Editor>) {
        self.actions.set(self.actions.get() + 1);
        editor.end_tool();
    }
}

#[test]
fn drawer_reveal_is_consumed_once_for_each_tool_installation() {
    let mut editor = Editor::state();
    let dropped = Rc::default();
    let actions = Rc::default();
    assert!(!editor.take_drawer_reveal());

    for placement in [Placement::Photo, Placement::Photo, Placement::Document] {
        assert!(
            editor
                .activate_tool(placement, Probe::new(&dropped, &actions))
                .is_some()
        );
        editor.during_tool_dispatch(|_| {});
        assert!(editor.take_drawer_reveal());
        editor.during_tool_dispatch(|_| {});
        assert!(!editor.take_drawer_reveal());
    }

    assert!(
        editor
            .activate_tool(Placement::Photo, Probe::new(&dropped, &actions))
            .is_some()
    );
    editor.end_tool();
    assert!(!editor.take_drawer_reveal());
}

#[test]
fn empty_hosted_drawer_leaves_the_inspector_cursor_in_place() {
    let mut editor = Editor::state();
    let mut probe = Probe::new(&Rc::default(), &Rc::default());
    probe.show_drawer = false;
    assert!(editor.activate_tool(Placement::Photo, probe).is_some());

    egui::__run_test_ui(|ui| {
        ui::inspector_spacing(ui);
        let before = ui.next_widget_position();
        let panel_painter = ui.painter().clone();
        editor.hosted_drawer(ui, &UiContext::render_only(), true, &panel_painter);
        assert_eq!(ui.next_widget_position(), before);
        editor.end_tool();
        editor.hosted_drawer(ui, &UiContext::render_only(), true, &panel_painter);
        assert_eq!(ui.next_widget_position(), before);
    });
}

#[test]
fn tool_composes_its_drawer_and_handles_enabled_header_actions() {
    for enabled in [true, false] {
        for reset in [None, Some(false), Some(true)] {
            let actions = Rc::new(Cell::new(0));
            let dropped = Rc::new(Cell::new(0));
            let mut probe = Probe::new(&dropped, &actions);
            probe.reset = reset;
            let mut editor = Editor::state();
            assert!(editor.activate_tool(Placement::Photo, probe).is_some());
            crate::application::test_support::with_application(editor, |app| {
                let context = egui::Context::default();
                ui::configure_fonts(&context);
                context.enable_accesskit();
                let render = |events| {
                    app.enter(|editor, cx| {
                        let mut output = context.run_ui(
                            egui::RawInput {
                                screen_rect: Some(egui::Rect::from_min_size(
                                    egui::Pos2::ZERO,
                                    egui::vec2(300., 240.),
                                )),
                                events,
                                ..Default::default()
                            },
                            |ui| {
                                let action = editor.hosted_drawer_header(ui);
                                let panel_painter = ui.painter().clone();
                                editor.hosted_drawer(ui, cx, enabled, &panel_painter);
                                if let Some(action) = action {
                                    editor.dispatch_tool(action, cx);
                                }
                            },
                        );
                        output.textures_delta.clear();
                        output
                    })
                };
                render(vec![]);
                let output = render(vec![]);
                let nodes = &output
                    .platform_output
                    .accesskit_update
                    .as_ref()
                    .unwrap()
                    .nodes;
                assert!(
                    nodes
                        .iter()
                        .any(|(_, node)| node.role() == egui::accesskit::Role::Label
                            && node.label().or_else(|| node.value()) == Some("Active tool: Probe"))
                );
                assert!(
                    nodes
                        .iter()
                        .any(|(_, node)| node.role() == egui::accesskit::Role::Label
                            && node.label().or_else(|| node.value()) == Some("Probe body"))
                );
                assert!(nodes.iter().any(|(_, node)| {
                    node.role() == egui::accesskit::Role::Label
                        && node.label().or_else(|| node.value()) == Some("4 regions")
                }));
                let button = nodes
                    .iter()
                    .find(|(_, node)| node.label() == Some("Reset reference bounds"));
                assert_eq!(button.is_some(), reset.is_some());
                if let Some((_, button)) = button {
                    assert_eq!(button.is_disabled(), !enabled || reset != Some(true));
                    let bounds = button.bounds().unwrap();
                    let position = egui::pos2(
                        ((bounds.x0 + bounds.x1) / 2.) as f32,
                        ((bounds.y0 + bounds.y1) / 2.) as f32,
                    );
                    for pressed in [true, false] {
                        render(vec![
                            egui::Event::PointerMoved(position),
                            egui::Event::PointerButton {
                                pos: position,
                                button: egui::PointerButton::Primary,
                                pressed,
                                modifiers: egui::Modifiers::NONE,
                            },
                        ]);
                    }
                }
                assert_eq!(actions.get(), usize::from(enabled && reset == Some(true)));
                app.read(|editor| {
                    assert!(
                        editor.has_hosted_tool(),
                        "reset intent does not end the interaction"
                    );
                    if enabled && reset == Some(true) {
                        assert_eq!(editor.status.get(), "Probe draft reset");
                    }
                });
            });
        }
    }
}

struct ShortcutProbe {
    actions: Actions,
    dispatched: Rc<Cell<Option<Action>>>,
    intercept_once: Option<egui::Key>,
}

impl WorkspaceTool for ShortcutProbe {
    fn presentation(&self, _editor: &Editor) -> Presentation {
        Presentation {
            identity: ui::ToolIdentity {
                icon: ui::icons::Icon::Pick,
                title: "Shortcut probe",
            },
            actions: self.actions.clone(),
            fit_label: "Fit",
            inspection: Default::default(),
            warning: None,
            guidance: None,
            help: "",
            navigation_help: None,
        }
    }

    fn shortcuts(&mut self, ui: &mut egui::Ui, _editor: &mut Editor) {
        if let Some(key) = self.intercept_once
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, key))
        {
            self.intercept_once = None;
        }
    }

    fn action(&mut self, action: Action, _editor: &mut Editor, _cx: &UiContext<'_, Editor>) {
        self.dispatched.set(Some(action));
    }
}

#[test]
fn standard_tool_keys_follow_declared_actions_unless_the_tool_consumes_the_key() {
    let confirm = Actions::Confirm("Measure".into());
    let disabled = Actions::Confirm(Primary {
        label: "Measure".into(),
        enabled: false,
    });
    for (actions, enter, escape) in [
        (confirm, Some(Action::Primary), Some(Action::Dismiss)),
        (disabled, None, Some(Action::Dismiss)),
        (Actions::Cancel, None, Some(Action::Dismiss)),
        (Actions::Done, Some(Action::Dismiss), Some(Action::Dismiss)),
    ] {
        for (key, expected) in [(egui::Key::Enter, enter), (egui::Key::Escape, escape)] {
            let mut editor = Editor::state();
            let dispatched = Rc::new(Cell::new(None));
            assert!(
                editor
                    .activate_tool(
                        Placement::Photo,
                        ShortcutProbe {
                            actions: actions.clone(),
                            dispatched: dispatched.clone(),
                            intercept_once: expected.map(|_| key),
                        },
                    )
                    .is_some()
            );
            let context = egui::Context::default();
            let mut press = || {
                let mut output = context.run_ui(
                    egui::RawInput {
                        events: [true, false]
                            .map(|pressed| egui::Event::Key {
                                key,
                                physical_key: None,
                                pressed,
                                repeat: false,
                                modifiers: egui::Modifiers::NONE,
                            })
                            .into(),
                        ..Default::default()
                    },
                    |ui| editor.tool_shortcuts(ui, &UiContext::render_only()),
                );
                output.textures_delta.clear();
            };
            press();
            assert_eq!(dispatched.get(), None, "{key:?} must not dispatch here");
            press();
            assert_eq!(dispatched.get(), expected, "standard action for {key:?}");
        }
    }
}

struct Candidate(Crop);
impl WorkspaceTool for Candidate {
    fn presentation(&self, _editor: &Editor) -> Presentation {
        Presentation {
            identity: ui::ToolIdentity {
                icon: ui::icons::Icon::Crop,
                title: "Candidate",
            },
            actions: Actions::Confirm("Accept".into()),
            fit_label: "Fit",
            inspection: Default::default(),
            warning: None,
            guidance: None,
            help: "",
            navigation_help: None,
        }
    }
    fn action(&mut self, action: Action, editor: &mut Editor, _cx: &UiContext<'_, Editor>) {
        if matches!(action, Action::Dismiss) || editor.accept_crop(self.0).is_ok() {
            editor.end_tool();
        }
    }
}

#[test]
fn photo_geometry_edit_rejects_before_mutation_and_records_valid_acceptance() {
    let mut editor = Editor::state();
    super::super::tests::add_ready_fixture(&mut editor);

    let before = editor.document.accepted().project.clone();
    let viewport = editor.document.viewer.viewport();
    let area = editor.document.viewer.loaded().unwrap().area();
    let invalid = Crop {
        center: [-500., -500.],
        size: [400, 300],
        angle: 0.,
    };
    assert!(
        editor
            .activate_tool(Placement::Photo, Candidate(invalid))
            .is_some()
    );
    editor.hosted_action(Action::Primary);
    assert!(
        editor.has_hosted_tool(),
        "rejection leaves the interaction available"
    );
    assert!(editor.photo_crop().is_none());
    assert_eq!(editor.document.viewer.viewport(), viewport);
    assert_eq!(editor.document.accepted().project, before);
    assert!(editor.history_label(history::Direction::Undo).is_none());
    let valid = Crop {
        size: [400, 300],
        ..Crop::from_region(area)
    };
    assert!(
        editor
            .activate_tool(Placement::Photo, Candidate(valid))
            .is_some()
    );
    editor.hosted_action(Action::Primary);
    assert!(!editor.has_hosted_tool());
    assert_eq!(editor.photo_crop(), Some(valid));
    assert_eq!(
        editor
            .document
            .accepted()
            .project
            .source(editor.document.viewer.id().unwrap())
            .unwrap()
            .crop,
        Some(valid)
    );
    assert_eq!(editor.history_label(history::Direction::Undo), Some("Crop"));
}

#[test]
fn activation_does_not_query_the_tool_before_it_is_needed() {
    for placement in [Placement::Document, Placement::Photo] {
        let mut editor = Editor::state();
        crate::editor::tests::add_ready_fixture(&mut editor);
        let dropped = Rc::new(Cell::new(0));
        let actions = Rc::new(Cell::new(0));
        let probe = Probe::new(&dropped, &actions);
        let projected = probe.first_config.clone();
        assert!(editor.activate_tool(placement, probe).is_some());
        assert_eq!(
            projected.get(),
            None,
            "activation must not calculate a view"
        );
        assert_eq!(editor.tool_presentation().unwrap().identity.title, "Probe");
        assert_eq!(
            projected.get(),
            Some(0),
            "the explicit query must reach the tool"
        );
    }
}

#[test]
fn document_and_photo_installations_follow_their_scopes_without_synthetic_actions() {
    let mut editor = Editor::state();
    let dropped = Rc::new(Cell::new(0));
    let actions = Rc::new(Cell::new(0));
    assert!(
        editor
            .activate_tool(Placement::Document, Probe::new(&dropped, &actions))
            .is_some()
    );
    editor.replace_photo_scope(editor.document.viewer.id());
    assert!(editor.has_hosted_tool());
    assert_eq!(dropped.get(), 0);

    let photo = Probe::new(&dropped, &actions);
    let configured = photo.first_config.clone();
    assert_eq!(configured.get(), None);
    assert!(editor.activate_tool(Placement::Photo, photo).is_some());
    assert_eq!(dropped.get(), 1);
    assert_eq!(editor.tool_presentation().unwrap().identity.title, "Probe");
    assert_eq!(configured.get(), Some(1));
    editor.replace_photo_scope(editor.document.viewer.id());
    assert_eq!(dropped.get(), 2);
    assert!(
        !editor.has_hosted_tool(),
        "no retained document predecessor resumes"
    );
    assert_eq!(actions.get(), 0);

    assert!(
        editor
            .activate_tool(Placement::Document, Probe::new(&dropped, &actions))
            .is_some()
    );
    let captured = editor.document.capture();
    editor.document = DocumentScope::from(document::Document::default());
    assert_eq!(dropped.get(), 3);
    assert!(!editor.has_hosted_tool());
    assert_eq!(actions.get(), 0);
    drop(captured);
}

#[test]
fn history_keeps_document_and_photo_tools_installed_without_synthetic_actions() {
    for placement in [Placement::Document, Placement::Photo] {
        let mut editor = crate::editor::tests::fixture();
        let before = editor.document.accepted().project.clone();
        let mut edit = editor.edit_project("Exposure").unwrap();
        edit.update(|project| project.input.film_baseline_mut().unwrap().exposure = 0.75)
            .unwrap();
        editor.commit_project(edit).unwrap();
        let after = editor.document.accepted().project.clone();
        let dropped = Rc::new(Cell::new(0));
        let actions = Rc::new(Cell::new(0));
        editor
            .activate_tool(placement, Probe::new(&dropped, &actions))
            .unwrap();
        for (direction, expected) in [
            (history::Direction::Undo, &before),
            (history::Direction::Redo, &after),
        ] {
            editor.restore_history(direction, &UiContext::render_only());
            assert_eq!(&editor.document.accepted().project, expected);
            assert_eq!(editor.tool_presentation().unwrap().identity.title, "Probe");
            assert_eq!(dropped.get(), 0);
            assert_eq!(actions.get(), 0);
        }
        editor.end_tool();
        assert_eq!(dropped.get(), 1);
    }
}

#[test]
fn photo_departure_retires_only_its_owned_activity_while_document_work_survives() {
    for placement in [Placement::Document, Placement::Photo] {
        for executing in [false, true] {
            for overlapping in [false, true] {
                let mut editor = Editor::state();
                let dropped = Rc::new(Cell::new(0));
                let actions = Rc::new(Cell::new(0));

                let mut probe = Probe::new(&dropped, &actions);
                let activity = editor.activities.start(ActivityOptions::new("Tool work"));
                let observer = activity.reporter();
                probe.activity = Some(activity);
                editor.activate_tool(placement, probe).unwrap();
                let independent = overlapping.then(|| {
                    editor
                        .activities
                        .start(ActivityOptions::new("Independent work").modal())
                });
                let document_owned = matches!(placement, Placement::Document);

                if executing {
                    editor
                        .during_tool_dispatch(|editor| {
                            editor.replace_photo_scope(editor.document.viewer.id())
                        })
                        .unwrap();
                } else {
                    editor.replace_photo_scope(editor.document.viewer.id());
                }
                assert_eq!(observer.view().is_some(), document_owned);
                assert_eq!(editor.interaction_blocked(), overlapping);
                assert_eq!(editor.has_hosted_tool(), document_owned);
                assert_eq!(dropped.get(), usize::from(!document_owned));
                assert_eq!(actions.get(), 0, "departure must not synthesize an action");
                editor.end_tool();
                assert_eq!(dropped.get(), 1);
                assert!(observer.view().is_none());
                assert_eq!(editor.interaction_blocked(), overlapping);
                drop(independent);
                assert!(!editor.interaction_blocked());
            }
        }
    }
}

#[test]
fn document_analysis_and_photo_tool_installation_are_exclusive_in_both_directions() {
    let mut editor = Editor::state();
    let dropped = Rc::new(Cell::new(0));
    let actions = Rc::new(Cell::new(0));
    assert!(
        editor
            .activate_tool(Placement::Photo, Probe::new(&dropped, &actions))
            .is_some()
    );
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor.prepared_analysis_review(analysis::Approved { entries: vec![] }, cx);
            assert_eq!(dropped.get(), 1);
            assert!(editor.document.analysis.is_active());
            assert!(editor.mask_preview_geometry().is_none());
            assert!(
                editor
                    .activate_tool(Placement::Photo, Probe::new(&dropped, &actions))
                    .is_some()
            );
            assert!(!editor.document.analysis.is_active());
            assert!(editor.has_hosted_tool());
            assert_eq!(actions.get(), 0);
            editor.dispatch_tool(Action::Dismiss, cx);
            assert_eq!(actions.get(), 1);
            assert_eq!(dropped.get(), 2);
            assert!(!editor.has_hosted_tool());
        });
    });
}

#[test]
fn rejected_admission_drops_candidate_without_configuring_or_replacing_the_owner() {
    let mut editor = Editor::state();
    let dropped = Rc::new(Cell::new(0));
    let actions = Rc::new(Cell::new(0));
    assert!(
        editor
            .activate_tool(Placement::Document, Probe::new(&dropped, &actions))
            .is_some()
    );
    let candidate = Probe::new(&dropped, &actions);
    let configured = candidate.first_config.clone();
    editor.set_test_busy(true);
    assert!(editor.activate_tool(Placement::Photo, candidate).is_none());
    assert_eq!(dropped.get(), 1);
    assert_eq!(configured.get(), None);
    assert!(editor.has_hosted_tool());
    assert_eq!(actions.get(), 0);
    editor.set_test_busy(false);
    editor.hosted_action(Action::Dismiss);
    assert_eq!(dropped.get(), 2);
    assert_eq!(actions.get(), 1);
}

#[test]
fn executing_tool_is_active_and_can_replace_or_end_current_without_resurrection() {
    for origin in [Placement::Document, Placement::Photo] {
        for destination in [Placement::Document, Placement::Photo] {
            let mut editor = Editor::state();
            let dropped = Rc::new(Cell::new(0));
            let actions = Rc::new(Cell::new(0));
            let installation = editor
                .activate_tool(origin, Probe::new(&dropped, &actions))
                .unwrap();
            editor
                .during_tool_dispatch(|editor| {
                    assert!(editor.has_hosted_tool());
                    assert!(installation.is_active());
                    assert!(editor.during_tool_dispatch(|_| ()).is_none());
                    assert!(
                        editor
                            .activate_tool(destination, Probe::new(&dropped, &actions))
                            .is_some()
                    );
                    assert_eq!(
                        dropped.get(),
                        0,
                        "executing predecessor is still on the stack"
                    );
                    editor.end_tool();
                    assert_eq!(dropped.get(), 1, "end targets the installed replacement");
                    assert!(!editor.has_hosted_tool());
                })
                .unwrap();
            assert_eq!(dropped.get(), 2);
            assert_eq!(
                actions.get(),
                0,
                "replacement/end do not synthesize actions"
            );
            assert!(!editor.has_hosted_tool());
        }
    }
}

struct FinishingTool {
    successor: Option<Tools<dyn WorkspaceTool>>,
}

impl Tool for FinishingTool {
    fn presentation(&self) -> Presentation {
        unreachable!("only actions are dispatched")
    }

    fn drawer(&mut self, _: &mut ui::DrawerBody<'_>, _: &context::Context<'_>) {}

    fn roll_preview(&self) -> RollPreview {
        RollPreview::default()
    }

    fn canvas(
        &mut self,
        _: &mut Canvas<'_>,

        _: canvas::Target<'_, '_>,
        _: &context::Context<'_>,
    ) -> Option<CanvasLayout> {
        None
    }

    fn action(&mut self, action: Action, _: &context::Context<'_>) -> Outcome {
        if action == Action::Primary {
            return Outcome::Stay;
        }
        if let Some(tools) = self.successor.take() {
            tools.install(FinishingTool { successor: None }).unwrap();
        }
        Outcome::Finish
    }
}

#[test]
fn finishing_an_action_cannot_dismiss_its_replacement_or_clear_the_new_canvas() {
    let mut editor = Editor::state();
    let first = editor.document.visit.tools.install(FinishingTool {
        successor: Some(editor.document.tools.handle()),
    });
    let receipt = first.clone();

    editor.hosted_action(Action::Primary);
    assert!(first.is_active());
    assert!(editor.document.visit.tools.owns_current());

    editor.canvas_frame.preserve_anchor = true;
    editor.hosted_action(Action::Dismiss);
    assert!(!first.is_active());
    assert!(!receipt.dismiss());
    assert!(editor.document.tools.owns_current());
    assert!(editor.canvas_frame.preserve_anchor);

    editor.hosted_action(Action::Dismiss);
    assert!(!editor.has_hosted_tool());
    assert!(!editor.canvas_frame.preserve_anchor);
}

#[test]
fn scope_replacement_during_callback_cannot_restore_into_the_new_owner() {
    for placement in [Placement::Document, Placement::Photo] {
        let mut editor = Editor::state();
        let dropped = Rc::new(Cell::new(0));
        let actions = Rc::new(Cell::new(0));
        assert!(
            editor
                .activate_tool(placement, Probe::new(&dropped, &actions))
                .is_some()
        );
        editor
            .during_tool_dispatch(|editor| {
                if matches!(placement, Placement::Photo) {
                    editor.replace_photo_scope(editor.document.viewer.id());
                } else {
                    editor.document = DocumentScope::from(document::Document::default());
                }
                assert!(!editor.has_hosted_tool());
                assert_eq!(dropped.get(), 0);
            })
            .unwrap();
        assert!(!editor.has_hosted_tool());
        assert_eq!(dropped.get(), 1);
        assert_eq!(actions.get(), 0);
    }
}

#[test]
fn ending_crop_does_not_borrow_shared_draft_or_retain_its_state() {
    let mut editor = Editor::state();
    super::super::tests::add_ready_fixture(&mut editor);
    editor.begin_crop();
    let state = editor.document.crop_state().unwrap();
    let weak = Rc::downgrade(&state);
    let mut draft = state.borrow_mut();
    draft.draft.size = [300, 200];
    editor.end_tool();
    assert!(!editor.has_hosted_tool());
    assert!(editor.photo_crop().is_none());
    drop(draft);
    drop(state);
    assert!(
        weak.upgrade().is_none(),
        "no Editor field or task cycle retains the draft"
    );
}

#[test]
fn ordinary_photo_orientation_and_crop_acceptance_share_geometry_history() {
    let mut editor = Editor::state();
    super::super::tests::add_ready_fixture(&mut editor);
    let before = editor.photo_orientation();
    editor.apply_photo_action(photo_toolbar::Action::TurnRight, &UiContext::render_only());
    assert_ne!(editor.photo_orientation(), before);
    assert_eq!(
        editor.history_label(history::Direction::Undo),
        Some("Photo orientation")
    );
    let id = editor.document.viewer.id().unwrap();
    assert_eq!(
        editor
            .document
            .accepted()
            .project
            .source(id)
            .unwrap()
            .orientation,
        Some(editor.photo_orientation())
    );
    let area = editor.document.viewer.loaded().unwrap().area();
    let crop = Crop {
        size: [300, 200],
        ..Crop::from_region(area)
    };
    editor.accept_crop(crop).unwrap();
    assert_eq!(editor.history_label(history::Direction::Undo), Some("Crop"));
    assert_eq!(
        editor.document.accepted().project.source(id).unwrap().crop,
        Some(crop)
    );
    assert_eq!(editor.photo_crop(), Some(crop));
}

#[test]
#[should_panic(expected = "tool callback panic fixture")]
fn tool_callback_panics_propagate_without_recovery() {
    let mut editor = Editor::state();
    let dropped = Rc::new(Cell::new(0));
    let actions = Rc::new(Cell::new(0));
    assert!(
        editor
            .activate_tool(Placement::Photo, Probe::new(&dropped, &actions))
            .is_some()
    );
    editor.during_tool_dispatch(|_| panic!("tool callback panic fixture"));
}
