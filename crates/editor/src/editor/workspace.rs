//! Compose the editor surfaces and arbitrate their input in one UI pass.

use super::{
    Editor, FileAction, UiContext, filmstrip, menu, project_grade, roll_panel, roll_selection,
    scopes::Slot as ScopeSlot, ui, viewer_ui,
};
use crate::platform::menu::Action;
use std::time::Duration;

mod tools;

impl Editor {
    pub(super) fn draw_ui(&mut self, ui: &mut egui::Ui, cx: &UiContext<'_, Self>) {
        let context = ui.ctx().clone();
        self.activities.set_context(&context);
        self.workspace_input.set_context(&context);
        if self.document.files.allow_close() {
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

        let pass = self.widgets.pass(self.context(cx), &self.workspace_input);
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
            drop(pass);
            self.show_welcome(ui, panel_escape_available, cx);
        } else {
            self.show_workspace(ui, command, pass, cx);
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

        if self.document.files.allow_close() {
            context.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.menus.text_focused = context.text_edit_focused();
        self.menus.history_input_blocked =
            egui::Popup::is_any_open(&context) || ui.input(|input| input.pointer.any_down());
    }

    pub(super) fn thumbnail_pass<'s>(
        &self,
        context: &egui::Context,
        preview: super::thumbnails::Preview,
        cx: &UiContext<'s, Self>,
    ) -> super::thumbnails::Pass<'s> {
        self.document.thumbnails.pass(
            preview,
            &self.display,
            super::thumbnails::View {
                active: self.document.selection().active(),
                viewing: self.document.view().viewing(),
                correction: self.document.correction.handle(self.correction_cache()),
            },
            context,
            cx.executor(),
        )
    }

    pub(super) fn show_roll_panel(
        &mut self,
        ui: &mut egui::Ui,
        cx: &UiContext<'_, Self>,
        thumbnails: &mut super::thumbnails::Pass<'_>,
        preview: &super::tool::RollPreview,
    ) {
        if self.fullscreen.is_some() {
            self.document.filmstrip.cancel_drag();
            return;
        }
        let context = self.context(cx);
        let can_add = self.file_command_available();
        let can_remove = !self.editing();
        let (toolbar, response) =
            roll_panel::show(ui, &mut self.preferences.filmstrip_height, |ui, layout| {
                let can_sort = !self.document.filmstrip.dragging()
                    && self.document.roll_order.available(&context);
                let toolbar = roll_panel::toolbar(ui, can_add, can_sort);
                let strip = self.document.filmstrip.show(
                    ui,
                    &mut self.document.viewer,
                    thumbnails,
                    &self.workspace_input,
                    &context,
                    filmstrip::Options {
                        layout,
                        order: &self.document.roll_order,
                        can_remove,
                        preview,
                    },
                );
                (toolbar, strip)
            });
        if let Some(sort) = toolbar.sort {
            self.document.roll_order.sort(sort, &context);
        }
        self.apply_card_response(response.card);
        if response.remove {
            self.request_removal(cx);
        }
        if toolbar.add_scans {
            self.file_action(FileAction::Add, cx);
        }
    }

    #[cfg(test)]
    pub(super) fn hidden_filmstrip(&mut self, ui: &mut egui::Ui, cx: &UiContext<'_, Self>) {
        self.document.filmstrip.cancel_drag();
        self.thumbnail_pass(ui.ctx(), Default::default(), cx);
    }

    #[cfg(test)]
    pub(super) fn filmstrip(&mut self, ui: &mut egui::Ui, cx: &UiContext<'_, Self>) {
        let mut preview = self.roll_preview();
        let mut thumbnails = self.thumbnail_pass(ui.ctx(), std::mem::take(&mut preview.images), cx);
        self.show_roll_panel(ui, cx, &mut thumbnails, &preview);
    }

    fn show_workspace(
        &mut self,
        ui: &mut egui::Ui,
        command: Option<menu::Command>,
        pass: ui::Pass<'_>,
        cx: &UiContext<'_, Self>,
    ) {
        let mut preview = if self.fullscreen.is_some() {
            Default::default()
        } else {
            self.roll_preview()
        };
        let mut thumbnails = self.thumbnail_pass(ui.ctx(), std::mem::take(&mut preview.images), cx);
        self.show_roll_panel(ui, cx, &mut thumbnails, &preview);
        self.disable_blocked_workspace(ui);
        let scope_slot = self.show_inspector(ui, cx, &pass);
        drop(pass);
        self.correction_feedback();
        if !self.input().ready() {
            self.document.view().set_source(true);
        }
        let menu_zoom = command.and_then(|command| viewer_ui::menu_zoom(command.action));
        self.show_viewer(ui, menu_zoom, cx, &mut thumbnails);
        self.scopes.paint(
            scope_slot,
            self.document
                .viewer
                .visit
                .canvas_frame
                .image
                .requested
                .as_ref(),
            &cx.executor(),
        );
    }

    #[cfg(test)]
    pub(super) fn scope_request(&self) -> Option<super::canvas::ImageRequest> {
        self.document
            .viewer
            .visit
            .canvas_frame
            .image
            .requested
            .clone()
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
            .filmstrip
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

        let canvas_input = self.document.viewer.visit.canvas_frame.input_id;
        if ui.memory(|memory| memory.focused().is_none_or(|id| Some(id) == canvas_input)) {
            roll_selection::select_active_shortcut(&mut self.document.viewer, ui.ctx());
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

    fn show_inspector(
        &mut self,
        ui: &mut egui::Ui,
        cx: &UiContext<'_, Self>,
        pass: &ui::Pass<'_>,
    ) -> Option<ScopeSlot> {
        if self.fullscreen.is_some() {
            return None;
        }
        // The fixed name column and balance wheel set the useful minimum width.
        egui::Panel::right("controls")
            .default_size(360.)
            .min_size(270.)
            .show(ui, |ui| self.inspector_contents(ui, cx, pass))
            .inner
    }

    pub(super) fn inspector_contents(
        &mut self,
        ui: &mut egui::Ui,
        cx: &UiContext<'_, Self>,
        pass: &ui::Pass<'_>,
    ) -> Option<ScopeSlot> {
        ui::inspector_spacing(ui);
        // The inspector column width is authoritative; content must not widen the panel.
        let inspector_width = ui.available_width();
        ui.set_width(inspector_width);
        ui::restore_expansion(ui.ctx(), self.preferences.sections.clone());
        let show_scopes = !self.showing_lightbox();
        let scope_slot = if show_scopes {
            self.scopes.layout(ui, 180.)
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
                    Conversion => {
                        ui.push_id("conversion", |ui| {
                            self.input_mode_control(ui, cx);
                            if self.input().is_negative() {
                                self.document.negative.show(
                                    ui,
                                    pass,
                                    &mut self.document.viewer.visit.conversion,
                                    &mut self.file_picker,
                                );
                            }
                        });
                    }
                    Photo => self.document.viewer.visit.panel.show(ui, pass),
                    Project => {
                        self.disable_blocked_workspace(ui);
                        project_grade::show(ui, pass, &self.document.editing.writer());
                    }
                    Rendering => self
                        .document
                        .rendering
                        .show(ui, pass, &mut self.file_picker),
                }
            });
        });

        self.preferences.sections = ui::collect_expansion(ui.ctx());
        self.preferences.scopes_visible = self.scopes.visible;
        self.preferences.scope_height_ratio = self.scopes.height_ratio;
        scope_slot
    }
}
