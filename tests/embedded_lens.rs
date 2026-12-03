use antitone::{
    geometry::SourceRegion,
    lens::{EmbeddedLensGeometry, EmbeddedLensProfile, LensCorrections},
};
use glam::{DVec2, DVec3};

#[test]
fn constant_profile_combines_independent_components_at_every_knot() {
    let distortion = vec![15. / 16.; 16];
    let ca = vec![DVec2::new(129. / 128., 63. / 64.); 16];
    let lens = EmbeddedLensProfile::from_knots(&distortion, &ca, &[]).unwrap();
    assert!(lens.has_distortion() && lens.has_ca());
    for distortion in [false, true] {
        for ca in [false, true] {
            let corrections = LensCorrections { distortion, ca };
            let scale = if distortion { 15. / 16. } else { 1. };
            let expected = if ca {
                DVec3::new(129. / 128., 1., 63. / 64.) * scale
            } else {
                DVec3::splat(scale)
            };
            for radius in [0., 0.01, 0.5, 1.] {
                assert_eq!(lens.inverse_scales(radius, corrections).unwrap(), expected);
            }
            let offset = DVec2::new(0.3, -0.4);
            let mapped = lens.inverse_map(offset, corrections).unwrap();
            for channel in 0..3 {
                assert_eq!(mapped[channel], offset * expected[channel]);
            }
            assert_eq!(
                lens.inverse_map(DVec2::ZERO, corrections).unwrap(),
                [DVec2::ZERO; 3]
            );
        }
    }
}

#[test]
fn interpolation_uses_shifted_radial_knots_and_combines_channels_at_each_knot() {
    let distortion: Vec<f64> = (0..16).map(|i| 1. + i as f64 / 64.).collect();
    let ca: Vec<DVec2> = (0..16)
        .map(|i| DVec2::new(1. + i as f64 / 16384., 1. - i as f64 / 8192.))
        .collect();
    let lens = EmbeddedLensProfile::from_knots(&distortion, &ca, &[]).unwrap();
    let expected = |i: f64| DVec3::new(1. + i / 16384., 1., 1. - i / 8192.) * (1. + i / 64.);
    for i in 0..15 {
        let radius = (i as f64 + 0.5) / 15.;
        let actual = lens.inverse_scales(radius, LensCorrections::ALL).unwrap();
        assert!((actual - expected(i as f64)).abs().max_element() < 1e-14);
    }
    for i in 0..15 {
        let radius = (i as f64 + 1.) / 15.;
        let expected = (expected(i as f64) + expected(i as f64 + 1.)) / 2.;
        let actual = lens.inverse_scales(radius, LensCorrections::ALL).unwrap();
        assert!((actual - expected).abs().max_element() < 1e-14);
    }
    assert_eq!(
        lens.inverse_scales(0.01, LensCorrections::ALL).unwrap(),
        DVec3::ONE
    );
}

#[test]
fn normalized_knots_reject_nonfinite_and_mismatched_component_counts() {
    for distortion in [vec![f64::NAN], vec![f64::INFINITY], vec![-1.]] {
        assert!(EmbeddedLensProfile::from_knots(&distortion, &[], &[]).is_err());
    }
    for ca in [vec![DVec2::new(f64::INFINITY, 1.)], vec![DVec2::NAN]] {
        assert!(EmbeddedLensProfile::from_knots(&[], &ca, &[]).is_err());
    }
    for attenuation in [vec![0.], vec![-1.], vec![f64::NAN]] {
        assert!(EmbeddedLensProfile::from_knots(&[], &[], &attenuation).is_err());
    }
    assert!(EmbeddedLensProfile::from_knots(&[1.], &[DVec2::ONE; 2], &[]).is_err());
}

#[test]
fn positive_scales_do_not_allow_a_radial_fold_between_knots() {
    assert!(EmbeddedLensProfile::from_knots(&[0.; 16], &[], &[]).is_err());
    let mut folding = vec![1.; 15];
    folding.push(0.5);
    assert!(EmbeddedLensProfile::from_knots(&folding, &[], &[]).is_err());
    let distortion = [1., 1. - 10922. / 16384.];
    let ca = [
        DVec2::new(1. + 32767. / 2097152., 1.),
        DVec2::new(1. - 1. / 64., 1.),
    ];
    assert!(EmbeddedLensProfile::from_knots(&distortion, &[], &[]).is_ok());
    assert!(EmbeddedLensProfile::from_knots(&[], &ca, &[]).is_ok());
    assert!(EmbeddedLensProfile::from_knots(&distortion, &ca, &[]).is_err());
}

#[test]
fn mapping_requires_a_finite_offset_inside_the_declared_calibrated_disc() {
    let lens = EmbeddedLensProfile::from_knots(&[1. + 128. / 16384.; 16], &[], &[]).unwrap();
    for radius in [-1., f64::NAN, f64::INFINITY, 1.0001] {
        assert!(lens.inverse_scales(radius, LensCorrections::ALL).is_err());
    }
    for point in [DVec2::new(1., 1.), DVec2::new(f64::NAN, 0.)] {
        assert!(lens.inverse_map(point, LensCorrections::ALL).is_err());
    }
}

#[test]
fn shading_uses_reciprocal_attenuation_at_shifted_knots_not_interpolated_gains() {
    let profile =
        EmbeddedLensProfile::from_knots(&[], &[], &[1., (-0.5f64).exp2(), (-1.5f64).exp2()])
            .unwrap();
    assert!(profile.has_vignetting());
    assert!(!profile.has_distortion() && !profile.has_ca());
    let sqrt2 = std::f64::consts::SQRT_2;
    for (radius, expected) in [
        (0., 1.),
        (0.25, 1.),
        (0.5, 2. / (1. + 1. / sqrt2)),
        (0.75, sqrt2),
        (1., 4. * sqrt2 / 3.),
    ] {
        assert!((profile.vignetting_gain(radius).unwrap() - expected).abs() < 1e-14);
    }
    assert!((profile.maximum_gain() - 2. * sqrt2).abs() < 1e-14);
    assert_eq!(
        profile.inverse_scales(1., LensCorrections::ALL).unwrap(),
        glam::DVec3::ONE
    );
    for radius in [-0.01, 1.01, f64::NAN, f64::INFINITY] {
        assert!(profile.vignetting_gain(radius).is_err());
    }
}

#[test]
fn active_area_centres_and_valid_rectangle_preserve_pitch_without_border_replication() {
    let area = SourceRegion::from([7, 13, 40, 28]);
    let profile = EmbeddedLensProfile::from_knots(&[17. / 16.; 2], &[], &[]).unwrap();
    let geometry = EmbeddedLensGeometry::new(profile, area).unwrap();
    assert_eq!(geometry.size(), [36, 26]);
    assert_eq!(geometry.original_area(), area);
    let center = DVec2::new(26.5, 26.5);
    for [x, y] in [[0, 0], [35, 25], [12, 7], [18, 13]] {
        let base = DVec2::new((9 + x) as f64, (14 + y) as f64);
        let expected = center + (base - center) * (17. / 16.);
        for actual in geometry.sample_positions(x, y).unwrap() {
            assert_eq!(actual, expected);
            assert!(actual.x >= 7. && actual.x <= 46. && actual.y >= 13. && actual.y <= 40.);
        }
    }
    assert!(geometry.sample_positions(36, 0).is_err());
}

#[test]
fn ca_only_moves_red_blue_but_does_not_rescale_the_green_plane() {
    let area = SourceRegion::from([8, 12, 40, 28]);
    let profile =
        EmbeddedLensProfile::from_knots(&[], &[DVec2::new(129. / 128., 63. / 64.); 2], &[])
            .unwrap();
    let geometry = EmbeddedLensGeometry::new(profile, area).unwrap();
    assert_eq!(geometry.size(), [38, 26]);
    for [x, y] in [[0, 0], [37, 25], [12, 7]] {
        let points = geometry.sample_positions(x, y).unwrap();
        let base = DVec2::new((9 + x) as f64, (13 + y) as f64);
        let center = DVec2::new(27.5, 25.5);
        assert_eq!(points[1], base);
        assert_eq!(points[0], center + (base - center) * (129. / 128.));
        assert_eq!(points[2], center + (base - center) * (63. / 64.));
    }
}
