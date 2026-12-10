//! Worker-side original-grid inputs and weighted statistics for interactive measurements.

use crate::Error;
use crate::coverage::Coverage;
use crate::editor::GpuHandles;
use crate::evaluation::Grid;
use crate::evaluation::Region;
use crate::evaluation::Tiling;
use crate::evaluation::Value;
use crate::photographic::graph::camera_light;
use crate::photographic::stages::flat_field::GpuFlatField;
use crate::scan::DevelopedSource;
use glam::DVec3;
use std::sync::Arc;

pub(in crate::editor) const FORWARD_RESIDUAL_FLOOR: f64 = 16. * f32::EPSILON as f64;

pub(in crate::editor) struct Samples<'a> {
    gpu: &'a GpuHandles,
    developed: &'a DevelopedSource,
    pub(in crate::editor) source: Value,
    field: Option<Arc<GpuFlatField>>,
    coverage: Coverage,
}

impl<'a> Samples<'a> {
    pub(in crate::editor) fn new(
        gpu: &'a GpuHandles,
        developed: &'a Arc<DevelopedSource>,
        field: Option<Arc<GpuFlatField>>,
        coverage: Coverage,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Self, Error> {
        if cancelled() {
            return Err(Error::Cancelled);
        }

        coverage.bounds(developed.area())?;

        let source = crate::photographic::camera::camera_source(developed)?;

        Ok(Self {
            gpu,
            developed,
            source,
            field,
            coverage,
        })
    }

    pub(in crate::editor) fn read(
        &self,
        image: Value,
        cancelled: &dyn Fn() -> bool,
        mut consume: impl FnMut([u32; 2], [f32; 4], f64) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let evaluation = self.gpu.evaluation.request(
            image,
            Region {
                bounds: antitone::geometry::cell_region(
                    self.coverage.bounds(self.developed.area())?,
                )?,
                grid: Grid::axis_aligned([0.; 2], [1.; 2]),
            },
            Tiling { tile: [512, 128] },
        )?;

        let result = self.gpu.evaluation.read(
            &self.gpu.queue,
            &evaluation,
            cancelled,
            |region, pixels| {
                let region = antitone::geometry::source_region(region)?;
                for (index, pixel) in pixels.iter().enumerate() {
                    let point = [
                        region.x + index as u32 % region.width,
                        region.y + index as u32 / region.width,
                    ];
                    let area = self.coverage.weight(point);
                    if area > 0. {
                        consume(point, *pixel, area)?;
                    }
                }
                Ok(())
            },
        )?;
        result.ok_or(Error::Cancelled)?;

        Ok(())
    }

    pub(in crate::editor) fn camera_light(&self) -> Result<Value, Error> {
        camera_light(self.source.clone(), self.field.clone())
    }

    pub(in crate::editor) fn baseline(
        &self,
        recipe: &crate::image_recipe::ImageRecipe,
    ) -> Result<Value, Error> {
        recipe.neutral.require_source(self.developed)?;
        crate::photographic::graph::measured_baseline(
            self.source.clone(),
            self.field.clone(),
            recipe,
        )
    }

    pub(in crate::editor) fn graded(
        &self,
        limits: &wgpu::Limits,
        recipe: &crate::image_recipe::ImageRecipe,
    ) -> Result<Value, Error> {
        recipe.neutral.require_source(self.developed)?;
        crate::photographic::graph::measured_grade(
            limits,
            self.source.clone(),
            self.field.clone(),
            recipe,
        )
    }

    pub(in crate::editor) fn mean(
        &self,
        image: Value,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<DVec3, Error> {
        let mut sum = DVec3::ZERO;
        let mut total = 0.;

        self.read(image, cancelled, |_, pixel, area| {
            let rgb = DVec3::new(
                f64::from(pixel[0]),
                f64::from(pixel[1]),
                f64::from(pixel[2]),
            );
            if !rgb.is_finite() || !pixel[3].is_finite() || pixel[3] < 0. {
                return Err(Error::NumericalOverflow);
            }

            sum += rgb * area;
            total += area;
            Ok(())
        })?;

        if total == 0. {
            return Err(Error::UnusableSample("empty patch"));
        }

        let mean = sum / total;
        if !mean.is_finite() {
            return Err(Error::NumericalOverflow);
        }

        Ok(mean)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_measurements_accept_native_white_through_the_production_query() {
        let file = crate::raw_fixture::bayer_dng_with_rgb([65535; 3]);
        let editor = crate::editor::tests::authored_fixture(&[file.path().to_str().unwrap()]);
        let gpu = editor.gpu.as_ref().unwrap();
        let source = &editor
            .document
            .visit
            .canvas
            .ready
            .as_ref()
            .unwrap()
            .developed;
        let coverage = Coverage::rectangle(source.area());
        let samples = Samples::new(gpu, source, None, coverage, &|| false).unwrap();
        assert_eq!(
            samples
                .mean(samples.camera_light().unwrap(), &|| false)
                .unwrap(),
            DVec3::ONE
        );
    }
}
