//! Most fixtures supply native candidates; tight negatives exercise line discovery too.
use super::*;
use crate::{
    project::SourceId, scan_regions::film_support::Cell, source::Development,
    spatial_metadata::Boundary,
};

fn inputs() -> (tempfile::TempDir, Vec<Input>) {
    let directory = tempfile::tempdir().unwrap();
    let inputs = (1..=3)
        .map(|id| {
            let path = directory.path().join(format!("{id}.raw"));
            std::fs::write(&path, [id as u8; 16]).unwrap();
            Input {
                source: SourceId(id),
                source_path: path,
                correction: None,
                development: Development {
                    mode: crate::source::DevelopmentWhiteBalance::Unity,
                    white_balance: [1.; 4],
                    layout: crate::source::SourceLayout {
                        dimensions: [1300, 1000],
                        active_area: [11, 17, 1280, 960],
                    },
                    camera_to_ap1: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                },
            }
        })
        .collect();
    (directory, inputs)
}

fn frames(inputs: &[Input], kind: &str) -> Vec<FrameInput> {
    inputs
        .iter()
        .enumerate()
        .map(|(index, input)| {
            let (bounds, missing) = match kind {
                "top_clipped" | "top_heterogeneous" => ([16., 112., -8., 84.], Some(2)),
                "mixed_clipped" => match index {
                    0 => ([16., 112., -8., 64.], Some(2)),
                    1 => ([-8., 88., 12., 84.], Some(0)),
                    _ => ([16., 112., 32., 104.], Some(3)),
                },
                "top_unknown" | "edge_strip" => ([16., 112., 12., 84.], Some(2)),
                "opposite_member" if index == 0 => ([16., 112., -8., 104.], None),
                _ => ([16., 112., 12., 84.], None),
            };
            let cut = kind.starts_with("cut") && (kind != "cut_member" || index == 0);
            let (mut capture, mut evidence, _) =
                super::tests::fixture([128, 96], bounds, if cut { Some(100.) } else { None }, true);
            if let Some(side) = missing {
                evidence
                    .lines
                    .get_mut(crate::scan_regions::lines::SIDES[side])
                    .unwrap()
                    .clear();
            }
            if kind == "opposite_member" && index == 0 {
                evidence.lines.get_mut("top").unwrap().clear();
                evidence.lines.get_mut("bottom").unwrap().clear();
            }
            if kind == "blank" {
                capture.rgb.fill([20000.; 3]);
            }
            if matches!(kind, "weak_top" | "weak_interior") {
                let y = if kind == "weak_top" { 12. } else { 24. };
                evidence
                    .lines
                    .insert("top".into(), vec![super::tests::line(y, false)]);
            }
            if kind == "edge_strip" {
                for y in 0..3 {
                    for x in 16..112 {
                        capture.rgb[y * 128 + x] = [6000.; 3];
                    }
                }
            }
            if kind == "top_heterogeneous" {
                for y in 0..6 {
                    for x in 16..112 {
                        capture.rgb[y * 128 + x] = if (20..32).contains(&x)
                            || (50..62).contains(&x)
                            || (82..94).contains(&x)
                        {
                            [6000.; 3]
                        } else {
                            [20000.; 3]
                        };
                    }
                }
            }
            if kind == "cut" || kind == "cut_member" && index == 0 {
                evidence
                    .lines
                    .get_mut("right")
                    .unwrap()
                    .push(super::tests::line(100., true));
            }
            FrameInput::new(input.clone(), capture.size, capture.rgb, evidence).unwrap()
        })
        .collect()
}

fn run(frames: Vec<FrameInput>) -> Metadata {
    prepare_spatial(frames, [1.; 4], || Ok(())).unwrap()
}

fn tight_negative(input: &Input, strips: [bool; 4], base: [f32; 3]) -> FrameInput {
    let size = [320, 240];
    let pixels = (0..240)
        .flat_map(|y| {
            (0..320).map(move |x| {
                if [x < 7, x >= 313, y < 7, y >= 233]
                    .into_iter()
                    .zip(strips)
                    .any(|(edge, strip)| edge && strip)
                {
                    base
                } else {
                    // Include a strong parallel line in the picture; it has no clear film outside it.
                    let k = if x < 22 { 0.35 } else { 0.55 } + ((x + 2 * y) % 9) as f32 * 0.01;
                    [21000., 10000., 5000.].map(|v| v * k)
                }
            })
        })
        .collect::<Vec<_>>();
    let evidence = Evidence::observe(size, &pixels).unwrap();
    FrameInput::new(input.clone(), size, pixels, evidence).unwrap()
}

#[test]
fn thin_masked_rebates_supply_only_the_visible_picture_edges() {
    let (_dir, inputs) = inputs();
    for strips in [
        [true, true, false, false],
        [false, false, true, true],
        [false, true, false, false],
    ] {
        let metadata = run(vec![tight_negative(
            &inputs[0],
            strips,
            [30000., 12000., 7200.],
        )]);
        let group = metadata.roll.as_ref().unwrap();
        let source = &group.sources[0];
        let crop = crate::auto_crop::propose_spatial(source).unwrap();
        let picture = source.picture.as_ref().unwrap();
        for (index, edge) in picture.boundaries.iter().enumerate() {
            if strips[index] {
                assert!(edge.is_measured());
            } else {
                assert!(matches!(edge, Boundary::CameraClipped));
            }
        }
        for axis in 0..2 {
            let removed = strips[2 * axis..2 * axis + 2]
                .iter()
                .filter(|&&b| b)
                .count() as u32;
            assert_eq!(group.common_size.extent[axis].is_some(), removed == 2);
            assert!(
                crop.size[axis].abs_diff([1280, 960][axis] - removed * 28) <= 8,
                "{crop:?}"
            );
        }
        assert!(source.picture_sampling(8.).is_ok());
        assert!(source.holder_opening.is_none());
        assert!(source.sampling.film_support.is_some());
    }
}

#[test]
fn an_opposing_pair_and_a_single_strip_remain_usable_together() {
    let (_dir, inputs) = inputs();
    let base = [30000., 12000., 7200.];
    let metadata = run(vec![
        tight_negative(&inputs[0], [true, true, false, false], base),
        tight_negative(&inputs[1], [false, true, false, false], base),
    ]);
    let group = metadata.roll.as_ref().unwrap();
    assert_eq!(group.common_size.observations[0], [inputs[0].source]);
    for (source, width) in group.sources.iter().zip([1224, 1252]) {
        let crop = crate::auto_crop::propose_spatial(source).unwrap();
        assert!(crop.size[0].abs_diff(width) <= 8, "{crop:?}");
        assert!(source.picture.as_ref().unwrap().boundaries[1].is_measured());
    }
}

#[test]
fn different_canvases_supply_complementary_source_pixel_dimensions_to_a_cut_frame() {
    let (_dir, inputs) = inputs();
    let make = || {
        let donor = |index: usize,
                     size: [u32; 2],
                     active: [u32; 4],
                     bounds: [f64; 4],
                     hidden: [usize; 2]| {
            let mut input = inputs[index].clone();
            input.development.layout.active_area = active;
            input.development.layout.dimensions = [active[0] + active[2], active[1] + active[3]];
            let (capture, mut evidence, _) = super::tests::fixture(size, bounds, None, true);
            for side in hidden {
                evidence
                    .lines
                    .get_mut(crate::scan_regions::lines::SIDES[side])
                    .unwrap()
                    .clear();
            }
            FrameInput::new(input, size, capture.rgb, evidence).unwrap()
        };
        // Same 960 x 720 picture at 10 and 5 source pixels per analysis cell.
        // Neither donor contains the whole frame. The cut photo needs the
        // width from another origin to locate its unavailable right edge.
        let width = donor(
            0,
            [128, 60],
            [31, 6, 1280, 600],
            [16., 112., -6., 66.],
            [2, 3],
        );
        let height = donor(
            1,
            [160, 192],
            [17, 22, 800, 960],
            [-16., 176., 24., 168.],
            [0, 1],
        );
        let cut = frames(&inputs[2..], "cut_member").remove(0);
        vec![width, height, cut]
    };
    let expected = run(make());
    let mut reversed = make();
    reversed.reverse();
    assert_eq!(expected, run(reversed));
    let roll = expected.roll.unwrap();
    for (actual, expected) in roll.common_size.extent.into_iter().zip([960., 720.]) {
        assert!((actual.unwrap() - expected).abs() < 1e-8);
    }
    assert_eq!(roll.common_size.observations[0], [inputs[0].source]);
    assert!(roll.common_size.observations[1].contains(&inputs[1].source));
    let cut = &roll.sources[2];
    assert!(matches!(
        cut.picture.as_ref().unwrap().boundaries[1],
        Boundary::Inferred { .. }
    ));
    assert_eq!(
        cut.picture_crop()
            .unwrap()
            .region([11, 17, 1280, 960].into())
            .unwrap(),
        SourceRegion::from([171, 137, 960, 720])
    );
    assert!(cut.film.as_ref().unwrap().boundaries[1].is_measured());
}

#[test]
fn a_contradictory_picture_in_another_raster_can_defeat_a_plausible_strip() {
    let (_dir, inputs) = inputs();
    let compare = |transmission| {
        let strip = tight_negative(
            &inputs[0],
            [true, false, false, false],
            [30000., 12000., 7200.],
        );
        let mut input = inputs[1].clone();
        input.development.layout.active_area = [20, 10, 1100, 800];
        let size = [275, 200];
        let rgb = (0..size[0] * size[1])
            .map(|i| {
                let x = (i % size[0]) as f32;
                let y = (i / size[0]) as f32;
                let value = if (85. ..130.).contains(&x) && (60. ..100.).contains(&y) {
                    transmission
                } else {
                    0.44 + 0.1
                        * ((0.15 * x + 0.21 * y).sin()
                            + (0.19 * x - 0.08 * y).cos()
                            + (0.07 * x + 0.13 * y).cos())
                };
                [30000., 12000., 7200.].map(|v| v * value)
            })
            .collect::<Vec<_>>();
        let evidence = Evidence::observe(size, &rgb).unwrap();
        run(vec![
            strip,
            FrameInput::new(input, size, rgb, evidence).unwrap(),
        ])
    };
    let compatible = compare(1.1);
    assert!(compatible.sources()[0].picture_crop().is_ok());
    assert!(compatible.sources()[0].sampling.film_support.is_some());
    let contradicted = compare(2.);
    assert!(contradicted.sources()[1].sampling_areas().picture.is_some());
    for source in contradicted.sources() {
        assert!(source.picture.is_none() && source.observation.is_none());
        assert!(source.film.is_none() && source.material.is_none());
        assert!(source.sampling.film_support.is_none());
    }
}

#[test]
fn a_roll_colour_can_corroborate_a_strip_with_green_above_red() {
    let (_dir, inputs) = inputs();
    let green = [27000., 30000., 12500.];
    let edge = |input: &Input| tight_negative(input, [true, false, false, false], green);
    assert!(run(vec![edge(&inputs[0])]).sources()[0].picture.is_none());
    let mut shifted = inputs[1].clone();
    shifted.development.layout.active_area = [5, 7, 1250, 940];
    let roll = run(vec![edge(&inputs[0]), edge(&shifted)]);
    for source in roll.sources() {
        assert!(source.picture.as_ref().unwrap().boundaries[0].is_measured());
        assert!(source.picture_crop().is_ok());
    }
}

#[test]
fn a_different_exterior_plateau_cannot_dilute_a_thin_rebate_on_another_scan() {
    let (_dir, inputs) = inputs();
    let edge = [false, true, false, false];
    let metadata = run(vec![
        tight_negative(&inputs[0], edge, [30000., 12000., 7200.]),
        tight_negative(&inputs[1], edge, [48000., 48000., 28800.]),
    ]);
    let sources = metadata.sources();
    assert!(sources[0].picture.as_ref().unwrap().boundaries[1].is_measured());
    assert!(sources[1].picture.is_none());
}

#[test]
fn a_lone_cut_into_bare_light_does_not_supply_a_film_base() {
    let (_dir, inputs) = inputs();
    let metadata = run(vec![tight_negative(
        &inputs[0],
        [false, true, false, false],
        [65535.; 3],
    )]);
    let source = &metadata.sources()[0];
    assert!(source.picture.is_none());
    assert!(source.sampling.film_support.is_none());
}

#[test]
fn shared_preparation_produces_common_geometry_and_independent_consumer_insets() {
    let (_dir, inputs) = inputs();
    let metadata = run(frames(&inputs, "complete"));
    let group = metadata.roll.as_ref().unwrap();
    assert!((group.common_size.extent[0].unwrap() - 960.).abs() < 1e-8);
    assert!((group.common_size.extent[1].unwrap() - 720.).abs() < 1e-8);
    assert_eq!(group.sources.len(), 3);
    for source in &group.sources {
        assert!(
            source
                .observation
                .as_ref()
                .unwrap()
                .boundaries
                .iter()
                .all(Boundary::is_measured)
        );
        let automatic = source.sampling_areas();
        assert!(
            automatic.ready(),
            "completed preparation must include statistical suggestions"
        );
        assert_eq!(automatic.material, source.material);
        assert!(!automatic.opening_edited && !automatic.picture_edited);
        assert!(
            automatic.contains_footprint(
                crate::geometry::SourceRegion {
                    x: 651,
                    y: 497,
                    width: 8,
                    height: 8
                },
                source.input.development.layout.active_area.into(),
                true,
            ),
            "known centre of the supplied picture must remain sampleable"
        );
        let before = source.clone();
        let crop = crate::auto_crop::propose_spatial(source).unwrap();
        assert_eq!(crop.size, [960, 720]);
        let sampling = source.picture_sampling(10.).unwrap();
        assert!(
            (crate::scan_regions::Areas::coverage(sampling)
                .unwrap()
                .area()
                - 940. * 700.)
                .abs()
                < 1e-6
        );
        let margin = crate::auto_crop::inward_margin(
            crop,
            source.input.development.layout.active_area.into(),
            0.5,
        )
        .unwrap();
        assert!(margin.size[0] < crop.size[0] && margin.size[1] < crop.size[1]);
        assert_eq!(
            crate::auto_crop::inward_margin(
                crop,
                source.input.development.layout.active_area.into(),
                0.
            )
            .unwrap(),
            crop
        );
        assert_eq!(*source, before);
        assert!(source.picture_sampling(f64::NAN).is_err());
        assert!(source.picture_sampling(360.).is_err());
    }
}

#[test]
fn native_frames_choose_clear_film_over_recurring_bare_light_after_roll_rgb_scaling() {
    let (_dir, inputs) = inputs();
    let size = [128, 96];
    for gain in [[1.; 3], [0.5; 3], [3.2, 2., 1.3], [0.65, 1., 1.6]] {
        let frames: Vec<_> = inputs
            .iter()
            .enumerate()
            .map(|(index, input)| {
                let left = 24 + 2 * index as u32;
                let rgb: Vec<_> = (0..size[1])
                    .flat_map(|y| {
                        (0..size[0]).map(move |x| {
                            let rgb = if !(4..124).contains(&x) {
                                [80., 70., 60.]
                            } else if index == 1 && (20..23).contains(&x) && (40..44).contains(&y) {
                                [73000., 84000., 69000.]
                            } else if !(left - 10..left + 90).contains(&x) || !(12..84).contains(&y)
                            {
                                if index == 0 {
                                    [28000., 22000., 14000.]
                                } else {
                                    [73000., 84000., 69000.]
                                }
                            } else if (left..left + 80).contains(&x)
                                && (22..74).contains(&y)
                                && !(x > left + 20 && x < left + 33 && y < 28)
                            {
                                let texture =
                                    1. + ((x / 5 + y / 6 + index as u32) % 5) as f32 * 0.1;
                                [9000., 6000., 3500.].map(|v| v * texture)
                            } else {
                                [28000., 22000., 14000.]
                            };
                            std::array::from_fn(|channel| rgb[channel] * gain[channel])
                        })
                    })
                    .collect();
                let evidence = Evidence::observe(size, &rgb).unwrap();
                FrameInput::new(input.clone(), size, rgb, evidence).unwrap()
            })
            .collect();
        let baseline =
            RollModel::fit_refs(&frames.iter().map(|f| &f.capture).collect::<Vec<_>>()).unwrap();
        assert!(baseline.opening.is_some());
        assert!(baseline.select(0, &frames[0].capture).is_none());
        let metadata = run(frames);
        let group = metadata.roll.as_ref().unwrap();
        let recovered = group.sources[0].sampling_areas();
        assert!(recovered.opening_shared && recovered.opening.is_some());
        assert!(recovered.material.is_some());
        let active: crate::geometry::SourceRegion = inputs[1].development.layout.active_area.into();
        let support = group.sources[1].sampling.film_support.as_ref().unwrap();
        let sample = |x, y, inset| {
            support.classify([active.x + x, active.y + y, 4, 4].into(), active, inset)
        };
        assert_eq!(sample(218, 418, 0.), Cell::Excluded);
        assert_eq!(sample(194, 418, 0.), Cell::Clear);
        assert_eq!(sample(194, 418, 5.), Cell::Excluded);
        assert_eq!(sample(244, 418, 5.), Cell::Clear);
        assert_eq!(sample(500, 418, 5.), Cell::Attenuated);
        let bright_strip = [active.x + 1190, active.y + 480, 8, 8].into();
        let revised = group.sources[1].sampling_areas();
        let unmasked = Areas {
            material: None,
            ..revised.clone()
        };
        assert!(unmasked.contains_footprint(bright_strip, active, false));
        assert!(!revised.contains_footprint(bright_strip, active, false));
        for (index, source) in group.sources.iter().enumerate() {
            let crop = crate::auto_crop::propose_spatial(source)
                .unwrap_or_else(|error| panic!("source {index}, gain {gain:?}: {error}"));
            let expected = [651. + 20. * index as f64, 497.];
            assert!((crop.center[0] - expected[0]).abs() <= 15., "{crop:?}");
            assert!((crop.center[1] - expected[1]).abs() <= 15., "{crop:?}");
            assert!(crop.size[0].abs_diff(800) <= 20, "{crop:?}");
            assert!(crop.size[1].abs_diff(520) <= 20, "{crop:?}");
        }
    }
}

#[test]
fn a_weak_native_cue_can_supply_height_but_an_interior_cue_cannot() {
    let (_dir, inputs) = inputs();
    let recovered = run(frames(&inputs, "weak_top"));
    let group = recovered.roll.as_ref().unwrap();
    assert_eq!(group.common_size.extent[1], Some(720.));
    assert_eq!(group.common_size.observations[1].len(), 3);
    for source in &group.sources {
        assert!(source.observation.as_ref().unwrap().boundaries[2].is_measured());
    }

    let unsupported = run(frames(&inputs, "weak_interior"));
    assert_eq!(
        unsupported.roll.as_ref().unwrap().common_size.extent[1],
        None
    );
    assert!(
        unsupported
            .roll
            .as_ref()
            .unwrap()
            .sources
            .iter()
            .all(|source| crate::auto_crop::propose_spatial(source).is_err())
    );
}

#[test]
fn all_clipped_photos_can_supply_both_dimensions_and_use_native_joint_fit_without_complete_peers() {
    let (_dir, inputs) = inputs();
    let metadata = run(frames(&inputs, "mixed_clipped"));
    let group = metadata.roll.as_ref().unwrap();
    assert!((group.common_size.extent[0].unwrap() - 960.).abs() < 1e-8);
    assert!((group.common_size.extent[1].unwrap() - 720.).abs() < 1e-8);
    for source in &group.sources {
        assert!(
            source
                .observation
                .as_ref()
                .unwrap()
                .physical_quad()
                .is_none()
        );
        let picture = source.picture.as_ref().unwrap();
        let q = picture.physical_quad().unwrap();
        assert!(((q[1][0] - q[0][0]).hypot(q[1][1] - q[0][1]) - 960.).abs() < 1e-6);
        assert!(((q[3][0] - q[0][0]).hypot(q[3][1] - q[0][1]) - 720.).abs() < 1e-6);
        crate::auto_crop::propose_spatial(source)
            .unwrap()
            .region(source.input.development.layout.active_area.into())
            .unwrap();
    }
}

#[test]
fn common_height_can_stay_unknown_while_camera_limited_visible_picture_remains_usable() {
    let (_dir, inputs) = inputs();
    let metadata = run(frames(&inputs, "top_clipped"));
    assert!((metadata.roll.as_ref().unwrap().common_size.extent[0].unwrap() - 960.).abs() < 1e-8);
    assert_eq!(metadata.roll.as_ref().unwrap().common_size.extent[1], None);
    for source in metadata.sources() {
        let picture = source.picture.as_ref().unwrap();
        assert!(matches!(picture.boundaries[2], Boundary::CameraClipped));
        assert!(picture.physical_quad().is_none());
        assert_eq!(
            crate::auto_crop::propose_spatial(source)
                .unwrap()
                .region(source.input.development.layout.active_area.into())
                .unwrap(),
            SourceRegion::from([171, 17, 960, 840])
        );
    }
    let unknown = run(frames(&inputs, "top_unknown"));
    for source in unknown.sources() {
        assert!(matches!(
            source.picture.as_ref().unwrap().boundaries[2],
            Boundary::Unknown
        ));
        assert!(crate::auto_crop::propose_spatial(source).is_err());
    }
}

#[test]
fn a_three_pixel_camera_strip_separated_by_base_does_not_certify_picture_continuation() {
    let (_dir, inputs) = inputs();
    let metadata = run(frames(&inputs, "edge_strip"));
    for source in metadata.sources() {
        assert!(matches!(
            source.picture.as_ref().unwrap().boundaries[2],
            Boundary::Unknown
        ));
        assert!(crate::auto_crop::propose_spatial(source).is_err());
    }
}

#[test]
fn camera_continuation_does_not_require_uniform_density_along_the_available_picture_edge() {
    let (_dir, inputs) = inputs();
    let metadata = run(frames(&inputs, "top_heterogeneous"));
    for source in metadata.sources() {
        assert!(matches!(
            source.picture.as_ref().unwrap().boundaries[2],
            Boundary::CameraClipped
        ));
        assert!(crate::auto_crop::propose_spatial(source).is_ok());
    }
}

#[test]
fn blank_or_unreferenced_cut_claims_cannot_establish_a_frame_from_one_bright_edge() {
    let (_dir, inputs) = inputs();
    for kind in ["blank", "cut"] {
        let metadata = run(frames(&inputs, kind));
        assert!(
            metadata
                .roll
                .as_ref()
                .unwrap()
                .sources
                .iter()
                .all(|source| source.observation.is_none() && source.picture.is_none()),
            "{kind}: {metadata:#?}"
        );
        assert_eq!(
            metadata.roll.as_ref().unwrap().common_size.extent,
            [None, None]
        );
        assert!(
            metadata
                .roll
                .as_ref()
                .unwrap()
                .sources
                .iter()
                .all(|source| source.film.is_none()),
            "a cut without an independent base reference is unresolved, not a certified film limit"
        );
    }
}

#[test]
fn unreferenced_cut_preserves_credible_height_but_cannot_invent_missing_width() {
    let (_dir, inputs) = inputs();
    let metadata = run(frames(&inputs, "cut_unobserved"));
    assert_eq!(
        metadata.roll.as_ref().unwrap().common_size.extent,
        [None, Some(720.)]
    );
    for source in metadata.sources() {
        let observation = source.observation.as_ref().unwrap();
        assert!(
            observation.boundaries[2..]
                .iter()
                .all(Boundary::is_measured)
        );
        assert!(!observation.boundaries[1].is_measured());
        assert!(source.film.is_none());
        assert!(
            crate::auto_crop::propose_spatial(source).is_err(),
            "no width model or right picture edge exists"
        );
    }
}

#[test]
fn learning_common_dimensions_does_not_erase_an_opposite_only_camera_limited_member() {
    let (_dir, inputs) = inputs();
    let metadata = run(frames(&inputs, "opposite_member"));
    assert!(
        metadata
            .roll
            .as_ref()
            .unwrap()
            .common_size
            .extent
            .iter()
            .all(Option::is_some)
    );
    let source = &metadata.sources()[0];
    let observed = source.observation.as_ref().unwrap();
    assert!(observed.boundaries[..2].iter().all(Boundary::is_measured));
    assert!(
        observed.boundaries[2..]
            .iter()
            .all(|b| matches!(b, Boundary::CameraClipped))
    );
    let crop = crate::auto_crop::propose_spatial(source)
        .expect("visible-only geometry remains useful when the full frame cannot be located");
    assert_eq!(
        crop.region(source.input.development.layout.active_area.into())
            .unwrap(),
        SourceRegion::from([171, 17, 960, 960])
    );
    assert!(source.picture.as_ref().unwrap().physical_quad().is_none());
}

#[test]
fn known_dimensions_recover_nominal_picture_without_measuring_the_cut_as_its_edge() {
    let (_dir, inputs) = inputs();
    // Two complete sources supply20000-code base;40000-code shine-through occurs
    // only on the cut source, so brightness is not circularly learned as film base.
    let metadata = run(frames(&inputs, "cut_member"));
    let cut = &metadata.sources()[0];
    let picture = cut
        .picture
        .as_ref()
        .expect("nominal frame survives unavailable film");
    assert!(matches!(picture.boundaries[1], Boundary::Inferred { .. }));
    assert!(!cut.observation.as_ref().unwrap().boundaries[1].is_measured());
    assert_eq!(
        crate::auto_crop::propose_spatial(cut)
            .unwrap()
            .region(cut.input.development.layout.active_area.into())
            .unwrap(),
        SourceRegion::from([171, 137, 960, 720])
    );
    assert!(
        !metadata.roll.as_ref().unwrap().common_size.observations[0].contains(&cut.input.source)
    );
    let film = cut.film.as_ref().expect("supported film-limit candidate");
    assert!(film.boundaries[1].is_measured());
    let [a, b, c] = film.boundaries[1].plane().unwrap();
    assert!((a * 1011. + b * 497. - c).abs() < 1e-8);
    assert!(film.physical_quad().is_none());
    assert!(
        metadata.sources()[1..]
            .iter()
            .all(|source| source.picture.is_some())
    );
}

#[test]
fn parallel_photo_work_preserves_source_order_and_cancels_inside_the_pool() {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

    let (_dir, inputs) = inputs();
    let run = |workers, checkpoint: &(dyn Fn() -> Result<(), String> + Sync)| {
        SpatialWorkers::with_limit(workers).prepare(
            frames(&inputs, "cut_member"),
            [1.; 4],
            checkpoint,
        )
    };
    let serial = run(1, &|| Ok(())).unwrap();
    let ran_in_pool = AtomicBool::new(false);
    let in_photo_pool = || {
        std::thread::current()
            .name()
            .is_some_and(|name| name.starts_with("spatial-photo-"))
    };
    let parallel = run(2, &|| {
        if in_photo_pool() {
            ran_in_pool.store(true, Relaxed);
        }
        Ok(())
    })
    .unwrap();
    assert!(ran_in_pool.load(Relaxed));
    assert_eq!(serial, parallel);

    let cancelled = run(2, &|| {
        if in_photo_pool() {
            Err("photo work cancelled".into())
        } else {
            Ok(())
        }
    });
    assert!(matches!(cancelled, Err(reason) if reason == "photo work cancelled"));
}

#[test]
fn preparation_is_source_keyed_and_cancelled_work_has_no_partial_result() {
    let (_dir, inputs) = inputs();
    let normal = run(frames(&inputs, "complete"));
    let mut reversed = frames(&inputs, "complete");
    reversed.reverse();
    assert_eq!(run(reversed), normal);
    for stop in [1, 8] {
        use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
        let calls = AtomicUsize::new(0);
        let result = prepare_spatial(frames(&inputs, "complete"), [1.; 4], || {
            if calls.fetch_add(1, Relaxed) + 1 >= stop {
                Err("cancelled".into())
            } else {
                Ok(())
            }
        });
        assert!(matches!(result,Err(reason) if reason=="cancelled"));
    }
}
