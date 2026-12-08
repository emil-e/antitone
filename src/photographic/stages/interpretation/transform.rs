//! Captured photographic input transforms and source-inspection interpretation.

#[cfg(feature = "render")]
use crate::evaluation::{Function, Value, value};
use crate::{Error, processing::InputInterpretation};
use crate::{
    photographic::camera::ProcessingSource,
    photographic::parameters::{CameraMatrix, ProcessingParameters},
};
use glam::DMat3;

/// The source viewer's transform over ungraded working light.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InspectionView {
    matrix: DMat3,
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
    parameters: ProcessingParameters,
    camera: CameraMatrix,
}

impl PartialEq for InputTransform {
    fn eq(&self, other: &Self) -> bool {
        self.input() == other.input() && self.matrix() == other.matrix()
    }
}

impl InputTransform {
    #[cfg(feature = "project")]
    pub(crate) fn from_recipe(recipe: &crate::image_recipe::SourceRecipe) -> Result<Self, Error> {
        let (input, matrix) = recipe.processing_transform()?;
        Self::new(input, matrix)
    }

    pub fn new(input: impl Into<InputInterpretation>, matrix: DMat3) -> Result<Self, Error> {
        let input = input.into();
        crate::source::validate_camera_matrix(matrix)?;
        let camera = CameraMatrix::new(matrix)?;
        let parameters =
            ProcessingParameters::interpret(input, Default::default(), DMat3::IDENTITY)?;
        Ok(Self(std::sync::Arc::new(PreparedInput {
            input,
            matrix,
            parameters,
            camera,
        })))
    }

    pub(crate) fn input(&self) -> InputInterpretation {
        self.0.input
    }

    pub(crate) fn matrix(&self) -> DMat3 {
        self.0.matrix
    }

    #[cfg(all(test, feature = "raw"))]
    pub(crate) fn for_source(
        source: &crate::scan::DevelopedSource,
        input: impl Into<InputInterpretation>,
        reference_ev: Option<f64>,
    ) -> Result<Self, Error> {
        let input = input.into();
        Self::new(
            input,
            input.positive_matrix(source.camera_to_ap1(), reference_ev)?,
        )
    }

    pub fn source_continuous(
        &self,
        device: &wgpu::Device,
        pixels: &[[f32; 4]],
        geometry: Option<crate::photographic::camera::SourceGeometry>,
    ) -> Result<ProcessingSource, Error> {
        ProcessingSource::new_continuous(device, pixels, self.matrix(), geometry)
    }

    pub(crate) fn neutral_parameters(&self) -> ProcessingParameters {
        self.0.parameters
    }

    pub(super) fn packed_camera(&self) -> CameraMatrix {
        self.0.camera
    }

    #[cfg(all(test, feature = "raw", feature = "project", feature = "render"))]
    pub(crate) fn matches_developed(
        &self,
        source: &crate::scan::DevelopedSource,
        reference_ev: Option<f64>,
    ) -> Result<bool, Error> {
        Ok(self
            .input()
            .positive_matrix(source.camera_to_ap1(), reference_ev)?
            == self.matrix())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_content_is_not_the_packed_shader_encoding() {
        let input = crate::processing::InputInterpretation::Film(
            crate::processing::FilmInterpretation::Negative {
                dmin: Some(glam::DVec3::splat(0.8)),
                dmax: Some(glam::DVec3::splat(0.02)),
                response: crate::processing::Response::film(),
                gamma: 0.75,
                gamma_balance: Default::default(),
            },
        );
        let a = InputTransform::new(input, DMat3::IDENTITY).unwrap();
        let mut changed = input;
        if let crate::processing::InputInterpretation::Film(
            crate::processing::FilmInterpretation::Negative { gamma, .. },
        ) = &mut changed
        {
            *gamma = gamma.next_up();
        }
        let b = InputTransform::new(changed, DMat3::IDENTITY).unwrap();
        let packed_a = a.neutral_parameters();
        let packed_b = b.neutral_parameters();
        assert_eq!(
            bytemuck::bytes_of(&packed_a),
            bytemuck::bytes_of(&packed_b),
            "control must collide after packing"
        );
        assert_ne!(
            a, b,
            "captured input content must distinguish the original parameters"
        );
        assert_eq!(a, InputTransform::new(input, DMat3::IDENTITY).unwrap());
    }
}
