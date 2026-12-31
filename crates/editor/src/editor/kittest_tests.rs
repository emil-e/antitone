use super::*;
use crate::{
    editor::tests::{fixture_evaluation, fixture_gpu},
    scan::{CameraReference, LoadedCapture},
};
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
mod colour_treatments;
mod conversion;
mod correction;
mod crop;
mod departure;
mod display_reference;
mod export;
#[cfg(target_os = "macos")]
mod exposure;
mod external_edit;
mod find_dust;
mod flat_view;
mod fullscreen;
mod gamma_pivot;
mod grain;
mod guide_shots;
mod halation;
mod history;
mod lightbox;
mod lightroom;
mod masks;
mod menus;
mod noise_reduction;
mod orientation;
mod picking;
mod preview_failure;
mod progress;
mod project;
mod repair;
mod roll_changes;
mod roll_order;
mod roll_selection;
mod scope_binding;
mod settling;
mod shared_controls;
mod snapshots;
mod tool_browsing;
mod tools;
mod welcome;
mod workflow;
mod workspace_input;

use display_reference::display_reference;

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

fn prepare_positive(editor: &Editor) -> Result<(), Error> {
    let recipe = editor.document.view().photograph()?;
    let preview = editor.document.view().preview();
    let device = preview.working.device().unwrap();
    super::processing::recipe_stages(&recipe, &device.limits()).map(|_| ())
}

fn same_detail(
    editor: &Editor,
    shown: &crate::rendering::preview::DisplayFrame,
    previous: &crate::rendering::preview::DisplayFrame,
) -> bool {
    let source = editor.document.view().loaded().unwrap().capture;
    shown.frame() == previous.frame()
        && shown.matches_camera(&source)
        && previous.matches_camera(&source)
}

/// Compare the native demand, independently of any provisional canvas paint.
fn assert_native_scope(editor: &Editor) -> crate::editor::canvas::ImageRequest {
    let input = editor.scope_request().expect("scope demand");
    let working = &editor.document.view().preview().working;
    let crate::editor::canvas::ImageSource::Native(source) = input.source() else {
        panic!("expected native scope demand");
    };
    assert_eq!(
        source.identity(),
        working.requested_capture().unwrap().identity()
    );
    assert_eq!(input.target(), editor.document.target());
    assert_eq!(input.frame(), working.current_frame().unwrap());
    assert!(input.capture() == working.capture().unwrap());
    input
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

pub(super) fn offscreen_renderer(
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
) -> impl TestRenderer {
    FloatRenderer::new(device, queue, Default::default())
}

impl TestRenderer for FloatRenderer {
    fn handle_delta(&mut self, delta: &mut egui::TexturesDelta) {
        // Drive queue callbacks even on harness steps without an offscreen render,
        // just as the native host does between frames.
        if self.queue.pending() {
            self.device.poll(wgpu::PollType::Poll).unwrap();
        }
        for (id, updates) in delta.set.drain() {
            for update in updates {
                self.queue.with_upload_queue(|queue| {
                    self.renderer
                        .update_texture(&self.device, queue, id, &update);
                });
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
        let commands = self.queue.with_upload_queue(|queue| {
            self.renderer
                .update_buffers(&self.device, queue, &mut encoder, &jobs, &screen)
        });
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
    editor_harness(|mut harness, _| {
        harness.enter(|editor, cx| {
            editor.add_raws(
                vec![
                    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
                        .join("tests/fixtures/raw/patches.dng"),
                ],
                cx,
            )
        });
        wait_opened_photo(&mut harness);
        harness.read(|editor| {
            assert!(
                editor.document.view().loaded().is_some(),
                "{}",
                editor.status
            )
        });
        harness.update(|editor| editor.set_test_photo_settings(|photo| photo.exposure = 1.25));
        let before = harness.read(|editor| editor.document.accepted().project.clone());
        let selected = harness.read(|editor| editor.document.view().id());
        harness.get_by_label("Viewer help").click();
        harness.run();
        assert!(egui::Popup::is_any_open(&harness.ctx));
        harness.enter(|editor, cx| editor.guard_transition(Transition::New, cx));
        // Deliver Escape on the first frame of the modal reservation, before the disabled
        // launcher has closed its popup. The pass started with two competing owners.
        assert!(egui::Popup::is_any_open(&harness.ctx));
        harness.key_press(egui::Key::Escape);
        harness.step();
        assert!(!egui::Popup::is_any_open(&harness.ctx));
        harness.read(|editor| {
            assert!(
                editor.dialogs.is_open(),
                "first Escape dismissed the decision"
            )
        });
        harness.key_press(egui::Key::Escape);
        harness.step();
        harness.read(|editor| {
            assert!(
                !editor.dialogs.is_open(),
                "second Escape did not dismiss the decision"
            )
        });
        wait_for(&mut harness, |editor| !editor.document.files.pending());
        for (size, decision, confirm) in [
            (egui::vec2(1100., 800.), 0, "Save changes"),
            (egui::vec2(800., 600.), 1, "Replace project"),
            (egui::vec2(800., 600.), 2, "Replace and export"),
        ] {
            harness.set_size(size);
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
            harness.read(|editor| assert_eq!(editor.document.accepted().project, before));
            harness.read(|editor| assert_eq!(editor.document.view().id(), selected));
        }
    });
}

#[test]
fn operation_failures_are_acknowledged_without_promoting_failed_candidates() {
    editor_harness(|mut harness, _| {
        let fixture = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng");
        harness.enter(|editor, cx| editor.add_raws(vec![fixture.clone()], cx));
        wait_opened_photo(&mut harness);
        harness.read(|editor| {
            assert!(
                editor.document.view().loaded().is_some(),
                "{}",
                editor.status
            )
        });
        harness.update(|editor| editor.set_test_photo_settings(|photo| photo.exposure = 1.25));
        let directory = tempfile::tempdir().unwrap();
        let project_path = directory.path().join("project.json");
        let saved = harness.read(|editor| {
            editor
                .document
                .accepted()
                .save(&project_path, crate::project::Save::New)
                .unwrap()
        });
        harness.update(|editor| editor.document.install(saved));
        let saved_bytes = std::fs::read(&project_path).unwrap();
        harness.update(|editor| editor.set_test_photo_settings(|photo| photo.exposure = 2.));
        let before = harness.read(|editor| editor.document.accepted().project.clone());
        let selected = harness.read(|editor| editor.document.view().id());
        let size = egui::vec2(800., 600.);
        harness.set_size(size);
        for kind in [
            FailureCase::FlatReference,
            FailureCase::FlatSupport,
            FailureCase::FlatCorrection,
            FailureCase::Save,
            FailureCase::Export,
            FailureCase::Treatment,
        ] {
            match kind {
                FailureCase::FlatReference => harness.enter(|editor, cx| {
                    editor.begin_flat_edit(directory.path().join("missing-reference.dng"), None, cx)
                }),
                FailureCase::FlatSupport | FailureCase::FlatCorrection => {
                    harness.enter(|editor, cx| editor.begin_flat_edit(fixture.clone(), None, cx));
                    wait_for(&mut harness, |editor| !editor.interaction_blocked());
                    harness.read(|editor| assert!(editor.document.flat_edit().is_some()));
                    let area =
                        harness.read(|editor| editor.document.view().loaded().unwrap().area());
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
                FailureCase::Treatment => harness.enter(|editor, cx| {
                    editor.select_treatment(
                        treatments::Source::Imported(directory.path().join("missing-look.cube")),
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
                    let path =
                        harness.read(|editor| editor.document.accepted().path.clone().unwrap());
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
            harness.read(|editor| assert_eq!(editor.document.accepted().project, before));
            harness.hover_at(egui::pos2(10., size.y - 10.));
            harness.run();
            assert!(!harness.get_by_label("OK").accesskit_node().is_disabled());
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
            }
            harness.get_by_label("OK").click();
            harness.run();
            harness.read(|editor| assert!(editor.dialogs.message().is_none()));
            if kind == FailureCase::Save {
                harness.read(|editor| assert!(editor.document.files.closing()));
                harness.get_by_label("Cancel").click();
                harness.run();
                harness.read(|editor| assert!(!editor.document.files.allow_close()));
            }
            if kind == FailureCase::FlatSupport {
                harness.read(|editor| assert!(editor.document.flat_edit().is_some()));
                harness.get_by_label("Cancel").click();
                harness.run();
            }
            harness.read(|editor| assert_eq!(editor.document.accepted().project, before));
            harness.read(|editor| assert_eq!(editor.document.view().id(), selected));
            harness.read(|editor| assert!(editor.document.flat_edit().is_none()));
            harness.read(|editor| {
                assert_eq!(
                    editor.document.accepted().path.as_ref(),
                    Some(&project_path)
                )
            });
            harness.read(|editor| assert!(editor.document.dirty()));
            assert_eq!(std::fs::read(&project_path).unwrap(), saved_bytes);
        }
    });
}

#[track_caller]
fn wait_for(harness: &mut Harness<'_, Editor>, done: impl Fn(&Editor) -> bool) {
    wait_for_with_timeout(harness, Duration::from_secs(60), done);
}

// Wait for the launched action, not the end of a UI mode or a gap between activities.
fn wait_pick(harness: &mut Harness<'_, Editor>, case: PickerCase) {
    wait_for(harness, |editor| {
        editor
            .picker_task(case)
            .expect("fixture must launch the pick")
            .is_finished()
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
            let preview = editor.document.view().preview();
            assert!(
                Instant::now() < deadline,
                "Editor wait timed out at {caller}: {}; working updating={} error={:?}, evaluations={:?}, working pending={:?}, active photo={:?}, crop layout={}, compositor={}, preview={}, source view={}",
                editor.status,
                preview.working.updating,
                preview.working.error(),
                editor.repair_signature().map(|_| editor.repair_images().len()),
                preview.working.preparing(),
                editor.document.view().id(),
                editor.document.crop_edit().is_some_and(|edit| edit.layout.is_some()),
                preview.working.compositor.is_some(),
                preview.fallback.rendered().is_some(),
                editor.document.view().showing_source(),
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
            .expect("composed UI test requires a supported GPU adapter");
        crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap()
    });
    let mut editor = Editor::new(&device, &queue);
    editor.set_capture_backend(editor.capture_backend.clone(), None);
    if thumbnails {
        editor.use_test_thumbnails(None);
    } else {
        editor.disable_thumbnails();
    }
    let capture = Rc::new(RefCell::new(FloatCapture::default()));
    let renderer = FloatRenderer::new(&device, &queue, capture.clone());
    let owner = RefCell::new(None);
    let harness = app_harness(&owner, editor, renderer);
    test(harness, capture, device, queue)
}

#[test]
fn dmin_picker_cancels_or_measures_on_click_release_and_paints_source() {
    editor_harness(|mut harness, capture| {
        let fixture = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng");
        harness.enter(|editor, cx| editor.add_raws(vec![fixture.clone()], cx));
        wait_opened_photo(&mut harness);
        harness.read(|editor| {
            assert!(
                editor.document.view().loaded().is_some(),
                "{}",
                editor.status
            );
            assert!(editor.dmin().is_none());
        });
        let project = harness.read(|editor| editor.document.accepted().project.clone());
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
            assert_eq!(editor.document.accepted().project, project);
        });
        scroll_to_control(
            &mut harness,
            egui::accesskit::Role::Button,
            "Pick Dmin (film base)",
        );
        harness.get_by_label("Pick Dmin (film base)").click();
        harness.step();
        wait_for(&mut harness, |editor| editor.test_pick().is_some());
        assert_eq!(
            harness.read(|editor| editor.test_pick()),
            Some(PickerCase::Dmin.display())
        );
        let point = harness.read(|editor| {
            editor
                .canvas_layout()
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
            assert_eq!(editor.status.get(), "Dmin measured");
        });
        let measured = harness.read(|editor| editor.dmin().unwrap());
        assert!((measured - DVec3::splat(3000. / 4031.)).abs().max_element() <= 2. / 65535.);
        assert_eq!(
            harness.read(|editor| editor.document.accepted().project.input.film_baseline()),
            project.input.film_baseline()
        );
        let mut expected_project = project;
        expected_project.set_dmin(Some(measured.to_array()));
        harness.read(|editor| {
            assert_eq!(editor.document.accepted().project, expected_project);
            assert!(editor.preference_store.is_none());
            assert!(!editor.document.view().showing_source());
        });
        harness.step();
        workflow::wait_settled(&mut harness);
        scroll_to_control(&mut harness, egui::accesskit::Role::CheckBox, "View source");
        harness.get_by_label("View source").click();
        harness.step();
        workflow::wait_settled(&mut harness);
        let timing = Arc::new(SelectionTiming::new(
            harness.read(|editor| editor.document.view().id()),
            Instant::now(),
        ));
        harness.update(|editor| editor.set_selection_timing(Some(timing.clone())));
        // Kittest paints its cursor over the swatch we are about to read back.
        harness.event(egui::Event::PointerGone);
        harness.step();
        let png = harness.render().unwrap();
        assert!(
            timing.ready_was_painted(),
            "production selected-image callback did not paint"
        );
        let geometry = harness.read(|editor| editor.canvas_layout().unwrap().0);
        let output = capture.borrow();
        assert_eq!(png.dimensions(), (output.size[0], output.size[1]));
        harness.read(|editor| {
            assert!(editor.document.view().showing_source());
            assert_eq!(editor.document.view().viewing().exposure, 0.);
        });
        let header = crate::raw::capture::inspect(&fixture).unwrap();
        let info = crate::capture::CaptureInfo::from(&header);
        let target = harness.read(|editor| editor.document.target());
        let target_output = display_reference(&harness, target);
        for (source, code) in [(egui::pos2(32., 32.), 3000.), (egui::pos2(96., 32.), 128.)] {
            let position = geometry.screen_point(source);
            let pixel = output.pixels[position.y.floor() as usize * output.size[0] as usize
                + position.x.floor() as usize];
            // Source inspection bypasses inversion, not ACES or managed presentation encoding.
            let working = info.transforms.daylight.unwrap() * DVec3::splat(2. * code / 4031.);
            let linear = target.linear_to_srgb() * target_output(working);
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
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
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

fn show_scan_geometry(harness: &mut Harness<'_, Editor>) {
    use egui::accesskit::Role;
    if harness
        .query_by_role_and_label(Role::Button, "Turn scans left")
        .is_none()
    {
        scroll_to_control(harness, Role::Button, "Scan geometry");
        harness
            .get_by_role_and_label(Role::Button, "Scan geometry")
            .click();
        harness.step();
    }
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
fn rendering_target_controls_preserve_texture_and_keep_the_requested_target_on_fallback() {
    editor_harness_with_thumbnails(true, |mut harness, _| {
        harness.enter(|editor, cx| {
            {
                let project = &mut editor.document.fixture().project;
                project.input = crate::processing::InputSettings::Digital {};
                project.rendering.grain.amount = 0.12;
                project.rendering.halation.strength = 0.25;
            }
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
                .displayed_frame()
                .is_some_and(|image| image.view().target() == target)
                && editor
                    .document
                    .thumbnails
                    .ready_count(&editor.document.accepted(), target)
                    == 1
        };
        wait_for(&mut harness, |editor| painted(editor, target));
        let accepted = harness.read(|editor| {
            assert_eq!(editor.document.target(), target);
            let project = &editor.document.accepted().project;
            assert_eq!(project.rendering.grain.amount, 0.12);
            assert_eq!(project.rendering.halation.strength, 0.25);
            project.clone()
        });

        // Inject the host's effective target only; view and thumbnail jobs are production work.
        for preview in [OutputTarget::DisplayP3, OutputTarget::Srgb, target] {
            harness.update(|editor| {
                host::App::preview_changed(editor, preview, glam::DMat3::IDENTITY)
            });
            wait_for(&mut harness, |editor| painted(editor, preview));
        }

        harness.read(|editor| assert_eq!(editor.document.accepted().project, accepted));
        scroll_to_control(&mut harness, role, "Target peak");
        assert_eq!(
            harness
                .get_by_role_and_label(role, "Target peak")
                .value()
                .as_deref(),
            Some("2000 nit")
        );

        let button = egui::accesskit::Role::Button;
        scroll_to_control(&mut harness, button, "Reset Target");
        harness
            .get_by_role_and_label(button, "Reset Target")
            .click();
        harness.step();
        harness.read(|editor| {
            let mut expected = accepted.rendering.clone();
            expected.display_target = OutputTarget::DisplayP3;
            assert_eq!(editor.document.accepted().project.rendering, expected);
        });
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
            .accepted()
            .path
            .clone()
            .expect("fixture save destination")
    });
    let (project, persisted) = harness.read(|editor| {
        let captured = editor.document.capture();
        let persisted = captured.persisted_project();
        (captured.project, persisted)
    });
    let publications = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = publications.clone();
    let previous = harness.update(|editor| editor.document.fixture().write_observer.take());
    let forwarded = previous.clone();
    harness.update(|editor| {
        editor.document.fixture().write_observer = Some(Arc::new(move |phase| {
            if let Some(observer) = &forwarded {
                observer(phase);
            }
            if phase == super::save::WritePhase::Published {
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
    harness.update(|editor| editor.document.fixture().write_observer = previous);
    harness.read(|editor| assert!(!editor.document.dirty(), "{}", editor.status));
    harness.read(|editor| assert_eq!(editor.document.accepted().project, project));
    assert_eq!(crate::project::Project::load(&path).unwrap(), persisted);
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(json.get("spatial_metadata").is_none());
}

fn click_photo_at(h: &mut Harness<'_, Editor>, p: egui::Pos2, modifiers: egui::Modifiers) {
    let at = h.read(|editor| editor.canvas_layout().unwrap().0.screen_point(p));
    h.hover_at(at);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        });
    }
    h.step();
}

fn wait_for_repairs(h: &mut Harness<'_, Editor>, count: usize) {
    wait_for(h, |e| {
        !e.donor_search_pending()
            && e.repair_signature()
                .is_some_and(|_| e.repair_images().len() == count)
            && e.document.view().preview().working.idle()
    });
}

// Consumer fixtures wait for the initial visit too; metadata acceptance has separate coverage.
fn wait_opened_photo(harness: &mut Harness<'_, Editor>) {
    wait_for(harness, |editor| {
        !editor.document.files.pending()
            && !editor.interaction_blocked()
            && !editor.document.view().loading()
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
    let geometry = harness.read(|editor| editor.canvas_layout().unwrap().0);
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
                .exact_rectangle(editor.document.view().loaded().unwrap().area()),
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
fn tight_viewer_keeps_orientation_and_navigation_reachable() {
    use egui::accesskit::Role;

    tools::calibrated_harness(|mut h| {
        set_layout(&mut h, egui::vec2(760., 600.), 360.);
        let before = h.read(|editor| editor.photo_orientation());
        let mut expected = before;
        expected.turn_clockwise();
        assert!(
            h.query_by_role_and_label(Role::Button, "Turn left")
                .is_none()
        );
        scroll_to_control(&mut h, Role::Button, "Photo orientation");
        h.get_by_role_and_label(Role::Button, "Photo orientation")
            .focus();
        h.step();
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        h.get_by_role_and_label(Role::Button, "Turn right");
        h.key_press(egui::Key::Escape);
        h.run_steps(2);
        assert!(
            h.get_by_role_and_label(Role::Button, "Photo orientation")
                .is_focused()
        );
        assert!(!egui::Popup::is_any_open(&h.ctx));
        h.read(|editor| assert_eq!(editor.photo_orientation(), before));

        h.key_press(egui::Key::Enter);
        scroll_to_control(&mut h, Role::Button, "Turn right");
        h.get_by_role_and_label(Role::Button, "Turn right").click();
        h.step();
        h.read(|editor| assert_eq!(editor.photo_orientation(), expected));

        set_layout(&mut h, egui::vec2(600., 600.), 315.);
        let fit = h.get_by_role_and_label(Role::Button, "Fit").rect();
        let source = h.get_by_label("View source").rect();
        let crop = h
            .get_by_role_and_label(Role::Button, "Crop & straighten")
            .rect();
        assert!(fit.right() <= source.left() && crop.top() > source.bottom());
        assert_eq!(fit.height(), crop.height());
        let help = h.get_by_role_and_label(Role::Button, "Viewer help").rect();
        let last_tool = h.get_by_role_and_label(Role::Button, "Find dust").rect();
        assert!(help.bottom() < last_tool.top());
        assert_eq!(last_tool.center().y, crop.center().y);
        save_capture(&h.render().unwrap(), "viewer-toolbar-stacked");
        scroll_to_control(&mut h, Role::Button, "Crop & straighten");
        h.get_by_role_and_label(Role::Button, "Crop & straighten")
            .click();
        scroll_to_control(&mut h, Role::Button, "Cancel");
        h.get_by_role_and_label(Role::Button, "Cancel").click();
        h.step();
        h.read(|editor| assert!(!editor.cropping()));
    });
}

#[test]
fn stage_actions_remain_reachable_in_the_normal_and_narrow_workspace() {
    tools::calibrated_harness(|mut harness| {
        use egui::accesskit::Role;
        for (size, width, scale) in [
            (egui::vec2(1100., 800.), 340., 1.),
            (egui::vec2(800., 600.), 270., 2.),
        ] {
            harness
                .input_mut()
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(scale);
            harness.update(|editor| editor.scopes.visible = true);
            set_layout(&mut harness, size, width);
            let inspector =
                egui::Rect::from_min_max(egui::pos2(size.x - width, 0.), size.to_pos2());
            for (name, action) in [
                ("Photo", "Add global"),
                ("Project", "Tone"),
                ("Rendering", "Target"),
                ("Conversion", "Analyze roll…"),
            ] {
                stage(&mut harness, name);
                scroll_to_control(&mut harness, Role::Button, action);
                let tab = harness.get_by_role_and_label(Role::Tab, name);
                let button = harness.get_by_role_and_label(Role::Button, action).rect();
                assert!(inspector.contains_rect(tab.rect()) && inspector.contains_rect(button));
                assert!(button.is_positive() && button.top() >= tab.rect().bottom());
                let toolbar = harness
                    .get_by_role_and_label(Role::Button, "Crop & straighten")
                    .rect();
                assert!(toolbar.right() < inspector.left());
                let fit = harness.get_by_label("Fit").rect();
                assert!(toolbar.left() > fit.right() && toolbar.center().y == fit.center().y);
                assert_eq!(toolbar.size(), fit.size());
                let help = harness.get_by_label("Viewer help").rect();
                let first_tool = harness
                    .query_by_role_and_label(Role::Button, "Turn left")
                    .unwrap_or_else(|| {
                        harness.get_by_role_and_label(Role::Button, "Photo orientation")
                    })
                    .rect();
                assert!(help.right() <= first_tool.left());
                if name == "Conversion" {
                    let label = "Pick Dmin (film base)";
                    scroll_to_control(&mut harness, Role::Button, label);
                    assert!(
                        inspector.contains_rect(
                            harness.get_by_role_and_label(Role::Button, label).rect()
                        )
                    );
                    assert!(
                        harness
                            .query_by_role_and_label(Role::Button, "Auto-crop roll")
                            .is_none()
                    );
                    let photo_tab = harness.get_by_role_and_label(Role::Tab, "Photo").rect();
                    harness.event(egui::Event::PointerMoved(
                        photo_tab.left_center() + egui::vec2(8., 0.),
                    ));
                    harness.step();
                    save_capture(
                        &harness.render().unwrap(),
                        &format!("conversion-workspace-{}x", scale),
                    );
                }
            }
        }
    });
}
