use glam::{DMat3, DVec3};

// Balanced densities → record densities, then linear record exposures → AP1.
// The chart fit adds a shared row to each S4 matrix, retaining its channel
// differences. Direct receivers invert this same pair (scripts/film).
pub(crate) const K_DENSITY: DMat3 = DMat3::from_cols(
    DVec3::new(
        0.7084650638051089,
        0.046627312954108865,
        0.047822927765108866,
    ),
    DVec3::new(0.25339429397080737, 0.9481622885178074, 0.16753290039080737),
    DVec3::new(
        0.038140642224083726,
        0.00521039852908373,
        0.7846441718440837,
    ),
);
pub(crate) const K_TO_AP1: DMat3 = DMat3::from_cols(
    DVec3::new(
        0.9718987621393537,
        0.06828003888735368,
        -0.0002964943846463161,
    ),
    DVec3::new(
        0.041696456095660514,
        0.9910402770356606,
        0.08187705122666052,
    ),
    DVec3::new(
        -0.013593069075014199,
        -0.0593193191170142,
        0.9184094660419858,
    ),
);
