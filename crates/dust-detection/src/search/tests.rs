use super::*;
use burn::tensor::Device;
use std::{path::Path, sync::LazyLock};

static DEVICE: LazyLock<Device> = LazyLock::new(Device::flex);
static ENCODER: Encoder = Encoder::new(&DEVICE);

#[test]
fn shared_encoder_preserves_stock_two_view_verifier_margins() {
    let models = models::Models::load(&ENCODER);
    let view = |j: usize| {
        let count = 3 * CONTEXT_SIDE * CONTEXT_SIDE;
        let mut batch = vec![0.; BATCH * count];
        for (i, sample) in batch[..2 * count].iter_mut().enumerate() {
            let code = (i * (17 + 3 * j) + i / (11 + 2 * j) * 23) % 601;
            *sample = (code as f32 - 300.) / 128.;
        }
        models.embed(batch).unwrap()
    };
    let local = (0..2 * LOCAL_FEATURES)
        .map(|i| ((i % 41) as f32 - 20.) / 32.)
        .collect();
    let margins = models.verify(local, view(0), view(1), 2).unwrap();

    // Stock fixed-batch Dust encoder and verifier in ONNX Runtime. Distinct views and
    // samples exercise token selection, batch layout and both verifier inputs.
    for (actual, expected) in margins.into_iter().zip([-5.155628, -4.888201]) {
        assert!((actual - expected).abs() < 0.001, "{actual} vs {expected}");
    }
}

#[test]
fn calibrated_spots_are_ordered_before_strands_and_weaker_spots() {
    let spot = |point, score| Suggestion { point, score };
    let default = [7, 8];
    let strand = [20, 6];
    let weak = [12, 21];
    let spots = [spot(default, CALIBRATED_SCORE), spot(weak, MIN_SCORE)];
    let ordered = ranked_locations(&spots, vec![(default, 0.1), (strand, 1.)]);
    assert_eq!(
        ordered,
        [
            (default, None),
            (strand, None),
            (default, None),
            (weak, Some(MIN_SCORE)),
        ],
    );
}

#[test]
fn only_the_representative_mask_groups_and_a_strand_keeps_the_group_visible() {
    let area = [10, 20, 160, 160].into();
    let representative = [70, 60];
    let strand_member = [71, 60];
    // This centre is within the 24-pixel display clearance but outside the fit.
    let nearby = [84, 60];
    let already_repaired = RepairMask::new([130, 110], [1, 1], vec![true]).unwrap();
    let groups = group(
        [
            (representative, Some(CALIBRATED_SCORE)),
            (strand_member, None),
            (representative, None),
            (nearby, Some(MIN_SCORE)),
            ([120, 90], None),
        ],
        area,
        &[already_repaired],
        || false,
        |p| if p == [80, 80] { -0.5 } else { 0. },
    )
    .unwrap();

    let [first, second] = groups.as_slice() else {
        panic!("expected fitted group and separate fallback");
    };
    assert_eq!(first.point, [80, 80]);
    assert_eq!(first.members, [[80, 80], [81, 80]]);
    assert!(matches!(first.outline, Outline::Contours(_)));
    let mask = first.mask.as_ref().unwrap();
    assert!(mask.contains([81, 80]));
    assert!(!mask.contains([94, 80]));
    assert!(first.visible_at(0.));
    assert_eq!(second.members, [[94, 80]]);
    assert_eq!(second.outline, Outline::Circle { source_radius: 24. });
    assert!(second.mask.is_none());
    assert!(!second.visible_at(50.));
    assert!(second.visible_at(100.));
}

#[test]
fn grouping_honours_cancellation_before_fitting() {
    let error = group(
        [([30, 30], None)],
        [0, 0, 160, 160].into(),
        &[],
        || true,
        |_| panic!("retired work must not read pixels"),
    )
    .unwrap_err();
    assert_eq!(error, "Cancelled");
}

#[derive(serde::Deserialize)]
struct SourceSuggestion {
    point: [u32; 2],
    score: f64,
}

fn spots_in_source(
    source: &DevelopedSource,
    composition: Composition,
) -> Result<Vec<SourceSuggestion>, String> {
    let (candidates, _) = nominate(source, composition, || false)?;
    let area = source.area();
    Ok(rank(&candidates, MIN_SCORE)
        .into_iter()
        .map(|p| SourceSuggestion {
            point: [p.point[0] + area.x, p.point[1] + area.y],
            score: p.score,
        })
        .collect())
}

#[cfg(feature = "measure")]
#[test]
#[ignore = "requires a scan and its developed-transmission reference JSON"]
fn native_matches_reference() {
    let path = std::env::var("ANTITONE_DUST_TEST_RAW").unwrap();
    let reference = std::env::var("ANTITONE_DUST_REFERENCE").unwrap();
    let crop = std::env::var("ANTITONE_DUST_REFERENCE_CROP")
        .ok()
        .map(|s| serde_json::from_str(&s).unwrap());
    let source = DevelopedSource::open(Path::new(&path), Some([1.; 4])).unwrap();
    let composition =
        Composition::with_crop(source.area(), Default::default(), Default::default(), crop)
            .unwrap();
    let expected: Vec<SourceSuggestion> =
        serde_json::from_slice(&std::fs::read(reference).unwrap()).unwrap();
    let found = spots_in_source(&source, composition).unwrap();
    assert_eq!(found.len(), expected.len());
    for (rank, (got, want)) in found.iter().zip(expected).enumerate() {
        assert_eq!(got.point, want.point, "rank {rank}");
        assert!(
            (got.score - want.score).abs() <= 1e-8,
            "rank {rank}: {} != {}",
            got.score,
            want.score
        );
    }
}

#[test]
#[ignore = "requires a private RAW, registered window and frozen models"]
fn combined_groups_cover_spot_only_locations_across_sensitivity() {
    let path = std::env::var("ANTITONE_DUST_TEST_RAW").unwrap();
    let frame: [u32; 4] =
        serde_json::from_str(&std::env::var("ANTITONE_TRIAL_WINDOW").unwrap()).unwrap();
    let source = DevelopedSource::open(Path::new(&path), Some([1.; 4])).unwrap();
    let composition = Composition::with_crop(
        source.area(),
        Default::default(),
        Default::default(),
        Some(antitone::crop::Crop::from_region(frame.into())),
    )
    .unwrap();
    let spots = spots_in_source(&source, composition).unwrap();
    let combined = FindDust::new(&ENCODER)
        .find(&source, composition, &[], || false)
        .unwrap();
    assert!(spots.iter().any(|p| p.score < CALIBRATED_SCORE));
    for setting in 0..=100 {
        let minimum = cutoff(f64::from(setting));
        let covered: std::collections::HashSet<_> = combined
            .iter()
            .filter(|g| g.visible_at(f64::from(setting)))
            .flat_map(|g| g.members.iter().copied())
            .collect();
        for spot in spots.iter().filter(|p| p.score >= minimum) {
            assert!(
                covered.contains(&spot.point),
                "missing {:?} at {setting}",
                spot.point
            );
        }
    }
}
