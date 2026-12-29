//! Transform packed integer-domain measurements to the active sensor grid.

use super::gain::Maps;
use crate::evaluation::{
    Binding, CellRegion, Error, Fragment, PlannedImage, Storage, value::GpuRasterKernel,
};
use antitone_raw::capture::{Calibration, Capture, Colour, LinearLimit, Samples};
use std::sync::{Arc, OnceLock};

#[derive(Clone)]
pub(super) struct Linear {
    origin: [u32; 2],
    mosaic: bool,
    repeat: [u32; 2],
    offsets: [u32; 4],
    table: Arc<[u8]>,
    gains: Maps,
}

impl Linear {
    pub(super) fn new(capture: &Capture, clipping_evidence: bool) -> Result<Self, Error> {
        let header = capture.header();
        let active = header.geometry.active;
        let calibration = capture.calibration();
        let mosaic = matches!(capture.samples(), Samples::Mosaic { .. });
        let planes = if mosaic { 1 } else { 3 };
        let ranges = ranges(calibration, planes);
        let fallback = match &header.colour {
            Colour::Matrix { .. } => 0.999,
            #[cfg(feature = "dng-sdk")]
            Colour::Profile(_) => 1.,
        };

        // One scale per plane: a spatially varying pedestal is additive, not
        // a gain modulation. Preserve actual saturation independently of scale.
        let mut table = Vec::new();
        for (i, level) in calibration.levels.iter().enumerate() {
            let plane = i % planes;
            let applied = match (calibration.applied_balance, capture.samples()) {
                (None, _) => 1.,
                (Some(balance), Samples::CameraRgb(_)) => balance[plane],
                (Some(balance), Samples::Mosaic { pattern, .. }) => {
                    // LibRaw's level repeat includes the CFA phase, including for
                    // multi-exposures with gains baked into the mosaic.
                    let width = calibration.repeat[0];
                    let x = i as u32 % width + active.x;
                    let y = i as u32 / width + active.y;
                    balance[pattern.at(x, y).channel()]
                }
            };
            let scale = (ranges[plane] * applied).recip() as f32;
            // A fractional limit depends on the pedestal at the actual site,
            // including row and column deltas. Only an absolute code is fixed.
            let (limit, fraction) = match level.linear_limit {
                Some(LinearLimit::Code(code)) => (code, 1.),
                Some(LinearLimit::Fraction(fraction)) => (level.white, fraction),
                None => (level.white, fallback),
            };
            if !scale.is_finite() || scale <= 0. {
                return Err(Error::InvalidParameter("invalid sensor scale"));
            }
            table.extend([
                level.black as f32,
                scale,
                limit as f32,
                if clipping_evidence {
                    fraction as f32
                } else {
                    0.
                },
            ]);
        }
        let mut append = |delta: &[f64]| {
            if delta.is_empty() {
                return 0;
            }
            let offset = table.len() as u32;
            table.extend(delta.iter().map(|&v| v as f32));
            offset
        };
        let columns = append(&calibration.column_black_delta);
        let rows = append(&calibration.row_black_delta);
        let response = table.len() as u32;
        table.extend(calibration.linearization.iter().copied().map(f32::from));

        Ok(Self {
            origin: [active.x, active.y],
            mosaic,
            repeat: calibration.repeat,
            offsets: [
                columns,
                rows,
                response,
                calibration.linearization.len() as u32,
            ],
            table: bytemuck::cast_slice(&table).into(),
            gains: Maps::new(&header.corrections.linear, [active.width, active.height])?,
        })
    }

    pub(super) fn input(&self, output: CellRegion) -> Result<CellRegion, Error> {
        let [x, y, width, height] = output.try_into()?;
        let [x, y] = [x + self.origin[0], y + self.origin[1]];
        if self.mosaic {
            CellRegion::try_from([
                x / 2,
                y / 2,
                (width + x % 2).div_ceil(2),
                (height + y % 2).div_ceil(2),
            ])
        } else {
            CellRegion::try_from([x, y, width, height])
        }
    }
}

// The largest horizontal and vertical offsets must occur in the same repeat
// phase as the pedestal they modify. The minimum usable range sets unit light.
fn ranges(calibration: &Calibration, planes: usize) -> [f64; 3] {
    let [width, height] = calibration.repeat.map(|v| v as usize);
    let maxima = |delta: &[f64], period: usize| {
        if delta.is_empty() {
            return vec![0.; period];
        }
        let mut peaks = vec![f64::NEG_INFINITY; period];
        for (i, &v) in delta.iter().enumerate() {
            peaks[i % period] = peaks[i % period].max(v);
        }
        peaks
    };
    let columns = maxima(&calibration.column_black_delta, width);
    let rows = maxima(&calibration.row_black_delta, height);
    let mut range = [f64::INFINITY; 3];
    for (i, level) in calibration.levels.iter().enumerate() {
        let site = i / planes;
        let black = level.black + columns[site % width] + rows[site / width];
        range[i % planes] = range[i % planes].min(level.white - black);
    }
    range
}

impl GpuRasterKernel for Linear {
    fn lower(
        &self,
        fragment: &mut Fragment,
        inputs: &[PlannedImage],
        output: PlannedImage,
    ) -> Result<(), Error> {
        let [src] = inputs else {
            return Err(Error::InvalidParameter("expected a measurement raster"));
        };
        let args = fragment.uniform(&[
            src.region.packed(),
            output.region.packed(),
            [
                self.origin[0],
                self.origin[1],
                self.repeat[0],
                self.repeat[1],
            ],
            self.offsets,
        ]);
        let table = fragment.resource(Storage::Data(self.table.clone()));
        let gains = self.gains.binding(fragment);
        static SHADER: OnceLock<Arc<str>> = OnceLock::new();
        let code = SHADER
            .get_or_init(|| concat!(include_str!("gain.wgsl"), include_str!("linear.wgsl")).into());
        fragment.compute(
            code.clone(),
            if self.mosaic { "mosaic" } else { "camera_rgb" },
            vec![
                (0, args),
                (1, Binding::Read(src.resource)),
                (2, Binding::Write(output.resource)),
                (3, Binding::Read(table)),
                (4, gains),
            ],
            output.cells(),
        );
        Ok(())
    }
}
