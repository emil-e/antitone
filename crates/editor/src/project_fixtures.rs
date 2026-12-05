//! Author negative controls through the saved model in editor tests.
use crate::{color::Balance, project::Project};
use glam::DVec3;

pub(crate) trait ProjectFixture {
    fn dmin(&self) -> Option<[f64; 3]>;
    fn set_dmin(&mut self, value: Option<[f64; 3]>);
    fn dmax(&self) -> Option<[f64; 3]>;
    fn set_dmax(&mut self, value: Option<[f64; 3]>);
    fn set_balance(&mut self, value: Balance);
    fn set_gamma(&mut self, value: f64);
    fn set_response(&mut self, value: crate::processing::Response);
    fn white_balance(&self) -> Option<&[f64; 4]>;
    fn white_balance_mut(&mut self) -> Option<&mut [f64; 4]>;
}

impl ProjectFixture for Project {
    // Test ergonomics for reading/writing the active negative interpretation without
    // repeating the enum match at every fixture. Production code uses `InputSettings` directly.

    fn dmin(&self) -> Option<[f64; 3]> {
        match self.input {
            crate::processing::InputSettings::Film {
                interpretation: crate::processing::FilmInterpretation::Negative { dmin, .. },
                ..
            } => dmin.map(|v| v.to_array()),
            crate::processing::InputSettings::Digital {} => None,
        }
    }

    fn set_dmin(&mut self, value: Option<[f64; 3]>) {
        if let crate::processing::InputSettings::Film {
            interpretation: crate::processing::FilmInterpretation::Negative { dmin, .. },
            ..
        } = negative_mut(self)
        {
            *dmin = value.map(DVec3::from_array);
        }
    }

    fn dmax(&self) -> Option<[f64; 3]> {
        match self.input {
            crate::processing::InputSettings::Film {
                interpretation: crate::processing::FilmInterpretation::Negative { dmax, .. },
                ..
            } => dmax.map(|v| v.to_array()),
            crate::processing::InputSettings::Digital {} => None,
        }
    }

    fn set_dmax(&mut self, value: Option<[f64; 3]>) {
        if let crate::processing::InputSettings::Film {
            interpretation: crate::processing::FilmInterpretation::Negative { dmax, .. },
            ..
        } = negative_mut(self)
        {
            *dmax = value.map(DVec3::from_array);
        }
    }

    fn set_balance(&mut self, value: Balance) {
        if let crate::processing::InputSettings::Film {
            interpretation:
                crate::processing::FilmInterpretation::Negative {
                    gamma_balance: balance,
                    ..
                },
            ..
        } = negative_mut(self)
        {
            *balance = value;
        }
    }

    fn set_gamma(&mut self, value: f64) {
        if let crate::processing::InputSettings::Film {
            interpretation: crate::processing::FilmInterpretation::Negative { gamma, .. },
            ..
        } = negative_mut(self)
        {
            *gamma = value;
        }
    }

    fn set_response(&mut self, value: crate::processing::Response) {
        if let crate::processing::InputSettings::Film {
            interpretation: crate::processing::FilmInterpretation::Negative { response, .. },
            ..
        } = negative_mut(self)
        {
            *response = value;
        }
    }

    fn white_balance(&self) -> Option<&[f64; 4]> {
        self.sources
            .first()?
            .white_balance
            .as_ref()
            .map(|wb| &wb.gains)
    }

    fn white_balance_mut(&mut self) -> Option<&mut [f64; 4]> {
        self.sources
            .first_mut()?
            .white_balance
            .as_mut()
            .map(|wb| &mut wb.gains)
    }
}

fn negative_mut(project: &mut Project) -> &mut crate::processing::InputSettings {
    if project.input.is_negative() {
        return &mut project.input;
    }
    project.input = crate::processing::InputSettings::Film {
        interpretation: crate::processing::FilmInterpretation::Negative {
            dmin: None,
            dmax: None,
            response: crate::processing::Response::film(),
            gamma: crate::processing::DEFAULT_GAMMA,
            gamma_balance: crate::color::Balance::default(),
        },
        noise_reduction: Default::default(),
        flat_field: None,
    };
    &mut project.input
}
