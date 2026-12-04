use super::*;

#[test]
#[ignore = "requires a private ANTITONE_DUST_TEST_RAW with several findings"]
fn private_find_dust_review_and_repaired_canvas() {
    let raw = PathBuf::from(std::env::var_os("ANTITONE_DUST_TEST_RAW").unwrap());
    editor_harness(|mut h, capture| {
        h.enter(|e, cx| e.add_raws(vec![raw], cx));
        wait_opened_photo(&mut h);
        h.update(|e| {
            let source = &e.active_canvas().ready.as_ref().unwrap().developed;
            let camera = source.camera_image().unwrap();
            let area = source.area();
            let mut channels: [Vec<f64>; 3] = Default::default();
            for y in (area.y + area.height / 4..area.bottom() - area.height / 4).step_by(97) {
                for x in (area.x + area.width / 4..area.right() - area.width / 4).step_by(97) {
                    let rgb = camera.pixel(x, y).unwrap().to_array();
                    for i in 0..3 {
                        channels[i].push(rgb[i]);
                    }
                }
            }
            for c in &mut channels {
                c.sort_by(f64::total_cmp);
            }
            e.set_dmin(Some(DVec3::from_array(std::array::from_fn(|i| {
                channels[i][channels[i].len() * 98 / 100]
            }))));
            e.set_dmax(Some(DVec3::from_array(std::array::from_fn(|i| {
                channels[i][channels[i].len() / 10].max(1e-6)
            }))));
            e.set_gamma(1.0);
            e.photo_settings_mut().exposure = 1.5;
            e.document.source = false;
        });
        stage(&mut h, "Photo");
        let before = h.read(|e| e.document.state.project.clone());
        let open = |h: &mut Harness<'_, Editor>| {
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Find dust")
                .click();
            h.step();
            h.read(|e| assert!(e.finding_dust() && !e.dusting(), "{}", e.status));
        };
        open(&mut h);
        wait_for(&mut h, |e| e.activities.has_modal());
        h.update(|e| e.activities.elapse(Duration::from_secs(1)));
        h.run_steps(3);
        h.get_by_label("Cancel search").click();
        h.step();
        wait_for(&mut h, |e| !e.finding_dust());
        open(&mut h);
        wait_for_with_timeout(&mut h, Duration::from_secs(90), |e| {
            e.status == "Review the suggested locations"
        });
        let wait_patch = |h: &mut Harness<'_, Editor>, rank: usize| {
            let until = std::time::Instant::now() + Duration::from_secs(30);
            while h
                .query_by_label(&format!("Inspect candidate {rank}"))
                .is_none()
            {
                assert!(
                    std::time::Instant::now() < until,
                    "visible patch {rank} did not render"
                );
                h.step();
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        h.step();
        wait_patch(&mut h, 1);
        save_capture(&h.render().unwrap(), "find-fit");
        let count = (1..=1201)
            .find(|n| h.query_by_label(&format!("#{n}")).is_none())
            .unwrap()
            - 1;
        assert!(count >= 2);
        let rank: usize = std::env::var("ANTITONE_DUST_TEST_RANK")
            .ok()
            .map_or(1, |v| v.parse().unwrap());
        let press = |h: &mut Harness<'_, Editor>, label: &str| {
            h.get_by_label(label).scroll_to_me();
            for _ in 0..24 {
                h.step();
            }
            h.get_by_label(label).click();
            h.step();
        };
        press(&mut h, "Uncheck all");
        let track = h
            .get_by_role_and_label(egui::accesskit::Role::Slider, "Sensitivity")
            .rect();
        drag(
            &mut h,
            track.center(),
            track.right_center() - egui::vec2(1., 0.),
        );
        h.get_by_label(&format!("#{}", count + 1));
        let wider = h
            .get_by_role_and_label(egui::accesskit::Role::Slider, "Sensitivity")
            .rect();
        assert!(
            (wider.left() - track.left()).abs() < 1. && (wider.width() - track.width()).abs() < 1.,
            "sidebar shifted: {track:?} -> {wider:?}"
        );
        drag(
            &mut h,
            track.right_center() - egui::vec2(1., 0.),
            track.center(),
        );
        h.get_by_label("Create 0 repairs");
        assert!(h.query_by_label(&format!("#{}", count + 1)).is_none());
        press(&mut h, &format!("#{rank}"));
        wait_patch(&mut h, rank);
        press(&mut h, &format!("Inspect candidate {rank}"));
        h.step();
        wait_for(&mut h, |e| {
            e.active_canvas().viewport.zoom == Some(1.) && e.document.visit.working_view.idle()
        });
        h.read(|e| assert_eq!(before, e.document.state.project));
        save_capture(&h.render().unwrap(), "find-inspection");
        press(&mut h, "Create 1 repair");
        h.step();
        wait_for_with_timeout(&mut h, Duration::from_secs(180), |e| !e.finding_dust());
        h.read(|e| assert_ne!(before, e.document.state.project, "{}", e.status));
        ready(&mut h, 1);
        h.step();
        let repaired = h.read(|e| e.dust_images()[0].clone());
        assert!(!repaired.pixels().is_empty());
        let save_detail = |h: &mut Harness<'_, Editor>, name: &str| {
            save_capture(&h.render().unwrap(), name);
            if let Some(dir) = std::env::var_os("ANTITONE_UI_CAPTURE") {
                let (layout, ppp) = h.read(|e| e.canvas_frame.layout.unwrap());
                let center = layout.canvas.center() * ppp;
                let c = capture.borrow();
                let mut bytes = Vec::new();
                for y in center.y as usize - 128..center.y as usize + 128 {
                    for x in center.x as usize - 128..center.x as usize + 128 {
                        for v in &c.pixels[y * c.size[0] as usize + x][..3] {
                            bytes.extend(v.to_le_bytes());
                        }
                    }
                }
                std::fs::write(PathBuf::from(dir).join(format!("{name}-256.f32")), bytes).unwrap();
            }
        };
        save_detail(&mut h, "find-repaired");
        h.enter(|e, cx| e.restore_history(Direction::Undo, cx));
        ready(&mut h, 0);
        h.read(|e| assert_eq!(before, e.document.state.project));
        h.step();
        save_detail(&mut h, "find-unrepaired");
    });
}
