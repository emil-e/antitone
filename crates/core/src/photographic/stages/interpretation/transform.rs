//! Captured photographic input transforms and source-inspection interpretation.

use super::{Basis, model::Conversion, scanner::Model};
#[cfg(feature = "render")]
use crate::evaluation::{Function, Value, value};
use crate::{
    Error,
    color::Balance,
    processing::{Calibration, Characteristic, InputBasis, InputInterpretation},
};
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
    basis: InputBasis,
    conversion: Conversion,
}

#[derive(PartialEq, Hash)]
enum Key {
    Digital(Basis),
    Silver(Calibration, Characteristic),
    Colour(Calibration, Characteristic, Balance, Model),
}

impl PartialEq for InputTransform {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl Hash for InputTransform {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key().hash(state);
    }
}

impl InputTransform {
    // Key the effective conversion. The setup can change without altering
    // an ordered RGB scan, just as a viewing matrix cannot affect silver.
    fn key(&self) -> Key {
        match self.conversion() {
            Conversion::Digital(matrix) => Key::Digital(Basis(*matrix)),
            Conversion::BlackAndWhite {
                calibration,
                inversion,
            } => Key::Silver(*calibration, inversion.curve.shape),
            Conversion::Colour {
                calibration,
                inversion,
                scanner,
                ..
            } => Key::Colour(
                *calibration,
                inversion.curve.shape,
                self.input().gamma_balance(),
                scanner.model,
            ),
        }
    }

    #[cfg(feature = "project")]
    pub(crate) fn from_recipe(recipe: &crate::image_recipe::NeutralRecipe) -> Result<Self, Error> {
        let (input, basis) = recipe.processing_transform()?;
        Self::new(input, basis)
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

    pub fn new(
        input: impl Into<InputInterpretation>,
        basis: impl Into<InputBasis>,
    ) -> Result<Self, Error> {
        let input = input.into();
        let basis = basis.into();
        let conversion = Conversion::new(input, basis)?;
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
            basis,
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
        self.0.basis.matrix()
    }

    #[cfg(all(test, feature = "raw"))]
    pub(crate) fn for_source(
        source: &crate::scan::LoadedCapture,
        input: impl Into<InputInterpretation>,
        reference_ev: Option<f64>,
    ) -> Result<Self, Error> {
        let input = input.into();
        let basis = crate::source_recipe::SourceRecipe::from_capture(source, None)
            .input_basis(input, reference_ev)?;
        Self::new(input, basis)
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
