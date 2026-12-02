use super::super::tests::fixture;
use super::tests::{geometry, template};
use super::*;

#[test]
fn available_picture_qualification_excludes_an_outer_holder_but_not_interior_nonfilm() {
    let (capture, _, mut scene) = fixture([64, 48], [8., 56., 6., 42.], None, true);
    for y in 12..36 {
        for x in 0..12 {
            scene.holder[y * 64 + x] = true;
        }
    }
    let baseline = Areas {
        picture_geometry: Some(geometry(capture.size, [8., 56., 6., 42.])),
        picture_observed: [true; 4],
        ..Areas::default()
    };
    let roles = scene.roles(&capture);
    let original = auto_crop::propose(capture.area, &baseline).unwrap();
    assert!(nonfilm_fraction(&capture, &roles, original) > 0.02);
    let frame = baseline.picture_geometry.unwrap();
    let light = light::ExteriorLight::new(&capture, &roles);
    assert!(eligible_with(&scene, &capture, &roles, &frame, None, &light).is_ok());

    for y in 18..30 {
        for x in 24..40 {
            scene.holder[y * 64 + x] = true;
        }
    }
    let roles = scene.roles(&capture);
    let light = light::ExteriorLight::new(&capture, &roles);
    assert!(matches!(
        eligible_with(&scene, &capture, &roles, &frame, None, &light),
        Err("visible_nonfilm")
    ));
}

#[test]
fn native_flags_do_not_turn_a_known_holder_limit_into_a_measured_picture_side() {
    let (capture, _, mut scene) = fixture([64, 48], [8., 56., 6., 42.], None, true);
    for y in 0..48 {
        for x in 0..8 {
            scene.holder[y * 64 + x] = true;
        }
    }
    let baseline = Areas {
        picture_geometry: Some(geometry(capture.size, [8., 56., 6., 42.])),
        picture_observed: [true; 4],
        ..Areas::default()
    };
    let observed = observe_native(&scene, &capture, &scene.roles(&capture), &baseline).unwrap();
    assert_eq!(observed.sides, [None, Some(56.), Some(6.), Some(42.)]);
}

#[test]
fn far_median_gap_cannot_hide_near_fragments_that_actually_explain_the_outer_strip() {
    let (mut capture, _, scene) = fixture([72, 72], [20., 52., 20., 52.], None, true);
    for y in 20..52 {
        for x in 0..if y < 28 { 18 } else { 16 } {
            capture.rgb[y * 72 + x] = [8000.; 3];
        }
    }
    for x in 20..52 {
        for y in 0..if x < 28 { 18 } else { 16 } {
            capture.rgb[y * 72 + x] = [8000.; 3];
        }
    }
    let prior = template(capture.size, [20., 52., 20., 52.]);
    let frame = geometry(capture.size, [20., 52., 20., 52.]);
    let roles = scene.roles(&capture);
    let side = perimeter::measure(&capture, &roles, &frame, 0, prior.exterior[0]);
    assert_eq!(side.neighbor.as_ref().unwrap().gap, 4.);
    assert!(side.neighbor_required);
    let light = light::ExteriorLight::new(&capture, &roles);
    assert!(matches!(
        eligible_with(&scene, &capture, &roles, &frame, Some(&prior), &light),
        Err("incompatible_neighbor_axes")
    ));
}

#[test]
fn allowed_rotation_preserves_physical_extents_instead_of_expanding_envelopes() {
    let prior = template([768, 512], [14., 754., 6., 500.]);
    let rotated = prior.frame(0.4);
    assert!(prior.compatible(&rotated));
    assert!((rotated.sides[1].unwrap() - rotated.sides[0].unwrap() - 740.).abs() < 1e-9);
    assert!((rotated.sides[3].unwrap() - rotated.sides[2].unwrap() - 494.).abs() < 1e-9);
    let center = project(
        [
            (rotated.sides[0].unwrap() + rotated.sides[1].unwrap()) / 2.,
            (rotated.sides[2].unwrap() + rotated.sides[3].unwrap()) / 2.,
        ],
        -rotated.angle,
    );
    assert!((center[0] - 384.).abs() < 1e-9);
    assert!((center[1] - 253.).abs() < 1e-9);
}

#[test]
fn physical_extent_mapping_uses_source_units_with_unequal_raster_scales_and_origin() {
    let mut prior = template([768, 512], [14., 754., 6., 500.]);
    prior.scale = [2., 3.];
    prior.width.center *= 2.;
    prior.width.radius *= 2.;
    prior.height.center *= 3.;
    prior.height.radius *= 3.;
    let frame = prior.frame(0.4);
    let source = frame.frame([11, 17, 1536, 1536].into()).unwrap();
    let width = (source[1][0] - source[0][0]).hypot(source[1][1] - source[0][1]);
    let height = (source[3][0] - source[0][0]).hypot(source[3][1] - source[0][1]);
    assert!((width - 1480.).abs() < 1e-8);
    assert!((height - 1482.).abs() < 1e-8);
    assert!(prior.compatible(&frame));
}

#[test]
fn portrait_frame_ratio_keeps_width_over_height() {
    let frame = geometry([64, 64], [20., 44., 8., 56.]);
    let ratio = physical_ratio(&frame, [11, 17, 640, 640].into()).unwrap();
    assert!((ratio - 0.5).abs() < 1e-9);
}

#[test]
fn pose_outlier_does_not_donate_exterior_or_hide_from_rejected_peer_provenance() {
    let mut captures = vec![];
    let mut frames = vec![];
    for id in 0..4 {
        let (capture, _, _) = fixture([64, 48], [8., 56., 6., 42.], None, true);
        let mut frame = geometry(capture.size, [8., 56., 6., 42.]);
        if id == 3 {
            frame.angle = 5.;
        }
        captures.push(capture);
        frames.push((id, frame));
    }
    let (_, _, scene) = fixture([64, 48], [8., 56., 6., 42.], None, true);
    let roles: Vec<_> = captures
        .iter()
        .map(|capture| scene.roles(capture))
        .collect();
    let learned = Template::fit(&scene, &captures, &roles, &frames).unwrap();
    assert_eq!(learned.donors, vec![0, 1, 2]);
    assert_eq!(learned.rejected, vec![3]);
}

#[test]
fn exterior_reference_stops_at_unknown_material_even_when_base_reappears_farther_out() {
    let mut captures = vec![];
    let mut frames = vec![];
    for id in 0..3 {
        let (mut capture, _, _) = fixture([64, 48], [8., 56., 6., 42.], None, true);
        for y in 0..48 {
            capture.rgb[y * 64 + 6] = [40000., 2000., 20000.];
            capture.rgb[y * 64 + 5] = [21400.; 3];
        }
        frames.push((id, geometry(capture.size, [8., 56., 6., 42.])));
        captures.push(capture);
    }
    let (_, _, scene) = fixture([64, 48], [8., 56., 6., 42.], None, true);
    let roles: Vec<_> = captures
        .iter()
        .map(|capture| scene.roles(capture))
        .collect();
    assert_eq!(roles[0][12 * 64 + 6], Role::Unknown);
    assert_eq!(roles[0][12 * 64 + 5], Role::BaseCompatible);
    let learned = Template::fit(&scene, &captures, &roles, &frames).unwrap();
    let exterior = learned.exterior[0].unwrap();
    // Each peer contributes only its first contiguous sample at each declared station.
    assert_eq!(exterior.samples, 3 * 32);
    assert!(
        exterior
            .mean
            .iter()
            .all(|mean| (*mean - 20000f64.log2()).abs() < 1e-12)
    );
}

#[test]
fn side_envelope_contains_joint_compatibility_corners_at_pose_and_unequal_source_scale() {
    for shape in [[16., 112., 12., 84.], [32., 80., 8., 88.]] {
        let mut prior = template([128, 96], shape);
        prior.pose.center = 0.2;
        prior.pose.radius = 0.7;
        prior.scale = [2., 3.];
        prior.width.center *= 2.;
        prior.width.radius *= 2.;
        prior.height.center *= 3.;
        prior.height.radius *= 3.;
        prior.centers[0].radius = 7.;
        prior.centers[1].radius = 5.;
        for angle in [-0.5, 0.2, 0.9] {
            for sx in [-1., 1.] {
                for sy in [-1., 1.] {
                    for sw in [-1., 1.] {
                        for sh in [-1., 1.] {
                            let mut corner = prior.clone();
                            corner.centers[0].center += sx * prior.centers[0].radius;
                            corner.centers[1].center += sy * prior.centers[1].radius;
                            corner.width.center += sw * prior.width.radius;
                            corner.height.center += sh * prior.height.radius;
                            let frame = corner.frame(angle);
                            for side in 0..4 {
                                let band = prior.search_band(angle, side);
                                assert!(
                                    (frame.sides[side].unwrap() - band.center).abs()
                                        <= band.radius + 1e-9,
                                    "side {side} pose {angle}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn zero_pose_envelope_uses_raster_centres_and_physical_extent_units() {
    let mut prior = template([128, 96], [16., 112., 12., 84.]);
    prior.centers[0].radius = 7.;
    prior.centers[1].radius = 5.;
    prior.scale = [2., 3.];
    prior.width.center = 192.;
    prior.width.radius = 8.;
    prior.height.center = 216.;
    prior.height.radius = 12.;
    for (side, (center, radius)) in [(16., 9.), (112., 9.), (12., 7.), (84., 7.)]
        .into_iter()
        .enumerate()
    {
        let band = prior.search_band(0., side);
        assert!((band.center - center).abs() < 1e-9);
        assert!((band.radius - radius).abs() < 1e-9);
    }
}
