//! List 1 acts on integer codes in the stored raster, including inactive margins.

use super::sensor;
use crate::evaluation::{
    Binding, CellRegion, Domain, Error, Fragment, PlannedImage, Storage,
    value::{self, Calculation, GpuRasterKernel},
};
use antitone_raw::capture::{Capture, Correction, Samples};
use std::sync::{Arc, OnceLock};

pub(super) struct Recorded {
    domain: Domain,
    passes: Vec<Pass>,
}

#[derive(Clone)]
struct Pass {
    raster: [u32; 2],
    step: Step,
}

#[derive(Clone)]
enum Step {
    #[cfg(feature = "dng-sdk")]
    Gain {
        map: super::gain::Maps,
        maximum: u16,
        mosaic: bool,
    },
    Marker {
        phase: u32,
        code: u16,
    },
    List {
        phase: u32,
        areas: Arc<[[u32; 4]]>,
    },
}

impl Step {
    // One packed cell reaches the nearest Bayer neighbours. Lists can also
    // describe clusters and whole lines; look up to four sensor sites away.
    fn support(&self) -> u32 {
        match self {
            #[cfg(feature = "dng-sdk")]
            Self::Gain { .. } => 0,
            Self::Marker { .. } => 1,
            Self::List { .. } => 2,
        }
    }
}

impl Recorded {
    pub(super) fn new(capture: &Capture) -> Result<Self, Error> {
        let raster = capture.header().geometry.raster;
        let mosaic = matches!(capture.samples(), Samples::Mosaic { .. });
        let mut passes = Vec::new();
        for correction in &capture.header().corrections.recorded {
            let step = match correction {
                // A later marker compares against the integer result. Even
                // consecutive gains round and saturate independently.
                #[cfg(feature = "dng-sdk")]
                Correction::GainMap(_) => Step::Gain {
                    map: super::gain::Maps::new(std::slice::from_ref(correction), raster)?,
                    maximum: capture.calibration().storage_max,
                    mosaic,
                },
                Correction::BadPixelMarker { marker, phase } if mosaic => Step::Marker {
                    phase: *phase,
                    code: *marker,
                },
                Correction::BadPixels {
                    phase,
                    points,
                    rectangles,
                } if mosaic => Step::List {
                    phase: *phase,
                    areas: points
                        .iter()
                        .map(|&[x, y]| [x, y, x + 1, y + 1])
                        .chain(rectangles.iter().copied())
                        .collect(),
                },
                _ => {
                    return Err(Error::InvalidParameter(
                        "unsupported recorded sensor correction",
                    ));
                }
            };
            passes.push(Pass { raster, step });
        }
        Ok(Self {
            domain: sensor::domain(capture)?,
            passes,
        })
    }

    fn support(&self) -> u32 {
        self.passes.iter().map(|pass| pass.step.support()).sum()
    }

    pub(super) fn input(&self, output: CellRegion) -> Result<CellRegion, Error> {
        if !self.domain.contains_region(output) {
            return Err(Error::InvalidParameter("recorded window outside sensor"));
        }
        output.expanded([self.support(); 2], self.domain.bounds)
    }

    pub(super) fn apply(
        &self,
        mut input: Calculation,
        output: CellRegion,
    ) -> Result<Calculation, Error> {
        let mut remaining = self.support();
        for pass in &self.passes {
            remaining -= pass.step.support();
            let window = output.expanded([remaining; 2], self.domain.bounds)?;
            input = Calculation::new(
                self.domain,
                window,
                vec![input],
                value::Operation::gpu_raster(pass.clone()),
            )?;
        }
        Ok(input)
    }
}

// One bit per sensor site in the input window, including the halo. A donor
// lookup then costs the same for an isolated point and a long list of defects.
fn defect_mask(input: CellRegion, areas: &[[u32; 4]]) -> Vec<u32> {
    let [left, top, width, height] = input.packed().map(|v| v * 2);
    let mut mask = vec![0; (width as usize * height as usize).div_ceil(32)];
    for &[l, t, r, b] in areas {
        for y in t.max(top)..b.min(top + height) {
            for x in l.max(left)..r.min(left + width) {
                let index = (y - top) as usize * width as usize + (x - left) as usize;
                mask[index / 32] |= 1 << (index % 32);
            }
        }
    }
    mask
}

#[derive(Default, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct Parameters {
    input: [u32; 4],
    output: [u32; 4],
    raster: [u32; 2],
    maximum: u32,
    mosaic: u32,
    phase: u32,
    radius: u32,
    listed: u32,
    padding: u32,
}

impl GpuRasterKernel for Pass {
    fn lower(
        &self,
        fragment: &mut Fragment,
        inputs: &[PlannedImage],
        output: PlannedImage,
    ) -> Result<(), Error> {
        let [input] = inputs else {
            return Err(Error::InvalidParameter(
                "expected one recorded sensor raster",
            ));
        };
        let mut parameters = Parameters {
            input: input.region.packed(),
            output: output.region.packed(),
            raster: self.raster,
            radius: self.step.support() * 2,
            ..Default::default()
        };
        let mut bindings = vec![
            (1, Binding::Read(input.resource)),
            (2, Binding::Write(output.resource)),
        ];
        let entry = match &self.step {
            #[cfg(feature = "dng-sdk")]
            Step::Gain {
                map,
                maximum,
                mosaic,
            } => {
                parameters.maximum = u32::from(*maximum);
                parameters.mosaic = u32::from(*mosaic);
                bindings.push((4, map.binding(fragment)));
                "apply_gain"
            }
            Step::Marker { phase, code } => {
                parameters.phase = *phase;
                let data = Storage::Data(bytemuck::bytes_of(&u32::from(*code)).into());
                bindings.push((3, Binding::Read(fragment.resource(data))));
                "repair"
            }
            Step::List { phase, areas } => {
                parameters.phase = *phase;
                parameters.listed = 1;
                let mask = defect_mask(input.region, areas);
                let data = Storage::Data(bytemuck::cast_slice(&mask).into());
                bindings.push((3, Binding::Read(fragment.resource(data))));
                "repair"
            }
        };
        bindings.push((0, fragment.uniform(&parameters)));
        static SHADER: OnceLock<Arc<str>> = OnceLock::new();
        let code = SHADER.get_or_init(|| {
            concat!(include_str!("gain.wgsl"), include_str!("recorded.wgsl")).into()
        });
        fragment.compute(code.clone(), entry, bindings, output.cells());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defect_mask_intersects_stored_coordinates_and_spans_word_boundaries() {
        // The ten-site rows begin at (6, 8). Both rectangles straddle
        // window edges, and the first overlaps a listed point.
        let areas = [
            [4, 7, 9, 10],
            [8, 9, 9, 10],
            [15, 10, 20, 14],
            [7, 11, 8, 12],
        ];
        let mask = defect_mask([3, 4, 5, 2].into(), &areas);
        assert_eq!(mask, [7 | (7 << 10) | (1 << 29) | (1 << 31), 1 << 7]);
    }

    #[test]
    fn successive_repairs_retain_earlier_donors_until_the_true_raster_edge() {
        let raster = [65, 63];
        let recorded = Recorded {
            domain: Domain {
                bounds: Some([0, 0, 33, 32].into()),
                grid: crate::evaluation::Grid::axis_aligned([0.; 2], [2.; 2]),
            },
            passes: vec![
                Pass {
                    raster,
                    step: Step::Marker { phase: 2, code: 0 },
                },
                Pass {
                    raster,
                    step: Step::List {
                        phase: 2,
                        areas: Arc::new([[60, 2, 64, 6]]),
                    },
                },
            ],
        };
        assert_eq!(
            recorded.input([30, 2, 2, 3].into()).unwrap(),
            [27, 0, 6, 8].into()
        );
        assert!(recorded.input([32, 0, 2, 1].into()).is_err());
    }
}
