use super::*;

/// Construct one captured photographic calculation through its real component admission.
pub(super) fn photograph(
    document: &Document,
    source: SourceId,
    limits: &wgpu::Limits,
) -> Result<Arc<crate::image_recipe::ImageRecipe>, Error> {
    let recipe = Arc::new(document.image_recipe(source)?);
    super::processing::recipe_stages(&recipe, limits)?;
    Ok(recipe)
}

pub(super) fn source_grid(document: &Document, id: SourceId) -> Arc<crate::scan::AnalysisInput> {
    let loader = crate::source::SourceLoader::new();
    let samples = pollster::block_on(source_sampling::Sampler::default().acquire(
        document,
        id,
        loader.provider(None),
        &Default::default(),
    ))
    .unwrap()
    .unwrap();
    loader.close();
    samples.grid
}

// Feature scenarios exercise real owners; this catalogue is test data only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FailureCase {
    FlatReference,
    FlatSupport,
    FlatCorrection,
    Save,
    Export,
    Treatment,
}

impl FailureCase {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::FlatReference => "Could not prepare reference",
            Self::FlatSupport => "Area not accepted",
            Self::FlatCorrection => "Could not change correction",
            Self::Save => "Could not save project",
            Self::Export => "Could not export image",
            Self::Treatment => "Could not prepare colour treatment",
        }
    }
}
impl Editor {
    pub(super) fn block_with_decision(&mut self) {
        drop(self.dialogs.show(|context, id, escape| {
            ui::DecisionDialog::new("Pending decision", "Fixture decision", "Continue")
                .show(context, id, escape)
        }));
    }

    pub(super) fn report_failure(&mut self, scenario: FailureCase, details: String) {
        match scenario {
            FailureCase::FlatReference => {
                drop(self.dialogs.report(flat::reference_failed(details)))
            }
            FailureCase::FlatSupport => drop(self.dialogs.report(flat::support_failed(details))),
            FailureCase::FlatCorrection => {
                drop(self.dialogs.report(flat::correction_failed(details)))
            }
            FailureCase::Save => self.save_failed(details),
            FailureCase::Export => self.export_failed(details),
            FailureCase::Treatment => self.treatment_failed(details),
        }
    }
}

// Test scenarios select real feature entry points; production has no picker catalogue.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum PickerCase {
    Dmin,
    Gamma,
    FilmWb,
    Wb,
}

impl PickerCase {
    pub(super) fn display(self) -> picking::Display {
        match self {
            Self::Dmin => calibration::DMIN,
            Self::Gamma => calibration::GAMMA,
            Self::FilmWb => white_balance::FILM_BASELINE,
            Self::Wb => white_balance::LAYER,
        }
    }
}

impl Editor {
    pub(super) fn test_pass(&self) -> ui::Pass<'static> {
        self.widgets.pass(
            self.context(&UiContext::render_only()),
            &self.workspace_input,
        )
    }

    pub(super) fn begin_test_picker(&mut self, case: PickerCase, cx: &UiContext<'_, Self>) {
        if !self.tool_start_available() {
            return;
        }
        match case {
            PickerCase::Dmin => self.start_dmin_pick(cx),
            PickerCase::Gamma => self.start_gamma_pick(cx),
            PickerCase::FilmWb => self.start_film_balance(cx),
            PickerCase::Wb => {
                let context = self.context(cx);
                self.document.viewer.visit.panel.start_test_pick(&context);
            }
        }
    }

    pub(super) fn picker_task(&self, case: PickerCase) -> Option<&crate::application::Task<()>> {
        let visit = &self.document.viewer.visit;
        match case {
            PickerCase::Dmin => visit.conversion.dmin.as_ref(),
            PickerCase::Gamma => visit.conversion.gamma.as_ref(),
            PickerCase::FilmWb => visit.conversion.white_balance.as_ref(),
            PickerCase::Wb => visit.panel.white_balance_task(),
        }
    }
}

use crate::photographic::parameters::ProcessingParameters;
mod viewer;
mod workspace;

impl Editor {
    pub(in crate::editor) fn set_test_busy(&mut self, busy: bool) {
        self.fixture_activity = busy.then(|| {
            self.activities
                .start(ActivityOptions::new("Working…").modal())
        });
    }
}

pub(super) fn dng_with_red_as_shot(bytes: &[u8]) -> Vec<u8> {
    let mut changed = bytes.to_vec();
    assert_eq!(&changed[..2], b"II");
    let ifd = u32::from_le_bytes(changed[4..8].try_into().unwrap()) as usize;
    let count = u16::from_le_bytes(changed[ifd..ifd + 2].try_into().unwrap());
    let entry = (0..usize::from(count))
        .map(|i| ifd + 2 + i * 12)
        .find(|&i| u16::from_le_bytes(changed[i..i + 2].try_into().unwrap()) == 50728)
        .expect("authored AsShotNeutral");
    assert_eq!(
        u16::from_le_bytes(changed[entry + 2..entry + 4].try_into().unwrap()),
        5
    );
    let offset = u32::from_le_bytes(changed[entry + 8..entry + 12].try_into().unwrap()) as usize;
    // Only the first neutral denominator changes: the declared as-shot red gain is now 2.
    assert_eq!(&changed[offset..offset + 8], &[1, 0, 0, 0, 1, 0, 0, 0]);
    changed[offset + 4..offset + 8].copy_from_slice(&2_u32.to_le_bytes());
    changed
}

pub(super) fn with_registered_photo(editor: &mut Editor) {
    editor
        .document
        .fixture()
        .register_fixture(
            crate::project::Source {
                starting_ev: None,
                id: SourceId(0),
                path: "fixture.ARW".into(),

                adjustment_layers: Some(crate::project::AdjustmentLayers::with_default_global()),
                repairs: Default::default(),
                orientation: Some(Default::default()),
                crop: None,
            },
            [0, 0, 900, 600],
        )
        .unwrap();
}

impl Editor {
    /// Expected viewer intent, independent of the actual request submitted during paint.
    pub(super) fn expected_preview(&self) -> Result<crate::image_recipe::ImageRecipe, Error> {
        if let Some(source) = self.mask_preview_source() {
            let project = self.document.project_snapshot();
            return document::registered_recipe(
                &project,
                &source,
                &self.document.accepted().photo_facts(&source),
            );
        }
        self.document.repair_preview()
    }
}

pub(super) fn fixture() -> Editor {
    let mut editor = Editor::state();
    editor.set_dmin(Some(DVec3::new(0.2, 0.15, 0.1)));
    editor
}

pub(super) fn fixture_gpu() -> &'static (wgpu::Device, crate::gpu::submission::Queue) {
    static GPU: std::sync::OnceLock<(wgpu::Device, crate::gpu::submission::Queue)> =
        std::sync::OnceLock::new();
    GPU.get_or_init(|| {
        pollster::block_on(async {
            let instance = crate::gpu::instance();
            let adapter = instance
                .request_adapter(&Default::default())
                .await
                .expect("workflow tests require Metal");
            crate::gpu::submission::request_device(&adapter, &Default::default())
                .await
                .unwrap()
        })
    })
}

/// Real resource services and authored inputs for command/outcome tests.
pub(super) fn authored_fixture(paths: &[&str]) -> Editor {
    let (device, queue) = fixture_gpu();
    let mut editor = Editor::new(device, queue);
    editor.set_source_backend(editor.source_backend.clone(), None);
    editor.disable_thumbnails();
    if !paths.is_empty() {
        let root =
            PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../..")).join("tests/fixtures/raw");
        let paths = paths.iter().map(|path| root.join(path)).collect();
        editor = complete_document_operation(editor, Duration::from_secs(60), |e, cx| {
            e.add_raws(paths, cx)
        });
        assert!(
            editor.document.view().loaded().is_some(),
            "{}",
            editor.status
        );
        inspect_fixture_headers(&mut editor);
    }
    editor
}

pub(super) fn inspect_fixture_headers(editor: &mut Editor) {
    let document = editor.document.accepted();
    for id in document.project.source_ids() {
        document.inspect_fixture(id, crate::source::SourceLoader::new().provider(None));
    }
}

/// The comparison baseline for file assertions, including facts known before Save.
pub(super) fn project_for_save(document: &Document) -> super::editing::ProjectVersion {
    document.persisted_project()
}

pub(super) fn accepted_input(editor: Editor, input: InputSettings) -> Editor {
    let selected = editor.document.view().id();
    let editor = complete_document_operation(editor, Duration::from_secs(30), |editor, cx| {
        editor.request_input(input.clone(), cx);
        if editor.document.input_change.is_some() {
            editor.dialogs.answer_for_test("Switch stage");
        }
    });
    assert_eq!(
        editor.document.accepted().project.input,
        input,
        "{}",
        editor.status
    );
    assert_eq!(editor.document.view().id(), selected);
    if selected.is_some() {
        assert!(
            editor.document.view().loaded().is_some(),
            "{}",
            editor.status
        );
    }
    editor
}

pub(super) fn with_document_services(mut editor: Editor) -> Editor {
    let renderer = editor
        .display
        .renderer
        .get_or_insert_with(|| {
            let (device, queue) = fixture_gpu();
            display::DisplayFixture::for_device(device).renderer(queue)
        })
        .clone();
    editor.gpu = Some(GpuHandles {
        evaluation: renderer.evaluation().clone(),
        queue: renderer.queue().clone(),
    });
    editor.set_source_backend(
        Some(crate::source::SourceLoader::new().provider(None)),
        None,
    );
    editor
}

// Recover owned state only after the live continuation has retired.
pub(super) fn complete_document_operation(
    editor: Editor,
    timeout: Duration,
    start: impl FnOnce(&mut Editor, &UiContext<'_, Editor>),
) -> Editor {
    let owner = std::cell::RefCell::new(Some(editor));
    {
        let mut app = crate::application::test_support::TestApplication::new(&owner, || {});
        app.enter(start);
        // These reusable fixtures outlive this executor; settle the initial canvas work too.
        app.run_until(timeout, |editor| {
            !editor.document.write.pending()
                && !editor.editing()
                && !editor.document.files.opening()
                && !editor.document.view().loading()
                && !editor.document.view().preview().preparing_proxy()
        });
        app.close_execution();
    }
    owner.into_inner().unwrap()
}

pub(super) fn complete_export_operation(
    editor: Editor,
    timeout: Duration,
    start: impl FnOnce(&mut Editor, &UiContext<'_, Editor>),
) -> Editor {
    let owner = std::cell::RefCell::new(Some(editor));
    {
        let mut app = crate::application::test_support::TestApplication::new(&owner, || {});
        app.enter(start);
        app.run_until(timeout, |editor| editor.document.export.operation.is_none());
        app.close_execution();
    }
    owner.into_inner().unwrap()
}

pub(super) fn complete_reference_operation(
    editor: Editor,
    timeout: Duration,
    start: impl FnOnce(&mut Editor, &UiContext<'_, Editor>),
) -> Editor {
    assert!(!editor.measurement_pending());
    let owner = std::cell::RefCell::new(Some(editor));
    {
        let mut app = crate::application::test_support::TestApplication::new(&owner, || {});
        app.enter(start);
        app.run_until(timeout, |editor| {
            !editor.interaction_blocked() && !editor.document.write.pending()
        });
        app.close_execution();
    }
    owner.into_inner().unwrap()
}

pub(super) fn complete_analysis_preparation(
    editor: Editor,
    timeout: Duration,
    start: impl FnOnce(&mut Editor, &UiContext<'_, Editor>),
) -> Editor {
    complete_analysis_operation(editor, timeout, |e, cx| {
        start(e, cx);
        assert!(e.document.spatial.preparing() || e.analysis_preparing());
    })
}

pub(super) fn complete_analysis_operation(
    editor: Editor,
    timeout: Duration,
    start: impl FnOnce(&mut Editor, &UiContext<'_, Editor>),
) -> Editor {
    let owner = std::cell::RefCell::new(Some(editor));
    {
        let mut app = crate::application::test_support::TestApplication::new(&owner, || {});
        app.enter(|editor, cx| {
            start(editor, cx);
        });
        app.run_until(timeout, |editor| {
            !editor.document.spatial.preparing()
                && !editor.analysis_preparing()
                && !editor.analysis_fitting()
                && !editor.document.view().loading()
                && !editor.interaction_blocked()
        });
        app.close_execution();
    }
    owner.into_inner().unwrap()
}

// Controller fixtures paint supplied state without execution. Workflow commands
// need a live application, driven between frames when completion matters.
pub(in crate::editor) trait UiFixture {
    fn before_frame(&mut self) {}
    fn ui(&mut self, ui: &mut egui::Ui);
}

impl UiFixture for Editor {
    fn ui(&mut self, ui: &mut egui::Ui) {
        self.draw_ui(ui, &UiContext::render_only());
    }
}

pub(in crate::editor) fn paint_controller(editor: &mut impl UiFixture, ui: &mut egui::Ui) {
    editor.ui(ui);
}

impl UiFixture for crate::application::test_support::TestApplication<'_, Editor> {
    fn before_frame(&mut self) {
        self.pump();
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        self.enter(|editor, access| host::App::ui(editor, ui, access));
    }
}

#[test]
fn original_view_worker_renders_the_captured_source() {
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let mut editor = Editor::new(&device, &queue);
        editor.disable_thumbnails();
        editor = complete_document_operation(editor, Duration::from_secs(15), |editor, cx| {
            editor.add_raws(
                vec![
                    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
                        .join("tests/fixtures/raw/roll-0.dng"),
                ],
                cx,
            )
        });
        assert!(
            editor.document.view().loaded().is_some(),
            "{}",
            editor.status
        );
        let view = ViewRequest {
            area: editor.document.view().loaded().unwrap().area(),
            output: [16, 16],
            frame: None,
        };
        let capture = crate::rendering::preview::PhotographRequest::inspection(
            ProcessingParameters::source(),
        )
        .unwrap();
        let source = editor.source_context().unwrap().source;
        let composition =
            Composition::new(view.area, Default::default(), Default::default()).unwrap();
        let request = Arc::new(original_view::Demand {
            capture: capture.clone(),
            target: OutputTarget::Srgb,
            view,
            composition,
            source,
        });

        let frame =
            original_view::OriginalView::prepare(request, editor.display.renderer.clone().unwrap())
                .await
                .unwrap()
                .expect("completed reconstruction");
        assert!(frame.matches_photograph(&capture));
        assert_eq!(frame.frame().output, view.output);
        let pixels = crate::preview_readback::frame_pixels(&device, &queue, &frame);
        assert!(pixels.iter().all(|pixel| pixel[3] == 1.));
        assert!(pixels.iter().any(|pixel| pixel[1] > 0.));
    });
}

#[test]
fn every_picker_preserves_precise_edge_navigation_and_orientation_on_entry() {
    let mut editor = fixture();
    with_registered_photo(&mut editor);
    editor.document.viewer.reset(
        editor
            .document
            .accepted()
            .project
            .sources
            .first()
            .map(|source| source.id),
    );
    editor
        .document
        .fixture()
        .project
        .input
        .scan_orientation_mut()
        .unwrap()
        .flip_horizontal = true;
    editor.photo_orientation_mut().turn_clockwise();
    let area = Rect {
        x: 12,
        y: 7,
        width: 8640,
        height: 5760,
    };
    let composition = Composition::new(
        area,
        editor.document.accepted().project.input.scan_orientation(),
        editor.photo_orientation(),
    )
    .unwrap();
    let canvas = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900., 600.));
    let fit = editor
        .document
        .view()
        .viewport_mut()
        .layout_composition(canvas, composition, 2.);
    editor.document.view().viewport_mut().zoom_at(
        fit,
        2.,
        2.,
        fit.image.min + egui::vec2(10., 10.),
    );
    editor
        .document
        .view()
        .viewport_mut()
        .layout_composition(canvas, composition, 2.);
    let precise = editor.document.view().viewport();
    let geometry = (
        editor.document.accepted().project.input.scan_orientation(),
        editor.photo_orientation(),
    );
    let grade = (
        editor.document.accepted().project.input.film_baseline(),
        editor.photo_settings(),
    );
    for kind in [PickerCase::Dmin, PickerCase::Gamma, PickerCase::Wb] {
        editor.preview_picker(kind);
        assert_eq!(editor.document.view().viewport(), precise);
        assert_eq!(
            (
                editor.document.accepted().project.input.scan_orientation(),
                editor.photo_orientation()
            ),
            geometry
        );
        assert_eq!(
            (
                editor.document.accepted().project.input.film_baseline(),
                editor.photo_settings()
            ),
            grade
        );
        editor.finish_pick(&crate::application::UiContext::render_only());
        assert_eq!(editor.document.view().viewport(), precise);
    }
}

#[test]
fn closed_application_does_not_leave_a_pick_busy() {
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    editor.document.view().set_source(false);
    crate::application::test_support::with_application(editor, |app| {
        app.close_execution();
        app.enter(|editor, access| editor.begin_test_picker(PickerCase::Dmin, access));
        app.pump();
        app.enter(|editor, access| {
            editor.set_test_pick_region(Some(patch()));
            editor.apply_pick(access);
            assert!(!editor.interaction_blocked());
            assert!(editor.status.get().contains("stopped"));
            assert!(!editor.document.view().showing_source());
        });
    });
}

// Geometry/presentation fixtures use authored native ownership but synthetic display geometry.
// Numerical measurement checks instead load coherent authored sources through production paths.
impl Editor {
    pub(super) fn preview_picker(&mut self, kind: PickerCase) {
        if self.prepare_tool() {
            self.document.viewer.visit.picker.preview(kind.display());
        }
    }

    pub(super) fn finish_pick(&mut self, cx: &UiContext<'_, Self>) {
        if self.document.analysis_review().is_some() {
            self.status
                .set("Analysis review cancelled; grade unchanged");
            self.end_analysis_review(cx);
        } else if self.document.viewer.visit.picker.display().is_some() {
            self.end_tool();
        }
    }

    pub(super) fn apply_pick(&mut self, cx: &UiContext<'_, Self>) {
        if self.has_hosted_tool() {
            self.dispatch_tool(tool::Action::Primary, cx);
        }
    }

    pub(super) fn test_pick(&self) -> Option<picking::Display> {
        self.document.viewer.visit.picker.display()
    }

    pub(super) fn picking(&self) -> bool {
        self.document.viewer.visit.picker.display().is_some()
    }

    pub(super) fn test_pick_region(&self) -> Option<Coverage> {
        if let Some(state) = self.document.flat_edit() {
            return state.borrow().region;
        }
        if self.picking() {
            self.document.viewer.visit.picker.region()
        } else {
            self.document.analysis_region()
        }
    }

    pub(super) fn set_test_pick_region(&mut self, region: Option<Coverage>) {
        if let Some(state) = self.document.flat_edit() {
            state.borrow_mut().region = region;
            return;
        }
        if self.picking() {
            self.document.viewer.visit.picker.set_region(region);
        } else if let Some(region) = region {
            self.document.set_analysis_region(region);
        }
    }

    pub(super) fn submit_test_picker(&mut self) -> bool {
        if !self.picking() {
            return false;
        }
        self.hosted_action(tool::Action::Primary);
        true
    }
}

pub(super) fn trace_pixels(
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
    trace: &wgpu::Buffer,
) -> Vec<[f32; 4]> {
    use crate::scopes::PLANE_LEN;
    use std::time::Duration;
    let size = (PLANE_LEN * size_of::<[f32; 4]>()) as u64;
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("scope trace readback"),
        size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_buffer_to_buffer(trace, 0, &staging, 0, size);
    let submission = queue.submit([encoder.finish()]);
    let (send, receive) = std::sync::mpsc::channel();
    staging.map_async(wgpu::MapMode::Read, .., move |result| {
        send.send(result).unwrap();
    });
    let timeout = Duration::from_secs(30);
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(timeout),
        })
        .unwrap();
    receive.recv_timeout(timeout).unwrap().unwrap();
    let mapped = staging.get_mapped_range(..).unwrap();
    let pixels: &[[f32; 4]] = bytemuck::cast_slice(&mapped);
    assert!(pixels.iter().flatten().all(|v| (0.0..=1.0).contains(v)));
    pixels.to_vec()
}

pub(super) fn fixture_evaluation() -> &'static crate::evaluation::Context {
    static CONTEXT: std::sync::OnceLock<crate::evaluation::Context> = std::sync::OnceLock::new();
    CONTEXT.get_or_init(|| crate::evaluation::Context::new(&fixture_gpu().0, Default::default()))
}

pub(super) fn camera_proxy(source: &Arc<crate::scan::CapturedSource>) -> crate::scan::SourceProxy {
    crate::photographic::camera::proxy(fixture_evaluation(), &fixture_gpu().1, source).unwrap()
}

pub(super) fn captured_fixture() -> Arc<crate::scan::CapturedSource> {
    let file = crate::raw_fixture::bayer_dng();
    crate::scan::CapturedSource::open(file.path()).unwrap()
}

pub(super) fn fixture_proxy(
    renderer: &crate::rendering::preview::PreviewRenderer,
    pixels: Arc<crate::scan::SourceProxy>,
    key: &crate::source::SourceKey,
) -> Arc<crate::rendering::preview::GpuSourceProxy> {
    use crate::{
        rendering::preview::GpuSourceProxies,
        source::{PixelCache, Priority, SourceFuture, SourceKey, SourceProvider, SourceProxies},
    };
    use futures_util::FutureExt;

    struct NoRaw;
    impl SourceProvider for NoRaw {
        fn load_source(&self, _: SourceKey, _: Priority) -> SourceFuture<'_> {
            panic!("supplied proxy samples must not require RAW development")
        }
    }

    let cache = Arc::new(PixelCache::new(0));
    cache.publish_proxy(key.clone(), pixels.clone()).unwrap();
    let cpu = SourceProxies::new(Arc::new(NoRaw), cache, None);
    GpuSourceProxies::new(cpu)
        .cached(renderer, key)
        .now_or_never()
        .expect("resident samples upload in the same pass")
        .unwrap()
        .expect("the fixture holds a live proxy")
}

// A valid paused area-editing phase for presentation/input tests. Lifecycle and
// service behavior use begin_flat_edit with a live application instead.
pub(super) fn paused_reference_fixture(
    editor: &mut Editor,
    reference: NativePhoto,
    region: Option<Rect>,
) {
    let renderer = editor.document.view().preview().renderer().unwrap();
    // Controller fixtures may use a synthetic registration for the working
    // photo. The independent reference always displays its actual capture.
    let key = crate::source::SourceKey::for_load(
        reference.capture.path(),
        reference.capture.file().clone(),
        reference.capture.info(),
    );
    let proxy = fixture_proxy(&renderer, Arc::new(camera_proxy(&reference.capture)), &key);
    let view = Some(canvas::ReferenceImage {
        path: reference.key.path().to_owned(),
        source: reference.capture,
        proxy,
    });
    editor.install_flat_fixture(view, region.map(Coverage::rectangle));
}

pub(super) fn add_ready_fixture(editor: &mut Editor) {
    let proxy_only = editor.display.renderer.is_none();
    if !editor.document.view().preview().working.enabled() {
        let renderer = editor.display.renderer.clone().unwrap_or_else(|| {
            let instance = crate::gpu::instance();
            let adapter =
                pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
            let (device, queue) = pollster::block_on(crate::gpu::submission::request_device(
                &adapter,
                &Default::default(),
            ))
            .unwrap();
            display::DisplayFixture::for_device(&device).renderer(&queue)
        });
        editor.initialize_viewer(renderer);
    }
    // Controller tests supply a synthetic proxy, not a matching native RAW.
    editor.document.view().preview_mut().working.proxy_only = proxy_only;
    let renderer = editor.display.renderer.clone().unwrap();
    let pixels = Arc::new(
        crate::scan::SourceProxy::from_cached(
            [1, 1],
            vec![[0.015, 0.015, 0.015, 0.]],
            glam::DMat3::IDENTITY,
        )
        .unwrap(),
    );
    let info = crate::source::SourceInfo::synthetic(
        [12, 7, 864, 576],
        glam::DMat3::IDENTITY.to_cols_array_2d(),
    );
    let registration = Source {
        starting_ev: None,
        id: SourceId(0),
        path: "current.ARW".into(),

        adjustment_layers: Some(
            crate::project::AdjustmentLayers::with_global(editor.photo_settings()).unwrap(),
        ),
        repairs: Default::default(),
        orientation: Some(editor.photo_orientation()),
        crop: editor.photo_crop(),
    };
    let id = editor
        .document
        .fixture()
        .register_resolved(registration, info)
        .unwrap();
    editor.document.viewer.reset(Some(id));
    crate::editor::source::testing::capture_selected_demand(editor);
    let key = editor.document.accepted().source_key(id).unwrap();
    let proxy = fixture_proxy(&renderer, pixels, &key);
    editor.document.view().set_loaded(Some(NativePhoto {
        reference: None,
        capture: captured_fixture(),
        key,
    }));
    if proxy_only {
        // Controller-only surfaces have no executor. Supply a ready synthetic
        // photograph for both the ordinary canvas and source pickers.
        use crate::rendering::preview::PhotographRequest;
        let viewer = editor.document.view();
        let mut frame =
            crate::frame_raster::FrameRaster::full(viewer.composition().unwrap()).unwrap();
        frame.output = [1, 1];
        let target = editor.display.target(editor.document.target());
        let inspection = PhotographRequest::inspection(ProcessingParameters::source()).unwrap();
        let prepare = |capture| {
            pollster::block_on(renderer.request_frame(&proxy, frame, capture, target)).unwrap()
        };
        prepare(inspection);
        if editor.dmin().is_some() || !editor.document.accepted().project.input.is_negative() {
            prepare(PhotographRequest::Recipe(Arc::new(
                viewer.photograph().unwrap(),
            )));
        }
    }
    editor.document.view().preview_mut().set_proxy(proxy);
}

#[test]
fn startup_typography_preserves_an_already_completed_source_failure() {
    let editor = fixture();
    let context = egui::Context::default();
    context.options_mut(|options| options.max_passes = std::num::NonZeroUsize::new(1).unwrap());
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| {
            let id = editor
                .document
                .fixture()
                .register(Source::new("unavailable.ARW".into()))
                .unwrap();
            editor.browse_photo(id, cx);
            crate::editor::source::testing::complete(editor, Err("Source unavailable".into()));

            for _ in 0..2 {
                let mut output = context.run_ui(egui::RawInput::default(), |ui| {
                    editor.ui(ui);
                });
                output.textures_delta.clear();
                assert!(editor.started);
                assert!(!editor.interaction_blocked());
                assert_eq!(editor.status.get(), "Source unavailable");
                assert!(
                    !output.viewport_output[&egui::ViewportId::ROOT]
                        .commands
                        .iter()
                        .any(|command| matches!(command, egui::ViewportCommand::InnerSize(_))),
                    "UI startup must not resize the native window after creation",
                );
            }
        });
    });
}

pub(super) fn app_frame(
    editor: &mut impl UiFixture,
    context: &egui::Context,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Rect)> {
    editor.before_frame();
    ui::configure_fonts(context);
    context.enable_accesskit();
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1100., 800.),
            )),
            events,
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| editor.ui(ui));
        },
    );
    output.textures_delta.clear();
    ui_labels(output)
}

pub(super) fn ui_labels(output: egui::FullOutput) -> Vec<(String, egui::Rect)> {
    let mut labels: Vec<_> = output
        .shapes
        .into_iter()
        .filter_map(|shape| {
            if let egui::Shape::Text(text) = shape.shape {
                Some((
                    text.galley.job.text.clone(),
                    text.galley.rect.translate(text.pos.to_vec2()),
                ))
            } else {
                None
            }
        })
        .collect();
    let painted: std::collections::HashSet<_> =
        labels.iter().map(|(label, _)| label.clone()).collect();
    if let Some(update) = output.platform_output.accesskit_update {
        for (_, node) in update.nodes {
            if let (Some(label), Some(bounds)) = (node.label(), node.bounds())
                && !painted.contains(label)
            {
                labels.push((
                    label.into(),
                    egui::Rect::from_min_max(
                        egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
                        egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
                    ),
                ));
            }
        }
    }
    labels
}

#[test]
fn crop_drawer_and_photo_toolbar_are_independent_of_inspector_tab() {
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    let saved = (
        editor.document.accepted().project.input.film_baseline(),
        editor.photo_settings(),
        editor.photo_crop(),
        editor.document.accepted().project.input.scan_orientation(),
        editor.photo_orientation(),
    );
    editor.begin_crop();
    let draft = editor.document.crop_edit().unwrap().draft;
    for width in [270., 315.] {
        let context = egui::Context::default();
        let mut previous_layout = None;
        for tab in [
            ui::InspectorTab::Conversion,
            ui::InspectorTab::Photo,
            ui::InspectorTab::Rendering,
        ] {
            editor.inspector_tab = tab;
            for _ in 0..3 {
                controls_frame_sized(&mut editor, &context, width, 600., vec![]);
            }
            let text = controls_frame_sized(&mut editor, &context, width, 600., vec![]);
            let tabs = text.iter().find(|(s, _)| s == "Conversion").unwrap().1;
            let toolbar = text.iter().find(|(s, _)| s == "Turn left").unwrap().1;
            assert!(toolbar.top() > tabs.bottom());
            for label in [
                "Cancel",
                "Apply",
                "Aspect",
                "Angle",
                "Show thirds guides",
                "Reset draft",
            ] {
                assert!(
                    text.iter()
                        .any(|(s, rect)| s == label && rect.bottom() <= tabs.top()),
                    "{label} belongs to the drawer above the tabs"
                );
            }
            let guides = text
                .iter()
                .find(|(s, _)| s == "Show thirds guides")
                .unwrap()
                .1;
            let layout = (toolbar, tabs.top() - guides.bottom());
            if let Some(previous) = previous_layout {
                assert_eq!(layout, previous);
            }
            previous_layout = Some(layout);
        }
    }
    assert_eq!(editor.document.crop_edit().unwrap().draft, draft);
    assert_eq!(
        (
            editor.document.accepted().project.input.film_baseline(),
            editor.photo_settings(),
            editor.photo_crop(),
            editor.document.accepted().project.input.scan_orientation(),
            editor.photo_orientation()
        ),
        saved
    );
}

#[test]
fn tab_clicks_show_only_the_selected_scope_without_changing_view_or_crop_draft() {
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    editor.started = true;
    editor.scopes.visible = false;
    editor.inspector_tab = crate::editor::ui::InspectorTab::Photo;
    *editor.photo_crop_mut() = Some(Crop::from_region(Rect {
        x: 200,
        y: 140,
        width: 127,
        height: 79,
    }));
    editor.photo_orientation_mut().turn_clockwise();
    editor
        .document
        .fixture()
        .project
        .input
        .scan_orientation_mut()
        .unwrap()
        .flip_horizontal = true;
    editor.document.view().viewport_mut().zoom = Some(2.);
    let context = egui::Context::default();
    for editing in [false, true] {
        if editing {
            editor.begin_crop();
        }
        for _ in 0..3 {
            app_frame(&mut editor, &context, vec![]);
        }
        let state = (
            editor.document.accepted().project.input.scan_orientation(),
            editor.photo_orientation(),
            editor.photo_crop(),
            editor.document.accepted().project.input.film_baseline(),
            editor.photo_settings(),
            editor.dmin(),
            editor.document.view().showing_source(),
            editor.document.target(),
        );
        let viewport = editor.document.view().viewport();
        let signature = editor.document.view().preview().working.capture().cloned();
        let draft = editor.document.crop_edit().map(|edit| edit.draft);
        let image = if editing {
            editor.document.crop_edit().unwrap().layout.unwrap().image
        } else {
            editor.canvas_layout().unwrap().0.image
        };
        for (tab, label, heading, hidden) in [
            (
                ui::InspectorTab::Conversion,
                "Conversion",
                "Scan geometry",
                "Add global",
            ),
            (
                ui::InspectorTab::Photo,
                "Photo",
                "Add global",
                "Scan geometry",
            ),
            (ui::InspectorTab::Project, "Project", "Tone", "Add global"),
            (
                ui::InspectorTab::Rendering,
                "Rendering",
                "LUT",
                "Scan geometry",
            ),
        ] {
            let labels = app_frame(&mut editor, &context, vec![]);
            let button = labels.iter().find(|(s, _)| s == label).unwrap().1.center();
            for pressed in [true, false] {
                app_frame(
                    &mut editor,
                    &context,
                    vec![
                        egui::Event::PointerMoved(button),
                        egui::Event::PointerButton {
                            pos: button,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
            let labels = app_frame(&mut editor, &context, vec![]);
            assert_eq!(editor.inspector_tab, tab);
            assert!(
                labels.iter().any(|(s, _)| s == heading),
                "{tab:?}: {heading} missing from {labels:?}"
            );
            assert!(!labels.iter().any(|(s, _)| s == hidden));
            assert_eq!(
                (
                    editor.document.accepted().project.input.scan_orientation(),
                    editor.photo_orientation(),
                    editor.photo_crop(),
                    editor.document.accepted().project.input.film_baseline(),
                    editor.photo_settings(),
                    editor.dmin(),
                    editor.document.view().showing_source(),
                    editor.document.target()
                ),
                state
            );
            assert_eq!(editor.document.view().viewport(), viewport);
            assert!(
                editor.document.view().preview().working.capture() == signature.as_ref(),
                "switching tabs preserves photographic intent"
            );
            assert_eq!(editor.document.crop_edit().map(|edit| edit.draft), draft);
            let next_image = if editing {
                editor.document.crop_edit().unwrap().layout.unwrap().image
            } else {
                editor.canvas_layout().unwrap().0.image
            };
            assert_eq!(next_image, image);
        }
    }
}

#[test]
fn crop_explicit_zoom_can_leave_the_frame_offscreen_and_fit_restores_it() {
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    *editor.photo_crop_mut() = Some(Crop::from_region(Rect {
        x: 20,
        y: 15,
        width: 20,
        height: 15,
    }));

    editor.started = true;
    editor.begin_crop();
    let context = egui::Context::default();
    for _ in 0..3 {
        app_frame(&mut editor, &context, vec![]);
    }
    let layout = editor.document.crop_edit().unwrap().layout.unwrap();
    assert!(layout.canvas.shrink(19.).contains_rect(layout.image));
    let zoom = layout.scale * context.pixels_per_point();
    let text = app_frame(&mut editor, &context, vec![]);
    let button = text.iter().find(|(s, _)| s == "100%").unwrap().1.center();
    for pressed in [true, false] {
        app_frame(
            &mut editor,
            &context,
            vec![
                egui::Event::PointerMoved(button),
                egui::Event::PointerButton {
                    pos: button,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    for _ in 0..3 {
        app_frame(&mut editor, &context, vec![]);
    }
    let explicit = editor.document.crop_edit().unwrap().layout.unwrap();
    assert!(explicit.image.center().distance(explicit.canvas.center()) < 0.001);
    assert_eq!(explicit.scale * context.pixels_per_point(), 1.);
    editor.document.with_crop_viewport(|viewport| {
        viewport.pan(
            explicit,
            context.pixels_per_point(),
            egui::vec2(explicit.canvas.width() * 2., 0.),
        );
    });
    app_frame(&mut editor, &context, vec![]);
    let offscreen = editor.document.crop_edit().unwrap().layout.unwrap();
    assert!(!offscreen.image.intersects(offscreen.canvas));
    assert!(!editor.document.view().preview().working.preparing());
    let text = app_frame(&mut editor, &context, vec![]);
    let fit = text
        .iter()
        .find(|(s, _)| s == "Fit crop")
        .unwrap()
        .1
        .center();
    for pressed in [true, false] {
        app_frame(
            &mut editor,
            &context,
            vec![
                egui::Event::PointerMoved(fit),
                egui::Event::PointerButton {
                    pos: fit,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    let fitted = editor.document.crop_edit().unwrap().layout.unwrap();
    assert!(
        (fitted.scale * context.pixels_per_point() - zoom).abs() < 1e-6,
        "crop Fit changed: {layout:?} -> {fitted:?}; zoom={zoom}; widths={:?} heights={:?}",
        [layout.canvas.width(), fitted.canvas.width()],
        [layout.canvas.height(), fitted.canvas.height()]
    );
    assert!(fitted.canvas.shrink(19.).contains_rect(fitted.image));
}

#[test]
fn crop_button_and_enter_escape_keys_apply_or_restore_the_starting_view() {
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    editor.started = true;
    editor.inspector_tab = crate::editor::ui::InspectorTab::Photo;
    editor.document.view().viewport_mut().zoom = Some(2.);
    let context = egui::Context::default();
    app_frame(&mut editor, &context, vec![]);
    for apply in [false, true] {
        app_frame(
            &mut editor,
            &context,
            vec![
                egui::Event::PointerMoved(egui::pos2(950., 450.)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    phase: egui::TouchPhase::Move,
                    delta: egui::vec2(0., 1000.),
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        for _ in 0..12 {
            app_frame(&mut editor, &context, vec![]);
        }
        let labels = app_frame(&mut editor, &context, vec![]);
        let button = labels
            .iter()
            .find(|(label, _)| label == "Crop & straighten")
            .unwrap_or_else(|| panic!("crop control missing: {labels:?}"))
            .1
            .center();
        let viewport = editor.document.view().viewport();
        let crop = editor.photo_crop();
        for pressed in [true, false] {
            app_frame(
                &mut editor,
                &context,
                vec![
                    egui::Event::PointerMoved(button),
                    egui::Event::PointerButton {
                        pos: button,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        assert!(editor.document.crop_edit().is_some());
        let draft = Crop::from_region(Rect {
            x: 100,
            y: 70,
            width: 301,
            height: 203,
        });
        editor.document.crop_state().unwrap().borrow_mut().draft = draft;
        app_frame(
            &mut editor,
            &context,
            vec![egui::Event::Key {
                key: if apply {
                    egui::Key::Enter
                } else {
                    egui::Key::Escape
                },
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(editor.document.crop_edit().is_none());
        if apply {
            assert_eq!(editor.photo_crop(), Some(draft));
            assert!(editor.document.view().viewport().zoom.is_none());
            let (layout, ppp) = editor.canvas_layout().unwrap();
            let expected =
                Viewport::default().layout_composition(layout.canvas, layout.composition, ppp);
            assert_eq!(layout.image, expected.image);
        } else {
            assert_eq!(editor.photo_crop(), crop);
            assert_eq!(editor.document.view().viewport(), viewport);
        }
    }
}

#[test]
fn picker_toolbar_layout_does_not_rescale_a_fitted_composition() {
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    *editor.photo_crop_mut() = Some(Crop::from_region(Rect {
        x: 150,
        y: 100,
        width: 500,
        height: 300,
    }));
    editor.photo_orientation_mut().turn_clockwise();

    editor.started = true;
    editor.document.view().set_source(false);
    let context = egui::Context::default();
    crate::application::test_support::with_application(editor, |app| {
        for kind in [PickerCase::Gamma, PickerCase::Wb, PickerCase::Dmin] {
            for _ in 0..3 {
                app_frame(app, &context, vec![]);
            }
            let (before, _) = app.read(|e| e.canvas_layout().unwrap());
            let viewport = app.read(|e| e.document.view().viewport());
            let source = before.source_point(before.canvas.center());
            app.update(|e| e.preview_picker(kind));
            app_frame(app, &context, vec![]);
            let (after, _) = app.read(|e| e.canvas_layout().unwrap());
            assert_eq!(after.canvas, before.canvas);
            assert_eq!(after.scale, before.scale);
            assert!((after.source_point(after.canvas.center()) - source).length() < 0.002);
            app.enter(|e, cx| e.finish_pick(cx));
            assert_eq!(app.read(|e| e.document.view().viewport()), viewport);
            for _ in 0..3 {
                app_frame(app, &context, vec![]);
            }
            let restored = app.read(|e| e.canvas_layout().unwrap().0);
            assert_eq!(
                restored.image, before.image,
                "{kind:?}: canvas {:?} -> {:?}",
                before.canvas, restored.canvas
            );
        }
    });
}

#[test]
fn neutral_picker_exit_preserves_deliberate_navigation_not_its_initial_fit() {
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    *editor.photo_crop_mut() = Some(Crop::from_region(Rect {
        x: 150,
        y: 100,
        width: 500,
        height: 300,
    }));

    editor.started = true;
    let context = egui::Context::default();
    for kind in [PickerCase::Gamma, PickerCase::Wb] {
        editor.document.view().fit();
        for _ in 0..3 {
            app_frame(&mut editor, &context, vec![]);
        }
        editor.preview_picker(kind);
        app_frame(&mut editor, &context, vec![]);
        let (layout, ppp) = editor.canvas_layout().unwrap();
        editor
            .document
            .view()
            .viewport_mut()
            .zoom_at(layout, ppp, 2., layout.canvas.center());
        app_frame(&mut editor, &context, vec![]);
        let (navigated, _) = editor.canvas_layout().unwrap();
        let anchor = navigated.source_point(navigated.canvas.center());
        editor.finish_pick(&crate::application::UiContext::render_only());
        app_frame(&mut editor, &context, vec![]);
        let (returned, _) = editor.canvas_layout().unwrap();
        assert_eq!(editor.document.view().viewport().zoom, Some(2.));
        assert_eq!(returned.scale, navigated.scale);
        assert!((returned.source_point(returned.canvas.center()) - anchor).length() < 0.002);
    }
}

#[test]
fn crop_draft_cancel_and_apply_are_transactional_and_source_owned() {
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    *editor.photo_crop_mut() = Some(Crop::from_region(Rect {
        x: 150,
        y: 100,
        width: 500,
        height: 300,
    }));

    let directory = tempfile::tempdir().unwrap();
    *editor.document.fixture() = editor
        .document
        .accepted()
        .save(
            &directory.path().join("crop.json"),
            crate::project::Save::New,
        )
        .unwrap();
    let project = editor.document.accepted().project.clone();
    let crop = editor.photo_crop();
    let grade = (
        editor.document.accepted().project.input.film_baseline(),
        editor.photo_settings(),
        editor.dmin(),
    );
    editor.document.view().viewport_mut().zoom = Some(2.);
    let viewport = editor.document.view().viewport();
    editor.begin_crop();
    let draft = Crop::from_region(Rect {
        x: 200,
        y: 120,
        width: 400,
        height: 220,
    });
    editor.document.crop_state().unwrap().borrow_mut().draft = draft;
    assert_eq!(editor.document.accepted().project, project);
    assert!(!editor.document.dirty());
    editor.hosted_action(tool::Action::Dismiss);
    assert_eq!(editor.document.view().viewport(), viewport);
    assert_eq!(editor.photo_crop(), crop);
    assert_eq!(editor.document.accepted().project, project);
    assert!(!editor.document.dirty());
    editor.begin_crop();
    editor.document.crop_state().unwrap().borrow_mut().draft = draft;
    editor.hosted_action(tool::Action::Primary);
    assert_eq!(editor.photo_crop(), Some(draft));
    assert_eq!(
        editor
            .document
            .accepted()
            .project
            .source(editor.document.view().id().unwrap())
            .unwrap()
            .crop,
        Some(draft)
    );
    assert!(editor.document.dirty());
    assert_eq!(
        (
            editor.document.accepted().project.input.film_baseline(),
            editor.photo_settings(),
            editor.dmin(),
        ),
        grade
    );
    editor.begin_crop();
    editor.document.crop_state().unwrap().borrow_mut().draft =
        Crop::from_region(editor.document.view().loaded().unwrap().area());
    editor.hosted_action(tool::Action::Primary);
    assert!(editor.photo_crop().is_none());
}

pub(super) fn paint_picker(
    editor: &mut Editor,
    rect: egui::Rect,
    cx: &UiContext<'_, Editor>,
) -> crate::viewport::CanvasLayout {
    let mut input = egui::RawInput {
        screen_rect: Some(rect),
        ..Default::default()
    };
    input
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .native_pixels_per_point = Some(2.);
    let mut painted = None;
    let mut output = egui::Context::default().run_ui(input, |ui| {
        let response = ui.interact(rect, ui.id().with("picker"), egui::Sense::click_and_drag());
        let mut canvas = crate::canvas::Canvas::new(
            ui,
            &response,
            None,
            editor.display.destination(editor.document.target()),
        );
        painted = editor
            .document
            .tools
            .handle()
            .canvas(&mut canvas, &editor.context(cx));
    });
    output.textures_delta.clear();
    painted
        .expect("picker must lay out the selected photograph")
        .layout
}

#[test]
fn straightened_drafts_and_picks_are_transactional_and_measure_canvas_coverage() {
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    let crop = Crop {
        center: [230.25, 170.75],
        size: [127, 79],
        angle: 0.271,
    };
    *editor.photo_crop_mut() = Some(crop);
    editor
        .document
        .fixture()
        .project
        .input
        .scan_orientation_mut()
        .unwrap()
        .turn_clockwise();
    editor.photo_orientation_mut().flip_horizontal = true;

    let grade = (
        editor.document.accepted().project.input.film_baseline(),
        editor.photo_settings(),
        editor.dmin(),
    );
    editor.begin_crop();
    let area = editor.document.view().loaded().unwrap().area();
    editor.document.crop_state().unwrap().borrow_mut().draft =
        crop.straightened(area, -0.19).unwrap();
    editor.hosted_action(tool::Action::Dismiss);
    assert_eq!(editor.photo_crop(), Some(crop));
    editor.begin_crop();
    let draft = crop.straightened(area, -0.19).unwrap();
    editor.document.crop_state().unwrap().borrow_mut().draft = draft;
    editor.hosted_action(tool::Action::Primary);
    assert_eq!(editor.photo_crop(), Some(draft));
    assert_eq!(
        editor
            .document
            .accepted()
            .project
            .source(editor.document.view().id().unwrap())
            .unwrap()
            .crop,
        Some(draft)
    );
    assert_eq!(
        grade,
        (
            editor.document.accepted().project.input.film_baseline(),
            editor.photo_settings(),
            editor.dmin(),
        )
    );
    let composition = Composition::with_crop(
        area,
        editor.document.accepted().project.input.scan_orientation(),
        editor.photo_orientation(),
        editor.photo_crop(),
    )
    .unwrap();
    let canvas = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900., 600.));
    let layout = editor
        .document
        .view()
        .viewport_mut()
        .layout_composition(canvas, composition, 2.);
    editor.document.viewer.visit.canvas_frame.layout = Some((layout, 2.));
    let viewport = editor.document.view().viewport();
    let anchor = layout.source_point(canvas.center());
    editor.preview_picker(PickerCase::Dmin);
    let selected = paint_picker(&mut editor, canvas, &UiContext::render_only());
    assert_eq!(selected.composition, composition);
    assert_eq!(selected.scale, layout.scale);
    assert!((selected.source_point(canvas.center()) - anchor).length() < 0.002);
    editor.finish_pick(&crate::application::UiContext::render_only());
    assert_eq!(editor.document.view().viewport(), viewport);
    editor.document.viewer.visit.canvas_frame.layout = Some((layout, 2.));
    editor.preview_picker(PickerCase::Wb);
    let coverage = layout.pick_patch(canvas.center(), 32);
    let screen = layout.screen_coverage(coverage);
    assert!((screen.width() - 32. * layout.scale).abs() < 0.001);
    assert!((screen.height() - 32. * layout.scale).abs() < 0.001);
    let bounds = coverage.bounds(area).unwrap();
    assert!(bounds.width * bounds.height > 32 * 32);
    assert!((coverage.pixels(area).unwrap().map(|(_, w)| w).sum::<f64>() - 1024.).abs() < 1e-8);
    editor.set_test_pick_region(Some(coverage));
    let input = white_balance::LayerInput::capture(&editor).unwrap();
    assert_eq!(
        input.recipe.baseline,
        editor.document.accepted().project.input.film_baseline()
    );
    assert!(input.recipe.grade.layers().is_empty());
}

#[test]
fn cropped_pickers_preserve_the_current_image_and_source_anchor() {
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    *editor.photo_crop_mut() = Some(Crop::from_region(Rect {
        x: 12,
        y: 7,
        width: 120,
        height: 90,
    }));
    editor.photo_orientation_mut().turn_clockwise();
    editor
        .document
        .fixture()
        .project
        .input
        .scan_orientation_mut()
        .unwrap()
        .flip_horizontal = true;

    editor.document.view().set_source(false);
    let area = editor.document.view().loaded().unwrap().area();
    let composition = Composition::with_crop(
        area,
        editor.document.accepted().project.input.scan_orientation(),
        editor.photo_orientation(),
        editor.photo_crop(),
    )
    .unwrap();
    let canvas = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900., 600.));
    let original =
        editor
            .document
            .view()
            .viewport_mut()
            .layout_composition(canvas, composition, 2.);
    editor.document.viewer.visit.canvas_frame.layout = Some((original, 2.));
    let viewport = editor.document.view().viewport();
    let source_anchor = original.source_point(canvas.center());
    let state = (
        editor.photo_crop(),
        editor.document.accepted().project.input.film_baseline(),
        editor.photo_settings(),
        editor.dmin(),
    );
    crate::application::test_support::with_application(editor, |app| {
        for kind in [PickerCase::Dmin, PickerCase::Gamma, PickerCase::Wb] {
            app.enter(|editor, cx| {
                editor.document.viewer.visit.canvas_frame.layout = Some((original, 2.));
                editor.preview_picker(kind);
                let layout = paint_picker(editor, canvas, cx);
                assert_eq!(layout.composition, composition);
                assert_eq!(layout.scale, original.scale);
                assert!((layout.source_point(canvas.center()) - source_anchor).length() < 0.002);
                assert_eq!(layout.image, original.image);
                assert!(!editor.document.view().showing_source());
                editor.finish_pick(cx);
                assert_eq!(editor.document.view().viewport(), viewport);
                assert_eq!(
                    (
                        editor.photo_crop(),
                        editor.document.accepted().project.input.film_baseline(),
                        editor.photo_settings(),
                        editor.dmin(),
                    ),
                    state
                );
            });
        }
    });
}

#[test]
fn cropped_export_snapshot_survives_later_crop_and_orientation_edits() {
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    *editor.photo_crop_mut() = Some(Crop::from_region(Rect {
        x: 200,
        y: 140,
        width: 127,
        height: 79,
    }));
    editor.photo_orientation_mut().turn_clockwise();
    editor
        .document
        .fixture()
        .project
        .input
        .scan_orientation_mut()
        .unwrap()
        .flip_horizontal = true;

    let recipe = editor
        .capture_output_photo(editor.document.view().id().unwrap(), "crop.tif".into())
        .unwrap()
        .test_recipe()
        .unwrap();
    let (roll, photo, composition) = (recipe.baseline, recipe.grade, recipe.composition);
    assert_eq!(composition.size(), [79, 127]);
    assert_eq!(composition.source_pixel([0, 0]).unwrap(), [326, 218]);
    assert_eq!(
        (roll, photo.layers()[0].grade),
        (
            editor.document.accepted().project.input.film_baseline(),
            editor.photo_settings()
        )
    );
    *editor.photo_crop_mut() = None;
    *editor.photo_orientation_mut() = Orientation::default();
    assert_eq!(composition.size(), [79, 127]);
    assert_eq!(composition.source_pixel([0, 0]).unwrap(), [326, 218]);
}

#[test]
fn reference_pick_preserves_orientation_and_keeps_manual_navigation() {
    let editor = fixture();
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| {
            add_ready_fixture(editor);
            editor.photo_orientation_mut().turn_clockwise();
            editor
                .document
                .fixture()
                .project
                .input
                .scan_orientation_mut()
                .unwrap()
                .flip_horizontal = true;
            editor
                .document
                .fixture()
                .project
                .input
                .scan_orientation_mut()
                .unwrap()
                .turn_clockwise();
            let roll_orientation = editor.document.accepted().project.input.scan_orientation();
            let composition = Composition::new(
                editor.document.view().loaded().unwrap().area(),
                editor.document.accepted().project.input.scan_orientation(),
                editor.photo_orientation(),
            )
            .unwrap();
            let canvas = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400., 300.));
            let fit =
                editor
                    .document
                    .view()
                    .viewport_mut()
                    .layout_composition(canvas, composition, 2.);
            editor
                .document
                .view()
                .viewport_mut()
                .zoom_at(fit, 2., 2., fit.image.max);
            editor
                .document
                .view()
                .viewport_mut()
                .layout_composition(canvas, composition, 2.);
            let viewport = editor.document.view().viewport();
            let photo_orientation = editor.photo_orientation();
            let source_id = editor.document.view().id();
            editor.preview_picker(PickerCase::Dmin);
            assert_eq!(editor.document.view().viewport(), viewport);
            editor.document.view().viewport_mut().zoom = Some(0.25);
            let navigated = editor.document.view().viewport();
            assert_eq!(navigated.zoom, Some(0.25));
            editor.finish_pick(cx);
            assert!(!editor.document.view().loading());
            assert_eq!(editor.document.view().id(), source_id);
            assert_eq!(editor.document.active_index(), Some(0));
            assert!(editor.test_pick().is_none());
            assert_eq!(
                editor.document.accepted().project.input.scan_orientation(),
                roll_orientation
            );
            assert_eq!(editor.photo_orientation(), photo_orientation);
            assert_eq!(editor.document.view().viewport(), navigated);
        });
    });
}

#[test]
fn export_preserves_accepted_settings_including_a_mask_omitted_at_execution() {
    use crate::{
        adjustment_layers::{AdjustmentLayer, AdjustmentLayerCoverage},
        geometry::SourcePoint,
        project::AdjustmentLayers,
    };
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    editor.set_test_photo_settings(|photo| photo.exposure = 1.25);

    let recipe = editor
        .capture_output_photo(editor.document.view().id().unwrap(), "snapshot.tif".into())
        .unwrap()
        .test_recipe()
        .unwrap();
    let grade = recipe.grade;
    editor.set_test_photo_settings(|photo| photo.exposure = 7.);
    assert_eq!(grade.layers()[0].grade.exposure, 1.25);
    assert_eq!(
        grade.layers(),
        &[crate::adjustment_layers::AdjustmentLayer::global(
            GradeSettings {
                exposure: 1.25,
                ..GradeSettings::default()
            }
        )]
    );
    editor.set_test_busy(false);
    let id = editor.document.view().id().unwrap();
    let mut layers = AdjustmentLayers::default();
    layers
        .add(
            "Unrepresentable mask".into(),
            AdjustmentLayer {
                mask: AdjustmentLayerCoverage::Radial {
                    center: SourcePoint([12., 7.]),
                    radii: [f64::MIN_POSITIVE, 1.],
                    angle: 0.,
                    feather: 0.5,
                },
                grade: GradeSettings {
                    exposure: 1.,
                    ..Default::default()
                },
                enabled: true,
                invert: false,
                strength: 1.,
            },
        )
        .unwrap();
    editor
        .document
        .fixture()
        .project
        .source_mut(id)
        .unwrap()
        .adjustment_layers = Some(layers);
    let captured = editor
        .capture_output_photo(editor.document.view().id().unwrap(), "tiny-mask.tif".into())
        .unwrap()
        .test_recipe()
        .unwrap();
    assert_eq!(
        captured.grade,
        editor
            .document
            .accepted()
            .project
            .source(id)
            .unwrap()
            .grade_snapshot()
    );
    super::processing::recipe_stages(&captured, &Default::default()).unwrap();
    assert!(!editor.interaction_blocked());
}

#[test]
fn export_holds_the_accepted_orientation_snapshot() {
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    editor.photo_orientation_mut().turn_clockwise();
    editor
        .document
        .fixture()
        .project
        .input
        .scan_orientation_mut()
        .unwrap()
        .flip_horizontal = true;

    let recipe = editor
        .capture_output_photo(editor.document.view().id().unwrap(), "output.tif".into())
        .unwrap()
        .test_recipe()
        .unwrap();
    let (roll, photo, composition) = (recipe.baseline, recipe.grade, recipe.composition);
    assert_eq!(composition.size(), [576, 864]);
    assert_eq!(composition.source_pixel([0, 0]).unwrap(), [875, 582]);
    assert_eq!(
        (roll, photo.layers()[0].grade),
        (
            editor.document.accepted().project.input.film_baseline(),
            editor.photo_settings()
        )
    );
    *editor.photo_orientation_mut() = Orientation::default();
    *editor
        .document
        .fixture()
        .project
        .input
        .scan_orientation_mut()
        .unwrap() = Orientation::default();
    assert_eq!(composition.size(), [576, 864]);
    assert_eq!(composition.source_pixel([0, 0]).unwrap(), [875, 582]);
}

#[test]
fn orientation_buttons_transform_displayed_photo_and_preserve_crop_and_other_scopes() {
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    *editor.photo_crop_mut() = Some(Crop::from_region(Rect {
        x: 200,
        y: 140,
        width: 127,
        height: 79,
    }));
    editor
        .document
        .fixture()
        .project
        .input
        .scan_orientation_mut()
        .unwrap()
        .turn_counterclockwise();
    editor.inspector_tab = crate::editor::ui::InspectorTab::Photo;
    let unchanged = (
        editor.photo_crop(),
        editor.document.accepted().project.input.scan_orientation(),
        editor.document.accepted().project.input.film_baseline(),
        editor.photo_settings(),
        editor.dmin(),
    );
    let context = egui::Context::default();
    for label in [
        "Flip horizontal",
        "Turn right",
        "Flip vertical",
        "Turn left",
    ] {
        let before = Composition::with_crop(
            editor.document.view().loaded().unwrap().area(),
            editor.document.accepted().project.input.scan_orientation(),
            editor.photo_orientation(),
            editor.photo_crop(),
        )
        .unwrap();
        editor.document.view().viewport_mut().zoom = Some(2.);
        click_section_button(&mut editor, &context, "Composition", label);
        assert!(editor.document.view().viewport().zoom.is_none());
        let after = Composition::with_crop(
            editor.document.view().loaded().unwrap().area(),
            editor.document.accepted().project.input.scan_orientation(),
            editor.photo_orientation(),
            editor.photo_crop(),
        )
        .unwrap();
        let size = before.size();
        let next = after.size();
        for p in [
            [0, 0],
            [next[0] - 1, 0],
            [0, next[1] - 1],
            [next[0] / 2, next[1] / 2],
        ] {
            let old = match label {
                "Flip horizontal" => [size[0] - 1 - p[0], p[1]],
                "Flip vertical" => [p[0], size[1] - 1 - p[1]],
                "Turn right" => [p[1], size[1] - 1 - p[0]],
                "Turn left" => [size[0] - 1 - p[1], p[0]],
                _ => unreachable!(),
            };
            assert_eq!(
                after.source_pixel(p).unwrap(),
                before.source_pixel(old).unwrap()
            );
        }
        assert_eq!(
            (
                editor.photo_crop(),
                editor.document.accepted().project.input.scan_orientation(),
                editor.document.accepted().project.input.film_baseline(),
                editor.photo_settings(),
                editor.dmin(),
            ),
            unchanged
        );
        assert_eq!(
            editor
                .document
                .accepted()
                .project
                .source(editor.document.view().id().unwrap())
                .unwrap()
                .orientation,
            Some(editor.photo_orientation())
        );
    }
    assert!(editor.photo_orientation().is_identity());
}

#[test]
fn flip_buttons_are_repeatable_scoped_actions_and_disabled_when_busy_or_picking() {
    for section in ["Composition", "Scan geometry"] {
        let mut editor = fixture();
        add_ready_fixture(&mut editor);
        editor.inspector_tab = if section == "Composition" {
            crate::editor::ui::InspectorTab::Photo
        } else {
            crate::editor::ui::InspectorTab::Conversion
        };
        *editor.photo_crop_mut() = Some(Crop::from_region(Rect {
            x: 200,
            y: 140,
            width: 127,
            height: 79,
        }));
        let context = egui::Context::default();
        let unchanged = (
            editor.photo_crop(),
            editor.document.accepted().project.input.film_baseline(),
            editor.photo_settings(),
            editor.dmin(),
        );
        let labels = if section == "Composition" {
            ["Flip horizontal", "Flip vertical"]
        } else {
            ["Flip scans horizontally", "Flip scans vertically"]
        };
        for label in labels {
            let before = (
                editor.document.accepted().project.input.scan_orientation(),
                editor.photo_orientation(),
            );
            click_section_button(&mut editor, &context, section, label);
            let mut expected = before;
            match (section, label) {
                ("Composition", "Flip horizontal") => expected.1.flip_horizontal ^= true,
                ("Composition", _) => expected.1.flip_vertical ^= true,
                (_, "Flip scans horizontally") => expected.0.flip_horizontal ^= true,
                _ => expected.0.flip_vertical ^= true,
            }
            assert_eq!(
                (
                    editor.document.accepted().project.input.scan_orientation(),
                    editor.photo_orientation()
                ),
                expected
            );
            editor.set_test_busy(true);
            click_section_button(&mut editor, &context, section, label);
            assert_eq!(
                (
                    editor.document.accepted().project.input.scan_orientation(),
                    editor.photo_orientation()
                ),
                expected
            );
            editor.set_test_busy(false);
            editor.preview_picker(PickerCase::Wb);
            click_section_button(&mut editor, &context, section, label);
            assert_eq!(
                (
                    editor.document.accepted().project.input.scan_orientation(),
                    editor.photo_orientation()
                ),
                expected
            );
            editor.finish_pick(&crate::application::UiContext::render_only());
            click_section_button(&mut editor, &context, section, label);
            assert_eq!(
                (
                    editor.document.accepted().project.input.scan_orientation(),
                    editor.photo_orientation()
                ),
                before
            );
        }
        editor.begin_crop();
        let text = controls_frame(&mut editor, &context, 315., vec![]);
        let tabs = text
            .iter()
            .find(|(label, _)| label == "Conversion")
            .unwrap()
            .1;
        assert!(
            text.iter()
                .any(|(label, rect)| label == "Flip horizontal" && rect.top() > tabs.bottom())
        );
        editor.inspector_tab = crate::editor::ui::InspectorTab::Conversion;
        click_section_button(
            &mut editor,
            &context,
            "Scan geometry",
            "Flip scans horizontally",
        );
        assert!(
            editor
                .document
                .accepted()
                .project
                .input
                .scan_orientation()
                .is_identity()
        );
        assert!(editor.photo_orientation().is_identity());
        assert_eq!(
            (
                editor.photo_crop(),
                editor.document.accepted().project.input.film_baseline(),
                editor.photo_settings(),
                editor.dmin(),
            ),
            unchanged
        );
    }
}

#[test]
fn scan_turn_controls_preserve_photo_crop_and_grade_and_are_disabled_during_picking() {
    use crate::geometry::QuarterTurns;
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    editor
        .document
        .fixture()
        .project
        .input
        .scan_orientation_mut()
        .unwrap()
        .flip_horizontal = true;
    editor.photo_orientation_mut().turn_counterclockwise();
    *editor.photo_crop_mut() = Some(Crop::from_region(Rect {
        x: 200,
        y: 140,
        width: 127,
        height: 79,
    }));

    editor.started = true;
    editor.scopes.visible = false;
    let unchanged = (
        editor.photo_orientation(),
        editor.photo_crop(),
        editor.document.accepted().project.input.film_baseline(),
        editor.photo_settings(),
        editor.dmin(),
    );
    let context = egui::Context::default();
    click_section_button(&mut editor, &context, "Scan geometry", "Turn scans right");
    let turned = Orientation {
        turns: QuarterTurns::One,
        flip_horizontal: false,
        flip_vertical: true,
    };
    assert_eq!(
        editor.document.project_snapshot().input.scan_orientation(),
        turned
    );
    assert_eq!(
        editor.document.accepted().project.input.scan_orientation(),
        turned
    );
    assert_eq!(
        (
            editor.photo_orientation(),
            editor.photo_crop(),
            editor.document.accepted().project.input.film_baseline(),
            editor.photo_settings(),
            editor.dmin(),
        ),
        unchanged
    );
    editor.preview_picker(PickerCase::Wb);
    click_control(&mut editor, &context, "Turn scans right");
    assert_eq!(
        editor.document.accepted().project.input.scan_orientation(),
        turned
    );
    editor.finish_pick(&crate::application::UiContext::render_only());
    click_control(&mut editor, &context, "Reset scan orientation");
    assert!(
        editor
            .document
            .accepted()
            .project
            .input
            .scan_orientation()
            .is_identity()
    );
    assert_eq!(
        (
            editor.photo_orientation(),
            editor.photo_crop(),
            editor.document.accepted().project.input.film_baseline(),
            editor.photo_settings(),
            editor.dmin(),
        ),
        unchanged
    );
}

#[test]
fn shared_roll_turns_apply_to_new_photos_and_export_snapshots() {
    let mut editor = authored_fixture(&["patches.dng"]);
    editor
        .document
        .fixture()
        .project
        .input
        .scan_orientation_mut()
        .unwrap()
        .turn_clockwise();
    let path = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw/bare-light.dng");
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| editor.add_raws(vec![path], cx));
        app.run_until(Duration::from_secs(15), |e| !e.interaction_blocked());
        app.enter(|editor, cx| {
            editor.browse_photo(editor.document.accepted().project.sources[1].id, cx)
        });
        app.run_until(Duration::from_secs(15), |e| !e.document.view().loading());
        app.update(|editor| {
            assert_eq!(editor.document.accepted().project.sources.len(), 2);
            assert!(editor.photo_orientation().is_identity());
            let id = editor.document.view().id().unwrap();
            let ready = editor
                .document
                .view()
                .loaded()
                .unwrap_or_else(|| panic!("{}", editor.status));
            let area = ready.area();
            assert_ne!(area.width, area.height);
            let recipe = editor
                .capture_output_photo(id, "turned.tif".into())
                .unwrap()
                .test_recipe()
                .unwrap();
            let composition = recipe.composition;
            assert_eq!(composition.size(), [area.height, area.width]);
            assert_eq!(
                composition.source_pixel([0, 0]).unwrap(),
                [area.x, area.y + area.height - 1]
            );

            editor
                .document
                .fixture()
                .project
                .input
                .scan_orientation_mut()
                .unwrap()
                .turn_counterclockwise();
            let updated = editor
                .capture_output_photo(id, "unturned.tif".into())
                .unwrap()
                .test_recipe()
                .unwrap();
            assert_eq!(updated.composition.size(), [area.width, area.height]);
            assert_eq!(composition.size(), [area.height, area.width]);
        });
    });
}

#[test]
fn contextual_crop_reset_preserves_orientation_grade_and_accepted_state_until_apply() {
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    *editor.photo_crop_mut() = Some(Crop::from_region(Rect {
        x: 100,
        y: 70,
        width: 301,
        height: 203,
    }));
    editor.photo_orientation_mut().turn_clockwise();
    editor
        .document
        .fixture()
        .project
        .input
        .scan_orientation_mut()
        .unwrap()
        .flip_horizontal = true;

    editor.inspector_tab = crate::editor::ui::InspectorTab::Photo;
    let grade = (
        editor.document.accepted().project.input.film_baseline(),
        editor.photo_settings(),
        editor.dmin(),
    );
    let context = egui::Context::default();
    let orientation = editor.photo_orientation();
    let crop = editor.photo_crop();
    editor.begin_crop();
    click_control(&mut editor, &context, "Reset draft");
    assert_eq!(editor.photo_crop(), crop);
    assert_eq!(editor.photo_orientation(), orientation);
    editor.hosted_action(tool::Action::Primary);
    assert_eq!(editor.photo_orientation(), orientation);
    assert!(editor.photo_crop().is_none());
    assert!(
        editor
            .document
            .accepted()
            .project
            .input
            .scan_orientation()
            .flip_horizontal
    );
    assert_eq!(
        (
            editor.document.accepted().project.input.film_baseline(),
            editor.photo_settings(),
            editor.dmin(),
        ),
        grade
    );
}

fn patch() -> Coverage {
    Coverage::rectangle(Rect {
        x: 12,
        y: 12,
        width: 32,
        height: 32,
    })
}

#[test]

fn repicking_uses_current_selection_and_starts_without_a_rectangle() {
    let mut editor = fixture();
    for path in ["previous.arw", "current.arw"] {
        editor
            .document.fixture()
            .register_fixture(
                Source {
                    starting_ev: None,

                    id: SourceId(0),
                    path: path.into(),

                    adjustment_layers: Some(
                        crate::project::AdjustmentLayers::with_default_global(),
                    ),
                    repairs: Default::default(),
                    orientation: Some(Default::default()),
                    crop: None,
                },
                [0, 0, 900, 600],
            )
            .unwrap();
    }
    editor
        .document
        .viewer
        .reset(Some(editor.document.accepted().project.sources[1].id));
    editor.set_test_pick_region(Some(patch()));
    editor.preview_picker(PickerCase::Dmin);
    assert_eq!(editor.document.active_index(), Some(1));
    assert!(editor.test_pick_region().is_none());
    assert!(!editor.measurement_pending());
    let value = DVec3::new(0.3, 0.2, 0.15);
    (calibration::set_dmin(&mut editor, value)).unwrap();
    editor.finish_pick(&crate::application::UiContext::render_only());
    assert_eq!(editor.dmin(), Some(value));
    editor.document.fixture().project.sources.clear();
    assert!(editor.calibration().is_some());
    editor.preview_picker(PickerCase::Dmin);
    assert!(editor.test_pick_region().is_none());
    assert!(!editor.measurement_pending());
}

#[test]
fn rectangle_mapping_is_independent_of_view_scale() {
    let area = Rect {
        x: 12,
        y: 12,
        width: 8640,
        height: 5760,
    };
    let rectangle = |canvas, area, start, end| {
        Viewport::default()
            .layout(canvas, area, 1.)
            .rectangle(start, end)
    };
    let full_scale_rect = rectangle(
        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900., 600.)),
        area,
        egui::pos2(100., 200.),
        egui::pos2(300., 400.),
    );
    let half_scale_rect = rectangle(
        egui::Rect::from_min_size(egui::pos2(50., 20.), egui::vec2(450., 300.)),
        area,
        egui::pos2(100., 120.),
        egui::pos2(200., 220.),
    );
    assert_eq!(
        (
            full_scale_rect.x,
            full_scale_rect.y,
            full_scale_rect.width,
            full_scale_rect.height
        ),
        (
            half_scale_rect.x,
            half_scale_rect.y,
            half_scale_rect.width,
            half_scale_rect.height
        ),
    );
}

fn controls_frame(
    editor: &mut Editor,
    context: &egui::Context,
    width: f32,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Rect)> {
    controls_frame_sized(editor, context, width, 2000., events)
}

fn controls_frame_sized(
    editor: &mut Editor,
    context: &egui::Context,
    width: f32,
    height: f32,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Rect)> {
    ui::configure_fonts(context);
    context.enable_accesskit();
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, height),
            )),
            events,
            ..Default::default()
        },
        |ui| {
            let cx = UiContext::render_only();
            editor.workspace_header(ui);
            egui::Panel::bottom("fixture-toolbar").show(ui, |ui| {
                if let Some(action) = editor.photo_toolbar(ui, photo_toolbar::Layout::Full) {
                    editor.apply_photo_action(action, &cx);
                }
            });
            let pass = editor
                .widgets
                .pass(editor.context(&cx), &editor.workspace_input);
            egui::CentralPanel::default().show(ui, |ui| editor.inspector_contents(ui, &cx, &pass));
        },
    );
    output.textures_delta.clear();
    ui_labels(output)
}

fn click_section_header(editor: &mut Editor, context: &egui::Context, section: &str) {
    let text = controls_frame(editor, context, 315., vec![]);
    let position = text
        .iter()
        .find(|(label, _)| label == section)
        .unwrap()
        .1
        .center();
    for pressed in [true, false] {
        controls_frame(
            editor,
            context,
            315.,
            vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
}

fn click_control(editor: &mut Editor, context: &egui::Context, label: &str) {
    for _ in 0..3 {
        controls_frame(editor, context, 315., vec![]);
    }
    let position = controls_frame(editor, context, 315., vec![])
        .into_iter()
        .filter(|(name, _)| name == label)
        .min_by(|(_, a), (_, b)| a.top().total_cmp(&b.top()))
        .unwrap_or_else(|| panic!("missing {label}"))
        .1
        .center();
    for pressed in [true, false] {
        controls_frame(
            editor,
            context,
            315.,
            vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
}

fn click_section_button(editor: &mut Editor, context: &egui::Context, section: &str, label: &str) {
    if section == "Composition" {
        click_control(editor, context, label);
        return;
    }
    for _ in 0..3 {
        controls_frame(editor, context, 315., vec![]);
    }
    let mut text = controls_frame(editor, context, 315., vec![]);
    let mut title = text.iter().find(|(s, _)| s == section).unwrap().1;
    if !text
        .iter()
        .any(|(s, r)| s == label && r.top() > title.bottom())
    {
        click_section_header(editor, context, section);
        text = controls_frame(editor, context, 315., vec![]);
        title = text.iter().find(|(s, _)| s == section).unwrap().1;
    }
    let button = text
        .iter()
        .find(|(s, r)| s == label && r.top() > title.bottom())
        .unwrap_or_else(|| panic!("missing {section}/{label}: {text:?}"))
        .1
        .center();
    for pressed in [true, false] {
        controls_frame(
            editor,
            context,
            315.,
            vec![
                egui::Event::PointerMoved(button),
                egui::Event::PointerButton {
                    pos: button,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
}

fn click_section_reset(editor: &mut Editor, context: &egui::Context, name: &str) {
    let text = controls_frame(editor, context, 315., vec![]);
    let title = text.iter().find(|(label, _)| label == name).unwrap().1;
    let reset = text
        .iter()
        .find(|(label, rect)| {
            label == &format!("Reset {name}")
                && rect.y_range().contains(title.center().y)
                && rect.left() > title.right()
        })
        .unwrap_or_else(|| panic!("missing reset {name}: {text:?}"))
        .1
        .center();
    for pressed in [true, false] {
        controls_frame(
            editor,
            context,
            315.,
            vec![
                egui::Event::PointerMoved(reset),
                egui::Event::PointerButton {
                    pos: reset,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
}

#[test]
fn section_expansion_is_scope_specific_and_does_not_change_project_state() {
    let context = egui::Context::default();
    let mut editor = fixture();
    with_registered_photo(&mut editor);
    editor
        .document
        .viewer
        .reset(editor.document.accepted().project.source_ids().next());
    editor
        .document
        .fixture()
        .project
        .input
        .film_baseline_mut()
        .unwrap()
        .exposure = 1.23456789;
    editor.set_test_photo_settings(|photo| photo.exposure = -2.3456789);
    let before = editor.document.accepted().project.clone();
    let dirty = editor.document.dirty();
    let first = controls_frame(&mut editor, &context, 315., vec![]);
    assert!(
        first
            .iter()
            .any(|(label, _)| label == "Adjusted · +1.23 EV")
    );
    click_section_header(&mut editor, &context, "Exposure");
    let roll = controls_frame(&mut editor, &context, 315., vec![]);
    assert!(roll.iter().any(|(label, _)| label.trim() == "EV"));
    editor.inspector_tab = crate::editor::ui::InspectorTab::Photo;
    click_section_header(&mut editor, &context, "Exposure");
    let photo = controls_frame(&mut editor, &context, 315., vec![]);
    assert!(
        photo
            .iter()
            .any(|(label, _)| label == "Adjusted · -2.35 EV")
    );
    editor.inspector_tab = crate::editor::ui::InspectorTab::Conversion;
    assert!(
        controls_frame(&mut editor, &context, 315., vec![])
            .iter()
            .any(|(label, _)| label.trim() == "EV")
    );
    assert_eq!(editor.document.accepted().project, before);
    assert_eq!(editor.document.dirty(), dirty);
    assert_eq!(
        editor
            .document
            .accepted()
            .project
            .input
            .film_baseline()
            .exposure,
        1.23456789
    );
    assert_eq!(editor.photo_settings().exposure, -2.3456789);
}

#[test]
fn collapsed_calibration_keeps_film_base_status_visible() {
    let context = egui::Context::default();
    let mut editor = fixture();
    editor.set_dmin(None);
    click_section_header(&mut editor, &context, "Calibration");
    let text = controls_frame(&mut editor, &context, 315., vec![]);
    assert!(
        text.iter()
            .any(|(label, _)| label.contains("Dmin not set · Gamma"))
    );
    assert!(
        !text
            .iter()
            .any(|(label, _)| label == "Dmin (film base)" || label == "Gamma Balance")
    );
    editor.set_dmin(Some(glam::DVec3::splat(0.2)));
    let text = controls_frame(&mut editor, &context, 315., vec![]);
    assert!(
        text.iter()
            .any(|(label, _)| label.contains("Dmin set · Gamma"))
    );
    assert!(
        !text
            .iter()
            .any(|(label, _)| label == "Dmin (film base)" || label == "Gamma Balance")
    );
}

#[test]
fn crop_draft_controls_are_present_only_while_crop_is_active() {
    let context = egui::Context::default();
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    editor.inspector_tab = crate::editor::ui::InspectorTab::Photo;
    assert!(
        controls_frame(&mut editor, &context, 315., vec![])
            .iter()
            .any(|(label, _)| label == "Crop & straighten")
    );
    let before = (
        editor.photo_crop(),
        editor.photo_orientation(),
        editor.document.accepted().project.input.film_baseline(),
        editor.photo_settings(),
    );
    editor.begin_crop();
    for _ in 0..3 {
        app_frame(&mut editor, &context, vec![]);
    }
    let text = app_frame(&mut editor, &context, vec![]);
    for label in ["Aspect", "Angle", "Apply", "Cancel", "Show thirds guides"] {
        assert!(
            text.iter().any(|(s, _)| s == label),
            "missing draft control {label}"
        );
    }
    editor.hosted_action(tool::Action::Dismiss);
    assert!(
        controls_frame(&mut editor, &context, 315., vec![])
            .iter()
            .any(|(label, _)| label == "Crop & straighten")
    );
    assert_eq!(
        (
            editor.photo_crop(),
            editor.photo_orientation(),
            editor.document.accepted().project.input.film_baseline(),
            editor.photo_settings()
        ),
        before
    );
}

#[test]
fn section_and_color_resets_preserve_other_edit_scopes() {
    let context = egui::Context::default();
    let mut editor = fixture();
    with_registered_photo(&mut editor);
    editor
        .document
        .viewer
        .reset(editor.document.accepted().project.source_ids().next());
    editor.set_dmin(Some(DVec3::splat(0.6)));
    editor.set_gamma(1.1);
    editor.set_balance(Balance {
        warmth: 0.3,
        tint: 0.2,
    });
    editor
        .document
        .fixture()
        .project
        .input
        .film_baseline_mut()
        .unwrap()
        .exposure = 2.;
    editor.set_test_photo_settings(|photo| {
        *photo = GradeSettings {
            exposure: -1.,
            wb: Balance {
                warmth: -0.2,
                tint: 0.1,
            },
            ..GradeSettings::default()
        }
    });
    let photo = editor.photo_settings();
    let shape = crate::processing::Characteristic {
        gamma: editor.gamma(),
        toe: 3.,
        shoulder: 0.01,
    };
    editor.set_characteristic(shape);
    click_section_reset(&mut editor, &context, "Calibration");
    assert_eq!(editor.dmin(), None);
    assert_eq!(editor.characteristic().toe, shape.toe);
    assert_eq!(editor.characteristic().shoulder, shape.shoulder);
    assert_eq!(editor.gamma(), crate::processing::DEFAULT_GAMMA);
    assert_eq!(editor.gamma_balance(), Balance::default());
    assert_eq!(
        editor
            .document
            .accepted()
            .project
            .input
            .film_baseline()
            .exposure,
        2.
    );
    assert_eq!(editor.photo_settings(), photo);

    click_section_reset(&mut editor, &context, "Toe & shoulder");
    assert_eq!(
        editor.characteristic(),
        crate::processing::Characteristic::colour()
    );
    assert_eq!(editor.gamma_balance(), Balance::default());
    assert_eq!(
        editor
            .document
            .accepted()
            .project
            .input
            .film_baseline()
            .exposure,
        2.
    );
    assert_eq!(editor.photo_settings(), photo);

    click_section_reset(&mut editor, &context, "Exposure");
    assert_eq!(
        editor
            .document
            .accepted()
            .project
            .input
            .film_baseline()
            .exposure,
        0.
    );

    assert_eq!(editor.photo_settings(), photo);

    let roll = editor.document.accepted().project.input.film_baseline();
    editor.inspector_tab = crate::editor::ui::InspectorTab::Photo;
    click_section_reset(&mut editor, &context, "White balance");
    assert_eq!(editor.photo_settings().wb, Balance::default());
    assert_eq!(editor.photo_settings().exposure, -1.);

    click_section_reset(&mut editor, &context, "Exposure");
    assert_eq!(editor.photo_settings().exposure, 0.);
    assert_eq!(
        editor.document.accepted().project.input.film_baseline(),
        roll
    );
    assert_eq!(editor.dmin(), None);
}

#[test]
fn photographic_section_resets_are_scoped_and_disabled_while_busy() {
    let context = egui::Context::default();
    let mut editor = fixture();
    with_registered_photo(&mut editor);
    editor
        .document
        .viewer
        .reset(editor.document.accepted().project.source_ids().next());
    editor.inspector_tab = crate::editor::ui::InspectorTab::Photo;
    for section in ["photo-composition", "photo-white-balance", "photo-exposure"] {
        editor.preferences.sections.insert(section.into(), false);
    }
    editor.set_test_photo_settings(|photo| {
        *photo = GradeSettings {
            exposure: 1.25,
            wb: Balance {
                warmth: 0.2,
                tint: -0.1,
            },
            tone: crate::grade::ToneSettings {
                contrast: 1.2,
                pivot: 0.25,
                preserve_colour: 1.,
                shadows: 1.,
                highlights: -0.5,
            },
            saturation: crate::grade::SaturationSettings {
                amount: 1.3,
                vibrance: 1.,
            },
        }
    });
    let photo = editor.photo_settings();
    let roll = editor.document.accepted().project.input.film_baseline();
    let calibration = editor.dmin();
    editor.set_test_busy(true);
    click_section_reset(&mut editor, &context, "Tone");
    assert_eq!(editor.photo_settings(), photo);
    editor.set_test_busy(false);
    click_section_reset(&mut editor, &context, "Tone");
    let defaults = GradeSettings::default();
    assert_eq!(
        editor.photo_settings(),
        GradeSettings {
            tone: defaults.tone,
            ..photo
        }
    );
    click_section_reset(&mut editor, &context, "Saturation");
    assert_eq!(
        editor.photo_settings(),
        GradeSettings {
            exposure: photo.exposure,
            wb: photo.wb,
            ..defaults
        }
    );
    assert_eq!(
        editor.document.accepted().project.input.film_baseline(),
        roll
    );
    assert_eq!(editor.dmin(), calibration);
}

#[test]
fn input_stage_switch_requires_confirmation_before_discarding_negative_settings() {
    let mut editor = fixture();
    with_registered_photo(&mut editor);
    let negative = editor.document.accepted().project.input.clone();
    assert!(negative.is_negative() && negative.ready());
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor.request_input(crate::processing::InputSettings::Digital {}, cx);
            assert_eq!(editor.document.accepted().project.input, negative);
            assert!(editor.dialogs.is_open());
            editor.dialogs.answer_for_test("Cancel");
        });
        app.pump();
        app.read(|editor| {
            assert!(!editor.dialogs.is_open());
            assert_eq!(editor.document.accepted().project.input, negative);
        });
    });
}

#[test]
fn digital_can_be_selected_after_an_empty_negative_import_failure() {
    let mut editor = Editor::state();
    let negative = InputSettings::default();
    editor.document.fixture().project.input = negative.clone();
    editor.load_input(negative);
    assert!(editor.document.accepted().project.sources.is_empty());
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor.request_input(InputSettings::Digital {}, cx);
            assert_eq!(
                editor.document.project_snapshot().input,
                InputSettings::Digital {}
            );
            assert_eq!(
                editor.document.accepted().project.input,
                InputSettings::Digital {}
            );
        });
    });
}
