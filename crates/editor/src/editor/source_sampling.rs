//! Document-owned source sample grids for region detection and fitting.
use super::Document;
use crate::{
    Error, background,
    cancellation::Cancellation,
    development_metadata,
    photo_acquisition::Initialization,
    project::SourceId,
    scan::{AnalysisInput, DevelopedSource},
    source::{FileKey, Priority, SourceKey, SourceProvider},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
};

#[derive(Clone)]
pub(super) struct SourceSamples {
    pub key: SourceKey,
    pub grid: Arc<AnalysisInput>,
}

struct Slot {
    file: FileKey,
    development: development_metadata::Capture,
    samples: Option<SourceSamples>,
}

impl Slot {
    fn accepts(&self, key: &SourceKey) -> bool {
        &self.file == key.file()
            && self
                .development
                .resolved()
                .is_ok_and(|basis| basis.same_pixels(key.development()))
    }
}

type Slots = Mutex<HashMap<SourceId, Slot>>;

pub(super) struct SamplingInputs(Arc<Slots>);

impl SamplingInputs {
    pub fn for_document(document: &Document, initialization: &Initialization) -> Self {
        let inputs = Self(Arc::default());
        inputs.retain(document, initialization);
        inputs
    }

    pub fn access(&self) -> Sampler {
        Sampler {
            retained: Arc::downgrade(&self.0),
        }
    }

    pub fn retain(&self, document: &Document, initialization: &Initialization) {
        let mut live: HashMap<_, _> = document
            .project
            .source_ids()
            .filter_map(|id| {
                let (file, development) = document.source_development(id, initialization).ok()?;
                Some((
                    id,
                    Slot {
                        file: file.key,
                        development,
                        samples: None,
                    },
                ))
            })
            .collect();

        let mut slots = self.0.lock().unwrap();
        for (id, slot) in &mut live {
            let previous = slots
                .get_mut(id)
                .and_then(|previous| previous.samples.take());
            slot.samples = previous.filter(|samples| slot.accepts(&samples.key));
        }
        *slots = live;
    }

    #[cfg(test)]
    pub fn get(&self, id: SourceId, key: &SourceKey) -> Option<Arc<AnalysisInput>> {
        self.access().get(id, key)
    }

    #[cfg(test)]
    pub fn insert(&self, id: SourceId, key: SourceKey, grid: Arc<AnalysisInput>) {
        self.access().record(id, SourceSamples { key, grid });
    }

    #[cfg(test)]
    pub fn evict_all(&self) {
        for slot in self.0.lock().unwrap().values_mut() {
            slot.samples = None;
        }
    }

    #[cfg(test)]
    pub fn retained_bytes(&self) -> u64 {
        let slots = self.0.lock().unwrap();
        let mut seen = std::collections::HashSet::new();
        slots
            .values()
            .filter_map(|slot| slot.samples.as_ref())
            .filter(|samples| seen.insert(Arc::as_ptr(&samples.grid)))
            .map(|samples| samples.grid.retained_bytes())
            .sum()
    }
}

/// A captured caller can supply valid samples even if its document stops retaining them.
#[derive(Clone)]
#[cfg_attr(test, derive(Default))]
pub(super) struct Sampler {
    retained: Weak<Slots>,
}

impl Sampler {
    pub async fn acquire(
        &self,
        document: &Document,
        id: SourceId,
        initialization: &Initialization,
        provider: &dyn SourceProvider,
        cancelled: &Cancellation,
    ) -> Result<Option<SourceSamples>, Error> {
        if cancelled.is_cancelled() {
            return Ok(None);
        }
        let (file, capture) = document.source_development(id, initialization)?;
        let development = futures_lite::future::or(
            async {
                cancelled.wait().await;
                Ok(None)
            },
            async {
                development_metadata::resolve_development(provider, &capture)
                    .await
                    .map(Some)
            },
        )
        .await?;
        let Some(development) = development else {
            return Ok(None);
        };
        let key = SourceKey::from_file(file, development);
        if let Some(grid) = self.get(id, &key) {
            if grid.area() != key.development().layout.active_area.into() {
                return Err(Error::InvalidParameter(
                    "captured sample grid differs from source",
                ));
            }
            return Ok((!cancelled.is_cancelled()).then_some(SourceSamples { key, grid }));
        }

        let native = futures_lite::future::or(
            async {
                cancelled.wait().await;
                Ok(None)
            },
            async {
                provider
                    .load_source(key.clone(), Priority::Foreground)
                    .await
                    .map(Some)
            },
        )
        .await?;
        let Some(native) = native else {
            return Ok(None);
        };
        if !key.matches(&native) {
            return Err(Error::Project(
                "sample source differs from requested development".into(),
            ));
        }
        let Some(grid) = capture_grid(
            native,
            cancelled,
            #[cfg(test)]
            || {},
        )
        .await?
        else {
            return Ok(None);
        };
        Ok((!cancelled.is_cancelled()).then(|| self.record(id, SourceSamples { key, grid })))
    }

    fn get(&self, id: SourceId, key: &SourceKey) -> Option<Arc<AnalysisInput>> {
        let retained = self.retained.upgrade()?;
        let slots = retained.lock().unwrap();
        let samples = slots
            .get(&id)?
            .samples
            .as_ref()
            .filter(|samples| samples.key == *key)?;
        Some(samples.grid.clone())
    }

    fn record(&self, id: SourceId, samples: SourceSamples) -> SourceSamples {
        let Some(retained) = self.retained.upgrade() else {
            return samples;
        };
        let mut slots = retained.lock().unwrap();
        // The current slot admits compatible results across unrelated edits, but
        // a result for a removed or changed source can only go to its caller.
        let Some(slot) = slots.get_mut(&id).filter(|slot| slot.accepts(&samples.key)) else {
            return samples;
        };
        if let Some(existing) = slot
            .samples
            .as_ref()
            .filter(|existing| existing.key == samples.key)
        {
            return SourceSamples {
                key: samples.key,
                grid: existing.grid.clone(),
            };
        }
        slot.samples = Some(samples.clone());
        samples
    }
}

async fn capture_grid(
    native: Arc<DevelopedSource>,
    cancelled: &Cancellation,
    #[cfg(test)] entering: impl FnOnce() + Send + 'static,
) -> Result<Option<Arc<AnalysisInput>>, Error> {
    let stop = cancelled.clone();
    let grid = background::compute(cancelled, move || {
        #[cfg(test)]
        entering();
        AnalysisInput::capture(&native, || stop.is_cancelled())
    })
    .await?;
    Ok(grid.flatten().map(Arc::new))
}

#[cfg(test)]
mod tests;
