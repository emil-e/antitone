//! Capture a roll's inputs and coordinate shared Film fit and prediction work.
use super::correction::Correction;
use crate::{
    Error, background,
    cancellation::Cancellation,
    evaluation,
    geometry::Orientation,
    processing::NegativeInput,
    project::SourceId,
    roll_analysis::{
        self,
        gpu::{
            CameraSampler,
            film_photo::{PhotoEvidence, PhotoPrediction, predict_photo},
            fit::{
                self, BaselineEvidence, BaselineFrame, FrameDomain, FrameMeasurements,
                InversionFrame,
            },
        },
    },
    scan::AnalysisInput,
    scan_regions::Areas,
    source::{SourceKey, SourceProvider},
    spatial_metadata::SourceRegions,
};
use glam::DVec2;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

mod areas;
#[cfg(all(test, target_os = "macos"))]
mod tests;

#[cfg(all(test, target_os = "macos"))]
use crate::roll_analysis::{MAX_SAMPLES_PER_FRAME, gpu::fit::MIN_PICTURE_SAMPLES};
#[cfg(test)]
use crate::{
    raw::Rect,
    roll_analysis::{FrameSamples, gpu::fit::SamplingEligibility},
};
pub(super) use areas::{Approved, Request, assemble_review, verify, verify_areas};
#[cfg(test)]
pub(super) use areas::{ReviewedPhoto, rect, review_windows};
#[cfg(test)]
use glam::DVec3;

pub(super) struct Estimate {
    negative: NegativeInput,
    votes: Vec<DVec2>,
    pub wb_rejections: Vec<(SourceId, String)>,
    baseline: BaselineEvidence,
}

#[derive(Default)]
pub(super) struct PhotoPredictions {
    pub poses: HashMap<SourceId, Orientation>,
    votes: Vec<DVec2>,
    pub wb_rejections: Vec<(SourceId, String)>,
}

impl Estimate {
    pub(super) fn negative(&self) -> NegativeInput {
        self.negative
    }

    pub(super) fn estimate_baseline(
        &self,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<roll_analysis::Proposal>, Error> {
        self.baseline
            .estimate(self.negative, &self.votes, cancelled)
    }
}

type Prediction = Result<Option<PhotoPrediction>, String>;

#[derive(PartialEq)]
struct PhotoBasis {
    source: SourceKey,
    negative: NegativeInput,
    scan: Orientation,
    capture: Option<Orientation>,
    picture: [[f64; 2]; 4],
    field: Option<Arc<crate::flat_field::FlatField>>,
}

type PhotoSlot = Arc<Mutex<Option<(PhotoBasis, Prediction)>>>;

#[derive(Clone, Default)]
pub(super) struct PhotoCache {
    slots: Arc<Mutex<HashMap<SourceId, PhotoSlot>>>,
    #[cfg(test)]
    forwards: Arc<std::sync::atomic::AtomicUsize>,
}

impl PhotoCache {
    pub(super) fn capture(&self, photos: impl Iterator<Item = SourceId>) -> Self {
        let mut slots = self.slots.lock().unwrap();
        let captured = photos
            .map(|id| (id, slots.entry(id).or_default().clone()))
            .collect();
        Self {
            slots: Arc::new(Mutex::new(captured)),
            #[cfg(test)]
            forwards: self.forwards.clone(),
        }
    }

    pub(super) fn retain(&self, mut live: impl FnMut(SourceId) -> bool) {
        self.slots.lock().unwrap().retain(|id, _| live(*id));
    }

    #[cfg(test)]
    pub(super) fn forwards(&self) -> usize {
        self.forwards.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn get_or_compute(
        &self,
        id: SourceId,
        basis: PhotoBasis,
        compute: impl FnOnce() -> Result<Option<Prediction>, Error>,
    ) -> Result<Option<Prediction>, Error> {
        let slot = self.slots.lock().unwrap().entry(id).or_default().clone();
        let mut slot = slot.lock().unwrap();
        if let Some((known, output)) = slot.as_ref()
            && known == &basis
        {
            return Ok(Some(output.clone()));
        }
        let output = compute()?;
        if let Some(result) = &output
            && result.is_ok()
        {
            *slot = Some((basis, result.clone()));
        }
        Ok(output)
    }
}

pub(super) struct Resources {
    pub correction: super::correction::Resources,
    #[cfg(test)]
    pub hold_correction: Option<super::correction::testing::Hold>,
    pub sources: Arc<dyn SourceProvider>,
    pub sampling_inputs: super::source_sampling::Sampler,
    pub initialization: Arc<crate::photo_acquisition::Initialization>,
}

struct FitFrame {
    key: SourceKey,
    grid: Arc<AnalysisInput>,
    photo_grid: Arc<AnalysisInput>,
    camera_to_ap1: glam::DMat3,
    capture_pose: Option<Orientation>,
}

impl FitFrame {
    fn domain(&self) -> FrameDomain {
        FrameDomain {
            area: self.grid.area(),
            camera_to_ap1: self.camera_to_ap1,
        }
    }
}

pub(super) struct CapturedRoll {
    evaluation: evaluation::Context,
    queue: crate::gpu::submission::Queue,
    request: Arc<Request>,
    correction: Option<Arc<Correction>>,
    frames: Vec<FitFrame>,
}

impl CapturedRoll {
    pub(super) async fn acquire(
        evaluation: evaluation::Context,
        queue: crate::gpu::submission::Queue,
        mut request: Request,
        resources: Resources,
        cancelled: &Cancellation,
    ) -> Result<Option<Self>, Error> {
        let Resources {
            correction,
            #[cfg(test)]
            hold_correction,
            sources,
            sampling_inputs,
            initialization,
        } = resources;
        let correction = futures_lite::future::or(
            async {
                cancelled.wait().await;
                Ok(None)
            },
            async {
                #[cfg(test)]
                if let Some(hold) = hold_correction {
                    hold.wait().await;
                }
                correction.acquire().await.map(Some).map_err(Error::Gpu)
            },
        )
        .await?;
        let Some(correction) = correction else {
            return Ok(None);
        };
        let project = &request.document.project;
        if project.sources.is_empty() {
            return Err(Error::UnusableSample("no roll photos"));
        }
        if project.input.flat_field().map(|settings| &settings.map)
            != correction.as_ref().map(|correction| correction.gpu.field())
        {
            return Err(Error::UnusableSample(
                "analysis correction snapshot changed",
            ));
        }
        let mut frames = Vec::with_capacity(project.sources.len());
        for source in project.source_ids() {
            let Some(samples) = sampling_inputs
                .acquire(
                    &request.document,
                    source,
                    &initialization,
                    sources.clone(),
                    cancelled,
                )
                .await?
            else {
                return Ok(None);
            };
            frames.push(FitFrame {
                camera_to_ap1: glam::DMat3::from_cols_array_2d(
                    &samples.key.development().camera_to_ap1,
                ),
                key: samples.key,
                grid: samples.grid,
                photo_grid: samples.photo_grid,
                capture_pose: samples.capture_orientation,
            });
        }

        request.document.capture_initialization(&initialization);
        verify(&request)?;
        Ok(Some(Self {
            evaluation,
            queue,
            request: Arc::new(request),
            correction,
            frames,
        }))
    }

    fn reviewed_areas(&self, index: usize) -> &Areas {
        let source = self.request.document.project.sources[index].id;
        &self
            .request
            .areas
            .entry(source)
            .expect("verified reviewed photo")
            .areas
    }

    fn regions(&self, index: usize) -> Option<&SourceRegions> {
        let source = self.request.document.project.sources[index].id;
        self.request
            .document
            .spatial_metadata
            .groups
            .iter()
            .flat_map(|group| &group.sources)
            .find(|row| row.input.source == source)
    }

    fn predict_photos(
        &self,
        cache: &PhotoCache,
        negative: NegativeInput,
        cancelled: &impl Fn() -> bool,
        mut progress: impl FnMut(usize, usize),
    ) -> Result<Option<PhotoPredictions>, Error> {
        let project = &self.request.document.project;
        let scan = project.input.scan_orientation();
        let mut photos = PhotoPredictions::default();
        let total = self.frames.len();
        for (index, (id, frame)) in project.source_ids().zip(&self.frames).enumerate() {
            if cancelled() {
                return Ok(None);
            }
            progress(index, total);
            let Some(picture) = self.reviewed_areas(index).picture else {
                photos
                    .wb_rejections
                    .push((id, "no reviewed picture support".into()));
                continue;
            };
            let basis = PhotoBasis {
                source: frame.key.clone(),
                negative,
                scan,
                capture: frame.capture_pose,
                picture,
                field: self
                    .correction
                    .as_ref()
                    .map(|correction| correction.gpu.field().clone()),
            };
            let Some(result) = cache.get_or_compute(id, basis, || {
                let prediction = predict_photo(
                    &self.evaluation,
                    &self.queue,
                    self.correction
                        .as_ref()
                        .map(|correction| correction.gpu.clone()),
                    PhotoEvidence {
                        grid: &frame.photo_grid,
                        camera_to_ap1: frame.camera_to_ap1,
                        scan,
                        capture_pose: frame.capture_pose,
                        picture,
                        negative,
                    },
                    cancelled,
                    |size, picture, support| {
                        #[cfg(test)]
                        cache
                            .forwards
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        crate::inference::photo_predictor().analyze(size, picture, support)
                    },
                )?;
                Ok(prediction.map(|result| result.map_err(|error| error.to_string())))
            })?
            else {
                return Ok(None);
            };
            match result {
                Ok(Some(photo)) => {
                    if let Some(vote) = photo.wb {
                        photos.votes.push(vote);
                    } else {
                        photos
                            .wb_rejections
                            .push((id, "no usable photo white balance vote".into()));
                    }
                    if let Some(pose) = photo.pose {
                        photos.poses.insert(id, pose);
                    }
                }
                Ok(None) => photos
                    .wb_rejections
                    .push((id, "no usable photo model input".into())),
                Err(error) => photos.wb_rejections.push((id, error)),
            }
        }
        progress(total, total);
        for (id, reason) in &photos.wb_rejections {
            log::debug!(source = id.0, reason = reason.as_str(); "analysis_wb_abstained");
        }
        Ok((!cancelled()).then_some(photos))
    }

    pub(super) fn source_keys(&self) -> impl Iterator<Item = (SourceId, SourceKey)> + '_ {
        self.request
            .document
            .project
            .source_ids()
            .zip(self.frames.iter().map(|frame| frame.key.clone()))
    }

    pub(super) async fn run_photos(
        self,
        cache: PhotoCache,
        negative: NegativeInput,
        cancelled: &Cancellation,
        progress: impl FnMut(usize, usize) + Send + 'static,
    ) -> Result<Option<PhotoPredictions>, Error> {
        let retired = cancelled.clone();
        Ok(background::compute(cancelled, move || {
            self.predict_photos(&cache, negative, &|| retired.is_cancelled(), progress)
        })
        .await?
        .flatten())
    }
}

pub(super) struct Fit {
    capture: CapturedRoll,
    owned: Vec<FrameMeasurements>,
}

impl Fit {
    pub(super) async fn acquire(
        evaluation: evaluation::Context,
        queue: crate::gpu::submission::Queue,
        request: Request,
        resources: Resources,
        cancelled: &Cancellation,
    ) -> Result<Option<Self>, Error> {
        Ok(
            CapturedRoll::acquire(evaluation, queue, request, resources, cancelled)
                .await?
                .map(|capture| Self {
                    owned: Vec::with_capacity(capture.frames.len()),
                    capture,
                }),
        )
    }

    fn sample_input(
        &mut self,
        index: usize,
        input: Arc<crate::scan::AnalysisInput>,
        cancelled: impl Fn() -> bool,
    ) -> Result<bool, Error> {
        if cancelled() {
            return Ok(false);
        }
        let active = input.area();
        if active != self.capture.frames[index].grid.area() {
            return Err(Error::InvalidParameter(
                "captured sample grid differs from source",
            ));
        }
        let evaluation = self.capture.evaluation.clone();
        let queue = self.capture.queue.clone();
        let sampler = CameraSampler::captured(
            &evaluation,
            &queue,
            input,
            self.capture.correction.as_ref().map(|c| c.gpu.clone()),
        )?;
        let frame = &self.capture.frames[index];
        let Some(measured) = fit::sample_frame(
            &sampler,
            active,
            frame.camera_to_ap1,
            self.capture.reviewed_areas(index),
            self.capture.regions(index),
            &cancelled,
        )?
        else {
            return Ok(false);
        };
        self.owned.push(measured);
        Ok(true)
    }

    #[cfg(test)]
    fn sampling_eligibility(
        &self,
        index: usize,
        active: Rect,
    ) -> Result<SamplingEligibility<'_>, Error> {
        SamplingEligibility::new(
            active,
            self.capture.reviewed_areas(index),
            self.capture.regions(index),
        )
    }

    #[cfg(test)]
    fn frame_samples(&self) -> Result<Vec<FrameSamples<'_>>, Error> {
        fit::supported_frames(self.owned.iter().map(|frame| FrameSamples {
            camera_to_ap1: frame.camera_to_ap1,
            picture: &frame.picture,
        }))
    }

    fn finish(
        self,
        cache: &PhotoCache,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<Estimate>, Error> {
        if cancelled() {
            return Ok(None);
        }
        let frames: Vec<_> = self
            .capture
            .frames
            .iter()
            .zip(&self.owned)
            .enumerate()
            .map(|(index, (frame, measurements))| InversionFrame {
                grid: &frame.grid,
                areas: self.capture.reviewed_areas(index),
                regions: self.capture.regions(index),
                measurements,
            })
            .collect();
        let field = self
            .capture
            .correction
            .as_ref()
            .map(|correction| correction.gpu.field().as_ref());
        let Some(negative) = fit::fit_inversion(
            &frames,
            self.capture.request.document.project.input.interpretation(),
            field,
            &cancelled,
        )?
        else {
            return Ok(None);
        };
        let Some(photos) = self
            .capture
            .predict_photos(cache, negative, &cancelled, |_, _| {})?
        else {
            return Ok(None);
        };
        verify(&self.capture.request)?;

        let baseline = BaselineEvidence::new(
            self.capture.evaluation,
            self.capture.queue,
            self.capture
                .correction
                .map(|correction| correction.gpu.clone()),
            self.capture
                .frames
                .iter()
                .zip(self.owned)
                .map(|(frame, measured)| BaselineFrame {
                    domain: frame.domain(),
                    picture: measured.picture,
                })
                .collect(),
        );
        Ok(Some(Estimate {
            negative,
            votes: photos.votes,
            wb_rejections: photos.wb_rejections,
            baseline,
        }))
    }

    #[cfg(test)]
    fn check_proposal(
        &self,
        proposal: &roll_analysis::Proposal,
        cancelled: &impl Fn() -> bool,
    ) -> Result<bool, Error> {
        verify(&self.capture.request)?;
        fit::check_proposal(
            &self.capture.evaluation,
            self.capture
                .correction
                .as_ref()
                .map(|correction| correction.gpu.as_ref()),
            self.capture.frames.iter().map(FitFrame::domain),
            proposal,
            cancelled,
        )
    }

    pub(super) async fn run_with_cache(
        self,
        cache: PhotoCache,
        cancelled: Cancellation,
        progress: impl FnMut(usize, usize),
    ) -> Result<Option<Estimate>, Error> {
        let Some(state) = self.sample(&cancelled, progress).await? else {
            return Ok(None);
        };
        let retired = cancelled.clone();
        Ok(background::compute(&cancelled, move || {
            state.finish(&cache, || retired.is_cancelled())
        })
        .await?
        .flatten())
    }

    async fn sample(
        mut self,
        cancelled: &Cancellation,
        mut progress: impl FnMut(usize, usize),
    ) -> Result<Option<Self>, Error> {
        let total = self.capture.frames.len();
        for index in 0..total {
            if cancelled.is_cancelled() {
                return Ok(None);
            }
            progress(index, total);
            let input = self.capture.frames[index].grid.clone();
            let retired = cancelled.clone();
            let measured = background::compute(cancelled, move || {
                let keep = self.sample_input(index, input, || retired.is_cancelled())?;
                Ok((self, keep))
            })
            .await?;
            let Some((next, keep)) = measured else {
                return Ok(None);
            };
            self = next;
            if !keep {
                return Ok(None);
            }
        }
        progress(total, total);
        Ok(Some(self))
    }

    #[cfg(test)]
    pub(super) async fn assert_dense_tail_above(self, minimum: DVec3) {
        let sampled = self
            .sample(&Cancellation::default(), |_, _| {})
            .await
            .unwrap()
            .unwrap();
        let frames = sampled.frame_samples().unwrap();
        let pictures: Vec<_> = frames
            .iter()
            .map(|frame| frame.picture)
            .filter(|picture| !picture.is_empty())
            .collect();
        // Bound the 0.5th-percentile rank after equal-frame subsampling. Count
        // *all* dark sites, so the bound is independent of which sites are kept.
        let equal_count = pictures.iter().map(|picture| picture.len()).min().unwrap();
        let rank = (equal_count * pictures.len() - 1) / 200;
        for channel in 0..3 {
            let dark_sites = pictures
                .iter()
                .flat_map(|picture| picture.iter())
                .filter(|sample| sample[channel] <= minimum[channel])
                .count();
            assert!(
                dark_sites <= rank,
                "holder tails in channel {channel}: {dark_sites} dark sites, rank {rank}"
            );
        }
    }
}
