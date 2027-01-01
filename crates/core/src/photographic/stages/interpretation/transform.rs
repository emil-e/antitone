//! Captured photographic input transforms and source-inspection interpretation.

use super::model::Conversion;
#[cfg(feature = "render")]
use crate::evaluation::{Function, Value, value};
use crate::{Error, processing::InputInterpretation};
use crate::{
    photographic::camera::ProcessingSource,
    photographic::parameters::{CameraMatrix, ProcessingParameters},
};
use glam::DMat3;
use std::hash::{Hash, Hasher};

/// The source viewer's transform over ungraded working light.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InspectionView {
    pub(super) matrix: DMat3,
}

impl InspectionView {
    pub fn new(transform: DMat3, exposure: f64) -> Result<Self, Error> {
        let matrix = transform * crate::processing::exposure_multiplier(exposure)?;
        let parameters = ProcessingParameters::source_with_matrix(matrix)?;
        let packed = DMat3::from_cols(
            parameters.post[0].truncate().as_dvec3(),
            parameters.post[1].truncate().as_dvec3(),
            parameters.post[2].truncate().as_dvec3(),
        );
        if packed.determinant() == 0. {
            return Err(Error::InvalidParameter("singular source-view transform"));
        }
        Ok(Self { matrix })
    }

    pub(crate) fn from_parameters(parameters: ProcessingParameters) -> Result<Self, Error> {
        let matrix = DMat3::from_cols(
            parameters.post[0].truncate().as_dvec3(),
            parameters.post[1].truncate().as_dvec3(),
            parameters.post[2].truncate().as_dvec3(),
        );
        let view = Self::new(matrix, 0.)?;
        if bytemuck::bytes_of(&view.parameters()?) != bytemuck::bytes_of(&parameters) {
            return Err(Error::InvalidParameter(
                "inspection requires a source-view transform",
            ));
        }
        Ok(view)
    }

    pub(crate) fn parameters(self) -> Result<ProcessingParameters, Error> {
        ProcessingParameters::source_with_matrix(self.matrix)
    }
}

#[cfg(feature = "render")]
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
struct FilteredInspection {
    columns: [[f32; 4]; 3],
    coverage: [u32; 4],
}

#[cfg(feature = "render")]
impl std::hash::Hash for FilteredInspection {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        for value in self.columns.into_iter().flatten() {
            crate::float_hash::f32(value, state);
        }
        self.coverage.hash(state);
    }
}

/// Apply the viewing transform to already-filtered, ungraded working light.
#[cfg(feature = "render")]
pub(crate) fn inspect_filtered(
    input: Value,
    parameters: ProcessingParameters,
) -> Result<Value, Error> {
    let operation = FilteredInspection {
        columns: parameters.post.map(|column| column.to_array()),
        coverage: [input.domain().grid.coverage, 0, 0, 0],
    };
    value::pointwise(
        input,
        value::Operation::pointwise_function(
            "source inspection v1",
            operation,
            Function::new(include_str!("inspection.wgsl"), "inspect_source")
                .with_uniform(0, &operation),
        ),
    )
    .map_err(Into::into)
}

#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
pub(crate) fn has_filtered_inspection(image: &Value) -> bool {
    image
        .ancestors()
        .any(|node| node.parameters::<FilteredInspection>().is_some())
}

/// Source execution captured separately from photographic controls.
#[derive(Clone, Debug)]
pub struct InputTransform(std::sync::Arc<PreparedInput>);

#[derive(Debug)]
struct PreparedInput {
    input: InputInterpretation,
    matrix: DMat3,
    conversion: Conversion,
}

impl PartialEq for InputTransform {
    fn eq(&self, other: &Self) -> bool {
        self.input() == other.input() && self.colour_basis() == other.colour_basis()
    }
}

impl Hash for InputTransform {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.input().hash(state);
        if let Some(matrix) = self.colour_basis() {
            for coefficient in matrix.to_cols_array() {
                crate::float_hash::f64(coefficient, state);
            }
        }
    }
}

impl InputTransform {
    // The source retains its camera basis for inspection, but B&W uses no colour transform.
    fn colour_basis(&self) -> Option<DMat3> {
        (!self.input().is_black_and_white()).then(|| self.matrix())
    }

    #[cfg(feature = "project")]
    pub(crate) fn from_recipe(recipe: &crate::image_recipe::NeutralRecipe) -> Result<Self, Error> {
        let (input, matrix) = recipe.processing_transform()?;
        Self::new(input, matrix)
    }

    /// Select the conversion for unbalanced camera light. A missing capture white
    /// prevents as-shot rendering, not transmission measurements or film inversion.
    #[cfg(any(feature = "raw", feature = "project"))]
    pub fn from_camera(
        input: impl Into<InputInterpretation>,
        camera: &crate::capture::camera_basis::CameraTransforms,
        reference_ev: Option<f64>,
    ) -> Result<Self, Error> {
        let input = input.into();
        Self::new(input, input.camera_matrix(camera, reference_ev)?)
    }

    pub fn new(input: impl Into<InputInterpretation>, matrix: DMat3) -> Result<Self, Error> {
        let input = input.into();
        let conversion = Conversion::new(input, matrix)?;
        match conversion {
            Conversion::Digital(matrix) => {
                CameraMatrix::new(matrix)?;
            }
            Conversion::Colour { calibration, .. }
            | Conversion::BlackAndWhite { calibration, .. } => {
                super::operation::require_base(calibration)?;
            }
        }
        Ok(Self(std::sync::Arc::new(PreparedInput {
            input,
            matrix,
            conversion,
        })))
    }

    pub(super) fn conversion(&self) -> &Conversion {
        &self.0.conversion
    }

    pub(crate) fn input(&self) -> InputInterpretation {
        self.0.input
    }

    pub(crate) fn matrix(&self) -> DMat3 {
        self.0.matrix
    }

    #[cfg(all(test, feature = "raw"))]
    pub(crate) fn for_source(
        source: &crate::scan::LoadedCapture,
        input: impl Into<InputInterpretation>,
        reference_ev: Option<f64>,
    ) -> Result<Self, Error> {
        Self::from_camera(input, &source.info().transforms, reference_ev)
    }

    pub fn source_continuous(
        &self,
        device: &wgpu::Device,
        pixels: &[[f32; 4]],
        geometry: Option<crate::photographic::camera::SourceGeometry>,
    ) -> Result<ProcessingSource, Error> {
        ProcessingSource::new_continuous(device, pixels, self.matrix(), geometry)
    }

    #[cfg(all(test, feature = "raw", feature = "project", feature = "render"))]
    pub(crate) fn matches_capture(
        &self,
        source: &crate::scan::LoadedCapture,
        reference_ev: Option<f64>,
    ) -> Result<bool, Error> {
        Ok(self
            .input()
            .camera_matrix(&source.info().transforms, reference_ev)?
            == self.matrix())
    }
}
