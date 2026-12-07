use super::*;

impl tool::Tool for Review {
    fn presentation(&self, editor: &Editor) -> tool::Presentation {
        tool::Presentation {
            identity: ui::ToolIdentity {
                icon: ui::icons::Icon::FindDust,
                title: "Find dust",
            },
            actions: if let Phase::Choosing(choice) = &*self.phase.borrow() {
                let n = Self::checked(&choice.candidates, self.sensitivity).count();
                tool::Actions::Confirm(tool::Primary {
                    label: format!("Create {n} repair{}", if n == 1 { "" } else { "s" }).into(),
                    enabled: n > 0 && self.same_frame(editor),
                })
            } else {
                tool::Actions::Cancel
            },
            warning: None,
            help: "Select a patch to inspect it at 100%. Click an outline to reveal its patch without moving the view. Unchecked suggestions stay out of the repair batch. Hold H to hide outlines.",
            navigation_help: None,
            fit_label: "Fit",
        }
    }
    fn drawer(&mut self, ui: &mut egui::Ui, editor: &mut Editor, cx: &UiContext<'_, Editor>) {
        self.show_candidates(ui, editor, cx);
    }
    fn canvas(
        &mut self,
        viewer: &mut canvas::Viewer<'_>,
        editor: &mut Editor,
        cx: &UiContext<'_, Editor>,
    ) -> Option<crate::viewport::CanvasLayout> {
        viewer.show(
            self,
            editor,
            cx,
            Editor::photograph_controls,
            |tool, surface, editor, cx| {
                let mut canvas = surface.selected()?;
                let composition = canvas.composition;
                let rect = canvas.response.rect;
                let ppp = canvas.ui.ctx().pixels_per_point();
                let layout_at =
                    |viewport: &mut Viewport| viewport.layout_composition(rect, composition, ppp);
                let viewport = &mut editor.active_canvas_mut().viewport;
                tool.inspect(viewport, composition);
                let layout = canvas.layout(viewport, layout_at);
                let mut phase = tool.phase.borrow_mut();
                let mut choice = match &mut *phase {
                    Phase::Choosing(choice)
                        if tool.outlines
                            && tool.composition == composition
                            && !canvas.ui.input(|i| i.key_down(egui::Key::H)) =>
                    {
                        Some(choice)
                    }
                    _ => None,
                };
                let project = |choice: &Choosing, layout: crate::viewport::CanvasLayout| {
                    let radius = if tool.trial {
                        24. * layout.scale
                    } else {
                        (80. * layout.scale).max(8.)
                    };
                    locations::project(&choice.candidates, tool.sensitivity, layout, radius)
                };
                let pointer = canvas.response.hover_pos().filter(|_| {
                    canvas.ui.is_enabled() && !canvas.ui.input(|i| i.key_down(egui::Key::Space))
                });
                let mut markers = choice
                    .as_deref()
                    .map(|c| project(c, layout))
                    .unwrap_or_default();
                let mut nav = canvas.response.clone();
                let hit = |markers: &[locations::Location],
                           layout: crate::viewport::CanvasLayout| {
                    pointer
                        .filter(|&p| layout.image.intersect(rect).contains(p))
                        .and_then(|p| locations::pick(markers, p))
                };
                let mut hovered = hit(&markers, layout);
                if nav.clicked_by(egui::PointerButton::Primary)
                    && let (Some(i), Some(choice)) = (hovered, choice.as_deref_mut())
                {
                    let item = &mut choice.candidates[i];
                    tool.selected = Some(item.point);
                    tool.reveal_selected = true;
                    if canvas.ui.input(|i| i.modifiers.alt) {
                        item.checked = false;
                        markers.retain(|loc| loc.index != i);
                    }
                    navigation::consume_primary(&mut nav);
                }
                let previous_image = layout.image;
                let (layout, panning) =
                    navigation::navigate_view(viewport, canvas.ui, &nav, layout, layout_at);
                canvas.paint_image(editor, layout, false, cx);
                if let Some(choice) = choice {
                    if layout.image != previous_image {
                        markers = project(choice, layout);
                        hovered = hit(&markers, layout);
                    }
                    if panning {
                        hovered = None;
                    } else if hovered.is_some() {
                        canvas
                            .ui
                            .ctx()
                            .set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    let painter = canvas
                        .ui
                        .painter()
                        .with_clip_rect(layout.image.intersect(rect));
                    // Draw the hit target last so a neighbour cannot obscure its highlight.
                    if let Some(i) = hovered.and_then(|i| markers.iter().position(|m| m.index == i))
                    {
                        markers[i..].rotate_left(1);
                    }
                    for loc in markers {
                        let selected = tool.selected == Some(choice.candidates[loc.index].point);
                        let over = hovered == Some(loc.index);
                        let color = if selected || over {
                            canvas.ui.visuals().selection.stroke.color
                        } else {
                            egui::Color32::WHITE
                        };
                        loc.paint(
                            &painter,
                            color,
                            if over {
                                3.5
                            } else if selected {
                                2.5
                            } else {
                                1.
                            },
                        );
                    }
                }
                Some(layout)
            },
        )
    }
    fn action(&mut self, action: tool::Action, editor: &mut Editor, cx: &UiContext<'_, Editor>) {
        if action == tool::Action::Primary {
            self.approve(editor, cx);
        } else {
            editor.end_tool();
            editor.status = "Dust review closed; no repairs created".into();
        }
    }
}
