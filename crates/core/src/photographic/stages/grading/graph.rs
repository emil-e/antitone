//! Captured photographic functions over neutral AP1, independent of raster acquisition.

use super::Grading;
use crate::Error;
use crate::evaluation::*;

fn grading_context(
    parameters: &crate::photographic::parameters::ProcessingParameters,
    coverage: u32,
) -> [[u32; 4]; 2] {
    // Match the filtered-view gain packing rather than changing CPU/GPU rounding.
    [
        [parameters.log_roll_gain.exp().to_bits(), 0, 0, 0],
        [coverage, 0, 0, 0],
    ]
}

impl Grading {
    /// Conservative charge for grading arguments retained by a calculation, including shared parents.
    #[cfg(all(feature = "render", feature = "raw", feature = "project"))]
    pub(crate) fn captured_bytes(image: &Value) -> u64 {
        let mut bytes = 0;
        for node in image.ancestors() {
            if let Some(grade) = node.operation_as::<Grade>() {
                bytes += grade
                    .function
                    .bindings
                    .iter()
                    .map(|(_, binding)| match binding {
                        FunctionBinding::Uniform(data) | FunctionBinding::Storage(data) => {
                            data.len() as u64
                        }
                        FunctionBinding::Shared(_) => 0,
                    })
                    .sum::<u64>();
                if let GradeDefinition::Layers { layers, .. } = &grade.definition {
                    bytes += layers.retained_bytes() as u64;
                }
            }
        }
        bytes
    }

    fn layers_function(&self) -> Function {
        Function::new(Grading::shader(), "evaluation_adjustments")
            .with_storage(6, self.layers.clone())
            .with_uniform(7, &self.context)
            .with_uniform(8, &grading_context(&self.parameters, self.coverage))
    }
}

struct Grade {
    definition: GradeDefinition,
    function: Function,
}

#[derive(Clone, Debug, PartialEq, Hash)]
enum GradeDefinition {
    Baseline(crate::processing::FilmBaseline, u32),
    Layers {
        layers: crate::adjustment_layers::AdjustmentLayerSnapshot,
        area: crate::geometry::SourceRegion,
        coverage: u32,
        coordinates: Option<crate::photographic::camera::SourceGeometry>,
    },
}

impl Grade {
    fn coordinates(&self) -> Option<crate::photographic::camera::SourceGeometry> {
        match self.definition {
            GradeDefinition::Layers { coordinates, .. } => coordinates,
            GradeDefinition::Baseline(..) => None,
        }
    }
}

impl Operation for Grade {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new(self.definition.clone()))
    }

    fn reads(
        &self,
        region: CellRegion,
    ) -> Result<Vec<crate::evaluation::Read>, crate::evaluation::Error> {
        Ok(vec![crate::evaluation::Read::new(0, region)])
    }

    fn calculation(
        self: std::sync::Arc<Self>,
        inputs: &[crate::evaluation::value::Value],
        domain: Domain,
        output: CellRegion,
        _budget: crate::evaluation::Tiling,
    ) -> Result<Option<crate::evaluation::value::Calculation>, crate::evaluation::Error> {
        let inputs = crate::evaluation::value::Calculation::references(inputs);
        let operation = if let Some(geometry) = self.coordinates() {
            let code = Grading::camera_shader(&self.function.code);
            let function =
                crate::photographic::camera::coordinates::bind(self.function.clone(), geometry);
            value::Operation::new(
                "camera-coordinate grading v1",
                self.definition.clone(),
                code,
                "camera_adjustments",
                value::Access::Pointwise,
            )
            .with_bindings(function.bindings)
        } else {
            value::Operation::pointwise_function(
                "photographic grading v1",
                self.definition.clone(),
                self.function.clone(),
            )
        };
        value::Calculation::new(domain, output, vec![inputs[0].request(output)?], operation)
            .map(Some)
    }
}

impl Grading {
    #[cfg(feature = "render")]
    pub(crate) fn warmup_values(
        device: &wgpu::Device,
        domain: Domain,
    ) -> Result<Vec<Value>, Error> {
        let grade = Self::new(
            &device.limits(),
            Default::default(),
            crate::adjustment_layers::AdjustmentLayerSnapshot::new(vec![])?,
            [0, 0, 1, 1].into(),
        )?;
        let mut images = Vec::new();
        for coordinates in [
            None,
            Some(crate::photographic::camera::SourceGeometry::new(
                [0, 0, 1, 1],
                [1, 1],
            )?),
        ] {
            for active_layers in [false, true] {
                let mut grading = grade
                    .for_grid(domain.grid.coverage)
                    .with_camera_coordinates(coordinates);
                grading.active_layers = active_layers;
                images.push(grading.compose(borrowed_input(domain))?);
                if active_layers {
                    images.push(grading.layers(borrowed_input(domain))?);
                }
            }
        }
        Ok(images)
    }

    pub(crate) fn camera_shader(grading: &str) -> String {
        [
            grading,
            &crate::photographic::camera::coordinates::shader(),
            include_str!("camera_adjustments.wgsl"),
        ]
        .join("\n")
    }

    pub(crate) fn shader() -> String {
        [
            crate::photographic::stages::shader::functions(),
            include_str!("view_bindings.wgsl").to_owned(),
            include_str!("view.wgsl").to_owned(),
        ]
        .join("\n")
    }

    pub fn for_grid(&self, coverage: u32) -> Self {
        let mut prepared = self.clone();
        prepared.coverage = coverage;
        prepared
    }

    pub(crate) fn with_camera_coordinates(
        mut self,
        geometry: Option<crate::photographic::camera::SourceGeometry>,
    ) -> Self {
        self.coordinates = geometry;
        self
    }

    pub fn baseline_image(
        input: Value,
        baseline: crate::processing::FilmBaseline,
    ) -> Result<Value, Error> {
        let coverage = input.domain().grid.coverage;
        let parameters =
            crate::photographic::parameters::ProcessingParameters::photographic(baseline)?;
        Ok(Self::baseline_at(input, baseline, coverage, &parameters))
    }

    pub fn baseline(&self, input: Value) -> Value {
        Self::baseline_at(input, self.baseline, self.coverage, &self.parameters)
    }

    fn baseline_at(
        input: Value,
        baseline: crate::processing::FilmBaseline,
        coverage: u32,
        parameters: &crate::photographic::parameters::ProcessingParameters,
    ) -> Value {
        let function = Function::new(Grading::shader(), "evaluation_baseline")
            .with_uniform(2, parameters)
            .with_uniform(8, &grading_context(parameters, coverage));
        Value::from_operation(
            input.domain(),
            Some(input),
            Grade {
                definition: GradeDefinition::Baseline(baseline, coverage),
                function,
            },
        )
    }

    pub fn layers(&self, input: Value) -> Result<Value, Error> {
        Ok(if self.active_layers {
            Value::from_operation(
                input.domain(),
                Some(input),
                Grade {
                    definition: GradeDefinition::Layers {
                        layers: self.snapshot.clone(),
                        area: self.area,
                        coverage: self.coverage,
                        coordinates: self.coordinates,
                    },
                    function: self.layers_function(),
                },
            )
        } else {
            input
        })
    }

    pub fn compose(&self, input: Value) -> Result<Value, Error> {
        self.layers(self.baseline(input))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adjustment_layers::{
        AdjustmentLayer, AdjustmentLayerSettings, AdjustmentLayerSnapshot,
    };

    #[test]
    fn roll_and_layers_capture_argument_data_without_gpu_storage() {
        let area = [0, 0, 3, 2].into();
        let domain = Domain {
            bounds: Some(CellRegion::new([0, 0], [3, 2])),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        };
        let grading = Grading::new(
            &wgpu::Limits::default(),
            Default::default(),
            AdjustmentLayerSnapshot::new(vec![AdjustmentLayer::global(AdjustmentLayerSettings {
                exposure: 1.,
                ..Default::default()
            })])
            .unwrap(),
            area,
        )
        .unwrap();
        let baseline = grading.baseline(borrowed_input(domain));
        let layers = grading.layers(baseline.clone()).unwrap();
        let baseline = baseline.operation_as::<Grade>().unwrap();
        let layers = layers.operation_as::<Grade>().unwrap();
        assert!(!baseline.function.bindings.is_empty());
        assert!(
            baseline
                .function
                .bindings
                .iter()
                .all(|(_, binding)| matches!(binding, FunctionBinding::Uniform(_)))
        );
        assert!(
            layers
                .function
                .bindings
                .iter()
                .any(|(_, binding)| matches!(binding, FunctionBinding::Storage(_)))
        );
        assert!(layers.function.bindings.iter().all(|(_, binding)| matches!(
            binding,
            FunctionBinding::Uniform(_) | FunctionBinding::Storage(_)
        )));
    }
}
