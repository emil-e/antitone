//! Decode and render work with visible-before-eager GPU submission.
use super::{ImageKey, Product, Proxy, Version};
use crate::{
    Error, acquisition::Acquisition, rendering::preview::PreviewRenderer, source as source_loading,
};
use std::{path::PathBuf, sync::Arc};

pub(crate) struct Job {
    pub(crate) cancelled: crate::cancellation::Cancellation,
    pub(crate) ticket: super::Ticket,
    pub(crate) key: ImageKey,
    pub(crate) locator: PathBuf,
    pub(crate) render: bool,
    pub(crate) priority: source_loading::Priority,
    pub(crate) camera: Option<Arc<crate::rendering::preview::ThumbnailSource>>,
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
    source_hit: bool,
    pub(crate) disk_hit: bool,
    pub(crate) camera_reused: bool,
    pub(crate) calculation_seconds: f64,
    pub(crate) disk_seconds: f64,
    pub(crate) development_seconds: f64,
    pub(crate) image_seconds: f64,
}

#[cfg(test)]
pub(crate) async fn prepare_proxy(
    key: &super::ThumbnailSourceKey,
    locator: &std::path::Path,
    acquisition: &Acquisition,
    priority: source_loading::Priority,
    recipe: Option<&mut Arc<crate::image_recipe::ImageRecipe>>,
) -> Result<Arc<Proxy>, Error> {
    let (pixels, _) = acquisition
        .photos
        .proxy(locator, key.facts.clone(), key.mode, priority)
        .await?
        .acquire(&acquisition.previews, recipe)
        .await?;
    Ok(pixels)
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
        acquisition: Option<Acquisition>,
    ) -> Result<Outcome, Stopped> {
        match self {
            Self::Production(worker) => worker.process(job, acquisition.ok_or(Stopped)?).await,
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
    metrics: ThumbnailMetrics,
}

pub(crate) struct Worker {
    ready: std::sync::Mutex<ReadyWork>,
    #[cfg(test)]
    pub(crate) observe: Option<Arc<dyn Fn(crate::project::SourceId, bool) + Send + Sync>>,
    gpu: Arc<PreviewRenderer>,
}

impl Worker {
    fn active(&self, job: &Job) -> bool {
        !job.ticket.retired() && !job.cancelled.is_cancelled()
    }

    async fn prepare_input(
        job: &mut Job,
        acquisition: Acquisition,
        metrics: &mut ThumbnailMetrics,
    ) -> Result<Input, Error> {
        let source = &job.key.source;
        let request = acquisition
            .photos
            .proxy(
                &job.locator,
                source.facts.clone(),
                source.mode,
                job.priority,
            )
            .await?;
        let recipe = match &mut job.key.version {
            _ if !job.render => None,
            Version::Unavailable(reason) => return Err(Error::Gpu(reason.clone())),
            Version::Graded(recipe) if job.camera.is_some() => {
                request.reuse(recipe).await?;
                return Ok(Input::Retained);
            }
            Version::Graded(recipe) => Some(recipe),
            Version::Camera => None,
        };
        let (pixels, lookup) = request.acquire(&acquisition.previews, recipe).await?;
        metrics.source_hit = lookup.source_hit;
        metrics.disk_hit = lookup.disk_hit;
        metrics.disk_seconds = lookup.disk_seconds;
        Ok(Input::Proxy(pixels))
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
        let tick = std::time::Instant::now();
        let calculation = futures_lite::future::or(
            async {
                job.ticket.0.wait().await;
                Err(Error::Cancelled)
            },
            async {
                if let Some(camera) = &job.camera {
                    self.gpu
                        .retained_thumbnail(camera.clone(), recipe.clone(), job.key.target)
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
        work.metrics.camera_reused = job.camera.is_some();
        work.input = Ok(Input::Graded { proxy, calculation });
    }

    fn finish(&self, mut work: Work) -> Outcome {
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
            };
            // Camera acquisition completes for the document even if the GPU ticket retired.
            proper = true;
            if !job.render || !self.active(job) {
                return Ok(None);
            }
            if let Some(calculation) = calculation {
                let retired = || !self.active(job);
                let tick = std::time::Instant::now();
                let Some(view) = self.gpu.render_thumbnail(calculation?, &retired)? else {
                    return Ok(None);
                };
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
            source_cache_hit = work.metrics.source_hit,
            disk_cache_hit = work.metrics.disk_hit,
            proper,
            render = job.render,
            cancelled = !self.active(job),
            failed = image.is_err(),
            seconds = work.started.elapsed().as_secs_f64(),
            disk_seconds = work.metrics.disk_seconds,
            development_seconds = work.metrics.development_seconds,
            calculation_seconds = work.metrics.calculation_seconds,
            image_seconds = work.metrics.image_seconds,
            camera_reused = work.metrics.camera_reused;
            "thumbnail"
        );
        Outcome {
            ticket: work.job.ticket,
            key: work.job.key,
            image,
            proper,
            proxy: produced,
        }
    }
}

#[derive(Default)]
struct ReadyWork {
    pending: Vec<(Work, futures_channel::oneshot::Sender<Outcome>)>,
    running: bool,
}

impl Worker {
    #[cfg(test)]
    pub(crate) fn queued(&self) -> usize {
        self.ready.lock().unwrap().pending.len()
    }

    pub(crate) fn new(gpu: Arc<PreviewRenderer>) -> Arc<Self> {
        Arc::new(Self {
            gpu,
            ready: Default::default(),
            #[cfg(test)]
            observe: None,
        })
    }

    pub(crate) async fn process(
        self: Arc<Self>,
        mut job: Job,
        acquisition: Acquisition,
    ) -> Result<Outcome, Stopped> {
        #[cfg(test)]
        crate::background::await_dispatch().await;
        let cancelled = job.cancelled.clone();
        let started = std::time::Instant::now();
        let mut metrics = ThumbnailMetrics::default();
        let input = futures_lite::future::or(
            async {
                cancelled.wait().await;
                Ok(Input::Retired)
            },
            Self::prepare_input(&mut job, acquisition, &mut metrics),
        )
        .await;
        metrics.development_seconds = started.elapsed().as_secs_f64() - metrics.disk_seconds;
        let mut work = Work {
            job,
            input,
            started,
            metrics,
        };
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
        result.await.map_err(|_| Stopped)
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
