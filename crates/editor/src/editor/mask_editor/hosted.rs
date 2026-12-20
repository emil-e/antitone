use super::*;

fn editing_blocker(editor: &Editor) -> Option<&'static str> {
    if editor.inspector_tab != crate::editor::ui::InspectorTab::Photo {
        Some("Return to Photo to edit the gradient.")
    } else if editor.document.source {
        Some("Switch to the positive view to edit the gradient.")
    } else {
        None
    }
}

impl MaskTool {
    pub(super) fn new(edit: Rc<RefCell<MaskEdit>>) -> Self {
        Self { edit }
    }

    fn photograph(
        &self,
        document: &DocumentScope,
    ) -> Result<crate::image_recipe::ImageRecipe, Error> {
        let mut recipe = document.photograph()?;
        let project = document.project_snapshot();
        if let Some(id) = document.viewer.id()
            && let Some(source) = self.edit.borrow().preview_source(project.source(id)?)
        {
            recipe.grade = source.grade_snapshot().with_project_grade(project.grade)?;
        }
        Ok(recipe)
    }

    fn identity(&self) -> ui::ToolIdentity<'static> {
        let edit = self.edit.borrow();
        ui::ToolIdentity {
            icon: match edit.kind {
                Kind::Linear => ui::icons::Icon::LinearGradient,
                Kind::Radial => ui::icons::Icon::RadialGradient,
            },
            title: match (edit.kind, edit.creating()) {
                (Kind::Linear, true) => "New linear gradient",
                (Kind::Radial, true) => "New radial gradient",
                (Kind::Linear, false) => "Linear gradient",
                (Kind::Radial, false) => "Radial gradient",
            },
        }
    }
}

fn refresh(state: &RefCell<MaskEdit>, editor: &mut Editor) -> bool {
    let edit = state.borrow();
    let Some(id) = edit.target else {
        return true;
    };
    let current = editor.selected_mask().is_some_and(|layer| {
        editor.adjustment_layer_target() == adjustment_layers::Target::Layer(id)
            && matches!(
                (edit.kind, layer.mask),
                (Kind::Linear, AdjustmentLayerCoverage::Linear { .. })
                    | (Kind::Radial, AdjustmentLayerCoverage::Radial { .. })
            )
    });
    if !current {
        drop(edit);
        editor.end_tool();
    }
    current
}

pub(super) fn finish(state: &RefCell<MaskEdit>, editor: &mut Editor) {
    let edit = state.borrow();
    if edit
        .gesture
        .as_ref()
        .and_then(|gesture| gesture.mask)
        .is_none()
    {
        drop(edit);
        state.borrow_mut().cancel_gesture();
        return;
    }
    let result = editor.accept_mask(&edit);
    drop(edit);
    match result {
        Ok(id) => {
            {
                let mut edit = state.borrow_mut();
                edit.target = Some(id);
                edit.cancel_gesture();
            }
            editor.select_adjustment_layer(adjustment_layers::Target::Layer(id));
            editor
                .status
                .set(format!("{} selected", state.borrow().kind.title()));
        }
        Err(error) => {
            editor.status.set(format!("Mask rejected: {error}"));
            let mut edit = state.borrow_mut();
            edit.cancel_gesture();
            edit.error = Some(match error {
                Error::InvalidParameter("mask geometry changed") => {
                    "The gradient changed during the drag. Adjust it again.".into()
                }
                Error::InvalidParameter("unknown adjustment-layer ID") => {
                    "This gradient was removed.".into()
                }
                Error::InvalidParameter(reason) => format!("Gradient not applied: {reason}."),
                _ => "Could not apply the gradient.".into(),
            });
        }
    }
    refresh(state, editor);
}

impl tool::WorkspaceTool for MaskTool {
    fn presentation(&self, editor: &Editor) -> tool::Presentation {
        let edit = self.edit.borrow();
        tool::Presentation {
            identity: self.identity(),
            actions: if edit.creating() {
                tool::Actions::Cancel
            } else {
                tool::Actions::Done
            },
            warning: edit.error.clone(),
            guidance: editing_blocker(editor).or_else(|| {
                edit.creating().then_some(match edit.kind {
                    Kind::Linear => "Drag from full effect to zero effect.",
                    Kind::Radial => "Drag outward from the centre.",
                })
            }),
            help: editing_blocker(editor).unwrap_or_else(|| match (edit.creating(), edit.kind) {
                (true, Kind::Linear) => {
                    "Drag from full effect toward the fade. Release to create the layer."
                }
                (true, Kind::Radial) => {
                    "Drag outward from the centre. Release to create the layer."
                }
                (false, kind) => kind.help(),
            }),
            navigation_help: None,
            fit_label: "Fit",
            inspection: Default::default(),
        }
    }

    fn drawer(
        &mut self,
        _body: &mut ui::DrawerBody<'_>,
        editor: &mut Editor,
        _cx: &UiContext<'_, Editor>,
    ) {
        refresh(&self.edit, editor);
    }

    fn canvas(
        &mut self,
        canvas: &mut crate::canvas::Canvas<'_>,
        selected: Option<Composition>,
        editor: &mut Editor,
        cx: &UiContext<'_, Editor>,
    ) -> Option<CanvasLayout> {
        let current = refresh(&self.edit, editor);

        if !current {
            self.edit.borrow_mut().cancel_gesture();
            return Some(editor.show_photograph(canvas, selected?, cx));
        }
        let composition = selected?;
        let (pressed, released, down, space, origin, point) = canvas.ui.input(|input| {
            (
                input.pointer.button_pressed(egui::PointerButton::Primary),
                input.pointer.button_released(egui::PointerButton::Primary),
                input.pointer.button_down(egui::PointerButton::Primary),
                input.key_down(egui::Key::Space),
                input.pointer.press_origin(),
                input.pointer.interact_pos(),
            )
        });
        let active = editing_blocker(editor).is_none();
        let allowed = active && canvas.ui.is_enabled() && !editor.interaction_blocked();
        let captured = self.edit.borrow().dragging();
        if captured && (!allowed || !down && !released) {
            self.edit.borrow_mut().cancel_gesture();
            editor.status.set("Mask gesture cancelled");
        }
        let captured = self.edit.borrow().dragging();
        let mut viewport = editor.document.viewer.viewport();
        let layout = canvas.layout(&mut viewport, composition);
        let interested = allowed && {
            let edit = self.edit.borrow();
            captured
                || edit.creating()
                || origin.filter(|_| down).or(point).is_some_and(|point| {
                    editor
                        .selected_mask()
                        .is_some_and(|layer| hits(layer.mask, layout, point))
                })
        };
        let (layout, panning) = if interested {
            canvas.navigate_explicit(&mut viewport, layout)
        } else {
            canvas.navigate(&mut viewport, layout)
        };
        editor.document.viewer.set_viewport(viewport);
        if allowed && !panning {
            if pressed
                && !space
                && interested
                && canvas.response.is_pointer_button_down_on()
                && let Some(origin) = origin.filter(|point| layout.canvas.contains(*point))
            {
                let mut edit = self.edit.borrow_mut();
                edit.begin_drag(
                    layout,
                    origin,
                    editor.selected_mask().map(|layer| layer.mask),
                );
                edit.error = None;
            }
            if let Some(point) = point {
                let mut edit = self.edit.borrow_mut();
                if edit.dragging() {
                    edit.update(layout, point);
                    canvas.ui.ctx().request_repaint();
                }
            }
            if released && self.edit.borrow().dragging() {
                finish(&self.edit, editor);
            }
        }
        if active {
            let photograph = self.photograph(&editor.document);
            editor.paint_photograph(canvas, layout.view(), photograph, cx);
            self.edit.borrow().paint(
                canvas.ui,
                layout,
                editor.selected_mask(),
                editor.document.visit.adjustment_layers.show_coverage,
            );
            if interested && !panning && !space && canvas.response.hovered() {
                canvas.ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            }
        } else {
            editor.paint_canvas(canvas, layout.view(), cx);
        }
        Some(layout)
    }

    fn action(&mut self, action: tool::Action, editor: &mut Editor, _cx: &UiContext<'_, Editor>) {
        if matches!(action, tool::Action::Dismiss) {
            editor.status.set(if self.edit.borrow().creating() {
                "Mask creation cancelled"
            } else {
                "Mask editing finished"
            });
            editor.end_tool();
        }
    }
}
