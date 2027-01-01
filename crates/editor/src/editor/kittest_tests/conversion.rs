use super::{workflow::enter_numeric, *};
use crate::{
    editor::history::Direction,
    processing::{Characteristic, Illumination, InputSettings},
};
use egui::accesskit::Role;

fn click(h: &mut Harness<'_, Editor>, role: Role, name: &str) {
    scroll_to_control(h, role, name);
    h.get_by_role_and_label(role, name).click();
    h.step();
}

fn capture_scan_light(h: &mut Harness<'_, Editor>, name: &str) {
    if std::env::var_os("ANTITONE_UI_CAPTURE").is_some() {
        workflow::wait_settled(h);
        scroll_to_control(h, Role::RadioButton, "Colour");
        h.event(egui::Event::PointerGone);
        h.step();
        save_capture(&h.render().unwrap(), name);
    }
}

#[test]
fn scan_light_reinterprets_the_loaded_scan_without_recalibration() {
    tools::calibrated_harness(|mut h| {
        stage(&mut h, "Conversion");
        scroll_to_control(&mut h, Role::Button, "Scan light");
        assert!(h.query_by_label("White light · 6500 K").is_some());
        assert!(
            h.query_by_role_and_label(Role::ComboBox, "Light source")
                .is_none()
        );
        let (original, visit) =
            h.read(|e| (e.document.accepted().project.clone(), e.visit_lifetime()));

        click(&mut h, Role::Button, "Scan light");
        enter_numeric(&mut h, "Temperature", "4500");
        let mut white = original.clone();
        white.input.scan_mut().unwrap().illumination = Illumination::White { temperature: 4500 };
        h.read(|e| assert_eq!(e.document.accepted().project, white));
        capture_scan_light(&mut h, "conversion-scan-light");
        click(&mut h, Role::ComboBox, "Light source");
        click(&mut h, Role::Button, "RGB");
        workflow::wait_settled(&mut h);
        assert!(
            h.query_by_role_and_label(Role::SpinButton, "Temperature")
                .is_none()
        );
        let mut rgb = original.clone();
        rgb.input.scan_mut().unwrap().illumination = Illumination::NarrowbandRgb {};
        h.read(|e| assert_eq!(e.document.accepted().project, rgb));
        h.enter(|editor, cx| editor.restore_history(Direction::Undo, cx));
        scroll_to_control(&mut h, Role::SpinButton, "Temperature");
        h.read(|e| assert_eq!(e.document.accepted().project, white));
        click(&mut h, Role::Button, "Reset Scan light");
        workflow::wait_settled(&mut h);
        h.read(|e| {
            assert_eq!(e.document.accepted().project, original);
            assert!(visit.is_live());
            assert!(!e.document.view().showing_source());
        });
    });
}

#[test]
fn scan_light_is_automatic_for_triples_and_editable_for_added_single_captures() {
    use crate::project::{Photo, Project, Save, Source};

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("triple.antitone");
    let captures =
        [4000, 9000, 16000].map(|code| crate::raw_fixture::bayer_dng_with_rgb([code; 3]));
    let inputs = captures
        .each_ref()
        .map(|file| Source::capture(file.path().to_owned()));
    let mut project = Project {
        input: InputSettings::negative(crate::processing::Calibration {
            dmin: glam::DVec3::splat(0.8),
        }),
        ..Default::default()
    };
    project.input.scan_mut().unwrap().illumination = Illumination::White { temperature: 4500 };
    let triple = project
        .add_photo(Photo::new(Source::Rgb {
            inputs: Box::new(inputs),
        }))
        .unwrap();
    project.save(&path, Save::New).unwrap();

    editor_harness(|mut h, _| {
        open_project(&mut h, path);
        wait_opened_photo(&mut h);
        stage(&mut h, "Conversion");
        scroll_to_control(&mut h, Role::Button, "Analyze roll…");
        assert!(
            h.query_by_label("RGB (automatic for three-capture scans)")
                .is_some()
        );
        for (role, label) in [
            (Role::Button, "Scan light"),
            (Role::Button, "Reset Scan light"),
            (Role::ComboBox, "Light source"),
            (Role::SpinButton, "Temperature"),
        ] {
            assert!(h.query_by_role_and_label(role, label).is_none(), "{label}");
        }
        h.read(|e| {
            assert_eq!(e.input(), project.input);
            assert!(!e.document.dirty());
        });
        capture_scan_light(&mut h, "conversion-triple");

        h.enter(|editor, cx| editor.add_raws(vec![fixture("patches.dng")], cx));
        wait_for(&mut h, |e| e.document.importing.is_none());
        click(&mut h, Role::Button, "Scan light · single captures");
        assert!(
            h.query_by_label("Three-capture scans use RGB automatically.")
                .is_some()
        );
        scroll_to_control(&mut h, Role::SpinButton, "Temperature");
        h.read(|e| {
            assert_eq!(e.document.view().id(), Some(triple));
            assert_eq!(e.input(), project.input);
        });
        capture_scan_light(&mut h, "conversion-mixed");
        click(&mut h, Role::ComboBox, "Light source");
        click(&mut h, Role::Button, "RGB");
        project.input.scan_mut().unwrap().illumination = Illumination::NarrowbandRgb {};
        h.read(|e| assert_eq!(e.input(), project.input));
    });
}

#[test]
fn film_material_is_one_undoable_change_and_only_colour_offers_colour_calibration() {
    tools::calibrated_harness(|mut h| {
        let (original, visit) = h.update(|editor| {
            editor.set_balance(Balance {
                warmth: 0.1,
                tint: 0.2,
            });
            editor.set_characteristic(Characteristic {
                gamma: 0.85,
                toe: 1.1,
                shoulder: 0.01,
            });
            {
                let mut document = editor.document.fixture();
                let InputSettings::Film {
                    baseline,
                    noise_reduction,
                    scan,
                    ..
                } = &mut document.project.input
                else {
                    unreachable!()
                };
                baseline.wb.warmth = 0.2;
                baseline.exposure = -1.;
                noise_reduction.chroma = 0.55;
                noise_reduction.luminance = 0.25;
                scan.illumination = Illumination::NarrowbandRgb {};
            }
            (
                editor.document.accepted().project.clone(),
                editor.visit_lifetime(),
            )
        });
        stage(&mut h, "Conversion");
        click(&mut h, Role::Button, "Noise Reduction");
        let colour_controls = [
            (Role::Button, "Scan light"),
            (Role::Button, "White balance"),
            (Role::Button, "Hold midtone colour"),
            (Role::Button, calibration::GAMMA_PICK_LABEL),
            (Role::SpinButton, "Chroma"),
        ];
        for (role, label) in colour_controls {
            scroll_to_control(&mut h, role, label);
        }
        assert!(h.query_by_label("Gamma balance wheel").is_some());
        if std::env::var_os("ANTITONE_UI_CAPTURE").is_some() {
            h.get_by_label("Gamma balance wheel").scroll_to_me();
            h.event(egui::Event::PointerGone);
            h.try_run_realtime().unwrap();
            save_capture(&h.render().unwrap(), "conversion-gamma-balance");
        }
        picking::open(&mut h, PickerCase::Gamma);
        h.read(|e| assert!(e.test_pick().is_some()));
        click(&mut h, Role::RadioButton, "B&W");
        h.read(|e| assert_eq!(e.test_pick(), Some(calibration::GAMMA)));
        h.key_press(egui::Key::Escape);
        h.step();
        workflow::wait_settled(&mut h);
        for (role, label) in colour_controls {
            assert!(h.query_by_role_and_label(role, label).is_none(), "{label}");
        }
        if std::env::var_os("ANTITONE_UI_CAPTURE").is_some() {
            scroll_to_control(&mut h, Role::RadioButton, "B&W");
            h.event(egui::Event::PointerGone);
            h.step();
            save_capture(&h.render().unwrap(), "conversion-black-and-white");
        }
        assert!(h.query_by_label("Gamma balance wheel").is_none());
        for label in ["Analyze roll…", "Pick Dmin (film base)", "Exposure"] {
            scroll_to_control(&mut h, Role::Button, label);
        }
        scroll_to_control(&mut h, Role::SpinButton, "Luminance");
        let bw = h.read(|e| {
            assert!(e.test_pick().is_none());
            assert!(e.input().is_black_and_white());
            assert_eq!(e.input().calibration(), original.input.calibration());
            assert_eq!(e.characteristic(), Characteristic::black_and_white());
            assert_eq!(e.input().film_baseline().wb, Balance::default());
            assert_eq!(e.input().film_baseline().exposure, -1.);
            assert_eq!(e.input().noise_reduction().unwrap().chroma, 0.);
            assert_eq!(e.input().noise_reduction().unwrap().luminance, 0.25);
            assert!(!e.document.view().showing_source());
            e.document.accepted().project.clone()
        });
        h.enter(|editor, cx| editor.restore_history(Direction::Undo, cx));
        h.read(|e| assert_eq!(e.document.accepted().project, original));
        h.enter(|editor, cx| editor.restore_history(Direction::Redo, cx));
        h.read(|e| assert_eq!(e.document.accepted().project, bw));
        enter_numeric(&mut h, "Gamma", "0.93");
        h.read(|e| {
            assert_eq!(e.gamma(), 0.93);
        });
        click(&mut h, Role::Button, "Reset Calibration");
        h.read(|e| {
            assert_eq!(e.dmin(), None);
            assert_eq!(e.characteristic(), Characteristic::black_and_white());
        });
        h.enter(|editor, cx| editor.restore_history(Direction::Undo, cx));
        h.read(|e| assert_eq!(e.gamma(), 0.93));
        click(&mut h, Role::RadioButton, "Colour");
        workflow::wait_settled(&mut h);
        h.read(|e| {
            assert_eq!(e.characteristic(), Characteristic::colour());
            assert_eq!(e.gamma_balance(), Balance::default());
            assert_eq!(e.input().film_baseline(), original.input.film_baseline());
            assert_eq!(
                e.input().noise_reduction(),
                original.input.noise_reduction()
            );
            assert_eq!(e.input().scan(), original.input.scan());
            assert_eq!(e.input().calibration(), original.input.calibration());
            assert_eq!(e.document.accepted().project.photos, original.photos);
            assert!(visit.is_live());
        });
    });
}
