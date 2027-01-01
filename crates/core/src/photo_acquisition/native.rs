//! A photograph's sensor measurements and optional Digital starting exposure.
use super::{PhotoFacts, Photos};
use crate::{
    Error,
    capture::Priority,
    evaluation::Context,
    exposure_reference::ReferenceExposure,
    geometry::Orientation,
    gpu::submission::Queue,
    processing::InputSettings,
    source_recipe::{LoadedSource, SourceKey},
};
use std::{path::PathBuf, sync::Arc};

#[derive(Clone)]
pub struct NativePhoto {
    pub key: SourceKey,
    pub capture: Arc<LoadedSource>,
    pub reference: Option<ReferenceExposure>,
}

impl NativePhoto {
    pub fn area(&self) -> crate::raw::Rect {
        self.key.info().area.into()
    }

    pub async fn ensure_reference(
        &mut self,
        photos: &Photos,
        facts: Arc<PhotoFacts>,
        context: &Context,
        queue: &Queue,
    ) -> Result<(), Error> {
        if !facts.matches_key(&self.key) {
            return Err(Error::Project(
                "reference belongs to a different source".into(),
            ));
        }
        let capture = match self.capture.inputs() {
            crate::source_recipe::Inputs::Capture(capture) => Some(capture.clone()),
            crate::source_recipe::Inputs::Rgb(_) => None,
        };
        self.reference = Some(
            photos
                .starting_exposure(
                    &self.key,
                    facts,
                    capture,
                    Priority::Foreground,
                    context,
                    queue,
                )
                .await?,
        );
        Ok(())
    }
}

impl Photos {
    /// A pending or completed capture can survive a change of interpretation.
    pub fn capture(
        &self,
        locator: PathBuf,
        facts: Arc<PhotoFacts>,
        orientation: Option<Orientation>,
    ) -> impl Future<Output = Result<NativePhoto, Error>> + use<> {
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
            let capture = key
                .load(photos.captures.as_ref(), Priority::Foreground)
                .await
                .map_err(|error| match error {
                    Error::Project(_) => error,
                    _ => at_source(error),
                })?;
            Ok(NativePhoto {
                key,
                capture,
                reference: facts.reference.get().cloned(),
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
    ) -> impl Future<Output = Result<NativePhoto, Error>> + use<> {
        let capture = self.capture(locator, facts.clone(), orientation);
        let photos = self.clone();
        let meter = !input.is_negative();
        let context = context.clone();
        let queue = queue.clone();
        async move {
            let mut photo = capture.await?;
            if meter {
                photo
                    .ensure_reference(&photos, facts, &context, &queue)
                    .await?;
            }
            Ok(photo)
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
        let result =
            pollster::block_on(photos.capture(file.path().into(), facts, Some(Default::default())));
        assert!(matches!(result, Err(Error::Project(_))));
    }
}
