use super::super::tests::fixture;
use super::tests::{geometry, template};
use super::*;

use super::color_tests::fitted_coloured_roll;

#[test]
fn flat_noise_controls_have_finite_signed_responses_without_inventing_zero_signal() {
    for (signal, expected) in [(-0.5, -4.), (0., 0.), (0.5, 4.)] {
        assert_eq!(directional::standardized_response(signal, 0.), expected);
    }
    assert_eq!(directional::standardized_response(1., 2.), 0.5);
}

fn surface(width: f64, dim: bool) -> (Capture, Scene) {
    let (mut capture, _, scene) = fixture([128, 96], [16., 112., 12., 84.], None, true);
    let mut seed = 71u64;
    for y in 0..96 {
        for x in 0..128 {
            let inside = (x as f64 + 0.5 - 16.)
                .min(112. - (x as f64 + 0.5))
                .min(y as f64 + 0.5 - 12.)
                .min(84. - (y as f64 + 0.5));
            let alpha = if width == 0. {
                f64::from(inside >= 0.)
            } else {
                (inside / width + 0.5).clamp(0., 1.)
            };
            let band = ((y as f64 - 12.).max(0.) / 72. * 8.).floor() as usize;
            let transmission = match band % 8 {
                1 | 4 | 7 => 1.,
                0 => 0.7,
                2 => 0.4,
                3 => 0.85,
                5 => 0.3,
                _ => 0.6,
            };
            let base = if dim { 16000. } else { 20000. };
            let rgb = std::array::from_fn(|_| {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                let noise = ((seed >> 32) as f64 / u32::MAX as f64 - 0.5) * 40.;
                (base * (1. - alpha * (1. - transmission)) + noise).round() as f32
            });
            capture.rgb[y * 128 + x] = rgb;
        }
    }
    (capture, scene)
}

#[test]
fn heterogeneous_density_and_quiet_sections_support_a_common_blurred_boundary() {
    for width in [0., 2., 4.] {
        let (capture, scene) = surface(width, false);
        let frame = geometry(capture.size, [16., 112., 12., 84.]);
        let side = directional::measure(
            &capture,
            &scene.roles(&capture),
            &frame,
            1,
            template(capture.size, [16., 112., 12., 84.]).exterior[1],
        );
        assert!(side.measured(), "blur width{width}");
        assert!(!side.contradiction);
    }
}

#[test]
fn dim_compatible_rebate_is_not_relabelled_photo_only_from_absolute_colour() {
    let (capture, scene) = surface(2., true);
    let frame = geometry(capture.size, [16., 112., 12., 84.]);
    let exterior = template(capture.size, [16., 112., 12., 84.]).exterior[1];
    assert!(
        perimeter::measure(&capture, &scene.roles(&capture), &frame, 1, exterior).contradiction
    );
    let side = directional::measure(&capture, &scene.roles(&capture), &frame, 1, exterior);
    assert!(side.measured());
    assert!(!side.contradiction);
}

#[test]
fn one_extreme_short_segment_cannot_outvote_photo_continuing_along_the_side() {
    let (mut capture, _, scene) = fixture([128, 96], [16., 112., 12., 84.], None, false);
    for y in 12..20 {
        for x in 96..112 {
            capture.rgb[y * 128 + x] = [20000.; 3];
        }
    }
    let frame = geometry(capture.size, [16., 96., 12., 84.]);
    let side = directional::measure(
        &capture,
        &scene.roles(&capture),
        &frame,
        1,
        template(capture.size, [16., 112., 12., 84.]).exterior[1],
    );
    assert!(!side.measured());
    assert!(side.contradiction);
}

#[test]
fn interleaved_photographic_continuation_cannot_hide_between_supporting_bins() {
    for phase in 0..9 {
        let (mut capture, _, scene) = fixture([128, 96], [16., 112., 12., 84.], None, false);
        for y in 12..84 {
            if ((y - 12 + phase) / 9) % 2 == 0 {
                for x in 96..112 {
                    capture.rgb[y * 128 + x] = [20000.; 3];
                }
            }
        }
        let frame = geometry(capture.size, [16., 96., 12., 84.]);
        let side = directional::measure(
            &capture,
            &scene.roles(&capture),
            &frame,
            1,
            template(capture.size, [16., 112., 12., 84.]).exterior[1],
        );
        assert!(side.contradiction, "phase {phase}");
        assert!(!side.measured(), "phase {phase}");
    }
}

#[test]
fn a_coherent_signed_scene_edge_does_not_erase_structured_photographic_exterior() {
    let (mut capture, _, scene) = fixture([128, 96], [16., 112., 12., 84.], None, false);
    for y in 12..84 {
        for x in 16..112 {
            let texture = match (y / 4) % 4 {
                0 => 0.65,
                1 => 1.2,
                2 => 0.8,
                _ => 1.4,
            };
            capture.rgb[y * 128 + x] = [if x < 96 {
                (4000. * texture) as f32
            } else {
                (8000. * texture) as f32
            }; 3];
        }
    }
    let frame = geometry(capture.size, [16., 96., 12., 84.]);
    let side = directional::measure(
        &capture,
        &scene.roles(&capture),
        &frame,
        1,
        template(capture.size, [16., 112., 12., 84.]).exterior[1],
    );
    assert!(!side.measured());
    assert!(side.contradiction);
    let report = side.directional.unwrap();
    assert!(report.structure_bins.iter().sum::<usize>() > 0);
    assert!(
        report.objective < 0.,
        "structured continuation should lower the crop score"
    );
}

#[test]
fn a_smooth_illumination_ramp_is_not_a_localized_frame_edge() {
    let (mut capture, _, scene) = fixture([128, 96], [16., 112., 12., 84.], None, false);
    for y in 0..96 {
        for x in 0..128 {
            capture.rgb[y * 128 + x] =
                [(20000. * (0.002 * x as f64 + 0.001 * y as f64 - 1.).exp2()).round() as f32; 3];
        }
    }
    let frame = geometry(capture.size, [16., 112., 12., 84.]);
    let side = directional::measure(
        &capture,
        &scene.roles(&capture),
        &frame,
        1,
        template(capture.size, [16., 112., 12., 84.]).exterior[1],
    );
    assert!(!side.measured());
}

#[test]
fn a_smooth_ramp_with_heterogeneous_unavailable_controls_is_not_a_boundary() {
    let (mut capture, _, scene) = fixture([128, 96], [16., 112., 12., 84.], None, false);
    for y in 0..96 {
        for x in 0..128 {
            capture.rgb[y * 128 + x] = [(18000.
                * (0.002 * (x as f64 - 112.) + 0.001 * (y as f64 - 48.)).exp2())
            .round() as f32; 3];
        }
    }
    let mut roles = scene.roles(&capture);
    for y in 0..96 {
        if (y / 9) % 4 == 0 {
            roles[y * 128 + 107] = Role::Unknown;
        } else if (y / 9) % 4 == 1 {
            roles[y * 128 + 116] = Role::Unknown;
        }
    }
    let side = directional::measure(
        &capture,
        &roles,
        &geometry(capture.size, [16., 112., 12., 84.]),
        1,
        template(capture.size, [16., 112., 12., 84.]).exterior[1],
    );
    assert!(!side.measured());
}

#[test]
fn fractional_one_dimensional_smooth_ramps_do_not_become_directional_edges() {
    for base in [0.5, 20000., 131070.] {
        let (mut captures, scene, prior) = fitted_coloured_roll([base; 3]);
        let capture = &mut captures[3];
        for phase in [0., 0.25, 0.5, 0.75] {
            for slope in [-0.002, 0.002] {
                for logarithmic in [false, true] {
                    for y in 0..48 {
                        for x in 0..64 {
                            let position = x as f64 + 0.5 - 56. - phase;
                            let transmission = if logarithmic {
                                (slope * position).exp2()
                            } else {
                                1. + slope * position
                            };
                            capture.rgb[y * 64 + x] = [(base as f64 * transmission) as f32; 3];
                        }
                    }
                    let frame = geometry(capture.size, [8., 56. + phase, 6., 42.]);
                    let side = directional::measure(
                        capture,
                        &scene.roles(capture),
                        &frame,
                        1,
                        prior.exterior[1],
                    );
                    let report = side.directional.as_ref().unwrap();
                    assert!(
                        report.stations.len() >= 12,
                        "control must have available profiles"
                    );
                    assert!(
                        !side.measured(),
                        "base={base}, phase={phase}, slope={slope}, log={logarithmic}: false edge"
                    );
                    assert!(
                        !side.contradiction,
                        "base={base}, phase={phase}, slope={slope}, log={logarithmic}: false contradiction"
                    );
                }
            }
        }
    }
}

#[test]
fn fractional_one_dimensional_localized_steps_remain_measurable() {
    for base in [0.5, 20000., 131070.] {
        let (mut captures, scene, prior) = fitted_coloured_roll([base; 3]);
        let capture = &mut captures[3];
        for y in 0..48 {
            for x in 0..64 {
                capture.rgb[y * 64 + x] = [if x < 56 { base * 0.4 } else { base }; 3];
            }
        }
        let side = directional::measure(
            capture,
            &scene.roles(capture),
            &geometry(capture.size, [8., 56., 6., 42.]),
            1,
            prior.exterior[1],
        );
        let report = side.directional.as_ref().unwrap();
        assert!(side.measured(), "base={base}: localized step was lost");
        assert!(!side.contradiction);
        assert!(
            report
                .stations
                .iter()
                .all(|s| s.noise == 0. && s.tangent == 0.)
        );
        assert!(report.aggregate_z.is_finite());
    }
}

#[test]
fn a_negative_illumination_ramp_is_uncertain_not_a_reversed_transition() {
    let (mut capture, _, scene) = fixture([128, 96], [16., 112., 12., 84.], None, false);
    for y in 0..96 {
        for x in 0..128 {
            capture.rgb[y * 128 + x] =
                [(20000. * (-0.002 * x as f64 + 0.001 * y as f64 - 1.).exp2()).round() as f32; 3];
        }
    }
    let frame = geometry(capture.size, [16., 112., 12., 84.]);
    let side = directional::measure(
        &capture,
        &scene.roles(&capture),
        &frame,
        1,
        template(capture.size, [16., 112., 12., 84.]).exterior[1],
    );
    assert!(!side.measured());
    assert!(!side.contradiction);
}

#[test]
fn point_raster_phase_does_not_turn_smooth_illumination_into_exterior_texture() {
    for height in [72., 80., 100.] {
        for angle in [-4., 0., 4.] {
            for slope in [-0.002, 0.002] {
                let (mut capture, _, scene) =
                    fixture([128, 128], [16., 112., 12., 12. + height], None, false);
                for y in 0..128 {
                    for x in 0..128 {
                        capture.rgb[y * 128 + x] = [(20000.
                            * (slope * x as f64 + 0.001 * y as f64 - 1.).exp2())
                        .round() as f32; 3];
                    }
                }
                let mut frame = geometry(capture.size, [16., 112., 12., 12. + height]);
                frame.angle = angle;
                let side = directional::measure(
                    &capture,
                    &scene.roles(&capture),
                    &frame,
                    1,
                    template(capture.size, [16., 112., 12., 12. + height]).exterior[1],
                );
                assert!(
                    !side.measured(),
                    "height {height} angle {angle} slope {slope}"
                );
                assert!(
                    !side.contradiction,
                    "height {height} angle {angle} slope {slope}"
                );
            }
        }
    }
}

#[test]
fn a_localized_reversed_transition_remains_contradictory() {
    let (mut capture, _, scene) = fixture([128, 96], [16., 112., 12., 84.], None, false);
    for y in 0..96 {
        for x in 0..128 {
            capture.rgb[y * 128 + x] = [if x < 112 { 20000. } else { 8000. }; 3];
        }
    }
    let frame = geometry(capture.size, [16., 112., 12., 84.]);
    let side = directional::measure(
        &capture,
        &scene.roles(&capture),
        &frame,
        1,
        template(capture.size, [16., 112., 12., 84.]).exterior[1],
    );
    assert!(side.contradiction);
    assert!(!side.measured());
}

#[test]
fn a_positive_but_mislocalized_transition_is_uncertain_not_a_reversed_edge() {
    let (mut capture, scene) = surface(8., false);
    for y in 0..96 {
        for x in 0..128 {
            let coverage = 1. / (1. + ((x as f64 + 0.5 - 112.) / 0.75).exp());
            capture.rgb[y * 128 + x] = [(20000. * (1. - 0.6 * coverage)).round() as f32; 3];
        }
    }
    let frame = geometry(capture.size, [16., 115., 12., 84.]);
    let side = directional::measure(
        &capture,
        &scene.roles(&capture),
        &frame,
        1,
        template(capture.size, [16., 112., 12., 84.]).exterior[1],
    );
    assert!(!side.contradiction);
    assert!(!side.measured());
}

#[test]
fn texture_beyond_an_observed_base_separator_is_not_target_picture_continuation() {
    let (mut capture, _, mut scene) = fixture([128, 96], [16., 112., 12., 84.], None, false);
    for y in 0..96 {
        capture.rgb[y * 128 + 114] = [6000.; 3];
        capture.rgb[y * 128 + 115] = [20000.; 3];
        capture.rgb[y * 128 + 116] = [if (y / 4) % 2 == 0 { 3000. } else { 11000. }; 3];
        for x in 117..128 {
            capture.rgb[y * 128 + x] = [100.; 3];
            scene.holder[y * 128 + x] = true;
        }
    }
    let frame = geometry(capture.size, [16., 112., 12., 84.]);
    let side = directional::measure(
        &capture,
        &scene.roles(&capture),
        &frame,
        1,
        template(capture.size, [16., 112., 12., 84.]).exterior[1],
    );
    assert!(!side.contradiction);
    assert!(side.measured());
}
