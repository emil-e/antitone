//! Explicit source acquisition and preparation. Each consumer leases immutable
//! capture and carries its own correction; no selected-source slot is needed.
use super::{Document, Editor, NativePhoto, UiContext, capture_loading, viewer::Navigation};
#[cfg(test)]
use crate::scan::LoadedCapture;
use crate::{
    Error,
    photo_acquisition::Photos,
    source_recipe::{Inputs, LoadedSource},
};
use futures_util::{
    FutureExt,
    future::{LocalBoxFuture, Shared},
};
#[cfg(test)]
use std::path::PathBuf;
use std::sync::Arc;

#[cfg(test)]
pub(crate) mod provider_fixture;
#[cfg(test)]
pub(super) mod testing;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod workflow_tests;

#[derive(Clone)]
pub(super) struct Context {
    pub capture: Arc<LoadedSource>,
    pub reference: Option<crate::exposure_reference::ReferenceExposure>,
    pub correction: super::correction::Resources,
}

impl Context {
    pub(super) fn source(&self) -> crate::source_recipe::SourceRecipe {
        crate::source_recipe::SourceRecipe::from_pixels(
            &self.capture,
            self.correction.map().cloned(),
        )
    }

    /// Manual strokes and checked suggestions both search the unrepaired photograph.
    pub(super) fn repair_source<'a>(
        &self,
        gpu: &'a super::GpuHandles,
        recipe: &crate::image_recipe::ImageRecipe,
    ) -> Result<crate::repair::image_source::Source<'a>, Error> {
        let recipe = recipe.with_acquired_reference(&self.capture, self.reference.as_ref())?;
        crate::repair::image_source::Source::from_recipe(
            self.correction.gpu()?,
            &gpu.evaluation,
            &gpu.queue,
            &self.capture,
            &recipe,
        )
    }
}

/// Resolve this visit's photograph and the current correction when measurement begins.
/// Only the returned work retains the captured inputs across awaits.
pub(super) struct Access {
    viewer: super::viewer::PhotoHandle,
    reader: super::editing::session::Reader,
    provider: Option<Arc<dyn capture_loading::CaptureProvider>>,
    correction: super::correction::Handle,
}

impl Access {
    pub(super) fn new(
        viewer: super::viewer::PhotoHandle,
        reader: super::editing::session::Reader,
        provider: Option<Arc<dyn capture_loading::CaptureProvider>>,
        correction: super::correction::Handle,
    ) -> Self {
        Self {
            viewer,
            reader,
            provider,
            correction,
        }
    }

    pub(super) fn capture(
        &self,
    ) -> Result<impl Future<Output = Result<Context, String>> + use<>, String> {
        let project = self.reader.effective().map_err(|error| error.to_string())?;
        let correction = self.correction.resolve(project.input.flat_field())?;
        let photo = match self.viewer.loaded() {
            Some(ready) => futures_util::future::Either::Left(std::future::ready(Ok(ready))),
            None => {
                let id = self.viewer.id().ok_or("No selected photo")?;
                let provider = self.provider.clone().ok_or("Source services unavailable")?;
                let document = self.reader.accepted().map_err(|error| error.to_string())?;
                futures_util::future::Either::Right(
                    Request::new(&document, id, provider, None)
                        .map_err(|error| error.to_string())?
                        .prepare(self.viewer.gpu()),
                )
            }
        };

        Ok(Box::pin(async move {
            let photo = photo.await.map_err(|error| error.to_string())?;
            Ok(Context {
                capture: photo.capture,
                reference: photo.reference,
                correction: correction.acquire().await?.into(),
            })
        }))
    }
}

impl Editor {
    #[cfg(test)]
    pub(super) fn source_access(&self) -> Access {
        Access::new(
            self.document.view().handle(),
            self.document.editing.reader(),
            self.capture_provider(),
            self.document.correction.handle(self.correction_cache()),
        )
    }

    #[cfg(test)]
    pub(super) fn capture_source_context(
        &self,
    ) -> Result<impl Future<Output = Result<Context, String>> + use<>, String> {
        self.source_access().capture()
    }

    #[cfg(test)]
    pub(super) fn capture_provider(&self) -> Option<Arc<dyn crate::capture::CaptureProvider>> {
        Some(self.document.acquisition.as_ref()?.photos.captures.clone())
    }

    #[cfg(test)]
    pub(super) fn source_context(&self) -> Option<Context> {
        let ready = self.document.view().loaded()?;
        let correction = self.correction();
        Some(Context {
            capture: ready.capture,
            reference: ready.reference,
            correction: if correction.error().is_some() {
                Default::default()
            } else {
                correction
            },
        })
    }
}

pub(super) type Completion<'a> = Result<&'a NativePhoto, String>;

#[cfg(test)]
pub(super) fn acquire(
    document: &Document,
    id: crate::project::PhotoId,
    captures: Arc<dyn capture_loading::CaptureProvider>,
) -> Result<impl Future<Output = Result<NativePhoto, Error>> + use<>, Error> {
    let photo = document.project.photo(id)?;
    Ok(Photos { captures }.acquire(
        document.capture_path(id)?,
        document.photo_facts(photo),
        &document.project.input,
        photo.orientation,
        super::tests::fixture_evaluation(),
        &super::tests::fixture_gpu().1,
    ))
}

// Interpretation changes retire the view, not the physical request. Only an
// interested visit drives this future; abandoning the last one withdraws it.
type Physical = Shared<LocalBoxFuture<'static, Result<NativePhoto, Error>>>;

struct Request {
    physical: Physical,
    photos: Photos,
    facts: Arc<crate::photo_acquisition::PhotoFacts>,
    digital: bool,
}

impl Request {
    fn new(
        document: &Document,
        id: super::PhotoId,
        captures: Arc<dyn capture_loading::CaptureProvider>,
        previous: Option<&State>,
    ) -> Result<Self, Error> {
        let photo = document.project.photo(id)?;
        let facts = document.photo_facts(photo);
        let photos = Photos { captures };
        let physical = match previous.and_then(|state| state.reuse(facts.files())) {
            Some(physical) => physical,
            None => photos
                .capture(document.capture_path(id)?, facts.clone(), photo.orientation)
                .boxed_local()
                .shared(),
        };
        Ok(Self {
            physical,
            photos,
            facts,
            digital: !document.project.input.is_negative(),
        })
    }

    async fn prepare(self, gpu: Option<super::GpuHandles>) -> Result<NativePhoto, Error> {
        let mut photo = self.physical.await?;
        // A retained capture may predate metering by this or another consumer.
        photo.reference = self.facts.reference.get().cloned();
        if self.digital && photo.reference.is_none() {
            let gpu =
                gpu.ok_or_else(|| Error::Gpu("Digital exposure services unavailable".into()))?;
            photo
                .ensure_reference(&self.photos, self.facts, &gpu.evaluation, &gpu.queue)
                .await?;
        }
        Ok(photo)
    }
}

#[derive(Default)]
pub(super) struct State {
    files: Option<Inputs<capture_loading::FileKey>>,
    physical: Option<Physical>,
    task: Option<crate::application::Task<Option<NativePhoto>>>,
}

fn registered_files(
    document: &Document,
    id: super::PhotoId,
) -> Option<Inputs<capture_loading::FileKey>> {
    let photo = document.project.photo(id).ok()?;
    Some(document.photo_facts(photo).files().clone())
}

impl State {
    pub(super) fn pending(&self) -> bool {
        self.task.as_ref().is_some_and(|task| task.get().is_none())
    }

    pub(super) fn loaded(&self) -> Option<&NativePhoto> {
        self.task.as_ref()?.get()?.as_ref()
    }

    pub(super) fn matches(&self, document: &Document, id: super::PhotoId) -> bool {
        self.files == registered_files(document, id)
    }

    fn reuse(&self, files: &Inputs<capture_loading::FileKey>) -> Option<Physical> {
        if self.files.as_ref()? != files {
            return None;
        }
        // A failed request holds no lease and must not prevent a later retry.
        self.physical
            .as_ref()
            .filter(|physical| !matches!(physical.peek(), Some(Err(_))))
            .cloned()
    }

    pub(super) fn start<'scope>(
        previous: Option<&Self>,
        document: &Document,
        id: super::PhotoId,
        provider: Option<Arc<dyn capture_loading::CaptureProvider>>,
        gpu: Option<super::GpuHandles>,
        executor: &crate::application::Executor<'scope>,
        complete: impl FnOnce(Completion<'_>) + 'scope,
    ) -> Result<Self, Error> {
        let request = provider
            .ok_or_else(|| "Source services unavailable".to_owned())
            .and_then(|provider| {
                Request::new(document, id, provider, previous).map_err(|error| error.to_string())
            });
        let physical = request
            .as_ref()
            .ok()
            .map(|request| request.physical.clone());
        let repaint = executor.clone();
        let task = executor.spawn(async move {
            let started = std::time::Instant::now();
            let result = match request {
                Ok(request) => request
                    .prepare(gpu)
                    .await
                    .map_err(|error| error.to_string()),
                Err(error) => Err(error),
            };
            log::debug!(acquisition_seconds = started.elapsed().as_secs_f64(); "selected_source");
            let photo = match result {
                Ok(ready) => {
                    complete(Ok(&ready));
                    Some(ready)
                }
                Err(error) => {
                    complete(Err(error));
                    None
                }
            };
            repaint.request_repaint();
            photo
        });
        Ok(Self {
            files: registered_files(document, id),
            physical,
            task: Some(task.ok_or(Error::Cancelled)?),
        })
    }
}

#[cfg(test)]
impl State {
    pub(super) fn requested_file(&self) -> Option<&capture_loading::FileKey> {
        self.files.as_ref().map(Inputs::first)
    }

    pub(super) fn install(&mut self, photo: Option<NativePhoto>) {
        self.physical = None;
        self.task = photo.map(|photo| crate::application::Task::completed(Some(photo)));
    }

    pub(super) fn loaded_mut(&mut self) -> Option<&mut NativePhoto> {
        self.task.as_mut()?.get_mut()?.as_mut()
    }

    pub(super) fn take_loaded(&mut self) -> Option<NativePhoto> {
        self.physical = None;
        self.task.take()?.get_mut()?.take()
    }
}

impl Editor {
    pub(super) fn navigate_roll(&mut self, navigation: Navigation, cx: &UiContext<'_, Self>) {
        let context = self.context(cx);
        let had_photo = self.document.selection().active().is_some();
        self.document.viewer.navigate(navigation, &context);
        if had_photo && self.document.selection().active().is_none() {
            self.set_view_mode(super::viewer_ui::Mode::Photo);
            self.document.thumbnails.clear_visible();
            self.status
                .set("No photos in this roll. Add scans to continue.");
        }
    }

    pub(super) fn browse_photo(&mut self, id: super::PhotoId, cx: &UiContext<'_, Self>) {
        self.navigate_roll(Navigation::Browse(id), cx);
    }

    pub(super) fn reinterpret_photo_source(&mut self, cx: &UiContext<'_, Self>) {
        self.document.viewer.restart(&self.context(cx));
    }

    #[cfg(test)]
    fn source_result(&mut self, result: Result<NativePhoto, String>) {
        let view = self.document.view();
        view.source_arrived(result.as_ref().map_err(Clone::clone), &self.status.handle());
        view.set_loaded(result.ok());
    }
}
