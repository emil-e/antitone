//! Capture-balanced highlight estimates return to unbalanced camera light.

use crate::evaluation::{Binding, Error, Fragment, PlannedImage, value::GpuRasterKernel};
use antitone_raw::capture::{Capture, Samples};
use std::sync::{Arc, OnceLock};

#[derive(Clone, Copy)]
pub(super) struct Repair {
    pattern: [u32; 4],
    balance: [f32; 4],
}

impl Repair {
    pub(super) fn new(capture: &Capture) -> Option<Self> {
        // RGB conversions and applied gains can conceal which photosites clipped.
        let Samples::Mosaic { pattern, .. } = capture.samples() else {
            return None;
        };
        let [r, g, b] = capture.header().colour.capture_balance()?.map(|v| v as f32);
        if capture.calibration().applied_balance.is_some()
            || ![r, g, b].iter().all(|v| v.is_finite() && *v > 0.)
            || r.max(g).max(b) > 256. * r.min(g).min(b)
        {
            return None;
        }
        let active = capture.header().geometry.active;
        let n = pattern.period();
        let mut cells = [0, 0, 0, n];
        for i in 0..n * n {
            let channel = pattern.at(active.x + i % n, active.y + i / n).channel() as u32;
            cells[(i / 16) as usize] |= channel << (2 * (i % 16));
        }
        Some(Self {
            pattern: cells,
            balance: [r, g, b, 0.],
        })
    }
}

impl GpuRasterKernel for Repair {
    fn lower(
        &self,
        fragment: &mut Fragment,
        inputs: &[PlannedImage],
        output: PlannedImage,
    ) -> Result<(), Error> {
        let [src] = inputs else {
            return Err(Error::InvalidParameter(
                "expected reconstructed camera light",
            ));
        };
        let args = fragment.uniform(&[
            src.region.packed(),
            output.region.packed(),
            self.pattern,
            self.balance.map(f32::to_bits),
        ]);
        static SHADER: OnceLock<Arc<str>> = OnceLock::new();
        let code = SHADER.get_or_init(|| include_str!("repair.wgsl").into());
        fragment.compute(
            code.clone(),
            "repair",
            vec![
                (0, args),
                (1, Binding::Read(src.resource)),
                (2, Binding::Write(output.resource)),
            ],
            output.cells(),
        );
        Ok(())
    }
}
