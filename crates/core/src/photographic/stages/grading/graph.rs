//! Captured photographic functions over neutral AP1, independent of raster acquisition.

use super::{Grading, dynamic_range, operation::LayerRun};
use crate::Error;
use crate::evaluation::*;
use crate::grade::DynamicRange;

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
    #[cfg(all(test, feature = "raw", feature = "project", feature = "render"))]
    pub(crate) fn stage_count(image: &Value) -> usize {
        image
            .ancestors()
            .filter(|node| node.operation_as::<Grade>().is_some())
            .count()
    }

    fn layers_function(&self, run: &LayerRun) -> Function {
        let mut context = self.context;
        context.layer_count = run.layers.len() as u32;
        Function::new(Grading::shader(), "evaluation_adjustments")
            .with_storage(6, run.parameters.clone())
            .with_uniform(7, &context)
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
        layers: std::sync::Arc<[crate::adjustment_layers::AdjustmentLayer]>,
        area: crate::geometry::SourceRegion,
        coverage: u32,
        coordinates: Option<crate::photographic::camera::SourceGeometry>,
    },
}

impl Grade {
    fn range(&self) -> Option<DynamicRange> {
        match &self.definition {
            GradeDefinition::Layers { layers, .. } => {
                let range = layers[0].grade.dynamic_range;
                (!range.is_neutral()).then_some(range)
            }
            GradeDefinition::Baseline(..) => None,
        }
    }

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
        let mut reads = vec![crate::evaluation::Read::new(0, region)];
        if self.range().is_some() {
            reads.push(crate::evaluation::Read::new(1, region));
        }
        Ok(reads)
    }

    fn calculation(
        self: std::sync::Arc<Self>,
        inputs: &[crate::evaluation::value::Value],
        domain: Domain,
        output: CellRegion,
        _budget: crate::evaluation::Tiling,
    ) -> Result<Option<crate::evaluation::value::Calculation>, crate::evaluation::Error> {
        let inputs = value::Calculation::references(inputs)
            .into_iter()
            .map(|input| input.request(output))
            .collect::<Result<Vec<_>, _>>()?;
        let mut function = self.function.clone();
        let camera = self.coordinates();
        if let Some(geometry) = camera {
            function.code = Grading::camera_shader(&function.code).into();
            function = crate::photographic::camera::coordinates::bind(function, geometry);
        }
        let operation = if let Some(range) = self.range() {
            let entry = if camera.is_some() {
                "camera_dynamic_range"
            } else {
                "evaluation_dynamic_range"
            };
            value::Operation::new(
                "photographic dynamic range v1",
                self.definition.clone(),
                function.code,
                entry,
                value::Access::Pointwise,
            )
            .with_bindings(function.bindings)
            .with_uniform("vec4f", &dynamic_range::exposure_scales(range))
        } else if camera.is_some() {
            value::Operation::new(
                "camera-coordinate grading v1",
                self.definition.clone(),
                function.code,
                "camera_adjustments",
                value::Access::Pointwise,
            )
            .with_bindings(function.bindings)
        } else {
            value::Operation::pointwise_function(
                "photographic grading v1",
                self.definition.clone(),
                function,
            )
        };
        value::Calculation::new(domain, output, inputs, operation).map(Some)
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
            crate::grade::GradingSnapshot::new(vec![
                crate::adjustment_layers::AdjustmentLayer::global(crate::grade::GradeSettings {
                    exposure: 1.,
                    ..Default::default()
                }),
            ])?,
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
            let grading = grade
                .for_grid(domain.grid.coverage)
                .with_camera_coordinates(coordinates);
            images.push(grading.baseline(borrowed_input(domain)));
            images.push(grading.compose(borrowed_input(domain))?);
            images.push(grading.layers(borrowed_input(domain))?);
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

    pub fn layers(&self, mut input: Value) -> Result<Value, Error> {
        let domain = input.domain();
        for run in self.runs.iter() {
            let grade = Grade {
                definition: GradeDefinition::Layers {
                    layers: run.layers.clone(),
                    area: self.area,
                    coverage: self.coverage,
                    coordinates: self.coordinates,
                },
                function: self.layers_function(run),
            };
            input = if grade.range().is_some() {
                // Both the analysis and application consume the same exposed pixels.
                // Neither strengths nor downstream contrast enter the analysis key.
                let input = input.for_reuse();
                let fields = dynamic_range::responses(input.clone(), self.binding_bytes)?;
                Value::from_operation(domain, [input, fields], grade)
            } else {
                Value::from_operation(domain, [input], grade)
            };
        }
        Ok(input)
    }

    pub fn compose(&self, input: Value) -> Result<Value, Error> {
        self.layers(self.baseline(input))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        adjustment_layers::AdjustmentLayer,
        grade::{GradeSettings, GradingSnapshot},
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
            GradingSnapshot::new(vec![AdjustmentLayer::global(GradeSettings {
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
