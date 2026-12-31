use super::*;
use crate::adjustment_layers::AdjustmentLayerPipeline;
use tiff::decoder::{Decoder, DecodingResult};

#[test]
fn common_worker_preserves_fractional_above_white_sony_sources_with_residual_correction() {
    use crate::raw::sony_fixture::{Order, profile_tags, source};
    let order = Order::Little;
    let mut tags = profile_tags(order);
    tags.push((0x7032, 8, order.signed(&[2, 16384, 16384])));
    let file = source(order, tags, false, false);
    let scan = LoadedCapture::open(file.path()).unwrap();
    let a = scan.area();
    let (_, queue, resources) = super::super::super::tests::context();
    let samples = crate::photographic::camera::read(
        resources.evaluation(),
        &queue,
        crate::photographic::camera::camera_source(&scan).unwrap(),
        a,
        [a.width, a.height],
        || false,
    )
    .unwrap();
    assert!(
        samples.iter().any(|p| p[..3].iter().any(|&v| v > 1.)),
        "source headroom must be exercised"
    );
    assert!(
        samples.iter().any(|p| p[..3].iter().any(|&v| {
            let code = v * 65535.;
            (code - code.round()).abs() > 0.1
        })),
        "camera samples must not land on the unsigned 16-bit code lattice"
    );
    let field = Arc::new(
        crate::flat_field::FlatField::from_nodes(
            [a.x, a.y, a.width, a.height],
            [2, 2],
            vec![
                DVec3::splat(1.),
                DVec3::new(1.05, 1.1, 1.),
                DVec3::new(1.1, 1., 1.05),
                DVec3::splat(1.1),
            ],
        )
        .unwrap(),
    );
    let renderer = graph_renderer(&queue, &resources);
    let (mut project, id) = fixture(&scan);
    // The shaded source exceeds nominal white; keep the response off the black plateau.
    let crate::processing::InputSettings::Film {
        interpretation: crate::processing::FilmInterpretation::Negative { dmin, .. },
        ..
    } = &mut project.input
    else {
        panic!("negative fixture");
    };
    *dmin = Some(DVec3::splat(4.));
    project.photo_mut(id).unwrap().crop = Some(crate::crop::Crop {
        center: [
            f64::from(a.x) + f64::from(a.width) / 2.,
            f64::from(a.y) + f64::from(a.height) / 2.,
        ],
        size: [a.width - 16, a.height - 16],
        angle: 0.13,
    });
    let mut recipe = project.image_recipe_for_capture(id, &scan, None).unwrap();
    recipe.neutral.source.set_correction(Some(field.clone()));
    let input = recipe.neutral.input();
    let scalar = AdjustmentLayerPipeline::new(
        input,
        recipe.baseline,
        recipe.grade.clone(),
        scan.info().transforms.unity,
    )
    .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("captured.tif");
    let read = |path: &Path| {
        let mut decoder = Decoder::new(std::fs::File::open(path).unwrap()).unwrap();
        let DecodingResult::U16(pixels) = decoder.read_image().unwrap() else {
            panic!("expected RGB16")
        };
        pixels
    };
    for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
        let (result, pixels) = crate::export_timing::pixels::capture(|| {
            write(
                &renderer,
                &scan,
                &recipe,
                fixture_render(Format::Tiff(target), &resources),
                (&path, Overwrite::Refuse),
                &mut Execution::default(),
                || Ok(()),
            )
        });
        result.unwrap();
        let pixels = pixels.unwrap().codes;
        assert!(
            pixels.iter().any(|pixel| pixel != &pixels[0]),
            "authored corrected ramp must retain rendered variation"
        );
        let expected_path = directory.path().join(format!("scalar-{target:?}.tif"));
        let clipped_path = directory.path().join(format!("clipped-{target:?}.tif"));
        for (path, clip) in [(&expected_path, false), (&clipped_path, true)] {
            crate::reference_export::tiff_composed(
                path,
                recipe.composition,
                target,
                Overwrite::Refuse,
                |x, y| {
                    let [r, g, b, _] = samples[((y - a.y) * a.width + x - a.x) as usize];
                    let raw = DVec3::from_array([r, g, b].map(f64::from));
                    let pixel = raw * field.gain([f64::from(x) + 0.5, f64::from(y) + 0.5])?;
                    scalar
                        .apply(if clip { pixel.min(DVec3::ONE) } else { pixel }, [x, y])
                        .map(|p| p.rgb)
                },
            )
            .unwrap();
        }
        let expected = read(&expected_path);
        let clipped = read(&clipped_path);
        assert_ne!(
            expected, clipped,
            "reference fixture must expose lost source headroom"
        );
        let actual: Vec<_> = pixels.into_iter().flatten().collect();
        assert_eq!(actual.len(), expected.len());
        let maximum = actual
            .iter()
            .zip(&expected)
            .map(|(&a, &b)| a.abs_diff(b))
            .max()
            .unwrap();
        println!("export_corrected_scalar target={target:?} maximum_rgb16={maximum}");
        assert!(
            maximum <= 1,
            "independent scalar/OCIO reference, target={target:?}"
        );
    }
}
