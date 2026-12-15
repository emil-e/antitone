use super::*;
use crate::{adjustment_layers::AdjustmentLayerSettings, project_fixtures::ProjectFixture};
use std::path::PathBuf;

fn array(r: Rect) -> [u32; 4] {
    [r.x, r.y, r.width, r.height]
}
use crate::{
    coverage::Coverage,
    editor::{
        Document, DocumentScope, Editor, InputSettings,
        analysis::{
            Outcome,
            preparation_tests::{fixture_document, observed},
            proposed_document, testing,
        },
        source, source_loading,
        source_sampling::Sampler,
    },
    scan::DevelopedSource,
    scan_regions::Areas,
};

mod boundaries;
mod correction;
mod film_edges;
mod interpretation;

impl Fit {
    fn sample_acquired(&mut self, index: usize) -> Result<bool, Error> {
        self.sample_input(index, self.capture.frames[index].grid.clone(), || false)
    }
}

struct Resources {
    sources: Arc<dyn SourceProvider>,
    sampling_inputs: Sampler,
    initialization: Arc<crate::photo_acquisition::Initialization>,
    device: wgpu::Device,
    queue: crate::gpu::submission::Queue,
    renderers: Arc<crate::editor::display::DisplayFixture>,
}

impl Resources {
    fn fit(&self, request: Request, input: Option<Arc<Correction>>) -> Result<Fit, Error> {
        let renderer = self.renderers.get(&self.device, &self.queue)?;
        pollster::block_on(Fit::acquire(
            renderer.evaluation().clone(),
            self.queue.clone(),
            request,
            super::Resources {
                correction: input.into(),
                hold_correction: None,
                sources: self.sources.clone(),
                sampling_inputs: self.sampling_inputs.clone(),
                initialization: self.initialization.clone(),
            },
            &Cancellation::default(),
        ))
        .map(|fit| fit.expect("uncancelled fitting acquisition"))
    }

    async fn acquire(
        &self,
        request: Arc<Request>,
        index: usize,
        cancelled: Cancellation,
    ) -> Result<Option<Arc<DevelopedSource>>, Error> {
        let physical = request.document.source_input(
            request.document.project.sources[index].id,
            &self.initialization,
        )?;
        futures_lite::future::or(
            async {
                cancelled.wait().await;
                Ok(None)
            },
            async {
                physical
                    .source(self.sources.as_ref(), crate::source::Priority::Foreground)
                    .await
                    .map(|acquired| Some(acquired.developed().clone()))
            },
        )
        .await
    }
}

async fn run(
    request: Request,
    input: Option<Arc<Correction>>,
    resources: Resources,
    cancelled: Cancellation,
    progress: impl FnMut(usize, usize),
) -> Result<Option<Outcome>, Error> {
    let renderer = resources
        .renderers
        .get(&resources.device, &resources.queue)?;
    let state = Fit::acquire(
        renderer.evaluation().clone(),
        resources.queue,
        request,
        super::Resources {
            correction: input.into(),
            hold_correction: None,
            sources: resources.sources,
            sampling_inputs: resources.sampling_inputs,
            initialization: resources.initialization,
        },
        &cancelled,
    )
    .await?;
    match state {
        Some(state) => state.run_for_test(cancelled, progress).await,
        None => Ok(None),
    }
}

impl Fit {
    async fn run_for_test(
        self,
        cancelled: Cancellation,
        progress: impl FnMut(usize, usize),
    ) -> Result<Option<Outcome>, Error> {
        let request = self.capture.request.clone();
        let Some(estimate) = self
            .run_with_cache(PhotoCache::default(), cancelled.clone(), progress)
            .await?
        else {
            return Ok(None);
        };
        Outcome::from_estimate(&request, &estimate, || cancelled.is_cancelled())
    }

    fn finish_for_test(self, cancelled: impl Fn() -> bool) -> Result<Option<Outcome>, Error> {
        let request = self.capture.request.clone();
        let Some(estimate) = self.finish(&PhotoCache::default(), &cancelled)? else {
            return Ok(None);
        };
        Outcome::from_estimate(&request, &estimate, cancelled)
    }
}

fn request() -> (
    Request,
    tempfile::TempDir,
    wgpu::Device,
    crate::gpu::submission::Queue,
) {
    let (document, directory, device, queue) = fixture_document();
    let areas = approved(&document);
    (Request { document, areas }, directory, device, queue)
}

fn approved(document: &Document) -> Approved {
    testing::authored_areas(document, |id| {
        let active = document.fixture_area(id).into();
        let mut areas = Areas::default();
        areas.edit_opening(Coverage::rectangle(active));
        areas.edit_picture(Coverage::rectangle(rect([96, 96, 320, 320])));
        areas
    })
}

fn input(services: &Resources, request: &Request) -> Option<Arc<Correction>> {
    Correction::prepare(
        &services.device,
        request.document.project.input.flat_field(),
        None,
    )
    .unwrap()
}

#[test]
fn captured_inputs_fit_reviewed_support_and_keep_only_bounded_statistics_per_frame() {
    let (mut request, _directory, device, queue) = request();
    request.document.spatial_metadata =
        Arc::new(testing::AuthoredRebate::Roll.metadata(&request.document));
    request.areas.entries[0]
        .areas
        .edit_picture(Coverage::rectangle(rect([360, 96, 320, 320])));
    request.document.project.sources.reverse();
    request.document.project.set_gamma(0.7);
    let before = request.document.project.clone();
    let (scheduler, _) = observed();
    let mut services = Resources {
        initialization: Arc::default(),
        sampling_inputs: Default::default(),
        sources: scheduler.provider(),
        device: device.clone(),
        queue,
        renderers: Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
    };
    let captured = input(&services, &request);
    let mut state = services.fit(request.clone(), captured.clone()).unwrap();
    let retained = crate::editor::source_sampling::SamplingInputs::for_document(
        &request.document,
        &services.initialization,
    );
    services.sampling_inputs = retained.access();
    for id in before.source_ids() {
        assert!(
            pollster::block_on(services.sampling_inputs.acquire(
                &request.document,
                id,
                &services.initialization,
                services.sources.clone(),
                &Cancellation::default(),
            ))
            .unwrap()
            .is_some()
        );
    }
    let mut retained_state = services.fit(request.clone(), captured.clone()).unwrap();

    let mut other = crate::editor::Document::default();
    let wrong = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw/bare-light.dng");
    other.import(&[wrong]).unwrap();
    let wrong_grid = pollster::block_on(Sampler::default().acquire(
        &other,
        other.project.sources[0].id,
        &Default::default(),
        services.sources.clone(),
        &Cancellation::default(),
    ))
    .unwrap()
    .unwrap()
    .grid;
    let mut rejected = services.fit(request.clone(), captured.clone()).unwrap();
    assert!(matches!(
        rejected.sample_input(0, wrong_grid, || false),
        Err(Error::InvalidParameter(
            "captured sample grid differs from source"
        ))
    ));
    assert!(
        rejected.owned.is_empty(),
        "incompatible retained data must not silently fall back to source statistics"
    );

    for index in 0..before.sources.len() {
        assert!(state.sample_acquired(index).unwrap());
        assert!(retained_state.sample_acquired(index).unwrap());
        let frame = &state.owned[index];
        let reused = &retained_state.owned[index];
        assert_eq!(reused.rebate, frame.rebate);
        assert_eq!(reused.picture, frame.picture);
        let active = state.capture.frames[index].grid.area();
        let support = state.sampling_eligibility(index, active).unwrap();
        let reviewed_x = if index == 0 { 96..416 } else { 360..680 };
        let admitted: Vec<_> = (active.x..active.x + active.width)
            .filter(|&x| support.picture(rect([x, 250, 1, 1])))
            .collect();
        assert!(!admitted.is_empty());
        assert!(admitted.iter().all(|x| reviewed_x.contains(x)));
        assert!(frame.rebate.len() <= MAX_SAMPLES_PER_FRAME);
        assert!((MIN_PICTURE_SAMPLES..=MAX_SAMPLES_PER_FRAME).contains(&frame.picture.len()));
    }
    assert_eq!(state.owned.len(), before.sources.len());
    drop(state);
    drop(retained_state);
    let outcome = futures_lite::future::block_on(run(
        request.clone(),
        captured,
        services,
        Cancellation::default(),
        |_, _| {},
    ))
    .unwrap()
    .unwrap();
    assert_eq!(outcome.frames, 2);
    let after = outcome.project(&before);
    // Authored camera codes: clean film is 3000 at a 4031 white level.
    assert!(
        after
            .dmin()
            .unwrap()
            .iter()
            .all(|v| (v - 3000. / 4031.).abs() <= 2. / 65535.)
    );
    assert_eq!(after.input.gamma(), 0.7);
    for id in before.source_ids() {
        assert_eq!(
            after
                .source(id)
                .unwrap()
                .adjustment_layers
                .as_ref()
                .unwrap()
                .records()[0]
                .adjustment
                .photo,
            AdjustmentLayerSettings::default()
        );
    }
    assert_eq!(request.document.project, before);

    scheduler.close();
}

#[test]
fn cancellation_after_sampling_cannot_return_a_partially_fitted_document() {
    let (request, _directory, device, queue) = request();
    let before = request.document.project.clone();
    let (scheduler, _) = observed();
    let services = Resources {
        initialization: Arc::default(),
        sampling_inputs: Default::default(),
        sources: scheduler.provider(),
        device: device.clone(),
        queue,
        renderers: Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
    };
    let captured = input(&services, &request);
    let cancelled = Cancellation::default();
    let control = cancelled.clone();
    let result = futures_lite::future::block_on(run(
        request.clone(),
        captured,
        services,
        cancelled,
        move |done, total| {
            if done == total {
                control.cancel();
            }
        },
    ))
    .unwrap();
    assert!(result.is_none());
    assert_eq!(request.document.project, before);
    scheduler.close();
}
