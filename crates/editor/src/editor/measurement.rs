use super::editing::{
    ProjectEdit,
    session::{PhotoTarget, Writer},
};
use super::*;
use crate::{cancellation::Cancellation, coverage::Coverage};
use std::future::Future;

pub(super) mod query;
#[cfg(test)]
pub(super) mod testing;
#[cfg(test)]
mod tests;

/// Installed services can arrive after the initial visit. Capture their current
/// handles only when the measurement starts, not on each inspector pass.
#[derive(Clone)]
pub(super) struct Services(std::rc::Rc<std::cell::RefCell<Resources>>);

#[derive(Clone)]
pub(super) struct Resources {
    pub correction: correction::Handle,
    pub captures: Option<Arc<dyn crate::capture::CaptureProvider>>,
    pub gpu: Option<GpuHandles>,
}

impl Services {
    pub(super) fn current(&self) -> Resources {
        self.0.borrow().clone()
    }

    pub(super) fn new(
        correction: correction::Handle,
        captures: Option<Arc<dyn crate::capture::CaptureProvider>>,
        gpu: Option<GpuHandles>,
    ) -> Self {
        Self(std::rc::Rc::new(std::cell::RefCell::new(Resources {
            correction,
            captures,
            gpu,
        })))
    }

    pub(super) fn install(
        &self,
        correction: correction::Handle,
        captures: Option<Arc<dyn crate::capture::CaptureProvider>>,
        gpu: Option<GpuHandles>,
    ) {
        self.0.replace(Resources {
            correction,
            captures,
            gpu,
        });
    }

    pub(super) fn inputs(
        &self,
        photo: viewer::PhotoHandle,
        reader: editing::session::Reader,
    ) -> (source::Access, Option<GpuHandles>) {
        let resources = self.0.borrow();
        (
            source::Access::new(
                photo,
                reader,
                resources.captures.clone(),
                resources.correction.clone(),
            ),
            resources.gpu.clone(),
        )
    }
}

pub(super) fn query_gpu(capture: Option<&GpuHandles>) -> Result<&GpuHandles, Error> {
    capture.ok_or_else(|| Error::Gpu("image-query services unavailable".into()))
}

/// The selection and measurement dependencies of a single photographic visit.
pub(super) struct Visit {
    pub picker: std::rc::Rc<picking::Picker>,
    pub viewer: viewer::PhotoHandle,
    pub writer: Writer,
    pub services: Services,
    #[cfg(test)]
    pub gate: std::rc::Rc<std::cell::RefCell<Option<testing::Gate>>>,
}

impl Visit {
    /// Opening a picker only installs a tool. Submission starts the edit synchronously,
    /// so another edit before the waiting task resumes wins.
    pub(super) fn pick<'s>(
        &self,
        cx: &context::Context<'s>,
        display: picking::Display,
        label: &'static str,
        target: Option<PhotoTarget>,
    ) -> impl Future<Output = Option<(Coverage, ProjectEdit)>> + use<'s> {
        let writer = self.writer.clone();
        let pick = self.picker.pick_with(cx, display, move |region| {
            (region, writer.begin(label, target), writer)
        });
        let cx = cx.clone();
        async move {
            let (region, edit, writer) = pick.await?;
            match edit {
                Ok(edit) if writer.owns(&edit) => Some((region, edit)),
                Ok(_) => None,
                Err(error) => {
                    cx.status(error.to_string());
                    None
                }
            }
        }
    }

    pub(super) async fn measure<T: Send + 'static>(
        &self,
        cx: &context::Context<'_>,
        display: picking::Display,
        (region, edit): (Coverage, ProjectEdit),
        sample: impl FnOnce(
            &GpuHandles,
            &source::Context,
            Coverage,
            &dyn Fn() -> bool,
        ) -> Result<T, Error>
        + Send
        + 'static,
    ) -> Option<(T, ProjectEdit)> {
        #[cfg(test)]
        let gate = self.gate.borrow().clone();
        let value = run(cx, display.label, async move {
            let (source, gpu) = self
                .services
                .inputs(self.viewer.clone(), self.writer.reader());
            let context = source.capture()?.await?;
            query(
                #[cfg(test)]
                gate,
                move |cancelled| {
                    let gpu = query_gpu(gpu.as_ref())?;
                    sample(gpu, &context, region, &|| cancelled.is_cancelled())
                },
            )
            .await
        })
        .await?;
        // Film edits belong to the roll, but the pick belongs to this visit.
        (self.viewer.is_live() && self.writer.owns(&edit)).then_some((value, edit))
    }
}

/// Await photographic work with cancellable measurement feedback, independently of selection.
pub(super) async fn run<T>(
    cx: &context::Context<'_>,
    label: &str,
    work: impl Future<Output = Result<T, String>>,
) -> Option<T> {
    let activity = cx.activity(
        ActivityOptions::new(format!("Measuring {label}…"))
            .modal()
            .cancellable(
                "Cancel measurement",
                "Cancelling measurement…",
                Cancellation::default(),
            ),
    )?;
    let stopped = async {
        activity.cancelled().await;
        None
    };
    let result = futures_lite::future::or(stopped, async { Some(work.await) }).await;
    drop(activity);
    if let Some(Err(error)) = &result {
        cx.status(error);
    }
    result.and_then(Result::ok)
}

/// Execute the captured synchronous measurement off the UI thread.
pub(super) async fn query<T: Send + 'static>(
    #[cfg(test)] gate: Option<testing::Gate>,
    work: impl FnOnce(Cancellation) -> Result<T, Error> + Send + 'static,
) -> Result<T, String> {
    crate::background::run(move |cancelled| {
        #[cfg(test)]
        if let Some(gate) = &gate
            && !gate.is_after_work()
        {
            gate.wait(cancelled.clone())?;
        }
        let result = work(cancelled.clone()).map_err(|error| error.to_string());
        #[cfg(test)]
        if let Some(gate) = &gate
            && gate.is_after_work()
        {
            gate.wait(cancelled)?;
        }
        result
    })
    .await
    .map_err(|_| "Measurement worker panicked".to_owned())?
}

#[cfg(test)]
impl Editor {
    pub(super) fn measurement_pending(&self) -> bool {
        self.activities.any(|view| {
            view.title.starts_with("Measuring ") || view.title == "Cancelling measurement…"
        })
    }
}
