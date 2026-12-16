//! Document-owned source sample grids for region detection and fitting.
use super::Document;
use crate::{
    Error, background,
    cancellation::Cancellation,
    geometry::Orientation,
    photo_acquisition::{PhotoFacts, development_request, resolve_development},
    project::SourceId,
    scan::{AnalysisInput, DevelopedSource},
    source::{DevelopmentWhiteBalance, Priority, SourceKey, SourceProvider},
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
    pub key: SourceKey,
    pub grid: Arc<AnalysisInput>,
    pub photo_grid: Arc<AnalysisInput>,
    /// Capture pose, independent of the current crop or edited orientation.
    pub capture_orientation: Option<Orientation>,
}

struct Slot {
    facts: Arc<PhotoFacts>,
    mode: DevelopmentWhiteBalance,
    samples: Option<SourceSamples>,
}

impl Slot {
    fn accepts(&self, key: &SourceKey) -> bool {
        &self.facts.file == key.file()
            && self
                .facts
                .development(self.mode)
                .is_ok_and(|basis| basis.same_pixels(key.development()))
    }
}

type LoadSamples = BoxFuture<'static, Result<Option<SourceSamples>, Error>>;

#[derive(Default)]
struct State {
    slots: HashMap<SourceId, Slot>,
    // Only waiters own live work. Dropping the last one retires its provider demand.
    pending: Vec<(SourceKey, WeakShared<LoadSamples>)>,
}

enum Sampling {
    Ready(SourceSamples),
    Pending(Shared<LoadSamples>),
}

impl State {
    fn get(&self, id: SourceId, key: &SourceKey) -> Option<&SourceSamples> {
        self.slots
            .get(&id)?
            .samples
            .as_ref()
            .filter(|samples| samples.key == *key)
    }

    fn request(
        &mut self,
        id: SourceId,
        key: &SourceKey,
        provider: Arc<dyn SourceProvider>,
    ) -> Sampling {
        if let Some(samples) = self.get(id, key) {
            return Sampling::Ready(samples.clone());
        }
        self.pending
            .retain(|(_, flight)| flight.upgrade().is_some());
        if let Some(flight) = self
            .pending
            .iter()
            .find(|(known, _)| known == key)
            .and_then(|(_, flight)| flight.upgrade())
        {
            return Sampling::Pending(flight);
        }
        let flight = load_samples(key.clone(), provider).boxed().shared();
        self.pending
            .push((key.clone(), flight.downgrade().expect("new sample capture")));
        Sampling::Pending(flight)
    }
}

pub(super) struct SamplingInputs(Arc<Mutex<State>>);

impl SamplingInputs {
    pub fn for_document(document: &Document) -> Self {
        let inputs = Self(Arc::default());
        inputs.retain(document);
        inputs
    }

    pub fn access(&self) -> Sampler {
        Sampler {
            retained: Arc::downgrade(&self.0),
        }
    }

    pub fn retain(&self, document: &Document) {
        let mode = development_request(&document.project.input).mode;
        let mut live: HashMap<_, _> = document
            .project
            .sources
            .iter()
            .map(|source| {
                (
                    source.id,
                    Slot {
                        facts: document.photo_facts(source),
                        mode,
                        samples: None,
                    },
                )
            })
            .collect();

        let mut state = self.0.lock().unwrap();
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
    pub fn get(&self, id: SourceId, key: &SourceKey) -> Option<Arc<AnalysisInput>> {
        Some(self.0.lock().unwrap().get(id, key)?.grid.clone())
    }

    #[cfg(test)]
    pub fn insert(&self, id: SourceId, key: SourceKey, grid: Arc<AnalysisInput>) {
        self.access().record(
            id,
            SourceSamples {
                key,
                photo_grid: grid.clone(),
                grid,
                capture_orientation: None,
            },
        );
    }

    #[cfg(test)]
    pub fn evict_all(&self) {
        for slot in self.0.lock().unwrap().slots.values_mut() {
            slot.samples = None;
        }
    }

    #[cfg(test)]
    pub fn retained_bytes(&self) -> u64 {
        let state = self.0.lock().unwrap();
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
#[cfg_attr(test, derive(Default))]
pub(super) struct Sampler {
    retained: Weak<Mutex<State>>,
}

impl Sampler {
    pub async fn acquire(
        &self,
        document: &Document,
        id: SourceId,
        provider: Arc<dyn SourceProvider>,
        cancelled: &Cancellation,
    ) -> Result<Option<SourceSamples>, Error> {
        if cancelled.is_cancelled() {
            return Ok(None);
        }
        let facts = document.photo_facts(document.project.source(id)?);
        let mode = development_request(&document.project.input).mode;
        let development = futures_lite::future::or(
            async {
                cancelled.wait().await;
                Ok(None)
            },
            async {
                resolve_development(provider.as_ref(), &facts, mode)
                    .await
                    .map(Some)
            },
        )
        .await?;
        let Some(development) = development else {
            return Ok(None);
        };
        let key = SourceKey::for_load(&document.source_path(id)?, facts.file.clone(), &development);
        let request = match self.retained.upgrade() {
            Some(retained) => retained.lock().unwrap().request(id, &key, provider),
            None => Sampling::Pending(load_samples(key.clone(), provider).boxed().shared()),
        };
        match request {
            Sampling::Ready(samples) => {
                if samples.grid.area() != key.development().layout.active_area.into() {
                    return Err(Error::InvalidParameter(
                        "captured sample grid differs from source",
                    ));
                }
                Ok((!cancelled.is_cancelled()).then_some(SourceSamples { key, ..samples }))
            }
            Sampling::Pending(flight) => {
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
        }
    }

    fn record(&self, id: SourceId, samples: SourceSamples) -> SourceSamples {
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
    key: SourceKey,
    provider: Arc<dyn SourceProvider>,
) -> Result<Option<SourceSamples>, Error> {
    let native = provider
        .load_source(key.clone(), Priority::Foreground)
        .await?;
    if !key.matches(&native) {
        return Err(Error::Project(
            "sample source differs from requested development".into(),
        ));
    }
    capture_grids(
        key,
        native,
        #[cfg(test)]
        |_| {},
    )
    .await
}

async fn capture_grids(
    key: SourceKey,
    native: Arc<DevelopedSource>,
    #[cfg(test)] entering: impl FnOnce(&Cancellation) + Send + 'static,
) -> Result<Option<SourceSamples>, Error> {
    background::run(move |stop| {
        #[cfg(test)]
        entering(&stop);
        let Some((grid, photo_grid)) =
            AnalysisInput::capture_with_photo_grid(&native, || stop.is_cancelled())?
        else {
            return Ok(None);
        };
        Ok(Some(SourceSamples {
            key,
            grid,
            photo_grid,
            capture_orientation: crate::raw::photo_orientation(&native.metadata()).ok(),
        }))
    })
    .await
    .map_err(|_| Error::UnusableSample("background calculation panicked"))?
}

#[cfg(test)]
mod tests;
