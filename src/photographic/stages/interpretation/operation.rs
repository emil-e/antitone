//! Native camera response and working-space conversion.

use super::{InputTransform, model::camera_luminance};
use crate::{
    Error,
    evaluation::*,
    float_hash::f64 as hash_f64,
    photographic::parameters::{ProcessingParameters, STAGE_NEGATIVE},
    processing::{InputInterpretation, RollSettings},
};
use std::hash::{Hash, Hasher};

#[derive(Clone, Copy, Debug)]
pub enum Interpretation {
    Program(InputTransform),
    Packed(ProcessingParameters),
    #[cfg(test)]
    Unavailable,
}

impl PartialEq for Interpretation {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Program(a), Self::Program(b)) => a == b,
            (Self::Packed(a), Self::Packed(b)) => bytemuck::bytes_of(a) == bytemuck::bytes_of(b),
            #[cfg(test)]
            (Self::Unavailable, Self::Unavailable) => true,
            _ => false,
        }
    }
}

impl Hash for Interpretation {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self).hash(state);
        match self {
            Self::Program(program) => {
                std::mem::discriminant(&program.input()).hash(state);
                if let InputInterpretation::Film(
                    crate::processing::FilmInterpretation::Negative {
                        dmin,
                        dmax,
                        response,
                        gamma,
                        gamma_balance: balance,
                        ..
                    },
                ) = program.input()
                {
                    for anchor in [dmin, dmax] {
                        anchor.is_some().hash(state);
                        for channel in anchor.into_iter().flat_map(|value| value.to_array()) {
                            hash_f64(channel, state);
                        }
                    }
                    for control in [
                        response.toe,
                        response.shoulder,
                        gamma,
                        balance.warmth,
                        balance.tint,
                    ] {
                        hash_f64(control, state);
                    }
                }
                for coefficient in program.matrix().to_cols_array() {
                    hash_f64(coefficient, state);
                }
            }
            Self::Packed(parameters) => bytemuck::bytes_of(parameters).hash(state),
            #[cfg(test)]
            Self::Unavailable => {}
        }
    }
}

impl Interpretation {
    fn parameters(&self) -> Result<ProcessingParameters, Error> {
        match self {
            Self::Program(program) => ProcessingParameters::interpret(
                program.input(),
                RollSettings::default(),
                glam::DMat3::IDENTITY,
            ),
            Self::Packed(parameters) => Ok(*parameters),
            #[cfg(test)]
            Self::Unavailable => Err(Error::InvalidParameter(
                "neutral prefix requires captured input interpretation",
            )),
        }
    }
}

fn native_parameters(interpretation: &Interpretation) -> Result<ProcessingParameters, Error> {
    let parameters = interpretation.parameters()?;
    if parameters.graded() {
        Ok(parameters)
    } else {
        ProcessingParameters::digital(Default::default(), glam::DMat3::IDENTITY)
    }
}

pub struct Native {
    identity: NativeIdentity,
}

impl Native {
    pub fn new(interpretation: Interpretation) -> Result<Self, Error> {
        native_parameters(&interpretation)?;
        Ok(Self {
            identity: NativeIdentity(interpretation, None),
        })
    }

    pub fn for_camera(interpretation: Interpretation, matrix: glam::DMat3) -> Result<Self, Error> {
        let parameters = native_parameters(&interpretation)?;
        let luminance = (parameters.stage == STAGE_NEGATIVE).then(|| camera_luminance(matrix));
        Ok(Self {
            identity: NativeIdentity(interpretation, luminance),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct NativeIdentity(pub Interpretation, Option<glam::DVec3>);

impl Hash for NativeIdentity {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
        self.1.is_some().hash(state);
        if let Some(luminance) = self.1 {
            for coefficient in luminance.to_array() {
                hash_f64(coefficient, state);
            }
        }
    }
}

impl Operation for Native {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new(self.identity))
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
        value::Calculation::new(
            domain,
            output,
            vec![inputs[0].request(output)?],
            value::Operation::pointwise_function(
                "native camera interpretation v2",
                self.identity,
                self.function(),
            ),
        )
        .map(Some)
    }
}

impl Native {
    pub(crate) fn function(&self) -> Function {
        let NativeIdentity(interpretation, luminance) = self.identity;
        let parameters =
            native_parameters(&interpretation).expect("captured interpretation was admitted");
        let entry = if luminance.is_some() {
            "native_negative"
        } else {
            "native_response"
        };
        let mut function = Function::new(
            format!(
                "{}\n{}",
                crate::photographic::stages::shader::functions(),
                include_str!("native.wgsl")
            ),
            entry,
        )
        .with_uniform(2, &parameters);
        if let Some(luminance) = luminance {
            function = function.with_uniform(4, &luminance.as_vec3().extend(0.));
        }
        function
    }
}

pub struct Working {
    interpretation: Interpretation,
    matrix: glam::DMat3,
}

impl Working {
    pub fn new(interpretation: Interpretation, matrix: glam::DMat3) -> Result<Self, Error> {
        interpretation.parameters()?;
        crate::photographic::parameters::CameraMatrix::new(matrix)?;
        Ok(Self {
            interpretation,
            matrix,
        })
    }
}

#[derive(Debug, PartialEq)]
struct WorkingIdentity(Interpretation, glam::DMat3);

impl Hash for WorkingIdentity {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
        for coefficient in self.1.to_cols_array() {
            hash_f64(coefficient, state);
        }
    }
}

impl Operation for Working {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new(WorkingIdentity(
            self.interpretation,
            self.matrix,
        )))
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
        value::Calculation::new(
            domain,
            output,
            vec![inputs[0].request(output)?],
            value::Operation::pointwise_function(
                "native to working v1",
                WorkingIdentity(self.interpretation, self.matrix),
                self.function(),
            ),
        )
        .map(Some)
    }
}

impl Working {
    pub(crate) fn function(&self) -> Function {
        let parameters = self
            .interpretation
            .parameters()
            .expect("captured interpretation was admitted");
        let matrix = crate::photographic::parameters::CameraMatrix::new(self.matrix)
            .expect("captured camera matrix was admitted");
        Function::new(
            format!(
                "{}\n{}",
                crate::photographic::stages::shader::functions(),
                include_str!("working.wgsl")
            ),
            "native_to_working",
        )
        .with_uniform(2, &parameters)
        .with_uniform(3, &matrix)
    }
}
