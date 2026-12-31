#[cfg(test)]
use super::*;
use super::{
    ActivityOptions, activity, canvas,
    context::Context,
    correction, dialogs,
    editing::session::Writer,
    file_picker::{Choice, FilePicker},
    picking, tool, ui, viewer, viewer_ui,
};
use crate::{
    Error,
    application::Task,
    capture::{InspectionRequest, Priority},
    coverage::Coverage,
    flat_field::{FlatFieldSettings, reference as reference_field},
    geometry::Composition,
    photographic::camera::camera_source,
    raw::Rect,
    rendering::preview::{PhotographRequest, PreviewRenderer},
    scan::LoadedCapture,
    viewport::Viewport,
};
use canvas::{
    area::{AreaChange, AreaDrag, AreaView, Selection},
    preview::{PhotoPreview, Pixels},
};

use std::{
    cell::RefCell,
    path::PathBuf,
    rc::{Rc, Weak},
    sync::Arc,
};

/// Reference selection ends with its installation. Applying the captured
/// correction belongs to the document, independently of the tool slot.
pub(super) struct FlatField {
    settings: viewer::ViewingSettings,
    tools: tool::Tools,
    installation: RefCell<tool::Installation>,
    reference_picker: RefCell<Option<Task<()>>>,
    changes: Rc<Changes>,
    bypass: RefCell<std::sync::Weak<crate::flat_field::FlatField>>,
    #[cfg(test)]
    fixture: RefCell<Weak<RefCell<FlatTool>>>,
}

struct Changes {
    writer: Writer,
    publisher: correction::Publisher,
    task: RefCell<Option<Task<()>>>,
}

impl Drop for FlatField {
    fn drop(&mut self) {
        self.installation.borrow().dismiss();
    }
}

impl FlatField {
    pub(super) fn new(
        settings: viewer::ViewingSettings,
        writer: Writer,
        tools: tool::Tools,
        publisher: correction::Publisher,
    ) -> Self {
        Self {
            settings,
            tools,
            installation: Default::default(),
            reference_picker: Default::default(),
            changes: Rc::new(Changes {
                writer,
                publisher,
                task: Default::default(),
            }),
            bypass: Default::default(),
            #[cfg(test)]
            fixture: Default::default(),
        }
    }

    pub(super) fn active(&self) -> bool {
        self.installation.borrow().is_active()
    }

    fn project(&self) -> Option<Arc<crate::project::Project>> {
        let document = self.changes.writer.reader().accepted().ok()?;
        Some(document.project.snapshot())
    }

    fn current_map(&self) -> Option<Arc<crate::flat_field::FlatField>> {
        Some(self.project()?.input.flat_field()?.map.clone())
    }

    pub(super) fn preview_bypassed(&self) -> bool {
        self.bypasses(self.current_map().as_ref())
    }

    fn bypasses(&self, map: Option<&Arc<crate::flat_field::FlatField>>) -> bool {
        self.tools.vacant()
            && map.is_some_and(|map| self.bypass.borrow().ptr_eq(&Arc::downgrade(map)))
    }

    pub(super) fn apply_preview_bypass(&self, request: &mut PhotographRequest) {
        if self.bypasses(request.correction_map()) {
            match request {
                PhotographRequest::Recipe(recipe) => {
                    Arc::make_mut(recipe).neutral.source.set_correction(None)
                }
                PhotographRequest::Inspection(_, correction) => *correction = None,
            }
        }
    }

    fn set_bypass(&self, bypass: bool) {
        *self.bypass.borrow_mut() = self
            .current_map()
            .filter(|_| bypass)
            .map(|map| Arc::downgrade(&map))
            .unwrap_or_default();
    }

    fn clear(&self, cx: &Context<'_>) {
        if let Err(error) = self.changes.start(async { Ok(None) }, None, cx) {
            cx.status(error.to_string());
        }
    }
}

/// The section can start a reference tool without owning its lifetime.
#[derive(Clone)]
pub(super) struct Controls {
    flat: Weak<FlatField>,
    viewer: viewer::Handle,
    measurements: super::measurement::Services,
}

impl Controls {
    pub(super) fn new(
        flat: &Rc<FlatField>,
        viewer: viewer::Handle,
        measurements: super::measurement::Services,
    ) -> Self {
        Self {
            flat: Rc::downgrade(flat),
            viewer,
            measurements,
        }
    }

    pub(super) fn show(&self, ui: &mut egui::Ui, picker: &mut FilePicker, cx: &Context<'_>) {
        let Some(flat) = self.flat.upgrade() else {
            return;
        };
        let Some(project) = flat.project() else {
            return;
        };
        let correction = self
            .measurements
            .current()
            .correction
            .display(project.input.flat_field(), &cx.executor());
        if let Some(choice) = flat.show(ui, &correction, picker, cx) {
            let controls = self.clone();
            flat.reference_picker.replace(cx.spawn(async move |cx| {
                if let Some(path) = choice.await {
                    controls.begin(path, None, &cx);
                    cx.request_repaint();
                }
            }));
        }
    }

    fn begin(&self, path: std::path::PathBuf, region: Option<crate::raw::Rect>, cx: &Context<'_>) {
        let Some(flat) = self.flat.upgrade() else {
            return;
        };
        let Some((captures, view)) = self.viewer.reference_view() else {
            return;
        };
        flat.open(path, region, captures, view, cx);
    }
}

impl FlatField {
    fn show<'s>(
        &self,
        ui: &mut egui::Ui,
        correction: &correction::Resources,
        picker: &mut FilePicker,
        cx: &Context<'s>,
    ) -> Option<Choice<'s, PathBuf>> {
        let editing = self.active();
        let project = self.project()?;
        let settings = project.input.flat_field();
        let configured = settings.is_some();
        let available = self.tools.is_live() && cx.input_available();
        let vacant = self.tools.vacant();
        let bypassed = settings
            .is_some_and(|settings| self.bypass.borrow().ptr_eq(&Arc::downgrade(&settings.map)));
        let mut choose = false;
        let summary = match settings {
            Some(_) if correction.error().is_some() => "Unavailable",
            Some(_) if vacant && bypassed => "Preview bypassed",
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
                reset: Some(configured && available && vacant),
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
                        let mut bypass = bypassed;
                        let toggle = ui.add_enabled(
                            vacant,
                            egui::Checkbox::new(&mut bypass, "Bypass in preview"),
                        );
                        if toggle.changed() {
                            self.set_bypass(bypass);
                        }
                        ui.add(egui::Label::new(&settings.reference_name).truncate());
                    } else {
                        choose = ui::InspectorAction::new(
                            "Choose reference…",
                            "Choose a film-free RAW of the light source from the same scanning setup.",
                        )
                        .show(ui)
                        .clicked();
                    }
                });
            },
        );
        if action.reset {
            self.clear(cx);
        }
        choose.then(|| {
            picker.pick_file(
                cx,
                "Bare light · same lens, focus, aperture and light · without film",
                "Camera RAW files",
                super::files::RAW_EXTENSIONS,
            )
        })
    }

    pub(super) fn open(
        &self,
        path: PathBuf,
        region: Option<Rect>,
        captures: Option<crate::acquisition::Acquisition>,
        preview: PhotoPreview,
        cx: &Context<'_>,
    ) -> Option<()> {
        if !self.tools.is_live() || !cx.input_available() || self.project().is_none() {
            return None;
        }
        let activity = cx.activity(ActivityOptions::new("Preparing reference…").modal())?;
        let tool = self.install(FlatTool {
            settings: self.settings.clone(),
            reference: None,
            region: region.map(Coverage::rectangle),
            task: None,
            viewport: Default::default(),
            drag: Default::default(),
            activities: cx.activities(),
            changes: Rc::downgrade(&self.changes),
        })?;
        let owner = Rc::downgrade(&tool);
        let installation = self.installation.borrow().clone();
        let task = cx.spawn(async move |cx| {
            let result = prepare_reference(path, captures, preview, &cx).await;
            drop(activity);
            if !installation.is_active() {
                return;
            }
            match result {
                Ok((image, suggestion)) => {
                    let Some(owner) = owner.upgrade() else { return };
                    let selected = {
                        let mut edit = owner.borrow_mut();
                        edit.region = edit.region.or(suggestion.map(Coverage::rectangle));
                        edit.reference = Some(image);
                        edit.region.is_some()
                    };
                    cx.status(if selected {
                        "Proposed illuminated rectangle: adjust edges, then Apply."
                    } else {
                        "Illuminated area is ambiguous; draw a rectangle around the usable light."
                    });
                }
                Err(error) => {
                    installation.dismiss();
                    cx.status(error.clone());
                    cx.report(reference_failed(error));
                }
            }
        });
        let Some(task) = task else {
            self.installation.borrow().dismiss();
            return None;
        };
        tool.borrow_mut().task = Some(task);
        cx.status("Preparing uncorrected flat-field reference…");
        Some(())
    }

    fn install(&self, tool: FlatTool) -> Option<Rc<RefCell<FlatTool>>> {
        let tool = Rc::new(RefCell::new(tool));
        let installation = self.tools.install_shared(tool.clone())?;
        self.installation.replace(installation);
        #[cfg(test)]
        {
            self.fixture.replace(Rc::downgrade(&tool));
        }
        Some(tool)
    }
}

pub(super) struct Reference {
    pub path: PathBuf,
    pub capture: Arc<LoadedCapture>,
    pub preview: PhotoPreview,
}

pub(super) struct FlatTool {
    settings: viewer::ViewingSettings,
    pub(super) reference: Option<Reference>,
    pub(super) region: Option<Coverage>,
    pub(super) task: Option<Task<()>>,
    viewport: Viewport,
    drag: AreaDrag,
    activities: activity::Handle,
    changes: Weak<Changes>,
}

impl tool::Tool for FlatTool {
    fn presentation(&self) -> tool::Presentation {
        tool::Presentation {
            identity: ui::ToolIdentity {
                icon: ui::icons::Icon::FlatField,
                title: "Flat-field",
            },
            actions: tool::Actions::Confirm(tool::Primary {
                label: "Apply".into(),
                enabled: self.reference.is_some()
                    && self.region.is_some()
                    && !self.activities.has_modal(),
            }),
            warning: None,
            guidance: None,
            help: "Drag to select the lit area. Drag the edges to resize it.",
            navigation_help: None,
            fit_label: "Fit",
            inspection: viewer_ui::Inspection::Source,
        }
    }

    fn drawer(&mut self, body: &mut ui::DrawerBody<'_>, _cx: &Context<'_>) {
        if let Some(ready) = &self.reference {
            let path = &ready.path;
            body.status(&path.file_name().unwrap_or_default().to_string_lossy())
                .on_hover_text(path.display().to_string());
            if let Some(error) = ready.preview.working.error() {
                body.status(&format!("Reference preview failed: {error}"));
            }
        }
        if self.region.is_none() {
            body.guidance("Select the lit area. Include the centre, not the holder.");
        }
        body.guidance("Remeasure film base after applying.");
    }

    fn canvas(
        &mut self,
        canvas: &mut crate::canvas::Canvas<'_>,
        cx: &Context<'_>,
    ) -> Option<canvas::Paint> {
        let Reference {
            capture, preview, ..
        } = self.reference.as_mut()?;
        let composition = Composition::new(capture.area(), Default::default(), Default::default())
            .expect("prepared source area");
        let blocked = cx.has_modal();
        let view = AreaView::new(canvas, &mut self.viewport, composition, blocked);
        let layout = view.layout;
        let viewing = self.settings.get();
        let request = crate::photographic::parameters::ProcessingParameters::source_preview(
            viewing.exposure,
            capture
                .info()
                .transforms
                .viewing()
                .transform(viewing.white_balance),
        )
        .and_then(PhotographRequest::inspection);
        let pixels = Pixels {
            native: Some(capture),
            cached: None,
        };
        let result = request.and_then(|request| {
            preview.image(canvas, layout.view(), pixels, request, &cx.executor())
        });
        let image = preview.paint(canvas, layout.view(), "Source inspection", result);

        if let Some(AreaChange::Patch(region) | AreaChange::Area(region)) =
            view.select(&mut self.drag, self.region, Selection::ImageSample)
        {
            self.region = Some(region);
        }
        view.show_cursor(&self.drag, self.region);
        if let Some(region) = self.region {
            picking::paint_selection(canvas.ui, layout, region);
        }
        Some(canvas::Paint { layout, image })
    }

    fn action(&mut self, action: tool::Action, cx: &Context<'_>) -> tool::Outcome {
        use tool::Outcome::{Finish, Stay};

        if matches!(action, tool::Action::Dismiss) {
            cx.status("Flat-field setup cancelled; correction unchanged");
            return Finish;
        }
        if cx.has_modal() {
            return Stay;
        }
        let (Some(reference), Some(coverage)) = (self.reference.as_ref(), self.region) else {
            return Stay;
        };
        let Some(region) = coverage.exact_rectangle(reference.capture.area()) else {
            let message = "Flat-field support must be an integer source rectangle";
            cx.status(message);
            cx.report(support_failed(message.into()));
            return Stay;
        };
        let Some(changes) = self.changes.upgrade() else {
            return Finish;
        };
        let Some(display) = reference.preview.renderer() else {
            cx.status("Reference services unavailable");
            return Stay;
        };
        let cache = display.corrections().clone();
        let measurement = estimate(
            reference.capture.clone(),
            reference.path.clone(),
            region,
            display,
        );
        match changes.start(measurement, Some(cache), cx) {
            Ok(()) | Err(Error::Cancelled) => Finish,
            Err(error) => {
                cx.status(error.to_string());
                Stay
            }
        }
    }
}

async fn estimate(
    capture: Arc<LoadedCapture>,
    path: PathBuf,
    region: Rect,
    display: Arc<PreviewRenderer>,
) -> Result<Option<FlatFieldSettings>, String> {
    let map = crate::background::run(move |stop| {
        if stop.is_cancelled() {
            return Err(Error::Cancelled);
        }
        reference_field::estimate_from_light(
            display.evaluation(),
            display.queue(),
            camera_source(&capture)?,
            region,
            || stop.is_cancelled(),
        )
    })
    .await
    .map_err(|_| "Reference estimation worker panicked".to_owned())?
    .map_err(|error| error.to_string())?;
    Ok(Some(FlatFieldSettings::new(path, Arc::new(map))))
}

impl Changes {
    fn start<'s>(
        &self,
        proposal: impl Future<Output = Result<Option<FlatFieldSettings>, String>> + 's,
        cache: Option<Arc<correction::Cache>>,
        cx: &Context<'s>,
    ) -> Result<(), Error> {
        // Acquire on Apply, but never preview an unprepared map.
        let writer = self.writer.clone();
        let mut edit = writer.edit("Correction")?;
        let publisher = self.publisher.clone();
        let activity = cx
            .activity(ActivityOptions::new("Applying correction…").modal())
            .ok_or(Error::Cancelled)?;
        let task = cx.spawn(async move |cx| {
            let result = async {
                let settings = proposal.await?;
                let resources = prepare(settings.as_ref(), cache).await?;
                if !writer.owns(&edit) {
                    return Ok(false);
                }
                edit.try_update(|project| {
                    let field = project.input.flat_field_mut().ok_or(
                        Error::InvalidParameter("flat-field correction requires Film input"),
                    )?;
                    *field = settings;
                    Ok(())
                })
                .map_err(|error| error.to_string())?;
                writer.commit(edit).map_err(|error| error.to_string())?;
                publisher.publish(resources);
                Ok::<_, String>(true)
            }
            .await;

            drop(activity);
            match result {
                Ok(false) => cx.status("Correction superseded by another edit"),
                Ok(true) => cx.status(
                    "Project ready. Flat-field changes keep Dmin RGB; re-pick film base for this setup.",
                ),
                Err(error) => {
                    cx.status(error.clone());
                    cx.report(correction_failed(error));
                }
            }
        });
        self.task.replace(Some(task.ok_or(Error::Cancelled)?));
        Ok(())
    }
}

async fn prepare(
    settings: Option<&FlatFieldSettings>,
    cache: Option<Arc<correction::Cache>>,
) -> Result<correction::Resources, String> {
    let Some(settings) = settings else {
        return Ok(Default::default());
    };
    let cache = cache.ok_or("Correction resources unavailable")?;
    let resources = cache.prepare(Some(&settings.map));
    resources.clone().wait_until_ready().await?;
    Ok(resources)
}

async fn prepare_reference(
    path: PathBuf,
    acquisition: Option<crate::acquisition::Acquisition>,
    mut preview: PhotoPreview,
    cx: &Context<'_>,
) -> Result<(Reference, Option<Rect>), String> {
    let Some((acquisition, display)) = acquisition.zip(preview.renderer()) else {
        return Err("Reference services unavailable".to_owned());
    };
    let request = InspectionRequest::capture(path.clone())
        .await
        .map_err(|error| error.to_string())?;
    let captures = &acquisition.photos.captures;
    let header = captures
        .inspect(request)
        .await
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let key = header.into_key();
    let lookup = key.clone();
    let renderer = display.clone();
    preview.prepare_proxy(
        async move { acquisition.proxies.cached(&renderer, &lookup).await },
        &cx.executor(),
    );
    let capture = captures
        .load_capture(key.clone(), Priority::Foreground)
        .await
        .map_err(|error| format!("{}: {error}", path.display()))?;

    if !key.matches(&capture) {
        return Err("The reference differs from the inspected source".into());
    }
    let scan = capture.clone();
    let context = display.evaluation().clone();
    let queue = display.queue().clone();
    let region = crate::background::run(move |stop| {
        if stop.is_cancelled() {
            return Err(Error::Cancelled);
        }
        reference_field::suggest_from_light(
            &context,
            &queue,
            camera_source(&scan)?,
            scan.info().transforms.unity,
            || stop.is_cancelled(),
        )
    })
    .await
    .map_err(|_| "Reference support worker panicked".to_owned())?
    .map_err(|error| error.to_string())?;
    Ok((
        Reference {
            path,
            capture,
            preview,
        },
        region,
    ))
}

pub(super) fn reference_failed(details: String) -> dialogs::Message {
    dialogs::Message {
        severity: ui::Severity::Error,
        title: "Could not prepare reference",
        explanation: "Your existing correction and photographic settings are unchanged. Check the reference file and try again.".into(),
        details,
    }
}

pub(super) fn support_failed(details: String) -> dialogs::Message {
    dialogs::Message {
        severity: ui::Severity::Warning,
        title: "Area not accepted",
        explanation: "No correction has been applied. The current area and accepted settings are unchanged. Dismiss this message to adjust the rectangle.".into(),
        details,
    }
}

pub(super) fn correction_failed(details: String) -> dialogs::Message {
    dialogs::Message {
        severity: ui::Severity::Error,
        title: "Could not change correction",
        explanation: "The correction change was not applied. Your existing correction, calibration and Photo layers are unchanged. Review the details before trying again.".into(),
        details,
    }
}

#[cfg(test)]
mod operation_tests;
#[cfg(test)]
mod resources_tests;
#[cfg(test)]
mod standalone;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod validation_tests;
