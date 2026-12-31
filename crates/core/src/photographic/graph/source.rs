//! Construct linear source measurements from the available capture resources.
//! Development and proxy storage are independent of scan correction and interpretation.
use super::*;
use crate::source_recipe::SourceRecipe;

/// Constructed linear measurements. Only the sampling determines whether
/// original-cell processing (healing and noise reduction) is meaningful.
#[cfg(all(feature = "render", feature = "project"))]
pub(crate) enum Measurements {
    Original(Value),
    Proxy {
        light: Value,
        geometry: Option<crate::photographic::camera::SourceGeometry>,
        continuous: bool,
    },
}

impl SourceRecipe {
    /// Linear measurements on the original source grid. Capture development
    /// stays reusable independently of this source's flat field.
    #[cfg(feature = "raw")]
    pub fn original(
        &self,
        capture: &crate::scan::LoadedCapture,
        field: Option<Arc<GpuFlatField>>,
    ) -> Result<Value, Error> {
        self.require_capture(capture)?;
        let developed = crate::photographic::camera::camera_source(capture)?;
        self.developed(developed, field)
    }

    pub(super) fn developed(
        &self,
        light: Value,
        field: Option<Arc<GpuFlatField>>,
    ) -> Result<Value, Error> {
        self.require_original(&light, field.as_ref())?;
        validate_camera_range(glam::DMat3::IDENTITY, field.as_deref(), true)?;
        camera_image(light, field, Mapping::Originals)
    }

    pub(crate) fn require_original(
        &self,
        light: &Value,
        field: Option<&Arc<GpuFlatField>>,
    ) -> Result<(), Error> {
        if light.domain().grid != Grid::axis_aligned([0.; 2], [1.; 2])
            || crate::geometry::source_region(light.domain().finite()?)? != self.area()
        {
            return Err(Error::InvalidParameter(
                "recipe requires its original camera cells",
            ));
        }
        self.require_field(field)
    }

    #[cfg(all(feature = "render", feature = "project"))]
    pub(super) fn sampled(
        &self,
        source: &ProcessingSource,
        layout: [u32; 2],
        field: Option<Arc<GpuFlatField>>,
    ) -> Result<Measurements, Error> {
        let geometry = source.geometry();
        if let Some(raster) = geometry {
            let area = self.area();
            let matches = if raster.is_pair() {
                raster.regions().all(|region| area.contains_region(region))
            } else {
                raster.region() == area
            };
            if !matches {
                return Err(Error::Gpu(
                    "sampled raster differs from source geometry".into(),
                ));
            }
        }
        if source.camera_matrix() != self.transforms().unity {
            return Err(Error::Gpu(
                "recipe differs from resident camera basis".into(),
            ));
        }
        self.require_field(field.as_ref())?;
        Ok(Measurements::Proxy {
            light: sampled_light(source, layout, field)?,
            geometry,
            continuous: source.continuous,
        })
    }

    fn require_field(&self, field: Option<&Arc<GpuFlatField>>) -> Result<(), Error> {
        if self.correction() != field.map(|field| field.field()) {
            return Err(Error::Gpu(
                "recipe and GPU flat-field resources differ".into(),
            ));
        }
        Ok(())
    }
}

#[cfg(all(feature = "render", feature = "project"))]
pub(super) fn sampled_light(
    source: &ProcessingSource,
    layout: [u32; 2],
    field: Option<Arc<GpuFlatField>>,
) -> Result<Value, Error> {
    let light = resident::camera_light(source, resident::raster(source, layout))?;
    validate_camera_range(glam::DMat3::IDENTITY, field.as_deref(), source.continuous)?;
    camera_image(light, field, Mapping::Resident(source.geometry()))
}
