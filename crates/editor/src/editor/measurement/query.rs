//! Worker-side original-grid inputs and weighted statistics for interactive measurements.

use crate::{
    Error,
    coverage::Coverage,
    editor::GpuHandles,
    evaluation::{CellRegion, Demand, Grid, Value},
    source_recipe::SourceRecipe,
};
use glam::DVec3;

pub(in crate::editor) struct Samples<'a> {
    gpu: &'a GpuHandles,
    bounds: CellRegion,
    coverage: Coverage,
}

impl<'a> Samples<'a> {
    pub(in crate::editor) fn new(
        gpu: &'a GpuHandles,
        source: &SourceRecipe,
        coverage: Coverage,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Self, Error> {
        if cancelled() {
            return Err(Error::Cancelled);
        }

        Ok(Self {
            gpu,
            bounds: crate::geometry::cell_region(coverage.bounds(source.area())?)?,
            coverage,
        })
    }

    pub(in crate::editor) fn read(
        &self,
        image: Value,
        cancelled: &dyn Fn() -> bool,
        mut consume: impl FnMut([u32; 2], [f32; 4], f64) -> Result<(), Error>,
    ) -> Result<(), Error> {
        if image.domain().grid != Grid::axis_aligned([0.; 2], [1.; 2]) {
            return Err(Error::InvalidParameter(
                "measurement requires original camera cells",
            ));
        }
        let demand = Demand::region(image, self.bounds)?;

        let result =
            self.gpu
                .evaluation
                .read(&self.gpu.queue, &demand, cancelled, |region, pixels| {
                    let region = crate::geometry::source_region(region)?;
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
                })?;
        result.ok_or(Error::Cancelled)?;

        Ok(())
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
    fn camera_measurements_accept_native_white_and_reject_a_shifted_grid() {
        let file = crate::raw_fixture::bayer_dng_with_rgb([65535; 3]);
        let editor = crate::editor::tests::authored_fixture(&[file.path().to_str().unwrap()]);
        let gpu = editor.gpu.as_ref().unwrap();
        let pixels = editor.document.view().loaded().unwrap();
        let source = SourceRecipe::from_pixels(&pixels, None);
        let coverage = Coverage::rectangle(source.area());
        let samples = Samples::new(gpu, &source, coverage, &|| false).unwrap();
        let light = source.original(&pixels, None).unwrap();
        let shifted = crate::evaluation::borrowed_input(crate::evaluation::Domain {
            grid: Grid::axis_aligned([0.5; 2], [1.; 2]),
            ..light.domain()
        });
        assert!(matches!(
            samples.mean(shifted, &|| false),
            Err(Error::InvalidParameter(
                "measurement requires original camera cells"
            ))
        ));
        assert_eq!(samples.mean(light, &|| false).unwrap(), DVec3::ONE);
    }
}
