use super::*;
use crate::adjustment_layers::AdjustmentLayer;
use crate::color::Balance;
use crate::grade::GradeSettings;
use crate::grade::GradingSnapshot;
use crate::photographic::graph::authoring::{Assembly, SourceImages};
use crate::photographic::stages::grading::Grading;
use crate::photographic::stages::interpretation::InputTransform;
use crate::processing::Calibration;
use crate::processing::InputInterpretation;
use crate::processing::NegativeInput;
use crate::processing::{FilmBaseline, Response};
use glam::{DMat3, DVec3};

#[test]
fn native_and_working_identity_use_captured_values_not_uniform_packing() {
    let input = crate::processing::InputInterpretation::Film(
        crate::processing::FilmInterpretation::Negative {
            dmin: Some(DVec3::splat(0.8)),
            response: Response::film(),
            gamma: 0.75,
            gamma_balance: Default::default(),
        },
    );
    let capture =
        |input| Interpretation::Program(InputTransform::new(input, DMat3::IDENTITY).unwrap());
    let original = capture(input);
    let mut changed = input;
    if let crate::processing::InputInterpretation::Film(
        crate::processing::FilmInterpretation::Negative { gamma, .. },
    ) = &mut changed
    {
        *gamma = gamma.next_up();
    }
    let a = Native::signed(original.clone()).unwrap();
    let b = Native::signed(capture(changed)).unwrap();
    assert!(
        a.function().bindings == b.function().bindings,
        "control must collide in packed native constants"
    );
    assert_ne!(a.key(), b.key());
    assert_eq!(a.key(), Native::signed(capture(input)).unwrap().key());

    let matrix = DMat3::IDENTITY;
    let other_matrix = DMat3::from_diagonal(DVec3::new(1.2, 1., 1.));
    let other_program = Interpretation::Program(InputTransform::new(input, other_matrix).unwrap());
    let rendered = Native::for_rendering(original.clone()).unwrap();
    let other_camera = Native::for_rendering(other_program.clone()).unwrap();
    assert_ne!(a.key(), rendered.key());
    assert_eq!(rendered.key(), other_camera.key());
    assert_ne!(
        Working::new(original.clone(), matrix).unwrap().key(),
        Working::new(other_program, other_matrix).unwrap().key(),
    );

    let mut changed = matrix;
    changed.x_axis.x = changed.x_axis.x.next_up();
    let a = Working::new(original.clone(), matrix).unwrap();
    let b = Working::new(original, changed).unwrap();
    assert!(
        a.function().bindings == b.function().bindings,
        "control must collide in packed camera constants"
    );
    assert_ne!(a.key(), b.key());
    assert_eq!(a.key(), Working::new(capture(input), matrix).unwrap().key());
}

#[test]
fn repair_dag_provenance_is_described_without_pixels_and_rejects_mixed_interpretations() {
    use crate::dust_repair::{Repair, RepairId, RepairMask, RepairOrigin};
    use crate::{evaluation as e, photographic::stages::healing::operation as definition};
    struct Unread;
    impl e::Source for Unread {
        fn domain(&self) -> e::Domain {
            e::Domain {
                bounds: Some(e::CellRegion::new([0, 0], [128, 128])),
                grid: e::Grid::axis_aligned([0.; 2], [1.; 2]),
            }
        }
        fn read(&self, _: e::CellRegion) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
            panic!("provenance inspection must not acquire pixels")
        }
    }
    let source = e::source(Arc::new(Unread));
    let program = InputTransform::new(InputInterpretation::Digital, DMat3::IDENTITY).unwrap();
    let neutral = |program: &InputTransform| {
        let camera = camera_image(source.clone(), None, Mapping::Originals);
        interpret_camera(
            camera,
            Interpretation::Program(program.clone()),
            program.matrix(),
        )
        .unwrap()
    };
    let base = neutral(&program);
    let support = RepairMask::new([30, 30], [3, 3], vec![true; 9]).unwrap();
    let repaired = definition::compose(
        base.clone(),
        &[Repair {
            id: RepairId(1),
            origin: RepairOrigin::Manual,
            mask: support.clone(),
            offset: [32, 0],
        }],
    )
    .unwrap();
    assert_eq!(
        repaired.inputs().len(),
        2,
        "the control must not be a unary graph"
    );
    assert_eq!(input_transform(&repaired).unwrap(), Some(program));
    assert!(authoring::has_correction(&repaired, None));
    let changed = InputTransform::new(InputInterpretation::Digital, DMat3::IDENTITY * 2.).unwrap();
    let foreign_heal = definition::healing_image(
        &neutral(&changed),
        &Repair {
            id: RepairId(2),
            origin: RepairOrigin::Manual,
            mask: support.clone(),
            offset: [32, 0],
        },
    )
    .unwrap();
    assert!(
        authoring::has_correction(&foreign_heal, None),
        "lowered CPU dependencies must still describe their correction choice without acquiring pixels"
    );
    let foreign_repair =
        definition::compose_images(base.clone(), vec![(support.clone(), foreign_heal)]).unwrap();
    assert!(
        input_transform(&foreign_repair).is_err(),
        "a lowered whole CPU value must retain its upstream interpretation facts"
    );
    let conflicting = definition::compose_images(base, vec![(support, neutral(&changed))]).unwrap();
    assert!(
        input_transform(&conflicting).is_err(),
        "one photographic input must not claim conflicting branch interpretations"
    );
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Scale(DVec3);

impl Scale {
    fn compose(&self, image: Value) -> Result<Value, Error> {
        Ok(pointwise(
            image,
            Function::new(
                r#"
@group(0) @binding(18)
var<uniform> assembly_scale: vec4f;

fn scale_assembly_input(pixel: vec4f, position: vec2f) -> vec4f {
    return vec4f(pixel.rgb * assembly_scale.rgb, pixel.a);
}
"#,
                "scale_assembly_input",
            )
            .with_uniform(18, &self.0.as_vec3().extend(0.)),
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Square;

impl Square {
    fn compose(&self, image: Value) -> Result<Value, Error> {
        Ok(pointwise(
            image,
            Function::new(
                "fn square_assembly_input(pixel: vec4f, position: vec2f) -> vec4f { return vec4f(pixel.rgb * pixel.rgb, pixel.a); }",
                "square_assembly_input",
            ),
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct FootprintScale;

impl FootprintScale {
    fn compose(&self, image: Value) -> Result<Value, Error> {
        Scale(DVec3::splat(image.domain().grid.pitch[0])).compose(image)
    }
}

struct Pixels {
    domain: Domain,
    values: Vec<[f32; 4]>,
}

impl Source for Pixels {
    fn domain(&self) -> Domain {
        self.domain
    }

    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
        Ok((region.x..region.right())
            .map(|x| self.values[(x - self.domain.finite().unwrap().x) as usize])
            .collect())
    }
}

fn read(context: &Context, queue: &crate::gpu::submission::Queue, image: Value) -> Vec<DVec3> {
    let request = context
        .request(
            image.clone(),
            Region {
                bounds: image.domain().finite().unwrap(),
                grid: image.domain().grid,
            },
            Tiling { tile: [2, 1] },
        )
        .unwrap();
    let mut result = Vec::new();
    context
        .read(
            queue,
            &request,
            || false,
            |_, pixels| {
                for pixel in pixels {
                    assert_eq!(
                        pixel[3], 0.,
                        "assembly must preserve interpretation metadata"
                    );
                    result.push(DVec3::new(
                        pixel[0] as f64,
                        pixel[1] as f64,
                        pixel[2] as f64,
                    ));
                }
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
    result
}

fn close(actual: DVec3, expected: DVec3) {
    assert!(
        (actual - expected).abs().max_element() < 2e-5 * expected.abs().max_element().max(1.),
        "{actual:?} != {expected:?}"
    );
}

#[test]
fn project_contrast_follows_photo_exposure_even_when_the_photo_stack_is_empty_or_masked() {
    use crate::{
        adjustment_layers::AdjustmentLayerCoverage, geometry::SourcePoint, grade::ToneSettings,
    };

    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let area = [0, 0, 2, 1].into();
    let grey = 0.18;
    let input = source(Arc::new(Pixels {
        domain: Domain {
            bounds: Some(CellRegion::new([0; 2], [2, 1])),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        },
        values: vec![[0.09, 0.09, 0.09, 0.]; 2],
    }));
    let photo = AdjustmentLayer {
        mask: AdjustmentLayerCoverage::Linear {
            start: SourcePoint([0.5, 0.5]),
            end: SourcePoint([1.5, 0.5]),
        },
        ..AdjustmentLayer::global(GradeSettings {
            exposure: 1.,
            ..Default::default()
        })
    };
    let project = GradeSettings {
        tone: ToneSettings {
            contrast: 2.,
            pivot: grey,
            ..Default::default()
        },
        ..Default::default()
    };
    // A contrast slope of two squares the ratio to middle grey. Only the
    // exposed pixel reaches the pivot; reversing the order would give 0.09.
    for (layers, right) in [(vec![], grey / 4.), (vec![photo], grey)] {
        let snapshot = GradingSnapshot::new(layers)
            .unwrap()
            .with_project_grade(project)
            .unwrap();
        let grading =
            Grading::new(&device.limits(), FilmBaseline::default(), snapshot, area).unwrap();
        let image = grading.compose(input.clone()).unwrap();
        let actual = read(renderer.evaluation(), &queue, image);
        close(actual[0], DVec3::splat(grey / 4.));
        close(actual[1], DVec3::splat(right));
    }
}

#[test]
fn original_endpoints_preserve_interpretation_and_order_post_grade_operations() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let context = renderer.evaluation();
    let area = crate::geometry::SourceRegion::from([21, 17, 4, 1]);
    let domain = Domain {
        bounds: Some(crate::geometry::cell_region(area).unwrap()),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    };
    let camera = [
        DVec3::new(0.125, 0.25, 0.5),
        DVec3::new(1., 0.5, 0.125),
        DVec3::new(1. / 64., 1. / 128., 1. / 32.),
        DVec3::new(1.5, 1.25, 1.),
    ];
    let codes = source(Arc::new(Pixels {
        domain,
        values: camera
            .iter()
            .map(|p| (*p * 65535.).as_vec3().extend(0.).to_array())
            .collect(),
    }));
    let normalized = source(Arc::new(Pixels {
        domain,
        values: camera
            .iter()
            .map(|p| p.as_vec3().extend(0.).to_array())
            .collect(),
    }));
    let negative = NegativeInput {
        calibration: Calibration {
            dmin: DVec3::new(0.7, 0.6, 0.5),
        },
        gamma: 1.,
        gamma_balance: Balance::default(),
        response: Response {
            toe: 1.,
            shoulder: 0.,
        },
    };
    let matrix = DMat3::from_cols_array(&[1.2, 0.1, -0.1, 0.05, 0.9, 0.05, -0.1, 0.1, 1.1]);
    let program = InputTransform::new(negative, matrix).unwrap();
    let roll = FilmBaseline {
        exposure: 1.,
        ..Default::default()
    };
    let layers = GradingSnapshot::new(vec![AdjustmentLayer::global(GradeSettings {
        exposure: -2.,
        ..Default::default()
    })])
    .unwrap();
    let grade = Arc::new(Grading::new(&device.limits(), roll, layers.clone(), area).unwrap());
    let images = SourceImages::from_codes(
        codes,
        None,
        Mapping::Originals,
        matrix,
        true,
        Interpretation::Program(program.clone()),
    )
    .unwrap();

    // Gamma-one, unshaped inversion reduces to a ratio, and the two exposures give 2 × ¼.
    // This fixture checks operation placement without a second photographic evaluator.
    let divisor = (10_f64.powf(0.15) - 1.) * 6.942004590872447 / 0.18;
    let native_response =
        |sensor: DVec3| (negative.calibration.dmin / sensor - DVec3::ONE) / divisor;
    let grade_gain = 0.5;
    let scale = Scale(DVec3::new(0.75, 1.25, 0.9));
    let effects = {
        let square = Square;
        crate::photographic::graph::authoring::Assembly::authored(move |mut image, output| {
            image = square.compose(image)?;
            image = scale.compose(image)?;
            if let Some(output) = output {
                image = output.compose(image)?;
            }
            Ok(image)
        })
    };
    let fixture = Assembly {
        grading: Some(grade.for_grid(0)),
        ..effects
    };
    let prefix = images.unrepaired.clone();
    let graph = fixture.photograph(images, Mapping::Originals).unwrap();
    let native = native_image(normalized, Interpretation::Program(program)).unwrap();
    let actual = read(context, &queue, graph.processed);
    let neutral = read(context, &queue, prefix);
    let native = read(context, &queue, native);
    let mut sensitivity: f64 = 0.;
    let mut saw_black_cutoff = false;
    for (index, input) in camera.into_iter().enumerate() {
        let signed_response = native_response(input);
        let working = if signed_response.min_element() < 0. {
            saw_black_cutoff |= signed_response.max_element() > 0.;
            DVec3::ZERO
        } else {
            matrix * signed_response
        };
        let graded = working * grade_gain;
        let expected = graded * graded * scale.0;
        close(actual[index], expected);
        close(neutral[index], working);
        close(native[index], native_response(input));
        sensitivity = sensitivity.max(
            (expected - working * working * grade_gain * scale.0)
                .abs()
                .max_element(),
        );
    }
    assert!(
        saw_black_cutoff,
        "the fixture must exercise below-black input"
    );
    assert!(
        sensitivity > 0.05,
        "the fixture must detect squaring before the grade"
    );
}

#[test]
fn filtered_output_keeps_upstream_nodes_and_explicit_reconstruction_order() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let domain = Domain {
        bounds: Some([0, 0, 4, 1].into()),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    };
    let values = [0.125, 0.5, 1., 4.];
    let input = source(Arc::new(Pixels {
        domain,
        values: values.map(|v| [v, v, v, 0.]).to_vec(),
    }));
    let grading = Grading::new(
        &device.limits(),
        FilmBaseline {
            exposure: 1.,
            ..Default::default()
        },
        GradingSnapshot::new(vec![AdjustmentLayer::global(GradeSettings {
            exposure: -2.,
            ..Default::default()
        })])
        .unwrap(),
        crate::geometry::source_region(domain.finite().unwrap()).unwrap(),
    )
    .unwrap();
    let effects = {
        let footprint_scale = FootprintScale;
        crate::photographic::graph::authoring::Assembly::authored(move |mut image, output| {
            if let Some(output) = output {
                image = output.compose(image)?;
            }
            image = footprint_scale.compose(image)?;
            Ok(image)
        })
    };
    let upstream = DVec3::new(0.75, 1.25, 0.9);
    let input = Square.compose(input).unwrap();
    let input = Scale(upstream).compose(input).unwrap();
    let output = PresentationMapping {
        domain: Domain {
            bounds: Some([0, 0, 2, 1].into()),
            grid: Grid::axis_aligned([0.; 2], [2., 1.]),
        },
        scale: [2., 1.],
    };
    let graded = grading.compose(input).unwrap();
    assert!(
        graded.domain().same_grid(domain),
        "grading retains its supplied native grid"
    );
    let prefix = read(renderer.evaluation(), &queue, graded.clone());
    for (value, original) in prefix.into_iter().zip(values) {
        close(value, upstream * f64::from(original).powi(2) * 0.5);
    }
    let image = effects.processed(graded, Some(output)).unwrap();
    assert!(image.domain().same_grid(output.domain));
    let actual = read(renderer.evaluation(), &queue, image);
    for (pair, actual) in values.as_chunks::<2>().0.iter().zip(actual) {
        // Squaring precedes averaging, so the result contains the mean of squares,
        // not the square of the mean. Roll/layer gain is 2 × 1/4; the final
        // footprint-aware effect sees pitch2, rather than native pitch1.
        close(
            actual,
            upstream * (f64::from(pair[0]).powi(2) + f64::from(pair[1]).powi(2)) * 0.5,
        );
    }
}

#[test]
fn recipe_operations_preserve_original_order_and_explicit_view_reconstruction_before_grain() {
    let input = crate::evaluation::borrowed_input(Domain {
        bounds: Some(CellRegion::new([0; 2], [80, 64])),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    });
    let film = crate::photographic::stages::grain::GrainPreset::ThirtyFiveMm.settings();
    let halo = crate::photographic::stages::halation::HalationSettings {
        enabled: true,
        ..Default::default()
    };
    let response = film.parameters([80, 64]).unwrap().unwrap();
    let halo = halo.parameters([80, 64]).unwrap().unwrap();
    let definition = Assembly {
        grain: Some(response),
        halation: Some(halo),
        seed: 17,
        ..Default::default()
    };
    let mtf = crate::gaussian::operation::blur(input.clone(), response.image_mtf_sigma).unwrap();
    let halated = halo.compose(mtf).unwrap();
    let original = response.grain().compose(halated.clone(), 17);
    assert!(
        definition
            .processed(input.clone(), None)
            .unwrap()
            .same_definition(&original)
    );

    let output = PresentationMapping {
        domain: Domain {
            bounds: Some(CellRegion::new([0; 2], [8, 4])),
            grid: Grid::axis_aligned([0.; 2], [10., 16.]),
        },
        scale: [10., 16.],
    };
    let reconstructed = output.compose(halated).unwrap();
    let expected = response.grain().compose(reconstructed, 17);
    let actual = definition.processed(input, Some(output)).unwrap();
    assert!(actual.same_definition(&expected));
    assert!(
        !actual.same_definition(&output.compose(original).unwrap()),
        "original-cell grain followed by reduction is a different calculation"
    );
}
