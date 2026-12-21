use crate::Error;
use crate::application::UiContext;
use crate::color::Balance;
#[cfg(test)]
use crate::coverage::Coverage;
use crate::crop::Crop;
#[cfg(test)]
use crate::export::ExrPrecision;
#[cfg(test)]
use crate::export_fixture::Format as OutputFormat;
use crate::geometry::Composition;
use crate::geometry::Orientation;
#[cfg(test)]
use crate::grade::{GradeSettings, GradingSnapshot};
use crate::paint::ImagePaint;
#[cfg(test)]
use crate::photographic::stages::grain::{GrainPreset, GrainSettings};
use crate::platform::host;
use crate::processing::Calibration;
#[cfg(test)]
use crate::processing::FilmBaseline;
use crate::processing::InputSettings;
#[cfg(test)]
use crate::project_fixtures::ProjectFixture;
#[cfg(test)]
use crate::raw::Rect;
use crate::rendering::OutputTarget;
use crate::rendering::preview::OriginalViewRequest as ViewRequest;
use crate::rendering::preview::Presentation;
use crate::scan::DevelopedSource;
use crate::viewport::Viewport;
#[cfg(test)]
use glam::DVec3;
#[cfg(test)]
use std::sync::mpsc;
use std::{path::PathBuf, sync::Arc, time::Duration};

mod about;
mod cache_limits;

use crate::source as source_loading;

mod source;

mod document;
mod document_scope;
use document_scope::DocumentScope;
mod editing;
mod history;
mod menu;
mod panels;
mod preferences;
mod recent_projects;
mod tool;
mod ui;
use crate::photo_acquisition::NativePhoto;
use crate::project::{Source, SourceId};
use document::Document;
mod files;
use files::FileAction;
#[cfg(test)]
use files::Transition;
mod context;
mod dialogs;

mod activity;
mod status;
mod welcome;
mod workspace;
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
mod photo_grade;
mod processing;
mod treatments;
mod white_balance;
#[cfg(test)]
use canvas::interactive::{self as working_view, WorkingView};
use canvas::{controls as viewer_ui, original as original_view};
mod selected_preview;
mod viewer;
use selected_preview::{SelectionPaint, SelectionTiming};
mod scopes;
use scopes::Scopes;
mod analysis;
mod photo_analysis;
mod roll_fit;

#[doc(hidden)]
pub fn check_photo_analysis_runtime() -> Result<(), crate::Error> {
    crate::inference::photo_predictor().check_runtime()
}

pub fn inference_device() -> String {
    crate::inference::device_description()
}
#[doc(hidden)]
pub fn check_dust_runtime() -> Result<(), String> {
    crate::inference::find_dust().check_runtime()
}
mod correction;
mod dust;
mod flat;
mod source_sampling;
mod spatial;

mod auto_crop;
mod auto_orient;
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
mod measurement;
mod memory;
mod output;
mod photo_scope;
mod photo_toolbar;
mod picking;
mod project_grade;
mod rendering_ui;
mod save;
#[cfg(test)]
use crate::export::Overwrite;
mod conversion_ui;
#[cfg(test)]
mod input_tests;
mod roll_order;
mod roll_selection;
#[cfg(test)]
use conversion_ui::negative::calibration;
#[cfg(test)]
mod tests;
use roll_selection::RollSelection;

#[cfg(test)]
use tests::{FailureCase, PickerCase};

#[cfg(test)]
fn prepare_source(
    document: &Document,
    id: SourceId,
    loader: &source_loading::SourceLoader,
    cache: Option<Arc<crate::source::PixelCache>>,
) -> NativePhoto {
    pollster::block_on(source::acquire(document, id, loader.provider(cache)).unwrap()).unwrap()
}

#[derive(Clone)]
struct GpuHandles {
    evaluation: crate::evaluation::Context,
    queue: crate::gpu::submission::Queue,
}

pub struct Editor {
    started: bool,
    menus: menu::Menus,
    panel: Option<panels::Panel>,
    welcome: bool,
    #[cfg(test)]
    picker_results: files::PickerResults,
    scopes: Scopes,
    fullscreen: Option<Fullscreen>,
    canvas_frame: canvas::Frame,
    display: canvas::preview::Display,
    treatments: treatments::Session,
    status: status::Status,
    workspace_input: workspace_input::WorkspaceInput,
    activities: Activities,
    #[cfg(test)]
    fixture_activity: Option<Activity>,
    dialogs: dialogs::Dialogs,

    source_exposure: f64,
    source_white_balance: crate::raw::SourceWhiteBalance,
    inspector_tab: ui::InspectorTab,
    preferences: preferences::Preferences,
    preference_store: Option<preferences::Store>,
    memory_pressure: memory::Pressure,
    memory_watch: Option<crate::application::Task<()>>,
    document: DocumentScope,

    allow_close: bool,
    // Shutdown closes the loader even if background jobs still hold a provider.
    source_loader: Option<source_loading::SourceLoader>,
    source_backend: Option<Arc<dyn source_loading::SourceProvider>>,
    gpu: Option<GpuHandles>,
    dust_search: antitone_dust_detection::search::FindDust,
}

impl Editor {
    fn preview_target(&self) -> OutputTarget {
        self.display.target(self.document.target())
    }

    fn context<'scope>(&self, runtime: &UiContext<'scope, Self>) -> context::Context<'scope> {
        context::Context::new(
            runtime.executor(),
            &self.activities,
            &self.dialogs,
            &self.status,
        )
    }

    fn photo_pick_available(&self) -> bool {
        self.tool_start_available()
            && self
                .document
                .viewer
                .id()
                .is_some_and(|id| self.document.accepted().project.source(id).is_ok())
    }

    fn regions(&self) -> spatial::Regions {
        self.document.spatial.handle(self.source_backend.clone())
    }

    fn start_auto_crop(&mut self, photos: Vec<SourceId>, cx: &UiContext<'_, Self>) {
        let regions = self.regions();
        let context = self.context(cx);
        if self
            .document
            .auto_crop
            .start_review(photos, regions, &context)
            .is_some()
        {
            self.enter_tool_view();
        }
    }

    fn cancel_spatial(&mut self) {
        if self.document.spatial.cancel() {
            self.status.set(spatial::CANCELLED);
        }
    }

    fn interaction_blocked(&self) -> bool {
        self.activities.has_modal()
    }

    pub fn new(device: &wgpu::Device, queue: &crate::gpu::submission::Queue) -> Self {
        let hardware = cache_limits::Hardware::current(Some(device));
        let evaluation = crate::evaluation::Context::new(device, Default::default())
            .with_source_texture_limit(hardware.source_texture_bytes());
        let looks = Arc::new(crate::photographic::stages::look::Looks::new(device));
        let display = crate::rendering::preview::PreviewRenderer::new(
            evaluation.clone(),
            queue.clone(),
            looks,
        );

        // Active GPU work has a separate budget from retained pixels.
        // When RAM is unknown, leave source development on CPU.
        let working_bytes = (crate::sys::physical_memory() / 4).min(3 << 30);
        let loader = source_loading::SourceLoader::with_gpu(device, queue, working_bytes);
        let sources = loader.provider(None);

        let mut editor = Self::state();
        editor.initialize_viewer(display.clone());
        editor.gpu = Some(GpuHandles {
            evaluation,
            queue: queue.clone(),
        });
        editor.source_loader = Some(loader);
        let disk = crate::sys::cache_dir("antitone").map(|root| {
            crate::source::camera_previews::disk::DiskCache::at(root.join("thumbnails-v5"))
        });
        let cache = editor.document.cache.clone();
        let acquisition =
            crate::acquisition::Acquisition::new(sources.clone(), cache.clone(), disk);
        editor.source_backend = Some(sources);
        editor
            .document
            .viewer
            .set_acquisition(Some(acquisition.clone()));
        editor.document.acquisition = Some(acquisition.clone());
        editor.document.thumbnails =
            Thumbnails::new(display, cache, acquisition, hardware.thumbnail_bytes());
        editor.set_cache_limits(hardware.defaults());
        editor.scopes = Scopes::new(device);
        editor
    }

    fn replacement(&self, document: Document) -> DocumentScope {
        self.document
            .replacement(document, self.source_backend.clone())
    }

    fn install_project(&mut self, document: Document) {
        self.end_tool();
        self.document = self.replacement(document);
        self.welcome = false;
        self.apply_cache_budgets();
        self.canvas_frame = Default::default();
        self.remember_imported_lut();
        self.status.set("Project ready");
    }

    fn activate_project(
        &mut self,
        document: Document,
        selected: Option<SourceId>,
        cx: &UiContext<'_, Self>,
    ) {
        self.install_project(document);
        if let Some(id) = selected.or_else(|| self.document.accepted().project.source_ids().next())
        {
            self.browse_photo(id, cx);
        }
        if let Some(issue) = self.project_display_issue() {
            drop(self.dialogs.report(dialogs::Message {
                severity: ui::Severity::Warning,
                title: issue.summary(),
                explanation: "The project opened with all settings intact. Preview omits the unavailable effect. Change or reset it before exporting a display image.".into(),
                details: issue.cause().to_string(),
            }));
        }
    }

    fn accept_external(&mut self, opened: external_edit::Opened, cx: &UiContext<'_, Self>) {
        let selected = opened.session.selected();
        self.activate_project(opened.document, Some(selected), cx);
        self.document.external_edit.session = Some(Arc::new(opened.session));
    }

    #[cfg(test)]
    fn set_source_backend(
        &mut self,
        backend: Option<Arc<dyn source_loading::SourceProvider>>,
        disk: Option<crate::source::camera_previews::disk::DiskCache>,
    ) {
        self.source_backend = backend.clone();
        let acquisition = backend.map(|backend| {
            crate::acquisition::Acquisition::new(backend, self.document.cache.clone(), disk)
        });
        self.document.viewer.set_acquisition(acquisition.clone());
        self.document.acquisition = acquisition;
    }

    fn initialize_viewer(&mut self, renderer: Arc<crate::rendering::preview::PreviewRenderer>) {
        self.display = canvas::preview::Display::new(renderer);
        self.document
            .viewer
            .set_preview(self.display.photo_preview());
    }

    pub fn open_initial(&mut self, path: PathBuf, cx: &UiContext<'_, Self>) {
        if files::is_raw_path(&path) {
            self.add_raws(vec![path], cx);
        } else {
            self.open_project(path, cx);
        }
    }

    fn state() -> Self {
        let document = Document::default().into();
        let workspace_input = workspace_input::WorkspaceInput::default();
        let mut preferences = preferences::Preferences::default();
        preferences.cache_limits = Some(cache_limits::Hardware::current(None).defaults());
        let mut editor = Self {
            source_loader: None,
            source_backend: None,
            gpu: None,
            dust_search: crate::inference::find_dust(),
            scopes: Scopes::default(),
            fullscreen: None,
            canvas_frame: Default::default(),
            display: Default::default(),
            started: false,
            menus: menu::Menus::default(),
            panel: None,
            welcome: false,
            #[cfg(test)]
            picker_results: Default::default(),
            treatments: Default::default(),
            status: "Add scans to begin".into(),
            activities: Activities::new(workspace_input.clone()),
            #[cfg(test)]
            fixture_activity: None,
            dialogs: dialogs::Dialogs::new(workspace_input.clone()),
            workspace_input,

            source_exposure: 0.,
            source_white_balance: Default::default(),
            inspector_tab: ui::InspectorTab::default(),
            preferences,
            preference_store: None,
            #[cfg(not(test))]
            memory_pressure: crate::sys::memory_pressure(),
            #[cfg(test)]
            memory_pressure: memory::Pressure::Normal,
            memory_watch: None,

            document,
            allow_close: false,
        };
        editor.apply_cache_budgets();
        editor
    }

    #[cfg(test)]
    fn dmin(&self) -> Option<DVec3> {
        match self.document.accepted().project.input {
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
        } = &mut *self.negative_mut()
        {
            *dmin = value;
        }
    }

    #[cfg(test)]
    fn gamma_balance(&self) -> Balance {
        match self.document.accepted().project.input {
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
        } = &mut *self.negative_mut()
        {
            *balance = value;
        }
    }

    #[cfg(test)]
    fn set_gamma(&mut self, value: f64) {
        if let InputSettings::Film {
            interpretation: crate::processing::FilmInterpretation::Negative { gamma, .. },
            ..
        } = &mut *self.negative_mut()
        {
            *gamma = value;
        }
    }

    #[cfg(test)]
    fn set_response(&mut self, value: crate::processing::Response) {
        if let InputSettings::Film {
            interpretation: crate::processing::FilmInterpretation::Negative { response, .. },
            ..
        } = &mut *self.negative_mut()
        {
            *response = value;
        }
    }

    #[cfg(test)]
    fn negative_mut(&mut self) -> std::cell::RefMut<'_, InputSettings> {
        std::cell::RefMut::map(self.document.fixture(), |document| {
            if !document.project.input.is_negative() {
                document.project.input = InputSettings::default();
            }
            &mut document.project.input
        })
    }

    #[cfg(test)]
    fn response(&self) -> crate::processing::Response {
        Self::response_of(&self.document.accepted().project.input)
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
        match self.document.accepted().project.input {
            InputSettings::Film {
                interpretation: crate::processing::FilmInterpretation::Negative { gamma, .. },
                ..
            } => gamma,
            InputSettings::Digital {} => crate::processing::DEFAULT_GAMMA,
        }
    }

    fn calibration(&self) -> Option<Calibration> {
        self.document
            .accepted()
            .project
            .input
            .calibration()
            .and_then(|calibration| calibration.validate().ok())
    }

    fn input(&self) -> InputSettings {
        self.document.project_snapshot().input.clone()
    }

    #[cfg(test)]
    fn load_input(&mut self, input: InputSettings) {
        self.document.fixture().project.input = input;
    }
}

impl host::App for Editor {
    const INITIAL_WINDOW_SIZE: winit::dpi::LogicalSize<f64> =
        winit::dpi::LogicalSize::new(1100.0, 800.0);

    fn document_title(&self) -> Option<host::DocumentTitle> {
        let name = self
            .document
            .accepted()
            .path
            .as_ref()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled".into());
        Some(host::DocumentTitle {
            name,
            modified: self.document.dirty(),
        })
    }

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
        self.display.set_output(target, linear_srgb_to_composite);
    }

    fn processing_revision(&self) -> Option<(u64, u64)> {
        let source = self.document.viewer.id()?;
        self.document
            .viewer
            .revision()
            .map(|revision| (source.0, revision))
    }

    fn on_exit(&mut self) {
        self.document.viewer.clear();
        if let Some(loader) = &self.source_loader {
            loader.close();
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
