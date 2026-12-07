use super::*;
use crate::spatial_metadata::{Boundary, CommonSize, Group, Metadata, Region, SourceRegions};

fn attach_film(request: &mut Request, index: usize, boundaries: [Boundary; 4]) {
    let id = request.document.project.sources[index].id;
    let sources: Vec<_> = request
        .document
        .spatial_inputs()
        .into_iter()
        .map(|input| SourceRegions {
            film: (input.source == id).then(|| Region {
                angle: 0.,
                skew: 0.,
                boundaries: boundaries.clone(),
            }),
            input,
            observation: None,
            picture: None,
            holder_opening: None,
            sampling: Default::default(),
            material: None,
        })
        .collect();
    let metadata = Metadata {
        groups: vec![Group {
            white_balance: sources[0].input.development.white_balance,
            common_size: CommonSize::fit(&sources),
            sources,
        }],
        ..Default::default()
    };
    metadata.validate().unwrap();
    request.document.spatial_metadata = Arc::new(metadata.clone());
    assert_eq!(
        request.document.ready_spatial_metadata(),
        metadata,
        "the fixture must actually supply fresh film support"
    );
}

// This fixture is smaller than the cache limit: each cached site is one original
// pixel. Independently enumerate the source-wide 90x91 statistical strata.
fn statistical_sites(source: &DevelopedSource) -> Vec<[u32; 2]> {
    assert_eq!(array(source.area()), [8, 8, 496, 496]);
    (0..91)
        .flat_map(|y| {
            (0..90).map(move |x| [8 + (2 * x + 1) * 496 / 180, 8 + (2 * y + 1) * 496 / 182])
        })
        .collect()
}

fn left_edge(x: f64) -> [Boundary; 4] {
    [
        Boundary::Measured { plane: [1., 0., x] },
        Boundary::Unknown,
        Boundary::Unknown,
        Boundary::Unknown,
    ]
}

#[test]
fn inset_checks_the_complete_pixel_footprint_on_both_axis_and_oblique_edges() {
    let f = |x, y| rect([x, y, 8, 8]);
    assert!(
        !inside_film(f(40, 40), &[[1., 0., 42.]], 2.),
        "a centre inside film cannot admit a footprint crossing its edge"
    );
    assert!(
        !inside_film(f(43, 40), &[[1., 0., 42.]], 2.),
        "fully on film is insufficient inside the exclusion band"
    );
    assert!(inside_film(f(44, 40), &[[1., 0., 42.]], 2.));
    assert!(!inside_film(f(51, 40), &[[-1., 0., -60.]], 2.));
    assert!(inside_film(f(50, 40), &[[-1., 0., -60.]], 2.));
    // Unit (3/5, 4/5) normal: centre (44, 54) has distance 3.6 from the line,
    // but the top-left footprint corner has distance -1.3, outside the band.
    assert!(!inside_film(f(40, 50), &[[0.6, 0.8, 66.]], 2.));
    assert!(inside_film(f(44, 52), &[[0.6, 0.8, 66.]], 2.));
    assert!(!inside_film(f(27, 50), &[[0.6, -0.8, -30.]], 2.));
    assert!(inside_film(f(40, 50), &[[0.6, -0.8, -30.]], 2.));
    assert!(
        inside_film(f(0, 0), &[], 100.),
        "absence of a measured film edge must not invent an inset from the camera bounds"
    );
}

#[test]
fn rebate_sites_require_clear_film_outside_a_measured_picture_edge() {
    let (request, _directory, _, _) = request();
    let active = rect([8, 8, 496, 496]);
    let mut reviewed = Areas::default();
    reviewed.edit_picture(Coverage::rectangle(rect([128, 128, 256, 256])));
    // All sites classify as clear except the bare-light columns on the left.
    let cells = "XXCCCCCCCCCCCCCC".repeat(16);
    let mut sampling =
        serde_json::to_value(crate::spatial_metadata::SamplingAreas::default()).unwrap();
    sampling["film_support"] = serde_json::json!({"size": [16, 16], "cells": cells});
    let mut regions = SourceRegions {
        picture: Some(Region {
            angle: 0.,
            skew: 0.,
            boundaries: left_edge(110.),
        }),
        input: request.document.spatial_inputs().remove(0),
        film: None,
        observation: None,
        holder_opening: None,
        sampling: serde_json::from_value(sampling).unwrap(),
        material: None,
    };
    let support = SamplingEligibility::new(active, Some(&reviewed), Some(&regions)).unwrap();
    let site = |x| rect([x, 200, 1, 1]);
    assert!(support.rebate(site(90)));
    assert!(!support.rebate(site(40)), "bare light is not base");
    assert!(!support.rebate(site(109)), "the edge needs a safety band");
    assert!(
        !support.rebate(site(116)),
        "a review inset cannot create a rebate"
    );
    regions.picture.as_mut().unwrap().boundaries[0] = Boundary::Inferred {
        plane: [1., 0., 110.],
    };
    let support = SamplingEligibility::new(active, Some(&reviewed), Some(&regions)).unwrap();
    assert!(!support.rebate(site(90)));
}

#[test]
fn measured_film_edge_filters_picture_samples_without_rephasing() {
    for reviewed in [true, false] {
        let (mut request, _directory, device, queue) = request();
        if reviewed {
            approved(&mut request);
        } else {
            request.film = Some(rect([8, 8, 496, 496]));
            request.picture = Some(rect([96, 96, 320, 320]));
        }
        // Declared film-support hypothesis, not a claim that this ramp fixture contains
        // a physical cut. Picture metadata is deliberately absent: full-frame abstention
        // must not discard an independently available film limit.
        attach_film(&mut request, 0, left_edge(112.));
        let before = request.document.project.clone();
        let physical = request.document.spatial_metadata.clone();
        let (scheduler, _) = observed();
        let services = Resources {
            sampling_inputs: Default::default(),
            initialization: Arc::default(),
            sources: scheduler.provider(),
            device: device.clone(),
            queue,
            renderers: Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
        };
        let captured = input(&services, &request);
        let mut state = services.fit(request.clone(), captured.clone()).unwrap();
        state.geometry().unwrap();
        for index in 0..2 {
            let source = futures_lite::future::block_on(services.acquire(
                Arc::new(request.clone()),
                index,
                Cancellation::default(),
            ))
            .unwrap()
            .unwrap();
            let sites = statistical_sites(&source);
            assert_eq!(sites.len(), 8190);
            let mut expected_picture = vec![];
            let mut nominal_picture = 0;
            for [x, y] in sites {
                let picture = (96..416).contains(&x) && (96..416).contains(&y);
                nominal_picture += usize::from(picture);
                // The centre must be two source pixels inside the measured x112 edge.
                if index == 0 && x < 114 {
                    continue;
                }
                if picture {
                    expected_picture.push(source.camera_image().unwrap().pixel(x, y).unwrap());
                }
            }
            if index == 0 {
                assert!(expected_picture.len() < nominal_picture);
            }
            assert!(state.sample_acquired(index).unwrap());
            let frame = &state.owned[index];
            assert!(frame.rebate.pixels.is_empty());
            assert_eq!(frame.picture.pixels.len(), expected_picture.len());
            for (i, (actual, expected)) in frame
                .picture
                .pixels
                .iter()
                .zip(expected_picture)
                .enumerate()
            {
                assert!(
                    (*actual - expected).abs().max_element()
                        < 4. * f64::from(f32::EPSILON) * expected.abs().max_element(),
                    "sample {i} must match independently enumerated original camera light"
                );
            }
        }
        assert_eq!(request.document.project, before);
        assert_eq!(*request.document.spatial_metadata, *physical);

        scheduler.close();
    }
}

#[test]
fn nominal_crop_and_authored_areas_do_not_admit_light_into_either_analysis_population() {
    let (mut request, _directory, device, queue) = request();
    approved(&mut request);
    for row in &mut request.areas.as_mut().unwrap().entries {
        row.areas
            .edit_picture(Coverage::rectangle(rect([8, 8, 496, 496])));
    }
    let known = testing::AuthoredRebate::Roll.metadata(&request.document);
    attach_film(&mut request, 0, std::array::from_fn(|_| Boundary::Unknown));
    let metadata = Arc::make_mut(&mut request.document.spatial_metadata);
    metadata.groups[0].sources[1].sampling = known.groups[1].sources[0].sampling.clone();
    for (i, row) in metadata.groups[0].sources.iter_mut().enumerate() {
        let picture = Region {
            angle: 0.,
            skew: 0.,
            boundaries: [
                [1., 0., 96.],
                [-1., 0., -416.],
                [0., 1., 96.],
                [0., -1., -416.],
            ]
            .map(|plane| Boundary::Measured { plane }),
        };
        row.picture = Some(picture.clone());
        row.observation = Some(picture);
        if i == 0 {
            row.observation.as_mut().unwrap().boundaries[0] = Boundary::Unknown;
            row.picture.as_mut().unwrap().boundaries[0] = Boundary::Inferred {
                plane: [1., 0., 96.],
            };
            row.material = Some(crate::scan_regions::Material {
                size: [496, 496],
                xs: (0..62).map(|i| 4 + 8 * i).collect(),
                ys: (0..62).map(|i| 4 + 8 * i).collect(),
                labels: (0..62)
                    .flat_map(|_| (0..62).map(|x| if x < 11 { 'L' } else { 'F' }))
                    .collect(),
            });
        }
    }
    metadata.groups[0].common_size = CommonSize::fit(&metadata.groups[0].sources);
    metadata.validate().unwrap();
    let crop = crate::auto_crop::propose_spatial(&metadata.groups[0].sources[0]).unwrap();
    assert_eq!(
        crop.region([8, 8, 496, 496].into()).unwrap(),
        rect([96, 96, 320, 320]),
        "crop retains the nominal frame, including the missing-film portion"
    );
    let before = request.document.project.clone();
    let physical = request.document.spatial_metadata.clone();
    let (scheduler, _) = observed();
    let services = Resources {
        sampling_inputs: Default::default(),
        initialization: Arc::default(),
        sources: scheduler.provider(),
        device: device.clone(),
        queue,
        renderers: Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
    };
    let captured = input(&services, &request);
    let mut state = services.fit(request.clone(), captured).unwrap();
    state.geometry().unwrap();
    for index in 0..2 {
        let source = futures_lite::future::block_on(services.acquire(
            Arc::new(request.clone()),
            index,
            Cancellation::default(),
        ))
        .unwrap()
        .unwrap();
        let sites = statistical_sites(&source);
        let mut rebate = vec![];
        let mut picture = vec![];
        for [x, y] in sites {
            // Material samples have centres 4.5, 12.5, ... in active-local units.
            // The first 11 columns are light; ties and the 2px inset exclude x98.
            if index == 0 && x <= 98 {
                continue;
            }
            let p = source.camera_image().unwrap().pixel(x, y).unwrap();
            if index == 1 && (!(62..450).contains(&x) || !(62..450).contains(&y)) {
                rebate.push(p);
            }
            if (96..416).contains(&x) && (96..416).contains(&y) {
                picture.push(p);
            }
        }
        assert!(state.sample_acquired(index).unwrap());
        let expected = [rebate.len(), picture.len()];
        assert!(expected[1] >= MIN_PICTURE_SAMPLES);
        assert_eq!(
            [
                state.owned[index].rebate.pixels.len(),
                state.owned[index].picture.pixels.len()
            ],
            expected
        );
        for (actual, expected) in [
            (&state.owned[index].rebate.pixels, rebate),
            (&state.owned[index].picture.pixels, picture),
        ] {
            for (i, (a, b)) in actual.iter().zip(expected).enumerate() {
                assert!(
                    (*a - b).abs().max_element()
                        < 4. * f64::from(f32::EPSILON) * b.abs().max_element(),
                    "original-camera sample {i}"
                );
            }
        }
    }
    let outcome = state
        .finish(&services.classifier_drt(), || false)
        .unwrap()
        .unwrap();
    assert_eq!(outcome.frames, 2);
    assert!(
        outcome
            .grade
            .calibration
            .dmin
            .to_array()
            .iter()
            .all(|v| (v - 3000. / 4031.).abs() <= 2. / 65535.),
        "valid film base outside the picture still supplies Dmin"
    );
    assert_eq!(*request.document.spatial_metadata, *physical);
    assert_eq!(request.document.project, before);
    scheduler.close();
}

#[test]
fn shared_holder_support_filters_authored_analysis_without_trimming_nominal_crop() {
    let (mut request, _directory, device, queue) = request();
    approved(&mut request);
    let known = testing::AuthoredRebate::Roll.metadata(&request.document);
    attach_film(&mut request, 0, std::array::from_fn(|_| Boundary::Unknown));
    let metadata = Arc::make_mut(&mut request.document.spatial_metadata);
    let row = &mut metadata.groups[0].sources[0];
    row.picture = Some(Region {
        angle: 0.,
        skew: 0.,
        boundaries: [
            [1., 0., 96.],
            [-1., 0., -416.],
            [0., 1., 96.],
            [0., -1., -416.],
        ]
        .map(|plane| Boundary::Measured { plane }),
    });
    row.holder_opening = Some(Region {
        angle: 0.,
        skew: 0.,
        boundaries: [
            Boundary::Unknown,
            Boundary::Unknown,
            Boundary::Unknown,
            Boundary::Inferred {
                plane: [0., -1., -312.],
            },
        ],
    });
    assert_eq!(
        crate::auto_crop::propose_spatial(row)
            .unwrap()
            .region([8, 8, 496, 496].into())
            .unwrap(),
        rect([96, 96, 320, 320])
    );
    let before = request.document.project.clone();
    let (scheduler, _) = observed();
    let services = Resources {
        sampling_inputs: Default::default(),
        initialization: Arc::default(),
        sources: scheduler.provider(),
        device: device.clone(),
        queue,
        renderers: Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
    };
    let captured = input(&services, &request);
    let mut state = services.fit(request.clone(), captured).unwrap();
    state.geometry().unwrap();
    assert!(state.sample_acquired(0).unwrap());
    // The holder y312 boundary keeps centres above its 2px inward band.
    assert_eq!(state.owned[0].picture.pixels.len(), 2262);

    let mut row = request.document.spatial_metadata.groups[0].sources[0].clone();
    row.sampling = known.groups[0].sources[0].sampling.clone();
    let active = rect([8, 8, 496, 496]);
    let reviewed = &request.areas.as_ref().unwrap().entries[0].areas;
    let sites = [
        rect([32, 309, 1, 1]),
        rect([32, 310, 1, 1]),
        rect([32, 313, 1, 1]),
    ];
    let eligible = SamplingEligibility::new(active, Some(reviewed), Some(&row)).unwrap();
    assert_eq!(
        sites.map(|site| eligible.rebate(site)),
        [true, false, false]
    );
    row.holder_opening = None;
    let eligible = SamplingEligibility::new(active, Some(reviewed), Some(&row)).unwrap();
    assert!(sites.into_iter().all(|site| eligible.rebate(site)));
    assert_eq!(request.document.project, before);
    scheduler.close();
}

#[test]
fn clear_film_outside_measured_film_limits_cannot_supply_dmin() {
    let (mut request, _directory, device, queue) = request();
    approved(&mut request);
    let mut metadata = testing::AuthoredRebate::Roll.metadata(&request.document);
    for row in metadata
        .groups
        .iter_mut()
        .flat_map(|group| &mut group.sources)
    {
        row.film = Some(Region {
            angle: 0.,
            skew: 0.,
            boundaries: [
                [1., 0., 64.],
                [-1., 0., -448.],
                [0., 1., 64.],
                [0., -1., -448.],
            ]
            .map(|plane| Boundary::Measured { plane }),
        });
    }
    request.document.spatial_metadata = Arc::new(metadata);
    let before = request.document.project.clone();
    let (scheduler, _) = observed();
    let services = Resources {
        sampling_inputs: Default::default(),
        initialization: Arc::default(),
        sources: scheduler.provider(),
        device: device.clone(),
        queue,
        renderers: Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
    };
    let captured = input(&services, &request);
    let mut state = services.fit(request.clone(), captured).unwrap();
    state.geometry().unwrap();
    for index in 0..2 {
        assert!(state.sample_acquired(index).unwrap());
        assert!(state.owned[index].picture.pixels.len() >= MIN_PICTURE_SAMPLES);
        assert!(state.owned[index].rebate.pixels.is_empty());
    }
    let error = state
        .finish(&services.classifier_drt(), || false)
        .err()
        .unwrap();
    assert!(
        error
            .to_string()
            .contains("too few clear film rebate samples for Dmin"),
        "{error}"
    );
    assert_eq!(request.document.project, before);
    scheduler.close();
}

#[test]
fn unknown_camera_and_inferred_limits_do_not_exclude_samples() {
    let (mut request, _directory, device, queue) = request();
    approved(&mut request);
    let mut metadata = testing::AuthoredRebate::Roll.metadata(&request.document);
    metadata.groups[0].sources[0].film = Some(Region {
        angle: 0.,
        skew: 0.,
        boundaries: [
            Boundary::Inferred {
                plane: [1., 0., 500.],
            },
            Boundary::CameraClipped,
            Boundary::Unknown,
            Boundary::Unknown,
        ],
    });
    request.document.spatial_metadata = Arc::new(metadata);
    let (scheduler, _) = observed();
    let services = Resources {
        sampling_inputs: Default::default(),
        initialization: Arc::default(),
        sources: scheduler.provider(),
        device: device.clone(),
        queue,
        renderers: Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
    };
    let captured = input(&services, &request);
    let mut state = services.fit(request.clone(), captured).unwrap();
    state.geometry().unwrap();
    assert!(state.sample_acquired(0).unwrap());
    assert!(state.owned[0].rebate.positions.iter().any(|&[x, _]| x < 64));
    assert_eq!(state.owned[0].picture.pixels.len(), 3422);
    scheduler.close();
}

#[test]
fn too_little_picture_after_edge_exclusion_fails_without_relaxing_or_installing_partial_grade() {
    let (mut request, _directory, device, queue) = request();
    approved(&mut request);
    // Only a narrow strip of picture is available in either frame.
    attach_film(&mut request, 0, left_edge(400.));
    let rows = &mut Arc::make_mut(&mut request.document.spatial_metadata).groups[0].sources;
    rows[1].film = rows[0].film.clone();
    let before = request.document.project.clone();
    let (scheduler, _) = observed();
    let services = Resources {
        sampling_inputs: Default::default(),
        initialization: Arc::default(),
        sources: scheduler.provider(),
        device: device.clone(),
        queue,
        renderers: Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
    };
    let captured = input(&services, &request);
    let error = futures_lite::future::block_on(run(
        request.clone(),
        captured,
        services,
        Cancellation::default(),
        |_, _| {},
    ))
    .err()
    .unwrap();
    assert!(
        error.to_string().contains("picture samples for Dmax"),
        "{error}"
    );
    assert_eq!(request.document.project, before);
    scheduler.close();
}
