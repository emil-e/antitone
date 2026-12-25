//! Exposure of a print medium through reconstructed reference-negative records.
use crate::colour_treatments::records::Build;
use glam::{DMat3, DVec3};
use std::{collections::BTreeMap, sync::OnceLock};

pub(super) const DEFINITION: &[u8] =
    include_bytes!("../../../../../assets/looks/direct-paper.json");

pub(super) struct Driver {
    log_exposure: DMat3,
    build: Build,
    gray_log_h: DVec3,
}

impl Driver {
    pub(super) fn new(paper: &super::data::Paper) -> Self {
        static MATRICES: OnceLock<BTreeMap<String, [[f64; 3]; 3]>> = OnceLock::new();
        let matrices = MATRICES.get_or_init(|| {
            serde_json::from_slice(DEFINITION).expect("direct-paper density matrices")
        });
        Self {
            log_exposure: super::matrix(matrices[&paper.id]),
            build: Build::paper(),
            gray_log_h: paper.positive_gray_log_h,
        }
    }

    pub(super) fn expose(&self, rgb: DVec3) -> DVec3 {
        // Each additional unit of density removes one log unit of paper light.
        self.gray_log_h - self.log_exposure * self.build.density_offset(rgb)
    }
}

#[cfg(test)]
mod tests;
