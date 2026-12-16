//! Ordinary source acquisition and composed GPU consumers across RAW representations.
use super::*;
use crate::{
    export::{FloatPrecision, Overwrite},
    export_fixture::Format,
    frame_raster::FrameRaster,
    geometry::{Composition, FramePoint},
    gpu_export::PreparedExport,
    processing::{Calibration, InputSettings},
    rendering::{
        OutputTarget,
        preview::{PhotographRequest, ViewKernels},
    },
    source::{Priority, SourceProvider},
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
    let loader = source_loading::SourceLoader::new();
    let initialization = crate::photo_acquisition::Initialization::default();
    for input in [InputSettings::Digital {}, InputSettings::default()] {
        document.project.input = input.clone();
        assert_eq!(document.project.input, input);
        assert_eq!(document.project.sources.len(), 2);
        for (source, balance) in document
            .project
            .sources
            .iter()
            .zip([[2048., 1024., 1536.], [4096., 1024., 2048.]])
        {
            let physical = document.source_input(source.id, &initialization).unwrap();
            let acquired =
                pollster::block_on(physical.source(&loader, Priority::Foreground)).unwrap();
            let scan = acquired.developed();
            let expected = if input.is_negative() {
                crate::source::UNITY_WB
            } else {
                [balance[0], balance[1], balance[2], balance[1]]
            };
            assert_eq!(scan.white_balance(), expected);
            assert_eq!(
                document
                    .source_key_with(source.id, &initialization)
                    .unwrap()
                    .development()
                    .white_balance,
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
        let header = crate::raw::RawFile::open(path).unwrap().metadata();
        assert_eq!(
            header.filters,
            0,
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
    let raw = crate::raw::RawFile::open(&path).unwrap();
    assert!(raw.metadata().lens_geometry().unwrap().is_some());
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
        let header = crate::raw::RawFile::open(path).unwrap().metadata();
        assert_eq!(
            header.filters,
            9,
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
    let kernels = pollster::block_on(ViewKernels::new(&device)).unwrap();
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
        let header = crate::raw::RawFile::open(path).unwrap().metadata();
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
            let id = document.project.sources[0].id;
            let expected = document.project.source(id).unwrap();
            assert_eq!(
                expected.orientation.unwrap_or_default(),
                crate::raw::photo_orientation(&header).unwrap()
            );
            let loader = source_loading::SourceLoader::new();
            let load = |document: &DocumentScope,
                        loader: &source_loading::SourceLoader,
                        backend: Arc<dyn SourceProvider>| {
                Request {
                    source: document.source_input(id).unwrap(),
                    sources: Some(document.cache.provider(backend)),
                    correction: Default::default(),
                }
                .load(loader, &|| false)
                .unwrap()
            };
            let developed = load(&document, &loader, loader.provider(None));
            let scan = developed.context.source.clone();
            assert_eq!(scan.area(), header.image_area().unwrap());
            let [width, height] = header.source_dimensions().unwrap();
            assert_eq!(scan.dimensions().unwrap(), (width, height));
            assert_eq!(
                scan.white_balance(),
                if digital {
                    header.as_shot_wb()
                } else {
                    crate::source::UNITY_WB
                }
            );
            assert!(scan.camera_to_ap1().is_finite());
            if digital {
                assert!(developed.context.reference.is_some());
                eprintln!(
                    "{} brightness={:?}",
                    path.display(),
                    developed.context.reference
                );
            }
            let (_, _, pixels) = scan.preview_source(128).unwrap();
            assert!(
                pixels
                    .iter()
                    .all(|p| p[..3].iter().all(|v| v.is_finite() && *v >= 0.))
            );
            assert!(pixels.windows(2).any(|p| p[0][..3] != p[1][..3]));
            bases.push(pixels);
            let proxy = renderer
                .developed_proxy(&scan, crate::editor::canvas::PROXY_EDGE)
                .unwrap();
            assert!(proxy.size().into_iter().all(|n| n > 0 && n <= 1024));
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
                PhotographRequest::Recipe(Arc::new(document.image_recipe(id).unwrap()));
            for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
                let work = pollster::block_on(proxy.request_frame(
                    kernels.clone(),
                    frame,
                    photograph.clone(),
                    target,
                ))
                .unwrap();
                let view = pollster::block_on(work.produce(&queue))
                    .unwrap()
                    .unwrap()
                    .display()
                    .unwrap();
                assert_eq!(view.target(), target);
                assert!(view.matches_photograph(&photograph));
                let pixels = crate::preview_readback::frame_pixels(&device, &queue, &view);
                assert_eq!(pixels.len(), (view_size[0] * view_size[1]) as usize);
                assert!(pixels.iter().flatten().all(|v| v.is_finite()));
                assert!(pixels.windows(2).any(|p| p[0][..3] != p[1][..3]));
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

            assert_eq!(reopened.project.input, document.project.input);
            let misses = Arc::new(AtomicUsize::new(0));
            let observed = misses.clone();
            let reload = source_loading::SourceLoader::new();
            let provider = ProviderFixture::observing(reload.provider(None), move |_, _| {
                observed.fetch_add(1, Ordering::Relaxed);
            });
            let reopened_scope = reopened;
            let reopened = load(&reopened_scope, &reload, provider);
            let mut export_recipe = reopened_scope.image_recipe(id).unwrap();
            assert_eq!(misses.load(Ordering::Relaxed), 1);
            let reopened_scan = reopened.context.source.clone();
            assert!(
                !Arc::ptr_eq(&reopened_scan, &scan),
                "cold reopen must acquire an independent source lease"
            );
            let reopened_pixels = reopened_scan.preview_source(128).unwrap().2;
            assert!(
                reopened_pixels == *bases.last().unwrap(),
                "save/reopen must preserve developed camera pixels"
            );
            assert_eq!(
                reopened
                    .context
                    .reference
                    .as_ref()
                    .map(crate::exposure_reference::ReferenceExposure::ev),
                developed
                    .context
                    .reference
                    .as_ref()
                    .map(crate::exposure_reference::ReferenceExposure::ev)
            );
            let area = scan.area();
            let export_size = [area.width.min(192), area.height.min(128)];
            let crop = Composition::with_crop(
                area,
                Default::default(),
                expected.orientation.unwrap_or_default(),
                Some(crate::crop::Crop {
                    center: [
                        f64::from(area.x) + f64::from(area.width) / 2.,
                        f64::from(area.y) + f64::from(area.height) / 2.,
                    ],
                    size: export_size,
                    angle: 0.,
                }),
            )
            .unwrap();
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
                header.width,
                header.height,
                scan.area()
            );
        }
        let wb = header.as_shot_wb();
        if wb[..3].iter().any(|v| *v != wb[1]) {
            assert!(
                bases[0] != bases[1],
                "non-neutral as-shot WB must affect developed pixels"
            );
        }
        let after = std::fs::metadata(path).unwrap();
        assert_eq!(before.len(), after.len());
        assert_eq!(before.modified().unwrap(), after.modified().unwrap());
    }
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
