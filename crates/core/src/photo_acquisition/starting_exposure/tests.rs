use super::*;
#[cfg(feature = "ocio-reference")]
use crate::capture::{FileKey, PixelCache};
#[cfg(all(feature = "gpu", feature = "render"))]
use crate::processing::{InputInterpretation, InputSettings};

fn estimate(samples: &[[f32; 4]], preview: &Preview) -> ReferenceExposure {
    estimate_grid([96, 64], glam::DMat3::IDENTITY, preview, || {
        Ok(|[x, y]: [u32; 2]| {
            let [r, g, b, _] = samples[(y * 96 + x) as usize].map(f64::from);
            Ok(glam::DVec3::new(r, g, b))
        })
    })
    .unwrap()
}

#[cfg(feature = "gpu")]
#[test]
fn a_native_lease_and_embedded_reference_suffice_without_any_thumbnail_or_retention() {
    use crate::{
        capture::{CaptureFuture, CaptureKey, CaptureProvider, PreviewFuture, Priority},
        photo_acquisition::{PhotoFacts, Photos},
    };
    use futures_lite::future::block_on;

    struct Embedded(PreviewResult);
    impl CaptureProvider for Embedded {
        fn load_capture(&self, _: CaptureKey, _: Priority) -> CaptureFuture<'_> {
            panic!("a supplied lease, resolved value or absent reference needs no new development")
        }
        fn load_preview(&self, _: CaptureKey) -> PreviewFuture<'_> {
            Box::pin(async { self.0.clone() })
        }
    }
    let file = crate::raw::fixture::bayer_dng();
    let (device, queue) = crate::gpu::test_device();
    let context = Context::new(&device, Default::default());
    let source = LoadedCapture::open(file.path()).unwrap();
    let key = CaptureKey::new(file.path(), source.info());
    let facts = || Arc::new(PhotoFacts::new(key.file().clone(), None));
    let [w, h] = crate::photographic::camera::measurement::size(source.area());
    let preview = Arc::new(Preview::from_srgb(
        image::RgbImage::from_pixel(w, h, image::Rgb([89; 3])),
        0,
    ));
    let run = |reference, facts, lease| {
        block_on(async {
            Photos {
                captures: Arc::new(Embedded(reference)),
            }
            .starting_exposure(&key, facts, lease, Priority::Visible, &context, &queue)
            .await
            .unwrap()
        })
    };
    let registration = facts();
    let matched = run(
        Ok(Some(preview.clone())),
        registration.clone(),
        Some(source),
    );
    assert!(
        matches!(matched, ReferenceExposure::Matched(_)),
        "{matched:?}"
    );
    assert_eq!(run(Ok(Some(preview)), registration, None), matched);
    assert_eq!(
        run(Ok(None), facts(), None),
        ReferenceExposure::Unavailable(Unavailable::NoUsablePreview)
    );
    assert_eq!(
        run(Err("bad preview".into()), facts(), None),
        ReferenceExposure::Unavailable(Unavailable::ReadFailed)
    );
}

fn flat(width: u32, height: u32) -> Vec<[f32; 4]> {
    vec![[0.18, 0.18, 0.18, 0.]; (width * height) as usize]
}

#[test]
fn unsupported_geometry_and_tiny_or_dark_references_abstain_instead_of_inventing_samples() {
    let proxy = flat(96, 64);
    let mut preview = Preview::from_srgb(image::RgbImage::from_pixel(4, 4, image::Rgb([89; 3])), 0);
    assert_eq!(
        estimate(&proxy, &preview),
        ReferenceExposure::Unavailable(Unavailable::IncomparableFraming)
    );
    preview.rgb = image::RgbImage::from_pixel(6, 4, image::Rgb([89; 3]));
    assert_eq!(
        estimate(&proxy, &preview),
        ReferenceExposure::Unavailable(Unavailable::InsufficientSamples)
    );
    preview.rgb = image::RgbImage::new(96, 64);
    assert_eq!(
        estimate(&proxy, &preview),
        ReferenceExposure::Unavailable(Unavailable::InsufficientSamples)
    );
    preview.capture_flip = 9;
    assert_eq!(
        estimate(&proxy, &preview),
        ReferenceExposure::Unavailable(Unavailable::UnsupportedOrientation)
    );
}

#[test]
fn positive_low_signal_matches_the_same_preview_without_a_decoder_precision_threshold() {
    let reference = Preview::from_srgb(image::RgbImage::from_pixel(96, 64, image::Rgb([89; 3])), 0);
    let normal = flat(96, 64);
    let mut dim = normal.clone();
    for pixel in &mut dim {
        for value in &mut pixel[..3] {
            *value *= 2_f32.powi(-16);
        }
    }
    assert!(dim[0][0] < 1. / 65535.);
    let ReferenceExposure::Matched(normal) = estimate(&normal, &reference) else {
        panic!("normal positive control must meter");
    };
    let ReferenceExposure::Matched(dim) = estimate(&dim, &reference) else {
        panic!("positive samples below one nominal decoder code remain usable");
    };
    assert!((dim.ev - normal.ev - 16.).abs() < 1e-9);
    let zero = vec![[0.; 4]; 96 * 64];
    assert_eq!(
        estimate(&zero, &reference),
        ReferenceExposure::Unavailable(Unavailable::InsufficientSamples)
    );
}

#[cfg(all(feature = "gpu", feature = "render"))]
#[test]
fn binding_acquired_exposure_preserves_the_recipe_and_prefers_its_supplied_value() {
    use crate::project::Project;
    let file = crate::raw::fixture::bayer_dng();
    let reference = |ev| {
        ReferenceExposure::Matched(exposure_reference::StartingExposure {
            ev,
            samples: 1024,
            spread: 0.,
        })
    };
    let source = LoadedCapture::open(file.path()).unwrap();
    let available = reference(-2.);
    let mut project = Project {
        input: InputSettings::Digital {},
        ..Default::default()
    };
    let record = crate::project::Photo {
        starting_ev: None,

        id: crate::project::PhotoId(0),
        path: file.path().to_owned(),

        adjustment_layers: Some(crate::project::AdjustmentLayers::with_default_global()),
        repairs: Default::default(),
        orientation: Some(
            crate::raw::photo_orientation_from_libraw_flip(source.capture_flip().unwrap()).unwrap(),
        ),
        crop: None,
    };
    let id = project.add_photo(record).unwrap();

    for (recorded, expected_ev) in [
        (None, -2.),
        (Some(reference(1.)), 1.),
        (
            Some(ReferenceExposure::Unavailable(Unavailable::NoUsablePreview)),
            0.,
        ),
    ] {
        let authored = project
            .image_recipe_for_capture(id, &source, recorded.clone())
            .unwrap();
        let bound = authored
            .with_acquired_reference(&source, Some(&available))
            .unwrap();
        assert_eq!(bound.neutral.starting_exposure().unwrap().ev(), expected_ev);
        let (input, matrix) = bound.neutral.processing_transform().unwrap();
        assert_eq!(input, InputInterpretation::Digital);
        assert_eq!(
            matrix,
            source.info().transforms.as_shot.unwrap() * expected_ev.exp2()
        );
        assert_eq!(authored.neutral.starting_exposure().cloned(), recorded);
        assert_eq!(available.ev(), -2.);
    }
}

#[cfg(feature = "ocio-reference")]
fn control(desired: f64, adobe: bool) -> (Vec<[f32; 4]>, Preview) {
    use crate::{ocio::CpuRenderer, rendering::OutputTarget};
    let mut pixels = Vec::with_capacity(96 * 64);
    for y in 0..64 {
        for x in 0..96 {
            let value = if x < 16 {
                0.0002
            } else if x > 80 {
                8.
            } else {
                0.04 + x as f64 * 0.001 + y as f64 * 0.002
            };
            pixels.push([value as f32, value as f32, value as f32, 0.]);
        }
    }
    let source = pixels
        .iter()
        .map(|p| glam::DVec3::splat(f64::from(p[0]) * desired.exp2()))
        .collect::<Vec<_>>();
    let rendered = CpuRenderer::new(OutputTarget::Srgb)
        .unwrap()
        .render(&source)
        .unwrap();
    let data = rendered
        .into_iter()
        .flat_map(|pixel| {
            pixel.to_array().map(|v| {
                let encoded = if adobe {
                    f64::from(v).powf(256. / 563.)
                } else {
                    OutputTarget::Srgb.encode(f64::from(v)).unwrap()
                };
                (encoded * 255.).round() as u8
            })
        })
        .collect();
    let preview = crate::embedded_preview::decode(crate::raw::EmbeddedThumbnail {
        data,
        format: crate::raw::ThumbnailFormat::Rgb8([96, 64]),
        icc: None,
        flip: 0,
        color_space: if adobe { 2 } else { 1 },
    })
    .unwrap()
    .unwrap();
    (pixels, preview)
}

#[cfg(feature = "ocio-reference")]
#[test]
fn quantized_reference_matches_known_gain_through_rotations_and_symmetric_letterboxing() {
    let desired = 0.7;
    let (proxy, reference) = control(desired, false);
    for flip in [0, 3, 5, 6] {
        let rgb = match flip {
            0 => reference.rgb.clone(),
            3 => image::imageops::rotate180(&reference.rgb),
            5 => image::imageops::rotate270(&reference.rgb),
            6 => image::imageops::rotate90(&reference.rgb),
            _ => unreachable!(),
        };
        let mut boxed = image::RgbImage::new(rgb.width(), rgb.height() + 20);
        image::imageops::replace(&mut boxed, &rgb, 0, 10);
        for rgb in [rgb, boxed] {
            let result = estimate(&proxy, &Preview::from_srgb(rgb, flip));
            let ReferenceExposure::Matched(value) = result else {
                panic!("flip={flip} {result:?}");
            };
            assert!((value.ev - desired).abs() < 0.025, "flip={flip} {value:?}");
        }
    }
}

#[cfg(feature = "ocio-reference")]
#[test]
fn native_adobe_preview_recovers_known_gain_through_the_same_aces_inverse() {
    let desired = 0.7;
    let (proxy, preview) = control(desired, true);
    let ReferenceExposure::Matched(value) = estimate(&proxy, &preview) else {
        panic!("the authored Adobe RGB preview must provide usable samples");
    };
    // Same neutral ACES response and 8-bit error budget as the sRGB control above.
    assert!((value.ev - desired).abs() < 0.025, "{value:?}");
}

#[test]
fn a_recorded_unavailable_baseline_is_not_replaced_when_preview_support_improves() {
    let data = Arc::new(flat(96, 64));
    let preview = Arc::new(Preview::from_srgb(
        image::RgbImage::from_pixel(96, 64, image::Rgb([128; 3])),
        0,
    ));
    assert!(matches!(
        estimate(&data, &preview),
        ReferenceExposure::Matched(_)
    ));
    let recorded = ReferenceExposure::Unavailable(Unavailable::NoUsablePreview);
    let memo = OnceLock::from(recorded.clone());
    meter(&memo, Ok(Some(preview)), |_| panic!("already resolved")).unwrap();
    assert_eq!(memo.get(), Some(&recorded));
}

#[cfg(feature = "ocio-reference")]
#[test]
fn source_exposure_survives_pixel_eviction_and_does_not_re_meter_a_later_proxy() {
    let path = crate::fixture_path::FixturePath::write(
        "source.raw",
        b"not a RAW: repeated extraction must not occur",
    );
    let file = FileKey::new(path.path());
    let store = Arc::new(PixelCache::new(1 << 20));
    let (data, reference) = control(0.7, false);
    store
        .publish_preview(file.clone(), Arc::new(reference))
        .unwrap();
    let data = Arc::new(data);
    let memo = OnceLock::new();
    meter(&memo, Ok(store.get_preview(&file)), |preview| {
        Ok(estimate(&data, preview))
    })
    .unwrap();
    let initial = memo.get().unwrap().clone();
    assert!((initial.ev() - 0.7).abs() < 0.025);
    store.set_budget(0);
    assert_eq!(store.charges().retained, 0);
    let changed = Arc::new(flat(96, 64));
    meter(
        &memo,
        Err("recorded exposure must not be recalculated".into()),
        |preview| Ok(estimate(&changed, preview)),
    )
    .unwrap();
    assert_eq!(memo.get(), Some(&initial));
    assert_eq!(
        std::fs::read(path.path()).unwrap(),
        b"not a RAW: repeated extraction must not occur"
    );
}

#[test]
fn an_interrupted_meter_does_not_consume_the_registrations_only_measurement() {
    let memo = OnceLock::new();
    let preview = Arc::new(Preview::from_srgb(image::RgbImage::new(96, 64), 0));
    let interrupted = meter(&memo, Ok(Some(preview.clone())), |_| Err(Error::Cancelled));
    assert_eq!(interrupted, Err(Error::Cancelled));
    assert!(memo.get().is_none());
    let resolved = meter(&memo, Ok(Some(preview)), |_| {
        Ok(ReferenceExposure::Recorded(1.))
    })
    .unwrap();
    assert_eq!(resolved.ev(), 1.);
}
