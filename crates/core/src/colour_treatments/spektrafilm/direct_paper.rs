//! Exposure of a print medium through reconstructed reference-negative records.
use crate::{
    colour_treatments::records,
    processing::characteristic::{Curve, MIDDLE_GREY, Reference},
};
use glam::{DMat3, DVec3};
use std::{collections::BTreeMap, sync::OnceLock};

pub(super) const DEFINITION: &[u8] =
    include_bytes!("../../../../../assets/looks/direct-paper.json");

pub(super) struct Driver {
    log_exposure: DMat3,
    curve: Curve,
    gray_density: f64,
    gray_log_h: DVec3,
}

impl Driver {
    pub(super) fn new(paper: &super::data::Paper) -> Self {
        static MATRICES: OnceLock<BTreeMap<String, [[f64; 3]; 3]>> = OnceLock::new();
        let matrices = MATRICES.get_or_init(|| {
            serde_json::from_slice(DEFINITION).expect("direct-paper density matrices")
        });
        let curve = Reference::COLOUR.curve();
        Self {
            log_exposure: super::matrix(matrices[&paper.id]),
            curve,
            gray_density: curve.density(MIDDLE_GREY),
            gray_log_h: paper.positive_gray_log_h,
        }
    }

    pub(super) fn expose(&self, rgb: DVec3) -> DVec3 {
        // Density attenuates paper light by 10^-density. Mix the signed log
        // exposure offsets before adding the medium's layer-specific grey anchor.
        let offsets = records::paper(rgb).map(|v| self.gray_density - self.curve.density(v));
        self.gray_log_h + self.log_exposure * offsets
    }
}

#[cfg(test)]
mod tests;
