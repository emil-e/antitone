//! Worker-side original-grid inputs and weighted statistics for interactive measurements.

use crate::{
    Error,
    coverage::Coverage,
    editor::GpuHandles,
    evaluation::{Grid, Region, Tiling, Value},
    source_recipe::SourceRecipe,
};
use glam::DVec3;

pub(in crate::editor) struct Samples<'a> {
    gpu: &'a GpuHandles,
    region: Region,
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

        let bounds = coverage.bounds(source.area())?;
        let region = Region {
            bounds: crate::geometry::cell_region(bounds)?,
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        };

        Ok(Self {
            gpu,
            region,
            coverage,
        })
    }

    pub(in crate::editor) fn read(
        &self,
        image: Value,
        cancelled: &dyn Fn() -> bool,
        mut consume: impl FnMut([u32; 2], [f32; 4], f64) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let evaluation =
            self.gpu
                .evaluation
                .request(image, self.region, Tiling { tile: [512, 128] })?;

        let result = self.gpu.evaluation.read(
            &self.gpu.queue,
            &evaluation,
            cancelled,
            |region, pixels| {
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
            },
        )?;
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
    fn camera_measurements_accept_native_white_through_the_production_query() {
        let file = crate::raw_fixture::bayer_dng_with_rgb([65535; 3]);
        let editor = crate::editor::tests::authored_fixture(&[file.path().to_str().unwrap()]);
        let gpu = editor.gpu.as_ref().unwrap();
        let capture = &editor.document.view().loaded().unwrap().capture;
        let source = SourceRecipe::from_capture(capture, None);
        let coverage = Coverage::rectangle(source.area());
        let samples = Samples::new(gpu, &source, coverage, &|| false).unwrap();
        let light = source.original(capture, None).unwrap();
        assert_eq!(samples.mean(light, &|| false).unwrap(), DVec3::ONE);
    }
}
