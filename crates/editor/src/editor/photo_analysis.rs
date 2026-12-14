//! Document-scoped Analyze fits and photo predictions reusable by Auto Orient.
use super::{Document, Editor, activity::Reporter, roll_fit};
use crate::{
    cancellation::Cancellation,
    evaluation,
    flat_field::FlatField,
    geometry::Orientation,
    gpu::submission::Queue,
    processing::{FilmInterpretation, InputInterpretation, Inversion, NegativeInput},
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

#[derive(Clone, PartialEq)]
struct Basis {
    interpretation: FilmInterpretation,
    scan: Orientation,
    field: Option<Arc<FlatField>>,
    sources: SourceKeys,
    regions: Arc<Metadata>,
}

impl Basis {
    fn new(
        document: &Document,
        initialization: &crate::photo_acquisition::Initialization,
    ) -> Option<Self> {
        let input = &document.project.input;
        let InputInterpretation::Film(interpretation) = input.interpretation() else {
            return None;
        };
        let mut sources: Vec<_> = document
            .project
            .source_ids()
            .map(|id| (id, document.source_key_with(id, initialization).ok()))
            .collect();
        sources.sort_unstable_by_key(|(id, _)| id.0);
        Some(Self {
            interpretation,
            scan: input.scan_orientation(),
            field: input.flat_field().map(|settings| settings.map.clone()),
            sources,
            regions: document.spatial_metadata.clone(),
        })
    }

    fn with_fit(&self, negative: NegativeInput) -> Self {
        let mut basis = self.clone();
        let FilmInterpretation::Negative {
            dmin,
            gamma_balance,
            ..
        } = &mut basis.interpretation;
        *dmin = Some(negative.calibration.dmin);
        *gamma_balance = negative.gamma_balance;
        basis
    }

    fn for_fit(mut self) -> Self {
        // Fit always measures film base from rebate; the installed value is not a prior.
        let FilmInterpretation::Negative { dmin, .. } = &mut self.interpretation;
        *dmin = None;
        self
    }
}

#[derive(Clone, PartialEq)]
struct Input {
    basis: Basis,
    areas: roll_fit::Approved,
}

pub(super) struct Turns {
    pub poses: HashMap<SourceId, Orientation>,
    basis: Basis,
}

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
pub(super) type TurnWork = LocalBoxFuture<'static, Result<Turns, String>>;
#[cfg(test)]
type Programmed =
    futures_channel::oneshot::Receiver<Result<HashMap<SourceId, Orientation>, String>>;

#[derive(Default)]
struct State {
    ready: Option<(Input, Arc<roll_fit::Estimate>)>,
    pending: Vec<(Input, Weak<Flight>)>,
    sources: Option<SourceKeys>,
    generation: u64,
    photos: roll_fit::PhotoCache,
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
    #[cfg(test)]
    programmed: Option<Programmed>,
}

#[derive(Clone)]
pub(super) struct Access(Rc<RefCell<State>>);

impl Analysis {
    pub(super) fn retain(
        &self,
        document: &Document,
        init: &crate::photo_acquisition::Initialization,
    ) {
        let sources = Basis::new(document, init).map(|basis| basis.sources);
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
        let basis = Basis::new(&request.document, &resources.initialization)
            .ok_or("photo analysis requires Film input")?;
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
                || known.basis.with_fit(estimate.negative()).for_fit() == input.basis)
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
}

impl Editor {
    pub(super) fn auto_orient_inversion(&self) -> Option<NegativeInput> {
        self.document
            .project
            .input
            .negative_input()
            .filter(|&negative| Inversion::new(negative).is_ok())
    }

    pub(super) fn prepare_photo_turns(
        &mut self,
        cancelled: Cancellation,
        progress: Option<Reporter>,
    ) -> Option<TurnWork> {
        let negative = self.auto_orient_inversion()?;
        let document = self.document.capture();
        let initialization = self.document.initialization.clone();
        let mut basis = Basis::new(&document, &initialization)?;
        #[cfg(test)]
        if let Some(programmed) = self.document.photo_analysis.programmed.take() {
            return Some(
                async move {
                    let poses = programmed
                        .await
                        .map_err(|_| "programmed photo analysis retired")??;
                    Ok(Turns { poses, basis })
                }
                .boxed_local(),
            );
        }
        let services = self.source_services.as_ref()?;
        let evaluation = services.evaluation.clone();
        let queue = services.queue.clone();
        let resources = roll_fit::Resources {
            correction: self.correction(),
            #[cfg(test)]
            hold_correction: None,
            sources: self.source_provider()?,
            sampling_inputs: self.document.sampling_inputs.access(),
            initialization,
        };
        let cache = self
            .document
            .photo_analysis
            .state
            .borrow_mut()
            .capture_photos(&basis.sources);
        Some(
            async move {
                let areas =
                    roll_fit::assemble_review(&document, || cancelled.is_cancelled(), |_, _| {})
                        .map_err(|error| error.to_string())?
                        .ok_or("photo analysis cancelled")?;
                let roll = roll_fit::CapturedRoll::acquire(
                    evaluation,
                    queue,
                    roll_fit::Request { document, areas },
                    resources,
                    &cancelled,
                )
                .await
                .map_err(|error| error.to_string())?
                .ok_or("photo analysis cancelled")?;
                basis.sources = roll
                    .source_keys()
                    .map(|(id, key)| (id, Some(key)))
                    .collect();
                basis.sources.sort_unstable_by_key(|(id, _)| id.0);
                let photos = roll
                    .run_photos(cache, negative, &cancelled, move |done, total| {
                        if let Some(progress) = &progress {
                            progress.progress(done, total);
                        }
                    })
                    .await
                    .map_err(|error| error.to_string())?
                    .ok_or("photo analysis cancelled")?;
                Ok(Turns {
                    poses: photos.poses,
                    basis,
                })
            }
            .boxed_local(),
        )
    }

    pub(super) fn photo_turns_current(&self, turns: &Turns) -> bool {
        Basis::new(&self.document.capture(), &self.document.initialization)
            .is_some_and(|basis| basis == turns.basis)
    }

    #[cfg(test)]
    pub(super) fn program_photo_turns(
        &mut self,
    ) -> futures_channel::oneshot::Sender<Result<HashMap<SourceId, Orientation>, String>> {
        let (send, receive) = futures_channel::oneshot::channel();
        self.document.photo_analysis.programmed = Some(receive);
        send
    }
}
#[cfg(all(test, target_os = "macos"))]
mod tests;
