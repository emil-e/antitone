use antitone::color::{AP1_TO_XYZ, BRADFORD};
use glam::{DMat3, DVec3};

// Full XYZ/OKLab conversions keep the test calculation distinct from production's
// fused AP1 cone matrix and lightness-projected root difference.
// Matrices: https://www.w3.org/TR/css-color-4/#color-conversion-code
fn adaptation() -> DMat3 {
    let source = BRADFORD * (AP1_TO_XYZ * DVec3::ONE);
    let target = BRADFORD * DVec3::new(0.3127 / 0.3290, 1., 0.3583 / 0.3290);
    BRADFORD.inverse() * DMat3::from_diagonal(target / source) * BRADFORD
}

fn xyz_to_lms() -> DMat3 {
    DMat3::from_cols_array(&[
        0.819022442647055,
        0.0329836558550745,
        0.04817719382823899,
        0.3619062604571286,
        0.9292868602921457,
        0.2642395276821537,
        -0.12887378595068213,
        0.03614466586101669,
        0.6335478283072317,
    ])
}

fn roots_to_lab() -> DMat3 {
    DMat3::from_cols_array(&[
        0.21045426824930336,
        1.977998539071675,
        0.025904030547901084,
        0.7936177747759865,
        -2.4285922502018127,
        0.7827717270900503,
        -0.00407204302528986,
        0.4505937111301374,
        -0.8086757576379514,
    ])
}

pub fn xyz_d65_to_oklab(xyz: DVec3) -> DVec3 {
    roots_to_lab() * (xyz_to_lms() * xyz).map(f64::cbrt)
}

pub fn to_oklab(rgb: DVec3) -> DVec3 {
    xyz_d65_to_oklab(adaptation() * (AP1_TO_XYZ * rgb))
}

pub fn from_oklab(lab: DVec3) -> DVec3 {
    let roots = roots_to_lab().inverse() * lab;
    let xyz = xyz_to_lms().inverse() * (roots * roots * roots);
    AP1_TO_XYZ.inverse() * (adaptation().inverse() * xyz)
}
