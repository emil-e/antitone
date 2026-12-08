use crate::Error;
use crate::adjustment_layers::AdjustmentLayerSettings;
use crate::adjustment_layers::AdjustmentLayerSnapshot;
use crate::application::UiContext;
use crate::color::Balance;
use crate::coverage::Coverage;
use crate::crop::Crop;
#[cfg(test)]
use crate::export::ExrPrecision;
#[cfg(test)]
use crate::export_fixture::Format as OutputFormat;
use crate::geometry::Composition;
use crate::geometry::Orientation;
use crate::paint::ImagePaint;
#[cfg(test)]
use crate::photographic::stages::grain::{GrainPreset, GrainSettings};
use crate::platform::host;
use crate::processing::Calibration;
use crate::processing::InputSettings;
use crate::processing::RollSettings;
#[cfg(test)]
use crate::project_fixtures::ProjectFixture;
use crate::raw::Rect;
use crate::rendering::OutputTarget;
use crate::rendering::preview::OriginalViewRequest as ViewRequest;
use crate::rendering::preview::Presentation;
#[cfg(test)]
use crate::scan::DevelopedSource;
use crate::viewport::PickDrag;
use crate::viewport::Viewport;
#[cfg(test)]
use glam::DVec3;
#[cfg(test)]
use std::sync::mpsc;
use std::{path::PathBuf, sync::Arc, time::Duration};

mod cache_limits;

use crate::source as source_loading;

mod source;

mod document;
mod document_scope;
use document_scope::DocumentScope;
mod editing;
mod history;
mod menu;
mod preferences;
mod tool;
mod ui;
use crate::photo_acquisition::ResolvedSource;
use crate::project::{Source, SourceId};
use document::Document;
mod files;
use files::FileAction;
#[cfg(test)]
use files::Transition;
mod dialogs;

mod activity;
mod workspace_input;
#[cfg(test)]
use activity::Reporter as ActivityReporter;
use activity::{Activities, Activity, Options as ActivityOptions};
mod fullscreen;
use fullscreen::Fullscreen;
mod thumbnails;
use thumbnails::Thumbnails;
mod adjustment_layers;
pub mod external_edit;
pub mod integrations;
mod look;
mod processing;
use adjustment_layers::AdjustmentLayerEditor;
mod white_balance;
use canvas::{
    controls as viewer_ui, interactive as working_view, navigation, original as original_view,
    state as canvas_view,
};
use working_view::WorkingView;
mod selected_preview;
use selected_preview::{SelectionPaint, SelectionTiming};
mod scopes;
use scopes::{Scopes, Slot as ScopeSlot};
mod analysis;

#[doc(hidden)]
pub fn check_semantic_wb_runtime() -> Result<(), crate::Error> {
    crate::inference::semantic_wb().check_runtime()
}

pub fn inference_device() -> String {
    crate::inference::device_description()
}
#[doc(hidden)]
pub fn check_dust_runtime() -> Result<(), String> {
    crate::inference::find_dust().check_runtime()
}
#[cfg(test)]
use analysis::AnalyzeTool;
mod correction;
mod dust;
mod flat;
mod spatial;
use correction::Correction;
#[cfg(test)]
use flat::FlatEdit;
mod auto_crop;
#[cfg(test)]
mod cache_preferences_tests;
mod canvas;
mod crop_editor;
#[cfg(test)]
pub(crate) mod display;
mod export;
mod filmstrip;
mod input_mode;
#[cfg(test)]
mod kittest_tests;
mod lightbox;
mod mask_editor;
mod measurement;
mod memory;
mod output;
mod photo_scope;
mod photo_ui;
mod picking;
mod rendering_ui;
mod save;
#[cfg(test)]
use crate::export::Overwrite;
#[cfg(test)]
mod input_tests;
mod roll_order;
mod roll_selection;
mod roll_ui;
#[cfg(test)]
use roll_ui::negative::calibration;
#[cfg(test)]
mod tests;
use roll_selection::RollSelection;

#[cfg(test)]
use tests::{FailureCase, PickerCase};

#[derive(Clone)]
struct Ready {
    developed: Arc<crate::scan::DevelopedSource>,
    reference: Option<crate::exposure_reference::ReferenceExposure>,
    file: thumbnails::FileKey,
    thumbnail: Option<(thumbnails::FileKey, Arc<thumbnails::Proxy>)>,
    path: PathBuf,
    area: Rect,
    // None: not requested; Some(None): no local hint (or explicit roll-search reset).
    proxy: crate::rendering::preview::GpuProxy,
    record: ResolvedSource,
}

#[cfg(test)]
impl Ready {
    fn white_balance(&self) -> &[f64; 4] {
        &self.record.development.white_balance
    }
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn prepare_source(
    renderers: &crate::editor::display::DisplayFixture,
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
    path: PathBuf,
    wb: Option<[f64; 4]>,
    expected: Option<&Source>,
    correction: Option<&Arc<Correction>>,
) -> Result<(Ready, Arc<DevelopedSource>), Error> {
    prepare_source_cached(
        renderers, device, queue, path, wb, expected, correction, None,
    )
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn prepare_source_cached(
    renderers: &crate::editor::display::DisplayFixture,
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
    path: PathBuf,
    wb: Option<[f64; 4]>,
    expected: Option<&Source>,
    correction: Option<&Arc<Correction>>,
    cache: Option<(&Arc<crate::source::SourceCache>, thumbnails::FileKey)>,
) -> Result<(Ready, Arc<DevelopedSource>), Error> {
    prepare_source_scheduled(
        renderers,
        device,
        queue,
        path,
        wb,
        expected,
        correction,
        cache,
        &source_loading::SourceLoader::new(),
        &|| false,
    )
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn prepare_source_scheduled(
    renderers: &crate::editor::display::DisplayFixture,
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
    path: PathBuf,
    wb: Option<[f64; 4]>,
    expected: Option<&Source>,
    correction: Option<&Arc<Correction>>,
    cache: Option<(&Arc<crate::source::SourceCache>, thumbnails::FileKey)>,
    developments: &source_loading::SourceLoader,
    cancelled: &dyn Fn() -> bool,
) -> Result<(Ready, Arc<DevelopedSource>), Error> {
    let file = cache
        .as_ref()
        .map_or_else(|| thumbnails::FileKey::new(&path), |(_, file)| file.clone());
    let input = crate::processing::InputInterpretation::default();
    let physical = match expected {
        Some(source) => crate::photo_acquisition::CapturedInput::photo(
            path,
            file.clone(),
            input,
            source.clone(),
            crate::development_metadata::Capture::for_source(
                source,
                file.path(),
                crate::photo_acquisition::development_request(input).mode,
                &Default::default(),
            ),
        ),
        None => crate::photo_acquisition::CapturedInput::reference(
            path,
            file,
            crate::photo_acquisition::development_request(input).with_white_balance(wb),
            input,
            Arc::default(),
        ),
    };
    let developed = source::Request {
        source: physical,
        correction: correction.cloned().into(),
        sources: Some(developments.provider(cache.map(|(cache, _)| cache.clone()))),
    }
    .load(developments, cancelled)?;
    renderers.require_device(device)?;
    let ready = developed.prepare_gpu(&renderers.renderer(queue), cancelled)?;
    let source = ready.developed.clone();
    Ok((ready, source))
}

#[derive(Clone)]
struct GpuHandles {
    evaluation: crate::evaluation::Context,
    queue: crate::gpu::submission::Queue,
}

pub struct Editor {
    started: bool,
    menus: menu::Menus,
    scopes: Scopes,
    fullscreen: Option<Fullscreen>,
    canvas_frame: canvas::Frame,
    presentation: Result<Presentation, Error>,
    effective_preview_target: Option<OutputTarget>,
    look: look::Session,
    status: String,
    workspace_input: workspace_input::WorkspaceInput,
    activities: Activities,
    #[cfg(test)]
    fixture_activity: Option<Activity>,
    dialogs: dialogs::Dialogs,

    auto_crop_margin: f64,

    source_exposure: f64,
    source_white_balance: crate::raw::SourceWhiteBalance,
    tab: usize,
    preferences: preferences::Preferences,
    preference_store: Option<preferences::Store>,
    memory_pressure: memory::Pressure,
    memory_watch: Option<async_executor::Task<()>>,
    document: DocumentScope,

    output_services: Option<output::Services>,
    allow_close: bool,
    developments: Option<source_loading::SourceLoader>,
    source_services: Option<source::Services>,
    gpu: Option<GpuHandles>,
    dust_search: antitone_dust_detection::search::FindDust,
    semantic_wb: crate::semantic_wb::SemanticWb,
}

impl Editor {
    fn preview_target(&self) -> OutputTarget {
        self.effective_preview_target
            .unwrap_or_else(|| self.document.target())
    }

    fn interaction_blocked(&self) -> bool {
        self.activities.has_modal()
    }

    pub fn new(device: &wgpu::Device, queue: &crate::gpu::submission::Queue) -> Self {
        let cache_limits = cache_limits::Hardware::current(Some(device)).defaults();
        let evaluation = crate::evaluation::Context::new(device, Default::default());
        let looks = Arc::new(crate::photographic::stages::look::Looks::new(device));
        let display = crate::rendering::preview::PreviewRenderer::new(
            evaluation.clone(),
            queue.clone(),
            looks.clone(),
        );
        display.start_targets();

        // Active GPU work has a separate budget from retained pixels.
        // When RAM is unknown, leave source development on CPU.
        let working_bytes = (crate::sys::physical_memory() / 4).min(3 << 30);
        let developments =
            source_loading::SourceLoader::with_gpu(device, queue, working_bytes, || {
                crate::sys::memory_pressure() == crate::sys::MemoryPressure::Normal
            });
        let thumbnails = Thumbnails::new(display.clone(), developments.clone());
        let scopes = Scopes::new(device);
        let device = device.clone();
        let queue = queue.clone();
        let mut editor = Self::state();

        editor.initialize_viewer(&device, &queue);
        editor.look.services = Some(look::Services::new(device.limits()));
        editor.gpu = Some(GpuHandles {
            evaluation: evaluation.clone(),
            queue: queue.clone(),
        });
        editor.source_services = Some(source::Services {
            sources: developments.provider(None),
            evaluation,
            #[cfg(test)]
            looks: looks.clone(),
            display: display.clone(),
            device: device.clone(),
            queue: queue.clone(),
        });
        editor.output_services = editor.source_services.clone().map(output::Services::new);
        editor.developments = Some(developments);
        editor.document.cache = thumbnails.sources.clone();
        editor.document.thumbnails = thumbnails;
        editor.set_cache_limits(cache_limits);
        editor.scopes = scopes;
        editor
    }

    fn install_project(&mut self, document: Document) {
        self.cancel_active_tool();
        self.document = self.document.replacement(document);
        self.apply_cache_budgets();
        self.canvas_frame = Default::default();
        self.remember_imported_look();
        self.status = "Project ready".into();
    }

    fn activate_project(
        &mut self,
        document: Document,
        selected: Option<SourceId>,
        cx: &UiContext<'_, Self>,
    ) {
        self.install_project(document);
        if let Some(id) = selected.or_else(|| self.document.project.source_ids().next()) {
            self.browse_photo(id, cx);
        }
        if let Some(reason) = self.document.project.unavailable_film_and_paper() {
            drop(self.dialogs.report(dialogs::Message {
                severity: ui::Severity::Warning,
                title: "Film & paper unavailable",
                explanation: "The project opened without applying this treatment. Its selection was kept. Choose another treatment or reset Film & paper to export a display image.",
                details: reason.to_owned(),
            }));
        }
    }

    fn accept_external(&mut self, opened: external_edit::Opened, cx: &UiContext<'_, Self>) {
        let selected = opened.session.selected();
        self.activate_project(opened.document, Some(selected), cx);
        self.document.external_edit.session = Some(Arc::new(opened.session));
    }

    fn initialize_viewer(&mut self, device: &wgpu::Device, queue: &crate::gpu::submission::Queue) {
        self.presentation = pollster::block_on(Presentation::new(device));
        self.document.visit.working_view = WorkingView::new(device.clone(), queue.clone());
        // Preview, thumbnail and viewport rendering share one lazy kernel set; initialising it
        // here avoids a shader-compilation pause when the first provisional view is selected.
        if let Ok(kernels) = pollster::block_on(crate::rendering::preview::ViewKernels::new(device))
        {
            let _ = self.document.visit.working_view.kernels.set(kernels);
        }
    }

    pub fn open_initial(&mut self, path: PathBuf, cx: &UiContext<'_, Self>) {
        if files::is_raw_path(&path) {
            self.add_raws(vec![path], cx);
        } else {
            self.open_project(path, cx);
        }
    }

    fn state() -> Self {
        let document = Document::default();
        let input = InputSettings::Film {
            interpretation: crate::processing::FilmInterpretation::Negative {
                dmin: None,
                dmax: None,
                response: crate::processing::Response::film(),
                gamma: crate::processing::DEFAULT_GAMMA,
                gamma_balance: Balance::default(),
            },
            noise_reduction: Default::default(),
            flat_field: None,
        };
        let mut document: document_scope::DocumentScope = document.into();
        document.project.input = input;
        let workspace_input = workspace_input::WorkspaceInput::default();
        let mut preferences = preferences::Preferences::default();
        preferences.cache_limits = Some(cache_limits::Hardware::current(None).defaults());
        let mut editor = Self {
            developments: None,
            source_services: None,
            gpu: None,
            dust_search: crate::inference::find_dust(),
            semantic_wb: crate::inference::semantic_wb(),
            scopes: Scopes::default(),
            fullscreen: None,
            canvas_frame: Default::default(),
            presentation: Err(Error::Gpu("viewer presentation not initialized".into())),
            effective_preview_target: None,
            started: false,
            menus: menu::Menus::default(),
            look: Default::default(),
            status: "Add scans to begin".into(),
            activities: Activities::new(workspace_input.clone()),
            #[cfg(test)]
            fixture_activity: None,
            dialogs: dialogs::Dialogs::new(workspace_input.clone()),
            workspace_input,

            auto_crop_margin: crate::auto_crop::DEFAULT_MARGIN_PERCENT,

            source_exposure: 0.,
            source_white_balance: Default::default(),
            tab: 0,
            preferences,
            preference_store: None,
            #[cfg(not(test))]
            memory_pressure: crate::sys::memory_pressure(),
            #[cfg(test)]
            memory_pressure: memory::Pressure::Normal,
            memory_watch: None,

            document,
            output_services: None,
            allow_close: false,
        };
        editor.apply_cache_budgets();
        editor
    }

    #[cfg(test)]
    fn dmin(&self) -> Option<DVec3> {
        match self.document.project.input {
            InputSettings::Film {
                interpretation: crate::processing::FilmInterpretation::Negative { dmin, .. },
                ..
            } => dmin,
            InputSettings::Digital {} => None,
        }
    }

    #[cfg(test)]
    fn set_dmin(&mut self, value: Option<DVec3>) {
        if let InputSettings::Film {
            interpretation: crate::processing::FilmInterpretation::Negative { dmin, .. },
            ..
        } = self.negative_mut()
        {
            *dmin = value;
        }
        self.document.state.project.input = self.document.project.input.clone();
    }

    #[cfg(test)]
    fn dmax(&self) -> Option<DVec3> {
        match self.document.project.input {
            InputSettings::Film {
                interpretation: crate::processing::FilmInterpretation::Negative { dmax, .. },
                ..
            } => dmax,
            InputSettings::Digital {} => None,
        }
    }

    #[cfg(test)]
    fn set_dmax(&mut self, value: Option<DVec3>) {
        if let InputSettings::Film {
            interpretation: crate::processing::FilmInterpretation::Negative { dmax, .. },
            ..
        } = self.negative_mut()
        {
            *dmax = value;
        }
        self.document.state.project.input = self.document.project.input.clone();
    }

    #[cfg(test)]
    fn gamma_balance(&self) -> Balance {
        match self.document.project.input {
            InputSettings::Film {
                interpretation:
                    crate::processing::FilmInterpretation::Negative {
                        gamma_balance: balance,
                        ..
                    },
                ..
            } => balance,
            InputSettings::Digital {} => Balance::default(),
        }
    }

    #[cfg(test)]
    fn set_balance(&mut self, value: Balance) {
        if let InputSettings::Film {
            interpretation:
                crate::processing::FilmInterpretation::Negative {
                    gamma_balance: balance,
                    ..
                },
            ..
        } = self.negative_mut()
        {
            *balance = value;
        }
        self.document.state.project.input = self.document.project.input.clone();
    }

    #[cfg(test)]
    fn set_gamma(&mut self, value: f64) {
        if let InputSettings::Film {
            interpretation: crate::processing::FilmInterpretation::Negative { gamma, .. },
            ..
        } = self.negative_mut()
        {
            *gamma = value;
        }
        self.document.state.project.input = self.document.project.input.clone();
    }

    #[cfg(test)]
    fn set_response(&mut self, value: crate::processing::Response) {
        if let InputSettings::Film {
            interpretation: crate::processing::FilmInterpretation::Negative { response, .. },
            ..
        } = self.negative_mut()
        {
            *response = value;
        }
        self.document.state.project.input = self.document.project.input.clone();
    }

    #[cfg(test)]
    fn negative_mut(&mut self) -> &mut InputSettings {
        if !self.document.project.input.is_negative() {
            self.document.project.input = InputSettings::Film {
                interpretation: crate::processing::FilmInterpretation::Negative {
                    dmin: None,
                    dmax: None,
                    response: crate::processing::Response::film(),
                    gamma: crate::processing::DEFAULT_GAMMA,
                    gamma_balance: Balance::default(),
                },
                noise_reduction: Default::default(),
                flat_field: None,
            };
        }
        &mut self.document.project.input
    }

    #[cfg(test)]
    fn response(&self) -> crate::processing::Response {
        Self::response_of(&self.document.project.input)
            .expect("negative fixture has an interpretation response")
    }

    #[cfg(test)]
    fn response_of(input: &InputSettings) -> Option<crate::processing::Response> {
        match input {
            InputSettings::Film {
                interpretation: crate::processing::FilmInterpretation::Negative { response, .. },
                ..
            } => Some(*response),
            InputSettings::Digital {} => None,
        }
    }

    #[cfg(test)]
    fn gamma(&self) -> f64 {
        match self.document.project.input {
            InputSettings::Film {
                interpretation: crate::processing::FilmInterpretation::Negative { gamma, .. },
                ..
            } => gamma,
            InputSettings::Digital {} => crate::processing::DEFAULT_GAMMA,
        }
    }

    fn calibration(&self) -> Option<Calibration> {
        self.document
            .project
            .input
            .calibration()
            .and_then(|calibration| calibration.validate().ok())
    }

    fn seed_thumbnail(&mut self) {
        let key = self
            .document
            .visit
            .current_source
            .and_then(|id| self.document.source_input(id).ok()?.cached_key());
        let Some(ready) = &mut self.document.visit.canvas.ready else {
            return;
        };
        let Some((file, proxy)) = ready.thumbnail.take() else {
            return;
        };
        // Flat-field editing displays a reference while retaining the working source ID.
        if key.is_some_and(|key| {
            key.file() == &file && key.development() == &ready.record.development
        }) {
            self.document.thumbnails.seed_at_path(
                &ready.record.development,
                &ready.path,
                file,
                proxy,
            );
        }
    }

    fn input(&self) -> InputSettings {
        self.document.project_snapshot().input.clone()
    }

    #[cfg(test)]
    fn load_input(&mut self, input: InputSettings) {
        self.document.project.input = input;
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

    fn inspector_contents(
        &mut self,
        ui: &mut egui::Ui,
        cx: &UiContext<'_, Self>,
    ) -> Option<ScopeSlot> {
        ui::inspector_spacing(ui);
        // The inspector column width is authoritative; content must not widen the panel.
        let inspector_width = ui.available_width();
        ui.set_width(inspector_width);
        ui::restore_expansion(ui.ctx(), self.preferences.sections.clone());
        let scope_slot = if self.showing_lightbox() {
            None
        } else {
            let slot = self.scope_panel(ui);
            ui.add_space(8.);
            slot
        };

        let previous_tab = self.tab;
        ui::stage_tabs(ui, &mut self.tab);
        if self.tab != previous_tab {
            ui::surrender_keyboard_focus(ui.ctx());
            ui.ctx().request_repaint();
        }

        if self.tab == 0 {
            roll_ui::tool_shelf(self, ui, cx);
        } else if self.tab == 1 {
            self.photo_tool_shelf(ui, cx);
        }

        egui::ScrollArea::vertical()
            .id_salt(("inspector", self.tab))
            .show(ui, |ui| {
                if self.document.hosted_tool.occupied() {
                    self.hosted_drawer(ui, cx, true);
                } else if self.tab == 1 && self.document.visit.hosted_tool.occupied() {
                    self.hosted_drawer(ui, cx, !self.interaction_blocked());
                }
                match self.tab {
                    0 => self.roll_controls(ui, cx),
                    1 => self.adjustment_layer_controls(ui, cx),
                    _ => self.rendering_controls(ui, cx),
                }
            });

        self.preferences.sections = ui::collect_expansion(ui.ctx());
        self.preferences.scopes_visible = self.scopes.visible;
        self.preferences.scope_height_ratio = self.scopes.height_ratio;
        scope_slot
    }
}

impl host::App for Editor {
    const INITIAL_WINDOW_SIZE: winit::dpi::LogicalSize<f64> =
        winit::dpi::LogicalSize::new(1100.0, 800.0);

    fn menu_state(&self) -> Option<crate::platform::menu::State> {
        Some(self.application_menu_state())
    }

    fn menu_action(&mut self, action: crate::platform::menu::Action) {
        self.menus.pending.push_back(action);
    }

    fn menu_paste_requested(&self) -> bool {
        self.application_menu_state()
            .enabled(crate::platform::menu::Action::Paste)
            && self
                .menus
                .pending
                .iter()
                .take_while(|action| self.menu_targets_text(**action))
                .any(|action| *action == crate::platform::menu::Action::Paste)
    }

    fn menu_input(&mut self, clipboard: Option<String>) -> Vec<egui::Event> {
        Editor::menu_input(self, clipboard)
    }

    fn native_menu_installed(&mut self) {
        self.menus.native = true;
    }

    fn quit_state(&self) -> Option<host::QuitState> {
        Some(self.application_quit_state())
    }

    fn request_quit(&mut self) {
        self.request_application_quit();
    }

    fn photo_fullscreen(&self) -> bool {
        self.fullscreen_requested()
    }

    fn photo_fullscreen_changed(&mut self, active: bool) {
        self.fullscreen_changed(active);
    }

    fn requested_preview_target(&self) -> OutputTarget {
        self.document.target()
    }

    fn preview_changed(&mut self, target: OutputTarget, linear_srgb_to_composite: glam::DMat3) {
        self.effective_preview_target = Some(target);
        if let Ok(presentation) = &mut self.presentation {
            presentation.set_composite(linear_srgb_to_composite);
        }
    }

    fn processing_revision(&self) -> Option<(u64, u64)> {
        let source = self.document.visit.current_source?;
        self.document
            .visit
            .working_view
            .revision()
            .map(|revision| (source.0, revision))
    }

    fn on_exit(&mut self) {
        self.document.visit.working_view.clear();
        if let Some(developments) = &self.developments {
            developments.close();
        }
        if let Some(store) = &mut self.preference_store
            && let Err(error) = store.save(&self.preferences)
        {
            log::warn!(error = error.to_string().as_str(); "preferences_save_failed");
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &UiContext<'_, Self>) {
        self.draw_ui(ui, cx);
    }
}

impl Editor {
    fn draw_ui(&mut self, ui: &mut egui::Ui, cx: &UiContext<'_, Self>) {
        let context = ui.ctx().clone();
        self.activities.set_context(&context);
        self.workspace_input.set_context(&context);
        if self.allow_close {
            context.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if !self.started {
            self.started = true;
            ui::configure_branding(ui);
            ui::configure_fonts(&context);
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

        self.refresh_canvas_preview();
        self.update_fullscreen(&context);
        let command = self.take_menu_command(ui);
        if self.interaction_blocked() {
            context.request_repaint_after(Duration::from_millis(50));
        }
        self.workspace_shortcuts(ui, cx, popup_was_open, text_was_focused);

        let was_dirty = self.document.dirty();
        self.disable_blocked_workspace(ui);
        let return_requested = self.fullscreen.is_none() && self.workspace_header(ui);
        if return_requested
            || command.is_some_and(|command| !self.menu_targets_text(command.action))
        {
            ui::surrender_keyboard_focus(&context);
        }

        self.workspace_status(ui);
        let strip_demand = self.show_filmstrip(ui, cx);
        if self.dialogs.is_open() {
            ui.disable();
        }
        let scope_slot = self.show_inspector(ui, cx);
        self.correction_feedback();
        if !self.input().ready() {
            self.document.source = true;
        }
        let menu_zoom = command.and_then(|command| viewer_ui::menu_zoom(command.action));
        let mut demand = self.show_viewer(ui, menu_zoom, cx);
        demand.append(strip_demand);
        demand.publish_demand(self, &context, cx);
        let text_focused = context.text_edit_focused();
        context.data_mut(|data| data.insert_temp(text_focus_id, text_focused));
        self.paint_scope(scope_slot);
        if self.document.dirty() != was_dirty {
            context.request_repaint();
        }

        self.application_panel(&context, panel_escape_available);
        // A workspace control may have opened a dialog or started a transaction.
        if command.is_none_or(|command| self.menu_command_available(command)) {
            if return_requested && !command.is_some_and(menu::Command::is_file) {
                self.queue_external_return(cx);
            } else if let Some(command) = command {
                self.run_menu_command(command, &context, cx);
            }
        }
        self.show_document_overlays(&context, cx, !popup_was_open);

        if self.allow_close {
            context.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.menus.text_focused = context.text_edit_focused();
        self.menus.history_input_blocked =
            egui::Popup::is_any_open(&context) || ui.input(|input| input.pointer.any_down());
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

        let fullscreen_shortcut_available = !popup_was_open && self.menus.panel.is_none();
        self.fullscreen_shortcuts(ui, text_was_focused, fullscreen_shortcut_available);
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

    fn workspace_header(&self, ui: &mut egui::Ui) -> bool {
        // The menu bar belongs to the platform; the header keeps the project identity.
        let mut return_requested = false;
        ui::app_header(
            ui,
            |ui| self.project_identity(ui),
            |ui| return_requested = self.external_return_button(ui),
        );
        return_requested
    }

    fn project_identity(&self, ui: &mut egui::Ui) {
        ui.separator();
        let name = self
            .document
            .path
            .as_ref()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled".into());
        let label = format!(
            "{name}{}",
            if self.document.dirty() {
                " • Modified"
            } else {
                ""
            }
        );
        let detail = self
            .document
            .path
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "Save to create a project document".into());
        ui.add(egui::Label::new(label).truncate())
            .on_hover_text(detail);
    }

    fn workspace_status(&self, ui: &mut egui::Ui) {
        egui::Panel::bottom("status")
            .exact_size(ui::ACTIVITY_BAR_HEIGHT)
            .show(ui, |ui| {
                if let Some(view) = self.activities.view() {
                    view.compact(ui);
                } else if let Some((status, error)) = self.preview_failure_status() {
                    status.compact(ui).on_hover_text(error.to_string());
                } else {
                    ui.add(egui::Label::new(&self.status).truncate())
                        .on_hover_text(&self.status);
                }
            });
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
}
