//! Load a photo’s complete source independently of Digital metering.
use super::{PhotoFacts, Photos};
use crate::{
    Error,
    capture::Priority,
    evaluation::Context,
    geometry::Orientation,
    gpu::submission::Queue,
    processing::InputSettings,
    source_recipe::{Inputs, LoadedSource},
};
use std::{path::PathBuf, sync::Arc};

impl Photos {
    pub async fn ensure_reference(
        &self,
        source: &LoadedSource,
        facts: Arc<PhotoFacts>,
        context: &Context,
        queue: &Queue,
    ) -> Result<(), Error> {
        if !facts.matches_key(source.key()) {
            return Err(Error::Project(
                "reference belongs to a different source".into(),
            ));
        }
        let capture = match source.inputs() {
            Inputs::Capture(capture) => Some(capture.clone()),
            Inputs::Rgb(_) => None,
        };
        self.starting_exposure(
            source.key(),
            facts,
            capture,
            Priority::Foreground,
            context,
            queue,
        )
        .await?;
        Ok(())
    }

    /// A pending or completed source load can survive a change of interpretation.
    pub fn load_source(
        &self,
        locator: PathBuf,
        facts: Arc<PhotoFacts>,
        orientation: Option<Orientation>,
    ) -> impl Future<Output = Result<Arc<LoadedSource>, Error>> + use<> {
        let photos = self.clone();
        async move {
            let at_source = |error| match error {
                Error::Cancelled => Error::Cancelled,
                Error::Raw(message) => Error::Raw(format!("{}: {message}", locator.display())),
                other => Error::Raw(format!("{}: {other}", locator.display())),
            };
            let key = photos
                .source_key(&locator, &facts)
                .await
                .map_err(at_source)?;
            crate::project::require_orientation(orientation, facts.initial_orientation())
                .map_err(at_source)?;
            key.load(photos.captures.as_ref(), Priority::Foreground)
                .await
                .map_err(|error| match error {
                    Error::Project(_) => error,
                    _ => at_source(error),
                })
        }
    }

    pub fn acquire(
        &self,
        locator: PathBuf,
        facts: Arc<PhotoFacts>,
        input: &InputSettings,
        orientation: Option<Orientation>,
        context: &Context,
        queue: &Queue,
    ) -> impl Future<Output = Result<Arc<LoadedSource>, Error>> + use<> {
        let load = self.load_source(locator, facts.clone(), orientation);
        let photos = self.clone();
        let meter = !input.is_negative();
        let context = context.clone();
        let queue = queue.clone();
        async move {
            let source = load.await?;
            if meter {
                photos
                    .ensure_reference(&source, facts, &context, &queue)
                    .await?;
            }
            Ok(source)
        }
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
        let mut info = source.info().clone();
        info.transforms.unity.x_axis.x += 0.1;
        let facts = Arc::new(PhotoFacts::new(FileKey::new(file.path()), None));
        facts.bind(info).unwrap();
        let photos = Photos {
            captures: Arc::new(Existing(source)),
        };
        let result = pollster::block_on(photos.load_source(
            file.path().into(),
            facts,
            Some(Default::default()),
        ));
        assert!(matches!(result, Err(Error::Project(_))));
    }
}
