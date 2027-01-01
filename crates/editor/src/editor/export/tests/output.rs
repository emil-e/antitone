use super::*;
use crate::editor::*;
use crate::repair::{RepairMask, RepairOrigin};
use tiff::decoder::{Decoder, DecodingResult};

mod repairs;

fn wait(editor: Editor, start: impl FnOnce(&mut Editor, &UiContext<'_, Editor>)) -> Editor {
    crate::editor::tests::complete_export_operation(editor, Duration::from_secs(30), start)
}

fn acknowledge_export_summary(editor: &mut Editor) {
    assert!(
        editor.dialogs.message().is_none(),
        "expected an export summary, not a failure"
    );
    editor.dialogs.answer_for_test("Done");
    assert!(
        !editor.dialogs.is_open(),
        "each operation must account for all its dialogs"
    );
}

fn tiff_pixels(path: &std::path::Path) -> Vec<u16> {
    let mut decoder = Decoder::new(std::fs::File::open(path).unwrap()).unwrap();
    let DecodingResult::U16(values) = decoder.read_image().unwrap() else {
        panic!()
    };
    values
}

#[test]
#[ignore = "supplied read-only M9; set ANTITONE_M9_SAMPLE, full decode with bounded exports"]
fn supplied_m9_editor_import_save_open_and_bounded_exports() {
    let path =
        PathBuf::from(std::env::var_os("ANTITONE_M9_SAMPLE").expect("set ANTITONE_M9_SAMPLE"));
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let mut editor = Editor::new(&device, &queue);
        editor.disable_thumbnails();
        editor = crate::editor::tests::complete_document_operation(
            editor,
            Duration::from_secs(30),
            |editor, cx| editor.add_raws(vec![path], cx),
        );
        assert!(
            editor.document.view().loaded().is_some(),
            "{}",
            editor.status
        );
        let visit = editor.document.view().loaded().unwrap();
        assert!(matches!(
            visit.capture.inputs().first().raw().header().colour,
            crate::raw::capture::Colour::Profile(_)
        ));
        editor.set_dmin(Some(DVec3::splat(0.75)));
        *editor
            .document
            .fixture()
            .project
            .input
            .film_baseline_mut()
            .unwrap() = FilmBaseline::default();
        // Exercise the real full-resolution source while keeping generated files tiny.
        // The declared film base is a plumbing input, not a grade of this camera photograph.
        *editor.photo_crop_mut() = Some(crate::crop::Crop {
            center: [1024., 1024.],
            size: [32, 32],
            angle: 0.,
        });
        let directory = tempfile::tempdir().unwrap();
        let project_path = directory.path().join("m9.antitone");
        let saved = editor
            .document
            .accepted()
            .save(&project_path, crate::project::Save::New)
            .unwrap();
        editor = crate::editor::tests::complete_document_operation(
            editor,
            Duration::from_secs(30),
            |editor, cx| editor.open_project(project_path, cx),
        );
        assert!(
            editor.document.view().loaded().is_some() && editor.dialogs.message().is_none(),
            "{}",
            editor.status
        );
        assert_eq!(editor.document.accepted().project, saved.project);
        for (name, format) in [
            ("m9.tif", OutputFormat::Tiff(OutputTarget::Srgb)),
            ("m9.exr", OutputFormat::Exr(ExrPrecision::Full)),
        ] {
            let output = directory.path().join(name);
            editor = wait(editor, |editor, cx| {
                editor.export(output.clone(), format, Overwrite::Refuse, cx)
            });
            assert!(editor.dialogs.message().is_none(), "{}", editor.status);
            acknowledge_export_summary(&mut editor);
            match format {
                OutputFormat::Tiff(_) => {
                    let mut decoder = Decoder::new(std::fs::File::open(output).unwrap()).unwrap();
                    assert_eq!(decoder.dimensions().unwrap(), (32, 32));
                    let DecodingResult::U16(values) = decoder.read_image().unwrap() else {
                        panic!("expected RGB16")
                    };
                    assert_eq!(values.len(), 32 * 32 * 3);
                }
                OutputFormat::Exr(_) => {
                    let image = exr::prelude::read_first_flat_layer_from_file(output).unwrap();
                    assert_eq!((image.layer_data.size.0, image.layer_data.size.1), (32, 32));
                    assert_eq!(image.layer_data.channel_data.list.len(), 3);
                    assert!(image.attributes.chromaticities.is_some());
                }
            }
        }
    });
}

#[test]
fn authored_rgb_photo_opens_inspects_and_exports_the_ordered_exposures() {
    use crate::{
        frame_raster::FrameRaster,
        photographic::parameters::ProcessingParameters,
        project::{Photo, Project, Save, Source},
        rendering::preview::PhotographRequest,
    };

    let directory = tempfile::tempdir().unwrap();
    let codes = [4000, 9000, 16000];
    let inputs = codes.map(|code| {
        let file = crate::raw_fixture::bayer_dng_with_rgb([code; 3]);
        let name = format!("{code}.dng");
        std::fs::copy(file.path(), directory.path().join(&name)).unwrap();
        Source::capture(name.into())
    });
    let mut project = Project {
        input: InputSettings::Digital {},
        ..Default::default()
    };
    project.rendering.grain.enabled = false;
    project.rendering.halation.enabled = false;
    let id = project
        .add_photo(Photo::new(Source::Rgb {
            inputs: Box::new(inputs),
        }))
        .unwrap();
    let path = directory.path().join("triple.antitone");
    project.save(&path, Save::New).unwrap();
    let editor = complete_document_operation(
        authored_fixture(&[]),
        Duration::from_secs(30),
        |editor, cx| {
            editor.open_project(path, cx);
        },
    );
    let ready = editor.document.view().loaded().expect("opened triple");
    let recipe = editor.document.accepted().image_recipe(id).unwrap();
    assert_eq!(recipe.neutral.starting_exposure().unwrap().ev(), 0.);
    let source = &recipe.neutral.source;
    let renderer = editor.display.renderer.as_ref().unwrap();
    let camera =
        crate::scan::CameraReference::new(&ready.capture, renderer.evaluation(), renderer.queue())
            .unwrap();
    let area = source.area();
    let center = [area.x + area.width / 2, area.y + area.height / 2];
    let sample = camera.sample(center).unwrap();
    assert_eq!(
        (sample * 65535.).round().to_array(),
        codes.map(|code| 3. * f64::from(code))
    );
    let frame = FrameRaster::full(recipe.composition).unwrap();
    let inspection = PhotographRequest::inspection(
        ProcessingParameters::source_preview(0., source.transforms().unity).unwrap(),
    )
    .unwrap();
    use crate::project_fixtures::ProjectFixture;
    project.set_dmin(Some([0.85; 3]));
    let film = project
        .image_recipe_from_source(
            project.photo(id).unwrap(),
            source.clone(),
            None,
            Some(Default::default()),
        )
        .unwrap();
    assert!(film.neutral.input().is_negative());
    assert!(film.neutral.starting_exposure().is_none());
    for request in [
        inspection,
        PhotographRequest::Recipe(Arc::new(recipe)),
        PhotographRequest::Recipe(Arc::new(film)),
    ] {
        let work = pollster::block_on(renderer.working_view(
            &ready.capture,
            &request,
            frame,
            OutputTarget::Srgb,
            frame.output,
        ))
        .unwrap();
        let image = pollster::block_on(work).unwrap();
        assert!(image.detail.matches_camera(&ready.capture));
        assert_eq!(image.detail.size(), frame.output);
    }

    let target = directory.path().join("triple.tif");
    let mut editor = wait(editor, |editor, cx| {
        editor.export(
            target.clone(),
            OutputFormat::Tiff(OutputTarget::Srgb),
            Overwrite::Refuse,
            cx,
        );
    });
    acknowledge_export_summary(&mut editor);
    let pixels = tiff_pixels(&target);
    let at = (frame.output[1] / 2 * frame.output[0] + frame.output[0] / 2) as usize * 3;
    assert!(pixels[at] < pixels[at + 1] && pixels[at + 1] < pixels[at + 2]);
}

#[test]
fn authored_gpu_export_worker_preserves_snapshots_files_and_operation_identity_without_ocio() {
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let mut editor = Editor::new(&device, &queue);
        editor.disable_thumbnails();
        editor = crate::editor::tests::complete_document_operation(
            editor,
            Duration::from_secs(30),
            |editor, cx| {
                editor.add_raws(
                    vec![
                        PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
                            .join("tests/fixtures/raw/patches.dng"),
                    ],
                    cx,
                )
            },
        );
        assert!(
            editor.document.view().loaded().is_some(),
            "{}",
            editor.status
        );
        editor.set_dmin(Some(DVec3::splat(3000. / 4031.)));
        *editor
            .document
            .fixture()
            .project
            .input
            .film_baseline_mut()
            .unwrap() = FilmBaseline::default();
        editor.set_test_photo_settings(|photo| {
            *photo = GradeSettings {
                tone: crate::grade::ToneSettings {
                    contrast: 0.8,
                    ..Default::default()
                },
                saturation: crate::grade::SaturationSettings {
                    amount: 1.3,
                    ..Default::default()
                },
                ..Default::default()
            }
        });
        let before = editor.document.accepted().project.clone();
        let directory = tempfile::tempdir().unwrap();
        for (name, format) in [
            ("srgb.tif", OutputFormat::Tiff(OutputTarget::Srgb)),
            ("p3.tif", OutputFormat::Tiff(OutputTarget::DisplayP3)),
            ("half.exr", OutputFormat::Exr(ExrPrecision::Half)),
            ("full.exr", OutputFormat::Exr(ExrPrecision::Full)),
        ] {
            let path = directory.path().join(name);
            editor = wait(editor, |editor, cx| {
                editor.export(path.clone(), format, Overwrite::Refuse, cx);
                assert!(editor.interaction_blocked() && editor.document.export.operation.is_some());
            });
            assert!(editor.dialogs.message().is_none(), "{}", editor.status);
            acknowledge_export_summary(&mut editor);
            assert!(
                editor.document.export.operation.is_none() && editor.activities.view().is_none()
            );
            match format {
                OutputFormat::Tiff(target) => {
                    let mut decoder = Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
                    let area = editor.document.view().loaded().unwrap().area();
                    let size = [area.width, area.height];
                    assert_eq!(decoder.dimensions().unwrap(), (size[0], size[1]));
                    assert_eq!(
                        decoder
                            .get_tag_u8_vec(tiff::tags::Tag::Unknown(34675))
                            .unwrap(),
                        crate::profiles::icc(target)
                    );
                    assert!(!tiff_pixels(&path).is_empty());
                }
                OutputFormat::Exr(_) => {
                    let image = exr::prelude::read_first_flat_layer_from_file(&path).unwrap();
                    assert_eq!(image.layer_data.channel_data.list.len(), 3);
                    assert!(image.attributes.chromaticities.is_some());
                }
            }
            assert_eq!(editor.document.accepted().project, before);
        }
        let source = directory.path().join("srgb.tif");
        let expected = tiff_pixels(&source);
        let captured = directory.path().join("captured.tif");
        let mut edited = editor.document.accepted().project.clone();
        let layers = edited
            .photo_mut(editor.document.view().id().unwrap())
            .unwrap()
            .adjustment_layers
            .as_mut()
            .unwrap();
        layers
            .edit(layers.records()[0].id, |layer| layer.grade.exposure = 0.75)
            .unwrap();
        editor = wait(editor, |editor, cx| {
            editor.export(
                captured.clone(),
                OutputFormat::Tiff(OutputTarget::Srgb),
                Overwrite::Refuse,
                cx,
            );
            assert!(editor.document.export.operation.is_some());
            // Later accepted edits and visit retirement cannot change the captured file recipe.
            editor.set_test_photo_settings(|photo| photo.exposure = 0.75);

            editor.reinterpret_photo();
        });
        assert!(editor.dialogs.message().is_none(), "{}", editor.status);
        acknowledge_export_summary(&mut editor);
        assert_eq!(tiff_pixels(&captured), expected);
        assert_eq!(editor.document.accepted().project, edited);
        assert_eq!(editor.photo_settings().exposure, 0.75);
        editor = complete_document_operation(editor, Duration::from_secs(30), |editor, cx| {
            editor.reinterpret_photo_source(cx);
        });
        assert!(
            editor.document.view().loaded().is_some(),
            "{}",
            editor.status
        );
        // A refused destination remains intact after visit retirement and the grade change.
        let bytes = std::fs::read(&source).unwrap();
        editor = wait(editor, |editor, cx| {
            editor.export(
                source.clone(),
                OutputFormat::Tiff(OutputTarget::Srgb),
                Overwrite::Refuse,
                cx,
            )
        });
        let notice = editor
            .dialogs
            .message()
            .expect("refused destination must report its failure");
        assert_eq!(notice.title, FailureCase::Export.title());
        assert!(notice.details.contains("exist"), "{}", notice.details);
        assert_eq!(std::fs::read(&source).unwrap(), bytes);
        assert_eq!(editor.document.accepted().project, edited);
    });
}

#[test]
fn authored_production_worker_keeps_captured_repairs_look_and_destination_safe_on_cancellation() {
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let mut editor = Editor::new(&device, &queue);
        editor.disable_thumbnails();
        editor = crate::editor::tests::complete_document_operation(
            editor,
            Duration::from_secs(30),
            |editor, cx| {
                editor.add_raws(
                    vec![
                        PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
                            .join("tests/fixtures/raw/patches.dng"),
                    ],
                    cx,
                )
            },
        );
        editor.set_dmin(Some(DVec3::splat(0.8)));
        *editor
            .document
            .fixture()
            .project
            .input
            .film_baseline_mut()
            .unwrap() = FilmBaseline::default();
        let area = editor.document.view().loaded().unwrap().area();
        *editor.photo_crop_mut() = Some(Crop {
            center: [
                f64::from(area.x) + f64::from(area.width) / 2.,
                f64::from(area.y) + f64::from(area.height) / 2.,
            ],
            size: [area.width - 96, area.height - 96],
            angle: 0.13,
        });

        let id = editor.document.view().id().unwrap();
        editor
            .document
            .fixture()
            .project
            .photo_mut(id)
            .unwrap()
            .repairs
            .insert(
                RepairMask::new(
                    [area.x + area.width / 2, area.y + area.height / 2],
                    [3, 3],
                    vec![true; 9],
                )
                .unwrap(),
                RepairOrigin::Manual,
                [-32, 0],
            )
            .unwrap();
        let look = Arc::new(crate::colour_treatments::LutAsset::new(
            "Worker capture".into(),
            Arc::new(
                crate::colour_treatments::Lut3D::new(
                    2,
                    [-2.; 3],
                    [2.; 3],
                    (0..8)
                        .map(|i| {
                            [
                                -1.98 + 4. * (i % 2) as f32,
                                -1.98 + 4. * ((i / 2) % 2) as f32,
                                -1.98 + 4. * (i / 4) as f32,
                            ]
                        })
                        .collect(),
                )
                .unwrap(),
            ),
        ));
        editor.document.fixture().project.rendering.lut = Some(look.clone());
        let directory = tempfile::tempdir().unwrap();
        let mut reference: Option<Vec<u16>> = None;
        for with_look in [true, false] {
            editor.document.fixture().project.rendering.lut = with_look.then(|| look.clone());
            let path = directory.path().join(format!("look-{with_look}.tif"));
            assert!(
                editor
                    .document
                    .view()
                    .preview()
                    .working
                    .completed_capture()
                    .is_none()
            );
            editor = wait(editor, |editor, cx| {
                editor.export(
                    path.clone(),
                    OutputFormat::Tiff(OutputTarget::DisplayP3),
                    Overwrite::Refuse,
                    cx,
                );
                // Change live state after capture; neither file may follow this newer value.
                editor.document.fixture().project.rendering.lut =
                    (!with_look).then(|| look.clone());
            });
            assert!(editor.dialogs.message().is_none(), "{}", editor.status);
            editor.document.fixture().project.rendering.lut = Some(look.clone());
            let pixels = tiff_pixels(&path);
            let (triplets, tail) = pixels.as_chunks::<3>();
            assert!(tail.is_empty());
            assert!(
                triplets.iter().skip(1).any(|pixel| pixel != &triplets[0]),
                "worker fixture must retain spatial variation"
            );
            if let Some(reference) = &reference {
                assert_ne!(
                    &pixels, reference,
                    "captured look must affect pixels, not metadata alone"
                );
            } else {
                reference = Some(pixels);
            }
            assert!(
                editor
                    .document
                    .view()
                    .preview()
                    .working
                    .completed_capture()
                    .is_none()
            );
        }
        let path = directory.path().join("cancelled.tif");
        std::fs::write(&path, b"existing destination").unwrap();
        editor = wait(editor, |editor, cx| {
            editor.export(
                path.clone(),
                OutputFormat::Tiff(OutputTarget::DisplayP3),
                Overwrite::Confirmed,
                cx,
            );
            // Cancel before the new application task is first polled.
            editor
                .document
                .export
                .operation
                .as_ref()
                .unwrap()
                .cancelled
                .cancel();
        });
        assert!(editor.status.get().contains("cancel"), "{}", editor.status);
        assert_eq!(std::fs::read(&path).unwrap(), b"existing destination");
        assert_eq!(
            std::fs::read_dir(directory.path()).unwrap().count(),
            3,
            "cancelled job leaves no temporary file"
        );
        assert!(editor.document.export.operation.is_none());
    });
}
