//! Document-scoped Analyze fits and photo predictions reusable by Auto Orient.
#[cfg(test)]
use super::Editor;
use super::{Document, GpuHandles, activity::Reporter, analysis, roll_fit};
use crate::{
    cancellation::Cancellation,
    evaluation,
    flat_field::FlatField,
    geometry::Orientation,
    gpu::submission::Queue,
    processing::{Calibration, InputInterpretation, Negative, NegativeInput},
    project::SourceId,
    source::SourceKey,
    spatial_metadata::Metadata,
};
use futures_util::{
    FutureExt,
    future::{LocalBoxFuture, Shared},
};
use std::{
    cell::RefCell,
    collections::HashMap,
    rc::{Rc, Weak},
    sync::Arc,
};

type SourceKeys = Vec<(SourceId, Option<SourceKey>)>;

fn source_keys(document: &Document) -> SourceKeys {
    let mut sources: Vec<_> = document
        .project
        .source_ids()
        .map(|id| (id, document.source_key(id).ok()))
        .collect();
    sources.sort_unstable_by_key(|(id, _)| id.0);
    sources
}

#[derive(Clone, PartialEq)]
struct Basis {
    interpretation: Negative<Option<Calibration>>,
    scan: Orientation,
    field: Option<Arc<FlatField>>,
    sources: SourceKeys,
    regions: Arc<Metadata>,
}

impl Basis {
    fn new(document: &Document) -> Option<Self> {
        let input = &document.project.input;
        let InputInterpretation::Negative(interpretation) = input.interpretation() else {
            return None;
        };
        Some(Self {
            interpretation,
            scan: input.scan_orientation(),
            field: input.flat_field().map(|settings| settings.map.clone()),
            sources: source_keys(document),
            regions: document.spatial_metadata.clone(),
        })
    }

    fn with_fit(&self, negative: NegativeInput) -> Self {
        let mut basis = self.clone();
        basis.interpretation.kind = negative.kind;
        basis
    }

    fn for_fit(mut self) -> Self {
        // The fit measures a fresh reference, independent of the installed base.
        self.interpretation.calibration = None;
        self
    }
}

#[derive(Clone, PartialEq)]
struct Input {
    basis: Basis,
    areas: roll_fit::Approved,
}

pub(super) type Turns = HashMap<SourceId, Orientation>;

type ResultEstimate = Result<Option<Arc<roll_fit::Estimate>>, String>;
type Work = LocalBoxFuture<'static, ResultEstimate>;
struct Flight {
    work: Shared<Work>,
    stop: Cancellation,
}

impl Flight {
    async fn wait(self: Rc<Self>, cancelled: &Cancellation) -> ResultEstimate {
        let result = futures_lite::future::or(
            async {
                cancelled.wait().await;
                None
            },
            async { Some(self.work.clone().await) },
        )
        .await;
        if let Some(result) = result {
            return result;
        }
        if Rc::strong_count(&self) == 1 {
            self.stop.cancel();
            // Explicit Cancel retains ownership through cleanup if no peer is waiting.
            let _ = self.work.clone().await;
        }
        Ok(None)
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

#[cfg(test)]
type Programmed = futures_channel::oneshot::Receiver<Result<Turns, String>>;

#[derive(Default)]
struct State {
    ready: Option<(Input, Arc<roll_fit::Estimate>)>,
    pending: Vec<(Input, Weak<Flight>)>,
    sources: Option<SourceKeys>,
    generation: u64,
    photos: roll_fit::PhotoCache,
    #[cfg(test)]
    programmed: Option<Programmed>,
}

impl State {
    fn capture_photos(&mut self, sources: &SourceKeys) -> roll_fit::PhotoCache {
        if self.sources.is_none() {
            self.sources = Some(sources.clone());
        }
        self.photos.capture(sources.iter().map(|(id, _)| *id))
    }
}

#[derive(Default)]
pub(super) struct Analysis {
    state: Rc<RefCell<State>>,
}

#[derive(Clone)]
pub(super) struct Access(Rc<RefCell<State>>);

impl Analysis {
    pub(super) fn retain(&self, document: &Document) {
        let sources = Basis::new(document).map(|basis| basis.sources);
        let mut state = self.state.borrow_mut();
        if sources == state.sources {
            return;
        }
        state.ready = None;
        state.pending.clear();
        state.generation += 1;
        let previous = state.sources.take();
        state.photos.retain(|id| {
            let key = |sources: &Option<SourceKeys>| {
                sources.as_ref().and_then(|sources| {
                    sources
                        .iter()
                        .find(|(source, _)| id == *source)
                        .map(|(_, key)| key.clone())
                })
            };
            key(&sources).is_some_and(|next| Some(next) == key(&previous))
        });
        state.sources = sources;
    }

    pub(super) fn access(&self) -> Access {
        Access(self.state.clone())
    }
}

impl Access {
    pub(super) async fn estimate(
        &self,
        request: roll_fit::Request,
        evaluation: evaluation::Context,
        queue: Queue,
        resources: roll_fit::Resources,
        cancelled: &Cancellation,
        progress: Option<Reporter>,
    ) -> ResultEstimate {
        if cancelled.is_cancelled() {
            return Ok(None);
        }
        roll_fit::verify(&request).map_err(|error| error.to_string())?;
        let basis = Basis::new(&request.document).ok_or("photo analysis requires Film input")?;
        let mut areas = request.areas.clone();
        areas.entries.sort_unstable_by_key(|entry| entry.source.0);
        let input = Input {
            basis: basis.for_fit(),
            areas,
        };
        self.flight(input, request, evaluation, queue, resources, progress)
            .wait(cancelled)
            .await
    }

    fn flight(
        &self,
        input: Input,
        request: roll_fit::Request,
        evaluation: evaluation::Context,
        queue: Queue,
        resources: roll_fit::Resources,
        progress: Option<Reporter>,
    ) -> Rc<Flight> {
        let mut state = self.0.borrow_mut();
        if let Some((known, estimate)) = &state.ready
            && known.areas == input.areas
            && (known.basis == input.basis
                || known.basis.with_fit(estimate.negative()) == input.basis)
        {
            return Rc::new(Flight {
                work: futures_util::future::ready(Ok(Some(estimate.clone())))
                    .boxed_local()
                    .shared(),
                stop: Cancellation::default(),
            });
        }
        state.pending.retain(|(_, flight)| {
            flight
                .upgrade()
                .is_some_and(|flight| !flight.stop.is_cancelled())
        });
        if let Some(flight) = state
            .pending
            .iter()
            .find(|(known, _)| known == &input)
            .and_then(|(_, flight)| flight.upgrade())
        {
            return flight;
        }
        let owner = Rc::downgrade(&self.0);
        let key = input.clone();
        let generation = state.generation;
        let photos = state.capture_photos(&input.basis.sources);
        let stop = Cancellation::default();
        let worker_stop = stop.clone();
        let work = async move {
            let stop = worker_stop;
            let Some(fit) = roll_fit::Fit::acquire(evaluation, queue, request, resources, &stop)
                .await
                .map_err(|error| error.to_string())?
            else {
                return Ok(None);
            };
            let estimate = fit
                .run_with_cache(photos, stop.clone(), move |done, total| {
                    if let Some(progress) = &progress {
                        progress.progress(done, total);
                    }
                })
                .await
                .map_err(|error| error.to_string())?
                .map(Arc::new);
            if let Some(estimate) = &estimate
                && let Some(owner) = owner.upgrade()
            {
                let mut owner = owner.borrow_mut();
                if owner.generation == generation && !stop.is_cancelled() {
                    owner.ready = Some((key, estimate.clone()));
                }
            }
            Ok(estimate)
        }
        .boxed_local()
        .shared();
        let flight = Rc::new(Flight { work, stop });
        state.pending.push((input, Rc::downgrade(&flight)));
        flight
    }

    async fn turns(
        &self,
        document: Document,
        negative: NegativeInput,
        gpu: GpuHandles,
        resources: roll_fit::Resources,
        cancelled: &Cancellation,
        progress: Option<Reporter>,
    ) -> Result<Turns, String> {
        let cache = self.0.borrow_mut().capture_photos(&source_keys(&document));
        let areas = roll_fit::assemble_review(&document, || cancelled.is_cancelled(), |_, _| {})
            .map_err(|error| error.to_string())?
            .ok_or("photo analysis cancelled")?;
        let roll = roll_fit::CapturedRoll::acquire(
            gpu.evaluation,
            gpu.queue,
            roll_fit::Request { document, areas },
            resources,
            cancelled,
        )
        .await
        .map_err(|error| error.to_string())?
        .ok_or("photo analysis cancelled")?;
        let photos = roll
            .run_photos(cache, negative, cancelled, move |done, total| {
                if let Some(progress) = &progress {
                    progress.progress(done, total);
                }
            })
            .await
            .map_err(|error| error.to_string())?
            .ok_or("photo analysis cancelled")?;
        Ok(photos.poses)
    }
}

impl analysis::Inputs {
    pub(super) async fn photo_turns(
        self,
        document: Document,
        negative: NegativeInput,
        cancelled: &Cancellation,
        progress: Option<Reporter>,
    ) -> Result<Turns, String> {
        #[cfg(test)]
        {
            let programmed = self.photo_analysis.0.borrow_mut().programmed.take();
            if let Some(programmed) = programmed {
                return programmed
                    .await
                    .map_err(|_| "programmed photo analysis retired")?;
            }
        }
        let gpu = self.gpu.ok_or("photo analysis is unavailable")?;
        let resources = roll_fit::Resources {
            correction: self
                .correction
                .resolve(document.project.input.flat_field())?,
            #[cfg(test)]
            hold_correction: None,
            sources: self.sources.ok_or("photo analysis is unavailable")?,
            sampling_inputs: self.sampling_inputs,
        };
        self.photo_analysis
            .turns(document, negative, gpu, resources, cancelled, progress)
            .await
    }
}

#[cfg(test)]
impl Editor {
    pub(super) fn program_photo_turns(
        &mut self,
    ) -> futures_channel::oneshot::Sender<Result<Turns, String>> {
        let (send, receive) = futures_channel::oneshot::channel();
        self.document
            .photos
            .photo_analysis
            .state
            .borrow_mut()
            .programmed = Some(receive);
        send
    }
}
#[cfg(all(test, target_os = "macos"))]
mod tests;
