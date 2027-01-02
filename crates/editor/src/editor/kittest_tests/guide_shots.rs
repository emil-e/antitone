use super::*;
use crate::{
    colour_treatments::colour_film::Paper, geometry::QuarterTurns, processing::CaptureSetup,
    scopes::Plot,
};
use std::path::Path;
mod photochemical;

const WAIT: Duration = Duration::from_secs(600);

/// The walkthrough starts with just the scans, light and orientation. Opening the
/// finished project is a separate capture, so its grade cannot leak into the walkthrough.
#[test]
fn documented_states_render() {
    let roll = CaptureRoll::load();
    let roll_size = roll.scans.len();
    editor_harness_with_gpu(true, |mut harness, _, _, _| {
        prepare_window(&mut harness);
        harness.enter(|editor, cx| editor.add_raws(roll.scans.clone(), cx));
        wait_for_photo(&mut harness);
        assert_eq!(
            harness.read(|editor| editor.document.accepted().project.photos.len()),
            roll_size,
            "all scans must be imported"
        );
        orient_roll(&mut harness, roll.orientation);
        harness.read(|editor| {
            assert!(editor.calibration().is_none());
            assert!(
                editor
                    .document
                    .accepted()
                    .project
                    .rendering
                    .reproduction
                    .is_none()
            );
        });
        visit(&mut harness, roll.guide_photo);
        stage(&mut harness, "Conversion");
        if roll.finished.is_some() {
            click(&mut harness, "Capture Setup");
            workflow::enter_numeric(&mut harness, "Temperature", &roll.temperature.to_string());
            click(&mut harness, "Capture Setup");
        }
        settle_filmstrip(&mut harness);
        settle_inspection(&mut harness);
        capture(&mut harness, "getting-started-filmstrip");
        analyze(&mut harness, roll.finished.is_none());

        if roll.finished.is_some() {
            // Leave scan borders out of the photographs we grade and export.
            show_scan_geometry(&mut harness);
            click(&mut harness, "Auto-crop roll");
            wait_for_with_timeout(&mut harness, WAIT, |e| {
                e.document.auto_crop.reviewing() && !e.document.spatial.preparing()
            });
            settle_view(&mut harness);
            capture(&mut harness, "auto-crop");
            click(&mut harness, "Apply");
            wait_for(&mut harness, |e| !e.document.auto_crop.reviewing());
            harness.read(|editor| assert!(editor.photo_crop().is_some(), "{}", editor.status));
            click(&mut harness, "Scan geometry");
        }

        visit(&mut harness, 0);
        settle_positive(&mut harness);
        stage(&mut harness, "Conversion");
        capture(&mut harness, "window-overview");

        visit(&mut harness, roll.guide_photo);
        stage(&mut harness, "Rendering");
        select_paper(&mut harness, roll.paper());
        stage(&mut harness, "Photo");
        settle_view(&mut harness);
        let exposure = harness.read(|e| e.photo_settings().exposure);
        let refined = (exposure * 100.).round() / 100. + 0.25;
        workflow::enter_numeric(&mut harness, "Exposure", &format!("{refined:.2}"));
        harness.read(|e| assert!((e.photo_settings().exposure - refined).abs() < 1e-6));
        settle_positive(&mut harness);
        capture(&mut harness, "grading-photo");

        for (plot, name) in [
            (Plot::Vector, "scope-display"),
            (Plot::SceneVector, "scope-scene"),
            (Plot::Balance, "scope-balance"),
            (Plot::Luma, "scope-waveform"),
        ] {
            workflow::select_scope(&mut harness, plot);
            scope_binding::wait_scope(&mut harness);
            capture(&mut harness, name);
        }

        stage(&mut harness, "Rendering");
        select_process(&mut harness, "None");
        settle_positive(&mut harness);
        capture(&mut harness, "rendering-none");
        select_process(&mut harness, "Frontier");
        settle_positive(&mut harness);
        capture(&mut harness, "rendering-frontier");

        if roll.finished.is_some() {
            select_paper(&mut harness, roll.paper());
            stage(&mut harness, "Photo");
            settle_positive(&mut harness);
            local_tools(&mut harness);
        }
    });
    if let Some((path, index)) = &roll.finished {
        editor_harness_with_gpu(true, |mut harness, _, _, _| {
            prepare_window(&mut harness);
            open_project(&mut harness, path.clone());
            wait_for_photo(&mut harness);
            visit(&mut harness, *index);
            stage(&mut harness, "Photo");
            settle_positive(&mut harness);
            harness.read(|e| assert!(!e.document.dirty()));
            capture(&mut harness, "readme-hero");
        });
    }
    write_capture_sources(&roll);
}

struct CaptureRoll {
    scans: Vec<PathBuf>,
    orientation: Orientation,
    temperature: u16,
    guide_photo: usize,
    finished: Option<(PathBuf, usize)>,
}

impl CaptureRoll {
    fn load() -> Self {
        let Some(path) = std::env::var_os("ANTITONE_DOC_PROJECT").map(PathBuf::from) else {
            return Self {
                scans: vec![fixture("roll-0.dng"), fixture("roll-1.dng")],
                orientation: Orientation {
                    flip_vertical: true,
                    ..Default::default()
                },
                temperature: CaptureSetup::DEFAULT_TEMPERATURE,
                guide_photo: 1,
                finished: None,
            };
        };
        let project = crate::project::Project::load(&path).unwrap();
        let scans: Vec<_> = project
            .captures()
            .map(|capture| capture.resolve(Some(&path)))
            .collect();
        assert!(scans.len() >= 2, "the walkthrough needs a roll");
        let find = |variable: &str| {
            let filename = std::env::var(variable).unwrap_or_else(|_| panic!("set {variable}"));
            scans
                .iter()
                .position(|path| file_label(path) == filename)
                .unwrap_or_else(|| panic!("{variable}: {filename} is not in the project"))
        };
        let guide_photo = find("ANTITONE_DOC_GUIDE_PHOTO");
        let hero = find("ANTITONE_DOC_HERO");
        let Some(CaptureSetup::CameraWhite { temperature }) = project.input.capture_setup() else {
            panic!("the walkthrough uses camera scans under white light");
        };
        Self {
            scans,
            temperature,
            orientation: project.input.scan_orientation(),
            guide_photo,
            finished: Some((path, hero)),
        }
    }

    fn paper(&self) -> Paper {
        if self.finished.is_some() {
            Paper::from_id("kodak_supra_endura").expect("walkthrough paper")
        } else {
            Paper::default()
        }
    }
}

fn prepare_window(harness: &mut Harness<'_, Editor>) {
    harness.set_size(egui::vec2(1440., 900.));
    harness.update(|editor| {
        host::App::native_menu_installed(editor);
        host::App::preview_changed(editor, OutputTarget::Srgb, glam::DMat3::IDENTITY);
    });
    harness.step();
}

fn wait_for_photo(harness: &mut Harness<'_, Editor>) {
    wait_for_with_timeout(harness, WAIT, |e| {
        assert!(!e.dialogs.is_open(), "{}", e.status);
        !e.interaction_blocked()
            && !e.document.view().loading()
            && e.document.view().loaded().is_some()
    });
}

fn visit(harness: &mut Harness<'_, Editor>, index: usize) {
    harness.enter(|e, cx| {
        let id = e.document.accepted().project.photos[index].id;
        e.browse_photo(id, cx);
    });
    wait_for_photo(harness);
}

fn click(harness: &mut Harness<'_, Editor>, label: &str) {
    let role = egui::accesskit::Role::Button;
    scroll_to_control(harness, role, label);
    harness.get_by_role_and_label(role, label).click();
    frames(harness);
}

fn orient_roll(harness: &mut Harness<'_, Editor>, orientation: Orientation) {
    show_scan_geometry(harness);
    let turns: &[&str] = match orientation.turns {
        QuarterTurns::Zero => &[],
        QuarterTurns::One => &["Turn scans right"],
        QuarterTurns::Two => &["Turn scans right", "Turn scans right"],
        QuarterTurns::Three => &["Turn scans left"],
    };
    for action in turns
        .iter()
        .copied()
        .chain(
            orientation
                .flip_horizontal
                .then_some("Flip scans horizontally"),
        )
        .chain(orientation.flip_vertical.then_some("Flip scans vertically"))
    {
        click(harness, action);
    }
    harness.read(|e| {
        assert_eq!(
            e.document.accepted().project.input.scan_orientation(),
            orientation
        )
    });
    click(harness, "Scan geometry");
}

fn analyze(harness: &mut Harness<'_, Editor>, authored_fixture: bool) {
    // Capture optional recovery separately; the walkthrough uses automatic sampling.
    click(harness, super::analyze::MANUAL);
    wait_for_with_timeout(harness, WAIT, |e| !e.interaction_blocked());
    harness.read(|e| assert!(e.document.analysis_review().is_some(), "{}", e.status));
    settle_inspection(harness);
    let image = harness.read(|e| e.canvas_layout().unwrap().0.image);
    // The scan includes more holder above and below the square negative than at its sides.
    let inset = image.size() * egui::vec2(0.065, 0.215);
    drag(harness, image.min + inset, image.max - inset);
    harness.read(|e| assert!(e.test_pick_region().is_some()));
    capture(harness, "analyze-review");
    click(harness, "Cancel");

    if authored_fixture {
        // Supply the synthetic roll's declared clear plateaus to the real fitter.
        harness.update(|editor| {
            crate::editor::analysis::testing::AuthoredRebate::Roll.install(editor)
        });
    }
    click(harness, "Analyze roll…");
    wait_for_with_timeout(harness, WAIT, |e| {
        assert!(
            !e.dialogs.is_open() && e.document.analysis_review().is_none(),
            "{}",
            e.status
        );
        e.document.analysis_operation().is_none() && !e.interaction_blocked()
    });
    harness.read(|e| assert!(e.calibration().is_some(), "{}", e.status));
}

fn settle_inspection(harness: &mut Harness<'_, Editor>) {
    wait_for_with_timeout(harness, WAIT, |editor| {
        let working = &editor.document.view().preview().working;
        !working.updating
            && working.displayed.as_ref().is_some_and(|image| {
                editor.displayed_frame().is_some_and(|painted| {
                    painted.view().capture().is_inspection() && Arc::ptr_eq(painted.view(), image)
                })
            })
    });
}

fn settle_positive(harness: &mut Harness<'_, Editor>) {
    settle_filmstrip(harness);
    settle_view(harness);
}

fn settle_filmstrip(harness: &mut Harness<'_, Editor>) {
    wait_for_with_timeout(harness, WAIT, |e| {
        e.document
            .thumbnails
            .ready_count(&e.document.accepted(), e.preview_target())
            == e.document.accepted().project.photos.len()
    });
}

fn select_process(harness: &mut Harness<'_, Editor>, process: &str) {
    let role = egui::accesskit::Role::ComboBox;
    scroll_to_control(harness, role, "Process");
    harness.get_by_role_and_label(role, "Process").click();
    frames(harness);
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, process)
        .click();
    frames(harness);
}

fn select_paper(harness: &mut Harness<'_, Editor>, paper: Paper) {
    select_process(harness, "Colour print");
    let role = egui::accesskit::Role::ComboBox;
    scroll_to_control(harness, role, "Paper");
    harness.get_by_role_and_label(role, "Paper").click();
    frames(harness);
    harness.get_by_label(paper.name()).scroll_to_me();
    frames(harness);
    harness.get_by_label(paper.name()).click();
    frames(harness);
    harness.read(|e| {
        let document = e.document.accepted();
        let asset = document
            .project
            .rendering
            .reproduction
            .as_ref()
            .expect("paper applied");
        assert_eq!(asset.resolve().unwrap().name(), paper.name());
    });
}

fn write_capture_sources(roll: &CaptureRoll) {
    let Some(directory) = std::env::var_os("ANTITONE_UI_CAPTURE") else {
        return;
    };
    let input = if let Some((_, index)) = &roll.finished {
        format!(
            "{} real scans, {} to {}\nREADME hero: {} (saved project)\nWalkthrough: fresh import, Camera White at {} K, Analyze, Auto-crop, Supra Endura, then Photo +0.25 EV on {}\nComparison: None, Supra Endura and Frontier Standard, no simulated negative",
            roll.scans.len(),
            file_label(&roll.scans[0]),
            file_label(roll.scans.last().unwrap()),
            file_label(&roll.scans[*index]),
            roll.temperature,
            file_label(&roll.scans[roll.guide_photo]),
        )
    } else {
        format!(
            "{} synthetic fixtures (not for publication)",
            roll.scans.len()
        )
    };
    let record = format!(
        "Antitone {}, captured {}\nWindow 1440x900, harness density, sRGB preview\nInput: {input}\n\
         Regenerate with the procedure in assets/docs/README.md.\n",
        env!("CARGO_PKG_VERSION"),
        utc_date()
    );
    std::fs::write(Path::new(&directory).join("SOURCES.txt"), record).unwrap();
}

/// The capture date as `YYYY-MM-DD` (UTC), without pulling in a date library.
fn utc_date() -> String {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        / 86_400;
    // Civil-date conversion from days since the 1970 epoch.
    let days = days as i64 + 719_468;
    let era = days / 146_097;
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

fn file_label(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}

fn local_tools(h: &mut Harness<'_, Editor>) {
    adjustment_layers::show_layers(h);
    click(h, "Add linear");
    let image = h.read(|e| e.canvas_layout().unwrap().0.image);
    let at = |y| image.lerp_inside(egui::vec2(0.5, y));
    drag(h, at(0.13), at(0.39));
    frames(h);
    h.read(|e| assert!(e.masking(), "{}", e.status));
    if !h.read(|e| e.document.viewer.visit.panel.layers.show_coverage()) {
        h.get_by_label("Mask overlay").click();
        frames(h);
    }
    capture(h, "sky-mask");
    click(h, "Done");

    click(h, "Find dust");
    wait_for_with_timeout(h, WAIT, |e| {
        assert!(e.finding_dust(), "{}", e.status);
        e.status.get() == "Review the suggested locations"
    });
    click(h, "Inspect candidate 1");
    wait_for_with_timeout(h, WAIT, |e| {
        e.document.view().viewport().zoom == Some(1.) && e.document.view().preview().working.idle()
    });
    // The two visible patches render independently of the 100% canvas.
    find_dust::wait_patch(h, 1);
    find_dust::wait_patch(h, 2);
    capture(h, "find-dust");
    click(h, "Uncheck all");
    h.get_by_label("#1").click();
    frames(h);
    click(h, "Create 1 repair");
    wait_for_with_timeout(h, WAIT, |e| !e.finding_dust());
    wait_for_repairs(h, 1);

    click(h, "Repair");
    let [x, y] = h.read(|e| {
        let document = e.document.accepted();
        let mask = &document
            .repairs(e.document.view().id().unwrap())
            .unwrap()
            .repairs()[0]
            .mask;
        mask.selected_points().next().unwrap()
    });
    let point = egui::pos2(x as f32 + 0.5, y as f32 + 0.5);
    click_photo_at(h, point, egui::Modifiers::NONE);
    frames(h);
    h.read(|e| assert!(e.selected_repair().is_some()));
    capture(h, "repair");
}

/// Paints a few frames without waiting for idle: full-resolution thumbnail work
/// keeps requesting repaints, so run-until-idle would exceed the harness step
/// bound while it streams.
fn frames(harness: &mut Harness<'_, Editor>) {
    for _ in 0..3 {
        harness.step();
    }
}

/// Waits until the canvas's working view matches the current positive
/// processing — the state the workflow actually leaves the view in. Capturing
/// earlier records the provisional preview instead of the graded view.
fn settle_view(harness: &mut Harness<'_, Editor>) {
    wait_for_with_timeout(harness, Duration::from_secs(600), |e| {
        let working = &e.document.view().preview().working;
        assert!(working.error().is_none(), "{:?}", working.error());
        if working.revision().is_none() {
            return false;
        }
        let expected = e.expected_preview().unwrap();
        !working.updating
            && working.displayed.as_ref().is_some_and(|view| {
                view.capture()
                    .recipe()
                    .is_some_and(|recipe| recipe.as_ref() == &expected)
                    && view.target() == e.preview_target()
            })
    });
    frames(harness);
}

/// Renders one documented state. The harness paints a pointer triangle at the last
/// clicked control, so the pointer is dropped first: the images show the window as a
/// reader sees it.
fn capture(harness: &mut Harness<'_, Editor>, name: &str) {
    harness.event(egui::Event::PointerGone);
    harness.step();
    save_capture(&harness.render().unwrap(), name);
}
