//! Direct paper exposure from the shared reference characteristic on fitted AP1 records.
use crate::looks::characteristic::{Characteristic, reference};
use glam::{DMat3, DVec3};
use serde::Deserialize;
use std::sync::OnceLock;

pub(super) const DEFINITION: &[u8] = include_bytes!("../../../assets/looks/direct-paper.json");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Calibration {
    off_diagonal: [[f64; 2]; 3],
    knee_ratio: f64,
    floor_ratio: f64,
}

fn calibration() -> &'static Calibration {
    static CALIBRATION: OnceLock<Calibration> = OnceLock::new();
    CALIBRATION.get_or_init(|| {
        let value: Calibration =
            serde_json::from_slice(DEFINITION).expect("direct-paper calibration");
        assert!(value.off_diagonal.iter().flatten().all(|x| x.is_finite()));
        assert!(0. < value.floor_ratio && value.floor_ratio < value.knee_ratio);
        assert!(value.knee_ratio < 1.);
        value
    })
}

impl Calibration {
    fn exposure(&self) -> DMat3 {
        let [[rg, rb], [gr, gb], [br, bg]] = self.off_diagonal;
        super::matrix([
            [1. - (rg + rb), rg, rb],
            [gr, 1. - (gr + gb), gb],
            [br, bg, 1. - (br + bg)],
        ])
    }

    fn compress(&self, records: DVec3) -> DVec3 {
        let peak = records.max_element();
        if peak <= 0. {
            return records;
        }

        // Preserve strong records and lift weak records off the toe's zero branch.
        let knee = peak * self.knee_ratio;
        let width = self.knee_ratio - self.floor_ratio;
        records.map(|record| {
            if record >= knee {
                record
            } else {
                // The exponential shoulder joins the identity with unit slope.
                let below_knee = record / peak - self.knee_ratio;
                peak * (self.floor_ratio + width * (below_knee / width).exp())
            }
        })
    }
}

pub(super) struct Driver {
    calibration: &'static Calibration,
    exposure: DMat3,
    curve: &'static Characteristic,
    base_log_h: DVec3,
}

impl Driver {
    pub(super) fn new(gray_log_h: DVec3) -> Self {
        let curve = reference();
        let calibration = calibration();
        Self {
            calibration,
            exposure: calibration.exposure(),
            curve,
            base_log_h: gray_log_h + DVec3::splat(curve.density(curve.gray)),
        }
    }

    pub(super) fn expose(&self, rgb: DVec3) -> DVec3 {
        // A developed density increment attenuates paper light by 10^-density.
        let records = self.calibration.compress(self.exposure * rgb);
        self.base_log_h - records.map(|record| self.curve.density(record))
    }
}

#[cfg(test)]
mod tests;
