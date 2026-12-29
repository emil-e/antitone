use super::*;

#[test]
fn fractional_and_hdr_camera_light_preserve_internal_boundaries_without_encoding() {
    let size = [192, 128];
    for (inside, outside) in [
        (
            60000. * std::f32::consts::SQRT_2,
            50000. * std::f32::consts::SQRT_2,
        ),
        (100.375, 100.125),
        (0.375, 0.3125),
        (-0.0001, -0.0002),
        (1., 1. + 0.25 / 65535.),
        (65535., 65535.25),
    ] {
        let rgb: Vec<_> = (0..size[1])
            .flat_map(|y| {
                (0..size[0]).map(move |x| {
                    [if (24..168).contains(&x) && (16..112).contains(&y) {
                        inside
                    } else {
                        outside
                    }; 3]
                })
            })
            .collect();
        let evidence = Evidence::observe(size, &rgb).unwrap();
        for (side, position) in [
            ("left", 24.),
            ("right", 168.),
            ("top", 16.),
            ("bottom", 112.),
        ] {
            assert!(
                evidence.lines[side]
                    .iter()
                    .any(|line| (line.midpoint_pixel - position).abs() < 4.),
                "{inside}/{outside}: missing {side} boundary: {evidence:?}"
            );
        }
        let capture = Capture::new([11, 17, 1920, 1280].into(), size, rgb, evidence).unwrap();
        assert!(
            !capture.group.families.is_empty(),
            "flat backgrounds must retain useful lines"
        );
        assert!(
            capture
                .group
                .families
                .iter()
                .all(|family| family.score.is_finite())
        );
    }
}

#[test]
fn flat_dark_fractional_and_hdr_fields_do_not_invent_lines() {
    for value in [-0.125, 0., 0.25, 1., 1.5, 100.125, 65535., 262140.] {
        let evidence = Evidence::observe([32, 24], &vec![[value; 3]; 32 * 24]).unwrap();
        assert!(
            evidence
                .lines
                .values()
                .chain(evidence.segments.values())
                .all(Vec::is_empty)
        );
    }
}

#[test]
fn camera_raster_boundaries_reject_nonfinite_samples() {
    let size = [32, 24];
    let rgb = vec![[100.; 3]; 32 * 24];
    let evidence = Evidence::observe(size, &rgb).unwrap();
    for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut rgb = rgb.clone();
        rgb[17][1] = value;
        assert!(Evidence::observe(size, &rgb).is_err());
        assert!(Capture::new([11, 17, 320, 240].into(), size, rgb, evidence.clone()).is_err());
    }
}

#[test]
fn material_support_excludes_nonfilm_footprints_and_their_inset_without_inventing_camera_edges() {
    let active = SourceRegion::from([20, 30, 160, 160]);
    for nonfilm in ['L', 'H', 'U'] {
        let material = Material {
            size: [16, 16],
            xs: vec![2, 6, 10, 14],
            ys: vec![2, 6, 10, 14],
            labels: format!("{nonfilm}FFH").repeat(4),
        };
        material.validate().unwrap();
        assert!(!material.contains_footprint([64, 50, 8, 8].into(), active, 0.));
        assert!(material.contains_footprint([66, 50, 8, 8].into(), active, 0.));
        assert!(!material.contains_footprint([66, 50, 8, 8].into(), active, 2.));
        assert!(material.contains_footprint([136, 50, 8, 8].into(), active, 0.));
        assert!(!material.contains_footprint([136, 50, 8, 8].into(), active, 2.));
        assert!(!material.contains_footprint([138, 50, 8, 8].into(), active, 0.));
    }
    let material = Material {
        size: [16, 16],
        xs: vec![2, 6, 10, 14],
        ys: vec![2, 6, 10, 14],
        labels: "F".repeat(16),
    };
    assert!(material.contains_footprint([20, 30, 8, 8].into(), active, 4.));
    assert!(material.contains_footprint([172, 182, 8, 8].into(), active, 4.));
    assert!(!material.contains_footprint([19, 30, 8, 8].into(), active, 0.));
}

#[test]
fn authored_opening_and_picture_keep_distinct_full_footprint_membership() {
    let active = SourceRegion {
        x: 12,
        y: 20,
        width: 192,
        height: 128,
    };
    let mut areas = Areas::default();
    areas.edit_opening(Coverage::rectangle(SourceRegion {
        x: 22,
        y: 30,
        width: 172,
        height: 108,
    }));
    areas.edit_picture(Coverage::rectangle(SourceRegion {
        x: 32,
        y: 40,
        width: 152,
        height: 88,
    }));
    assert!(areas.contains_footprint(
        SourceRegion {
            x: 24,
            y: 32,
            width: 8,
            height: 8
        },
        active,
        false
    ));
    assert!(!areas.contains_footprint(
        SourceRegion {
            x: 24,
            y: 32,
            width: 8,
            height: 8
        },
        active,
        true
    ));
    assert!(!areas.contains_footprint(
        SourceRegion {
            x: 18,
            y: 32,
            width: 8,
            height: 8
        },
        active,
        false
    ));
    assert!(areas.contains_footprint(
        SourceRegion {
            x: 40,
            y: 50,
            width: 8,
            height: 8
        },
        active,
        true
    ));
    areas.validate(active).unwrap();
}

#[test]
fn authored_geometry_replaces_automatic_masks_and_half_planes() {
    let mut a = Areas {
        material: Some(Material {
            size: [16, 16],
            xs: vec![0, 15],
            ys: vec![0, 15],
            labels: "HFLF".into(),
        }),
        picture_constraints: vec![[1., 0., 100.]],
        ..Areas::default()
    };
    let q = Coverage::rectangle(SourceRegion {
        x: 0,
        y: 0,
        width: 16,
        height: 16,
    });
    a.edit_opening(q);
    a.edit_picture(q);
    assert!(a.material.is_none() && a.picture_constraints.is_empty());
    assert!(a.opening_edited && a.picture_edited);
}

#[test]
fn material_rejects_malformed_grids_and_checks_interior_cells_not_just_corners() {
    let mut m = Material {
        size: [24, 24],
        xs: vec![0, 12, 23],
        ys: vec![0, 12, 23],
        labels: "FFFFHFFFF".into(),
    };
    m.validate().unwrap();
    m.labels.push('F');
    assert!(m.validate().is_err());
    m.labels.pop();
    let active = SourceRegion {
        x: 0,
        y: 0,
        width: 24,
        height: 24,
    };
    let q = Coverage::rectangle(active).corners().map(|p| p.0);
    let a = Areas {
        opening: Some(q),
        picture: Some(q),
        material: Some(m),
        ..Areas::default()
    };
    assert!(!a.contains_footprint(
        SourceRegion {
            x: 2,
            y: 2,
            width: 20,
            height: 20
        },
        active,
        true
    ));
}

#[cfg(feature = "raw")]
mod comparison;
mod opening_tests;
mod rectangles_tests;

#[cfg(feature = "raw")]
#[test]
#[ignore = "Explicit retained private camera-code evidence comparison; no RAWs are modified"]
fn retained_rectangle_baseline_parity() {
    use std::path::{Path, PathBuf};
    let root = PathBuf::from(
        std::env::var_os("ANTITONE_REGION_EVIDENCE").expect("ANTITONE_REGION_EVIDENCE"),
    );
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("roll-input/rolls.json")).unwrap())
            .unwrap();
    let filter = std::env::var("ANTITONE_REGION_ROLL").ok();

    fn pixels(path: &Path) -> Vec<[f32; 3]> {
        std::fs::read(path)
            .unwrap()
            .as_chunks::<6>()
            .0
            .iter()
            .map(|v| {
                std::array::from_fn(|c| {
                    f32::from(u16::from_le_bytes([v[2 * c], v[2 * c + 1]])) / 65535.
                })
            })
            .collect()
    }
    let native = std::env::var_os("ANTITONE_REGION_NATIVE").is_some();
    let mut checked = 0;
    let mut errors = vec![];
    for roll in manifest["rolls"].as_array().unwrap() {
        let name = roll["name"].as_str().unwrap();
        if filter.as_ref().is_some_and(|f| f != name) {
            continue;
        }
        let mut captures = vec![];
        let mut names = vec![];
        for photo in roll["photos"].as_array().unwrap() {
            let name = Path::new(photo.as_str().unwrap())
                .file_stem()
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned();
            let m: serde_json::Value = serde_json::from_slice(
                &std::fs::read(root.join(format!("roll-input/proxies/{name}.json"))).unwrap(),
            )
            .unwrap();
            let area: [u32; 4] = serde_json::from_value(m["active_area"].clone()).unwrap();
            let size = serde_json::from_value(m["proxy_size"].clone()).unwrap();
            let rgb = pixels(&root.join(format!("roll-input/proxies/{name}.rgb16")));
            let evidence: Evidence = serde_json::from_slice(
                &std::fs::read(root.join(format!("roll-evidence/{name}.json"))).unwrap(),
            )
            .unwrap();
            let evidence = if native {
                Evidence::observe(size, &rgb).unwrap()
            } else {
                evidence
            };
            captures.push(Capture::new(area.into(), size, rgb, evidence).unwrap());
            names.push(name);
        }
        let model = RollModel::fit(&captures).unwrap();
        let tsv = std::fs::read_to_string(
            root.join(format!("rectangle-populations-associated/{name}.tsv")),
        )
        .unwrap();
        let mut frame = String::new();
        let mut expected =
            std::collections::BTreeMap::<String, std::collections::BTreeMap<[u32; 2], u8>>::new();
        for line in tsv.lines() {
            let fields: Vec<_> = line.split('\t').collect();
            if fields[0] == "FRAME" {
                frame = Path::new(fields[1])
                    .file_stem()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .to_owned();
                expected.insert(frame.clone(), Default::default());
            } else {
                expected.get_mut(&frame).unwrap().insert(
                    [fields[1].parse().unwrap(), fields[2].parse().unwrap()],
                    fields[3].parse().unwrap(),
                );
            }
        }
        for (i, (capture, name)) in captures.iter().zip(&names).enumerate() {
            let fine = root.join(format!("rectangle-measurements/{name}.json"));
            let (size, rgb) = if fine.exists() {
                let m: serde_json::Value =
                    serde_json::from_slice(&std::fs::read(fine).unwrap()).unwrap();
                (
                    serde_json::from_value(m["proxy_size"].clone()).unwrap(),
                    pixels(&root.join(format!("rectangle-measurements/{name}.rgb16"))),
                )
            } else {
                (capture.size, capture.rgb.clone())
            };
            let a = model.local_areas(i, capture, size, &rgb).unwrap();
            let old: serde_json::Value = serde_json::from_slice(
                &std::fs::read(root.join(format!(
                    "rectangle-populations-associated/regions/{name}.json"
                )))
                .unwrap(),
            )
            .unwrap();
            let r = &old["rectangle_support"];
            for (key, q) in [("opening", a.opening), ("picture", a.picture)] {
                let expected: Option<Quad> =
                    serde_json::from_value(r[key]["polygon"].clone()).unwrap();
                let expected = expected.map(|q| q.map(|p| capture.source_point(p)));
                let delta = match (q, expected) {
                    (Some(a), Some(b)) => a
                        .iter()
                        .flatten()
                        .zip(b.iter().flatten())
                        .map(|(a, b)| (a - b).abs())
                        .fold(0., f64::max),
                    (None, None) => 0.,
                    _ => f64::INFINITY,
                };
                if delta > 1e-7 {
                    errors.push(format!("{name} {key}: {delta}"));
                }
            }
            let active = capture.area;
            let budget = 8192usize;
            let columns = ((budget as f64 * f64::from(active.width) / f64::from(active.height))
                .sqrt() as usize)
                .max(1)
                .min(budget)
                .min((active.width / 8) as usize);
            let rows = (budget / columns).min((active.height / 8) as usize);
            let raster =
                crate::geometry::SourceRaster::new(active, [columns as u32, rows as u32]).unwrap();
            let mut actual = std::collections::BTreeMap::new();
            for y in 0..rows {
                for x in 0..columns {
                    let p = raster.source_pixel([x as u32, y as u32]).unwrap();
                    let footprint = SourceRegion {
                        x: p[0] - 4,
                        y: p[1] - 4,
                        width: 8,
                        height: 8,
                    };
                    let flags = u8::from(a.contains_footprint(footprint, active, false))
                        + 2 * u8::from(a.contains_footprint(footprint, active, true));
                    if flags > 0 {
                        actual.insert(p, flags);
                    }
                }
            }
            if actual != expected[name] {
                errors.push(format!("{name}: original-centre membership differs"));
            }
            checked += 1;
        }
        eprintln!(
            "{name}: checked {} photos; {} differences",
            captures.len(),
            errors.len()
        );
    }
    eprintln!("{}", errors.join("\n"));
    assert!(checked > 0);
    assert!(
        errors.is_empty(),
        "{checked} photos, {} baseline differences",
        errors.len()
    );
}
