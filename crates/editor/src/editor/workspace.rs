//! Compose the editor surfaces and arbitrate their input in one UI pass.

use super::{
    Editor, UiContext, menu, photo_grade, project_grade, scopes::Slot as ScopeSlot, ui, viewer_ui,
};
use crate::platform::menu::Action;
use std::time::Duration;

mod tools;

impl Editor {
    pub(in crate::editor) fn begin_control_pass(&mut self, interrupted: bool) {
        self.document.control.begin_pass(interrupted);
        self.document.visit.grade_control.begin_pass(interrupted);
        self.document
            .visit
            .adjustment_layers
            .begin_pass(interrupted);
        self.begin_gamma_pass(interrupted);
    }

    pub(in crate::editor) fn end_control_pass(&mut self, released: bool) {
        let writer = self.document.editing.writer();
        let status = self.status.handle();
        self.document.control.end_pass(released, &writer, &status);
        self.document
            .visit
            .grade_control
            .end_pass(released, &writer, &status);
        self.document
            .visit
            .adjustment_layers
            .end_pass(released, &status);
        self.end_gamma_pass(released);
    }

    pub(super) fn draw_ui(&mut self, ui: &mut egui::Ui, cx: &UiContext<'_, Self>) {
        let context = ui.ctx().clone();
        self.activities.set_context(&context);
        self.workspace_input.set_context(&context);
        if self.allow_close {
            context.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let dropped_scans = self.take_dropped_scans(&context).filter(|_| {
            !self.text_input_pending(ui)
                && !ui.input(|input| input.viewport().close_requested())
                && !self
                    .menus
                    .pending
                    .iter()
                    .any(|action| matches!(action, Action::Close | Action::Quit))
        });
        if !self.started {
            self.started = true;
            ui::configure_branding(ui);
            ui::configure_fonts(&context);
            // A drop can arrive before the first paint. No controls need to commit yet.
            if let Some(paths) = dropped_scans {
                self.import_dropped_scans(paths, cx);
            }
            // Named font families become available at the start of the next pass.
            context.request_discard("Initialize editor typography");
            return;
        }

        // Egui can close a popup or clear focus before later handlers see the same Escape.
        let popup_was_open = egui::Popup::is_any_open(&context);
        let text_focus_id = ui.id().with("editor-text-focus");
        let text_was_focused =
            context.data(|data| data.get_temp::<bool>(text_focus_id).unwrap_or(false));
        let panel_escape_available = !popup_was_open
            && !(self.menus.text_focused && ui.input(|input| input.key_pressed(egui::Key::Escape)));

        let (interrupted, released) = ui.input(|input| {
            let arrows = [
                egui::Key::ArrowUp,
                egui::Key::ArrowDown,
                egui::Key::ArrowLeft,
                egui::Key::ArrowRight,
            ];
            let released = input.pointer.primary_released()
                || arrows.iter().any(|key| input.key_released(*key));
            (
                ui::control_interrupted(input),
                released
                    && !input.pointer.primary_down()
                    && !arrows.iter().any(|key| input.key_down(*key)),
            )
        });
        self.begin_control_pass(interrupted);
        self.update_fullscreen(&context);
        let command = self.take_menu_command(ui);
        if self.interaction_blocked() {
            context.request_repaint_after(Duration::from_millis(50));
        }
        if !self.welcome {
            self.workspace_shortcuts(ui, cx, popup_was_open, text_was_focused);
        }

        let was_dirty = self.document.dirty();
        self.disable_blocked_workspace(ui);
        let return_requested = self.fullscreen.is_none() && self.workspace_header(ui);
        if return_requested
            || command.is_some_and(|command| !self.menu_targets_text(command.action))
            || dropped_scans
                .as_ref()
                .is_some_and(|paths| !paths.is_empty())
        {
            ui::surrender_keyboard_focus(&context);
        }

        self.workspace_status(ui);
        if self.welcome {
            self.end_control_pass(released);
            self.show_welcome(ui, panel_escape_available, cx);
        } else {
            self.show_workspace(ui, command, released, cx);
        }
        let text_focused = context.text_edit_focused();
        context.data_mut(|data| data.insert_temp(text_focus_id, text_focused));
        if self.document.dirty() != was_dirty {
            context.request_repaint();
        }

        let dismiss_panel = self.application_panel(&context, panel_escape_available);
        // A workspace control may have opened a dialog or started a transaction.
        if command.is_none_or(|command| self.menu_command_available(command)) {
            if return_requested && !command.is_some_and(menu::Command::is_file) {
                self.queue_external_return(cx);
            } else if let Some(command) = command {
                self.run_menu_command(command, &context, cx);
            } else if dismiss_panel {
                self.dismiss_application_panel(&context);
            }
        }
        // Let focused fields and earlier commands finish before import reserves input.
        if let Some(paths) = dropped_scans {
            self.import_dropped_scans(paths, cx);
            context.request_repaint();
        }
        self.show_document_overlays(&context, cx, !popup_was_open);

        if self.allow_close {
            context.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.menus.text_focused = context.text_edit_focused();
        self.menus.history_input_blocked =
            egui::Popup::is_any_open(&context) || ui.input(|input| input.pointer.any_down());
    }

    fn show_workspace(
        &mut self,
        ui: &mut egui::Ui,
        command: Option<menu::Command>,
        released: bool,
        cx: &UiContext<'_, Self>,
    ) {
        let strip_demand = self.show_filmstrip(ui, cx);
        self.disable_blocked_workspace(ui);
        let scope_slot = self.show_inspector(ui, cx);
        self.end_control_pass(released);
        self.correction_feedback();
        if !self.input().ready() {
            self.document.view().set_source(true);
        }
        let menu_zoom = command.and_then(|command| viewer_ui::menu_zoom(command.action));
        let mut demand = self.show_viewer(ui, menu_zoom, cx);
        demand.append(strip_demand);
        demand.publish_demand(self, ui.ctx(), cx);
        self.paint_scope(scope_slot);
    }

    fn workspace_shortcuts(
        &mut self,
        ui: &mut egui::Ui,
        cx: &UiContext<'_, Self>,
        popup_was_open: bool,
        text_was_focused: bool,
    ) {
        let workspace_available = !self.workspace_input.is_blocked();
        if self
            .document
            .roll_order
            .handle_drag_shortcuts(ui.ctx(), workspace_available)
        {
            return;
        }

        self.fullscreen_shortcuts(ui, text_was_focused, !popup_was_open);
        if !self.workspace_input.shortcuts_allowed(ui.ctx())
            || (text_was_focused && ui.input(|input| input.key_pressed(egui::Key::Escape)))
        {
            return;
        }

        if ui.memory(|memory| {
            memory
                .focused()
                .is_none_or(|id| Some(id) == self.canvas_frame.input_id)
        }) {
            self.select_active_shortcut(ui.ctx());
            self.tool_shortcuts(ui, cx);
            if !self.showing_lightbox() {
                self.roll_navigation_shortcut(ui.ctx(), cx);
            }
        }
    }

    pub(super) fn disable_blocked_workspace(&self, ui: &mut egui::Ui) {
        if self.workspace_input.is_blocked() {
            ui.disable();
        }
    }

    pub(super) fn workspace_header(&self, ui: &mut egui::Ui) -> bool {
        ui::app_header(ui, |ui| self.external_return_button(ui))
    }

    fn workspace_status(&self, ui: &mut egui::Ui) {
        let view = self.activities.view();
        let footer = ui::status_footer(
            ui,
            |ui| {
                if let Some(modal) = view.as_ref().filter(|view| view.modal) {
                    ui.add(egui::Label::new(&modal.title).truncate());
                } else if let Some(hint) = self.scan_drop_hint(ui.ctx()) {
                    ui.add(egui::Label::new(hint).truncate());
                } else if let Some((status, error)) = self.preview_status() {
                    status.compact(ui).on_hover_text(error.to_string());
                } else {
                    let status = self.status.get();
                    ui.add(egui::Label::new(&status).truncate())
                        .on_hover_text(status);
                }
            },
            view.as_ref().and_then(|view| view.footer_activity()),
        );
        if footer.inner
            && let Some(view) = view
        {
            view.request_cancel();
        }
    }

    fn show_document_overlays(
        &mut self,
        context: &egui::Context,
        cx: &UiContext<'_, Self>,
        escape_available: bool,
    ) {
        if self.dialogs.is_open() {
            self.dialogs.paint(context, escape_available);
            return;
        }

        self.export_dialogs(context, escape_available, cx);
        if self.dialogs.is_open() {
            // The export form submitted a decision after the dialog check.
            context.request_repaint();
        } else {
            self.activities.modal(
                context,
                egui::Id::new("working-document"),
                escape_available && !self.menus.text_focused,
            );
        }
    }

    fn show_inspector(&mut self, ui: &mut egui::Ui, cx: &UiContext<'_, Self>) -> Option<ScopeSlot> {
        if self.fullscreen.is_some() {
            return None;
        }
        // The fixed name column and balance wheel set the useful minimum width.
        egui::Panel::right("controls")
            .default_size(360.)
            .min_size(270.)
            .show(ui, |ui| self.inspector_contents(ui, cx))
            .inner
    }

    pub(super) fn update_mask_access(&self) {
        let reason = if self.inspector_tab != ui::InspectorTab::Photo {
            Some("Return to Photo to edit the gradient.")
        } else if self.document.view().showing_source() {
            Some("Switch to the positive view to edit the gradient.")
        } else {
            None
        };
        self.document
            .visit
            .adjustment_layers
            .set_mask_blocker(reason);
    }

    pub(super) fn enter_mask_view(&mut self) {
        self.enter_tool_view();
        self.document.view().set_source(false);
        self.inspector_tab = ui::InspectorTab::Photo;
    }

    pub(super) fn adjustment_layer_controls(
        &mut self,
        ui: &mut egui::Ui,
        cx: &UiContext<'_, Self>,
    ) {
        let context = self.context(cx);
        if self
            .document
            .visit
            .adjustment_layers
            .show(ui, &context, &self.workspace_input)
        {
            self.enter_mask_view();
        }
        self.disable_blocked_workspace(ui);
        let visit = &mut self.document.visit;
        let pick = photo_grade::show(
            ui,
            &mut visit.grade_control,
            visit.adjustment_layers.selected(),
            &context.status_handle(),
        );
        if pick && self.prepare_tool() {
            let task = self
                .white_balance()
                .start_layer(&context, &self.document.visit.adjustment_layers);
            self.retain_photo_interaction(task);
        }
    }

    pub(super) fn inspector_contents(
        &mut self,
        ui: &mut egui::Ui,
        cx: &UiContext<'_, Self>,
    ) -> Option<ScopeSlot> {
        self.update_mask_access();
        ui::inspector_spacing(ui);
        // The inspector column width is authoritative; content must not widen the panel.
        let inspector_width = ui.available_width();
        ui.set_width(inspector_width);
        ui::restore_expansion(ui.ctx(), self.preferences.sections.clone());
        let show_scopes = !self.showing_lightbox();
        let scope_slot = if show_scopes {
            self.scope_panel(ui)
        } else {
            None
        };

        let drawer_action = if self.has_hosted_tool() {
            if show_scopes {
                ui.add_space(8.);
            }
            // The action header sits flush against the scrolling end of the drawer.
            let gap = ui.spacing().item_spacing.y;
            ui.spacing_mut().item_spacing.y = 0.;
            let action = self.hosted_drawer_header(ui);
            ui.spacing_mut().item_spacing.y = gap;
            action
        } else {
            None
        };
        let drawer_painter = ui.painter().with_clip_rect(ui.available_rect_before_wrap());
        let mut scroll = egui::ScrollArea::vertical().id_salt("inspector");
        if self.take_drawer_reveal() {
            scroll = scroll.vertical_scroll_offset(0.);
        }
        scroll.show(ui, |ui| {
            let drawer_enabled = self.document.tools.owns_current() || !self.interaction_blocked();
            self.hosted_drawer(ui, cx, drawer_enabled, &drawer_painter);

            if let Some(action) = drawer_action {
                self.dispatch_tool(action, cx);
                ui.ctx().request_repaint();
            }

            let previous_tab = self.inspector_tab;
            ui::inspector_tabs(ui, &mut self.inspector_tab);
            if self.inspector_tab != previous_tab {
                ui.ctx().request_repaint();
            }

            ui.push_id(self.inspector_tab, |ui| {
                use ui::InspectorTab::{Conversion, Photo, Project, Rendering};
                match self.inspector_tab {
                    Conversion => self.conversion_controls(ui, cx),
                    Photo => self.adjustment_layer_controls(ui, cx),
                    Project => {
                        self.disable_blocked_workspace(ui);
                        project_grade::show(
                            ui,
                            &mut self.document.control,
                            &self.document.editing.writer(),
                            &self.status.handle(),
                        );
                    }
                    Rendering => self.rendering_controls(ui, cx),
                }
            });
        });

        self.preferences.sections = ui::collect_expansion(ui.ctx());
        self.preferences.scopes_visible = self.scopes.visible;
        self.preferences.scope_height_ratio = self.scopes.height_ratio;
        scope_slot
    }
}
