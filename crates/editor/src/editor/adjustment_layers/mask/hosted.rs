use super::*;

impl<T: ?Sized> MaskTool<T> {
    fn photograph(&self) -> Result<crate::image_recipe::ImageRecipe, Error> {
        let mut recipe = self.stack.viewer.photograph()?;
        let project = self.stack.effective()?;
        let source = project.source(self.stack.id().ok_or(Error::Cancelled)?)?;
        if let Some(preview) = self.edit.borrow().preview_source(source) {
            recipe.grade = preview.grade_snapshot().with_project_grade(project.grade)?;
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

fn refresh<T: ?Sized>(
    state: &RefCell<MaskEdit>,
    stack: &Stack,
    installation: &tool::Installation<T>,
) -> bool {
    let edit = state.borrow();
    let current = match edit.target {
        None => stack.id().is_some(),
        Some(id) => {
            stack.target() == Target::Layer(id)
                && selected_mask(stack).is_some_and(|layer| Kind::of(layer.mask) == Some(edit.kind))
        }
    };
    if !current {
        installation.dismiss();
    }
    current
}

pub(super) fn finish<T: ?Sized>(
    state: &RefCell<MaskEdit>,
    stack: &Stack,
    installation: &tool::Installation<T>,
    status: &status::Handle,
) {
    let mut edit = state.borrow_mut();
    let Some(_) = edit.gesture.as_ref().and_then(|gesture| gesture.mask) else {
        edit.cancel_gesture();
        return;
    };
    let result = edit.accept(stack);
    edit.cancel_gesture();
    match result {
        Ok(id) => {
            edit.target = Some(id);
            stack.select(Target::Layer(id));
            status.set(format!("{} selected", edit.kind.title()));
        }
        Err(error) => {
            status.set(format!("Mask rejected: {error}"));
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
    drop(edit);
    refresh(state, stack, installation);
}

impl<T: ?Sized + 'static> tool::Tool for MaskTool<T> {
    fn presentation(&self) -> tool::Presentation {
        let blocker = self.stack.mask_blocker.get();
        let edit = self.edit.borrow();
        tool::Presentation {
            identity: self.identity(),
            actions: if edit.creating() {
                tool::Actions::Cancel
            } else {
                tool::Actions::Done
            },
            warning: edit.error.clone(),
            guidance: blocker.or_else(|| {
                edit.creating().then_some(match edit.kind {
                    Kind::Linear => "Drag from full effect to zero effect.",
                    Kind::Radial => "Drag outward from the centre.",
                })
            }),
            help: blocker.unwrap_or_else(|| match (edit.creating(), edit.kind) {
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

    fn drawer(&mut self, _: &mut ui::DrawerBody<'_>, _: &context::Context<'_>) {
        refresh(&self.edit, &self.stack, &self.installation);
    }

    fn roll_preview(&self) -> tool::RollPreview {
        Default::default()
    }

    fn canvas(
        &mut self,
        canvas: &mut crate::canvas::Canvas<'_>,
        cx: &context::Context<'_>,
    ) -> Option<canvas::Paint> {
        let current = refresh(&self.edit, &self.stack, &self.installation);
        if !current && self.stack.id().is_none() {
            return None;
        }
        let viewer = &self.stack.viewer;
        let composition = viewer.drawable_composition()?;
        if !current {
            let layout = viewer.navigate(canvas, composition)?;
            let displayed = viewer.paint(canvas, layout.view(), &cx.executor());
            return Some(canvas::Paint { layout, displayed });
        }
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
        let active = self.stack.mask_blocker.get().is_none();
        let allowed = active && canvas.ui.is_enabled() && !cx.has_modal();
        let captured = self.edit.borrow().dragging();
        if captured && (!allowed || !down && !released) {
            self.edit.borrow_mut().cancel_gesture();
            cx.status("Mask gesture cancelled");
        }
        let captured = self.edit.borrow().dragging();
        let mut viewport = viewer.viewport()?;
        let layout = canvas.layout(&mut viewport, composition);
        let interested = allowed && {
            let edit = self.edit.borrow();
            captured
                || edit.creating()
                || origin.filter(|_| down).or(point).is_some_and(|point| {
                    selected_mask(&self.stack).is_some_and(|layer| hits(layer.mask, layout, point))
                })
        };
        let (layout, panning) = if interested {
            canvas.navigate_explicit(&mut viewport, layout)
        } else {
            canvas.navigate(&mut viewport, layout)
        };
        viewer.set_viewport(viewport);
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
                    selected_mask(&self.stack).map(|layer| layer.mask),
                );
                edit.error = None;
            }
            if let Some(point) = point {
                let mut edit = self.edit.borrow_mut();
                if edit.dragging() {
                    edit.update(layout, point);
                    drop(edit);
                    canvas.ui.ctx().request_repaint();
                }
            }
            if released && self.edit.borrow().dragging() {
                finish(
                    &self.edit,
                    &self.stack,
                    &self.installation,
                    &cx.status_handle(),
                );
            }
        }
        let displayed = if active {
            viewer.paint_photograph(canvas, layout.view(), self.photograph(), &cx.executor())
        } else {
            viewer.paint(canvas, layout.view(), &cx.executor())
        };
        if active {
            self.edit.borrow().paint(
                canvas.ui,
                layout,
                selected_mask(&self.stack),
                self.stack.show_coverage.get(),
            );
            if interested && !panning && !space && canvas.response.hovered() {
                canvas.ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            }
        }
        Some(canvas::Paint { layout, displayed })
    }

    fn action(&mut self, action: tool::Action, cx: &context::Context<'_>) -> tool::Outcome {
        if action != tool::Action::Dismiss {
            return tool::Outcome::Stay;
        }
        cx.status(if self.edit.borrow().creating() {
            "Mask creation cancelled"
        } else {
            "Mask editing finished"
        });
        tool::Outcome::Finish
    }
}
