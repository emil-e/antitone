//! Source identity and presentation framing.

#[cfg(test)]
use crate::evaluation::CellRegion;
#[cfg(test)]
use crate::photographic::stages::interpretation::InputTransform;
use crate::{Error, frame_raster::FrameRaster, photographic::camera::SourceGeometry};
#[cfg(test)]
use glam::DMat3;
#[cfg(test)]
use std::sync::Arc;

#[derive(Clone)]
pub(crate) struct SourceRequest {
    pub identity: crate::photographic::camera::identity::Identity,
    pub area: crate::raw::Rect,
    #[cfg(test)]
    fixture: Option<SourceFixture>,
    #[cfg(test)]
    pub field: Option<Arc<crate::flat_field::FlatField>>,
    presentation: FrameRaster,
    #[cfg(test)]
    sample_window: Option<CellRegion>,
    #[cfg(test)]
    working_size: Option<[u32; 2]>,
}

#[cfg(test)]
#[derive(Clone)]
enum SourceFixture {
    Photograph(crate::photographic::test_inputs::AuthoredPhotograph),
    Inspection(DMat3),
}

impl PartialEq for SourceRequest {
    fn eq(&self, other: &Self) -> bool {
        self.same_acquisition(other)
    }
}

impl SourceRequest {
    #[cfg(test)]
    pub fn for_processing(
        frame: FrameRaster,
        input: &crate::photographic::test_inputs::AuthoredPhotograph,
    ) -> Result<Self, Error> {
        let program = input.source_transform().ok_or(Error::InvalidParameter(
            "working photograph has no captured source interpretation",
        ))?;
        program.neutral_parameters()?;
        Ok(Self {
            fixture: Some(SourceFixture::Photograph(input.clone())),
            field: input.field.as_ref().map(|field| field.field().clone()),
            ..Self::for_frame(frame)?
        })
    }

    #[cfg(test)]
    pub fn processing_fixture(&self) -> crate::photographic::test_inputs::AuthoredPhotograph {
        match &self.fixture {
            Some(SourceFixture::Photograph(input)) => input.clone(),
            _ => crate::photographic::test_inputs::AuthoredPhotograph::from(
                crate::photographic::parameters::ProcessingParameters::source(),
            ),
        }
    }

    pub fn frame(&self) -> FrameRaster {
        self.presentation
    }

    pub fn with_identity(
        mut self,
        identity: crate::photographic::camera::identity::Identity,
    ) -> Self {
        self.identity = identity;
        self
    }

    pub fn capture(
        mut self,
        identity: crate::photographic::camera::identity::Identity,
    ) -> Result<Self, Error> {
        if self.identity.captured() && self.identity != identity {
            return Err(Error::Gpu(
                "captured source content differs from available samples".into(),
            ));
        }
        self.identity = identity;
        Ok(self)
    }

    pub fn same_source(&self, other: &Self) -> bool {
        self.identity == other.identity && self.area == other.area
    }

    pub fn same_acquisition(&self, other: &Self) -> bool {
        self.same_source(other) && self.presentation == other.presentation
    }

    #[cfg(test)]
    pub fn with_frame(mut self, frame: FrameRaster) -> Result<Self, Error> {
        if frame.composition.area() != self.area {
            return Err(Error::InvalidParameter(
                "frame belongs to a different source grid",
            ));
        }
        Self::require_frame(frame)?;
        self.presentation = frame;
        self.working_size = None;
        self.sample_window = None;
        Ok(self)
    }

    #[cfg(test)]
    pub(crate) fn with_working_size(mut self, size: [u32; 2]) -> Self {
        self.working_size = Some(size);
        self
    }

    #[cfg(test)]
    pub(crate) fn working_frame(&self) -> FrameRaster {
        FrameRaster {
            output: self.working_size.unwrap_or(self.presentation.output),
            ..self.presentation
        }
    }

    #[cfg(test)]
    pub(crate) fn with_sample_window(mut self, window: CellRegion) -> Self {
        self.sample_window = Some(window);
        self
    }

    #[cfg(test)]
    pub(crate) fn with_margin(self, margin: u32) -> Self {
        let working = self.working_frame();
        let origin = [-(margin as i32); 2];
        self.with_sample_window(CellRegion::new(
            origin,
            working.output.map(|n| n + 2 * margin),
        ))
    }

    #[cfg(test)]
    pub fn input_region(&self) -> Result<CellRegion, Error> {
        self.sample_window
            .unwrap_or_else(|| CellRegion::new([0, 0], self.working_frame().output))
            .validate()
            .map_err(Into::into)
    }

    #[cfg(test)]
    pub fn input_frame(&self) -> Result<FrameRaster, Error> {
        let window = self.input_region()?;
        self.working_frame().processing_region(
            [f64::from(window.x), f64::from(window.y)],
            [window.width, window.height],
        )
    }

    #[cfg(test)]
    pub fn new(
        frame: FrameRaster,
        input: impl Into<crate::processing::InputInterpretation>,
        matrix: DMat3,
        field: Option<Arc<crate::flat_field::FlatField>>,
    ) -> Result<Self, Error> {
        let fixture = crate::photographic::test_inputs::AuthoredPhotograph::new(
            &wgpu::Limits::default(),
            input,
            Default::default(),
            crate::adjustment_layers::AdjustmentLayerSnapshot::new(Vec::new())?,
            matrix,
            frame.composition.area(),
        )?;
        fixture.input_transform().neutral_parameters()?;
        Ok(Self {
            fixture: Some(SourceFixture::Photograph(fixture)),
            field,
            ..Self::for_frame(frame)?
        })
    }

    #[cfg(test)]
    pub fn inspection(frame: FrameRaster) -> Result<Self, Error> {
        Self::for_frame(frame)
    }

    #[cfg(test)]
    pub fn inspection_fixture(
        frame: FrameRaster,
        matrix: DMat3,
        field: Option<Arc<crate::flat_field::FlatField>>,
    ) -> Result<Self, Error> {
        crate::processing::validate_camera_matrix(matrix)?;
        crate::photographic::parameters::CameraMatrix::new(matrix)?;
        Ok(Self {
            fixture: Some(SourceFixture::Inspection(matrix)),
            field,
            ..Self::inspection(frame)?
        })
    }

    #[cfg(test)]
    pub fn is_inspection(&self) -> bool {
        !matches!(self.fixture, Some(SourceFixture::Photograph(_)))
    }

    #[cfg(test)]
    pub fn matrix(&self) -> DMat3 {
        match self.fixture.as_ref().expect("declared scalar fixture") {
            SourceFixture::Photograph(input) => input.input_transform().matrix(),
            SourceFixture::Inspection(matrix) => *matrix,
        }
    }

    #[cfg(test)]
    pub fn program(&self) -> Option<&InputTransform> {
        match &self.fixture {
            Some(SourceFixture::Photograph(input)) => input.source_transform(),
            _ => None,
        }
    }

    fn require_frame(frame: FrameRaster) -> Result<(), Error> {
        if frame.output.contains(&0) || (0..2).any(|axis| frame.min.0[axis] >= frame.max.0[axis]) {
            return Err(Error::InvalidParameter("invalid frame raster"));
        }
        frame.bounds()?;
        let affine = frame.affine()?;
        let determinant = affine[1][0] * affine[2][1] - affine[1][1] * affine[2][0];
        if !determinant.is_finite() || determinant == 0. {
            return Err(Error::Gpu(
                "physical-view footprint exceeds GPU precision".into(),
            ));
        }
        Ok(())
    }

    pub fn for_frame(frame: FrameRaster) -> Result<Self, Error> {
        let area = frame.composition.area();
        Self::require_frame(frame)?;
        SourceGeometry::new(
            [area.x, area.y, area.width, area.height],
            [area.width, area.height],
        )?;
        Ok(Self {
            identity: crate::photographic::camera::identity::Identity::unbound(),
            area,
            #[cfg(test)]
            fixture: None,
            #[cfg(test)]
            field: None,
            presentation: frame,
            #[cfg(test)]
            sample_window: None,
            #[cfg(test)]
            working_size: None,
        })
    }
}
