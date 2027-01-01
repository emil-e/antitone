//! Development in unbalanced, linear camera light.

mod bayer;
mod gain;
mod linear;
mod optics;
mod recorded;
mod repair;
mod sensor;
#[cfg(all(test, feature = "dng-sdk"))]
mod tests;
mod xtrans;

use crate::evaluation::{
    CellRegion, Domain, Error, Grid, Operation, Read, RetainedKey, Tiling, Value, WorkUnits,
    aligned_units,
    value::{self, Access, Calculation},
};
use antitone_capture::FileKey;
use antitone_raw::capture::{Capture, Samples};
use std::sync::Arc;

/// Develop the unrotated camera frame, in active-area coordinates at native pitch.
/// Unit light is the sensor's nominal linear range, not a clamp or an exposure target.
pub fn develop(file: FileKey, capture: Arc<Capture>) -> Result<Value, Error> {
    let development = Development::new(&capture)?;
    let source = sensor::source(file, capture)?;
    Ok(development.image(source))
}

struct Development {
    active: Domain,
    frame: CellRegion,
    recorded: recorded::Recorded,
    stages: Vec<Stage>,
    unit: [u32; 2],
}

// The frame limits the final result only. Work backwards through each physical
// neighbourhood before translating the demand into packed measurement cells.
enum Stage {
    Linear(linear::Linear),
    Bayer(bayer::Bayer),
    XTrans(xtrans::XTrans),
    Repair(repair::Repair),
    Optical(optics::Lens),
}

impl Stage {
    fn input(&self, output: CellRegion, active: Domain) -> Result<CellRegion, Error> {
        let support = match self {
            Self::Linear(linear) => return linear.input(output),
            Self::Bayer(_) => bayer::SUPPORT,
            Self::XTrans(_) => xtrans::SUPPORT,
            Self::Repair(_) => 1,
            Self::Optical(lens) => return lens.input(output),
        };
        output.expanded([support; 2], active.bounds)
    }

    fn operation(&self) -> value::Operation {
        match self {
            Self::Linear(kernel) => value::Operation::gpu_raster(kernel.clone()),
            Self::Bayer(kernel) => value::Operation::gpu_raster(*kernel),
            Self::XTrans(kernel) => value::Operation::gpu_raster(kernel.clone()),
            Self::Repair(kernel) => value::Operation::gpu_raster(*kernel),
            Self::Optical(kernel) => value::Operation::gpu_raster(kernel.clone()),
        }
    }
}

fn region(rect: antitone_raw::Rect) -> Result<CellRegion, Error> {
    CellRegion::try_from([rect.x, rect.y, rect.width, rect.height])
}

impl Development {
    fn new(capture: &Capture) -> Result<Self, Error> {
        let header = capture.header();
        let area = header.geometry.active;
        let bounds = CellRegion::new([0; 2], [area.width, area.height]).validate()?;
        let origin = [area.x, area.y];
        let repair = repair::Repair::new(capture);
        let mut stages = vec![Stage::Linear(linear::Linear::new(
            capture,
            repair.is_some(),
        )?)];
        let mut unit = [1536, 1024];
        if let Samples::Mosaic { pattern, .. } = capture.samples() {
            if pattern.period() == 6 {
                // Eight directional candidates dominate the X-Trans working set.
                unit = [512; 2];
                stages.push(Stage::XTrans(xtrans::XTrans::new(
                    pattern,
                    origin,
                    &header.colour,
                )?));
            } else {
                stages.push(Stage::Bayer(bayer::Bayer::new(pattern, origin)?));
            }
        }
        if let Some(repair) = repair {
            stages.push(Stage::Repair(repair));
        }
        for correction in &header.corrections.reconstructed {
            if let Some(lens) = optics::Lens::new(correction, bounds)? {
                stages.push(Stage::Optical(lens));
            }
        }

        Ok(Self {
            active: Domain {
                bounds: Some(bounds),
                grid: Grid::axis_aligned([0.; 2], [1.; 2]),
            },
            frame: region(header.developed_area())?,
            recorded: recorded::Recorded::new(capture)?,
            stages,
            unit,
        })
    }

    fn image(self, source: Value) -> Value {
        let domain = Domain {
            bounds: Some(self.frame),
            ..self.active
        };
        Value::from_operation(domain, [source], self).for_reuse()
    }

    fn recorded_window(
        &self,
        output: CellRegion,
        mut visit: impl FnMut(&Stage, CellRegion),
    ) -> Result<CellRegion, Error> {
        self.stages.iter().rev().try_fold(output, |window, stage| {
            visit(stage, window);
            stage.input(window, self.active)
        })
    }
}

impl Operation for Development {
    fn key(&self) -> Option<RetainedKey> {
        // The sensor, calibration, capture balance and lens are immutable facts of the file.
        Some(RetainedKey::new("camera development"))
    }

    fn access(&self) -> Access {
        Access::Neighborhood
    }

    fn reads(&self, output: CellRegion) -> Result<Vec<Read>, Error> {
        let codes = self.recorded_window(output, |_, _| {})?;
        Ok(vec![Read::new(0, self.recorded.input(codes)?)])
    }

    fn work_units(&self, output: CellRegion, _: Tiling) -> Result<WorkUnits, Error> {
        aligned_units(self.frame, output, self.unit)
    }

    fn calculation(
        self: Arc<Self>,
        inputs: &[Value],
        domain: Domain,
        output: CellRegion,
        _: Tiling,
    ) -> Result<Option<Calculation>, Error> {
        let mut steps = Vec::with_capacity(self.stages.len());
        let codes = self.recorded_window(output, |stage, window| {
            steps.push((stage.operation(), window));
        })?;
        let source = Calculation::input(inputs[0].request(self.recorded.input(codes)?)?);
        let mut image = self.recorded.apply(source, codes)?;
        while let Some((operation, window)) = steps.pop() {
            let extent = if steps.is_empty() {
                domain
            } else {
                self.active
            };
            image = Calculation::new(extent, window, vec![image], operation)?;
        }
        Ok(Some(image))
    }
}
