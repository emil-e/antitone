//! Ordinary source acquisition and composed GPU consumers across RAW representations.
use super::*;
use crate::{
    capture::CaptureProvider,
    export::{FloatPrecision, Overwrite},
    export_fixture::Format,
    frame_raster::FrameRaster,
    geometry::{Composition, FramePoint},
    gpu_export::PreparedExport,
    processing::{Calibration, InputSettings},
    raw::capture,
    rendering::{OutputTarget, preview::PhotographRequest},
};
use glam::DVec3;
use std::sync::atomic::AtomicUsize;

#[path = "../../../../../../tests/support/sony_ycc_fixture.rs"]
mod sony_ycc;

#[test]
fn authored_prebalanced_rgb_import_reopen_view_and_bounded_exports() {
    let fixture = sony_ycc::source();
    import_reopen_view_and_bounded_exports(&[fixture.path().into()]);
}

#[test]
fn authored_capture_balance_is_per_source_across_input_stage_switches() {
    let first = sony_ycc::source();
    let second = sony_ycc::source_with_balance(Some([4096, 1024, 2048]));
    let mut document = Document::default();
    document
        .import(&[first.path().into(), second.path().into()])
        .unwrap();
    assert!(document.project.input.is_negative());
    let loader = capture_loading::CaptureLoader::new();
    for input in [InputSettings::Digital {}, InputSettings::default()] {
        document.project.input = input.clone();
        assert_eq!(document.project.input, input);
        assert_eq!(document.project.photos.len(), 2);
        for (source, balance) in document
            .project
            .photos
            .iter()
            .zip([[2048., 1024., 1536.], [4096., 1024., 2048.]])
        {
            let loaded = crate::editor::prepare_photo(&document, source.id, &loader, None);
            let scan = loaded.inputs().first().clone();
            assert_eq!(
                scan.raw().header().colour.capture_balance(),
                Some([balance[0] / balance[1], 1., balance[2] / balance[1]])
            );
            assert_eq!(
                document.capture_key(source.id).unwrap().info(),
                &scan.info()
            );
            let recipe = document.image_recipe(source.id).unwrap();
            let transforms = &scan.info().transforms;
            let expected = if input.is_negative() {
                transforms.unity
            } else {
                transforms.as_shot.unwrap()
                    * recipe.neutral.starting_exposure().unwrap().ev().exp2()
            };
            assert_eq!(
                recipe.neutral.processing_transform().unwrap().1.matrix(),
                expected
            );
        }
        serde_json::to_value(&document.project).unwrap();
    }
    loader.close();
}

#[test]
#[ignore = "requires ANTITONE_NON_CFA_SAMPLES (path-separated RAW files) and a GPU"]
fn non_cfa_import_reopen_view_and_bounded_exports() {
    let paths: Vec<_> = std::env::split_paths(
        &std::env::var_os("ANTITONE_NON_CFA_SAMPLES").expect("set ANTITONE_NON_CFA_SAMPLES"),
    )
    .collect();
    assert!(!paths.is_empty());
    for path in &paths {
        let raw = capture::decode(path).unwrap();
        assert!(
            matches!(raw.samples(), capture::Samples::CameraRgb(_)),
            "{} must actually be non-CFA",
            path.display()
        );
    }
    import_reopen_view_and_bounded_exports(&paths);
}

#[test]
#[ignore = "requires a Nikon Z NEF with supported optics in ANTITONE_NIKON_Z_EDITOR_SAMPLE and a GPU"]
fn nikon_z_corrected_import_reopen_view_and_bounded_exports() {
    let path =
        PathBuf::from(std::env::var_os("ANTITONE_NIKON_Z_EDITOR_SAMPLE").expect("set sample path"));
    let header = capture::inspect(&path).unwrap();
    assert!(matches!(
        header.corrections.reconstructed.as_slice(),
        [capture::Correction::Radial(_)]
    ));
    import_reopen_view_and_bounded_exports(&[path]);
}

#[test]
#[ignore = "requires ANTITONE_XTRANS_SAMPLES (path-separated RAF files) and a GPU"]
fn raf_import_reopen_view_and_bounded_exports() {
    let paths: Vec<_> = std::env::split_paths(
        &std::env::var_os("ANTITONE_XTRANS_SAMPLES").expect("set ANTITONE_XTRANS_SAMPLES"),
    )
    .collect();
    assert!(!paths.is_empty());
    for path in &paths {
        let raw = capture::decode(path).unwrap();
        assert!(
            matches!(raw.samples(), capture::Samples::Mosaic {pattern,..} if pattern.period() == 6),
            "{} must actually be X-Trans",
            path.display()
        );
    }
    import_reopen_view_and_bounded_exports(&paths);
}

pub(super) fn import_reopen_view_and_bounded_exports(paths: &[PathBuf]) {
    let (device, queue) = gpu();
    let display = crate::editor::display::DisplayFixture::for_device(&device);
    let renderer = display.renderer(&queue);

    let directory = tempfile::tempdir_in(
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../..")).join(".cache"),
    )
    .unwrap();
    let retained_output = std::env::var_os("ANTITONE_RAW_FORMAT_OUTPUT").map(PathBuf::from);
    let view_size = if retained_output.is_some() {
        [768, 512]
    } else {
        [192, 128]
    };
    let output_root = retained_output
        .clone()
        .unwrap_or_else(|| directory.path().into());
    std::fs::create_dir_all(&output_root).unwrap();
    for (index, path) in paths.iter().enumerate() {
        let before = std::fs::metadata(path).unwrap();
        let header = capture::inspect(path).unwrap();
        let mut bases = Vec::new();
        for digital in [false, true] {
            let mode = if digital { "digital" } else { "negative" };
            let mut document = Document::default();
            document.project.input = if digital {
                InputSettings::Digital {}
            } else {
                // Exercise inversion, not calibration quality of these scene photographs.
                Calibration {
                    dmin: DVec3::splat(0.8),
                }
                .into()
            };
            document.import(std::slice::from_ref(path)).unwrap();
            let document: DocumentScope = document.into();
            let accepted = document.accepted();
            let id = accepted.project.photos[0].id;
            let expected = accepted.project.photo(id).unwrap();
            assert_eq!(
                expected.orientation.unwrap_or_default(),
                crate::raw::photo_orientation_from_libraw_flip(header.capture_flip().unwrap())
                    .unwrap()
            );
            let loader = capture_loading::CaptureLoader::new();
            let load = |document: &DocumentScope, backend: Arc<dyn CaptureProvider>| {
                pollster::block_on(
                    acquire(&document.accepted(), id, document.cache.provider(backend)).unwrap(),
                )
                .unwrap()
            };
            let acquired = load(&document, loader.provider(None));
            let scan = acquired.inputs().first().clone();
            let reference = accepted.exposure_slot(id).get();
            assert_eq!(scan.area(), header.developed_area());
            assert_eq!(scan.raw().header().geometry, header.geometry);
            assert!(scan.info().transforms.unity.is_finite());
            if digital {
                assert!(reference.is_some());
                eprintln!("{} brightness={reference:?}", path.display());
            }
            let measure = |source: &LoadedCapture| {
                let area = source.area();
                crate::photographic::camera::read(
                    display.evaluation(),
                    &queue,
                    crate::photographic::camera::camera_source(source).unwrap(),
                    area,
                    [area.width.min(128), area.height.min(128)],
                    || false,
                )
                .unwrap()
            };
            let pixels = measure(&scan);
            assert!(pixels.iter().flatten().all(|v| v.is_finite()));
            assert!(pixels.windows(2).any(|p| p[0][..3] != p[1][..3]));
            bases.push(pixels);
            let proxy = crate::editor::tests::fixture_proxy(
                &renderer,
                Arc::new(
                    crate::photographic::camera::proxy(display.evaluation(), &queue, &scan)
                        .unwrap(),
                ),
                acquired.key(),
            );
            assert!(
                proxy
                    .size()
                    .into_iter()
                    .all(|n| n > 0 && n <= crate::scan::CaptureProxy::MAX_EDGE)
            );
            let composition = Composition::new(
                scan.area(),
                Default::default(),
                expected.orientation.unwrap_or_default(),
            )
            .unwrap();
            let frame = FrameRaster::new(
                composition,
                FramePoint([0., 0.]),
                FramePoint(composition.size().map(f64::from)),
                view_size,
            )
            .unwrap();
            let photograph =
                PhotographRequest::Recipe(Arc::new(accepted.image_recipe(id).unwrap()));
            let mut export_patch = None;
            for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
                let view = pollster::block_on(renderer.request_frame(
                    &proxy,
                    frame,
                    photograph.clone(),
                    target,
                ))
                .unwrap();
                assert_eq!(view.target(), target);
                assert!(view.matches_photograph(&photograph));
                let pixels = crate::preview_readback::frame_pixels(&device, &queue, &view);
                assert_eq!(pixels.len(), (view_size[0] * view_size[1]) as usize);
                assert!(pixels.iter().flatten().all(|v| v.is_finite()));
                assert!(pixels.windows(2).any(|p| p[0][..3] != p[1][..3]));
                if target == OutputTarget::Srgb {
                    export_patch = Some(contrast_patch(frame, &pixels));
                }
                if retained_output.is_some() && target == OutputTarget::Srgb {
                    let rgb: Vec<u8> = pixels
                        .iter()
                        .flat_map(|pixel| {
                            pixel[..3].iter().map(|&value| {
                                (target.encode(f64::from(value).clamp(0., 1.)).unwrap() * 255.)
                                    .round() as u8
                            })
                        })
                        .collect();
                    let output =
                        std::fs::File::create(output_root.join(format!("{index}-{mode}-view.jpg")))
                            .unwrap();
                    image::codecs::jpeg::JpegEncoder::new_with_quality(output, 95)
                        .encode(
                            &rgb,
                            view_size[0],
                            view_size[1],
                            image::ExtendedColorType::Rgb8,
                        )
                        .unwrap();
                }
            }
            let project_path = output_root.join(format!("{index}-{mode}.antitone"));
            let captured = document.capture();
            captured
                .save(&project_path, crate::project::Save::New)
                .unwrap();
            let reopened: DocumentScope = Document::open(&project_path).unwrap().into();

            assert_eq!(reopened.accepted().project.input, accepted.project.input);
            let misses = Arc::new(AtomicUsize::new(0));
            let observed = misses.clone();
            let reload = capture_loading::CaptureLoader::new();
            let provider = ProviderFixture::observing(reload.provider(None), move |_, _| {
                observed.fetch_add(1, Ordering::Relaxed);
            });
            let reopened_scope = reopened;
            let reopened = load(&reopened_scope, provider);
            let mut export_recipe = reopened_scope.accepted().image_recipe(id).unwrap();
            assert_eq!(misses.load(Ordering::Relaxed), 1);
            let reopened_scan = reopened.inputs().first().clone();
            assert!(
                !Arc::ptr_eq(&reopened_scan, &scan),
                "cold reopen must acquire an independent physical capture lease"
            );
            let reopened_pixels = measure(&reopened_scan);
            assert!(
                reopened_pixels == *bases.last().unwrap(),
                "save/reopen must preserve acquired camera pixels"
            );
            assert_eq!(
                reopened_scope
                    .accepted()
                    .exposure_slot(id)
                    .get()
                    .map(crate::exposure_reference::ReferenceExposure::ev),
                reference.map(crate::exposure_reference::ReferenceExposure::ev)
            );
            let crop = composition.cropped(export_patch.unwrap()).unwrap();
            export_recipe.composition = crop;
            for (extension, format) in [
                ("tif", Format::Tiff(OutputTarget::Srgb)),
                ("exr", Format::Exr(FloatPrecision::Full)),
            ] {
                let output = output_root.join(format!("{index}-{mode}.{extension}"));
                let request = pollster::block_on(
                    PreparedExport::new(&renderer, format.plan())
                        .unwrap()
                        .calculation(&reopened_scan, &export_recipe),
                )
                .unwrap();
                crate::gpu_export::write(
                    display.evaluation(),
                    &queue,
                    request,
                    &output,
                    Overwrite::Refuse,
                )
                .unwrap();
                assert_encoded_pixels(&output, crop.size(), format);
            }
            reload.close();
            loader.close();
            eprintln!(
                "{} {mode}: {}x{}, area={:?}, import/reopen/view/TIFF/EXR passed",
                path.display(),
                header.geometry.raster[0],
                header.geometry.raster[1],
                scan.area()
            );
        }
        assert!(
            bases[0] == bases[1],
            "the camera-light raster is independent of interpretation"
        );
        let after = std::fs::metadata(path).unwrap();
        assert_eq!(before.len(), after.len());
        assert_eq!(before.modified().unwrap(), after.modified().unwrap());
    }
}

// Synthetic inversion can clip the entire centre of a scene to white. Pick a
// visible edge before export, so a uniform encoded patch still fails the check.
fn contrast_patch(frame: FrameRaster, pixels: &[[f32; 4]]) -> crate::crop::Crop {
    let width = frame.output[0] as usize;
    let (index, _) = pixels
        .windows(2)
        .enumerate()
        .filter(|(i, _)| (i + 1) % width != 0)
        .map(|(i, pair)| {
            let contrast = (0..3).map(|c| (pair[0][c] - pair[1][c]).abs()).sum::<f32>();
            (i, contrast)
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap();
    let point = [(index % width + 1) as f64, (index / width) as f64 + 0.5];
    crate::crop::Crop {
        center: frame.source_point(point).0,
        size: [192, 128],
        angle: 0.,
    }
    .constrained(frame.composition.area())
    .unwrap()
}

fn assert_encoded_pixels(path: &Path, size: [u32; 2], format: Format) {
    match format {
        Format::Tiff(_) => {
            use tiff::decoder::{Decoder, DecodingResult};
            let mut decoder = Decoder::new(std::fs::File::open(path).unwrap()).unwrap();
            assert_eq!(decoder.dimensions().unwrap(), (size[0], size[1]));
            let DecodingResult::U16(values) = decoder.read_image().unwrap() else {
                panic!("expected RGB16");
            };
            assert_eq!(values.len(), (size[0] * size[1] * 3) as usize);
            assert!(values.windows(6).step_by(3).any(|p| p[..3] != p[3..]));
        }
        Format::Exr(_) => {
            use exr::prelude::{FlatSamples, read_first_flat_layer_from_file};
            let image = read_first_flat_layer_from_file(path).unwrap();
            let layer = image.layer_data;
            assert_eq!(layer.size.0, size[0] as usize);
            assert_eq!(layer.size.1, size[1] as usize);

            let mut channels = Vec::new();
            let mut nonuniform = false;
            for channel in layer.channel_data.list {
                let FlatSamples::F32(values) = channel.sample_data else {
                    panic!("expected full-precision scene-linear data");
                };
                assert_eq!(values.len(), (size[0] * size[1]) as usize);
                assert!(values.iter().all(|value| value.is_finite()));
                nonuniform |= values.windows(2).any(|p| p[0] != p[1]);
                channels.push(channel.name.to_string());
            }
            channels.sort_unstable();
            assert_eq!(channels, ["B", "G", "R"]);
            assert!(nonuniform);
        }
    }
}
