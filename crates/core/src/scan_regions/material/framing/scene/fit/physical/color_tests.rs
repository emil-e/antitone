use super::super::tests::fixture;
use super::tests::geometry;
use super::*;

// Deliberately varied sensor RGB, not literal stock profiles or an accepted-colour list.
const BASES: [[f32; 3]; 8] = [
    [50000., 50000., 50000.],
    [45000., 20000., 11000.],
    [35000., 14000., 35000.],
    [12000., 35000., 16000.],
    [21000., 27000., 43000.],
    [31000., 17000., 23000.],
    [125000.25, 87500.5, 262140.5],
    [0.5, 0.25, 0.125],
];

fn coloured_roll(base: [f32; 3], blank_target: bool) -> (Vec<Capture>, Scene) {
    let mut captures = vec![];
    for index in 0..4 {
        let (mut capture, _, _) = fixture([64, 48], [8., 56., 6., 42.], None, true);
        for y in 0..48 {
            for x in 0..64 {
                let picture = (8..56).contains(&x) && (6..42).contains(&y);
                capture.rgb[y * 64 + x] = if picture && !(blank_target && index == 3) {
                    base.map(|value| value * 0.4)
                } else {
                    base
                };
            }
        }
        captures.push(capture);
    }
    let model = RollModel::fit(&captures).unwrap();
    let scene = Scene::fit(&captures, &model);
    (captures, scene)
}

pub(super) fn fitted_coloured_roll(base: [f32; 3]) -> (Vec<Capture>, Scene, Template) {
    let (captures, scene) = coloured_roll(base, false);
    let roles: Vec<_> = captures
        .iter()
        .map(|capture| scene.roles(capture))
        .collect();
    let frames: Vec<_> = (0..3)
        .map(|index| (index, geometry(captures[index].size, [8., 56., 6., 42.])))
        .collect();
    let template = Template::fit(&scene, &captures, &roles, &frames).unwrap();
    (captures, scene, template)
}

#[test]
fn roll_learned_base_colour_does_not_impose_orange_neutral_or_catalogue_hues() {
    for base in BASES {
        let (_, _, template) = fitted_coloured_roll(base);
        assert!(!template.donors.contains(&3));
        for exterior in template.exterior {
            let exterior = exterior.expect("all donor sides expose authored base");
            assert!(exterior.samples > 0);
            for (channel, value) in base.into_iter().enumerate() {
                assert!((exterior.mean[channel] - f64::from(value).log2()).abs() < 1e-12);
            }
        }
    }
}

#[test]
fn native_observation_qualifies_coloured_picture_edges_but_not_uniform_base() {
    for base in BASES {
        for blank in [false, true] {
            let (captures, scene) = coloured_roll(base, blank);
            let capture = &captures[3];
            let frame = geometry(capture.size, [8., 56., 6., 42.]);
            let native = Areas {
                picture_geometry: Some(frame.clone()),
                picture_observed: [true; 4],
                ..Areas::default()
            };
            let observed = observe_native(&scene, capture, &scene.roles(capture), &native);
            assert_eq!(observed.map(|f| f.sides), (!blank).then_some(frame.sides));
        }
    }
}
