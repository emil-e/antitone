use super::*;
use crate::{
    panasonic_fixture,
    processing::InputSettings,
    project::Save,
    raw::{Rect, capture},
};

#[cfg(target_os = "macos")]
#[test]
fn corrected_rw2_import_reopen_view_and_bounded_exports() {
    let file = panasonic_fixture::source(Some(panasonic_fixture::distortion()), true);
    let header = capture::inspect(file.path()).unwrap();
    assert!(matches!(
        header.corrections.reconstructed.as_slice(),
        [capture::Correction::Radial(_)]
    ));
    super::raw_formats::import_reopen_view_and_bounded_exports(&[file.path().to_owned()]);
}

#[test]
fn switching_input_stage_preserves_corrected_rw2_geometry() {
    let fixture = panasonic_fixture::source(Some(panasonic_fixture::distortion()), true);
    let path = fixture.path();
    // The square aspect crop begins at (20, 4); the warp trims three sites on each side.
    let corrected_area = Rect::from([23, 7, 82, 82]);
    let mut document = Document::default();
    document.import(&[path.to_owned()]).unwrap();
    let id = document.project.photos[0].id;
    assert_eq!(Rect::from(document.fixture_area(id)), corrected_area);
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("corrected.antitone");
    document.save(&project, Save::New).unwrap();

    let mut opened = Document::open(&project).unwrap();
    let loader = capture_loading::CaptureLoader::new();
    let mut previous = None;
    for input in [InputSettings::default(), InputSettings::Digital {}] {
        opened.project.input = input;
        let source = crate::editor::prepare_photo(&opened, id, &loader, None).capture;
        assert_eq!(source.area(), corrected_area);
        let samples = camera_cells(source.inputs().first());
        assert_eq!(samples.len(), 82 * 82);
        assert!(
            samples
                .iter()
                .all(|pixel| pixel[..3].iter().all(|v| v.is_finite()))
        );
        // Subpixel reconstruction must not snap the corrected frame to RGB16.
        assert!(samples.iter().any(|pixel| pixel[..3].iter().any(|&v| {
            let code = v * f32::from(u16::MAX);
            (code - code.round()).abs() > 0.25
        })));
        if let Some(first) = &previous {
            assert_eq!(
                &samples, first,
                "stage switch must not alter corrected camera light"
            );
        } else {
            previous = Some(samples);
        }
    }
    loader.close();
}
