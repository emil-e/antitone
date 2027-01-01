use super::*;
use crate::{photo_acquisition::Photos, source_recipe::Inputs};
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(test)]
mod tests;
#[cfg(test)]
mod workflow_tests;

struct Request {
    key: ThumbnailSourceKey,
    locator: PathBuf,
    captures: Option<Arc<dyn crate::capture::CaptureProvider>>,
}

enum Completion {
    Image(Result<Option<egui::ColorImage>, String>),
    Stopped,
}

pub(super) struct Finished {
    identity: Arc<AtomicBool>,
    key: ThumbnailSourceKey,
    image: Completion,
}

#[cfg(test)]
struct Work {
    request: Request,
    cancelled: Arc<AtomicBool>,
    reply: futures_channel::oneshot::Sender<Result<Option<egui::ColorImage>, String>>,
}

async fn load_preview(request: Request, cancelled: Arc<AtomicBool>) -> Completion {
    if cancelled.load(Ordering::Relaxed) {
        return Completion::Image(Ok(None));
    }
    let Request {
        key,
        locator,
        captures,
    } = request;
    let Some(captures) = captures else {
        return Completion::Stopped;
    };

    let photos = Photos { captures };
    let source = match photos.source_key(&locator, &key.facts).await {
        Ok(native) => native,
        Err(error) => return Completion::Image(Err(error.to_string())),
    };
    let Inputs::Capture(native) = source.inputs() else {
        return Completion::Image(Ok(None));
    };
    let preview = photos.captures.load_preview(native.clone()).await;
    match crate::background::run(move |_| {
        if cancelled.load(Ordering::Relaxed) {
            return Ok(None);
        }
        preview.and_then(|preview| preview.as_deref().map(colour_image).transpose())
    })
    .await
    {
        Ok(image) => Completion::Image(image),
        Err(_) => Completion::Stopped,
    }
}

#[cfg(test)]
async fn load_controlled(
    commands: mpsc::Sender<Work>,
    request: Request,
    cancelled: Arc<AtomicBool>,
) -> Completion {
    let (reply, result) = futures_channel::oneshot::channel();
    if commands
        .send(Work {
            request,
            cancelled,
            reply,
        })
        .is_err()
    {
        return Completion::Stopped;
    }
    match result.await {
        Ok(image) => Completion::Image(image),
        Err(_) => Completion::Stopped,
    }
}

struct Pending {
    cancelled: Arc<AtomicBool>,
    _task: Option<crate::application::Task<()>>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

// Closing the executor drops the future before it drops the preview owner.
struct Retire(Arc<AtomicBool>);
impl Drop for Retire {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

enum CameraImage {
    Unavailable,
    Ready(egui::TextureHandle),
    // Keep completion and measured size when optional pixels leave; retry when they fit.
    Evicted { bytes: usize },
}

impl CameraImage {
    fn texture(&self) -> Option<&egui::TextureHandle> {
        match self {
            Self::Ready(texture) => Some(texture),
            Self::Unavailable | Self::Evicted { .. } => None,
        }
    }
}

pub(super) struct EmbeddedPreviews {
    entries: Vec<(ThumbnailSourceKey, CameraImage)>,
    enabled: bool,
    #[cfg(test)]
    controlled_load: Option<mpsc::Sender<Work>>,
    pending: Option<Pending>,
    visible: Vec<ThumbnailSourceKey>,
    budget: usize,
}

impl EmbeddedPreviews {
    pub(super) fn for_document(&self) -> Self {
        Self {
            enabled: self.enabled,
            budget: self.budget,
            #[cfg(test)]
            controlled_load: self.controlled_load.clone(),
            ..Self::default()
        }
    }
}

pub(super) const LIMIT: usize = 16 << 20;

impl Default for EmbeddedPreviews {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            enabled: false,
            #[cfg(test)]
            controlled_load: None,
            pending: None,
            visible: Vec::new(),
            budget: LIMIT,
        }
    }
}

impl EmbeddedPreviews {
    pub(super) fn new() -> Self {
        Self {
            enabled: true,
            ..Default::default()
        }
    }

    pub(super) fn cancel(&mut self) {
        if let Some(pending) = &self.pending {
            pending.cancelled.store(true, Ordering::Relaxed);
        }
    }

    fn entry_bytes(key: &ThumbnailSourceKey, image: &CameraImage) -> usize {
        let Some(texture) = image.texture() else {
            return 0;
        };
        let [width, height] = texture.size();
        std::mem::size_of::<ThumbnailSourceKey>()
            + key
                .facts
                .files()
                .leaves()
                .map(|file| file.retained_path_bytes())
                .sum::<usize>()
            + 1024
            + width * height * 4
    }

    pub(super) fn byte_len(&self) -> usize {
        self.entries
            .iter()
            .map(|(key, texture)| Self::entry_bytes(key, texture))
            .sum()
    }

    pub(super) fn set_budget(&mut self, budget: usize) {
        self.budget = budget;
        self.trim();
    }

    fn trim(&mut self) {
        let mut bytes = self.byte_len();
        while bytes > self.budget {
            let Some(index) = self
                .entries
                .iter()
                .position(|(key, image)| image.texture().is_some() && !self.visible.contains(key))
            else {
                break;
            };
            let (key, image) = &mut self.entries[index];
            let released = Self::entry_bytes(key, image);
            *image = CameraImage::Evicted { bytes: released };
            bytes = bytes.saturating_sub(released);
        }
    }

    pub(super) fn start<'scope>(
        &mut self,
        document: &Document,
        captures: Option<Arc<dyn crate::capture::CaptureProvider>>,
        context: &egui::Context,
        executor: &Executor<'scope>,
        publish: impl FnOnce(Finished) + 'scope,
    ) {
        let Some((request, cancelled)) = self.begin(document, captures) else {
            return;
        };

        let key = request.key.clone();
        let fallback_key = key.clone();
        let identity = cancelled.clone();
        let retire = Retire(cancelled.clone());
        #[cfg(test)]
        let controlled = self.controlled_load.clone();
        let task = executor.spawn(async move {
            let _retire = retire;
            #[cfg(test)]
            let image = if let Some(commands) = controlled {
                load_controlled(commands, request, identity.clone()).await
            } else {
                load_preview(request, identity.clone()).await
            };
            #[cfg(not(test))]
            let image = load_preview(request, identity.clone()).await;

            publish(Finished {
                identity,
                key,
                image,
            });
        });

        if let Some(task) = task {
            self.pending.as_mut().expect("admitted preview")._task = Some(task);
        } else {
            self.complete(
                Finished {
                    identity: cancelled,
                    key: fallback_key,
                    image: Completion::Stopped,
                },
                document,
                context,
            );
        }
    }

    fn begin(
        &mut self,
        document: &Document,
        captures: Option<Arc<dyn crate::capture::CaptureProvider>>,
    ) -> Option<(Request, Arc<AtomicBool>)> {
        if self.pending.is_some() || !self.enabled {
            return None;
        }
        self.entries.retain(|(key, _)| current(key, document));
        let mut candidates = document.project.photo_ids().collect::<Vec<_>>();
        candidates.sort_by_key(|id| !self.visible.iter().any(|key| key.id == *id));
        let retained = self.byte_len();
        let id = candidates.into_iter().find_map(|id| {
            let source = document.project.photo(id).ok()?;
            let key = ThumbnailSourceKey::for_document(source, document);
            if !matches!(key.facts.files(), Inputs::Capture(_)) {
                return None;
            }
            match self.entries.iter().find(|(candidate, _)| candidate == &key) {
                None => Some(id),
                Some((_, CameraImage::Evicted { bytes }))
                    if self.visible.contains(&key)
                        || retained.saturating_add(*bytes) <= self.budget =>
                {
                    Some(id)
                }
                Some(_) => None,
            }
        })?;

        let key = ThumbnailSourceKey::for_document(document.project.photo(id).ok()?, document);
        let locator = document.capture_path(id).ok()?;
        let cancelled = Arc::new(AtomicBool::new(false));
        self.pending = Some(Pending {
            cancelled: cancelled.clone(),
            _task: None,
        });
        Some((
            Request {
                key,
                locator,
                captures,
            },
            cancelled,
        ))
    }

    /// Consume a current completion, even if cancellation or changed inputs prevent publication.
    pub(super) fn complete(
        &mut self,
        finished: Finished,
        document: &Document,
        context: &egui::Context,
    ) -> bool {
        let Finished {
            identity,
            key,
            image,
        } = finished;
        if !self
            .pending
            .as_ref()
            .is_some_and(|pending| Arc::ptr_eq(&pending.cancelled, &identity))
        {
            return false;
        }
        let pending = self.pending.take().unwrap();
        if matches!(&image, Completion::Stopped) {
            self.enabled = false;
        }
        if pending.cancelled.load(Ordering::Relaxed) || !current(&key, document) {
            return true;
        }
        let texture = match image {
            Completion::Image(Ok(Some(image))) => Some(context.load_texture(
                "embedded camera preview",
                image,
                egui::TextureOptions::LINEAR,
            )),
            Completion::Image(Ok(None)) | Completion::Stopped => None,
            Completion::Image(Err(reason)) => {
                log::debug!(
                    photo_id = key.id.0,
                    error = reason.as_str();
                    "embedded_preview_unavailable"
                );
                None
            }
        };
        self.entries.retain(|(candidate, _)| candidate != &key);
        self.entries.push((
            key,
            texture.map_or(CameraImage::Unavailable, CameraImage::Ready),
        ));
        self.trim();
        true
    }

    pub(super) fn get(&self, key: &ThumbnailSourceKey) -> Option<&egui::TextureHandle> {
        self.entries
            .iter()
            .find(|(candidate, _)| candidate == key)
            .and_then(|(_, image)| image.texture())
    }

    pub(super) fn request_visible(&mut self, wanted: Vec<ThumbnailSourceKey>) {
        // Touch visible entries without discarding recently seen navigation feedback.
        for image in &wanted {
            if let Some(index) = self.entries.iter().position(|(key, _)| key == image) {
                let entry = self.entries.remove(index);
                self.entries.push(entry);
            }
        }
        self.visible = wanted;
        self.trim();
    }

    pub(super) fn pending(&self) -> bool {
        self.pending.is_some()
    }
}

fn current(key: &ThumbnailSourceKey, document: &Document) -> bool {
    document
        .project
        .photo(key.id)
        .ok()
        .is_some_and(|source| ThumbnailSourceKey::for_document(source, document) == *key)
}

fn colour_image(preview: &crate::embedded_preview::Preview) -> Result<egui::ColorImage, String> {
    let rgb = preview.source_srgb()?;
    Ok(rgb_image(&rgb))
}

fn rgb_image(rgb: &image::RgbImage) -> egui::ColorImage {
    egui::ColorImage::from_rgb([rgb.width() as usize, rgb.height() as usize], rgb.as_raw())
}
