use antitone::grade::{GradeSettings, GradingSnapshot};
use antitone::{
    Error,
    adjustment_layers::{AdjustmentLayer, AdjustmentLayerCoverage, weighted_settings},
    color::{AP1_TO_XYZ, BRADFORD, Balance, wb_matrix},
    crop::Crop,
    geometry::{Composition, Orientation, QuarterTurns, SourcePoint, SourceRaster, SourceRegion},
    photographic::Grade,
    processing::{Calibration, FilmBaseline, InvertedPixel},
};
use glam::{DMat3, DVec3};

#[path = "../../../tests/support/photographic_reference.rs"]
mod reference;

fn near(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() <= 2e-12 + 2e-11 * expected.abs(),
        "{actual} != {expected}"
    );
}

fn near_rgb(actual: DVec3, expected: DVec3) {
    for c in 0..3 {
        near(actual[c], expected[c]);
    }
}

fn linear() -> AdjustmentLayerCoverage {
    AdjustmentLayerCoverage::Linear {
        start: SourcePoint([10., 20.]),
        end: SourcePoint([18., 20.]),
    }
}

fn adjustment(photo: GradeSettings) -> AdjustmentLayer {
    AdjustmentLayer {
        mask: linear(),
        grade: photo,
        enabled: true,
        invert: false,
        strength: 1.,
    }
}

fn pixel(rgb: DVec3) -> InvertedPixel {
    InvertedPixel { rgb }
}

fn inputs() -> Vec<DVec3> {
    let mut values = vec![DVec3::new(4., -0.4, 0.02)];
    for value in [-1., -1e-12, 0., 1e-12, 0.0078125, 0.18, 1., 16., 1e10] {
        values.push(DVec3::splat(value));
        values.push(DVec3::new(value + 0.02, value - 0.01, value));
    }
    let weights = AP1_TO_XYZ.row(1);
    values.push(DVec3::new(0.25, -weights.x / weights.y * 0.25, 0.));
    values
}

#[test]
fn linear_boundaries_midpoint_direction_and_perpendicular_coverage() {
    let mask = linear();
    for (x, expected) in [
        (-100., 0.),
        (10., 0.),
        (12., 0.15625),
        (14., 0.5),
        (16., 0.84375),
        (18., 1.),
        (100., 1.),
    ] {
        for y in [-30., 20., 900.] {
            assert_eq!(mask.coverage(SourcePoint([x, y])).unwrap(), expected);
        }
    }
    let reversed = AdjustmentLayerCoverage::Linear {
        start: SourcePoint([18., 20.]),
        end: SourcePoint([10., 20.]),
    };
    for x in [0., 10., 12., 14., 16., 18., 30.] {
        near(
            reversed.coverage(SourcePoint([x, 31.])).unwrap(),
            1. - mask.coverage(SourcePoint([x, 31.])).unwrap(),
        );
    }
    let diagonal = AdjustmentLayerCoverage::Linear {
        start: SourcePoint([-10., -20.]),
        end: SourcePoint([10., 20.]),
    };
    near(diagonal.coverage(SourcePoint([0., 0.])).unwrap(), 0.5);
    near(diagonal.coverage(SourcePoint([20., -10.])).unwrap(), 0.5);
}

#[test]
fn linear_coverage_is_bounded_and_monotonic_near_endpoints() {
    let mask = AdjustmentLayerCoverage::Linear {
        start: SourcePoint([0., 0.]),
        end: SourcePoint([1., 0.]),
    };
    let mut last = 0.;
    for x in (0..=10000).map(|i| i as f64 / 10000.) {
        let value = mask.coverage(SourcePoint([x, 0.])).unwrap();
        assert!((0. ..=1.).contains(&value));
        assert!(value >= last);
        last = value;
    }
    for x in [f64::EPSILON, 1e-12, 1. - 1e-12, 1. - f64::EPSILON] {
        let value = mask.coverage(SourcePoint([x, 0.])).unwrap();
        assert!((0. ..=1.).contains(&value));
        near(value, x * x * (3. - 2. * x));
    }
}

#[test]
fn radial_inner_outer_boundaries_and_feather_extremes() {
    for feather in [0., 0.25, 0.5, 1.] {
        let mask = AdjustmentLayerCoverage::Radial {
            center: SourcePoint([10., 20.]),
            radii: [8., 4.],
            angle: 0.,
            feather,
        };
        assert_eq!(mask.coverage(SourcePoint([10., 20.])).unwrap(), 1.);
        assert_eq!(mask.coverage(SourcePoint([18., 20.])).unwrap(), 0.);
        assert_eq!(mask.coverage(SourcePoint([10., 24.])).unwrap(), 0.);
        assert_eq!(mask.coverage(SourcePoint([-100., 20.])).unwrap(), 0.);
        if feather == 0. {
            assert_eq!(mask.coverage(SourcePoint([17.999, 20.])).unwrap(), 1.);
        } else {
            for (fraction, expected) in [(0., 1.), (0.25, 0.84375), (0.5, 0.5), (1., 0.)] {
                let radius = 1. - feather + fraction * feather;
                near(
                    mask.coverage(SourcePoint([10. + 8. * radius, 20.]))
                        .unwrap(),
                    expected,
                );
                near(
                    mask.coverage(SourcePoint([10., 20. - 4. * radius]))
                        .unwrap(),
                    expected,
                );
            }
        }
    }
}

#[test]
fn radial_rotation_retains_native_axis_lengths() {
    for angle in [0., 0.37, std::f64::consts::FRAC_PI_2, -1.1] {
        let mask = AdjustmentLayerCoverage::Radial {
            center: SourcePoint([110., 220.]),
            radii: [8., 2.],
            angle,
            feather: 1.,
        };
        let (sin, cos) = angle.sin_cos();
        for (x, y) in [(4., 0.), (0., 1.), (-4., 0.), (0., -1.)] {
            near(
                mask.coverage(SourcePoint([
                    110. + cos * x - sin * y,
                    220. + sin * x + cos * y,
                ]))
                .unwrap(),
                0.5,
            );
        }
        near(
            mask.coverage(SourcePoint([110. - sin * 3., 220. + cos * 3.]))
                .unwrap(),
            0.,
        );
    }
}

#[test]
fn weighted_controls_retain_auxiliary_values_and_exact_endpoints() {
    let photo = GradeSettings {
        exposure: 2.,
        wb: Balance {
            warmth: 0.8,
            tint: -0.4,
        },
        dynamic_range: antitone::grade::DynamicRange {
            shadows: 0.75,
            highlights: -0.375,
        },
        contrast: antitone::grade::ContrastSettings {
            amount: 1.6,
            pivot: 0.11,
            toe: 0.8,
            shoulder: -0.25,
            preserve_colour: 0.7,
        },
        saturation: antitone::grade::SaturationSettings {
            amount: 0.,
            vibrance: 0.3,
        },
    };
    assert_eq!(weighted_settings(photo, 1.).unwrap(), photo);
    let half = weighted_settings(photo, 0.5).unwrap();
    assert_eq!(half.exposure, 1.);
    assert_eq!(
        half.wb,
        Balance {
            warmth: 0.4,
            tint: -0.2
        }
    );
    assert_eq!(half.dynamic_range.shadows, 0.375);
    assert_eq!(half.dynamic_range.highlights, -0.1875);
    assert_eq!(half.contrast.amount, 1.3);
    assert_eq!(half.contrast.toe, 0.4);
    assert_eq!(half.contrast.shoulder, -0.125);
    assert_eq!(half.saturation.amount, 0.5);
    assert_eq!(half.contrast.pivot, photo.contrast.pivot);
    assert_eq!(
        half.contrast.preserve_colour,
        photo.contrast.preserve_colour
    );
    assert_eq!(half.saturation.vibrance, 0.5 * photo.saturation.vibrance);
    assert_eq!(
        weighted_settings(photo, 0.).unwrap(),
        GradeSettings {
            contrast: antitone::grade::ContrastSettings {
                pivot: photo.contrast.pivot,
                preserve_colour: photo.contrast.preserve_colour,
                ..Default::default()
            },
            ..GradeSettings::default()
        }
    );
    for contrast in [0.4, 2.] {
        let photo = GradeSettings {
            contrast: antitone::grade::ContrastSettings {
                amount: contrast,
                ..photo.contrast
            },
            ..photo
        };
        assert_eq!(weighted_settings(photo, 1.).unwrap(), photo);
        for w in [0., 1e-12, 0.25, 0.5, 0.75, 1. - f64::EPSILON, 1.] {
            weighted_settings(photo, w).unwrap().validate().unwrap();
        }
    }
}

#[test]
fn exposure_feather_scales_ev_not_pixel_output() {
    let grade = GradingSnapshot::new(vec![adjustment(GradeSettings {
        exposure: 1.,
        ..GradeSettings::default()
    })])
    .unwrap();
    let input = pixel(DVec3::new(4., -0.5, 0.));
    let output = grade.apply(input, SourcePoint([14., 20.])).unwrap();
    near_rgb(output.rgb, input.rgb * 2_f64.sqrt());
    assert!((output.rgb.x - input.rgb.x * 1.5).abs() > 0.1);
}

#[test]
fn invert_precedes_strength_for_linear_and_radial_masks() {
    for mask in [
        linear(),
        AdjustmentLayerCoverage::Radial {
            center: SourcePoint([10., 20.]),
            radii: [8., 4.],
            angle: 0.,
            feather: 1.,
        },
    ] {
        for invert in [false, true] {
            let grade = GradingSnapshot::new(vec![AdjustmentLayer {
                mask,
                invert,
                strength: 0.25,
                ..adjustment(GradeSettings {
                    exposure: 2.,
                    ..GradeSettings::default()
                })
            }])
            .unwrap();
            for point in [
                SourcePoint([10., 20.]),
                SourcePoint([12., 20.]),
                SourcePoint([18., 20.]),
            ] {
                let coverage = mask.coverage(point).unwrap();
                let w = if invert { 1. - coverage } else { coverage } * 0.25;
                let input = pixel(DVec3::new(-0.1, 0.2, 4.));
                near_rgb(
                    grade.apply(input, point).unwrap().rgb,
                    input.rgb * (2. * w).exp2(),
                );
            }
        }
    }
}

#[test]
fn empty_disabled_zero_strength_zero_coverage_and_identity_stages_bypass_exactly() {
    let active = adjustment(GradeSettings {
        exposure: 2.,
        ..GradeSettings::default()
    });
    let identity = adjustment(GradeSettings {
        contrast: antitone::grade::ContrastSettings {
            pivot: 1.,
            preserve_colour: 1.,
            ..Default::default()
        },
        ..GradeSettings::default()
    });
    let point = SourcePoint([14., 20.]);
    for records in [
        vec![],
        vec![identity],
        vec![AdjustmentLayer {
            enabled: false,
            ..active
        }],
        vec![AdjustmentLayer {
            strength: 0.,
            ..active
        }],
    ] {
        let grade = GradingSnapshot::new(records).unwrap();
        for rgb in inputs().into_iter().chain([DVec3::new(-0., 0., -0.)]) {
            let input = pixel(rgb);
            let out = grade.apply(input, point).unwrap();
            assert_eq!(out, input);
            assert_eq!(
                out.rgb.to_array().map(f64::to_bits),
                input.rgb.to_array().map(f64::to_bits)
            );
        }
    }
    let grade = GradingSnapshot::new(vec![active]).unwrap();
    let input = pixel(DVec3::new(-0., 0., -0.));
    let out = grade.apply(input, SourcePoint([0., 20.])).unwrap();
    assert_eq!(
        out.rgb.to_array().map(f64::to_bits),
        input.rgb.to_array().map(f64::to_bits)
    );
}

#[test]
fn full_weight_matches_existing_photographic_operators() {
    let photo = GradeSettings {
        exposure: 1.25,
        wb: Balance {
            warmth: 0.2,
            tint: -0.1,
        },
        dynamic_range: Default::default(),
        contrast: antitone::grade::ContrastSettings {
            amount: 0.4,
            pivot: 0.11,
            preserve_colour: 0.7,
            ..Default::default()
        },
        saturation: antitone::grade::SaturationSettings {
            amount: 1.3,
            vibrance: 0.6,
        },
    };
    let grade = GradingSnapshot::new(vec![adjustment(photo)]).unwrap();
    let matrix = wb_matrix(photo.wb).unwrap() * photo.exposure.exp2();
    for rgb in inputs() {
        let output = grade.apply(pixel(rgb), SourcePoint([18., 20.])).unwrap();
        assert_eq!(
            output.rgb,
            Grade::new(photo).unwrap().apply(matrix * rgb).unwrap()
        );
    }
}

#[test]
fn fractional_signed_hdr_stages_match_independent_control_space_reference() {
    let cones = BRADFORD * AP1_TO_XYZ;
    for contrast in [0.4, 1., 1.6] {
        for saturation in [0., 1., 2.] {
            for blend in [0., 0.5, 1.] {
                let photo = GradeSettings {
                    exposure: -1.5,
                    wb: Balance {
                        warmth: 0.6,
                        tint: -0.2,
                    },
                    dynamic_range: Default::default(),
                    contrast: antitone::grade::ContrastSettings {
                        amount: contrast,
                        pivot: 0.11,
                        preserve_colour: blend,
                        ..Default::default()
                    },
                    saturation: antitone::grade::SaturationSettings {
                        amount: saturation,
                        vibrance: blend,
                    },
                };
                let grade = GradingSnapshot::new(vec![adjustment(photo)]).unwrap();
                for (x, w) in [
                    (10., 0.),
                    (12., 0.15625),
                    (14., 0.5),
                    (16., 0.84375),
                    (18., 1.),
                ] {
                    let warmth = w * 0.6 / 2_f64.sqrt();
                    let tint = w * -0.2 / 6_f64.sqrt();
                    let gains = DVec3::new(warmth + tint, -2. * tint, -warmth + tint).exp();
                    for rgb in inputs() {
                        let wb = cones.inverse() * (gains * (cones * rgb));
                        let balanced = wb * (-1.5_f64 * w).exp2();
                        let a = 1. + w * (contrast - 1.);
                        let contrasted = reference::contrast_mix(balanced, a, 0.11, blend).unwrap();
                        let s = 1. + w * (saturation - 1.);
                        let expected =
                            reference::saturation(contrasted, s, w * photo.saturation.vibrance)
                                .unwrap();
                        let output = grade.apply(pixel(rgb), SourcePoint([x, 20.])).unwrap();
                        near_rgb(output.rgb, expected);
                    }
                }
            }
        }
    }
}

#[test]
fn consecutive_local_exposures_add_weighted_ev() {
    let first = adjustment(GradeSettings {
        exposure: 2.,
        ..GradeSettings::default()
    });
    let second = AdjustmentLayer {
        invert: true,
        strength: 0.5,
        ..adjustment(GradeSettings {
            exposure: -1.,
            ..GradeSettings::default()
        })
    };
    let grade = GradingSnapshot::new(vec![first, second]).unwrap();
    for (x, coverage) in [
        (10., 0.),
        (12., 0.15625),
        (14., 0.5),
        (16., 0.84375),
        (18., 1.),
    ] {
        let ev: f64 = 2. * coverage - (1. - coverage) * 0.5;
        let input = pixel(DVec3::new(-0.2, 0.3, 16.));
        near_rgb(
            grade.apply(input, SourcePoint([x, 20.])).unwrap().rgb,
            input.rgb * ev.exp2(),
        );
    }
}

#[test]
fn exposure_and_contrast_stages_obey_list_order() {
    let exposure = adjustment(GradeSettings {
        exposure: 1.,
        ..GradeSettings::default()
    });
    let contrast = adjustment(GradeSettings {
        contrast: antitone::grade::ContrastSettings {
            amount: 1.4,
            ..Default::default()
        },
        ..GradeSettings::default()
    });
    let before = GradingSnapshot::new(vec![exposure, contrast]).unwrap();
    let after = GradingSnapshot::new(vec![contrast, exposure]).unwrap();
    let rgb = DVec3::new(0.02, 0.1, 0.4);
    let point = SourcePoint([18., 20.]);
    let a = before.apply(pixel(rgb), point).unwrap().rgb;
    let b = after.apply(pixel(rgb), point).unwrap().rgb;
    near_rgb(a, reference::contrast_mix(rgb * 2., 1.4, 0.18, 0.).unwrap());
    near_rgb(b, reference::contrast_mix(rgb, 1.4, 0.18, 0.).unwrap() * 2.);
    assert!((a - b).abs().max_element() > 1e-3);
}

#[test]
fn locals_follow_unchanged_global_pipeline_and_preserve_floor_flags() {
    let calibration = Calibration {
        dmin: DVec3::splat(0.2),
    };
    let photo = GradeSettings {
        exposure: 1.,
        contrast: antitone::grade::ContrastSettings {
            amount: 1.3,
            ..Default::default()
        },
        ..GradeSettings::default()
    };
    let pipeline = antitone::grade::GradingSnapshot::new(vec![
        antitone::adjustment_layers::AdjustmentLayer::global(photo),
    ])
    .and_then(|layers| {
        antitone::adjustment_layers::AdjustmentLayerPipeline::new(
            input_for(calibration),
            FilmBaseline::default(),
            layers,
            DMat3::IDENTITY,
        )
    })
    .unwrap();
    let empty = GradingSnapshot::new(vec![]).unwrap();
    let exposure = GradingSnapshot::new(vec![adjustment(GradeSettings {
        exposure: 1.,
        ..GradeSettings::default()
    })])
    .unwrap();
    let point = SourcePoint([18., 20.]);
    for scan in [DVec3::new(0., 0.05, 0.03), DVec3::new(0.3, 0.1, 0.05)] {
        let global = pipeline.apply(scan, [0, 0]).unwrap();
        assert_eq!(empty.apply(global, point).unwrap(), global);
        let local = exposure.apply(global, point).unwrap();
        near_rgb(local.rgb, global.rgb * 2.);
    }
}

#[test]
fn mask_sampling_uses_full_source_pixel_centres_for_proxies_and_tiles() {
    let region = SourceRegion {
        x: 101,
        y: 203,
        width: 40,
        height: 20,
    };
    let mask = AdjustmentLayerCoverage::Linear {
        start: SourcePoint([101.5, 203.5]),
        end: SourcePoint([141.5, 203.5]),
    };
    let tile = SourceRaster::new(
        SourceRegion {
            x: 109,
            y: 206,
            width: 8,
            height: 5,
        },
        [8, 5],
    )
    .unwrap();
    let proxy = SourceRaster::new(region, [7, 3]).unwrap();
    for (raster, size) in [(proxy, [7, 3]), (tile, [8, 5])] {
        for y in 0..size[1] {
            for x in 0..size[0] {
                let sample = raster.source_pixel([x, y]).unwrap();
                let point = SourcePoint(sample.map(|v| f64::from(v) + 0.5));
                let t = (f64::from(sample[0]) - 101.) / 40.;
                near(mask.coverage(point).unwrap(), t * t * (3. - 2. * t));
            }
        }
    }
}

#[test]
fn composition_coordinate_roundtrips_preserve_source_mask_coverage() {
    let area = SourceRegion {
        x: 100,
        y: 200,
        width: 80,
        height: 60,
    };
    let masks = [
        AdjustmentLayerCoverage::Linear {
            start: SourcePoint([90., 220.]),
            end: SourcePoint([170., 260.]),
        },
        AdjustmentLayerCoverage::Radial {
            center: SourcePoint([140., 230.]),
            radii: [30., 15.],
            angle: 0.3,
            feather: 0.8,
        },
    ];
    for turns in [
        QuarterTurns::Zero,
        QuarterTurns::One,
        QuarterTurns::Two,
        QuarterTurns::Three,
    ] {
        for horizontal in [false, true] {
            for angle in [0., 0.17] {
                let composition = Composition::with_crop(
                    area,
                    Orientation {
                        turns,
                        flip_horizontal: horizontal,
                        flip_vertical: false,
                    },
                    Orientation {
                        turns: QuarterTurns::One,
                        flip_horizontal: false,
                        flip_vertical: true,
                    },
                    Some(Crop {
                        center: [140., 230.],
                        size: [40, 20],
                        angle,
                    }),
                )
                .unwrap();
                for source in [SourcePoint([130.5, 225.5]), SourcePoint([145.5, 235.5])] {
                    let frame = composition.source_to_frame(source);
                    let roundtrip = composition.frame_to_source(frame);
                    for mask in masks {
                        near(
                            mask.coverage(roundtrip).unwrap(),
                            mask.coverage(source).unwrap(),
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn invalid_geometry_settings_and_strength_are_rejected_even_when_disabled() {
    for mask in [
        AdjustmentLayerCoverage::Linear {
            start: SourcePoint([1., 2.]),
            end: SourcePoint([1., 2.]),
        },
        AdjustmentLayerCoverage::Linear {
            start: SourcePoint([f64::NAN, 0.]),
            end: SourcePoint([1., 2.]),
        },
        AdjustmentLayerCoverage::Linear {
            start: SourcePoint([-f64::MAX, 0.]),
            end: SourcePoint([f64::MAX, 0.]),
        },
        AdjustmentLayerCoverage::Radial {
            center: SourcePoint([0., f64::INFINITY]),
            radii: [1., 1.],
            angle: 0.,
            feather: 0.5,
        },
        AdjustmentLayerCoverage::Radial {
            center: SourcePoint([0., 0.]),
            radii: [0., 1.],
            angle: 0.,
            feather: 0.5,
        },
        AdjustmentLayerCoverage::Radial {
            center: SourcePoint([0., 0.]),
            radii: [-1., 1.],
            angle: 0.,
            feather: 0.5,
        },
        AdjustmentLayerCoverage::Radial {
            center: SourcePoint([0., 0.]),
            radii: [f64::INFINITY, 1.],
            angle: 0.,
            feather: 0.5,
        },
        AdjustmentLayerCoverage::Radial {
            center: SourcePoint([0., 0.]),
            radii: [1., 1.],
            angle: f64::NAN,
            feather: 0.5,
        },
        AdjustmentLayerCoverage::Radial {
            center: SourcePoint([0., 0.]),
            radii: [1., 1.],
            angle: 0.,
            feather: -0.1,
        },
        AdjustmentLayerCoverage::Radial {
            center: SourcePoint([0., 0.]),
            radii: [1., 1.],
            angle: 0.,
            feather: 1.1,
        },
    ] {
        assert!(mask.validate().is_err());
        assert!(
            GradingSnapshot::new(vec![AdjustmentLayer {
                mask,
                enabled: false,
                ..adjustment(GradeSettings::default())
            }])
            .is_err()
        );
    }
    for value in [f64::NAN, f64::INFINITY, -0.1, 1.1] {
        assert!(weighted_settings(GradeSettings::default(), value).is_err());
        assert!(
            GradingSnapshot::new(vec![AdjustmentLayer {
                strength: value,
                enabled: false,
                ..adjustment(GradeSettings::default())
            }])
            .is_err()
        );
    }
    let invalid = GradeSettings {
        contrast: antitone::grade::ContrastSettings {
            amount: 2_f64.next_up(),
            ..Default::default()
        },
        ..GradeSettings::default()
    };
    assert!(weighted_settings(invalid, 0.).is_err());
    assert!(
        GradingSnapshot::new(vec![AdjustmentLayer {
            enabled: false,
            ..adjustment(invalid)
        }])
        .is_err()
    );
}

#[test]
fn nonfinite_pixels_coordinates_and_arithmetic_overflow_reject_without_repair() {
    let empty = GradingSnapshot::new(vec![]).unwrap();
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(
            empty
                .apply(pixel(DVec3::splat(value)), SourcePoint([10., 20.]))
                .is_err()
        );
        assert!(
            empty
                .apply(pixel(DVec3::ONE), SourcePoint([value, 20.]))
                .is_err()
        );
        assert!(linear().coverage(SourcePoint([10., value])).is_err());
    }
    let grade = GradingSnapshot::new(vec![adjustment(GradeSettings {
        exposure: 1.,
        ..GradeSettings::default()
    })])
    .unwrap();
    assert_eq!(
        grade.apply(pixel(DVec3::splat(f64::MAX)), SourcePoint([18., 20.])),
        Err(Error::NumericalOverflow)
    );
    let tiny = AdjustmentLayerCoverage::Radial {
        center: SourcePoint([0., 0.]),
        radii: [f64::MIN_POSITIVE, 1.],
        angle: 0.,
        feather: 1.,
    };
    assert_eq!(
        tiny.coverage(SourcePoint([f64::MAX, 0.])),
        Err(Error::NumericalOverflow)
    );
}

fn input_for(cal: antitone::processing::Calibration) -> antitone::processing::InputSettings {
    antitone::processing::InputSettings::negative(cal)
}

#[test]
fn whole_image_contrast_can_finish_a_gradient_or_precede_it_without_a_special_base_stage() {
    let exposure = adjustment(GradeSettings {
        exposure: -2.,
        ..GradeSettings::default()
    });
    let finish = AdjustmentLayer::global(GradeSettings {
        contrast: antitone::grade::ContrastSettings {
            amount: 0.7,
            ..Default::default()
        },
        ..GradeSettings::default()
    });
    let local_then_global = GradingSnapshot::new(vec![exposure, finish]).unwrap();
    let global_then_local = GradingSnapshot::new(vec![finish, exposure]).unwrap();
    let point = SourcePoint([14., 23.]); // Half coverage means -1 EV.
    let input = pixel(DVec3::splat(0.6));
    let after = local_then_global.apply(input, point).unwrap();
    let before = global_then_local.apply(input, point).unwrap();
    let expected_after = reference::tone(0.3, 0.7, 0.18);
    let expected_before = reference::tone(0.6, 0.7, 0.18) * 0.5;
    near_rgb(after.rgb, DVec3::splat(expected_after));
    near_rgb(before.rgb, DVec3::splat(expected_before));
    assert!(
        (after.rgb.x - before.rgb.x).abs() > 0.01,
        "fixture must distinguish processing order"
    );
}

#[test]
fn whole_image_coverage_has_no_geometry_and_uses_the_same_strength_and_enabled_semantics() {
    for point in [SourcePoint([0., 0.]), SourcePoint([-1e8, 1e8])] {
        near(
            AdjustmentLayerCoverage::Global {}.coverage(point).unwrap(),
            1.,
        );
        let mut layer = AdjustmentLayer::global(GradeSettings {
            exposure: 2.,
            ..GradeSettings::default()
        });
        layer.strength = 0.5;
        let input = pixel(DVec3::new(0.1, 0.2, 0.3));
        near_rgb(
            GradingSnapshot::new(vec![layer])
                .unwrap()
                .apply(input, point)
                .unwrap()
                .rgb,
            input.rgb * 2.,
        );
        layer.enabled = false;
        assert_eq!(
            GradingSnapshot::new(vec![layer])
                .unwrap()
                .apply(input, point)
                .unwrap(),
            input
        );
    }
}
