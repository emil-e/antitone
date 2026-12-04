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
            help: "Select a patch to inspect it at 100%. Uncheck a suggestion to omit it from the repair batch. Hold H to hide location rings.",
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
                let (layout, _) = navigation::navigate_view(
                    viewport,
                    canvas.ui,
                    canvas.response,
                    layout,
                    layout_at,
                );
                canvas.paint_image(editor, layout, false, cx);
                if tool.composition == composition
                    && !canvas.ui.input(|i| i.key_down(egui::Key::H))
                    && let Phase::Choosing(Choosing { candidates, .. }) = &*tool.phase.borrow()
                {
                    let painter = canvas
                        .ui
                        .painter()
                        .with_clip_rect(layout.image.intersect(rect));
                    // The annulus identifies a location, not the healing footprint. Keep its centre clear at native scale and its minimum size readable at fit.
                    let radius = (80. * layout.scale).max(8.);
                    for c in candidates[..visible_count(candidates, tool.sensitivity)]
                        .iter()
                        .filter(|c| c.checked)
                    {
                        let center =
                            screen_source_point(layout, c.point.map(|v| f64::from(v) + 0.5));
                        let selected = Some(c.point) == tool.selected;
                        let color = if selected {
                            canvas.ui.visuals().selection.stroke.color
                        } else {
                            egui::Color32::WHITE
                        };
                        painter.circle_stroke(
                            center,
                            radius,
                            egui::Stroke::new(if selected { 4. } else { 3. }, egui::Color32::BLACK),
                        );
                        painter.circle_stroke(
                            center,
                            radius,
                            egui::Stroke::new(if selected { 2.5 } else { 1. }, color),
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
