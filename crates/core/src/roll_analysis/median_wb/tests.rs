use super::*;
use crate::color::opponent;

fn estimate_authored(
    groups: &[&[DVec3]],
    cancelled: impl Fn() -> bool,
) -> Result<Option<(Balance, Vec<usize>)>, Error> {
    let pictures: Vec<_> = groups.iter().map(|pixels| pixels.to_vec()).collect();
    estimate(&pictures, &cancelled)
}

fn cast(warmth: f64, tint: f64, level: f64) -> DVec3 {
    let to_cones = ap1_to_cones();
    to_cones.inverse() * ((to_cones * DVec3::ONE) * opponent(warmth, tint).exp() * level)
}

#[test]
fn averages_log_chroma_within_each_photo_then_uses_the_median_across_photos() {
    // Widely different brightnesses must not affect the log-colour mean.
    let first = [cast(-0.6, 0.8, 1e-12), cast(0.2, 0., 30.)];
    let middle = [cast(0.1, -0.2, 0.18)];
    let abundant = vec![cast(0.9, 0.5, 0.3); 1600];
    let invalid = [DVec3::ZERO; 3];
    let (wb, counts) = estimate_authored(&[&first, &middle, &abundant, &invalid], || false)
        .unwrap()
        .unwrap();
    assert_eq!(counts, [2, 1, 1024, 0]);
    assert!((wb.warmth + 0.1).abs() < 1e-12);
    assert!((wb.tint + 0.4).abs() < 1e-12);
}

#[test]
fn a_strong_vote_is_not_clamped_until_after_pooling() {
    let a = [cast(1.6, -0.3, 0.2)];
    let b = [cast(0., -0.1, 0.2)];
    let (wb, _) = estimate_authored(&[&a, &b], || false).unwrap().unwrap();
    assert!((wb.warmth + 0.8).abs() < 1e-12);
    assert!((wb.tint - 0.2).abs() < 1e-12);
    let (wb, _) = estimate_authored(&[&a], || false).unwrap().unwrap();
    assert_eq!(wb.warmth, -1.);
}

#[test]
fn no_usable_picture_chroma_is_a_failure_but_cancellation_is_not() {
    let invalid = [DVec3::ZERO];
    assert!(matches!(
        estimate_authored(&[&invalid], || false),
        Err(Error::UnusableSample(_))
    ));
    assert!(estimate_authored(&[&invalid], || true).unwrap().is_none());
}

#[test]
fn signed_ap1_with_positive_luminance_and_cones_remains_eligible() {
    let signed = DVec3::new(-0.01, 0.25, 0.24);
    let positives = [
        vec![DVec3::splat(0.1)],
        vec![signed],
        vec![DVec3::splat(0.8)],
    ];
    let negative = NegativeInput::from(crate::processing::Calibration {
        dmin: DVec3::splat(0.5),
    });
    let proposal = anchor_spans::baseline(&positives, negative, None, &|| false)
        .unwrap()
        .unwrap();
    assert!(
        proposal
            .frames
            .iter()
            .all(|f| f.balance_samples == 1 && f.exposure_samples == 1)
    );
    let wb = proposal.baseline.wb;
    assert!(wb.warmth.abs() < 1e-12 && wb.tint.abs() < 1e-12);
    let key = (AP1_TO_XYZ * signed).y;
    assert!((proposal.baseline.exposure - (0.18 / key).log2()).abs() < 1e-12);
}
