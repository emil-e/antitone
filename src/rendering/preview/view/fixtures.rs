//! Explicit prefix requests used by numerical, spatial and lifetime fixtures.

use super::*;
use crate::evaluation as e;

mod authoring;

pub(crate) type FixtureDisplay = (
    Arc<crate::photographic::stages::look::Looks>,
    Arc<crate::photographic::stages::display_rendering::Targets>,
);

pub(super) struct FixtureArgument {
    pub(super) spec: SourceRequest,
    pub(super) definition: e::Value,
    pub(super) supplied: e::SuppliedImage,
}

impl SourceRequest {
    pub fn underlay(&self) -> Result<Self, Error> {
        self.clone().with_frame(underlay_frame(self.frame())?)
    }
}

impl PreparedRaster {
    pub(super) fn from_neutral_samples(
        spec: SourceRequest,
        renderer: Arc<crate::render_fixture::RenderFixture>,
        kernels: Arc<ViewKernels>,
        pixels: wgpu::Buffer,
    ) -> Self {
        let region = spec.input_region().expect("declared sample grid");
        let definition = e::borrowed_input(e::Domain {
            bounds: Some(region),
            grid: e::Grid {
                coverage: 8,
                ..e::Grid::from(spec.plan().output())
            },
        });
        Self {
            spec,
            fixture_display: Some((renderer.looks().clone(), renderer.drt.clone())),
            kernels,
            definition,
            region,
            image: renderer.evaluation().import_buffer(pixels).unwrap(),
            argument: None,
        }
    }

    pub(crate) fn from_recorded_fixture(
        display: FixtureDisplay,
        kernels: Arc<ViewKernels>,
        spec: SourceRequest,
        definition: e::Value,
        region: e::CellRegion,
        recorded: e::RecordedImage,
    ) -> Result<Arc<Self>, Error> {
        let mut image = Self::from_recorded(kernels, spec, definition, region, recorded)?;
        Arc::get_mut(&mut image).unwrap().fixture_display = Some(display);
        Ok(image)
    }

    pub(super) fn fixture_input(&self) -> Arc<Self> {
        let input = self.argument.as_ref().expect("explicit fixture argument");
        Self::from_recorded_fixture(
            self.fixture_display.clone().expect("authored view fixture"),
            self.kernels.clone(),
            input.spec.clone(),
            input.definition.clone(),
            input.supplied.layout().region,
            self.context()
                .import_buffer(input.supplied.pixels().clone())
                .unwrap(),
        )
        .unwrap()
    }

    pub fn same_pixels_as(&self, other: &Self) -> bool {
        self.pixels() == other.pixels()
    }

    pub fn cached_neutral(
        renderer: Arc<crate::render_fixture::RenderFixture>,
        kernels: Arc<ViewKernels>,
        spec: &SourceRequest,
        source: &Arc<DevelopedSource>,
        field: Option<Arc<GpuFlatField>>,
    ) -> Option<Arc<Self>> {
        if spec.plan().sampling() != crate::acquisition::Sampling::NeutralFootprints {
            return None;
        }
        let root = prefix_definitions(source, field, std::slice::from_ref(spec))
            .ok()?
            .remove(0);
        let region = spec.input_region().ok()?;
        let output = root.output(region).ok()?;
        let wanted = e::ImageLayout {
            domain: root.domain(),
            region,
            format: e::ImageFormat::Rgba32Float,
            backing: e::ImageBacking::Buffer,
        };
        let context = renderer.evaluation();
        let found = context
            .materializations()
            .find_ready::<e::ImageLayout>(output.identity()?, |layout| *layout == wanted)?;
        Self::from_recorded_fixture(
            (renderer.looks().clone(), renderer.drt.clone()),
            kernels,
            spec.clone(),
            root,
            region,
            context.adopt_ready_image(found).ok()?,
        )
        .ok()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn from_processing(
        device: &wgpu::Device,
        queue: &crate::gpu::submission::Queue,
        renderer: Arc<crate::render_fixture::RenderFixture>,
        kernels: Arc<ViewKernels>,
        source: Arc<ProcessingSource>,
        input: &AuthoredPhotograph,
        spec: SourceRequest,
    ) -> Result<Arc<Self>, Error> {
        renderer.evaluation().require_device(device)?;
        Self::from_processing_with_display(
            renderer.evaluation().clone(),
            (renderer.looks().clone(), renderer.drt.clone()),
            queue,
            kernels,
            source,
            input,
            spec,
        )
    }

    pub(crate) fn from_processing_with_display(
        context: e::Context,
        display: FixtureDisplay,
        queue: &crate::gpu::submission::Queue,
        kernels: Arc<ViewKernels>,
        source: Arc<ProcessingSource>,
        input: &AuthoredPhotograph,
        spec: SourceRequest,
    ) -> Result<Arc<Self>, Error> {
        let capture = PhotographRequest::Fixture(input.clone());
        let spec = Self::proxy_request(&source, &capture, spec)?;
        let root = capture.sampled_prefix(&source, input.field.clone(), &spec)?;
        let region = spec.input_region()?;
        let evaluation = context.request(
            root.clone(),
            e::Region {
                bounds: region,
                grid: root.domain().grid,
            },
            e::Tiling {
                tile: [region.width, region.height],
            },
        )?;
        let image = context.record_image(evaluation, Vec::new())?;
        let image = Self::from_recorded_fixture(display, kernels, spec, root, region, image)?;
        image.image.submit(queue, |_| Ok(()), || || {})?;
        Ok(image)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn prefix(
        device: &wgpu::Device,
        queue: &crate::gpu::submission::Queue,
        renderer: Arc<crate::render_fixture::RenderFixture>,
        kernels: Arc<ViewKernels>,
        source: &Arc<DevelopedSource>,
        field: Option<Arc<GpuFlatField>>,
        spec: SourceRequest,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<Arc<Self>>, Error> {
        Self::prefixes(
            device,
            queue,
            renderer,
            kernels,
            source,
            field,
            vec![spec],
            cancelled,
        )
        .map(|images| images.map(|mut images| images.remove(0)))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn prefixes(
        device: &wgpu::Device,
        queue: &crate::gpu::submission::Queue,
        renderer: Arc<crate::render_fixture::RenderFixture>,
        kernels: Arc<ViewKernels>,
        source: &Arc<DevelopedSource>,
        field: Option<Arc<GpuFlatField>>,
        specs: Vec<SourceRequest>,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<Vec<Arc<Self>>>, Error> {
        pollster::block_on(Self::original_prefixes(
            device, queue, renderer, kernels, source, field, specs, cancelled,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn original_prefixes(
        device: &wgpu::Device,
        queue: &crate::gpu::submission::Queue,
        renderer: Arc<crate::render_fixture::RenderFixture>,
        kernels: Arc<ViewKernels>,
        source: &Arc<DevelopedSource>,
        field: Option<Arc<GpuFlatField>>,
        specs: Vec<SourceRequest>,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<Vec<Arc<Self>>>, Error> {
        if cancelled() {
            return Ok(None);
        }
        renderer.evaluation().require_device(device)?;
        let identity = crate::acquisition::camera::identity::Identity::camera(source.identity());
        let specs = specs
            .into_iter()
            .map(|spec| spec.capture(identity.clone()))
            .collect::<Result<Vec<_>, _>>()?;
        let spec = specs
            .first()
            .ok_or(Error::InvalidParameter("empty prefix request"))?;
        source.validate_area(spec.area)?;
        if source.area() != spec.area
            || (if spec.is_inspection() {
                source.camera_to_ap1() != spec.matrix()
            } else {
                !spec
                    .program()
                    .is_some_and(|program| program.matches_developed(source, None).unwrap_or(false))
            })
            || spec.field.as_ref() != field.as_ref().map(|f| f.field())
            || specs.iter().any(|other| {
                !other.same_source(spec)
                    || other.plan().sampling() != crate::acquisition::Sampling::NeutralFootprints
            })
        {
            return Err(Error::Gpu(
                "prefix source authority differs from originals".into(),
            ));
        }
        let definitions = prefix_definitions(source, field, &specs)?;
        let requests = definitions
            .into_iter()
            .zip(&specs)
            .map(|(root, spec)| {
                let domain = root.domain();
                let region = spec.input_region()?;
                renderer
                    .evaluation()
                    .request(
                        root,
                        e::Region {
                            bounds: region,
                            grid: domain.grid,
                        },
                        e::Tiling {
                            tile: [region.width, region.height],
                        },
                    )
                    .map_err(Error::from)
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let definitions = requests
            .iter()
            .map(|request| request.image().clone())
            .collect::<Vec<_>>();
        let images = match renderer.evaluation().request_images(requests)? {
            e::ImageDelivery::Drawable(images) => {
                for image in &images {
                    if cancelled() {
                        return Ok(None);
                    }
                    if image.has_pending_work() {
                        image.submit(queue, |_| Ok(()), || || {})?;
                    }
                }
                images
            }
            e::ImageDelivery::Pending(pending) => {
                match pending
                    .finish(queue, &e::EvaluationRun::default(), &cancelled)
                    .await
                {
                    Ok(images) => images,
                    Err(e::Error::Cancelled) => return Ok(None),
                    Err(error) => return Err(error.into()),
                }
            }
        };
        if cancelled() {
            return Ok(None);
        }
        specs
            .into_iter()
            .zip(definitions)
            .zip(images)
            .map(|((spec, root), image)| {
                let region = spec.input_region()?;
                Self::from_recorded_fixture(
                    (renderer.looks().clone(), renderer.drt.clone()),
                    kernels.clone(),
                    spec,
                    root,
                    region,
                    image,
                )
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some)
    }

    pub(super) fn filter_fixture(
        source: &Arc<Self>,
        input: &AuthoredPhotograph,
        previous: Option<&Arc<Self>>,
    ) -> Result<Arc<Self>, Error> {
        let capture = PhotographRequest::Fixture(input.clone());
        let (root, plan) = capture.filtered(
            &source.context().device().limits(),
            &source.spec,
            source.definition.clone(),
        )?;
        let region = root.domain().finite()?;
        if let Some(previous) = previous {
            let old = previous.definition.output(region)?;
            let wanted = root.output(region)?;
            let same = match (old.identity(), wanted.identity()) {
                (Some(a), Some(b)) => a == b,
                _ => {
                    old.same_value(&wanted)
                        && (previous.pixels() == source.pixels()
                            || previous
                                .argument
                                .as_ref()
                                .is_some_and(|input| input.supplied.pixels() == source.pixels()))
                }
            };
            if same {
                return Ok(previous.clone());
            }
        }
        let context = source.context();
        let supplied = source.supplied()?;
        let evaluation = Self::evaluation(context, root.clone())?;
        let image = context.record_image(evaluation, vec![supplied.clone()])?;
        let spec = source.spec.clone().with_plan(plan);
        let mut image = Self::from_recorded_fixture(
            source
                .fixture_display
                .clone()
                .expect("authored view fixture"),
            source.kernels.clone(),
            spec,
            root,
            region,
            image,
        )?;
        Arc::get_mut(&mut image).unwrap().argument = Some(FixtureArgument {
            spec: source.spec.clone(),
            definition: source.definition.clone(),
            supplied,
        });
        Ok(image)
    }
}

pub(super) fn prefix_definitions(
    source: &Arc<DevelopedSource>,
    field: Option<Arc<GpuFlatField>>,
    specs: &[SourceRequest],
) -> Result<Vec<e::Value>, Error> {
    specs
        .iter()
        .map(|spec| {
            PhotographRequest::Fixture(spec.processing_fixture()).source_view(
                source,
                field.clone(),
                spec,
            )
        })
        .collect()
}
