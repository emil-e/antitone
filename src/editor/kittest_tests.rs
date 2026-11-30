use super::*;
use egui_kittest::{
    Harness as EguiHarness, TestRenderer,
    kittest::{NodeT, Queryable},
};
use std::{cell::RefCell, rc::Rc, time::Instant};

mod activity;
mod adjustment_layers;
mod analyze;
mod authoring;
mod auto_crop;
mod correction;
mod crop;
mod departure;
mod dust;
mod export;
#[cfg(feature = "ocio-reference")]
mod exposure;
mod external_edit;
mod flat_view;
mod fullscreen;
mod gamma_pivot;
mod grain;
mod guide_shots;
mod halation;
mod history;
mod lightbox;
mod lightroom;
mod looks;
mod masks;
mod menus;
mod noise_reduction;
mod orientation;
mod picking;
mod preview_failure;
mod progress;
mod project;
mod roll_changes;
mod roll_order;
mod roll_selection;
mod settling;
mod shared_controls;
mod snapshots;
mod tool_browsing;
mod tools;
mod typography;
mod workflow;
mod workspace_input;

#[test]
fn parameter_reset_is_a_name_gesture_and_respects_disabled_state() {
    let mut harness = EguiHarness::builder().with_max_steps(12).build_ui_state(
        |ui, state: &mut (f64, bool)| {
            ui.add_enabled_ui(state.1, |ui| {
                ui::ParameterRow::new("contrast", "Contrast", 0.4..=1.6)
                    .default_value(1.)
                    .show(ui, &mut state.0);
            });
        },
        (1.4, true),
    );
    for role in [
        egui::accesskit::Role::Slider,
        egui::accesskit::Role::SpinButton,
    ] {
        assert!(
            !harness
                .get_by_role_and_label(role, "Contrast")
                .accesskit_node()
                .is_disabled()
        );
    }
    // Option-clicking the name resets the value.
    let name = harness
        .get_by_role_and_label(egui::accesskit::Role::Label, "Contrast")
        .rect()
        .center();
    harness.event(egui::Event::ModifiersChanged(egui::Modifiers::ALT));
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos: name,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::ALT,
        });
    }
    harness.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
    harness.run();
    assert_eq!(harness.state().0, 1.);

    *harness.state_mut() = (1.4, false);
    harness.run();
    for role in [
        egui::accesskit::Role::Slider,
        egui::accesskit::Role::SpinButton,
    ] {
        assert!(
            harness
                .get_by_role_and_label(role, "Contrast")
                .accesskit_node()
                .is_disabled()
        );
    }
    harness.event(egui::Event::ModifiersChanged(egui::Modifiers::ALT));
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos: name,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::ALT,
        });
    }
    harness.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
    harness.run();
    assert_eq!(harness.state().0, 1.4, "a disabled row must not reset");
}

const UI_MAX_STEPS: u64 = 240;
const UI_STEP_DT: f32 = 1. / 60.;

struct Harness<'a, T> {
    inner: EguiHarness<'a, crate::application::UiContext<'a, T>>,
    application: crate::application::test_support::TestApplication<'a, T>,
    state: &'a RefCell<Option<T>>,
}

impl<'scope, T: 'scope> Harness<'scope, T> {
    fn read<R>(&self, read: impl FnOnce(&T) -> R) -> R {
        self.application.read(read)
    }

    fn update<R>(&self, update: impl FnOnce(&mut T) -> R) -> R {
        self.application.update(update)
    }

    fn enter<R>(
        &self,
        action: impl FnOnce(&mut T, &crate::application::UiContext<'scope, T>) -> R,
    ) -> R {
        self.application.enter(action)
    }

    fn run_until(&mut self, timeout: Duration, done: impl Fn(&T) -> bool) {
        self.application.run_until(timeout, done);
    }

    fn step(&mut self) {
        self.application.pump();
        self.inner.step();
    }

    fn run_steps(&mut self, steps: usize) {
        for _ in 0..steps {
            self.step();
        }
    }

    fn run(&mut self) -> u64 {
        self.run_ui(false).unwrap()
    }

    fn try_run_realtime(&mut self) -> Result<u64, egui_kittest::ExceededMaxStepsError> {
        self.run_ui(true)
    }

    fn run_ui(&mut self, realtime: bool) -> Result<u64, egui_kittest::ExceededMaxStepsError> {
        // Keep kittest's settling/timeout semantics, delivering executor events
        // outside Context::run_ui rather than from the application callback.
        let mut steps = 0;
        loop {
            steps += 1;
            self.step();
            let images = self.ctx.has_pending_images();
            if self.inner.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay
                != Duration::ZERO
                && !images
            {
                return Ok(steps);
            }
            if realtime || images {
                std::thread::sleep(Duration::from_secs_f32(UI_STEP_DT));
            }
            if steps > UI_MAX_STEPS {
                return Err(egui_kittest::ExceededMaxStepsError {
                    max_steps: UI_MAX_STEPS,
                    repaint_causes: self.ctx.repaint_causes(),
                });
            }
        }
    }
}

impl<'a, T> std::ops::Deref for Harness<'a, T> {
    type Target = EguiHarness<'a, crate::application::UiContext<'a, T>>;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl<T> std::ops::DerefMut for Harness<'_, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

impl<T> Drop for Harness<'_, T> {
    fn drop(&mut self) {
        self.application.close_execution();
        drop(self.state.borrow_mut().take());
    }
}

fn app_harness<'scope>(
    state: &'scope RefCell<Option<Editor>>,
    editor: Editor,
    renderer: FloatRenderer,
) -> Harness<'scope, Editor> {
    use std::sync::OnceLock;
    let context = Arc::new(OnceLock::<egui::Context>::new());
    let repaint = context.clone();
    *state.borrow_mut() = Some(editor);
    let application = crate::application::test_support::TestApplication::new(state, move || {
        if let Some(context) = repaint.get() {
            context.request_repaint();
        }
    });
    let access = application.access();
    let inner = EguiHarness::builder()
        .with_size(egui::vec2(1100., 800.))
        .with_max_steps(UI_MAX_STEPS)
        .with_step_dt(UI_STEP_DT)
        .renderer(renderer)
        .build_ui_state(
            move |ui, editor| {
                let _ = context.set(ui.ctx().clone());
                let input = editor.with_mut(|state| host::App::menu_input(state, None));
                ui.input_mut(|state| {
                    state.events.splice(0..0, input);
                });
                editor.with_mut(|state| host::App::ui(state, ui, editor));
            },
            access,
        );
    Harness {
        inner,
        application,
        state,
    }
}

#[derive(Default)]
struct FloatCapture {
    size: [u32; 2],
    pixels: Vec<[f32; 4]>,
}

// Kittest's built-in readback assumes RGBA8. Retain the host's RGBA16Float path;
// only the optional inspection PNG is quantized/clipped, not the numeric readback.
struct FloatRenderer {
    device: wgpu::Device,
    queue: crate::gpu::submission::Queue,
    renderer: egui_wgpu::Renderer,
    capture: Rc<RefCell<FloatCapture>>,
}

impl FloatRenderer {
    fn new(
        device: &wgpu::Device,
        queue: &crate::gpu::submission::Queue,
        capture: Rc<RefCell<FloatCapture>>,
    ) -> Self {
        Self {
            device: device.clone(),
            queue: queue.clone(),
            capture,
            renderer: egui_wgpu::Renderer::new(
                device,
                wgpu::TextureFormat::Rgba16Float,
                egui_wgpu::RendererOptions {
                    dithering: false,
                    ..Default::default()
                },
            ),
        }
    }
}

impl TestRenderer for FloatRenderer {
    fn handle_delta(&mut self, delta: &mut egui::TexturesDelta) {
        for (id, updates) in delta.set.drain() {
            for update in updates {
                self.queue
                    .update_egui_texture(&mut self.renderer, &self.device, id, &update);
            }
        }
        for id in delta.free.drain() {
            self.renderer.free_texture(&id);
        }
    }

    fn render(
        &mut self,
        ctx: &egui::Context,
        output: &egui::FullOutput,
    ) -> Result<image::RgbaImage, String> {
        let size = ctx.content_rect().size() * output.pixels_per_point;
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [size.x.round() as u32, size.y.round() as u32],
            pixels_per_point: output.pixels_per_point,
        };
        let [width, height] = screen.size_in_pixels;
        let jobs = ctx.tessellate(output.shapes.clone(), output.pixels_per_point);
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("kittest offscreen RGBA16Float"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let row = (width * 8).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
            * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("kittest half-float readback"),
            size: u64::from(row) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let commands = self.queue.update_egui_buffers(
            &mut self.renderer,
            &self.device,
            &mut encoder,
            &jobs,
            &screen,
        );
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("kittest production callbacks and egui"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            self.renderer
                .render(&mut pass.forget_lifetime(), &jobs, &screen);
        }
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(height),
                },
            },
            texture.size(),
        );
        self.queue
            .submit(commands.into_iter().chain([encoder.finish()]));
        let (send, receive) = mpsc::channel();
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = send.send(result);
            });
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(Duration::from_secs(10)),
            })
            .map_err(|e| e.to_string())?;
        receive
            .recv_timeout(Duration::from_secs(10))
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        let mapped = buffer
            .slice(..)
            .get_mapped_range()
            .map_err(|e| e.to_string())?;
        let mut pixels = Vec::with_capacity((width * height) as usize);
        let mut png = image::RgbaImage::new(width, height);
        for (y, bytes) in mapped.chunks_exact(row as usize).enumerate() {
            for (x, code) in bytes[..(width * 8) as usize]
                .as_chunks::<8>()
                .0
                .iter()
                .enumerate()
            {
                let pixel: [f32; 4] = std::array::from_fn(|c| {
                    half::f16::from_le_bytes(code[c * 2..c * 2 + 2].try_into().unwrap()).to_f32()
                });
                if pixel.iter().any(|v| !v.is_finite()) {
                    return Err("nonfinite offscreen pixel".into());
                }
                pixels.push(pixel);
                png.put_pixel(
                    x as u32,
                    y as u32,
                    image::Rgba(pixel.map(|v| (v.clamp(0., 1.) * 255.).round() as u8)),
                );
            }
        }
        drop(mapped);
        buffer.unmap();
        *self.capture.borrow_mut() = FloatCapture {
            size: [width, height],
            pixels,
        };
        Ok(png)
    }
}

#[test]
fn decision_dialogs_expose_safe_actions_and_fit_normal_and_narrow_viewports() {
    let (device, queue) = pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance
            .request_adapter(&Default::default())
            .await
            .expect("dialog captures require Metal");
        crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap()
    });
    let mut editor = Editor::new(&device, &queue);
    editor.document.thumbnails =
        (Thumbnails::default()).with_sources(editor.document.cache.clone());
    let capture = Rc::new(RefCell::new(FloatCapture::default()));
    let renderer = FloatRenderer::new(&device, &queue, capture);
    let state = RefCell::new(None);
    let mut harness = app_harness(&state, editor, renderer);
    harness.enter(|editor, cx| {
        editor.add_raws(
            vec![PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/raw/patches.dng")],
            cx,
        )
    });
    wait_opened_photo(&mut harness);
    harness.read(|editor| {
        assert!(
            editor.document.visit.canvas.ready.is_some(),
            "{}",
            editor.status
        )
    });
    harness.update(|editor| editor.photo_settings_mut().exposure = 1.25);
    let before = harness.read(|editor| editor.document.state.project.clone());
    let selected = harness.read(|editor| editor.document.visit.current_source);
    harness.get_by_label("Viewer help").click();
    harness.run();
    assert!(egui::Popup::is_any_open(&harness.ctx));
    harness.enter(|editor, cx| editor.guard_transition(Transition::New, cx));
    harness.run();
    harness.event(super::ui::test_support::key(egui::Key::Escape).remove(0));
    harness.step();
    assert!(!egui::Popup::is_any_open(&harness.ctx));
    harness.read(|editor| {
        assert!(
            editor.document.files.pending(),
            "popover Escape also cancelled the decision"
        )
    });
    harness.event(super::ui::test_support::key(egui::Key::Escape).remove(0));
    harness.step();
    wait_for(&mut harness, |editor| !editor.document.files.pending());
    for (layout, size) in [
        ("normal", egui::vec2(1100., 800.)),
        ("narrow", egui::vec2(800., 600.)),
    ] {
        harness.set_size(size);
        for (decision, name, confirm) in [
            (0, "save", "Save changes"),
            (1, "project-replace", "Replace project"),
            (2, "output-replace", "Replace and export"),
        ] {
            harness.enter(|editor, cx| match decision {
                0 => editor.guard_transition(Transition::New, cx),
                1 => editor.save_destination_action(
                    files::Destination {
                        path: PathBuf::from("/projects/Scans/照片-long-project-name.antitone.json"),
                        policy: crate::project::Save::Replace,
                        confirm_replace: true,
                    },
                    Some(Transition::New),
                    cx,
                ),
                2 => {
                    let mut draft = crate::editor::export::Draft::new(
                        OutputTarget::Srgb,
                        PathBuf::from("/exports/Scans/照片-long-export-folder"),
                    );
                    draft.collision = crate::editor::export::Collision::Replace;
                    let modal = crate::editor::export::Form::new(draft, &editor.workspace_input);
                    editor.request_export_replacement(modal, cx);
                }
                _ => unreachable!(),
            });
            harness.hover_at(egui::pos2(10., size.y - 10.));
            harness.run();
            assert_eq!(harness.query_by_label("Warning").is_some(), decision != 0);
            assert!(harness.query_by_label("Information").is_none());
            assert!(harness.query_by_label("Error").is_none());
            let cancel = harness.get_by_label("Cancel");
            assert!(!cancel.accesskit_node().is_disabled());
            assert!(
                harness
                    .get_all_by_label(confirm)
                    .any(|node| !node.accesskit_node().is_disabled())
            );
            let bounds = cancel.rect();
            assert!(bounds.min.x >= 0. && bounds.max.x <= size.x && bounds.max.y <= size.y);
            let png = harness.render().unwrap();
            assert_eq!(png.dimensions(), (size.x as u32, size.y as u32));
            if let Some(directory) = std::env::var_os("ANTITONE_UI_CAPTURE") {
                let directory = PathBuf::from(directory);
                std::fs::create_dir_all(&directory).unwrap();
                png.save(directory.join(format!("dialog-{name}-{layout}-offscreen.png")))
                    .unwrap();
            }
            harness.get_by_label("Cancel").click();
            harness.run();
            if decision == 2 {
                harness.read(|editor| {
                    assert!(editor.document.export.form.is_some() && !editor.dialogs.is_open())
                });
                harness.get_by_label("Cancel").click();
                harness.run();
            }
            harness.read(|editor| {
                assert!(
                    !editor.document.files.pending()
                        && !editor.dialogs.is_open()
                        && editor.document.export.form.is_none()
                )
            });
            harness.read(|editor| assert!(!editor.interaction_blocked()));
            harness.read(|editor| assert_eq!(editor.document.state.project, before));
            harness.read(|editor| assert_eq!(editor.document.visit.current_source, selected));
        }
    }
}

#[test]
fn operation_failures_are_acknowledged_without_promoting_failed_candidates() {
    let (device, queue) = pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance
            .request_adapter(&Default::default())
            .await
            .expect("feedback captures require Metal");
        crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap()
    });
    let mut editor = Editor::new(&device, &queue);
    editor.document.thumbnails =
        (Thumbnails::default()).with_sources(editor.document.cache.clone());
    let renderer = FloatRenderer::new(
        &device,
        &queue,
        Rc::new(RefCell::new(FloatCapture::default())),
    );
    let state = RefCell::new(None);
    let mut harness = app_harness(&state, editor, renderer);
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/raw/patches.dng");
    harness.enter(|editor, cx| editor.add_raws(vec![fixture.clone()], cx));
    wait_opened_photo(&mut harness);
    harness.read(|editor| {
        assert!(
            editor.document.visit.canvas.ready.is_some(),
            "{}",
            editor.status
        )
    });
    harness.update(|editor| editor.photo_settings_mut().exposure = 1.25);
    let directory = tempfile::tempdir().unwrap();
    let project_path = directory.path().join("project.json");
    let saved = harness.read(|editor| {
        editor
            .document
            .save(&project_path, crate::project::Save::New)
            .unwrap()
    });
    harness.update(|editor| *editor.document = saved);
    let saved_bytes = std::fs::read(&project_path).unwrap();
    harness.update(|editor| editor.photo_settings_mut().exposure = 2.);
    let before = harness.read(|editor| editor.document.state.project.clone());
    let selected = harness.read(|editor| editor.document.visit.current_source);
    for (layout, size) in [
        ("normal", egui::vec2(1100., 800.)),
        ("narrow", egui::vec2(800., 600.)),
    ] {
        harness.set_size(size);
        for kind in [
            FailureCase::FlatReference,
            FailureCase::FlatSupport,
            FailureCase::FlatCorrection,
            FailureCase::Save,
            FailureCase::Export,
            FailureCase::Look,
        ] {
            match kind {
                FailureCase::FlatReference => harness.enter(|editor, cx| {
                    editor.begin_flat_edit(directory.path().join("missing-reference.dng"), None, cx)
                }),
                FailureCase::FlatSupport | FailureCase::FlatCorrection => {
                    harness.enter(|editor, cx| editor.begin_flat_edit(fixture.clone(), None, cx));
                    wait_for(&mut harness, |editor| !editor.interaction_blocked());
                    harness.read(|editor| assert!(editor.document.flat_edit().is_some()));
                    let area = harness
                        .read(|editor| editor.document.visit.canvas.ready.as_ref().unwrap().area);
                    harness.update(|editor| {
                        editor.set_test_pick_region(Some(if kind == FailureCase::FlatSupport {
                            let x = f64::from(area.x) + 0.25;
                            let y = f64::from(area.y);
                            Coverage::new(
                                [[x, y], [x + 2., y], [x + 2., y + 2.], [x, y + 2.]]
                                    .map(crate::geometry::SourcePoint),
                            )
                            .unwrap()
                        } else {
                            Coverage::rectangle(Rect {
                                x: area.x,
                                y: area.y,
                                width: 2,
                                height: 2,
                            })
                        }))
                    });
                    harness.enter(|editor, cx| editor.apply_flat_edit(cx));
                }
                FailureCase::Look => harness.enter(|editor, cx| {
                    editor.select_look(
                        look::Source::Imported(directory.path().join("missing-look.cube")),
                        cx,
                    )
                }),
                FailureCase::Save => harness.enter(|editor, cx| {
                    editor.save_project(
                        directory.path().join("missing-parent/project.json"),
                        crate::project::Save::New,
                        Some(Transition::Close),
                        cx,
                    )
                }),
                FailureCase::Export => {
                    let path = harness.read(|editor| editor.document.path.clone().unwrap());
                    harness.enter(|editor, cx| {
                        editor.export(
                            path,
                            OutputFormat::Exr(ExrPrecision::Full),
                            Overwrite::Confirmed,
                            cx,
                        )
                    });
                }
            }
            wait_for(&mut harness, |editor| {
                !editor.interaction_blocked() && editor.dialogs.is_open()
            });
            harness
                .read(|editor| assert_eq!(editor.dialogs.message().unwrap().title, kind.title()));
            harness.read(|editor| assert_eq!(editor.document.state.project, before));
            harness.hover_at(egui::pos2(10., size.y - 10.));
            harness.run();
            assert!(!harness.get_by_label("OK").accesskit_node().is_disabled());
            let name = match kind {
                FailureCase::FlatReference => "reference",
                FailureCase::FlatSupport => "support",
                FailureCase::FlatCorrection => "correction",
                FailureCase::Save => "save",
                FailureCase::Export => "export",
                FailureCase::Look => "look",
            };
            let png = harness.render().unwrap();
            if let Some(output) = std::env::var_os("ANTITONE_UI_CAPTURE") {
                let output = PathBuf::from(output);
                std::fs::create_dir_all(&output).unwrap();
                png.save(output.join(format!("feedback-{name}-{layout}-offscreen.png")))
                    .unwrap();
            }
            if kind == FailureCase::Save {
                assert!(harness.query_by_label("Save changes").is_none());
                if harness
                    .get_by_label("Details")
                    .accesskit_node()
                    .data()
                    .is_expanded()
                    != Some(true)
                {
                    harness.get_by_label("Details").click();
                    harness.run();
                }
                assert_eq!(
                    harness
                        .get_by_label("Details")
                        .accesskit_node()
                        .data()
                        .is_expanded(),
                    Some(true)
                );
                harness.hover_at(egui::pos2(10., size.y - 10.));
                harness.run();
                let png = harness.render().unwrap();
                if let Some(output) = std::env::var_os("ANTITONE_UI_CAPTURE") {
                    png.save(
                        PathBuf::from(output)
                            .join(format!("feedback-save-details-{layout}-offscreen.png")),
                    )
                    .unwrap();
                }
            }
            harness.get_by_label("OK").click();
            harness.run();
            harness.read(|editor| assert!(editor.dialogs.message().is_none()));
            if kind == FailureCase::Save {
                harness.read(|editor| assert!(editor.document.files.closing()));
                harness.get_by_label("Cancel").click();
                harness.run();
                harness.read(|editor| assert!(!editor.allow_close));
            }
            if kind == FailureCase::FlatSupport {
                harness.read(|editor| assert!(editor.document.flat_edit().is_some()));
                harness.get_by_label("Cancel").click();
                harness.run();
            }
            harness.read(|editor| assert_eq!(editor.document.state.project, before));
            harness.read(|editor| assert_eq!(editor.document.visit.current_source, selected));
            harness.read(|editor| assert!(editor.document.flat_edit().is_none()));
            harness.read(|editor| assert_eq!(editor.document.path.as_ref(), Some(&project_path)));
            harness.read(|editor| assert!(editor.document.dirty()));
            assert_eq!(std::fs::read(&project_path).unwrap(), saved_bytes);
        }
    }
}

#[track_caller]
fn wait_for(harness: &mut Harness<'_, Editor>, done: impl Fn(&Editor) -> bool) {
    wait_for_with_timeout(harness, Duration::from_secs(60), done);
}

// Wait for the launched action, not the end of a UI mode or a gap between activities.
fn wait_interaction(harness: &mut Harness<'_, Editor>) {
    assert!(
        harness.read(|editor| editor.document.visit.interaction_action.is_some()),
        "fixture must launch a real action"
    );
    wait_for(harness, |editor| {
        editor
            .document
            .visit
            .interaction_action
            .as_ref()
            .is_some_and(|task| task.is_finished())
    });
}

#[track_caller]
fn wait_for_with_timeout(
    harness: &mut Harness<'_, Editor>,
    timeout: Duration,
    done: impl Fn(&Editor) -> bool,
) {
    let deadline = Instant::now() + timeout;
    let caller = std::panic::Location::caller();
    loop {
        // A user response can be ready before its continuation has admitted the next operation.
        harness.application.pump();
        harness.read(|editor| {
            assert!(
                Instant::now() < deadline,
                "Editor wait timed out at {caller}: {}; working updating={} error={:?}, evaluations={:?}, original pending={:?}, active photo={:?}, crop layout={}, kernels={}, preview={}, source view={}",
                editor.status, editor.document.visit.working_view.updating, editor.document.visit.working_view.error,
                editor.dust_signature().map(|_| editor.dust_images().len()), editor.document.visit.canvas.original.refining(),
                editor.document.visit.current_source,
                editor.document.crop_edit().is_some_and(|edit| edit.layout.is_some()),
                editor.document.visit.working_view.kernels.get().is_some(), editor.active_canvas().preview.rendered().is_some(), editor.document.source
            )
        });
        if harness.read(&done) {
            break;
        }
        harness.step();
        std::thread::sleep(Duration::from_millis(5));
    }
    if harness.read(|editor| editor.dialogs.is_open()) {
        // Newly submitted dialogs need their measured layout before control discovery.
        wait_dialog_layout(harness);
    } else {
        harness.step();
    }
}

#[track_caller]
fn wait_dialog_layout(harness: &mut Harness<'_, Editor>) {
    let mut previous = None;
    for _ in 0..UI_MAX_STEPS {
        harness.step();
        let ready = harness.ctx.memory(|memory| {
            let layer = memory.top_modal_layer()?;
            memory
                .area_rect(layer.id)
                .filter(|rect| {
                    rect.is_positive() && memory.layer_id_at(rect.center()) == Some(layer)
                })
                .map(|rect| (layer, rect))
        });
        if ready.is_some() && ready == previous {
            return;
        }
        previous = ready;
    }
    panic!("dialog did not produce a stable interactive layout");
}

fn editor_harness<R>(test: impl FnOnce(Harness<'_, Editor>, Rc<RefCell<FloatCapture>>) -> R) -> R {
    editor_harness_with_thumbnails(false, test)
}

fn editor_harness_with_thumbnails<R>(
    thumbnails: bool,
    test: impl FnOnce(Harness<'_, Editor>, Rc<RefCell<FloatCapture>>) -> R,
) -> R {
    editor_harness_with_gpu(thumbnails, |harness, capture, _, _| test(harness, capture))
}

fn editor_harness_with_gpu<R>(
    thumbnails: bool,
    test: impl FnOnce(
        Harness<'_, Editor>,
        Rc<RefCell<FloatCapture>>,
        wgpu::Device,
        crate::gpu::submission::Queue,
    ) -> R,
) -> R {
    let (device, queue) = pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance
            .request_adapter(&Default::default())
            .await
            .expect("composed UI test requires Metal");
        crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap()
    });
    let mut editor = Editor::new(&device, &queue);
    editor.document.thumbnails = (if thumbnails {
        editor
            .document
            .thumbnails
            .without_disk(editor.developments.as_ref().unwrap().clone())
    } else {
        Thumbnails::default()
    })
    .with_sources(editor.document.cache.clone());
    let capture = Rc::new(RefCell::new(FloatCapture::default()));
    let renderer = FloatRenderer::new(&device, &queue, capture.clone());
    let owner = RefCell::new(None);
    let harness = app_harness(&owner, editor, renderer);
    test(harness, capture, device, queue)
}

#[test]
fn dmin_picker_cancels_or_measures_on_click_release_and_paints_source() {
    editor_harness(|mut harness, capture| {
        let fixture =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/raw/patches.dng");
        harness.enter(|editor, cx| editor.add_raws(vec![fixture.clone()], cx));
        wait_opened_photo(&mut harness);
        harness.read(|editor| {
            assert!(
                editor.document.visit.canvas.ready.is_some(),
                "{}",
                editor.status
            );
            assert!(editor.dmin().is_none());
        });
        let project = harness.read(|editor| editor.document.state.project.clone());
        harness.get_by_label("Pick Dmin (film base)").scroll_to_me();
        harness.try_run_realtime().unwrap();
        harness.get_by_label("Pick Dmin (film base)").click();
        harness.step();
        wait_for(&mut harness, |editor| editor.test_pick().is_some());
        assert_eq!(
            harness.read(|editor| editor.test_pick()),
            Some(PickerCase::Dmin.display())
        );
        assert!(harness.get_by_label("Apply").accesskit_node().is_disabled());
        harness.get_by_label("Cancel").click();
        harness.step();
        harness.read(|editor| {
            assert!(editor.test_pick().is_none());
            assert_eq!(editor.document.state.project, project);
        });
        harness.get_by_label("Pick Dmin (film base)").click();
        harness.step();
        wait_for(&mut harness, |editor| editor.test_pick().is_some());
        assert_eq!(
            harness.read(|editor| editor.test_pick()),
            Some(PickerCase::Dmin.display())
        );
        let point = harness.read(|editor| {
            editor
                .document
                .visit
                .canvas
                .last_layout
                .unwrap()
                .0
                .screen_point(egui::pos2(32., 32.))
        });
        masks::pointer(&mut harness, point, true);
        harness.read(|editor| {
            assert!(editor.picking());
            assert!(editor.test_pick_region().is_none());
            assert!(editor.dmin().is_none() && !editor.measurement_pending());
        });
        masks::pointer(&mut harness, point, false);
        assert!(harness.read(|editor| !editor.has_hosted_tool()));
        // This fixture delivers completion without another UI pass.
        harness.run_until(Duration::from_secs(5), |editor| editor.dmin().is_some());
        harness.read(|editor| {
            assert!(editor.test_pick().is_none());
            assert_eq!(editor.status, "Dmin measured");
        });
        let measured = harness.read(|editor| editor.dmin().unwrap());
        assert!((measured - DVec3::splat(3000. / 4031.)).abs().max_element() <= 2. / 65535.);
        assert_eq!(
            harness.read(|editor| editor.document.project.roll),
            project.roll
        );
        let mut expected_project = project;
        expected_project.set_dmin(Some(measured.to_array()));
        harness.read(|editor| {
            assert_eq!(editor.document.state.project, expected_project);
            assert!(editor.preference_store.is_none());
        });
        let timing = Arc::new(SelectionTiming::new(
            harness.read(|editor| editor.document.visit.current_source),
            Instant::now(),
        ));
        harness
            .update(|editor| editor.document.visit.canvas.selection_timing = Some(timing.clone()));
        // Kittest paints its cursor over the swatch we are about to read back.
        harness.event(egui::Event::PointerGone);
        harness.step();
        let png = harness.render().unwrap();
        assert!(
            timing.ready_was_painted(),
            "production selected-image callback did not paint"
        );
        let geometry = harness.read(|editor| editor.active_canvas().last_layout.unwrap().0);
        let output = capture.borrow();
        assert_eq!(png.dimensions(), (output.size[0], output.size[1]));
        harness.read(|editor| {
            assert!(editor.document.source);
            assert_eq!(editor.source_exposure, 0.);
        });
        let metadata = crate::raw::RawFile::open(&fixture).unwrap().metadata;
        let target = harness.read(|editor| editor.document.target());
        let cpu = crate::rendering::CpuRenderer::new(target).unwrap();
        for (source, code) in [(egui::pos2(32., 32.), 3000.), (egui::pos2(96., 32.), 128.)] {
            let position = geometry.screen_point(source);
            let pixel = output.pixels[position.y.floor() as usize * output.size[0] as usize
                + position.x.floor() as usize];
            // Source inspection bypasses inversion, not ACES or managed presentation encoding.
            let working = metadata.camera_to_ap1().unwrap() * DVec3::splat(2. * code / 4031.);
            let linear = target.linear_to_srgb() * cpu.render(&[working]).unwrap()[0].as_dvec3();
            for c in 0..3 {
                let value = linear[c].abs();
                let expected = linear[c].signum()
                    * if value <= 0.0031308 {
                        value * 12.92
                    } else {
                        1.055 * value.powf(1. / 2.4) - 0.055
                    };
                assert!(
                    (f64::from(pixel[c]) - expected).abs() <= 0.001,
                    "{pixel:?} vs {expected}"
                );
            }
        }
        save_capture(&png, "authored-dmin-offscreen");
    });
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/raw")
        .join(name)
}

#[track_caller]
fn scroll_to_control(harness: &mut Harness<'_, Editor>, role: egui::accesskit::Role, label: &str) {
    let layout = |harness: &Harness<'_, Editor>| {
        harness
            .query_by_role_and_label(role, label)
            .and_then(|control| {
                let rect = control.rect();
                // Accessibility bounds can include controls still clipped by expansion or scrolling.
                (!control.accesskit_node().is_disabled()
                    && rect.is_positive()
                    && harness.ctx.content_rect().contains_rect(rect)
                    && harness.ctx.interactive_rects_last_pass().contains(&rect))
                .then(|| (control.accesskit_node().locate(), rect))
            })
    };
    let mut previous = None;
    for _ in 0..UI_MAX_STEPS {
        let scroll = layout(harness).is_none();
        if scroll && let Some(control) = harness.query_by_role_and_label(role, label) {
            control.scroll_to_me();
        }
        harness.step();
        let ready = layout(harness);
        if !scroll && ready.is_some() && ready == previous {
            return;
        }
        // Observe idle passes: a scroll request can change the next pass's offset.
        previous = if scroll { None } else { ready };
        std::thread::sleep(Duration::from_secs_f32(UI_STEP_DT));
    }
    panic!("{role:?} {label:?} did not produce a stable visible enabled layout: {previous:?}");
}

fn stage(harness: &mut Harness<'_, Editor>, name: &str) {
    let role = egui::accesskit::Role::Tab;
    scroll_to_control(harness, role, name);
    harness.get_by_role_and_label(role, name).click();
    scroll_to_control(harness, role, name);
    assert_eq!(
        harness
            .get_by_role_and_label(role, name)
            .accesskit_node()
            .is_selected(),
        Some(true)
    );
}

fn select_target(harness: &mut Harness<'_, Editor>, target: OutputTarget) {
    let current = if harness.read(|editor| editor.document.target() == OutputTarget::DisplayP3) {
        "Display P3"
    } else {
        "sRGB"
    };
    let role = egui::accesskit::Role::ComboBox;
    scroll_to_control(harness, role, "Target");
    let control = harness.get_by_role_and_label(role, "Target");
    assert_eq!(control.value().as_deref(), Some(current));
    control.click();
    harness.step();
    harness.step();
    harness
        .get_by_label(if target == OutputTarget::DisplayP3 {
            "Display P3"
        } else {
            "sRGB"
        })
        .click();
    harness.step();
    harness.read(|editor| assert_eq!(editor.document.target(), target));
}

#[test]
fn rendering_target_controls_preserve_the_project_when_preview_falls_back() {
    editor_harness_with_thumbnails(true, |mut harness, _| {
        harness.enter(|editor, cx| {
            editor.document.project.input = crate::processing::InputSettings::Digital;
            editor.add_raws(vec![fixture("patches.dng")], cx);
        });
        wait_opened_photo(&mut harness);
        stage(&mut harness, "Rendering");
        let role = egui::accesskit::Role::ComboBox;
        let choose = |h: &mut Harness<'_, Editor>, control: &str, option: &str| {
            scroll_to_control(h, role, control);
            h.get_by_role_and_label(role, control).click();
            h.run_steps(2);
            h.get_by_label(option).click();
            h.step();
        };
        assert!(
            harness
                .query_by_role_and_label(role, "Target peak")
                .is_none()
        );
        choose(&mut harness, "Target", "Rec.2020 HDR");
        harness.read(|editor| {
            assert_eq!(
                host::App::requested_preview_target(editor),
                OutputTarget::Rec2020_1000
            );
            assert_eq!(editor.document.target(), OutputTarget::Rec2020_1000);
        });
        choose(&mut harness, "Target peak", "2000 nit");
        let target = OutputTarget::Rec2020_2000;
        let painted = |editor: &Editor, target| {
            editor
                .canvas_frame
                .displayed
                .as_ref()
                .is_some_and(|image| image.view.target == target)
                && editor
                    .document
                    .thumbnails
                    .ready_count(&editor.document, target)
                    == 1
        };
        wait_for(&mut harness, |editor| painted(editor, target));
        let accepted = harness.read(|editor| {
            assert_eq!(editor.document.target(), target);
            editor.document.project.clone()
        });

        // Inject the host's effective target only; view and thumbnail jobs are production work.
        for preview in [OutputTarget::DisplayP3, OutputTarget::Srgb, target] {
            harness.update(|editor| {
                host::App::preview_changed(editor, preview, glam::DMat3::IDENTITY)
            });
            wait_for(&mut harness, |editor| painted(editor, preview));
        }

        harness.read(|editor| assert_eq!(editor.document.project, accepted));
        scroll_to_control(&mut harness, role, "Target peak");
        assert_eq!(
            harness
                .get_by_role_and_label(role, "Target peak")
                .value()
                .as_deref(),
            Some("2000 nit")
        );
    });
}

fn drag(harness: &mut Harness<'_, Editor>, start: egui::Pos2, end: egui::Pos2) {
    harness.hover_at(start);
    harness.event(egui::Event::PointerButton {
        pos: start,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    harness.step();
    harness.hover_at(end);
    harness.step();
    harness.event(egui::Event::PointerButton {
        pos: end,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    harness.step();
}

fn set_layout(harness: &mut Harness<'_, Editor>, size: egui::Vec2, width: f32) {
    harness.set_size(size);
    let mut panel =
        egui::containers::panel::PanelState::load(&harness.ctx, egui::Id::new("controls")).unwrap();
    panel.outer_rect.min.x = panel.outer_rect.max.x - width;
    harness
        .ctx
        .data_mut(|data| data.insert_persisted(egui::Id::new("controls"), panel));
    harness.step();
}

/// Deliver a File command the way the native menu bar does; the editor draws no menu of its own.
fn native_file_action(harness: &mut Harness<'_, Editor>, action: crate::platform::menu::Action) {
    harness.update(|editor| host::App::menu_action(editor, action));
    harness.step();
}

fn save_existing_project(harness: &mut Harness<'_, Editor>) {
    let path = harness.read(|editor| {
        editor
            .document
            .path
            .clone()
            .expect("fixture save destination")
    });
    let project = harness.read(|editor| editor.document.state.project.clone());
    let publications = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = publications.clone();
    let previous = harness.update(|editor| editor.document.write_observer.take());
    let forwarded = previous.clone();
    harness.update(|editor| {
        editor.document.write_observer = Some(Arc::new(move |phase| {
            if let Some(observer) = &forwarded {
                observer(phase);
            }
            if phase == crate::project::WritePhase::Published {
                observed.fetch_add(1, std::sync::atomic::Ordering::Release);
            }
        }))
    });
    native_file_action(harness, crate::platform::menu::Action::Save);
    wait_for(harness, |e| {
        !e.interaction_blocked() && !e.document.files.pending()
    });
    assert_eq!(
        publications.load(std::sync::atomic::Ordering::Acquire),
        1,
        "the native Save command must actually publish, even for a clean project"
    );
    harness.update(|editor| editor.document.write_observer = previous);
    harness.read(|editor| assert!(!editor.document.dirty(), "{}", editor.status));
    harness.read(|editor| assert_eq!(editor.document.state.project, project));
    assert_eq!(crate::project::Project::load(&path).unwrap(), project);
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(json.get("spatial_metadata").is_none());
}

// Consumer fixtures wait for the initial visit too; metadata acceptance has separate coverage.
fn wait_opened_photo(harness: &mut Harness<'_, Editor>) {
    wait_for(harness, |editor| {
        !editor.document.files.pending()
            && !editor.interaction_blocked()
            && !editor.document.visit.source.pending()
            && !editor.correction().pending()
    });
}

// Await the chooser result's metadata/decision outcome, not independent photo/view work.
fn open_project(harness: &mut Harness<'_, Editor>, path: PathBuf) {
    harness.enter(|editor, cx| editor.guard_transition(files::Transition::Open(path), cx));
    harness.run_until(Duration::from_secs(60), |editor| {
        !editor.document.files.pending() || editor.dialogs.is_open()
    });
    if harness.read(|editor| editor.dialogs.is_open()) {
        wait_dialog_layout(harness);
    } else {
        harness.step();
    }
}

fn draw_region(harness: &mut Harness<'_, Editor>, area: Rect) {
    harness.get_by_label("Fit").click();
    harness.step();
    let geometry = harness.read(|editor| editor.active_canvas().last_layout.unwrap().0);
    harness.read(|editor| assert!(editor.test_pick_region().is_none()));
    drag(
        harness,
        geometry.screen_point(egui::pos2(area.x as f32, area.y as f32)),
        geometry.screen_point(egui::pos2(
            (area.x + area.width) as f32,
            (area.y + area.height) as f32,
        )),
    );
    harness.read(|editor| {
        assert_eq!(
            editor
                .test_pick_region()
                .unwrap()
                .exact_rectangle(editor.document.visit.canvas.ready.as_ref().unwrap().area),
            Some(area)
        )
    });
}

fn save_capture(png: &image::RgbaImage, name: &str) {
    if let Some(directory) = std::env::var_os("ANTITONE_UI_CAPTURE") {
        let directory = PathBuf::from(directory);
        std::fs::create_dir_all(&directory).unwrap();
        png.save(directory.join(format!("{name}.png"))).unwrap();
    }
}

#[test]
#[should_panic(expected = "Editor wait timed out")]
fn unfinished_editor_operation_fails_at_wait_deadline() {
    editor_harness(|mut harness, _| {
        harness.update(|editor| editor.set_test_busy(true));
        wait_for_with_timeout(&mut harness, Duration::ZERO, |e| !e.interaction_blocked());
    });
}

#[test]
fn stage_tabs_preserve_project_and_fit_normal_and_narrow_layouts() {
    editor_harness(|mut harness, _capture| {
        let fixture =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/raw/patches.dng");
        harness.enter(|editor, cx| editor.add_raws(vec![fixture], cx));
        wait_opened_photo(&mut harness);
        harness.read(|editor| {
            assert!(
                editor.document.visit.canvas.ready.is_some(),
                "{}",
                editor.status
            )
        });
        harness.update(|editor| {
            editor.set_dmin(Some(DVec3::splat(3000. / 4031.)));
            editor.set_dmax(Some(DVec3::splat(128. / 4031.)));
            editor.set_gamma(0.75);
            editor.photo_settings_mut().exposure = 0.5;
            editor.photo_settings_mut().wb = Balance {
                warmth: 0.1,
                tint: -0.05,
            };
            editor.document.source = false;
        });
        let project = harness.read(|editor| editor.document.state.project.clone());
        let source = harness.read(|editor| editor.document.visit.current_source);
        for (layout, size, width) in [
            ("normal", egui::vec2(1100., 800.), 340.),
            ("narrow", egui::vec2(800., 600.), 270.),
        ] {
            set_layout(&mut harness, size, width);
            let mut roll_first_control = None;
            for (index, stage, heading, absent) in [
                (0, "Roll", "Reset scan orientation", "Crop & straighten"),
                (1, "Photo", "Crop & straighten", "Target"),
                (2, "Rendering", "Target", "Reset scan orientation"),
            ] {
                harness
                    .get_by_role_and_label(egui::accesskit::Role::Tab, stage)
                    .click();
                harness.step();
                harness.try_run_realtime().unwrap();
                harness.read(|editor| assert_eq!(editor.tab, index));
                for name in ["Roll", "Photo", "Rendering"] {
                    let tab = harness.get_by_role_and_label(egui::accesskit::Role::Tab, name);
                    assert_eq!(tab.accesskit_node().is_selected(), Some(name == stage));
                    let rect = tab.rect();
                    assert!(
                        rect.left() >= size.x - width && rect.right() <= size.x,
                        "{layout}/{stage}: {name} {rect:?}"
                    );
                    assert!(rect.top() >= 0. && rect.bottom() <= size.y);
                }
                let header = harness
                    .get_by_role_and_label(egui::accesskit::Role::Button, heading)
                    .rect();
                let tabs = harness
                    .get_by_role_and_label(egui::accesskit::Role::Tab, stage)
                    .rect();
                assert!(header.top() >= tabs.bottom());
                assert!(header.left() >= size.x - width && header.right() <= size.x);
                use egui::accesskit::Role;
                let first_control_top = if stage == "Roll" {
                    let crop = harness
                        .get_by_role_and_label(Role::Button, "Auto-crop roll")
                        .rect();
                    let analyze = harness
                        .get_by_role_and_label(Role::Button, "Analyze")
                        .rect();
                    let film = harness
                        .get_by_role_and_label(Role::RadioButton, "Film negative")
                        .rect();
                    let digital = harness
                        .get_by_role_and_label(Role::RadioButton, "Digital")
                        .rect();
                    assert!(header.y_range().contains(analyze.center().y));
                    assert!(analyze.left() >= crop.right() && analyze.right() <= size.x);
                    assert!(film.top() >= header.bottom() && film.top() >= analyze.bottom());
                    assert!(film.right() <= digital.left() && digital.right() <= size.x);
                    roll_first_control = Some(film.center().y - tabs.bottom());
                    film.top()
                } else if stage == "Photo" {
                    let layers = harness.get_by_label("Layers: Global").rect();
                    let photo_first_control = layers.center().y - tabs.bottom();
                    let roll_first_control =
                        roll_first_control.expect("Roll layout measured first");
                    assert!(
                        (photo_first_control - roll_first_control).abs() <= 1.,
                        "{layout}: Layers is centered {photo_first_control} pt below the tabs, input selector at {roll_first_control} pt"
                    );
                    layers.top()
                } else {
                    harness
                        .query_by_role_and_label(Role::Button, "Film texture")
                        .unwrap_or_else(|| harness.get_by_role_and_label(Role::Button, "LUT"))
                        .rect()
                        .top()
                };
                let mut rules: Vec<_> = harness
                    .output()
                    .shapes
                    .iter()
                    .filter_map(|shape| {
                        let egui::Shape::LineSegment { points: [a, b], .. } = shape.shape else {
                            return None;
                        };
                        (a.y == b.y
                            && b.x - a.x >= width * 0.8
                            && a.x >= size.x - width
                            && a.y >= tabs.bottom() - 2.
                            && a.y < first_control_top)
                            .then_some(a.y)
                    })
                    .collect();
                rules.sort_by(f32::total_cmp);
                if index < 2 {
                    assert_eq!(rules.len(), 2, "{layout}/{stage}: toolbar rules {rules:?}");
                    assert!(
                        ((rules[0] + rules[1]) * 0.5 - header.center().y).abs() <= 1.,
                        "{layout}/{stage}: toolbar centered at {}, between {rules:?}",
                        header.center().y
                    );
                } else {
                    assert_eq!(
                        rules.len(),
                        1,
                        "{layout}/{stage}: expected only the tabs rule, got {rules:?}"
                    );
                }
                assert!(harness.query_by_label(absent).is_none());
                harness.read(|editor| assert_eq!(editor.document.state.project, project));
                harness.read(|editor| assert_eq!(editor.document.visit.current_source, source));
                harness.read(|editor| assert!(editor.preference_store.is_none()));
                workflow::wait_settled(&mut harness);
                harness.render().unwrap();
                let settings = harness.read(|e| e.scopes.settings(e.document.target()));
                wait_for(&mut harness, |e| {
                    let gpu = e.scopes.gpu.as_ref().expect("scope GPU resources");
                    e.scope_request().unwrap().status(gpu, settings) == Some(Ok(()))
                });
                harness.read(|e| {
                    let input = e.scope_request().unwrap();
                    assert_eq!(
                        input.sample_count(e, settings),
                        input.frame().output.iter().product::<u32>()
                    );
                });
                let timing = harness.read(|editor| {
                    Arc::new(SelectionTiming::new(
                        editor.document.visit.current_source,
                        Instant::now(),
                    ))
                });
                harness.update(|editor| {
                    editor.document.visit.canvas.selection_timing = Some(timing.clone())
                });
                harness.step();
                let png = harness.render().unwrap();
                assert_eq!(png.dimensions(), (size.x as u32, size.y as u32));
                assert!(timing.ready_was_painted());
                save_capture(
                    &png,
                    &format!("{}-{layout}-offscreen", stage.to_lowercase()),
                );
            }
        }
        harness.read(|editor| assert_eq!(editor.document.state.project, project));
        harness.read(|editor| assert_eq!(editor.document.visit.current_source, source));
    });
}
