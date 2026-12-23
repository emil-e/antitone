use glam::{DMat3, DVec3};

// The still-film fit pairs the density basis of the three records with the
// linear transform from their independent exposures to AP1.
pub(crate) const K_DENSITY: DMat3 = DMat3::from_cols(
    DVec3::new(0.755262436540, 0.070687164205, 0.087060952176),
    DVec3::new(0.211843677639, 0.941641958692, 0.152757013177),
    DVec3::new(0.032893885821, -0.012329122897, 0.760182034646),
);
pub(crate) const K_TO_AP1: DMat3 = DMat3::from_cols(
    DVec3::new(0.978322306662, 0.093509193624, 0.027558107403),
    DVec3::new(0.006519741918, 0.915666496029, 0.049209006107),
    DVec3::new(0.015160100580, -0.009174692846, 0.923222909375),
);
