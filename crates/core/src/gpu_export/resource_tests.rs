//! Opt-in bounded resource observation, not pressure or physical interaction acceptance.
use super::*;
use crate::cache_observation as observation;
use crate::crop::Crop;
use crate::frame_raster::FrameRaster;
use crate::geometry::Orientation;
use crate::geometry::QuarterTurns;
use crate::gpu_export::authored::Request;
use crate::grade::GradeSettings;
use crate::photographic::graph::view_source::SourceRequest;
use crate::photographic::stages::flat_field::GpuFlatField;
use crate::photographic::test_inputs::AuthoredPhotograph;
use crate::rendering::preview::{DisplayFrame, PreparedRaster, ViewCompositor};
use std::time::{Duration, Instant};

#[test]
#[ignore = "agreed GPU window, private read-only RAWs, bounded full-size files and sampled process resources"]
fn full_size_export_resources_with_retained_working_view() {
    observation::with_monitor(exercise).unwrap();
}

#[derive(Clone, Copy, Debug)]
enum Backend {
    Gpu,
    #[cfg(feature = "ocio-reference")]
    Reference,
}

fn exercise(
    monitor: &Arc<observation::Monitor>,
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
) -> Result<(), String> {
    let backends: &[Backend] = match std::env::var("ANTITONE_EXPORT_RESOURCE_BACKEND").as_deref() {
        Ok("gpu") | Err(_) => &[Backend::Gpu],
        #[cfg(feature = "ocio-reference")]
        Ok("reference") => &[Backend::Reference],
        #[cfg(feature = "ocio-reference")]
        Ok("compare") => &[Backend::Reference, Backend::Gpu],
        _ => return Err("unsupported export diagnostic backend; see docs/diagnostics.md".into()),
    };
    println!("export_resources backends={backends:?} note=reference_is_not_a_production_fallback");
    let root = std::path::PathBuf::from(
        std::env::var_os("ANTITONE_RAW_SAMPLES").ok_or("set absolute ANTITONE_RAW_SAMPLES")?,
    );
    if !root.is_absolute() {
        return Err("sample path must be absolute".into());
    }
    for name in ["DSC04378.ARW", "DSC04397.ARW", "DSC04524.ARW"] {
        let header = crate::raw::capture::inspect(&root.join(name)).map_err(|e| e.to_string())?;
        observation::source_bound(&header)?;
    }
    let renderer = monitor.phase("renderer-infrastructure", || {
        pollster::block_on(RenderFixture::new(device, queue))
    })?;
    let (scan, calibration) = monitor.phase("load-read-only-native-source", || {
        Ok::<_, Error>(crate::raw_test_support::train_raw::load(
            renderer.evaluation(),
            queue,
        ))
    })?;
    let native = scan.retained_bytes();
    println!(
        "export_resources original={}x{} native_source_bytes={native} capture_leases={}",
        scan.area().width,
        scan.area().height,
        Arc::strong_count(scan.capture())
    );
    #[cfg(feature = "ocio-reference")]
    if backends.iter().any(|b| matches!(b, Backend::Reference)) {
        monitor.phase("reference-infrastructure", || {
            crate::ocio::CpuRenderer::new(OutputTarget::Srgb)?.render(&[DVec3::splat(0.18)])
        })?;
    }
    let clock = if device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
        Some(monitor.phase("export-clock-calibration", || {
            crate::gpu::timestamp_ledger::Timebase::calibrate(device, queue)
        })?)
    } else {
        None
    };
    let _compositor = monitor.phase("view-infrastructure", || {
        pollster::block_on(ViewCompositor::new(device))
    })?;
    let directory = tempfile::tempdir_in(
        std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../..")).join(".cache"),
    )
    .map_err(|e| e.to_string())?;
    let cases = match std::env::var("ANTITONE_EXPORT_RESOURCE_CASE").as_deref() {
        Ok("corrected-native") => vec![(true, false)],
        Ok("rotated") => vec![(false, true)],
        Ok("native") => vec![(false, false)],
        Ok("corrected-rotated") => vec![(true, true)],
        Err(_) => vec![(false, false), (true, true)],
        _ => return Err("unknown export resource case".into()),
    };
    let tiff_only = match std::env::var("ANTITONE_EXPORT_RESOURCE_FORMAT").as_deref() {
        Ok("tiff") => true,
        Ok("both") | Err(_) => false,
        _ => return Err("unknown export resource format".into()),
    };
    for (corrected, rotated) in cases {
        let area = scan.area();
        let field = corrected.then(|| {
            Arc::new(
                crate::flat_field::FlatField::from_nodes(
                    [area.x, area.y, area.width, area.height],
                    [2, 2],
                    vec![
                        DVec3::new(0.8, 0.9, 1.),
                        DVec3::new(1.2, 1.1, 1.05),
                        DVec3::new(1., 1.1, 0.9),
                        DVec3::new(1.1, 0.95, 1.2),
                    ],
                )
                .unwrap(),
            )
        });

        let gpu_field = field
            .as_ref()
            .map(|f| GpuFlatField::new(device, f.clone()).map(Arc::new))
            .transpose()
            .map_err(|e| e.to_string())?;
        let adjusted = (calibration).validate().map_err(|e| e.to_string())?;
        let roll = FilmBaseline::default();
        let photo = GradeSettings {
            tone: crate::grade::ToneSettings {
                contrast: 0.8,
                ..Default::default()
            },
            saturation: crate::grade::SaturationSettings {
                amount: 1.1,
                ..Default::default()
            },
            ..Default::default()
        };
        let layers = match std::env::var("ANTITONE_EXPORT_RESOURCE_LOCALS").as_deref() {
            Err(_) | Ok("0") => vec![],
            Ok("2") => resource_locals(area),
            _ => return Err("resource layers must be0 or2".into()),
        };
        println!("export_resources ordered_locals={}", layers.len());
        let snapshot = GradingSnapshot::new(
            std::iter::once(crate::adjustment_layers::AdjustmentLayer::global(photo))
                .chain(layers)
                .collect(),
        )
        .map_err(|e| e.to_string())?;
        let input: AuthoredPhotograph = Arc::new(
            AuthoredPhotograph::new(
                &device.limits(),
                adjusted,
                roll,
                snapshot.clone(),
                scan.info().transforms.unity,
                area,
            )
            .map_err(|e| e.to_string())?,
        )
        .into();
        let composition = Composition::with_crop(
            area,
            Orientation {
                turns: if rotated {
                    QuarterTurns::One
                } else {
                    QuarterTurns::Zero
                },
                ..Default::default()
            },
            Orientation::default(),
            rotated.then_some(Crop {
                center: [
                    area.x as f64 + area.width as f64 / 2.,
                    area.y as f64 + area.height as f64 / 2.,
                ],
                size: [area.width - 512, area.height - 512],
                angle: 0.015,
            }),
        )
        .map_err(|e| e.to_string())?;
        let mut frame = FrameRaster::full(composition).map_err(|e| e.to_string())?;
        let max_side = frame.output[0].max(frame.output[1]) as f64;
        frame.output = frame
            .output
            .map(|n| (n as f64 * 3072. / max_side).ceil() as u32);
        let spec = SourceRequest::new(frame, adjusted, scan.info().transforms.unity, field)
            .map_err(|e| e.to_string())?;
        let underlay_spec = spec.underlay().map_err(|e| e.to_string())?;
        let underlay_size = underlay_spec.frame().output;
        let sources = monitor
            .phase(
                &format!("acquire-detail-underlay-corrected-{corrected}"),
                || {
                    PreparedRaster::prefixes(
                        device,
                        queue,
                        renderer.clone(),
                        &scan,
                        gpu_field.clone(),
                        vec![spec, underlay_spec],
                        || monitor.check().is_err(),
                    )
                },
            )?
            .ok_or("source acquisition stopped")?;
        let mut rendered = Vec::new();
        for source in &sources {
            let view = DisplayFrame::new(device, source.clone(), &input, OutputTarget::Srgb, None)
                .map_err(|e| e.to_string())?;
            view.ensure_submitted(device, queue, &|| {});
            rendered.push(view);
        }
        observation::wait(device, queue).map_err(|e| e.to_string())?;
        println!(
            "export_resources corrected={corrected} rotated={rotated} synthetic_field_2x2={corrected} detail={:?} underlay={underlay_size:?} retained_view_raster_bytes={} native_source_bytes={native} note=declared_bytes_are_not_added_to_RSS_or_Metal",
            frame.output,
            (u64::from(frame.output[0]) * u64::from(frame.output[1])
                + u64::from(underlay_size[0]) * u64::from(underlay_size[1]))
                * 16
                * 3
        );
        for format in [
            Format::Tiff(OutputTarget::Srgb),
            Format::Exr(ExrPrecision::Full),
        ] {
            if tiff_only && matches!(format, Format::Exr(_)) {
                continue;
            }
            for &backend in backends {
                let path = directory.path().join("bounded-output");
                let start = Instant::now();
                let mut checks = 0_u64;
                let mut gpu_samples = 0;
                let mut submissions = 0;
                let mut readback_bytes = 0;
                #[cfg(feature = "ocio-reference")]
                let mut reference_samples = 0;
                #[cfg(not(feature = "ocio-reference"))]
                let reference_samples = 0;
                let [width, height] = composition.size();
                println!(
                    "export_resources begin corrected={corrected} format={format:?} output={width}x{height} encoded_frame_bytes={} capture_leases={}",
                    u64::from(width)
                        * u64::from(height)
                        * if matches!(format, Format::Tiff(_)) {
                            6
                        } else {
                            12
                        },
                    Arc::strong_count(scan.capture())
                );
                let label = format!("export-{backend:?}-corrected-{corrected}-{format:?}");
                monitor.phase(&label, || {
                    let request = Request {
                        calculation: None,
                        luts: (None).into(),
                        source: &scan,
                        reference_ev: None,
                        field: gpu_field.clone(),
                        input: calibration.into(),
                        baseline: roll,
                        grade: snapshot.clone(),
                        repairs: &[],
                        composition,
                        format,
                    };
                    let stop = || {
                        monitor.check().map_err(Error::Gpu)?;
                        if start.elapsed() > Duration::from_secs(180) {
                            return Err(Error::Export(
                                "resource diagnostic reached its three-minute export bound".into(),
                            ));
                        }
                        Ok(())
                    };
                    match backend {
                        Backend::Gpu => {
                            let stage_start = Instant::now();
                            let (result, timings) = crate::export_timing::record(|| {
                                super::observation_clock::with_clock(clock.clone(), || {
                                    super::area::write(
                                        &renderer,
                                        device,
                                        queue,
                                        request,
                                        (&path, Overwrite::Refuse),
                                        || {
                                            checks += 1;
                                            stop()
                                        },
                                    )
                                })
                            });
                            println!(
                                "export_stage backend={backend:?} format={format:?} complete={}",
                                result.is_ok()
                            );
                            timings.report(stage_start.elapsed());
                            result.map(|stats| {
                                gpu_samples = stats.source_pixels;
                                submissions = stats.submissions;
                                readback_bytes = stats.readback_bytes;
                            })
                        }
                        #[cfg(feature = "ocio-reference")]
                        Backend::Reference => {
                            reference_samples = write_reference(
                                renderer.evaluation(),
                                queue,
                                request,
                                &path,
                                stop,
                            )?;
                            Ok(())
                        }
                    }
                })?;

                println!(
                    "export_resources backend={backend:?} reference_sample_evaluations={reference_samples} gpu_sample_evaluations={gpu_samples}"
                );
                println!(
                    "export_resources file_bytes={} seconds={:.6} submissions={submissions} readback_bytes={readback_bytes} stop_checks={checks}",
                    std::fs::metadata(&path).map_err(|e| e.to_string())?.len(),
                    start.elapsed().as_secs_f64()
                );
                monitor.phase(
                    "reopen-full-file-with-view-retained",
                    || -> Result<(), Error> {
                        match format {
                            Format::Tiff(target) => {
                                let mut decoder = tiff::decoder::Decoder::new(
                                    std::fs::File::open(&path).map_err(|e| Error::Export(e.to_string()))?,
                                )
                                .map_err(|e| Error::Export(e.to_string()))?;
                                assert_eq!(decoder.dimensions().unwrap(), (width, height));
                                assert_eq!(
                                    decoder
                                        .get_tag_u8_vec(tiff::tags::Tag::Unknown(34675))
                                        .unwrap(),
                                    crate::profiles::icc(target)
                                );
                                let mut samples = 0;
                                for strip in 0..decoder.strip_count().unwrap() {
                                    monitor.check().map_err(Error::Gpu)?;
                                    let tiff::decoder::DecodingResult::U16(pixels) =
                                        decoder.read_chunk(strip).unwrap()
                                    else {
                                        panic!("not RGB16")
                                    };
                                    samples += pixels.len();
                                }
                                assert_eq!(samples, width as usize * height as usize * 3);
                            }
                            Format::Exr(_) => {
                                use exr::prelude::*;
                                let image = read()
                                    .no_deep_data()
                                    .largest_resolution_level()
                                    .rgba_channels(
                                        |_, _| [0_u64; 3],
                                        |counts: &mut [u64; 3], _, (r, g, b, a): (f32, f32, f32, f32)| {
                                            assert!([r, g, b, a].iter().all(|v| v.is_finite()));
                                            assert_eq!(a, 1.);
                                            counts[0] += 1;
                                            counts[1] += u64::from(r.min(g).min(b) < 0.);
                                            counts[2] += u64::from(r.max(g).max(b) > 1.);
                                        },
                                    )
                                    .first_valid_layer()
                                    .all_attributes()
                                    .non_parallel()
                                    .from_file(&path)
                                    .map_err(|e| crate::Error::Export(e.to_string()))?;
                                assert_eq!(image.layer_data.size, Vec2(width as usize, height as usize));
                                let counts = image.layer_data.channel_data.pixels;
                                assert_eq!(counts[0], u64::from(width) * u64::from(height));
                                println!(
                                    "export_resources reopened_EXR pixels={} signed_pixels={} hdr_pixels={}",
                                    counts[0], counts[1], counts[2]
                                );
                            }
                        }
                        Ok(())
                    },
                )?;
                monitor.phase(
                    "grade-retained-detail-after-export-no-original-reacquisition",
                    || -> Result<(), Error> {
                        let edited = GradingSnapshot::new(
                            std::iter::once(crate::adjustment_layers::AdjustmentLayer::global(
                                GradeSettings {
                                    exposure: 0.25,
                                    ..photo
                                },
                            ))
                            .chain(snapshot.layers().to_vec())
                            .collect(),
                        )?;
                        let edited_input: AuthoredPhotograph = Arc::new(AuthoredPhotograph::new(
                            &device.limits(),
                            adjusted,
                            roll,
                            edited.clone(),
                            scan.info().transforms.unity,
                            area,
                        )?)
                        .into();
                        let updated = DisplayFrame::new(
                            device,
                            sources[0].clone(),
                            &edited_input,
                            OutputTarget::Srgb,
                            Some(&rendered[0]),
                        )?;
                        updated.ensure_submitted(device, queue, &|| {});
                        observation::wait(device, queue).map_err(|e| Error::Gpu(e.to_string()))?;
                        assert!(!updated.in_flight());
                        assert_eq!(updated.processing(), edited_input.clone());
                        assert_eq!(rendered[0].processing(), input.clone());
                        Ok(())
                    },
                )?;
                std::fs::remove_file(&path).map_err(|e| e.to_string())?;
            }
        }
        drop(rendered);
        drop(sources);
        observation::wait(device, queue).map_err(|e| e.to_string())?;
        monitor.phase("retire-view-before-next-correction", || Ok::<_, Error>(()))?;
    }
    Ok(())
}

pub(super) fn resource_locals(
    area: crate::geometry::SourceRegion,
) -> Vec<crate::adjustment_layers::AdjustmentLayer> {
    use crate::{
        adjustment_layers::{AdjustmentLayer, AdjustmentLayerCoverage},
        geometry::SourcePoint,
    };
    let [x, y] = [area.x as f64, area.y as f64];
    let [width, height] = [area.width as f64, area.height as f64];
    vec![
        AdjustmentLayer {
            mask: AdjustmentLayerCoverage::Linear {
                start: SourcePoint([x, y]),
                end: SourcePoint([x + width, y + height]),
            },
            grade: GradeSettings {
                exposure: 0.5,
                wb: crate::color::Balance {
                    warmth: 0.003,
                    tint: -0.002,
                },
                ..Default::default()
            },
            enabled: true,
            invert: false,
            strength: 0.7,
        },
        AdjustmentLayer {
            mask: AdjustmentLayerCoverage::Radial {
                center: SourcePoint([x + width / 2., y + height / 2.]),
                radii: [width / 3., height / 3.],
                angle: 0.3,
                feather: 0.4,
            },
            grade: GradeSettings {
                exposure: -0.25,
                tone: crate::grade::ToneSettings {
                    contrast: 1.05,
                    ..Default::default()
                },
                saturation: crate::grade::SaturationSettings {
                    amount: 1.08,
                    ..Default::default()
                },
                ..Default::default()
            },
            enabled: true,
            invert: true,
            strength: 0.6,
        },
    ]
}

#[cfg(feature = "ocio-reference")]
#[test]
fn reference_benchmark_counts_samples_and_preserves_bounded_stop_checks() {
    let scan = CapturedSource::open(
        &std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng"),
    )
    .unwrap();
    let calibration = crate::processing::Calibration {
        dmin: DVec3::splat(3000. / 4031.),
    };
    let composition =
        Composition::new(scan.area(), Default::default(), Default::default()).unwrap();
    let request = || Request {
        calculation: None,
        luts: (None).into(),
        source: &scan,
        reference_ev: None,
        field: None,
        input: calibration.into(),
        baseline: FilmBaseline::default(),
        grade: GradingSnapshot::new(vec![crate::adjustment_layers::AdjustmentLayer::global(
            GradeSettings::default(),
        )])
        .unwrap(),
        repairs: &[],
        composition,
        format: Format::Tiff(OutputTarget::Srgb),
    };
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("reference.tif");
    let (_, queue, renderer) = super::tests::context();
    let samples =
        write_reference(renderer.evaluation(), &queue, request(), &path, || Ok(())).unwrap();
    assert_eq!(
        samples,
        u64::from(scan.area().width) * u64::from(scan.area().height)
    );
    assert!(std::fs::metadata(&path).unwrap().len() > 0);
    std::fs::remove_file(&path).unwrap();
    let mut checks = 0;
    let result = write_reference(renderer.evaluation(), &queue, request(), &path, || {
        checks += 1;
        if checks == 3 {
            Err(Error::Export("diagnostic stop".into()))
        } else {
            Ok(())
        }
    });
    assert_eq!(result, Err(Error::Export("diagnostic stop".into())));
    assert_eq!(checks, 3);
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
}

#[cfg(feature = "ocio-reference")]
fn write_reference(
    context: &evaluation::Context,
    queue: &crate::gpu::submission::Queue,
    request: Request<'_>,
    path: &std::path::Path,
    mut check: impl FnMut() -> Result<(), Error>,
) -> Result<u64, Error> {
    let Request {
        source,
        reference_ev,
        field,
        input,
        baseline: roll,
        grade,
        repairs,
        composition,
        format,
        luts,
        ..
    } = request;
    let matrix = input
        .interpretation()
        .camera_matrix(&source.info().transforms, reference_ev)?;
    let correction = field.as_ref().map(|field| field.field().as_ref());
    let light = crate::scan::CameraReference::new(source, context, queue)?;
    let camera = |point| light.corrected(correction, point);
    let pipeline =
        crate::adjustment_layers::AdjustmentLayerPipeline::new(&input, roll, grade, matrix)?;
    let neutral = crate::processing::InputPipeline::new(&input, matrix)?;
    let repairs = repairs
        .iter()
        .map(|repair| {
            crate::repair::evaluate(repair, source.area(), |p| {
                Ok(neutral.apply(camera(p)?)?.rgb.as_vec3().to_array())
            })
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let mut samples = 0_u64;
    check()?;
    let pixel = |x, y| {
        if samples.is_multiple_of(4096) {
            check()?;
        }
        samples += 1;
        let sample = camera([x, y])?;
        let value = if let Some(repair) =
            repairs.iter().find(|repair| repair.mask().contains([x, y]))
        {
            let mut pixel = crate::processing::InputPipeline::new(&input, matrix)?.apply(sample)?;
            pixel.rgb = glam::DVec3::from_array(repair.pixel([x, y], [0.; 3]).map(f64::from));
            pipeline.grade_neutral(pixel, [x, y])?.rgb
        } else {
            pipeline.apply(sample, [x, y])?.rgb
        };
        if matches!(format, Format::Tiff(_)) {
            luts.assets()
                .try_fold(value, |rgb, asset| asset.lut().apply(rgb))
        } else {
            Ok(value)
        }
    };
    match format {
        Format::Tiff(target) => crate::reference_export::tiff_composed(
            path,
            composition,
            target,
            Overwrite::Refuse,
            pixel,
        )?,
        Format::Exr(precision) => crate::reference_export::exr_composed(
            path,
            composition,
            precision,
            Overwrite::Refuse,
            pixel,
        )?,
    }
    check()?;
    Ok(samples)
}
