use super::super::super::tests::fixture;
use super::super::tests::{geometry, template};
use super::*;

#[test]
fn directional_contrast_measures_the_picture_to_base_step_only_with_visible_exterior() {
    // The fixture supplies 6000 inside the picture and 20000 on clear film.
    let expected = (20000_f64 / 6000.).log2();
    for left in [8., 0.] {
        let bounds = [left, 56., 6., 42.];
        let (capture, _, scene) = fixture([64, 48], bounds, None, true);
        let frame = geometry(capture.size, bounds);
        let roles = scene.roles(&capture);
        for (side, exterior) in template(capture.size, bounds)
            .exterior
            .into_iter()
            .enumerate()
        {
            let evidence = measure(&capture, &roles, &frame, side, exterior);
            let stations = &evidence.directional.as_ref().unwrap().stations;
            if side == 0 && left == 0. {
                assert!(!evidence.measured());
                assert!(stations.is_empty());
            } else {
                assert!(evidence.measured());
                assert!(!stations.is_empty());
                assert!(
                    stations
                        .iter()
                        .all(|s| (s.contrast - expected).abs() < 1e-12)
                );
            }
        }
    }
}

#[test]
fn log_resolution_bounds_the_float_rounding_interval_including_subnormal_and_hdr_light() {
    for value in [
        f32::from_bits(1),
        f32::MIN_POSITIVE,
        0.5,
        1.,
        65535.,
        131070.,
        f32::MAX,
    ] {
        let bound = log_resolution([value; 3]);
        assert!(bound.is_finite() && bound > 0.);
        let v = f64::from(value);
        let lower = f64::from(value.next_down());
        let upper = if value.next_up().is_finite() {
            f64::from(value.next_up())
        } else {
            v + (v - lower)
        };
        for midpoint in [(v + lower) * 0.5, (v + upper) * 0.5] {
            // The oracle uses logarithms, independently of the production rational bound.
            let error = (midpoint.log2() - v.log2()).abs();
            let rounding = 8. * f64::EPSILON * v.log2().abs().max(1.);
            assert!(error <= bound + rounding, "{value}: {error} > {bound}");
        }
    }
}
