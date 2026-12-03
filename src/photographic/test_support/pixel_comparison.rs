use glam::DVec3;

pub(crate) fn checked_error(expected: &[DVec3], actual: &[[f32; 4]]) -> Result<f64, &'static str> {
    if expected.len() != actual.len() {
        return Err("pixel count differs");
    }
    if expected.iter().any(|v| !v.is_finite()) || actual.iter().flatten().any(|v| !v.is_finite()) {
        return Err("nonfinite comparison sample");
    }
    Ok(expected
        .iter()
        .zip(actual)
        .map(|(e, a)| {
            (*e - DVec3::new(a[0] as f64, a[1] as f64, a[2] as f64))
                .abs()
                .max_element()
        })
        .fold(0., f64::max))
}

pub(crate) fn max_error(expected: &[DVec3], actual: &[[f32; 4]]) -> f64 {
    checked_error(expected, actual).expect("comparison requires complete finite images")
}

#[test]
fn comparison_helpers_reject_nan_metadata_and_truncated_output() {
    let expected = [glam::DVec3::ONE];
    assert_eq!(checked_error(&expected, &[[1., 1., 1., 0.]]), Ok(0.));
    for invalid in [
        [f32::NAN, 1., 1., 0.],
        [1., 1., 1., f32::NAN],
        [f32::INFINITY, 1., 1., 0.],
    ] {
        assert!(checked_error(&expected, &[invalid]).is_err());
    }
    assert!(checked_error(&expected, &[]).is_err());
    assert!(checked_error(&[glam::DVec3::splat(f64::NAN)], &[[1.; 4]]).is_err());
}
