use super::*;
use crate::{
    flat_field::{FlatFieldSettings, reference as reference_field},
    source::{
        DevelopmentRequest, DevelopmentWhiteBalance, InspectionRequest, Priority, SourceProvider,
    },
    viewport::CanvasLayout,
};
use canvas::area::{AreaChange, AreaDrag, AreaView, Selection};
use std::{cell::RefCell, rc::Rc};

struct Change {
    edit: editing::DocumentEdit,
    corrections: Arc<correction::Cache>,
    activity: Activity,
}

/// Prepared reference inputs owned by the Flat interaction.
pub(super) struct FlatEdit {
    pub view: super::canvas::SourceView,
    pub region: Option<Coverage>,
    pub task: Option<crate::application::Task<()>>,
}

impl Editor {
    pub(super) fn preview_bypasses_flat_field(&self) -> bool {
        !self.has_hosted_tool() && self.flat_preview_bypassed()
    }

    fn flat_preview_bypassed(&self) -> bool {
        self.document
            .accepted()
            .project
            .input
            .flat_field()
            .is_some_and(|settings| {
                self.document
                    .flat_preview_bypass
                    .ptr_eq(&Arc::downgrade(&settings.map))
            })
    }

    fn set_flat_preview_bypass(&mut self, bypass: bool) {
        self.document.flat_preview_bypass = self
            .document
            .accepted()
            .project
            .input
            .flat_field()
            .filter(|_| bypass)
            .map(|settings| Arc::downgrade(&settings.map))
            .unwrap_or_default();
    }

    fn clear_correction(&mut self, cx: &UiContext<'_, Self>) {
        let mut candidate = self.document.capture();
        let Some(flat_field) = candidate.project.input.flat_field_mut() else {
            return;
        };
        *flat_field = None;
        self.start_correction(candidate, cx);
    }

    pub(super) fn start_correction(&mut self, candidate: Document, cx: &UiContext<'_, Self>) {
        let change = match Change::begin(self) {
            Ok(change) => change,
            Err(error) => {
                self.status.set(error.to_string());
                return;
            }
        };
        self.document.flat_correction = cx.spawn(move |cx| async move {
            let result = change.prepare(candidate).await;
            change.publish(result, &cx);
        });
    }

    pub(super) fn flat_controls(&mut self, ui: &mut egui::Ui, cx: &UiContext<'_, Self>) {
        let editing = self.document.flat_tool.is_active();
        let correction = self.correction();
        self.document.correction.observe(cx);
        let document = self.document.accepted();
        let settings = document.project.input.flat_field();
        let configured = settings.is_some();
        let available = self.tool_start_available();
        let bypassed = self.flat_preview_bypassed();
        let summary = match settings {
            Some(_) if correction.error().is_some() => "Unavailable",
            Some(_) if self.preview_bypasses_flat_field() => "Preview bypassed",
            Some(_) if correction.pending() => "Preparing…",
            Some(_) => "Applied",
            None => "",
        };
        let (_, action) = ui::section(
            ui,
            "roll-flat-field",
            "Flat-field correction",
            ui::SectionHeader {
                summary,
                changed: configured,
                reset: Some(configured && !self.interaction_blocked() && !self.has_hosted_tool()),
                tool: None,
                default_open: if editing { None } else { Some(false) },
            },
            |ui| {
                if editing {
                    return;
                }
                if let Some(error) = correction.error() {
                    let status = ui::ContextualStatus::new(ui::StatusLevel::Error, error);
                    ui.horizontal(|ui| {
                        let (_, response) = ui.allocate_exact_size(
                            egui::Vec2::splat(ui::INSPECTOR_ROW_HEIGHT),
                            egui::Sense::hover(),
                        );
                        ui::status_icon(
                            ui,
                            response,
                            "Correction error",
                            status.level,
                            &status.reason,
                        );
                        ui.add(egui::Label::new(&status.reason).wrap());
                    });
                }
                ui.add_enabled_ui(available, |ui| {
                    if let Some(settings) = settings {
                        let name = settings.reference_name.clone();
                        let mut bypass = bypassed;
                        let toggle = ui.add_enabled(
                            !self.has_hosted_tool(),
                            egui::Checkbox::new(&mut bypass, "Bypass in preview"),
                        );
                        if toggle.changed() {
                            self.set_flat_preview_bypass(bypass);
                        }
                        ui.add(egui::Label::new(name).truncate());
                    } else if ui::InspectorAction::new(
                        "Choose reference…",
                        "Choose a film-free RAW of the light source from the same scanning setup.",
                    )
                        .show(ui)
                        .clicked()
                        && let Some(path) = crate::platform::menu::with_native_dialog(|| {
                            rfd::FileDialog::new()
                                .set_title("Bare light · same lens, focus, aperture and light · without film")
                                .add_filter("Camera RAW files", files::RAW_EXTENSIONS)
                                .pick_file()
                        })
                    {
                        FlatTool::open(self, path, None, cx);
                    }
                });
            },
        );
        if action.reset {
            self.clear_correction(cx);
        }
    }
}

pub(super) struct FlatTool {
    state: Rc<RefCell<FlatEdit>>,
    viewport: Viewport,
    drag: AreaDrag,
}

impl FlatTool {
    pub(super) fn open(
        editor: &mut Editor,
        path: PathBuf,
        region: Option<Rect>,
        cx: &UiContext<'_, Editor>,
    ) {
        if !editor.prepare_tool() {
            return;
        }
        let activity = editor
            .activities
            .start(ActivityOptions::new("Preparing reference…").modal());
        let context = FlatEdit {
            view: Default::default(),
            region: region.map(Coverage::rectangle),
            task: None,
        };
        let tool = Self::new(context);

        let owner = Rc::downgrade(&tool.state);
        let inputs = editor
            .source_provider()
            .zip(editor.display.renderer.clone());
        let task = cx.spawn(move |cx| async move {
            let result = match inputs {
                Some((sources, display)) => preview(path, sources.as_ref(), display).await,
                None => Err("Reference services unavailable".to_owned()),
            };
            drop(activity);
            let Some(owner) = owner.upgrade() else { return };
            let (image, suggestion) = match result {
                Ok(reference) => reference,
                Err(error) => {
                    fail(&cx, error);
                    return;
                }
            };
            cx.update(|editor| {
                let mut edit = owner.borrow_mut();
                edit.region = edit.region.or(suggestion.map(Coverage::rectangle));
                edit.view.ready = Some(image);
                editor.status.set(if edit.region.is_some() {
                    "Proposed illuminated rectangle: adjust edges, then Apply."
                } else {
                    "Illuminated area is ambiguous; draw a rectangle around the usable light."
                });
            });
        });
        if let Some(task) = task {
            tool.state.borrow_mut().task = Some(task);
            editor
                .status
                .set("Preparing uncorrected flat-field reference…");
            tool.install_in(&mut editor.document);
        }
    }

    fn new(state: FlatEdit) -> Self {
        Self {
            state: Rc::new(RefCell::new(state)),
            viewport: Default::default(),
            drag: AreaDrag::default(),
        }
    }

    fn install_in(self, document: &mut DocumentScope) {
        #[cfg(test)]
        let installation = {
            let tool = Rc::new(RefCell::new(self));
            document.flat_fixture = Rc::downgrade(&tool);
            document.tools.install_shared(tool)
        };
        #[cfg(not(test))]
        let installation = document.tools.install(self);
        document.flat_tool = installation;
    }
}

impl tool::WorkspaceTool for FlatTool {
    fn presentation(&self, editor: &Editor) -> tool::Presentation {
        let state = self.state.borrow();
        tool::Presentation {
            identity: ui::ToolIdentity {
                icon: ui::icons::Icon::FlatField,
                title: "Flat-field",
            },
            actions: tool::Actions::Confirm(tool::Primary {
                label: "Apply".into(),
                enabled: state.view.ready.is_some()
                    && state.region.is_some()
                    && !editor.interaction_blocked(),
            }),
            warning: None,
            guidance: None,
            help: "Drag to select the lit area. Drag the edges to resize it.",
            navigation_help: None,
            fit_label: "Fit",
            inspection: viewer_ui::Inspection::Source,
        }
    }

    fn drawer(
        &mut self,
        body: &mut ui::DrawerBody<'_>,
        _editor: &mut Editor,
        _cx: &UiContext<'_, Editor>,
    ) {
        let state = self.state.borrow();
        if let Some(ready) = state.view.ready.as_ref() {
            let path = &ready.path;
            body.status(&path.file_name().unwrap_or_default().to_string_lossy())
                .on_hover_text(path.display().to_string());
        }
        if state.region.is_none() {
            body.guidance("Select the lit area. Include the centre, not the holder.");
        }
        body.guidance("Remeasure film base after applying.");
    }

    fn canvas(
        &mut self,
        canvas: &mut crate::canvas::Canvas<'_>,
        _selected: Option<Composition>,
        editor: &mut Editor,
        cx: &UiContext<'_, Editor>,
    ) -> Option<CanvasLayout> {
        let area = self
            .state
            .borrow()
            .view
            .ready
            .as_ref()
            .map(|ready| ready.source.area())?;
        let composition = Composition::new(area, Default::default(), Default::default())
            .expect("prepared source area");
        let blocked = editor.interaction_blocked();
        let view = AreaView::new(canvas, &mut self.viewport, composition, blocked);
        let layout = view.layout;
        let mut state = self.state.borrow_mut();
        editor.canvas_frame.displayed = state.view.paint(
            canvas,
            layout,
            editor.source_exposure,
            editor.source_white_balance,
            editor
                .display
                .output(editor.document.target(), editor.allow_close, cx.executor()),
            &editor.status.handle(),
        );
        if let Some(AreaChange::Patch(region) | AreaChange::Area(region)) =
            view.select(&mut self.drag, state.region, Selection::ImageSample)
        {
            state.region = Some(region);
        }
        view.show_cursor(&self.drag, state.region);
        if let Some(region) = state.region {
            picking::paint_selection(canvas.ui, layout, region);
        }
        Some(layout)
    }

    fn action(&mut self, action: tool::Action, editor: &mut Editor, cx: &UiContext<'_, Editor>) {
        match action {
            tool::Action::Primary if !editor.interaction_blocked() => {
                let state = self.state.borrow();
                let Some(reference) = state.view.ready.as_ref() else {
                    return;
                };
                let Some(coverage) = state.region else { return };
                let Some(region) = coverage.exact_rectangle(reference.source.area()) else {
                    let message = "Flat-field support must be an integer source rectangle";
                    editor.status.set(message);
                    editor.support_failed(message.into());
                    return;
                };
                let change = match Change::begin(editor) {
                    Ok(change) => change,
                    Err(error) => {
                        editor.status.set(error.to_string());
                        return;
                    }
                };
                let source = reference.source.clone();
                let path = reference.path.clone();
                editor.end_tool();
                editor.document.flat_correction = cx.spawn(move |cx| async move {
                    let result = async {
                        let map = crate::background::run(move |stop| {
                            if stop.is_cancelled() {
                                return Err(Error::Cancelled);
                            }
                            reference_field::estimate(&source, region)
                        })
                        .await
                        .map_err(|_| "Reference estimation worker panicked".to_owned())?
                        .map_err(|error| error.to_string())?;
                        let mut document = change.edit.initial().as_ref().clone();
                        let flat_field = document
                            .project
                            .input
                            .flat_field_mut()
                            .ok_or("flat-field correction requires Film input")?;
                        *flat_field = Some(FlatFieldSettings::new(path, Arc::new(map)));
                        change.prepare(document).await
                    }
                    .await;
                    change.publish(result, &cx);
                });
            }
            tool::Action::Dismiss => {
                editor
                    .status
                    .set("Flat-field setup cancelled; correction unchanged");
                editor.end_tool();
            }
            _ => {}
        }
    }
}

impl Change {
    fn begin(editor: &mut Editor) -> Result<Self, Error> {
        let edit = editor.edit_document("Correction")?;
        Ok(Self {
            edit,
            corrections: editor
                .correction_cache()
                .expect("correction requires the editor GPU"),
            activity: editor
                .activities
                .start(ActivityOptions::new("Applying correction…").modal()),
        })
    }

    async fn prepare(
        &self,
        document: Document,
    ) -> Result<(Document, correction::Resources), String> {
        let resources = self.corrections.prepare(
            document
                .project
                .input
                .flat_field()
                .map(|settings| &settings.map),
        );
        resources.clone().wait_until_ready().await?;
        Ok((document, resources))
    }

    fn publish(
        mut self,
        result: Result<(Document, correction::Resources), String>,
        cx: &UiContext<'_, Editor>,
    ) {
        drop(self.activity);
        cx.update(|editor| {
            if !editor.owns_document_edit(&self.edit) {
                return;
            }
            editor.document.flat_correction = None;
            let result = result.and_then(|(document, correction)| {
                self.edit.replace_document(document);
                editor.commit_document(self.edit).map_err(|error| error.to_string())?;
                Ok(correction)
            });
            match result {
                Ok(correction) => {
                    editor.document.correction = correction.into();
                    editor.status.set("Project ready. Flat-field changes keep Dmin RGB; re-pick film base for this setup.");
                }
                Err(error) => {
                    editor.status.set(error.clone());
                    editor.correction_failed(error);
                }
            }
        });
    }
}

fn fail(cx: &UiContext<'_, Editor>, error: String) {
    cx.update(|editor| {
        editor.end_tool();
        editor.status.set(error.clone());
        editor.reference_failed(error);
    });
}

async fn preview(
    path: PathBuf,
    sources: &dyn SourceProvider,
    display: Arc<crate::rendering::preview::PreviewRenderer>,
) -> Result<(canvas::ReferenceImage, Option<Rect>), String> {
    let development = DevelopmentRequest::new(DevelopmentWhiteBalance::Unity);
    let request = InspectionRequest::capture(path.clone(), development)
        .await
        .map_err(|error| error.to_string())?;
    let header = sources
        .inspect(request)
        .await
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let area = header.key().development().layout.active_area;
    let source = sources
        .load_source(header.into_key(), Priority::Foreground)
        .await
        .map_err(|error| format!("{}: {error}", path.display()))?;

    crate::background::run(move |stop| {
        if stop.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let region = reference_field::suggest_region(&source)?;
        if stop.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let pixels = source.camera_proxy()?;
        let proxy = display.camera_proxy(&pixels, area)?;
        Ok((
            canvas::ReferenceImage {
                path,
                source,
                proxy,
            },
            region,
        ))
    })
    .await
    .map_err(|_| "Reference support worker panicked".to_owned())?
    .map_err(|error| error.to_string())
}

#[cfg(test)]
mod operation_tests;
#[cfg(test)]
mod resources_tests;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod validation_tests;

impl Editor {
    pub(super) fn reference_failed(&mut self, details: String) {
        drop(self.dialogs.report(dialogs::Message {
            severity: super::ui::Severity::Error,
            title: "Could not prepare reference",
            explanation: "Your existing correction and photographic settings are unchanged. Check the reference file and try again.".into(),
            details,
        }));
    }
    pub(super) fn support_failed(&mut self, details: String) {
        drop(self.dialogs.report(dialogs::Message {
            severity: super::ui::Severity::Warning,
            title: "Area not accepted",
            explanation: "No correction has been applied. The current area and accepted settings are unchanged. Dismiss this message to adjust the rectangle.".into(),
            details,
        }));
    }
    pub(super) fn correction_failed(&mut self, details: String) {
        drop(self.dialogs.report(dialogs::Message {
            severity: super::ui::Severity::Error,
            title: "Could not change correction",
            explanation: "The correction change was not applied. Your existing correction, calibration and Photo layers are unchanged. Review the details before trying again.".into(),
            details,
        }));
    }
}
