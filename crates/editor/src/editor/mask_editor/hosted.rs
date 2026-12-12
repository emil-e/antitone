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

    fn refresh(&mut self, editor: &mut Editor) -> bool {
        let edit = self.edit.borrow();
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

    pub(super) fn finish(&mut self, editor: &mut Editor) {
        let edit = self.edit.borrow();
        if edit
            .gesture
            .as_ref()
            .and_then(|gesture| gesture.mask)
            .is_none()
        {
            drop(edit);
            self.edit.borrow_mut().cancel_gesture();
            return;
        }
        let result = editor.accept_mask(&edit);
        drop(edit);
        match result {
            Ok(id) => {
                {
                    let mut edit = self.edit.borrow_mut();
                    edit.target = Some(id);
                    edit.cancel_gesture();
                }
                editor.select_adjustment_layer(adjustment_layers::Target::Layer(id));
                editor.status = format!("{} selected", self.edit.borrow().kind.title());
            }
            Err(error) => {
                editor.status = format!("Mask rejected: {error}");
                let mut edit = self.edit.borrow_mut();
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
        self.refresh(editor);
    }
}

impl tool::Tool for MaskTool {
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

    fn drawer(&mut self, ui: &mut egui::Ui, editor: &mut Editor, _cx: &UiContext<'_, Editor>) {
        if !self.refresh(editor) {
            return;
        }
        let edit = self.edit.borrow();
        if let Some(hint) = editing_blocker(editor) {
            ui.small(hint);
        } else if edit.creating() {
            ui.small(match edit.kind {
                Kind::Linear => "Drag to draw a linear gradient.",
                Kind::Radial => "Drag to draw a radial gradient.",
            });
        }
    }

    fn canvas(
        &mut self,
        viewer: &mut canvas::Viewer<'_>,
        editor: &mut Editor,
        cx: &UiContext<'_, Editor>,
    ) -> Option<CanvasLayout> {
        let current = self.refresh(editor);
        viewer.show(self, editor, cx, |tool, surface, editor, cx| {
            if !current {
                tool.edit.borrow_mut().cancel_gesture();
                return surface.photograph(editor, cx);
            }
            let mut canvas = surface.selected()?;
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
            let captured = tool.edit.borrow().dragging();
            if captured && (!allowed || !down && !released) {
                tool.edit.borrow_mut().cancel_gesture();
                editor.status = "Mask gesture cancelled".into();
            }
            let captured = tool.edit.borrow().dragging();
            let rect = canvas.response.rect;
            let composition = canvas.composition;
            let ppp = canvas.ui.ctx().pixels_per_point();
            let relayout =
                |viewport: &mut Viewport| viewport.layout_composition(rect, composition, ppp);
            let layout = canvas.layout(&mut editor.active_canvas_mut().viewport, relayout);
            let interested = allowed && {
                let edit = tool.edit.borrow();
                captured
                    || edit.creating()
                    || origin.filter(|_| down).or(point).is_some_and(|point| {
                        editor
                            .selected_mask()
                            .is_some_and(|layer| hits(layer.mask, layout, point))
                    })
            };
            let (layout, panning) = {
                let mut response = canvas.response.clone();
                if interested {
                    navigation::consume_primary(&mut response);
                }
                navigation::navigate_view(
                    &mut editor.active_canvas_mut().viewport,
                    canvas.ui,
                    &response,
                    layout,
                    relayout,
                )
            };
            if allowed && !panning {
                if pressed
                    && !space
                    && interested
                    && canvas.response.is_pointer_button_down_on()
                    && let Some(origin) = origin.filter(|point| layout.canvas.contains(*point))
                {
                    let mut edit = tool.edit.borrow_mut();
                    edit.begin_drag(
                        layout,
                        origin,
                        editor.selected_mask().map(|layer| layer.mask),
                    );
                    edit.error = None;
                }
                if let Some(point) = point {
                    let mut edit = tool.edit.borrow_mut();
                    if edit.dragging() {
                        edit.update(layout, point);
                        canvas.ui.ctx().request_repaint();
                    }
                }
                if released && tool.edit.borrow().dragging() {
                    tool.finish(editor);
                }
            }
            canvas.paint_image(editor, layout, false, cx);
            if active {
                tool.edit.borrow().paint(
                    canvas.ui,
                    layout,
                    editor.selected_mask(),
                    editor.document.visit.adjustment_layers.show_coverage,
                );
                if interested && !panning && !space && canvas.response.hovered() {
                    canvas.ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
                }
            }
            Some(layout)
        })
    }

    fn action(&mut self, action: tool::Action, editor: &mut Editor, _cx: &UiContext<'_, Editor>) {
        if matches!(action, tool::Action::Dismiss) {
            editor.status = if self.edit.borrow().creating() {
                "Mask creation cancelled".into()
            } else {
                "Mask editing finished".into()
            };
            editor.end_tool();
        }
    }
}
