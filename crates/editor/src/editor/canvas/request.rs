//! The photograph and footprint requested by one canvas pass, independent
//! of which preview (if any) can already be drawn.
use super::{fallback, interactive};
use crate::{
    frame_raster::FrameRaster,
    geometry::TextureMapping,
    rendering::{
        OutputTarget,
        preview::{DisplayFrame, GpuSourceProxy, PaintedFrame, PhotographRequest},
    },
    scan::CapturedSource,
};
use std::sync::Arc;

#[derive(Clone)]
pub(in crate::editor) enum ImageSource {
    Native(Arc<CapturedSource>),
    Proxy(Arc<GpuSourceProxy>),
    Reference(Arc<DisplayFrame>),
}

impl ImageSource {
    fn same_source(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Native(a), Self::Native(b)) => Arc::ptr_eq(a, b) || a.identity() == b.identity(),
            (Self::Proxy(a), Self::Proxy(b)) => a.same_source(b),
            (Self::Reference(a), Self::Reference(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

#[derive(Clone)]
pub(in crate::editor) struct ImageRequest {
    source: ImageSource,
    capture: PhotographRequest,
    target: OutputTarget,
    frame: FrameRaster,
    mapping: TextureMapping,
    visible: [u32; 2],
}

impl ImageRequest {
    pub(in crate::editor) fn native(
        demand: &interactive::Demand,
        mapping: TextureMapping,
        visible: [u32; 2],
    ) -> Self {
        Self {
            source: ImageSource::Native(demand.pixels.clone()),
            capture: demand.capture.clone(),
            target: demand.target,
            frame: demand.frame,
            mapping,
            visible,
        }
    }

    pub(super) fn proxy(
        demand: &fallback::Demand,
        mapping: TextureMapping,
        visible: [u32; 2],
    ) -> Self {
        Self {
            source: ImageSource::Proxy(demand.proxy.clone()),
            capture: demand.capture.clone(),
            target: demand.target,
            frame: demand.frame,
            mapping,
            visible,
        }
    }

    // Flat owns a separate reconstruction. Its exact bound image is the input,
    // never a request to process the selected photograph.
    pub(super) fn reference(painted: &PaintedFrame) -> Self {
        let view = painted.view();
        Self {
            source: ImageSource::Reference(view.clone()),
            capture: view.capture().clone(),
            target: view.target(),
            frame: view.frame(),
            mapping: painted.mapping(),
            visible: painted.size(),
        }
    }

    pub(in crate::editor) fn source(&self) -> &ImageSource {
        &self.source
    }

    pub(in crate::editor) fn capture(&self) -> &PhotographRequest {
        &self.capture
    }

    pub(in crate::editor) fn target(&self) -> OutputTarget {
        self.target
    }

    pub(in crate::editor) fn frame(&self) -> FrameRaster {
        self.frame
    }

    pub(in crate::editor) fn mapping(&self) -> TextureMapping {
        self.mapping
    }

    pub(in crate::editor) fn visible(&self) -> [u32; 2] {
        self.visible
    }

    #[cfg(test)]
    pub(in crate::editor) fn is_proxy(&self) -> bool {
        matches!(self.source, ImageSource::Proxy(_))
    }

    #[cfg(test)]
    pub(in crate::editor) fn is_reference(&self) -> bool {
        matches!(self.source, ImageSource::Reference(_))
    }

    pub(in crate::editor) fn same_calculation(&self, other: &Self) -> bool {
        self.source.same_source(&other.source)
            && self.target == other.target
            && self.frame == other.frame
            && self.mapping == other.mapping
            && self.visible == other.visible
            && self.capture == other.capture
    }

    pub(in crate::editor) fn can_hold(&self, other: &Self) -> bool {
        self.source.same_source(&other.source)
            && self.target == other.target
            && self.frame.composition == other.frame.composition
            && self.capture.is_inspection() == other.capture.is_inspection()
            && self.capture.correction_map().is_some() == other.capture.correction_map().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        flat_field::FlatField, geometry::Composition,
        photographic::parameters::ProcessingParameters,
    };

    #[test]
    fn navigation_allows_holding_but_not_reuse_and_correction_bypass_forbids_both() {
        let source = crate::editor::tests::captured_fixture();
        let composition =
            Composition::new(source.area(), Default::default(), Default::default()).unwrap();
        let frame = FrameRaster::full(composition).unwrap();
        let input = ProcessingParameters::source_inspection(0.).unwrap();
        let original = ImageRequest {
            source: ImageSource::Native(source.clone()),
            capture: PhotographRequest::inspection(input).unwrap(),
            target: OutputTarget::Srgb,
            frame,
            mapping: TextureMapping::IDENTITY,
            visible: frame.output,
        };

        let mut panned = original.clone();
        panned.mapping = [0.25, 0., 0.75, 1.].into();
        let mut resized = original.clone();
        resized.visible[0] += 1;
        for changed in [panned, resized] {
            assert!(original.can_hold(&changed));
            assert!(!original.same_calculation(&changed));
        }

        let map =
            FlatField::from_nodes(source.info().area, [2, 2], vec![glam::DVec3::splat(1.2); 4])
                .unwrap();
        let mut corrected = original.clone();
        corrected.capture = corrected
            .capture
            .with_inspection_correction(Some(Arc::new(map)));
        assert!(!original.can_hold(&corrected));
        assert!(!original.same_calculation(&corrected));
    }
}
