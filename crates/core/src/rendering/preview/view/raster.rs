//! A requested image, its physical result and any commands still awaiting submission.

use super::*;
use crate::evaluation::{self as e, RecordedImage, Value};
use crate::geometry::Composition;
use crate::photographic::camera::SourceGeometry;

/// The uploaded input of a graded thumbnail, independent of any grade.
pub(crate) struct UploadedCameraProxy {
    spec: SourceRequest,
    source: ProcessingSource,
}

impl UploadedCameraProxy {
    pub(crate) fn upload(
        device: &wgpu::Device,
        proxy: &crate::scan::CameraPixels,
        area: crate::geometry::SourceRegion,
    ) -> Result<Arc<Self>, Error> {
        let size = proxy.dimensions();
        if size
            .into_iter()
            .any(|edge| edge > crate::scan::CameraPixels::MAX_EDGE)
            || proxy.pixels().len() as u64 != u64::from(size[0]) * u64::from(size[1])
        {
            return Err(Error::Gpu(
                "camera proxy does not match thumbnail source raster".into(),
            ));
        }
        let composition = Composition::new(area, Default::default(), Default::default())?;
        let frame = FrameRaster {
            output: size,
            ..FrameRaster::full(composition)?
        };
        let spec = SourceRequest::for_frame(frame)?.capture(
            crate::photographic::camera::identity::Identity::proxy(proxy),
        )?;
        let geometry = SourceGeometry::new([area.x, area.y, area.width, area.height], size)?;
        let source = ProcessingSource::new_continuous(
            device,
            proxy.pixels(),
            proxy.camera_to_ap1(),
            Some(geometry),
        )?;
        Ok(Arc::new(Self { spec, source }))
    }

    pub(crate) async fn definition(
        &self,
        device: &wgpu::Device,
        corrections: &crate::photographic::stages::flat_field::resources::Cache,
        recipe: &Arc<crate::image_recipe::ImageRecipe>,
        looks: &crate::photographic::stages::look::Looks,
        target: &crate::photographic::stages::display_rendering::Target,
    ) -> Result<Value, Error> {
        let capture = PhotographRequest::Recipe(recipe.clone());
        capture.require_sampled(Some(&self.spec.identity))?;
        let field = capture.correction(corrections)?;
        let processed = crate::photographic::graph::composition::thumbnail(
            &device.limits(),
            &self.source,
            field,
            recipe,
            self.spec.frame(),
        )?;
        capture.display(processed, looks, target).await
    }
}

pub(crate) struct PreparedRaster {
    pub spec: SourceRequest,
    pub(crate) thumbnail_proxy: Option<Arc<UploadedCameraProxy>>,
    #[cfg(all(
        test,
        feature = "gpu",
        feature = "raw",
        feature = "project",
        feature = "render"
    ))]
    pub(crate) fixture_display: Option<super::fixtures::FixtureDisplay>,
    pub(super) kernels: Arc<ViewKernels>,
    pub definition: Value,
    pub region: e::CellRegion,
    pub(super) image: RecordedImage,
    #[cfg(all(
        test,
        feature = "gpu",
        feature = "raw",
        feature = "project",
        feature = "render"
    ))]
    pub(super) argument: Option<super::fixtures::FixtureArgument>,
}

impl PreparedRaster {
    pub(crate) fn kernels(&self) -> &Arc<ViewKernels> {
        &self.kernels
    }

    pub(crate) fn evaluation(context: &e::Context, root: Value) -> Result<e::Evaluation, Error> {
        let domain = root.domain();
        let bounds = domain.finite()?;
        context
            .request(
                root,
                e::Region {
                    bounds,
                    grid: domain.grid,
                },
                e::Tiling {
                    tile: [bounds.width, bounds.height],
                },
            )
            .map_err(Into::into)
    }

    pub(crate) fn from_recorded(
        kernels: Arc<ViewKernels>,
        spec: SourceRequest,
        definition: Value,
        region: e::CellRegion,
        image: RecordedImage,
    ) -> Result<Arc<Self>, Error> {
        Self::recorded(kernels, spec, definition, region, image).map(Arc::new)
    }

    fn recorded(
        kernels: Arc<ViewKernels>,
        spec: SourceRequest,
        definition: Value,
        region: e::CellRegion,
        image: RecordedImage,
    ) -> Result<Self, Error> {
        let image = Self {
            #[cfg(all(
                test,
                feature = "gpu",
                feature = "raw",
                feature = "project",
                feature = "render"
            ))]
            fixture_display: None,
            kernels,
            spec,
            thumbnail_proxy: None,
            definition,
            region,
            image,
            #[cfg(all(
                test,
                feature = "gpu",
                feature = "raw",
                feature = "project",
                feature = "render"
            ))]
            argument: None,
        };
        image.supplied()?;
        Ok(image)
    }

    pub(crate) fn supplied(&self) -> Result<e::SuppliedImage, Error> {
        self.image
            .supplied(&self.definition, self.region)
            .map_err(Into::into)
    }

    /// Existing workers can fulfil missing production without queueing another worker.
    pub(crate) fn thumbnail_on_worker(
        context: &e::Context,
        kernels: Arc<ViewKernels>,
        proxy: Arc<UploadedCameraProxy>,
        definition: Value,
        gpu: &crate::gpu::submission::Queue,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Arc<Self>, Error> {
        let image = context.request_image_on_worker(
            Self::evaluation(context, definition.clone())?,
            gpu,
            cancelled,
        )?;
        Self::recorded_thumbnail(kernels, proxy, definition, image)
    }

    pub(super) fn recorded_thumbnail(
        kernels: Arc<ViewKernels>,
        proxy: Arc<UploadedCameraProxy>,
        definition: Value,
        image: RecordedImage,
    ) -> Result<Arc<Self>, Error> {
        let region = definition.domain().finite()?;
        let spec = proxy.spec.clone();
        Ok(Arc::new(Self {
            thumbnail_proxy: Some(proxy),
            ..Self::recorded(kernels, spec, definition, region, image)?
        }))
    }

    pub(crate) fn context(&self) -> &e::Context {
        self.image.context()
    }

    pub(crate) fn byte_len(&self) -> u64 {
        let mut allocations = e::Allocations::default();
        self.image.allocations(&mut allocations);
        if let Some(proxy) = &self.thumbnail_proxy {
            allocations.buffer(&proxy.source.input);
        } else {
            for camera in crate::photographic::graph::resident_camera_buffers(&self.definition) {
                allocations.buffer(&camera);
            }
        }
        allocations.bytes()
    }

    #[cfg(test)]
    pub(crate) fn pixels(&self) -> &wgpu::Buffer {
        self.image.buffer()
    }

    #[cfg(test)]
    pub(crate) fn has_pending_work(&self) -> bool {
        self.image.has_pending_work()
    }
}
