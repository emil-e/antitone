//! A requested image, its physical result and any commands still awaiting submission.

use super::*;
use crate::evaluation::{self as e, RecordedImage, Value};

pub(crate) struct PreparedRaster {
    pub spec: SourceRequest,
    #[cfg(all(
        test,
        feature = "gpu",
        feature = "raw",
        feature = "project",
        feature = "render"
    ))]
    pub(crate) fixture_display: Option<super::fixtures::FixtureDisplay>,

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
        spec: SourceRequest,
        definition: Value,
        region: e::CellRegion,
        image: RecordedImage,
    ) -> Result<Arc<Self>, Error> {
        Self::recorded(spec, definition, region, image).map(Arc::new)
    }

    fn recorded(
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

            spec,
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

    pub(crate) fn context(&self) -> &e::Context {
        self.image.context()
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
