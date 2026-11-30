use std::{
    cell::Cell,
    rc::{Rc, Weak},
    sync::Arc,
    time::Duration,
};

use async_executor::Task;
use async_io::Timer;
use winit::window::Window;

use crate::{Error, application::UiContext, color::OutputTarget, platform::presentation::Output};

pub(in crate::platform) struct NativePresentation {
    watch: Option<SurfaceWatch>,
}

impl NativePresentation {
    pub(in crate::platform) fn new() -> Self {
        Self { watch: None }
    }

    pub(in crate::platform) fn initial_output(&self) -> Output {
        super::SRGB_PATH
    }

    pub(in crate::platform) fn configure(
        &self,
        _surface: &wgpu::Surface<'_>,
        _previous: Option<Output>,
        _output: Output,
    ) -> Result<(), Error> {
        Ok(())
    }

    pub(in crate::platform) fn invalidate(&mut self) {
        if let Some(watch) = &self.watch {
            watch.path.set(None);
        }
    }

    pub(in crate::platform) fn output<A>(
        &mut self,
        window: &Arc<Window>,
        surface: &Rc<wgpu::Surface<'static>>,
        adapter: &wgpu::Adapter,
        requested: OutputTarget,
        tasks: &UiContext<'_, A>,
    ) -> Output {
        if requested == OutputTarget::Srgb {
            self.watch = None;
            return super::SRGB_PATH;
        }

        let surface_ref = Rc::downgrade(surface);
        if self
            .watch
            .as_ref()
            .is_none_or(|watch| !watch.surface.ptr_eq(&surface_ref))
        {
            self.watch = Some(SurfaceWatch::new(window, surface_ref, adapter, tasks));
        }
        let watch = self.watch.as_ref().unwrap();
        watch.path.get().unwrap_or_else(|| {
            let path = super::query_extended_path(surface, adapter);
            watch.path.set(Some(path));
            path
        })
    }
}

struct SurfaceWatch {
    surface: Weak<wgpu::Surface<'static>>,
    path: Rc<Cell<Option<Output>>>,
    _task: Option<Task<()>>,
}

impl SurfaceWatch {
    fn new<A>(
        window: &Arc<Window>,
        surface: Weak<wgpu::Surface<'static>>,
        adapter: &wgpu::Adapter,
        tasks: &UiContext<'_, A>,
    ) -> Self {
        let window = Arc::downgrade(window);
        let adapter = adapter.clone();
        let path = Rc::new(Cell::new(None));
        let observed_path = path.clone();
        let observed_surface = surface.clone();
        let task = tasks.spawn(move |_| {
            watch_path(
                Duration::from_secs(1),
                observed_path,
                move || {
                    let surface = observed_surface.upgrade()?;
                    Some(super::query_extended_path(&surface, &adapter))
                },
                move || {
                    if let Some(window) = window.upgrade() {
                        window.request_redraw();
                    }
                },
            )
        });
        // Only the owning window retains the surface; only this watch can publish its path.
        Self {
            surface,
            path,
            _task: task,
        }
    }
}

async fn watch_path(
    delay: Duration,
    path: Rc<Cell<Option<Output>>>,
    mut query: impl FnMut() -> Option<Output>,
    mut changed: impl FnMut(),
) {
    loop {
        Timer::after(delay).await;
        let Some(current) = query() else { break };
        if path.replace(Some(current)) != Some(current) {
            changed();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, sync::mpsc, time::Instant};

    use super::*;
    use crate::application::Application;

    #[test]
    fn idle_executor_publishes_only_a_changed_path_and_stops_when_the_query_ends() {
        let initial = super::super::SRGB_PATH;
        let extended = super::super::sc_rgb_output(200.);
        let path = Rc::new(Cell::new(Some(initial)));
        let mut replies = [initial, extended, extended].into_iter();
        let changes = Cell::new(0);
        let finished = Cell::new(false);
        let state = RefCell::new(Some(()));
        let (wake, ready) = mpsc::channel();
        let mut application = Application::new(
            move || {
                let _ = wake.send(());
            },
            || {},
        );
        let _task = application
            .access(&state)
            .spawn(|_| async {
                watch_path(
                    Duration::from_millis(2),
                    path.clone(),
                    || replies.next(),
                    || {
                        assert_eq!(path.get(), Some(extended));
                        changes.set(changes.get() + 1);
                    },
                )
                .await;
                finished.set(true);
            })
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        while !finished.get() {
            ready
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("the timer must wake the idle application executor");
            application.drive();
        }
        assert_eq!(changes.get(), 1);
    }
}
