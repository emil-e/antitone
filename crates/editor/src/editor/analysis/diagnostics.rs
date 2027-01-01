//! Optional read-only RAW/Metal diagnostic of the actual Editor Analyze transaction.
//! Takes an explicit case manifest and fresh output directory; writes JSON and 384px sRGB TIFF previews.
//! Asserts transaction invariants, not successful analysis of every case or photographic quality.
use super::*;

fn array(r: Rect) -> [u32; 4] {
    [r.x, r.y, r.width, r.height]
}
use serde::Deserialize;
use serde_json::{Value, json};
use std::{fs, path::Path};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    name: String,
    sources: Vec<PathBuf>,
    #[serde(default)]
    black_and_white: bool,
    #[serde(default)]
    capture_setup: crate::processing::CaptureSetup,
    #[serde(default)]
    reference: Option<PathBuf>,
    #[serde(default)]
    area: Option<[u32; 4]>,
}

fn write_preview(
    path: &Path,
    size: [u32; 2],
    rgb: &[[u16; 3]],
) -> Result<(), Box<dyn std::error::Error>> {
    let file = fs::File::create_new(path)?;
    let mut encoder = tiff::encoder::TiffEncoder::new(file)?;
    let mut image = encoder.new_image::<tiff::encoder::colortype::RGB16>(size[0], size[1])?;
    image.encoder().write_tag(
        tiff::tags::Tag::Unknown(34675),
        crate::profiles::icc(OutputTarget::Srgb),
    )?;
    image.encoder().write_tag(
        tiff::tags::Tag::Software,
        "Antitone diagnostic nearest-centre preview",
    )?;
    image.write_data(&rgb.iter().flatten().copied().collect::<Vec<_>>())?;
    Ok(())
}

fn render_roll(
    editor: &Editor,
    output: &Path,
    picture: Rect,
) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
    let document = editor.document.accepted();
    let project = &document.project;
    let calibration = project.calibration()?.ok_or("no installed calibration")?;
    let loader = crate::capture::CaptureLoader::new();
    let renderer = crate::ocio::CpuRenderer::new(OutputTarget::Srgb)?;
    let mut frames = Vec::new();
    for record in &project.photos {
        let path = document.capture_path(record.id)?;
        let photo = pollster::block_on(crate::editor::source::acquire(
            &document,
            record.id,
            loader.provider(None),
        )?)?;
        let source = crate::source_recipe::SourceRecipe::from_key(photo.key());
        let gpu = editor.gpu.as_ref().ok_or("GPU resources unavailable")?;
        let correction = project.input.flat_field().map(|field| field.map.as_ref());
        let pipeline = crate::adjustment_layers::AdjustmentLayerPipeline::new(
            project.input.with_calibration((calibration).validate()?),
            project.input.film_baseline(),
            record.grade_snapshot(),
            source.scan_basis(),
        )?;
        let (_, grid) = crate::scan::AnalysisInput::capture_with_photo_grid(
            &source,
            source.original(&photo, None)?,
            &gpu.evaluation,
            &gpu.queue,
            || false,
        )?
        .ok_or(crate::Error::Cancelled)?;
        let [w, h] = grid.size();
        let mut working = Vec::with_capacity((w * h) as usize);
        let mut luminances = Vec::new();
        let mut camera_picture = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) as usize;
                let point @ [sx, sy] = grid.position(i)?;
                let mut camera = grid.source_light(i)?;
                if let Some(field) = correction {
                    camera *= field.gain(point.map(|n| f64::from(n) + 0.5))?;
                }
                let rgb = pipeline.apply(camera, point)?.rgb;
                if sx >= picture.x
                    && sx < picture.x + picture.width
                    && sy >= picture.y
                    && sy < picture.y + picture.height
                {
                    camera_picture.push(camera);
                    luminances.push(crate::color::AP1_TO_XYZ.row(1).dot(rgb));
                }
                working.push(rgb);
            }
        }
        let rendered = renderer.render(&working)?;
        let encoded = OutputTarget::Srgb.encode_u16(&rendered)?;
        let name = path
            .file_stem()
            .ok_or("missing source filename")?
            .to_string_lossy();
        write_preview(&output.join(format!("{name}.tif")), [w, h], &encoded)?;
        luminances.sort_unstable_by(f64::total_cmp);
        let lower_tail: Option<[f64; 3]> = (!camera_picture.is_empty()).then(|| {
            std::array::from_fn(|channel| {
                let mut values: Vec<_> = camera_picture.iter().map(|p| p[channel]).collect();
                values.sort_unstable_by(f64::total_cmp);
                let at = (values.len() - 1) as f64 * 0.005;
                let fraction = at.fract();
                values[at.floor() as usize] * (1. - fraction)
                    + values[at.ceil() as usize] * fraction
            })
        });
        let support = crate::flat_field::reference::suggest_from_light(
            &gpu.evaluation,
            &gpu.queue,
            source.original(&photo, None)?,
            source.transforms().unity,
            || false,
        )?;
        frames.push(json!({
            "file": path.file_name().unwrap().to_string_lossy(),
            "local_support": support.map(array),
            "preview_picture_samples": camera_picture.len(),
            "preview_picture_ap1_luminance_median": luminances.get(luminances.len()/2),
            "preview_picture_channel_lower_half_percent": lower_tail,
            "preview_negative_fraction": working.iter().filter(|p| p.min_element()<0.).count() as f64/working.len() as f64,
            "preview_hdr_fraction": working.iter().filter(|p| p.max_element()>1.).count() as f64/working.len() as f64,
        }));
        println!("rendered {}", path.display());
    }
    Ok(frames)
}

#[test]
#[ignore = "private RAW/Metal all-roll diagnostics; requires explicit manifest and fresh output"]
fn diagnose_sample_rolls() {
    let manifest =
        PathBuf::from(std::env::var_os("ANTITONE_ROLL_CASES").expect("ANTITONE_ROLL_CASES"));
    let output =
        PathBuf::from(std::env::var_os("ANTITONE_ROLL_OUTPUT").expect("ANTITONE_ROLL_OUTPUT"));
    let cases: Vec<Case> = serde_json::from_slice(&fs::read(manifest).unwrap()).unwrap();
    assert!(!cases.is_empty());
    fs::create_dir(&output).expect("choose a fresh output directory");
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let mut editor = Editor::new(&device, &queue);
        let mut reports = Vec::new();
        for case in cases {
            assert!(!case.sources.is_empty());
            assert!(
                Path::new(&case.name)
                    .file_name()
                    .is_some_and(|name| name == case.name.as_str())
            );
            let directory = output.join(&case.name);
            fs::create_dir(&directory).unwrap();
            editor = crate::editor::tests::complete_document_operation(
                editor,
                Duration::from_secs(300),
                |editor, _| editor.new_project(),
            );
            editor = crate::editor::tests::complete_document_operation(
                editor,
                Duration::from_secs(300),
                |editor, cx| editor.add_raws(case.sources.clone(), cx),
            );
            if case.black_and_white
                || case.capture_setup != crate::processing::CaptureSetup::default()
            {
                let mut edit = editor.edit_project("Film material").unwrap();
                edit.update(|project| {
                    project.input.scan_mut().unwrap().capture_setup =
                        case.capture_setup.validate().unwrap();
                    if case.black_and_white {
                        project
                            .input
                            .set_material(crate::processing::Material::BlackAndWhite {});
                    }
                })
                .unwrap();
                editor.commit_project(edit).unwrap();
            }
            let mut prepared = editor.document.view().loaded().is_some();
            if prepared && let Some(reference) = &case.reference {
                editor = crate::editor::tests::complete_reference_operation(
                    editor,
                    Duration::from_secs(300),
                    |e, cx| e.begin_flat_edit(reference.clone(), None, cx),
                );
                if editor.test_pick_region().is_some() {
                    editor = crate::editor::tests::complete_reference_operation(
                        editor,
                        Duration::from_secs(300),
                        |e, cx| e.apply_flat_edit(cx),
                    );
                    prepared = editor.correction().prepared().is_some();
                } else {
                    prepared = false;
                }
            }
            let before = editor.document.accepted().project.clone();
            assert_eq!(before.input.is_black_and_white(), case.black_and_white);
            assert_eq!(before.input.capture_setup(), Some(case.capture_setup));
            let started = std::time::Instant::now();
            let mut picture = case.area.map(rect);
            if prepared {
                let selected = editor.document.view().id().unwrap();
                let active = editor.document.view().loaded().unwrap().area();
                if let Some(area) = picture {
                    editor = tests::click_analyze(editor, Duration::from_secs(300), |editor| {
                        editor.set_test_pick_region(Some(Coverage::rectangle(area)));
                    });
                } else {
                    editor = crate::editor::tests::complete_analysis_operation(
                        editor,
                        Duration::from_secs(300),
                        |editor, cx| editor.request_analysis(cx),
                    );
                    picture = assemble_review(&editor.document.capture(), || false, |_, _| {})
                        .ok()
                        .flatten()
                        .and_then(|areas| areas.entry(selected)?.areas.picture)
                        .and_then(|corners| Areas::coverage(corners).ok())
                        .and_then(|coverage| coverage.bounds(active).ok());
                }
            }
            let installed = editor.status.get().starts_with("Analyzed ");
            if installed {
                let accepted = editor.document.accepted();
                assert_eq!(
                    accepted.project.input.is_black_and_white(),
                    case.black_and_white
                );
                assert_eq!(
                    accepted.project.input.capture_setup(),
                    Some(case.capture_setup)
                );
                if case.black_and_white {
                    assert_eq!(
                        accepted.project.input.film_baseline().wb,
                        Balance::default()
                    );
                }
                for (mut after, prior) in accepted
                    .project
                    .photos
                    .clone()
                    .into_iter()
                    .zip(&before.photos)
                {
                    let layers = after.adjustment_layers.as_ref().unwrap();
                    assert_eq!(layers.records().len(), 1);
                    let photo = layers.records()[0].adjustment.grade;
                    assert_eq!(photo.wb, Balance::default());
                    assert_eq!(photo.exposure, 0.);
                    after.adjustment_layers = prior.adjustment_layers.clone();
                    assert_eq!(&after, prior);
                }
            } else {
                assert_eq!(editor.document.accepted().project, before);
            }
            let render = if installed {
                picture
                    .ok_or_else(|| "no reviewed picture for preview statistics".into())
                    .and_then(|picture| render_roll(&editor, &directory, picture))
            } else {
                Ok(Vec::new())
            };
            let (frames, render_error) = match render {
                Ok(frames) => (frames, None),
                Err(error) => (Vec::new(), Some(error.to_string())),
            };
            let report = json!({
                "name": case.name, "sources": case.sources, "reference": case.reference,
                "black_and_white": case.black_and_white,
                "explicit_area": case.area, "status": editor.status.get(), "installed": installed,
                "seconds_analysis_and_render": started.elapsed().as_secs_f64(),
                "project": editor.document.accepted().project, "frames": frames, "render_error": render_error,
                "preview_contract": "384px original nearest-centres; actual InputPipeline and CPU ACES 100-nit sRGB; not area-averaged settled/export acceptance",
            });
            fs::write(
                directory.join("report.json"),
                serde_json::to_vec_pretty(&report).unwrap(),
            )
            .unwrap();
            println!("ROLL {}: {}", case.name, editor.status);
            reports.push(report);
            fs::write(
                output.join("reports.json"),
                serde_json::to_vec_pretty(&reports).unwrap(),
            )
            .unwrap();
        }
    });
}
