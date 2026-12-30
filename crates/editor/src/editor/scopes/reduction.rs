//! Each panel follows one visible request. Keep the last compatible trace while
//! its replacement is pending, without retaining a history of photographs.
use super::{ImageRequest, Plot, Settings};
use crate::{
    Error,
    application::{Executor, Task},
    editor::canvas::ImageSource,
    evaluation::{Completion, GpuImage},
    gpu_scopes::{display_trace, texture_trace},
    paint::{TraceDisplay, TracePaint},
    rendering::preview::PreviewRenderer,
};
use std::sync::Arc;

#[derive(Clone)]
struct Request {
    image: ImageRequest,
    settings: Settings,
}

impl Request {
    fn matches(&self, image: &ImageRequest, settings: Settings) -> bool {
        self.settings == settings && self.image.same_calculation(image)
    }

    async fn evaluate(&self, renderer: &PreviewRenderer) -> Result<GpuImage, Error> {
        let input = &self.image;
        let frame = input.frame();
        let capture = input.capture();
        let target = input.target();
        let visible = input.visible();
        let mapping = input.mapping();
        let trace = match input.source() {
            ImageSource::Native(source) => {
                let image = renderer
                    .working_image(source, capture, frame, target)
                    .await?;
                display_trace(image, visible, mapping, self.settings)?
            }
            ImageSource::Proxy(proxy) => {
                let image = renderer.proxy_image(proxy, capture, frame, target).await?;
                display_trace(image, visible, mapping, self.settings)?
            }
            ImageSource::Reference(reference) => {
                texture_trace(reference.texture(), visible, mapping, self.settings)?
            }
        };
        let evaluation = renderer.evaluation();
        let job = evaluation.request_full(trace)?.without_retention();
        let mut images = evaluation
            .request_images(renderer.queue(), vec![job])
            .await?;
        Ok(images.pop().expect("one scope trace"))
    }
}

struct Pending {
    request: Request,
    task: Task<Result<GpuImage, Error>>,
}

struct Trace {
    paint: TracePaint,
    #[cfg(test)]
    buffer: wgpu::Buffer,
}

pub(super) struct Reduction {
    renderer: Arc<PreviewRenderer>,
    display: TraceDisplay,
    pending: Option<Pending>,
    ready: Option<(Request, Result<Trace, String>)>,
    // Hiding the panel drops its pictures but cannot withdraw a submission.
    submitted: Completion,
    #[cfg(test)]
    pub(super) reductions: u64,
}

impl Reduction {
    pub(super) fn new(renderer: Arc<PreviewRenderer>) -> Result<Self, String> {
        let display = pollster::block_on(TraceDisplay::new(renderer.evaluation().device()))
            .map_err(|error| error.to_string())?;
        Ok(Self {
            renderer,
            display,
            pending: None,
            ready: None,
            submitted: Completion::default(),
            #[cfg(test)]
            reductions: 0,
        })
    }

    fn collect(&mut self) {
        let Some(pending) = &self.pending else { return };
        let Some(result) = pending.task.get() else {
            return;
        };
        let trace = result
            .as_ref()
            .map(|image| {
                self.submitted = image.completion().clone();
                #[cfg(test)]
                {
                    self.reductions += 1;
                }
                Trace {
                    paint: self
                        .display
                        .bind(self.renderer.evaluation().device(), image),
                    #[cfg(test)]
                    buffer: image.buffer().clone(),
                }
            })
            .map_err(ToString::to_string);
        self.ready = Some((self.pending.take().unwrap().request, trace));
    }

    pub(super) fn clear(&mut self) {
        if let Some(pending) = self.pending.take()
            && let Some(Ok(image)) = pending.task.get()
        {
            self.submitted = image.completion().clone();
        }
        self.ready = None;
    }

    pub(super) fn show(
        &mut self,
        image: &ImageRequest,
        settings: Settings,
        executor: &Executor<'_>,
    ) -> Result<Option<TracePaint>, String> {
        self.collect();
        let luma = settings.plot == Plot::Luma;
        let settings = crate::gpu_scopes::accumulation_settings(settings);
        if let Some((previous, trace)) = &self.ready {
            if previous.matches(image, settings) {
                self.pending = None;
                return trace
                    .as_ref()
                    .map(|trace| Some(trace.paint.clone().luma(luma)))
                    .map_err(Clone::clone);
            }
            if previous.settings != settings || !previous.image.can_hold(image) || trace.is_err() {
                self.ready = None;
            }
        }
        if !self
            .pending
            .as_ref()
            .is_some_and(|job| job.request.matches(image, settings))
        {
            let request = Request {
                image: image.clone(),
                settings,
            };
            let next = request.clone();
            let renderer = self.renderer.clone();
            let previous = self.submitted.wait();
            let repaint = executor.clone();
            self.pending = executor
                .spawn(async move {
                    previous.await;
                    let result = next.evaluate(&renderer).await;
                    repaint.request_repaint();
                    result
                })
                .map(|task| Pending { request, task });
        }
        Ok(self
            .ready
            .as_ref()
            .and_then(|(_, trace)| trace.as_ref().ok())
            .map(|trace| trace.paint.clone().luma(luma)))
    }

    #[cfg(test)]
    pub(super) fn status(
        &self,
        image: &ImageRequest,
        settings: Settings,
    ) -> Option<Result<(), String>> {
        let (ready, result) = self.ready.as_ref()?;
        ready
            .matches(image, crate::gpu_scopes::accumulation_settings(settings))
            .then(|| result.as_ref().map(|_| ()).map_err(Clone::clone))
    }

    #[cfg(test)]
    pub(super) fn trace(&self) -> Option<&wgpu::Buffer> {
        Some(&self.ready.as_ref()?.1.as_ref().ok()?.buffer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        application::test_support::TestApplication,
        editor::{
            canvas::interactive::Demand,
            tests::{captured_fixture, fixture_gpu},
        },
        evaluation::Context,
        frame_raster::FrameRaster,
        geometry::{Composition, TextureMapping},
        photographic::{parameters::ProcessingParameters, stages::look::Looks},
        rendering::{OutputTarget, preview::PhotographRequest},
    };
    use std::{
        cell::RefCell,
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };

    #[test]
    fn one_panel_coalesces_replacements_and_wakes_without_a_viewer_or_painter() {
        let (device, queue) = fixture_gpu();
        let renderer = PreviewRenderer::new(
            Context::new(device, Default::default()),
            queue.clone(),
            Arc::new(Looks::new(device)),
        );
        let mut panel = Reduction::new(renderer).unwrap();
        let source = captured_fixture();
        let other = captured_fixture();
        let request = |source: &Arc<crate::scan::CapturedSource>, ev, target| {
            let frame = FrameRaster::full(
                Composition::new(source.area(), Default::default(), Default::default()).unwrap(),
            )
            .unwrap();
            let capture =
                PhotographRequest::inspection(ProcessingParameters::source_inspection(ev).unwrap())
                    .unwrap();
            let demand = Demand::new(source.clone(), frame, frame.output, capture, target);
            ImageRequest::native(&demand, TextureMapping::IDENTITY, frame.output)
        };
        let settings = Settings::default();
        let original = request(&source, 0., settings.target);
        let state = RefCell::new(Some(()));
        let repaints = Arc::new(AtomicUsize::new(0));
        let counter = repaints.clone();
        let mut app = TestApplication::new(&state, move || {
            counter.fetch_add(1, Ordering::Relaxed);
        });
        let executor = app.access().executor();
        let wait = Duration::from_secs(30);

        assert!(
            panel
                .show(&original, settings, &executor)
                .unwrap()
                .is_none()
        );
        app.run_until(wait, |_| repaints.load(Ordering::Relaxed) == 1);
        let held = panel.show(&original, settings, &executor).unwrap().unwrap();
        let first = panel.trace().unwrap().clone();
        let before = crate::editor::tests::trace_pixels(device, queue, &first);
        assert!(before.iter().any(|pixel| *pixel != [0.; 4]));

        // Delay only the prior submission's completion notification, so several
        // changes can arrive while no replacement may start.
        let (completion, finish) = Completion::pending();
        panel.submitted = completion;
        let latest = request(&source, 1., settings.target);
        for ev in [-1., 0.5, 1.] {
            let edited = request(&source, ev, settings.target);
            assert!(panel.show(&edited, settings, &executor).unwrap().is_some());
            app.pump();
            assert!(panel.status(&edited, settings).is_none());
            assert_eq!(panel.trace(), Some(&first));
        }
        assert_eq!(repaints.load(Ordering::Relaxed), 1);
        finish();
        app.run_until(wait, |_| repaints.load(Ordering::Relaxed) == 2);
        panel.show(&latest, settings, &executor).unwrap().unwrap();
        assert_eq!(panel.status(&latest, settings), Some(Ok(())));
        assert_eq!(panel.reductions, 2);
        let after = crate::editor::tests::trace_pixels(device, queue, panel.trace().unwrap());
        assert!(before != after);
        assert_eq!(
            crate::editor::tests::trace_pixels(device, queue, &first),
            before
        );
        drop(held);

        let luma = Settings {
            plot: Plot::Luma,
            ..settings
        };
        assert!(panel.show(&latest, luma, &executor).unwrap().is_some());
        assert!(panel.pending.is_none());
        assert!(
            panel
                .show(&request(&other, 1., settings.target), settings, &executor)
                .unwrap()
                .is_none()
        );
        panel.clear();
        // Hiding withdraws the waiter but does not permit the next request
        // to jump ahead of the outstanding submission on re-opening.
        let (completion, finish) = Completion::pending();
        panel.submitted = completion;
        panel.show(&latest, settings, &executor).unwrap();
        app.pump();
        panel.clear();
        assert!(panel.trace().is_none() && panel.pending.is_none());
        assert!(
            panel
                .show(&original, settings, &executor)
                .unwrap()
                .is_none()
        );
        app.pump();
        assert_eq!(repaints.load(Ordering::Relaxed), 2);
        finish();
        app.run_until(wait, |_| repaints.load(Ordering::Relaxed) == 3);
        panel.show(&original, settings, &executor).unwrap().unwrap();
        assert_eq!(panel.reductions, 3);
        assert_eq!(panel.status(&original, settings), Some(Ok(())));
        let target = OutputTarget::Srgb;
        assert!(
            panel
                .show(
                    &request(&source, 0., target),
                    Settings { target, ..settings },
                    &executor
                )
                .unwrap()
                .is_none()
        );
    }
}
