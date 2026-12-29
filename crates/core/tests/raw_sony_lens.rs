#![cfg(all(feature = "raw", feature = "project", target_os = "macos"))]

#[cfg(all(feature = "gpu", feature = "export", feature = "ocio-reference"))]
#[path = "../../../tests/support/ocio.rs"]
mod ocio;
#[cfg(all(feature = "gpu", feature = "export", feature = "ocio-reference"))]
#[path = "../../../tests/support/reference_export.rs"]
mod reference_export;
#[cfg(all(feature = "gpu", feature = "export", feature = "ocio-reference"))]
use antitone::grade::GradeSettings;

use std::fs;

#[cfg(all(feature = "gpu", feature = "export", feature = "ocio-reference"))]
#[path = "../../../tests/support/output.rs"]
mod authored_export;
#[path = "../../../tests/support/sony_fixture.rs"]
mod fixture;
#[path = "../../../tests/support/fixture_path.rs"]
mod fixture_path;
#[cfg(all(feature = "gpu", feature = "export", feature = "ocio-reference"))]
#[path = "../../../tests/support/render_fixture.rs"]
mod render_fixture;
#[cfg(all(feature = "gpu", feature = "export", feature = "ocio-reference"))]
#[path = "../../../tests/support/working_precision.rs"]
mod working_precision;
use fixture::{Entry, Order, profile_tags, source};

#[cfg(feature = "gpu")]
use antitone::{
    evaluation::{CachePolicy, Context},
    gpu::{submission::Queue, test_device},
    photographic::camera,
    scan::CameraReference,
};
use antitone::{
    lens::EmbeddedLensGeometry,
    raw::capture::{self, Correction, Header, Samples},
    scan::CapturedSource,
};
use glam::DVec3;

#[path = "../../../tests/support/sony_vignetting_raw.rs"]
mod vignetting;

fn radial(header: &Header) -> Option<&EmbeddedLensGeometry> {
    match header.corrections.reconstructed.as_slice() {
        [Correction::Radial(lens)] => Some(lens),
        [] => None,
        _ => panic!("unexpected correction sequence"),
    }
}

#[cfg(feature = "gpu")]
fn gpu() -> &'static (Context, Queue) {
    static GPU: std::sync::OnceLock<(Context, Queue)> = std::sync::OnceLock::new();
    GPU.get_or_init(|| {
        let (device, queue) = test_device();
        (
            Context::new(&device, CachePolicy { generated_bytes: 0 }),
            queue,
        )
    })
}

#[cfg(feature = "gpu")]
fn reference(scan: &CapturedSource) -> CameraReference<'static> {
    let (context, queue) = gpu();
    CameraReference::new(scan, context, queue).unwrap()
}

#[test]
fn selected_raw_ifd_not_rendered_ifd_supplies_signed_coefficients_in_either_byte_order() {
    for order in [Order::Little, Order::Big] {
        let file = source(order, profile_tags(order), false, true);
        let bytes = fs::read(file.path()).unwrap();
        let header = capture::inspect(file.path()).unwrap();
        let lens = radial(&header).unwrap();
        let scales = DVec3::new(129. / 128., 1., 63. / 64.) * (15. / 16.);
        assert_eq!(lens.scale_knots().collect::<Vec<_>>(), [scales; 2]);
        assert!(
            lens.attenuation_knots().is_empty(),
            "decoy IFD contains a gain"
        );
        assert_eq!(fs::read(file.path()).unwrap(), bytes);
    }
}

#[test]
fn tiled_raw_selection_uses_the_offset_table_not_its_first_image_offset() {
    for order in [Order::Little, Order::Big] {
        let mut tags = profile_tags(order);
        tags.extend([
            (322, 4, order.long(32)),
            (323, 4, order.long(64)),
            (324, 4, [order.long(0), order.long(0)].concat()),
            (325, 4, [order.long(4096), order.long(4096)].concat()),
        ]);
        let file = source(order, tags, false, true);
        let header = capture::inspect(file.path()).unwrap();
        let scales = radial(&header).unwrap().scale_knots().collect::<Vec<_>>();
        assert_eq!(scales.len(), 2);
        assert!(scales.iter().all(|k| k.y == 15. / 16.));
    }
}

#[test]
fn optical_metadata_does_not_change_the_decoded_sensor_sites() {
    let order = Order::Little;
    let file = source(order, profile_tags(order), false, false);
    let plain_file = source(order, vec![], false, false);
    let tagged = capture::decode(file.path()).unwrap();
    let plain = capture::decode(plain_file.path()).unwrap();
    assert!(radial(tagged.header()).is_some());
    assert!(radial(plain.header()).is_none());
    let sites = |capture: &capture::Capture| match capture.samples() {
        Samples::Mosaic { sites, .. } => sites.to_vec(),
        _ => panic!("expected mosaic"),
    };
    let original = sites(&plain);
    assert_ne!(original[16 * 64 + 16], original[48 * 64 + 48]);
    assert_eq!(sites(&tagged), original);
}

#[test]
fn unavailable_flags_override_leftover_payloads_but_off_does_not() {
    let order = Order::Little;
    let tags = profile_tags(order)
        .into_iter()
        .map(|(tag, kind, data)| {
            if tag == 0x7034 || tag == 0x7036 {
                (tag, kind, order.short(255))
            } else {
                (tag, kind, data)
            }
        })
        .collect();
    let file = source(order, tags, false, false);
    assert!(radial(&capture::inspect(file.path()).unwrap()).is_none());

    let file = source(order, profile_tags(order), false, false);
    let header = capture::inspect(file.path()).unwrap();
    // profile_tags declares distortion switched off in the camera, not unavailable.
    assert!(radial(&header).unwrap().scale_knots().all(|k| k.y < 1.));
}

#[test]
fn unavailable_distortion_keeps_chromatic_correction_and_zero_profiles_have_no_effect() {
    let order = Order::Little;
    let tags = vec![
        (0x7036, 3, order.short(255)),
        (0x7037, 8, order.signed(&[0])),
        (0x7035, 8, order.signed(&[4, 100, 100, -100, -100])),
    ];
    let file = source(order, tags, false, false);
    let header = capture::inspect(file.path()).unwrap();
    let lens = radial(&header).unwrap();
    assert!(
        lens.scale_knots()
            .any(|k| k.x > 1. && k.y == 1. && k.z < 1.)
    );

    let file = source(
        order,
        vec![(0x7037, 8, order.signed(&[2, 0, 0]))],
        false,
        false,
    );
    assert!(radial(&capture::inspect(file.path()).unwrap()).is_none());
}

#[test]
fn ambiguous_raw_ifds_with_the_same_storage_do_not_choose_arbitrary_coefficients() {
    let order = Order::Little;
    let file = source(order, profile_tags(order), false, true);
    let mut bytes = std::fs::read(file.path()).unwrap();
    let short = |at| u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap());
    let first_count = short(8) as usize;
    let next = 10 + first_count * 12;
    let second = u32::from_le_bytes(bytes[next..next + 4].try_into().unwrap()) as usize;
    let first_strip = (0..first_count)
        .map(|i| 10 + i * 12)
        .find(|&at| short(at) == 273)
        .unwrap();
    let strip = bytes[first_strip + 8..first_strip + 12].to_vec();
    let count = short(second) as usize;
    for i in 0..count {
        let at = second + 2 + i * 12;
        let tag = u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap());
        if tag == 262 {
            bytes[at + 8..at + 10].copy_from_slice(&order.short(32803));
        }
        if tag == 273 {
            bytes[at + 8..at + 12].copy_from_slice(&strip);
        }
    }
    std::fs::write(file.path(), bytes).unwrap();
    assert!(capture::inspect(file.path()).is_err());
    assert!(capture::decode(file.path()).is_err());
}

#[test]
fn missing_data_and_converted_dng_do_not_inherit_rendered_or_sony_profiles() {
    for dng in [false, true] {
        let order = Order::Little;
        let tags = if dng { profile_tags(order) } else { vec![] };
        let file = source(order, tags, dng, true);
        assert!(radial(&capture::inspect(file.path()).unwrap()).is_none());
    }
}

#[test]
fn malformed_available_profiles_fail_inspection_and_decode() {
    let order = Order::Little;
    for tags in [
        vec![(0x7036, 4, order.long(0))],
        vec![(0x7037, 3, order.short(2))],
        vec![(0x7037, 8, order.signed(&[0; 18]))],
        vec![(0x7037, 8, order.signed(&[16, 0, 0]))],
        vec![
            (0x7037, 8, order.signed(&[2, 0, 0])),
            (0x7037, 8, order.signed(&[2, 0, 0])),
        ],
    ] {
        let file = source(order, tags, false, false);
        assert!(capture::inspect(file.path()).is_err());
        assert!(capture::decode(file.path()).is_err());
    }
}

// Separable Catmull-Rom weights evaluated independently of the shader's
// cubic Hermite form. The taps are clamped only at real sensor edges.
#[cfg(feature = "gpu")]
fn cubic_taps(at: f64) -> [(u32, f64); 4] {
    let t = at.fract();
    let weights = [
        -0.5 * t * (1. - t).powi(2),
        1. - 2.5 * t * t + 1.5 * t.powi(3),
        0.5 * t + 2. * t * t - 1.5 * t.powi(3),
        -0.5 * t * t * (1. - t),
    ];
    std::array::from_fn(|i| {
        (
            (at.floor() as i32 + i as i32 - 1).clamp(0, 63) as u32,
            weights[i],
        )
    })
}

#[cfg(feature = "gpu")]
#[test]
fn automatic_correction_samples_each_channel_at_its_own_inverse_position() {
    let order = Order::Little;
    let file = source(order, profile_tags(order), false, false);
    let plain_file = source(order, vec![], false, false);
    let scan = CapturedSource::open(file.path()).unwrap();
    assert_eq!(scan.area(), [0, 0, 64, 64].into());
    let corrected = reference(&scan);
    let repeated = reference(&scan);
    let original = reference(&CapturedSource::open(plain_file.path()).unwrap());
    let mut moved = false;
    for [x, y] in [[0, 0], [10, 20], [37, 41], [63, 63]] {
        let actual = corrected.sample([x, y]).unwrap();
        assert_eq!(actual, repeated.sample([x, y]).unwrap());
        for (c, factor) in [
            (129. / 128.) * (15. / 16.),
            15. / 16.,
            (63. / 64.) * (15. / 16.),
        ]
        .into_iter()
        .enumerate()
        {
            let sx = 31.5 + (f64::from(x) - 31.5) * factor;
            let sy = 31.5 + (f64::from(y) - 31.5) * factor;
            let mut expected = 0.;
            for (u, a) in cubic_taps(sx) {
                for (v, b) in cubic_taps(sy) {
                    expected += a * b * original.sample([u, v]).unwrap()[c];
                }
            }
            // The mapping is dyadic; allow a few f32 ulps for two cubic passes.
            assert!(
                (actual[c] - expected).abs() < 5e-7,
                "{x},{y} {c}: {actual:?} vs {expected}"
            );
            moved |= (actual[c] - original.sample([x, y]).unwrap()[c]).abs() > 0.001;
        }
    }
    assert!(
        moved,
        "the spatial fixture must distinguish correction from a no-op"
    );
}

#[cfg(feature = "gpu")]
#[test]
fn trimmed_lens_frame_keeps_original_coordinates_across_partial_reads() {
    let mut tags = profile_tags(Order::Little);
    tags.iter_mut().find(|tag| tag.0 == 0x7037).unwrap().2 = Order::Little.signed(&[2, 1024, 1024]);
    let file = source(Order::Little, tags, false, false);
    let scan = CapturedSource::open(file.path()).unwrap();
    let area = scan.area();
    assert_eq!(area, [3, 3, 58, 58].into());
    let (context, queue) = gpu();
    let light = camera::camera_source(&scan).unwrap();
    let read = |region: antitone::raw::Rect| {
        camera::read(
            context,
            queue,
            light.clone(),
            region,
            [region.width, region.height],
            || false,
        )
        .unwrap()
    };
    let complete = read(area);
    assert!(
        complete
            .iter()
            .all(|p| p[..3].iter().all(|&v| v > 0. && v <= 1.))
    );
    for offset in (0..area.height).step_by(17) {
        let strip = antitone::raw::Rect {
            y: area.y + offset,
            height: 17.min(area.height - offset),
            ..area
        };
        let start = (offset * area.width) as usize;
        assert_eq!(
            read(strip),
            complete[start..start + (area.width * strip.height) as usize]
        );
    }
}

#[cfg(feature = "gpu")]
#[test]
fn original_measurements_retain_continuous_light_after_lens_reconstruction() {
    let file = source(Order::Little, profile_tags(Order::Little), false, false);
    let scan = CapturedSource::open(file.path()).unwrap();
    let (context, queue) = gpu();
    let camera = reference(&scan);
    let mut fractional = false;
    for [x, y] in [[10, 20], [31, 40]] {
        let light = camera.sample([x, y]).unwrap();
        fractional |= light.to_array().into_iter().any(|v| {
            let code = v * 65535.;
            (code - code.round()).abs() > 0.1
        });
        let measured =
            antitone::sampling::camera::reference(&scan, None, [x, y, 1, 1].into(), context, queue)
                .unwrap();
        assert_eq!(measured, light);
    }
    assert!(fractional, "a quantized RGB16 raster must not pass");
}

#[cfg(feature = "gpu")]
#[test]
fn resampled_measurements_accept_finite_developed_samples_from_clipped_sensor_sites() {
    let file = source(Order::Little, profile_tags(Order::Little), false, false);
    let mut bytes = fs::read(file.path()).unwrap();
    let count = u16::from_le_bytes(bytes[8..10].try_into().unwrap()) as usize;
    let entry = (0..count)
        .map(|i| 10 + 12 * i)
        .find(|&i| u16::from_le_bytes(bytes[i..i + 2].try_into().unwrap()) == 273)
        .unwrap();
    let offset = u32::from_le_bytes(bytes[entry + 8..entry + 12].try_into().unwrap()) as usize;
    let site = offset + 2 * (21 * 64 + 12);
    bytes[site..site + 2].copy_from_slice(&16383u16.to_le_bytes());
    fs::write(file.path(), bytes).unwrap();
    let scan = CapturedSource::open(file.path()).unwrap();
    let (context, queue) = gpu();
    let expected = reference(&scan).sample([10, 20]).unwrap();
    assert!(expected.max_element() < 1.);
    let measured =
        antitone::sampling::camera::reference(&scan, None, [10, 20, 1, 1].into(), context, queue)
            .unwrap();
    assert_eq!(measured, expected);
}

#[cfg(feature = "project")]
#[test]
fn save_open_preserves_the_grade_and_uses_current_lens_development() {
    use antitone::{
        flat_field::{FlatField, FlatFieldSettings},
        project::{Project, Save, Source, SourceId},
    };
    use std::sync::Arc;
    let file = source(Order::Little, profile_tags(Order::Little), false, false);
    let mut changed = profile_tags(Order::Little);
    changed.iter_mut().find(|tag| tag.0 == 0x7037).unwrap().2 =
        Order::Little.signed(&[2, -512, -512]);
    let other_file = source(Order::Little, changed, false, false);
    let scan = CapturedSource::open(file.path()).unwrap();
    let other = CapturedSource::open(other_file.path()).unwrap();
    let scales = |scan: &CapturedSource| {
        radial(scan.capture().header())
            .unwrap()
            .scale_knots()
            .collect::<Vec<_>>()
    };
    assert_ne!(scales(&scan), scales(&other));
    assert_eq!(
        scan.info(),
        other.info(),
        "lens coefficients are not saved photographic choices"
    );
    let mut project = Project {
        input: antitone::processing::InputSettings::negative(antitone::processing::Calibration {
            dmin: DVec3::splat(0.7),
        }),
        ..Default::default()
    };
    let id = project
        .add_source(Source {
            id: SourceId(0),

            starting_ev: None,

            path: file.path().into(),

            orientation: Some(Default::default()),
            crop: None,
            repairs: Default::default(),
            adjustment_layers: Some(antitone::project::AdjustmentLayers::with_default_global()),
        })
        .unwrap();
    let map = Arc::new(
        FlatField::from_nodes(
            [
                scan.area().x,
                scan.area().y,
                scan.area().width,
                scan.area().height,
            ],
            [2, 2],
            vec![DVec3::ONE; 4],
        )
        .unwrap(),
    );
    let field = FlatFieldSettings::new(project.source(id).unwrap().path.clone(), map.clone());
    *project.input.flat_field_mut().unwrap() = Some(field);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("sony.antitone");
    project.save(&path, Save::New).unwrap();
    let reopened = Project::load(&path).unwrap();
    serde_json::to_value(&reopened).unwrap();
    let recipe = reopened.image_recipe_for_capture(id, &scan, None).unwrap();
    assert_eq!(
        recipe,
        project.image_recipe_for_capture(id, &scan, None).unwrap()
    );
    recipe.neutral.require_source(&scan).unwrap();
    assert!(recipe.neutral.require_source(&other).is_err());
    let mut different = recipe.neutral.clone();
    let mut info = different.binding.info().clone();
    info.transforms.unity *= 2.;
    different.binding = antitone::image_recipe::SourceBinding::from_file(info, file.path());
    assert!(different.require_source(&scan).is_err());
}

#[cfg(all(feature = "gpu", feature = "export", feature = "ocio-reference"))]
#[test]
fn corrected_tiff_and_ap0_exr_match_scalar_original_samples_with_and_without_flat_field() {
    use antitone::{
        adjustment_layers::AdjustmentLayerPipeline,
        export::{ExrPrecision, Overwrite},
        flat_field::FlatField,
        geometry::{Composition, Orientation},
        grade::GradingSnapshot,
        photographic::stages::flat_field::GpuFlatField,
        processing::{Calibration, FilmBaseline, InputSettings},
        rendering::OutputTarget,
    };
    use authored_export::Format;
    use exr::prelude::{FlatSamples, read_first_flat_layer_from_file};
    use std::sync::Arc;
    let (device, queue, renderer) = pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) =
            antitone::gpu::submission::request_device(&adapter, &Default::default())
                .await
                .unwrap();
        let renderer = crate::render_fixture::RenderFixture::new(&device, &queue)
            .await
            .unwrap();
        (device, queue, renderer)
    });
    let directory = tempfile::tempdir().unwrap();
    for (shading, flat) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut tags = profile_tags(Order::Little);
        if shading {
            tags.push((0x7032, 8, Order::Little.signed(&[2, 8192, 8192])));
        }
        let file = source(Order::Little, tags, false, false);
        let scan = CapturedSource::open(file.path()).unwrap();
        let camera = CameraReference::new(&scan, renderer.evaluation(), &queue).unwrap();
        let map = flat.then(|| {
            Arc::new(
                FlatField::from_nodes(
                    [
                        scan.area().x,
                        scan.area().y,
                        scan.area().width,
                        scan.area().height,
                    ],
                    [2, 2],
                    vec![DVec3::new(0.9, 1.1, 1.2); 4],
                )
                .unwrap(),
            )
        });
        let field = map
            .clone()
            .map(|map| Arc::new(GpuFlatField::new(&device, map).unwrap()));
        let calibration = Calibration {
            dmin: DVec3::splat(0.7),
        };
        let roll = FilmBaseline::default();
        let grade = GradingSnapshot::new(
            std::iter::once(antitone::adjustment_layers::AdjustmentLayer::global(
                GradeSettings {
                    tone: antitone::grade::ToneSettings {
                        contrast: 1.1,
                        ..Default::default()
                    },
                    ..Default::default()
                },
            ))
            .chain(Vec::new())
            .collect(),
        )
        .unwrap();
        let composition =
            Composition::new(scan.area(), Orientation::default(), Orientation::default()).unwrap();
        let input = InputSettings::negative((calibration).validate().unwrap());
        let scalar =
            AdjustmentLayerPipeline::new(&input, roll, grade.clone(), scan.info().transforms.unity)
                .unwrap();
        for format in [
            Format::Tiff(OutputTarget::Srgb),
            Format::Exr(ExrPrecision::Full),
        ] {
            let actual = directory.path().join("gpu-output");
            let expected = directory.path().join("scalar-output");
            authored_export::write(
                &renderer,
                &device,
                &queue,
                authored_export::Request {
                    source: &scan,
                    reference_ev: None,
                    field: field.clone(),
                    input: input.clone(),
                    baseline: roll,
                    grade: grade.clone(),
                    repairs: &[],
                    composition,
                    calculation: None,
                    format,
                    luts: Default::default(),
                },
                &actual,
                Overwrite::Confirmed,
            )
            .unwrap();
            match format {
                Format::Tiff(target) => {
                    crate::reference_export::tiff_composed(
                        &expected,
                        composition,
                        target,
                        Overwrite::Confirmed,
                        |x, y| {
                            let camera = camera.corrected(map.as_deref(), [x, y])?;
                            scalar.apply(camera, [x, y]).map(|p| p.rgb)
                        },
                    )
                    .unwrap();
                    let decode = |path| {
                        let mut decoder =
                            tiff::decoder::Decoder::new(fs::File::open(path).unwrap()).unwrap();
                        assert_eq!(decoder.dimensions().unwrap(), (64, 64));
                        let tiff::decoder::DecodingResult::U16(values) =
                            decoder.read_image().unwrap()
                        else {
                            panic!("not RGB16")
                        };
                        values
                    };
                    assert!(
                        decode(&actual)
                            .iter()
                            .zip(decode(&expected))
                            .all(|(a, b)| a.abs_diff(b) <= 1)
                    );
                }
                Format::Exr(precision) => {
                    crate::reference_export::exr_composed(
                        &expected,
                        composition,
                        precision,
                        Overwrite::Confirmed,
                        |x, y| {
                            let camera = camera.corrected(map.as_deref(), [x, y])?;
                            scalar.apply(camera, [x, y]).map(|p| p.rgb)
                        },
                    )
                    .unwrap();
                    let actual = read_first_flat_layer_from_file(actual).unwrap();
                    let expected = read_first_flat_layer_from_file(expected).unwrap();
                    assert_eq!(actual.layer_data.size, expected.layer_data.size);
                    for (a, b) in actual
                        .layer_data
                        .channel_data
                        .list
                        .iter()
                        .zip(&expected.layer_data.channel_data.list)
                    {
                        assert_eq!(a.name, b.name);
                        let (FlatSamples::F32(a), FlatSamples::F32(b)) =
                            (&a.sample_data, &b.sample_data)
                        else {
                            panic!("not full precision")
                        };
                        assert_eq!(a.len(), b.len());
                        for (&a, &b) in a.iter().zip(b) {
                            let expected = b as f64;
                            assert!(
                                (a as f64 - expected).abs()
                                    <= working_precision::allowance(expected)
                                        + f32::EPSILON as f64 * expected.abs(),
                                "flat={flat}: actual={a} expected={expected}"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn oriented_sources_seed_composition_and_keep_native_rasters() {
    use antitone::geometry::{
        Orientation,
        QuarterTurns::{One, Three, Two},
    };
    for (orientation, turns, flip_horizontal) in [
        (3u16, Two, false),
        (5, One, true),
        (6, One, false),
        (7, Three, true),
        (8, Three, false),
    ] {
        let seed = Orientation {
            turns,
            flip_horizontal,
            flip_vertical: false,
        };
        for dng in [false, true] {
            let native = fixture::source(Order::Little, vec![], dng, false);
            let oriented = fixture::source_oriented(Order::Little, vec![], dng, false, orientation);
            let plain = capture::decode(native.path()).unwrap();
            let rotated = capture::decode(oriented.path()).unwrap();
            let orientation_of = |image: &capture::Capture| {
                antitone::raw::photo_orientation_from_libraw_flip(
                    image.header().capture_flip().unwrap(),
                )
                .unwrap()
            };
            assert_eq!(orientation_of(&plain), Orientation::default());
            assert_eq!(
                orientation_of(&rotated),
                seed,
                "orientation {orientation} dng={dng}"
            );
            assert_eq!(
                plain.header().developed_area(),
                rotated.header().developed_area()
            );
            let (Samples::Mosaic { sites: a, .. }, Samples::Mosaic { sites: b, .. }) =
                (plain.samples(), rotated.samples())
            else {
                panic!("expected mosaic")
            };
            assert_eq!(a, b, "orientation {orientation} dng={dng}");
            #[cfg(feature = "gpu")]
            {
                let pixels = |file: &fixture_path::FixturePath| {
                    let source = CapturedSource::open(file.path()).unwrap();
                    let light = camera::camera_source(&source).unwrap();
                    let area = source.area();
                    let (context, queue) = gpu();
                    camera::read(
                        context,
                        queue,
                        light,
                        area,
                        [area.width, area.height],
                        || false,
                    )
                    .unwrap()
                };
                assert_eq!(
                    pixels(&native),
                    pixels(&oriented),
                    "orientation {orientation} dng={dng}"
                );
            }
        }
    }
}
