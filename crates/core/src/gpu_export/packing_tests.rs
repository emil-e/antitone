use super::*;

#[test]
fn linear_readback_rejects_invalid_contributors_and_preserves_signed_headroom() {
    for channel in 0..4 {
        for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut pixel = [0.25, 0.5, 0.75, 0.];
            pixel[channel] = invalid;
            assert!(matches!(linear_readback(&pixel), Err(Error::Gpu(_))));
        }
    }
    assert!(matches!(
        linear_readback(&[0.25, 0.5, 0.75, -1.]),
        Err(Error::Gpu(_))
    ));

    let scene = vec![[-0.25, 2., -0., 0.], [f32::MAX, f32::MIN_POSITIVE, 1., 0.]];
    let actual = scene
        .iter()
        .map(linear_readback)
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    for (pixel, expected) in actual.iter().zip(&scene) {
        for (channel, value) in pixel.to_array().into_iter().enumerate() {
            assert_eq!(value.to_bits(), f64::from(expected[channel]).to_bits());
        }
    }
}

#[test]
fn invalid_linear_readback_preserves_existing_destination_for_both_exr_precisions() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("destination");
    let composition =
        Composition::new([0, 0, 2, 1].into(), Default::default(), Default::default()).unwrap();
    for plan in [
        Format::Exr(ExrPrecision::Half).plan(),
        Format::Exr(ExrPrecision::Full).plan(),
    ] {
        std::fs::write(&path, b"existing destination").unwrap();
        let mut published = false;
        let result = encode_with_checked(
            composition,
            1,
            plan,
            (&path, Overwrite::Confirmed),
            || {
                Ok(Some((
                    evaluation::CellRegion::new([0; 2], [2, 1]),
                    OutputBlock::Linear(vec![[0.25, 0.5, 0.75, 0.], [0.25, 0.5, 0.75, -1.]]),
                )))
            },
            || {
                published = true;
                Ok(())
            },
        );
        assert!(matches!(result, Err(Error::Gpu(_))));
        assert!(!published);
        assert_eq!(std::fs::read(&path).unwrap(), b"existing destination");
        assert_eq!(
            std::fs::read_dir(directory.path()).unwrap().count(),
            1,
            "no failed-publication temporary remains"
        );
    }
}

#[test]
fn late_display_target_mismatch_preserves_destination_and_removes_temporary() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("existing");
    let composition =
        Composition::new([0, 0, 3, 1].into(), Default::default(), Default::default()).unwrap();
    let target = RenderTarget::Display(OutputTarget::Srgb);
    for format in [
        export::FileFormat::Jpeg(export::JpegQuality::default()),
        export::FileFormat::Tiff,
    ] {
        std::fs::write(&path, b"keep existing bytes").unwrap();
        let mut blocks = 0;
        let result = encode_with_checked(
            composition,
            1,
            Plan::new(target, format).unwrap(),
            (&path, Overwrite::Confirmed),
            || {
                let region = if blocks == 0 {
                    evaluation::CellRegion::new([0; 2], [2, 1])
                } else {
                    evaluation::CellRegion::new([2, 0], [1, 1])
                };
                blocks += 1;
                let target = if region.x == 0 {
                    OutputTarget::Srgb
                } else {
                    OutputTarget::DisplayP3
                };
                let cells = region.width as usize;
                Ok(Some((
                    region,
                    match format.layout() {
                        Layout::Rgb8 => OutputBlock::Rgb8 {
                            target,
                            pixels: vec![[0; 3]; cells],
                        },
                        Layout::Rgb16 => OutputBlock::Rgb16 {
                            target,
                            pixels: vec![[0; 3]; cells],
                        },
                        Layout::Float(_) => unreachable!(),
                    },
                )))
            },
            || panic!("mismatched output cannot reach publication"),
        );
        assert!(matches!(result, Err(Error::Gpu(_))));
        assert_eq!(blocks, 2, "failure follows a successful destination block");
        assert_eq!(std::fs::read(&path).unwrap(), b"keep existing bytes");
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }
}
