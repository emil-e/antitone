//! A cache hit bridges selection and the first drawable working frame.
use super::{
    Document, Error, Executor, GpuCaptureProxy, LoadedSource, PhotoId, PhotoView, Rect, Visit,
};
use crate::{
    acquisition::Acquisition, application::Task, rendering::preview::PreviewRenderer,
    source_recipe::SourceKey,
};
use futures_util::FutureExt;
use std::sync::Arc;

pub(super) struct Cached {
    pub(super) key: SourceKey,
    pub(super) proxy: Arc<GpuCaptureProxy>,
}

#[derive(Default)]
pub(super) struct Camera {
    lookup: Option<Task<Option<Cached>>>,
}

fn lookup(
    document: &Document,
    id: PhotoId,
    acquisition: Acquisition,
    renderer: Arc<PreviewRenderer>,
) -> impl Future<Output = Result<Option<Cached>, Error>> + use<> {
    let source = document
        .project
        .photo(id)
        .map(|source| (document.photo_facts(source), source.crop));
    let locator = document.capture_path(id);
    async move {
        let (facts, crop) = source?;
        let locator = locator?;
        let key = acquisition.photos.source_key(&locator, &facts).await?;
        let area = crate::source_recipe::SourceRecipe::from_key(&key).area();
        if let Some(crop) = crop {
            crop.region(area)?;
        }
        #[cfg(test)]
        if !acquisition.proxies.has_resident_samples(&key) {
            crate::background::await_dispatch().await;
        }
        let Some(proxy) = acquisition.proxies.cached(&renderer, &key).await? else {
            return Ok(None);
        };
        Ok(Some(Cached { key, proxy }))
    }
}

impl Camera {
    pub(super) fn start(
        document: &Document,
        id: PhotoId,
        acquisition: Acquisition,
        renderer: Option<Arc<PreviewRenderer>>,
        executor: &Executor<'_>,
    ) -> Self {
        let Some(renderer) = renderer else {
            return Self::default();
        };
        let request = lookup(document, id, acquisition, renderer);
        let mut work = async move {
            request.await.unwrap_or_else(|error| {
                log::debug!(photo_id = id.0, error = error.to_string().as_str(); "selected_preview_unavailable");
                None
            })
        }.boxed_local();
        // Keep resident hits usable in the selecting pass. Resume the same
        // request on the executor if header inspection or disk I/O suspended.
        let lookup = match work.as_mut().now_or_never() {
            Some(hit) => Some(Task::completed(hit)),
            None => {
                let repaint = executor.clone();
                executor.spawn(async move {
                    let hit = work.await;
                    if hit.is_some() {
                        repaint.request_repaint();
                    }
                    hit
                })
            }
        };
        Self { lookup }
    }

    fn cached(&self) -> Option<&Cached> {
        self.lookup.as_ref()?.get()?.as_ref()
    }

    pub(super) fn current(&self, reader: &super::Reader, id: Option<PhotoId>) -> Option<&Cached> {
        let hit = self.cached()?;
        let document = reader.accepted().ok()?;
        let source = document.project.photo(id?).ok()?;
        let facts = document.photo_facts(source);
        // An upload is shared across documents; starting exposure is not.
        (facts.matches_key(&hit.key)
            && (document.project.input.is_negative() || facts.reference.get().is_some()))
        .then_some(hit)
    }

    pub(super) fn release_upload(&mut self) {
        self.lookup = None;
    }
}

impl Visit {
    pub(super) fn native_arrived(
        &mut self,
        source: Option<&LoadedSource>,
        executor: &Executor<'_>,
    ) {
        let Some(source) = source else {
            self.preview.clear();
            self.camera.release_upload();
            return;
        };
        if let Some(hit) = self.camera.cached() {
            if &hit.key == source.key() {
                self.preview.set_proxy(hit.proxy.clone());
            } else {
                self.preview.clear();
                self.camera.release_upload();
            }
            return;
        }

        // A slow disk hit may still be useful. Never generate a proxy from
        // the source here: the requested working image gets the GPU first.
        if let Some(lookup) = self.camera.lookup.take() {
            let key = source.key().clone();
            self.preview.prepare_proxy(
                async move {
                    Ok(lookup
                        .join()
                        .await
                        .filter(|hit| hit.key == key)
                        .map(|hit| hit.proxy))
                },
                executor,
            );
        }
    }
}

impl PhotoView {
    pub(in crate::editor) fn drawable_area(&self) -> Option<Rect> {
        let visit = self.0.visit.borrow();
        visit
            .source
            .loaded()
            .map(|source| source.area())
            .or_else(|| {
                let hit = visit.camera.current(&self.0.shared.reader, visit.id())?;
                Some(crate::source_recipe::SourceRecipe::from_key(&hit.key).area())
            })
    }

    pub(in crate::editor) fn pending_proxy(&self) -> Option<Arc<GpuCaptureProxy>> {
        let visit = self.0.visit.borrow();
        visit
            .camera
            .current(&self.0.shared.reader, visit.id())
            .map(|hit| hit.proxy.clone())
    }

    #[cfg(test)]
    pub(in crate::editor) fn lookup_finished(&self) -> Option<bool> {
        self.0
            .visit
            .borrow()
            .camera
            .lookup
            .as_ref()
            .map(Task::is_finished)
    }

    #[cfg(test)]
    pub(in crate::editor) fn restore_cached(&self) -> Arc<GpuCaptureProxy> {
        let document = self.0.shared.reader.accepted().unwrap();
        let acquisition = self.0.shared.acquisition.borrow().clone().unwrap();
        let renderer = self.0.visit.borrow().preview.renderer().unwrap();
        let hit = lookup(&document, self.id().unwrap(), acquisition, renderer)
            .now_or_never()
            .expect("a resident preview is immediately usable")
            .unwrap()
            .expect("compatible cached proxy");
        let proxy = hit.proxy.clone();
        self.0.visit.borrow_mut().camera.lookup = Some(Task::completed(Some(hit)));
        proxy
    }
}
