use glam::{DMat3, DVec3};

// Restrained S4 fit (scripts/film): balanced densities → record densities,
// then independent linear record exposures → AP1. Direct receivers invert both.
pub(crate) const K_DENSITY: DMat3 = DMat3::from_cols(
    DVec3::new(0.738929420596, 0.077091669745, 0.078287284556),
    DVec3::new(0.231989232241, 0.926757226788, 0.146127838661),
    DVec3::new(0.029081347163, -0.003848896532, 0.775584876783),
);
pub(crate) const K_TO_AP1: DMat3 = DMat3::from_cols(
    DVec3::new(0.990297135388, 0.086678412136, 0.018101878864),
    DVec3::new(0.014524810626, 0.963868631566, 0.054705405757),
    DVec3::new(-0.004819796854, -0.050546046896, 0.927182738263),
);
