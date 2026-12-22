//! A cache hit bridges selection and the first drawable working frame.
//! The native visit protects camera samples independently of that upload.
use super::{Document, Error, Executor, GpuProxy, NativePhoto, PhotoView, Rect, SourceId, Visit};
use crate::{
    acquisition::Acquisition,
    application::Task,
    rendering::preview::PreviewRenderer,
    source::{CameraPreviews, ProxyProtection, SourceKey},
};
use futures_util::FutureExt;
use std::sync::Arc;

pub(super) struct Cached {
    pub(super) key: SourceKey,
    pub(super) proxy: GpuProxy,
    _protection: ProxyProtection,
}

#[derive(Default)]
pub(super) struct Camera {
    lookup: Option<Task<Option<Cached>>>,
    native: Option<ProxyProtection>,
}

fn lookup(
    document: &Document,
    id: SourceId,
    acquisition: Acquisition,
    renderer: Arc<PreviewRenderer>,
) -> impl Future<Output = Result<Option<Cached>, Error>> + use<> {
    let source = document
        .project
        .source(id)
        .map(|source| (document.photo_facts(source), source.crop));
    let negative = document.project.input.is_negative();
    let mode = crate::photo_acquisition::development_request(&document.project.input).mode;
    let locator = document.source_path(id);
    async move {
        let (facts, crop) = source?;
        if !negative && facts.reference.get().is_none() {
            return Ok(None);
        }
        let locator = locator?;
        let key = acquisition
            .photos
            .source_key(&locator, &facts, mode)
            .await?;
        let area = key.development().layout.active_area;
        if let Some(crop) = crop {
            crop.region(area.into())?;
        }
        let protection = acquisition.previews.protect(&key);
        let proxy = if let Some(pixels) = acquisition.previews.resident(&key) {
            renderer.camera_proxy(&pixels, area)?
        } else {
            #[cfg(test)]
            crate::background::await_dispatch().await;
            let Some(pixels) = acquisition.previews.cached(&key).await? else {
                return Ok(None);
            };
            super::PhotoPreview::upload(renderer, pixels, area).await?
        };
        Ok(Some(Cached {
            key,
            proxy,
            _protection: protection,
        }))
    }
}

impl Camera {
    pub(super) fn start(
        document: &Document,
        id: SourceId,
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
                log::debug!(source_id = id.0, error = error.to_string().as_str(); "selected_preview_unavailable");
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
        Self {
            lookup,
            native: None,
        }
    }

    fn cached(&self) -> Option<&Cached> {
        self.lookup.as_ref()?.get()?.as_ref()
    }

    pub(super) fn current(&self, reader: &super::Reader, id: Option<SourceId>) -> Option<&Cached> {
        let hit = self.cached()?;
        let document = reader.accepted().ok()?;
        let source = document.project.source(id?).ok()?;
        let mode = crate::photo_acquisition::development_request(&document.project.input).mode;
        (mode == hit.key.development().mode && document.photo_facts(source).file == *hit.key.file())
            .then_some(hit)
    }

    pub(super) fn release_upload(&mut self) {
        self.lookup = None;
    }
}

impl Visit {
    pub(super) fn native_arrived(&mut self, photo: Option<&NativePhoto>) {
        match self.camera.cached() {
            Some(hit) if photo.is_some_and(|photo| photo.key == hit.key) => return,
            Some(_) => self.preview.clear(),
            None => {}
        }
        self.camera.release_upload();
    }

    pub(super) fn prepare_camera(
        &mut self,
        photo: &NativePhoto,
        previews: CameraPreviews,
        executor: &Executor<'_>,
    ) {
        self.camera.native = Some(previews.protect(&photo.key));
        if let Some(hit) = self.camera.cached() {
            self.preview.set_proxy(hit.proxy.clone());
        } else {
            let key = photo.key.clone();
            let source = photo.developed.clone();
            self.preview.prepare_proxy(
                key.development().layout.active_area,
                async move { Ok(previews.sample(&key, source).await?) },
                executor,
            );
        }
    }
}

impl PhotoView {
    pub(in crate::editor) fn drawable_area(&self) -> Option<Rect> {
        let visit = self.0.visit.borrow();
        visit.source.loaded().map(NativePhoto::area).or_else(|| {
            let hit = visit.camera.current(&self.0.shared.reader, visit.id())?;
            Some(hit.key.development().layout.active_area.into())
        })
    }

    pub(in crate::editor) fn pending_proxy(&self) -> Option<GpuProxy> {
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
    pub(in crate::editor) fn restore_cached(&self) -> GpuProxy {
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
