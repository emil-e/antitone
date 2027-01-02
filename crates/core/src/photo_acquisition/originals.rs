//! Request original samples for a photograph, independently of proxy rendering.
use super::{PhotoFacts, Photos};
use crate::{
    Error,
    capture::Priority,
    evaluation::Context,
    geometry::Orientation,
    gpu::submission::Queue,
    processing::{InputInterpretation, InputSettings},
    source_recipe::{Inputs, LoadedSource, SourceKey},
};
use std::sync::Arc;

/// The registered inputs and interpretation at the time of the request.
/// A deferred request can hold already leased captures without starting I/O.
pub struct Originals {
    facts: Arc<PhotoFacts>,
    lease: Option<Arc<LoadedSource>>,
    orientation: Option<Orientation>,
    input: InputInterpretation,
}

impl PhotoFacts {
    pub fn originals(
        self: &Arc<Self>,
        input: &InputSettings,
        orientation: Option<Orientation>,
    ) -> Originals {
        Originals {
            facts: self.clone(),
            lease: None,
            orientation,
            input: input.interpretation(),
        }
    }

    fn needs_reference(&self, input: InputInterpretation) -> bool {
        !input.is_negative() && self.reference.get().is_none()
    }

    /// Cached samples can outlive the registration that metered them.
    pub fn can_render_proxy(&self, key: &SourceKey, input: &InputSettings) -> bool {
        self.matches_key(key) && !self.needs_reference(input.interpretation())
    }
}

impl Originals {
    /// Keep a complete set of in-use samples across a delay without starting
    /// acquisition or turning an entire roll of idle cache entries into leases.
    pub fn deferred(mut self, cache: &crate::capture::PixelCache) -> Self {
        self.lease = self
            .facts
            .known_key()
            .ok()
            .and_then(|key| key.leased(cache));
        self
    }

    pub fn facts(&self) -> &PhotoFacts {
        &self.facts
    }

    #[cfg(feature = "test-fixtures")]
    pub fn lease(&self) -> Option<&Arc<LoadedSource>> {
        self.lease.as_ref()
    }
}

fn at_source(path: &std::path::Path, error: Error) -> Error {
    match error {
        Error::Cancelled => Error::Cancelled,
        Error::Raw(message) => Error::Raw(format!("{}: {message}", path.display())),
        other => Error::Raw(format!("{}: {other}", path.display())),
    }
}

impl Photos {
    pub async fn acquire(
        &self,
        request: &Originals,
        gpu: Option<(&Context, &Queue)>,
    ) -> Result<Arc<LoadedSource>, Error> {
        let facts = &request.facts;
        let at_source = |error| at_source(facts.files().first().path(), error);
        let key = self.source_key(facts).await.map_err(at_source)?;
        crate::project::require_orientation(request.orientation, facts.initial_orientation())
            .map_err(at_source)?;
        let source = match &request.lease {
            Some(loaded) => loaded.clone(),
            None => key
                .load(self.captures.as_ref(), Priority::Foreground)
                .await
                .map_err(|error| match error {
                    Error::Project(_) => error,
                    _ => at_source(error),
                })?,
        };
        if facts.needs_reference(request.input) {
            let (context, queue) =
                gpu.ok_or_else(|| Error::Gpu("Digital exposure services unavailable".into()))?;
            let capture = match source.inputs() {
                Inputs::Capture(capture) => Some(capture.clone()),
                Inputs::Rgb(_) => None,
            };
            self.starting_exposure(
                &key,
                facts.clone(),
                capture,
                Priority::Foreground,
                context,
                queue,
            )
            .await?;
        }
        Ok(source)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::{CaptureFuture, CaptureKey, CaptureProvider, FileKey, LoadedCapture};

    #[test]
    fn cacheless_preparation_checks_the_backend_against_the_inspection() {
        struct Existing(Arc<LoadedCapture>);
        impl CaptureProvider for Existing {
            fn load_capture(&self, _: CaptureKey, _: Priority) -> CaptureFuture<'_> {
                Box::pin(async { Ok(self.0.clone()) })
            }
        }
        let file = crate::raw::fixture::bayer_dng();
        let source = LoadedCapture::open(file.path()).unwrap();
        let mut info = source.info();
        info.transforms.unity.x_axis.x += 0.1;
        let facts = Arc::new(PhotoFacts::new(FileKey::new(file.path()), None));
        facts.bind(info).unwrap();
        let photos = Photos {
            captures: Arc::new(Existing(source)),
        };
        let request = facts.originals(&InputSettings::default(), Some(Default::default()));
        let result = pollster::block_on(photos.acquire(&request, None));
        assert!(matches!(result, Err(Error::Project(_))));
    }
}
