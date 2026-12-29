use super::*;
use crate::processing::Calibration;

fn negative() -> NegativeInput {
    NegativeInput::from(Calibration {
        dmin: DVec3::new(0.8, 0.4, 0.2),
    })
}

#[test]
fn a_photo_without_picture_samples_still_receives_the_roll_baseline() {
    let picture = vec![DVec3::splat(0.05); 512];
    let positives = [vec![], picture.clone(), vec![], picture.clone()];
    let analyze = |frames: &[Vec<DVec3>]| {
        baseline(frames, negative(), None, &|| false)
            .unwrap()
            .unwrap()
    };
    let proposal = analyze(&positives);
    let reference = analyze(&[picture]);
    assert_eq!(proposal.baseline, reference.baseline);
    assert_eq!(proposal.photos.len(), positives.len());
    assert_eq!(proposal.frames[1].exposure_samples, 512);
    for index in [0, 2] {
        assert_eq!(proposal.frames[index].balance_samples, 0);
        assert_eq!(proposal.frames[index].exposure_samples, 0);
    }
    assert!(matches!(
        dense_tails(&[vec![], vec![]], &|| false),
        Err(Error::UnusableSample(_))
    ));
}

#[test]
fn corrected_spans_set_proportional_slopes_without_moving_base_or_characteristic() {
    let spans = DVec3::new(0.8, 1., 1.25);
    let mut input = negative();
    input.characteristic.gamma = 0.93;
    input.characteristic.toe = 1.2;
    let fit = |depth| {
        fit_gamma(&[vec![spans * depth; 1024]], input, &|| false)
            .unwrap()
            .unwrap()
            .negative()
    };
    let result = fit(1.);
    assert_eq!(result.calibration, input.calibration);
    assert_eq!(result.characteristic, input.characteristic);
    // The test spans have unit geometric mean. A common density multiplier
    // must not alter their effect on the relative slopes.
    for fitted in [result, fit(2.)] {
        let slopes = fitted.gamma_balance().offsets().unwrap().exp();
        assert!((slopes - spans).abs().max_element() < 1e-12);
    }
}

#[test]
fn the_roll_plane_constrains_one_component_of_the_marginal_endpoint() {
    use crate::{
        color::{ap1_to_cones, opponent},
        processing::film_basis::{K_DENSITY, K_TO_AP1},
    };

    // Both pictures vary most along grey. The first adds variation along
    // (1,1,-2), the second along (1,-1,0) with a third as much variance.
    // Pooling sites would let the longer second picture reverse that order.
    let picture = |centre: DVec3, colour: DVec3, repeats| {
        let grey = DVec3::splat(0.4);
        [grey, -grey, colour, -colour]
            .into_iter()
            .flat_map(|delta| std::iter::repeat_n(centre + delta, repeats))
            .collect::<Vec<_>>()
    };
    let first = picture(
        DVec3::new(0.8, 0.7, 0.7),
        DVec3::new(0.12, 0.12, -0.24),
        128,
    );
    let second = picture(DVec3::new(1., 0.6, 0.8), DVec3::new(0.12, -0.12, 0.), 1024);
    let fit = fit_gamma(&[first, vec![], second], negative(), &|| false)
        .unwrap()
        .unwrap();
    let ray = fit.negative().gamma_balance().offsets().unwrap().exp();
    assert!((ray.x - ray.y).abs() < 1e-12);

    // Check minimality independently: in relative cone space the change
    // must be perpendicular to the constant-mean tangent of the fitted plane.
    let endpoint = DVec3::new(1.4, 1.1, 1.2);
    let response = ap1_to_cones() * K_TO_AP1 * K_DENSITY;
    let relative = |d: DVec3| (response * (d / endpoint)) / (response * DVec3::ONE);
    let red_green = relative(DVec3::new(1., 1., 0.));
    let blue = relative(DVec3::Z);
    let tangent = (red_green / red_green.element_sum() - blue / blue.element_sum()).normalize();
    let change = relative(ray);
    assert!(tangent.dot(change).abs() < 1e-12);
    let along = fit.wb_axes.x_axis;
    assert!((opponent(along.x, along.y).dot(tangent).abs() - 1.).abs() < 1e-12);
    assert!((fit.wb_axes.transpose() * fit.wb_axes).abs_diff_eq(DMat2::IDENTITY, 1e-12));
}

#[test]
fn a_line_or_an_unusable_plane_preserves_the_endpoint_and_slider_axes() {
    let grey = DVec3::splat(0.25);
    // A ramp has no unique plane. A plane of constant summed density
    // has no positive neutral direction through the origin.
    let constant_sum = (DVec3::new(-0.25, 0., 0.25), DVec3::new(0.25, -0.25, 0.));
    // A positive ray can also exist but require an inadmissible balance:
    // R = 10 B implies Warmth = ln(10) / sqrt(2), beyond the slider.
    let excessive = (DVec3::new(0.25, 0., 0.025), DVec3::Y * 0.25);
    for (first, other) in [(grey, grey), constant_sum, excessive] {
        let picture = [first, -first, other, -other]
            .map(|d| DVec3::ONE + d)
            .repeat(256);
        let endpoint = picture.iter().copied().reduce(DVec3::max).unwrap();
        let fit = fit_gamma(&[picture], negative(), &|| false)
            .unwrap()
            .unwrap();
        assert_eq!(
            fit.negative().gamma_balance(),
            balance_from_spans(endpoint).unwrap().unwrap()
        );
        assert_eq!(fit.wb_axes, DMat2::IDENTITY);
    }
}

#[test]
fn nearly_equal_minor_variances_cannot_choose_between_two_plane_normals() {
    // The barely shorter (1,-1,0) axis would force equal R and G
    // divisors despite the difference in measured endpoints.
    let centre = DVec3::new(1.2, 0.9, 1.);
    let offsets = [
        DVec3::new(0.5, 0.5, 0.),
        DVec3::new(0.125, -0.125, 0.),
        DVec3::Z * f64::from((0.125 * std::f32::consts::SQRT_2).next_up()),
    ];
    let picture = offsets
        .into_iter()
        .flat_map(|d| [centre + d, centre - d])
        .collect::<Vec<_>>()
        .repeat(128);
    let frames = [picture];
    let endpoint = dense_tails(&frames, &|| false).unwrap().unwrap();
    let fit = fit_gamma(&frames, negative(), &|| false).unwrap().unwrap();
    assert_eq!(
        fit.negative().gamma_balance(),
        balance_from_spans(endpoint).unwrap().unwrap()
    );
    assert_eq!(fit.wb_axes, DMat2::IDENTITY);
}

#[test]
fn final_exposure_meters_each_frame_once_under_the_accepted_white_balance() {
    let middle = DVec3::new(0.12, 0.06, 0.03);
    let pictures = [
        vec![middle * 0.25, DVec3::ZERO, DVec3::splat(-0.02)],
        vec![],
        vec![middle],
        vec![middle * 3.; 40],
    ];
    let wb = Balance {
        warmth: 0.42,
        tint: -0.15,
    };
    let proposal = baseline(&pictures, negative(), Some(wb), &|| false)
        .unwrap()
        .unwrap();
    let y = (AP1_TO_XYZ * wb_matrix(wb).unwrap() * middle).y;
    assert!((y * proposal.baseline.exposure.exp2() - 0.18).abs() < 1e-12);
    assert_eq!(
        proposal
            .frames
            .iter()
            .map(|f| f.exposure_samples)
            .collect::<Vec<_>>(),
        [1, 0, 1, 40]
    );
    assert!(proposal.photos.iter().all(|photo| photo.exposure == 0.));
    assert!(
        baseline(&pictures, negative(), Some(wb), &|| true)
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        baseline(&[vec![DVec3::ZERO]], negative(), Some(wb), &|| false),
        Err(Error::UnusableSample(_))
    ));
}

#[test]
fn roll_exposure_is_bounded_even_when_the_median_lies_outside_the_range() {
    let limit = crate::processing::MAX_EXPOSURE;
    for sign in [-1., 1.] {
        let level = 0.18 * (-sign * (limit + 1.)).exp2();
        let picture = vec![DVec3::splat(level); 512];
        let proposal = baseline(&[picture], negative(), None, &|| false)
            .unwrap()
            .unwrap();
        assert_eq!(proposal.frames[0].exposure_samples, 512);
        assert_eq!(proposal.baseline.exposure, sign * limit);
    }
}

#[test]
fn unrepresentable_spans_keep_the_incoming_balance_without_clamping() {
    let densities = [vec![DVec3::new(0.02, 0.2, 2.); 1024]];
    let mut input = negative();
    input.set_gamma_balance(Balance {
        warmth: 0.25,
        tint: 0.05,
    });
    let result = fit_gamma(&densities, input, &|| false).unwrap().unwrap();
    assert_eq!(result.negative(), input);
    assert_eq!(result.wb_axes, DMat2::IDENTITY);
}

#[test]
fn dense_tails_select_independent_quantiles_and_weight_contributing_frames_equally() {
    let n = 1001;
    let source: Vec<_> = (0..n)
        .map(|i| {
            let d = |j| j as f64 / 1000.;
            DVec3::new(d(i), d(1000 - i), d((i + 500) % n))
        })
        .collect();
    let dense = dense_tails(std::slice::from_ref(&source), &|| false)
        .unwrap()
        .unwrap();
    assert!((dense - DVec3::splat(0.995)).abs().max_element() < 1e-12);
    assert!(!source.iter().any(|v| v.min_element() > 0.9));

    let repeated: Vec<_> = source.iter().flat_map(|&p| [p; 4]).collect();
    let fit = |picture| {
        let frames = [picture, vec![], vec![DVec3::ZERO; n]];
        dense_tails(&frames, &|| false).unwrap().unwrap()
    };
    let two_frames = fit(source);
    // With 2002 samples, 10.005 samples lie above the interpolated upper tail.
    assert!((two_frames - DVec3::splat(0.989995)).abs().max_element() < 1e-12);
    assert_eq!(two_frames, fit(repeated));
}

#[test]
fn isolated_extremes_cannot_set_the_tail_and_retirement_keeps_no_partial_fit() {
    let mut picture = vec![DVec3::ONE; 1024];
    picture[0] = DVec3::splat(38.);
    let densities = [picture];
    assert_eq!(
        dense_tails(&densities, &|| false).unwrap().unwrap(),
        DVec3::ONE
    );
    assert!(
        fit_gamma(&densities, negative(), &|| true)
            .unwrap()
            .is_none()
    );
}

#[test]
fn balance_rejects_nonfinite_nonpositive_or_indistinct_spans() {
    for span in [f64::NAN, f64::INFINITY, 0., -0.3, 1e-7] {
        assert!(matches!(
            balance_from_spans(DVec3::new(0.2, span, 0.25)),
            Err(Error::InvalidCalibration { channel: 1, .. })
        ));
    }
}
