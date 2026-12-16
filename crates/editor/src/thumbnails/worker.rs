//! Decode and render work with visible-before-eager GPU submission.
use super::{ImageKey, Product, Proxy, SourceKey, Version, disk};
use crate::{
    Error,
    image_recipe::ImageRecipe,
    photo_acquisition::{inspect_development, resolve_development},
    project::SourceId,
    rendering::preview::PreviewRenderer,
    source::{self as source_loading, SourceFile, SourceKey as NativeKey, SourceProvider},
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub(crate) struct Job {
    pub(crate) cancelled: crate::cancellation::Cancellation,
    pub(crate) ticket: super::Ticket,
    pub(crate) key: ImageKey,
    pub(crate) locator: PathBuf,
    pub(crate) render: bool,
    pub(crate) priority: source_loading::Priority,
    // Starting exposure belongs to the previous card's photo, not to its camera pixels.
    pub(crate) previous: Option<(SourceId, Arc<Product>)>,
}

pub(crate) struct Outcome {
    pub(crate) proxy: Option<Arc<Proxy>>,
    pub(crate) ticket: super::Ticket,
    pub(crate) key: ImageKey,
    pub(crate) image: Result<Option<Arc<Product>>, String>,
    pub(crate) proper: bool,
}

#[derive(Default, Debug)]
pub(crate) struct ThumbnailMetrics {
    pub(crate) disk_hit: bool,
    pub(crate) camera_reused: bool,
    pub(crate) calculation_seconds: f64,
    pub(crate) disk_seconds: f64,
    pub(crate) development_seconds: f64,
    pub(crate) image_seconds: f64,
}

// Camera-only work supplies the raw proxy and viewing facts; a graded request can also
// complete its captured Digital recipe without consulting the live project.
pub(crate) async fn prepare_proxy(
    key: &SourceKey,
    locator: &Path,
    sources: &dyn SourceProvider,
    priority: source_loading::Priority,
    cached: Option<Arc<Proxy>>,
    recipe: Option<&mut Arc<ImageRecipe>>,
) -> Result<Arc<Proxy>, Error> {
    let previously_bound = key.development().is_ok();
    let development = resolve_development(sources, &key.facts, key.mode).await?;
    let native = NativeKey::from_file(
        SourceFile::new(locator.to_owned(), key.facts.file.clone()),
        development,
    );
    if let Some(recipe) = &recipe {
        let binding = &recipe.neutral.binding;
        if !binding.matches_file(native.file().path())
            || binding.development() != native.development()
        {
            return Err(Error::Raw(
                "proxy request differs from the photographic recipe".into(),
            ));
        }
    }

    let proxy = match cached {
        Some(proxy) => proxy,
        None => sources.load_proxy(native.clone(), priority).await?,
    };
    if let Some(recipe) = recipe {
        if !native.matches_proxy(&proxy)
            || !proxy.matches_provenance(native.file(), native.development())
        {
            return Err(Error::Raw("proxy differs from requested source".into()));
        }
        let input = recipe.neutral.input;
        if !input.is_negative() && recipe.neutral.starting_exposure().is_none() {
            let facts = key.facts.clone();
            let value = if let Some(known) = facts.reference.get() {
                Some(known.clone())
            } else {
                let preview = sources.load_preview(native).await;
                let pixels = proxy.clone();
                crate::background::run(move |_| {
                    crate::photo_preparation::meter_proxy(
                        &facts.reference,
                        input,
                        &pixels,
                        preview,
                    );
                    facts.reference.get().cloned()
                })
                .await
                .map_err(|_| Error::UnusableSample("proxy preparation worker panicked"))?
            };
            Arc::make_mut(recipe).neutral.reference = value;
        }
    } else if previously_bound && sources.known_viewing(&native).is_none() {
        inspect_development(sources, &key.facts, key.mode).await?;
    }
    Ok(proxy)
}

fn make_image(
    gpu: &PreviewRenderer,
    job: &Job,
    proxy: &Proxy,
    active: &impl Fn() -> bool,
    metrics: &mut ThumbnailMetrics,
) -> Result<Option<Arc<Product>>, Error> {
    if !active() {
        return Ok(None);
    }
    let tick = std::time::Instant::now();
    let image = gpu.resident_proxy(
        proxy,
        job.key.source.development()?.layout.active_area,
        job.key.target,
    )?;
    metrics.image_seconds = tick.elapsed().as_secs_f64();
    Ok(active().then(|| Product::camera(image)))
}

#[cfg(test)]
pub(crate) struct Submission {
    pub job: Job,
    pub reply: futures_channel::oneshot::Sender<Outcome>,
}

#[derive(Clone)]
pub(crate) enum Services {
    Production(Arc<Worker>),
    #[cfg(test)]
    Controlled(std::sync::mpsc::Sender<Submission>),
}

#[derive(Debug)]
pub(crate) struct Stopped;

impl Services {
    pub async fn process(
        self,
        job: Job,
        sources: Option<Arc<dyn crate::source::SourceProvider>>,
    ) -> Result<Outcome, Stopped> {
        match self {
            Self::Production(worker) => worker.process(job, sources.ok_or(Stopped)?).await,
            #[cfg(test)]
            Self::Controlled(commands) => {
                let (reply, result) = futures_channel::oneshot::channel();
                commands
                    .send(Submission { job, reply })
                    .map_err(|_| Stopped)?;
                result.await.map_err(|_| Stopped)
            }
        }
    }
}

enum Input {
    Proxy(Arc<Proxy>),
    Missing,
    Retained,
    Graded {
        proxy: Option<Arc<Proxy>>,
        calculation: Result<crate::rendering::preview::ThumbnailCalculation, Error>,
    },
    Retired,
}

struct Work {
    job: Job,
    input: Result<Input, Error>,
    started: std::time::Instant,
    cache_hit: bool,
    metrics: ThumbnailMetrics,
}

pub(crate) struct Worker {
    ready: std::sync::Mutex<ReadyWork>,
    #[cfg(test)]
    pub(crate) observe: Option<Arc<dyn Fn(SourceId, bool) + Send + Sync>>,
    gpu: Arc<PreviewRenderer>,
    disk: Option<disk::DiskCache>,
}

impl Worker {
    fn active(&self, job: &Job) -> bool {
        !job.ticket.retired() && !job.cancelled.is_cancelled()
    }

    fn begin(&self, mut job: Job, cached: Option<Arc<Proxy>>) -> Work {
        let started = std::time::Instant::now();
        let cache_hit = cached.is_some();
        let mut metrics = ThumbnailMetrics::default();
        let input = (|| {
            if job.cancelled.is_cancelled() {
                return Ok(Input::Retired);
            }
            if job.render {
                let expected = match &mut job.key.version {
                    Version::Camera => None,
                    Version::Graded(recipe) => Some(recipe),
                    Version::Unavailable(reason) => return Err(Error::Gpu(reason.clone())),
                };
                if let (Some(recipe), Some((photo, previous))) = (
                    expected,
                    job.previous.as_ref().and_then(|(photo, product)| {
                        product.positive().map(|frame| (*photo, frame))
                    }),
                ) {
                    if recipe.neutral.input.is_negative()
                        || recipe.neutral.starting_exposure().is_some()
                    {
                        return Ok(Input::Retained);
                    }
                    if let Some(previous) = previous.capture().recipe()
                        && photo == job.key.source.id
                        && previous.neutral.binding == recipe.neutral.binding
                        && let Some(reference) = previous.neutral.starting_exposure()
                    {
                        Arc::make_mut(recipe).neutral.reference = Some(reference.clone());
                        return Ok(Input::Retained);
                    }
                    // The camera arguments can be retained across modes even when
                    // the Digital exposure still needs a proxy and preview to meter.
                }
            }
            let cached = cached.or_else(|| {
                let disk = self.disk.as_ref()?;
                let tick = std::time::Instant::now();
                let result = disk.load(&job.key.source);
                metrics.disk_seconds = tick.elapsed().as_secs_f64();
                match result {
                    Ok(proxy) => {
                        metrics.disk_hit = proxy.is_some();
                        proxy
                    }
                    Err(error) => {
                        log::debug!(
                            source_id = job.key.source.id.0,
                            error = error.to_string().as_str();
                            "thumbnail_disk_cache_miss"
                        );
                        None
                    }
                }
            });
            if let Some(proxy) = cached {
                return Ok(Input::Proxy(proxy));
            }
            if job.cancelled.is_cancelled() {
                return Ok(Input::Retired);
            }
            Ok(Input::Missing)
        })();
        Work {
            job,
            input,
            started,
            cache_hit,
            metrics,
        }
    }

    async fn compose(&self, work: &mut Work) {
        let job = &work.job;
        let Some(recipe) = job
            .key
            .version
            .recipe()
            .filter(|_| job.render && self.active(job))
        else {
            return;
        };
        let proxy = match &work.input {
            Ok(Input::Retained) => None,
            Ok(Input::Proxy(proxy)) => Some(proxy.clone()),
            _ => return,
        };
        let previous = job
            .previous
            .as_ref()
            .and_then(|(_, product)| product.positive());
        let tick = std::time::Instant::now();
        let calculation = futures_lite::future::or(
            async {
                job.ticket.0.wait().await;
                Err(Error::Cancelled)
            },
            async {
                if let Some(frame) = previous {
                    self.gpu
                        .retained_thumbnail(frame, recipe.clone(), job.key.target)
                        .await
                } else {
                    self.gpu
                        .camera_thumbnail(
                            proxy.as_ref().expect("new thumbnail requires a proxy"),
                            recipe.clone(),
                            job.key.target,
                        )
                        .await
                }
            },
        )
        .await;
        work.metrics.calculation_seconds = tick.elapsed().as_secs_f64();
        work.metrics.camera_reused = previous.is_some();
        work.input = Ok(Input::Graded { proxy, calculation });
    }

    fn finish(&self, mut work: Work) -> Completion {
        let mut proper = false;
        let mut produced = None;
        let job = &work.job;
        let image = (|| {
            if job.cancelled.is_cancelled() {
                return Ok(None);
            }
            let calculation = match work.input? {
                Input::Graded { proxy, calculation } => {
                    produced = proxy;
                    Some(calculation)
                }
                Input::Proxy(proxy) => {
                    produced = Some(proxy);
                    None
                }
                Input::Retained | Input::Retired => return Ok(None),
                Input::Missing => unreachable!("source acquisition precedes proxy work"),
            };
            // Proper CPU/disk completion is document demand, not the disposable GPU ticket.

            if let Some(proxy) = &produced
                && let Some(disk) = &self.disk
                && let Err(error) = disk.store_if_missing(&job.key.source, proxy)
            {
                log::warn!(
                    source_id = job.key.source.id.0,
                    error = error.to_string().as_str();
                    "thumbnail_disk_cache_write_failed"
                );
            }
            proper = true;
            if !job.render || !self.active(job) {
                return Ok(None);
            }
            if let Some(calculation) = calculation {
                let retired = || !self.active(job);
                let tick = std::time::Instant::now();
                let view = self.gpu.render_thumbnail(calculation?, &retired)?;
                if !self.gpu.finish_frame(&view, &retired)? {
                    return Ok(None);
                }
                work.metrics.image_seconds = tick.elapsed().as_secs_f64();
                return Ok(Some(Arc::new(Product::Graded(view))));
            }
            make_image(
                &self.gpu,
                job,
                produced.as_ref().expect("inspection requires a proxy"),
                &|| self.active(job),
                &mut work.metrics,
            )
        })()
        .map_err(|error: Error| error.to_string());
        log::debug!(
            source_id = job.key.source.id.0,
            target:? = job.key.target,
            source_cache_hit = work.cache_hit,
            disk_cache_hit = work.metrics.disk_hit,
            proper,
            render = job.render,
            cancelled = !self.active(job),
            failed = image.is_err(),
            seconds = work.started.elapsed().as_secs_f64(),
            phases:? = work.metrics;
            "thumbnail"
        );
        let mut key = job.key.clone();
        if let Ok(Some(product)) = &image
            && let Some(view) = product.positive()
        {
            key.version = Version::Graded(
                view.capture()
                    .recipe()
                    .expect("graded thumbnail recipe")
                    .clone(),
            );
        }
        Completion {
            outcome: Outcome {
                proxy: None,
                ticket: work.job.ticket,
                key,
                image,
                proper,
            },
            proxy: produced,
        }
    }
}

struct Completion {
    outcome: Outcome,
    proxy: Option<Arc<Proxy>>,
}

#[derive(Default)]
struct ReadyWork {
    pending: Vec<(Work, futures_channel::oneshot::Sender<Completion>)>,
    running: bool,
}

impl Worker {
    #[cfg(test)]
    pub(crate) fn queued(&self) -> usize {
        self.ready.lock().unwrap().pending.len()
    }

    pub(crate) fn new(gpu: Arc<PreviewRenderer>, disk: Option<disk::DiskCache>) -> Arc<Self> {
        Arc::new(Self {
            gpu,
            disk,
            ready: Default::default(),
            #[cfg(test)]
            observe: None,
        })
    }

    pub(crate) async fn process(
        self: Arc<Self>,
        job: Job,
        sources: Arc<dyn crate::source::SourceProvider>,
    ) -> Result<Outcome, Stopped> {
        let cancelled = job.cancelled.clone();
        let cached = job
            .key
            .source
            .store_key_at(&job.locator)
            .and_then(|key| sources.available_proxy(&key));
        let worker = self.clone();
        let mut work = crate::background::run(move |_| worker.begin(job, cached))
            .await
            .map_err(|_| Stopped)?;
        let job = &mut work.job;
        let recipe = if job.render {
            job.key.version.recipe_mut()
        } else {
            None
        };
        if matches!(&work.input, Ok(Input::Missing))
            || (recipe.is_some() && matches!(&work.input, Ok(Input::Proxy(_))))
        {
            let cached = match &work.input {
                Ok(Input::Proxy(proxy)) => Some(proxy.clone()),
                _ => None,
            };
            work.input = futures_lite::future::or(
                async {
                    job.cancelled.wait().await;
                    Ok(Input::Retired)
                },
                async {
                    prepare_proxy(
                        &job.key.source,
                        &job.locator,
                        sources.as_ref(),
                        job.priority,
                        cached,
                        recipe,
                    )
                    .await
                    .map(Input::Proxy)
                },
            )
            .await;
        }
        work.metrics.development_seconds =
            work.started.elapsed().as_secs_f64() - work.metrics.disk_seconds;
        self.compose(&mut work).await;
        let (reply, result) = futures_channel::oneshot::channel();
        let start = {
            let mut ready = self.ready.lock().unwrap();
            ready.pending.push((work, reply));
            let start = !ready.running;
            ready.running = true;
            start
        };
        if start {
            // One pool job drains ready CPU/GPU work; native/preview waits stay in futures.
            blocking::unblock(move || self.drain()).detach();
        }
        let completion = result.await.map_err(|_| Stopped)?;
        let mut outcome = completion.outcome;
        if !cancelled.is_cancelled() {
            outcome.proxy = completion.proxy;
        }
        Ok(outcome)
    }

    fn drain(&self) {
        loop {
            let next = {
                let mut ready = self.ready.lock().unwrap();
                let index = ready
                    .pending
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, (work, _))| work.job.priority)
                    .map(|(index, _)| index);
                match index {
                    Some(index) => Some(ready.pending.remove(index)),
                    None => {
                        ready.running = false;
                        None
                    }
                }
            };
            let Some((work, reply)) = next else {
                return;
            };
            if let Ok(outcome) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                #[cfg(test)]
                let id = work.job.key.source.id;
                #[cfg(test)]
                if let Some(observe) = &self.observe {
                    observe(id, true);
                }
                let outcome = self.finish(work);
                #[cfg(test)]
                if let Some(observe) = &self.observe {
                    observe(id, false);
                }
                outcome
            })) {
                let _ = reply.send(outcome);
            }
        }
    }
}
