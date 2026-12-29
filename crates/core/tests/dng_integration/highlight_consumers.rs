use super::*;
use antitone::{
    export::{ExrPrecision, Overwrite},
    geometry::Composition,
    grade::GradingSnapshot,
};
use authored_export::{Format, Request};

#[test]
fn repaired_source_supplies_measurements_proxies_and_scene_linear_export() {
    let mut fixture = Fixture {
        signal: [3686, 4096, 4096],
        neutral: [(1, 2), (1, 1), (2, 3)],
        ..Default::default()
    };
    fixture.lists[2].push(Opcode::warp(&[[0.98, 0.015, 0., 0., 0., 0.]], [0.5, 0.5]));
    let file = fixture.write();
    let scan = CapturedSource::open(file.path()).unwrap();
    let (device, queue) = test_device();
    let renderer =
        pollster::block_on(crate::render_fixture::RenderFixture::new(&device, &queue)).unwrap();
    let context = renderer.evaluation();
    // Green and blue clip; red still measures the neutral highlight. Camera
    // consumers receive this light before any viewing transform is applied.
    let expected = DVec3::splat(2. * 3686. / 4096.) / DVec3::new(2., 1., 1.5);
    let measured = reference(&scan, None, [12, 12, 3, 3].into(), context, &queue).unwrap();
    assert!((measured - expected).abs().max_element() < 2e-6);
    let proxy = camera::proxy(context, &queue, &scan).unwrap();
    assert_eq!(proxy.dimensions(), [48, 46]);
    // Storage rounds the signed camera channels to binary16, never normalized u16.
    let encoded = expected
        .to_array()
        .map(|value| half::f16::from_f64(value).to_bits());
    assert!(!proxy.encoded().is_empty());
    assert!(proxy.encoded().iter().all(|pixel| *pixel == encoded));

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("highlight.exr");
    authored_export::write(
        &renderer,
        &device,
        &queue,
        Request {
            source: &scan,
            reference_ev: None,
            field: None,
            input: InputSettings::Digital {},
            baseline: Default::default(),
            grade: GradingSnapshot::new(vec![]).unwrap(),
            repairs: &[],
            composition: Composition::new(scan.area(), Default::default(), Default::default())
                .unwrap(),
            format: Format::Exr(ExrPrecision::Full),
            luts: Default::default(),
            calculation: None,
        },
        &path,
        Overwrite::Refuse,
    )
    .unwrap();
    let image = exr::prelude::read_first_flat_layer_from_file(path).unwrap();
    let expected =
        antitone::color::ap1_to_ap0() * scan.info().transforms.as_shot.unwrap() * expected;
    assert_eq!(image.layer_data.channel_data.list.len(), 3);
    for channel in &image.layer_data.channel_data.list {
        let c = match channel.name.to_string().as_str() {
            "R" => 0,
            "G" => 1,
            "B" => 2,
            _ => panic!("unexpected channel"),
        };
        let exr::prelude::FlatSamples::F32(values) = &channel.sample_data else {
            panic!("full f32 EXR expected")
        };
        assert!(!values.is_empty());
        for &value in values {
            assert!(
                (f64::from(value) - expected[c]).abs() < 6e-6,
                "GPU export must retain the analytic repaired camera colour"
            );
        }
    }
}
