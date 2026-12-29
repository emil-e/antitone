use super::*;
#[cfg(feature = "gpu")]
use antitone::processing::{Calibration, InputSettings};

fn vignette(order: Order, coefficients: &[i16]) -> Entry {
    (0x7032, 8, order.signed(coefficients))
}

#[test]
fn selected_ifd_shading_is_signed_bounded_independent_and_padding_is_not_data() {
    for order in [Order::Little, Order::Big] {
        let file = source(order, vec![vignette(order, &[2, 8192, 8192])], false, true);
        let header = capture::inspect(file.path()).unwrap();
        let geometry = radial(&header).unwrap();
        assert_eq!(geometry.size(), [64, 64]);
        assert_eq!(
            geometry.sample_positions(9, 13).unwrap(),
            [glam::DVec2::new(9., 13.); 3]
        );
        assert_eq!(geometry.attenuation_knots(), &[0.5_f64.sqrt(); 2]);
        let mut padded = vec![11];
        padded.extend([0; 11]);
        padded.extend([i16::MAX; 5]);
        let file = source(order, vec![vignette(order, &padded)], false, true);
        assert!(radial(&capture::inspect(file.path()).unwrap()).is_none());
        for tags in [
            vec![(0x7032, 3, order.signed(&[2, 0, 8192]))],
            vec![vignette(order, &[2, 0])],
            vec![vignette(order, &[0])],
            vec![vignette(order, &[17; 18])],
            vec![
                vignette(order, &[2, 0, 8192]),
                vignette(order, &[2, 0, 8192]),
            ],
        ] {
            let file = source(order, tags, false, false);
            assert!(capture::inspect(file.path()).is_err());
            assert!(capture::decode(file.path()).is_err());
        }
        let file = source(order, vec![vignette(order, &[2, 8192, 8192])], true, false);
        assert!(radial(&capture::inspect(file.path()).unwrap()).is_none());
    }
}

#[cfg(feature = "gpu")]
#[test]
fn different_shading_curves_remain_distinct_at_equal_geometry() {
    let capture = |first| {
        let file = source(
            Order::Little,
            vec![vignette(Order::Little, &[3, first, 8192, 16384])],
            false,
            false,
        );
        CapturedSource::open(file.path()).unwrap()
    };
    let a = capture(0);
    let b = capture(8192);
    assert_eq!(a.area(), b.area());
    let attenuation = |scan: &CapturedSource| {
        radial(scan.capture().header())
            .unwrap()
            .attenuation_knots()
            .to_vec()
    };
    assert_ne!(attenuation(&a), attenuation(&b));
    let first = reference(&a).sample([32, 32]).unwrap();
    let second = reference(&b).sample([32, 32]).unwrap();
    assert!((first * 2_f64.sqrt() - second).abs().max_element() < 3e-7);
}

#[cfg(feature = "gpu")]
#[test]
fn original_sites_are_shaded_before_channel_specific_reconstruction() {
    let order = Order::Little;
    let mut tags = profile_tags(order);
    tags.push(vignette(order, &[3, 0, 8192, 16384]));
    let file = source(order, tags, false, false);
    let scan = CapturedSource::open(file.path()).unwrap();
    let geometry = radial(scan.capture().header()).unwrap();
    let plain = source(order, vec![], false, false);
    let native = reference(&CapturedSource::open(plain.path()).unwrap());
    let image = reference(&scan);
    let gain = |x: f64, y: f64| {
        // Original 64x64 pixel centres and half-step knot positions.
        let r = ((x - 31.5).hypot(y - 31.5)) / 32f64.hypot(32.);
        let attenuation = if r <= 0.25 {
            1.
        } else if r <= 0.75 {
            1. + (1. / 2f64.sqrt() - 1.) * (r - 0.25) * 2.
        } else {
            1. / 2f64.sqrt() + (1. / 2f64.powf(1.5) - 1. / 2f64.sqrt()) * (r - 0.75) * 2.
        };
        1. / attenuation
    };
    let mut differs_from_gain_after_warp = false;
    for (x, y) in [(0, 0), (9, 7), (17, 23), (32, 32), (63, 63)] {
        let actual = image.sample([x, y]).unwrap();
        for (c, point) in geometry
            .sample_positions(x, y)
            .unwrap()
            .into_iter()
            .enumerate()
        {
            let mut expected = 0.;
            let mut unshaded = 0.;
            for (u, a) in cubic_taps(point.x) {
                for (v, b) in cubic_taps(point.y) {
                    let light = native.sample([u, v]).unwrap()[c];
                    expected += a * b * light * gain(f64::from(u), f64::from(v));
                    unshaded += a * b * light;
                }
            }
            // Allow f32 shading and cubic arithmetic even in the boosted corners.
            assert!(
                (actual[c] - expected).abs() <= 1e-6,
                "{x},{y} channel={c}: {} != {expected}",
                actual[c]
            );
            differs_from_gain_after_warp |=
                (expected - unshaded * gain(point.x, point.y)).abs() > 5e-6;
        }
    }
    assert!(
        differs_from_gain_after_warp,
        "fixture must distinguish the processing order"
    );
}

#[cfg(feature = "gpu")]
#[test]
fn headroom_measurements_compose_with_residual_flat_field() {
    use antitone::{
        flat_field::{FlatField, FlatFieldSettings},
        project::{Project, Save, Source, SourceId},
    };
    use std::sync::Arc;
    let file = source(
        Order::Little,
        vec![vignette(Order::Little, &[2, 8192, 8192])],
        false,
        false,
    );
    let scan = CapturedSource::open(file.path()).unwrap();
    let (context, queue) = gpu();
    let base = Calibration {
        dmin: DVec3::splat(0.7),
    };
    let region = antitone::raw::Rect::from([56, 56, 8, 8]);
    assert!(reference(&scan).sample([60, 60]).unwrap().max_element() > 1.);
    let measured =
        antitone::sampling::camera::reference(&scan, None, region, context, queue).unwrap();
    assert!(measured.max_element() > 1.);
    let estimated = antitone::flat_field::reference::estimate_from_light(
        context,
        queue,
        camera::camera_source(&scan).unwrap(),
        scan.area(),
        || false,
    )
    .unwrap();
    // Residual correction is normalized at the frame centre, not to an
    // absolute RGB target; the authored ramp is brighter at bottom right.
    assert!(
        (estimated.gain([32., 32.]).unwrap() - DVec3::ONE)
            .abs()
            .max_element()
            < 1e-12
    );
    let corrected =
        antitone::sampling::camera::reference(&scan, Some(&estimated), region, context, queue)
            .unwrap();
    assert!(corrected.cmplt(measured).all());
    let mut project = Project {
        input: InputSettings::negative(Calibration {
            dmin: DVec3::splat(0.7),
        }),
        ..Default::default()
    };
    let id = project
        .add_source(Source {
            id: SourceId(0),

            starting_ev: None,

            path: file.path().into(),

            repairs: Default::default(),
            adjustment_layers: Some(antitone::project::AdjustmentLayers::with_default_global()),
            orientation: Some(Default::default()),
            crop: None,
        })
        .unwrap();
    assert_eq!(
        project
            .image_recipe_for_capture(id, &scan, None)
            .unwrap()
            .neutral
            .input()
            .calibration()
            .unwrap(),
        base
    );
    let field =
        Arc::new(FlatField::from_nodes([0, 0, 64, 64], [2, 2], vec![DVec3::splat(3.); 4]).unwrap());
    *project.input.flat_field_mut().unwrap() = Some(FlatFieldSettings::new(
        project.source(id).unwrap().path.clone(),
        field.clone(),
    ));
    let recipe = project.image_recipe_for_capture(id, &scan, None).unwrap();
    assert_eq!(
        (base).validate().unwrap(),
        recipe.neutral.input().calibration().unwrap()
    );
    recipe.neutral.require_source(&scan).unwrap();
    assert_eq!(recipe.neutral.correction(), Some(&field));
    let directory = tempfile::tempdir().unwrap();
    let saved = directory.path().join("shaded.antitone");
    project.save(&saved, Save::New).unwrap();
    let reopened = Project::load(&saved).unwrap();
    assert_eq!(
        reopened.image_recipe_for_capture(id, &scan, None).unwrap(),
        recipe
    );
    let mut changed = reopened.clone();
    *changed.input.flat_field_mut().unwrap() = None;
    assert!(
        changed
            .image_recipe_for_capture(id, &scan, None)
            .unwrap()
            .neutral
            .correction()
            .is_none()
    );
    assert_eq!(recipe.neutral.correction(), Some(&field));
    let mut low_light = reopened;
    if let InputSettings::Film {
        interpretation: antitone::processing::FilmInterpretation::Negative { dmin, .. },
        ..
    } = &mut low_light.input
    {
        *dmin = Some(DVec3::splat(1. / 65535.));
    }
    serde_json::to_value(&low_light).unwrap();
}
