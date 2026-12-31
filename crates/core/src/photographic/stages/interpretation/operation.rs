//! Pointwise camera-light interpretation. Each prefix retains only the settings
//! that affect it; calibration measurements stop before the roll's balance.

use super::{
    InputTransform, InspectionView,
    model::{Conversion, Inversion},
    scanner::Scanner,
};
use crate::{
    Error,
    evaluation::{Function, Value, value},
    photographic::parameters::{CameraMatrix, matrix_columns},
    processing::{
        Calibration, Illumination,
        film_basis::{K_DENSITY, K_TO_AP1},
    },
};
use glam::{DMat3, Vec4};
use std::hash::{Hash, Hasher};

#[derive(Debug, PartialEq)]
struct Basis(DMat3);

impl Hash for Basis {
    fn hash<H: Hasher>(&self, state: &mut H) {
        for coefficient in self.0.to_cols_array() {
            crate::float_hash::f64(coefficient, state);
        }
    }
}

pub(super) fn require_base(calibration: Calibration) -> Result<(), Error> {
    // GPU arithmetic may flush subnormal references to zero before division.
    let base = calibration.dmin.as_vec3();
    if !base.is_finite() || base.min_element() < f32::MIN_POSITIVE {
        return Err(Error::Gpu(
            "film base must be positive and normal in f32".into(),
        ));
    }
    Ok(())
}

// Identical captures of each block share a uniform binding when the evaluator
// fuses these functions. The Value keys track only the fields each one reads.
fn corrected(
    camera: Value,
    calibration: Calibration,
    illumination: Illumination,
    matrix: DMat3,
    scanner: &Scanner,
) -> Result<Value, Error> {
    let acquisition = scanner.acquisition(calibration.dmin);
    let function = |entry| {
        let code = concat!(
            include_str!("density.wgsl"),
            "\n",
            include_str!("scanner.wgsl")
        );
        Function::new(code, entry).with_uniform(1, &acquisition)
    };
    let measured = value::pointwise(
        camera,
        value::Operation::pointwise_function(
            "measured colour density",
            calibration,
            function("colour_density"),
        ),
    )?;
    Ok(value::pointwise(
        measured,
        value::Operation::pointwise_function(
            "scanner characterization",
            (illumination, Basis(matrix)),
            function("characterize"),
        ),
    )?)
}

#[cfg(all(feature = "raw", feature = "project", feature = "render"))]
pub(crate) fn corrected_densities(
    camera: Value,
    calibration: Calibration,
    illumination: Illumination,
    matrix: DMat3,
) -> Result<Value, Error> {
    crate::capture::validate_camera_matrix(matrix)?;
    require_base(calibration.validate()?)?;
    let scanner = Scanner::new(illumination, matrix)?;
    corrected(camera, calibration, illumination, matrix, &scanner)
}

fn characteristic(inversion: Inversion) -> [Vec4; 2] {
    let curve = inversion.curve;
    [
        Vec4::new(
            curve.shape.gamma as f32,
            curve.shape.toe as f32,
            curve.shape.shoulder as f32,
            curve.log_divisor as f32,
        ),
        Vec4::new(
            inversion.join as f32,
            Inversion::TAIL_VALUE as f32,
            inversion.slope as f32,
            0.,
        ),
    ]
}

fn linear_function(matrix: DMat3, entry: &'static str) -> Result<Function, Error> {
    let code = [
        crate::photographic::stages::shader::functions(),
        include_str!("working.wgsl").to_owned(),
    ]
    .join("\n");
    Ok(Function::new(code, entry).with_uniform(3, &CameraMatrix::new(matrix)?))
}

impl InputTransform {
    pub(crate) fn positive(&self, camera: Value) -> Result<Value, Error> {
        let (input, finish) = match self.conversion() {
            Conversion::Digital(matrix) => (camera, linear_function(*matrix, "linear_to_ap1")?),
            Conversion::BlackAndWhite {
                calibration,
                inversion,
            } => {
                let density = value::pointwise(
                    camera,
                    value::Operation::pointwise_function(
                        "silver density",
                        *calibration,
                        Function::new(include_str!("density.wgsl"), "silver_density")
                            .with_uniform(0, &calibration.dmin.as_vec3().extend(0.)),
                    ),
                )?;
                let silver = Function::new(include_str!("film_response.wgsl"), "silver_positive")
                    .with_uniform(0, &characteristic(*inversion));
                (density, silver)
            }
            Conversion::Colour {
                calibration,
                illumination,
                scanner,
                slopes,
                inversion,
            } => {
                let densities =
                    corrected(camera, *calibration, *illumination, self.matrix(), scanner)?;
                let [shape, tail] = characteristic(*inversion);
                let [r, g, b] = matrix_columns(K_DENSITY);
                let [x, y, z] = matrix_columns(K_TO_AP1);
                let film = [shape, tail, slopes.as_vec3().extend(0.), r, g, b, x, y, z];
                let function = |entry| {
                    let code = concat!(
                        include_str!("film_response.wgsl"),
                        "\n",
                        include_str!("records.wgsl")
                    );
                    Function::new(code, entry).with_uniform(1, &film)
                };
                let balanced = value::pointwise(
                    densities,
                    value::Operation::pointwise_function(
                        "film gamma balance",
                        self.input().gamma_balance(),
                        function("balance_density"),
                    ),
                )?;
                let records = value::pointwise(
                    balanced,
                    value::Operation::pointwise_function(
                        "K density separation",
                        (),
                        function("separate_records"),
                    ),
                )?;
                let exposures = value::pointwise(
                    records,
                    value::Operation::pointwise_function(
                        "film record exposures",
                        inversion.curve.shape,
                        function("colour_exposures"),
                    ),
                )?;
                (exposures, function("records_to_ap1"))
            }
        };
        Ok(value::pointwise(
            input,
            value::Operation::pointwise_function("ungraded AP1 positive", self.clone(), finish),
        )?)
    }
}

impl InspectionView {
    pub(crate) fn inspect(self, camera: Value, matrix: DMat3) -> Result<Value, Error> {
        let function =
            linear_function(matrix, "inspect_camera")?.with_uniform(2, &self.parameters()?);
        Ok(value::pointwise(
            camera,
            value::Operation::pointwise_function(
                "camera light inspection",
                (Basis(matrix), Basis(self.matrix)),
                function,
            ),
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        color::Balance,
        evaluation::{CellRegion, Domain, Grid, borrowed_input},
        processing::{InputInterpretation, NegativeInput, NegativeKind},
    };
    use glam::DVec3;

    #[test]
    fn scanner_prefix_depends_on_base_light_and_basis_but_not_film_controls() {
        let camera = borrowed_input(Domain {
            bounds: Some(CellRegion::new([0; 2], [1; 2])),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        });
        let render = |input, matrix| {
            InputTransform::new(input, matrix)
                .unwrap()
                .positive(camera.clone())
                .unwrap()
        };
        let corrected = |image: &Value| {
            image
                .ancestors()
                .find(|node| node.parameters::<Balance>().is_some())
                .unwrap()
                .unary_input()
                .unwrap()
                .clone()
        };
        fn separated(image: &Value) -> &Value {
            image
                .ancestors()
                .find(|node| {
                    node.parameters::<crate::processing::Characteristic>()
                        .is_some()
                })
                .unwrap()
                .unary_input()
                .unwrap()
        }
        let matrix = DMat3::IDENTITY;
        let calibration = Calibration {
            dmin: DVec3::splat(0.8),
        };
        let negative = NegativeInput::from(calibration);
        let original = render(InputInterpretation::from(negative), matrix);
        let prefix = corrected(&original);
        assert!(original.same_definition(&render(negative.into(), matrix)));

        let mut changed = negative;
        let gamma = changed.characteristic.gamma;
        changed.characteristic.gamma = gamma.next_up();
        assert_eq!(changed.characteristic.gamma as f32, gamma as f32);
        let curve = render(changed.into(), matrix);
        assert!(!original.same_definition(&curve));
        assert!(prefix.same_definition(&corrected(&curve)));
        assert!(separated(&original).same_definition(separated(&curve)));

        let mut changed = negative;
        changed.set_gamma_balance(Balance {
            warmth: 0.1,
            tint: 0.,
        });
        let balanced = render(changed.into(), matrix);
        assert!(!original.same_definition(&balanced));
        assert!(prefix.same_definition(&corrected(&balanced)));
        assert!(!separated(&original).same_definition(separated(&balanced)));

        let relit = NegativeInput {
            kind: NegativeKind::Colour {
                illumination: Illumination::NarrowbandRgb {},
                gamma_balance: Balance::default(),
            },
            ..negative
        };
        let relit = corrected(&render(relit.into(), matrix));
        assert!(!prefix.same_definition(&relit));
        assert!(
            prefix
                .unary_input()
                .unwrap()
                .same_definition(relit.unary_input().unwrap())
        );

        let mut changed = negative;
        changed.calibration.dmin.x = calibration.dmin.x.next_up();
        let remeasured = corrected(&render(changed.into(), matrix));
        assert!(!prefix.same_definition(&remeasured));

        let mut basis = matrix;
        basis.x_axis.x = basis.x_axis.x.next_up();
        assert_eq!(matrix_columns(matrix), matrix_columns(basis));
        assert!(!prefix.same_definition(&corrected(&render(negative.into(), basis))));
        let silver = NegativeInput::black_and_white(calibration).into();
        assert!(render(silver, matrix).same_definition(&render(silver, basis)));
        let digital = InputInterpretation::Digital;
        assert!(!render(digital, matrix).same_definition(&render(digital, basis)));
    }
}
