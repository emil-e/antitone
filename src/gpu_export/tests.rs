use super::*;

pub(crate) fn context() -> (
    wgpu::Device,
    crate::gpu::submission::Queue,
    Arc<RenderFixture>,
) {
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let renderer = RenderFixture::new(&device, &queue).await.unwrap();
        (device, queue, renderer)
    })
}

#[cfg(target_os = "macos")]
pub(crate) fn exr_pixels(path: &Path) -> Vec<[f32; 3]> {
    use exr::prelude::{FlatSamples, read_first_flat_layer_from_file};
    let image = read_first_flat_layer_from_file(path).unwrap();
    let mut pixels = vec![[0.; 3]; image.layer_data.size.0 * image.layer_data.size.1];
    for channel in &image.layer_data.channel_data.list {
        let c = match channel.name.to_string().as_str() {
            "R" => 0,
            "G" => 1,
            "B" => 2,
            _ => panic!("unexpected channel"),
        };
        match &channel.sample_data {
            FlatSamples::F16(values) => {
                for (p, v) in pixels.iter_mut().zip(values) {
                    p[c] = v.to_f32();
                }
            }
            FlatSamples::F32(values) => {
                for (p, v) in pixels.iter_mut().zip(values) {
                    p[c] = *v;
                }
            }
            _ => panic!("unexpected EXR sample type"),
        }
    }
    pixels
}

#[cfg(target_os = "macos")]
pub(crate) fn tiff_pixels(path: &Path) -> Vec<u16> {
    let mut decoder = tiff::decoder::Decoder::new(std::fs::File::open(path).unwrap()).unwrap();
    match decoder.read_image().unwrap() {
        tiff::decoder::DecodingResult::U16(values) => values,
        _ => panic!("expected RGB16"),
    }
}

#[cfg(target_os = "macos")]
#[test]
fn renderer_exports_exact_rotated_tiff_and_both_exr_precisions_and_stops_safely() {
    use crate::gpu_export::authored::{Request, write, write_checked};
    use crate::processing::Calibration;

    let (device, queue, renderer) = context();
    let scan = DevelopedSource::open(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/raw/patches.dng"),
        None,
    )
    .unwrap();
    let a = scan.area();
    let exact = Composition::new(a, Default::default(), Default::default()).unwrap();
    let rotated = Composition::with_crop(
        a,
        Default::default(),
        Default::default(),
        Some(crate::crop::Crop {
            center: [
                f64::from(a.x) + f64::from(a.width) / 2.,
                f64::from(a.y) + f64::from(a.height) / 2.,
            ],
            size: [a.width - 96, a.height - 96],
            angle: 0.13,
        }),
    )
    .unwrap();
    let request = |composition, format| Request {
        calculation: None,
        source: &scan,
        reference_ev: None,
        field: None,
        input: Calibration {
            dmin: DVec3::splat(0.8),
            dmax: DVec3::splat(0.02),
        }
        .into(),
        roll: RollSettings::default(),
        grade: AdjustmentLayerSnapshot::new(vec![
            crate::adjustment_layers::AdjustmentLayer::global(Default::default()),
        ])
        .unwrap(),
        repairs: &[],
        composition,
        format,
        luts: (None).into(),
    };
    let directory = tempfile::tempdir().unwrap();
    let keep = directory.path().join("keep.tif");
    std::fs::write(&keep, b"existing destination").unwrap();
    assert!(
        write_checked(
            &renderer,
            &device,
            &queue,
            request(rotated, Format::Tiff(OutputTarget::Srgb)),
            &keep,
            Overwrite::Confirmed,
            || Err(Error::Export("stop before preparation".into()))
        )
        .is_err()
    );
    assert_eq!(std::fs::read(&keep).unwrap(), b"existing destination");
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);

    for (name, composition) in [("exact", exact), ("rotated", rotated)] {
        for (suffix, format) in [
            ("srgb.tif", Format::Tiff(OutputTarget::Srgb)),
            ("p3.tif", Format::Tiff(OutputTarget::DisplayP3)),
            ("half.exr", Format::Exr(ExrPrecision::Half)),
            ("full.exr", Format::Exr(ExrPrecision::Full)),
        ] {
            let path = directory.path().join(format!("{name}-{suffix}"));
            write(
                &renderer,
                &device,
                &queue,
                request(composition, format),
                &path,
                Overwrite::Refuse,
            )
            .unwrap();
            assert!(path.is_file());
        }
    }
    assert_eq!(std::fs::read(&keep).unwrap(), b"existing destination");

    let look = Arc::new(
        crate::looks::LookAsset::new(
            "EXR bypass witness".into(),
            crate::looks::LookOrigin::Imported,
            Arc::new(
                crate::looks::Lut3D::new(
                    2,
                    [-2.; 3],
                    [2.; 3],
                    (0..8)
                        .map(|i| {
                            [
                                -1.8 + 4. * (i % 2) as f32,
                                -1.8 + 4. * ((i / 2) % 2) as f32,
                                -1.8 + 4. * (i / 4) as f32,
                            ]
                        })
                        .collect(),
                )
                .unwrap(),
            ),
        )
        .unwrap(),
    );
    // Neither pixels nor EXR metadata may inherit TIFF's look. Compare decoded fields:
    // the encoder's HashMap attribute order can change without changing their contents.
    for (name, precision) in [("half", ExrPrecision::Half), ("full", ExrPrecision::Full)] {
        let path = directory.path().join(format!("with-look-{name}.exr"));
        let mut input = request(rotated, Format::Exr(precision));
        input.luts = Some(look.clone()).into();
        write(&renderer, &device, &queue, input, &path, Overwrite::Refuse).unwrap();
        let actual = exr::prelude::read_first_flat_layer_from_file(path).unwrap();
        let expected = exr::prelude::read_first_flat_layer_from_file(
            directory.path().join(format!("rotated-{name}.exr")),
        )
        .unwrap();
        assert_eq!(actual.layer_data.size, expected.layer_data.size);
        assert_eq!(actual.attributes, expected.attributes);
        assert!(actual.layer_data.attributes == expected.layer_data.attributes);
        assert!(
            actual.layer_data.channel_data == expected.layer_data.channel_data,
            "EXR look bypass must preserve samples exactly, {precision:?}"
        );
    }
}
