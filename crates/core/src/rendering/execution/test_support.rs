//! Authored original-cell arguments retained by fixtures for independent controls and comparisons.

use super::*;
use crate::photographic::graph::authoring::PhotographTaps;
use crate::{
    Error,
    adjustment_layers::AdjustmentLayerSnapshot,
    geometry::Composition,
    photographic::stages::flat_field::GpuFlatField,
    photographic::{
        graph::authoring::Assembly,
        stages::{grading::Grading, interpretation::InputTransform},
    },
    processing::{FilmBaseline, InputSettings},
    rendering::OutputTarget,
    scan::DevelopedSource,
};
use std::sync::Arc;

/// Processing reference, independent of file codec, transfer encoding and sample storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OutputReference {
    SceneReferred,
    DisplayReferred(OutputTarget),
}

#[cfg(all(target_os = "macos", feature = "ocio-reference"))]
impl OutputReference {
    pub fn display_target(self) -> Option<OutputTarget> {
        match self {
            Self::SceneReferred => None,
            Self::DisplayReferred(target) => Some(target),
        }
    }
}

pub(crate) struct OriginalControls<'a> {
    pub source: &'a Arc<DevelopedSource>,
    pub reference_ev: Option<f64>,
    pub field: Option<Arc<GpuFlatField>>,
    pub input: InputSettings,
    pub baseline: FilmBaseline,
    pub grade: AdjustmentLayerSnapshot,
    pub repairs: &'a [crate::dust_repair::Repair],
    pub composition: Composition,
    pub stages: Assembly,
    pub output: OutputReference,
    pub luts: crate::looks::LutChain,
    pub encoding: SampleEncoding,
}

impl OriginalControls<'_> {
    pub fn lower(
        self,
        device: &wgpu::Device,
        renderer: &crate::render_fixture::RenderFixture,
    ) -> Result<Request, Error> {
        if self.source.area() != self.composition.area() {
            return Err(Error::Gpu("fixture source/photograph mismatch".into()));
        }
        let photograph = PhotographTaps::authored_original(
            crate::photographic::camera::camera_source(self.source)?,
            self.field,
            InputTransform::for_source(self.source, self.input, self.reference_ev)?,
            Grading::new(
                &device.limits(),
                self.baseline,
                self.grade,
                self.source.area(),
            )?,
            self.repairs.to_vec(),
            &self.stages,
        )?;
        let definition = match self.output {
            OutputReference::SceneReferred => photograph.processed,
            OutputReference::DisplayReferred(target) => crate::photographic::graph::display_output(
                photograph.processed,
                &self.luts,
                &renderer.looks,
                renderer.drt.get(target),
            )?,
        };
        Ok(Request {
            definition,
            composition: self.composition,
            encoding: self.encoding,
        })
    }
}
