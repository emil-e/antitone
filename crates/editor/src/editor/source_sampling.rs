//! Document-owned source sample grids for region detection and fitting.
use super::{Document, GpuHandles};
use crate::{
    Error, background,
    cancellation::Cancellation,
    capture::{CaptureKey, CaptureProvider, Priority},
    geometry::Orientation,
    photo_acquisition::{PhotoFacts, Photos},
    project::PhotoId,
    scan::{AnalysisInput, LoadedCapture},
    source_recipe::SourceRecipe,
};
use futures_util::{
    FutureExt,
    future::{BoxFuture, Shared, WeakShared},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
};

#[derive(Clone)]
pub(super) struct SourceSamples {
    pub key: CaptureKey,
    pub camera_to_ap1: glam::DMat3,
    pub grid: Arc<AnalysisInput>,
    pub photo_grid: Arc<AnalysisInput>,
    /// Capture pose, independent of the current crop or edited orientation.
    pub capture_orientation: Option<Orientation>,
}

struct Slot {
    facts: Arc<PhotoFacts>,
    samples: Option<SourceSamples>,
}

impl Slot {
    fn accepts(&self, key: &CaptureKey) -> bool {
        &self.facts.file == key.file() && self.facts.info().is_ok_and(|info| info == key.info())
    }
}

type LoadSamples = BoxFuture<'static, Result<Option<SourceSamples>, Error>>;

#[derive(Default)]
struct State {
    slots: HashMap<PhotoId, Slot>,
    // Only waiters own live work. Dropping the last one retires its provider demand.
    pending: Vec<(CaptureKey, WeakShared<LoadSamples>)>,
}

impl State {
    fn get(&self, id: PhotoId, key: &CaptureKey) -> Option<&SourceSamples> {
        self.slots
            .get(&id)?
            .samples
            .as_ref()
            .filter(|samples| samples.key == *key)
    }

    fn request(
        &mut self,
        key: &CaptureKey,
        provider: Arc<dyn CaptureProvider>,
        gpu: Option<GpuHandles>,
    ) -> Shared<LoadSamples> {
        self.pending
            .retain(|(_, flight)| flight.upgrade().is_some());
        if let Some(flight) = self
            .pending
            .iter()
            .find(|(known, _)| known == key)
            .and_then(|(_, flight)| flight.upgrade())
        {
            return flight;
        }
        let flight = load_samples(key.clone(), provider, gpu).boxed().shared();
        self.pending
            .push((key.clone(), flight.downgrade().expect("new sample capture")));
        flight
    }
}

pub(super) struct SamplingInputs {
    state: Arc<Mutex<State>>,
    gpu: Arc<Mutex<Option<GpuHandles>>>,
}

impl SamplingInputs {
    pub fn for_document(document: &Document, gpu: Option<GpuHandles>) -> Self {
        let inputs = Self {
            state: Arc::default(),
            gpu: Arc::new(Mutex::new(gpu)),
        };
        inputs.retain(document);
        inputs
    }

    pub fn set_gpu(&self, gpu: Option<GpuHandles>) {
        *self.gpu.lock().unwrap() = gpu;
    }

    #[cfg(test)]
    pub fn fixture(document: &Document) -> Self {
        Self::for_document(document, Some(fixture_gpu()))
    }

    pub fn access(&self) -> Sampler {
        Sampler {
            retained: Arc::downgrade(&self.state),
            gpu: self.gpu.clone(),
        }
    }

    pub fn retain(&self, document: &Document) {
        let mut live: HashMap<_, _> = document
            .project
            .photos
            .iter()
            .map(|source| {
                (
                    source.id,
                    Slot {
                        facts: document.photo_facts(source),
                        samples: None,
                    },
                )
            })
            .collect();

        let mut state = self.state.lock().unwrap();
        for (id, slot) in &mut live {
            let previous = state
                .slots
                .get_mut(id)
                .and_then(|previous| previous.samples.take());
            slot.samples = previous.filter(|samples| slot.accepts(&samples.key));
        }
        state.slots = live;
    }

    #[cfg(test)]
    pub fn get(&self, id: PhotoId, key: &CaptureKey) -> Option<Arc<AnalysisInput>> {
        Some(self.state.lock().unwrap().get(id, key)?.grid.clone())
    }

    #[cfg(test)]
    pub fn insert(&self, id: PhotoId, key: CaptureKey, grid: Arc<AnalysisInput>) {
        let source = SourceRecipe::from_key(&key);
        assert_eq!(grid.area(), source.area());
        self.access().record(
            id,
            SourceSamples {
                key,
                camera_to_ap1: source.transforms().unity,
                photo_grid: grid.clone(),
                grid,
                capture_orientation: None,
            },
        );
    }

    #[cfg(test)]
    pub fn evict_all(&self) {
        for slot in self.state.lock().unwrap().slots.values_mut() {
            slot.samples = None;
        }
    }

    #[cfg(test)]
    pub fn retained_bytes(&self) -> u64 {
        let state = self.state.lock().unwrap();
        let mut seen = std::collections::HashSet::new();
        state
            .slots
            .values()
            .filter_map(|slot| slot.samples.as_ref())
            .flat_map(|samples| [&samples.grid, &samples.photo_grid])
            .filter(|grid| seen.insert(Arc::as_ptr(grid)))
            .map(|grid| grid.retained_bytes())
            .sum()
    }
}

/// A captured caller can supply valid samples even if its document stops retaining them.
#[derive(Clone)]
pub(super) struct Sampler {
    retained: Weak<Mutex<State>>,
    gpu: Arc<Mutex<Option<GpuHandles>>>,
}

#[cfg(test)]
fn fixture_gpu() -> GpuHandles {
    GpuHandles {
        evaluation: super::tests::fixture_evaluation().clone(),
        queue: super::tests::fixture_gpu().1.clone(),
    }
}

#[cfg(test)]
impl Default for Sampler {
    fn default() -> Self {
        Self {
            retained: Weak::new(),
            gpu: Arc::new(Mutex::new(Some(fixture_gpu()))),
        }
    }
}

impl Sampler {
    pub async fn acquire(
        &self,
        document: &Document,
        id: PhotoId,
        captures: Arc<dyn CaptureProvider>,
        cancelled: &Cancellation,
    ) -> Result<Option<SourceSamples>, Error> {
        if cancelled.is_cancelled() {
            return Ok(None);
        }
        let gpu = self.gpu.lock().unwrap().clone();
        let facts = document.photo_facts(document.project.photo(id)?);
        let photos = Photos { captures };
        let key = futures_lite::future::or(
            async {
                cancelled.wait().await;
                Ok(None)
            },
            async {
                photos
                    .capture_key(&document.capture_path(id)?, &facts)
                    .await
                    .map(Some)
            },
        )
        .await?;
        let Some(key) = key else {
            return Ok(None);
        };
        let flight = if let Some(retained) = self.retained.upgrade() {
            let mut state = retained.lock().unwrap();
            if let Some(samples) = state.get(id, &key) {
                return Ok((!cancelled.is_cancelled()).then(|| SourceSamples {
                    key,
                    ..samples.clone()
                }));
            }
            state.request(&key, photos.captures, gpu)
        } else {
            load_samples(key.clone(), photos.captures, gpu)
                .boxed()
                .shared()
        };
        // Keep the flight joinable until the first live waiter publishes its grids.
        let samples = futures_lite::future::or(
            async {
                cancelled.wait().await;
                Ok(None)
            },
            flight.clone(),
        )
        .await?;
        Ok(samples
            .filter(|_| !cancelled.is_cancelled())
            .map(|samples| self.record(id, SourceSamples { key, ..samples })))
    }

    fn record(&self, id: PhotoId, samples: SourceSamples) -> SourceSamples {
        let Some(retained) = self.retained.upgrade() else {
            return samples;
        };
        let mut state = retained.lock().unwrap();
        // The current slot admits compatible results across unrelated edits, but
        // a result for a removed or changed source can only go to its caller.
        let Some(slot) = state
            .slots
            .get_mut(&id)
            .filter(|slot| slot.accepts(&samples.key))
        else {
            return samples;
        };
        if let Some(existing) = slot
            .samples
            .as_ref()
            .filter(|existing| existing.key == samples.key)
        {
            return SourceSamples {
                key: samples.key,
                ..existing.clone()
            };
        }
        slot.samples = Some(samples.clone());
        samples
    }
}

async fn load_samples(
    key: CaptureKey,
    provider: Arc<dyn CaptureProvider>,
    gpu: Option<GpuHandles>,
) -> Result<Option<SourceSamples>, Error> {
    let gpu = gpu.ok_or_else(|| Error::Gpu("GPU resources unavailable for analysis".into()))?;
    let native = provider
        .load_capture(key.clone(), Priority::Foreground)
        .await?;
    capture_grids(
        key,
        native,
        gpu,
        #[cfg(test)]
        |_| {},
    )
    .await
}

async fn capture_grids(
    key: CaptureKey,
    native: Arc<LoadedCapture>,
    gpu: GpuHandles,
    #[cfg(test)] entering: impl FnOnce(&Cancellation) + Send + 'static,
) -> Result<Option<SourceSamples>, Error> {
    background::run(move |stop| {
        #[cfg(test)]
        entering(&stop);
        if stop.is_cancelled() {
            return Ok(None);
        }
        let source = SourceRecipe::from_key(&key);
        let light = source.original(&native, None)?;
        let Some((grid, photo_grid)) = AnalysisInput::capture_with_photo_grid(
            &source,
            light,
            &gpu.evaluation,
            &gpu.queue,
            || stop.is_cancelled(),
        )?
        else {
            return Ok(None);
        };
        Ok(Some(SourceSamples {
            key,
            camera_to_ap1: source.transforms().unity,
            grid,
            photo_grid,
            capture_orientation: native
                .capture_flip()
                .ok()
                .and_then(|flip| crate::raw::photo_orientation_from_libraw_flip(flip).ok()),
        }))
    })
    .await
    .map_err(|_| Error::UnusableSample("background calculation panicked"))?
}

#[cfg(test)]
mod tests;
