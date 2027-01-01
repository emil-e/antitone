use super::{BaseSource, InversionFrame};
use crate::roll_analysis::sampling::{RebateSample, SamplingEligibility};
use crate::{
    Error,
    flat_field::FlatField,
    photographic::stages::interpretation::record_density_slope,
    processing::{InputBasis, NegativeInput},
    raw::Rect,
    source_measurements::SourceGrid,
};
use glam::{DMat3, DVec3};
use rayon::prelude::*;

// A narrow rebate need not occupy much of a sampled frame, but a handful
// of sites is not a useful basis for replacing the roll's pooled estimate.
const MIN_REBATE_SITES: usize = 64;
pub(super) const SIDE: usize = 3;
pub(super) const PATCH: usize = SIDE * SIDE;
// Allow one stop of falloff between the picture and rebate. Reject larger
// discrepancies rather than letting a bright leak set black for the roll.
const MAX_SCALE: f64 = 2.;

pub(super) fn rebate_reference<'a>(
    samples: impl Iterator<Item = &'a DVec3> + Clone,
) -> Option<DVec3> {
    let count = samples.clone().count();
    if count < MIN_REBATE_SITES {
        return None;
    }
    // Pool one channel at a time without duplicating every frame's RGB buffer.
    let mut channel = Vec::with_capacity(count);
    Some(DVec3::from_array(std::array::from_fn(|c| {
        channel.clear();
        channel.extend(samples.clone().map(|p| p[c]));
        crate::roll_analysis::quantile(&mut channel, 0.5)
    })))
}

pub(super) struct PictureGrid<'a> {
    pub input: &'a SourceGrid,
    pub field: Option<&'a FlatField>,
    pub support: &'a SamplingEligibility<'a>,
}

impl PictureGrid<'_> {
    fn corrected(&self, index: usize, position: [u32; 2]) -> Result<DVec3, Error> {
        let light = self.input.source_light(index)?;
        let gain = self
            .field
            .map(|map| map.gain(position.map(|v| f64::from(v) + 0.5)))
            .transpose()?
            .unwrap_or(DVec3::ONE);
        Ok(light * gain)
    }

    fn eligible(&self, indices: [usize; PATCH]) -> Result<bool, Error> {
        let [x, y] = self.input.position(indices[0])?;
        let [right, bottom] = self.input.position(indices[PATCH - 1])?;
        let footprint = Rect {
            x,
            y,
            width: right - x + 1,
            height: bottom - y + 1,
        };
        Ok(self.support.picture(footprint))
    }

    pub fn patch(&self, indices: [usize; PATCH]) -> Result<Option<[DVec3; PATCH]>, Error> {
        if !self.eligible(indices)? {
            return Ok(None);
        }
        let mut light = [DVec3::ZERO; PATCH];
        for (target, index) in light.iter_mut().zip(indices) {
            *target = self.corrected(index, self.input.position(index)?)?;
        }
        Ok(Some(light))
    }
}

pub(super) fn patch_sites(x: usize, y: usize, width: usize) -> [usize; PATCH] {
    std::array::from_fn(|i| (y + i / SIDE) * width + x + i % SIDE)
}

pub(super) fn guard_shadows(
    frames: &[InversionFrame<'_>],
    field: Option<&FlatField>,
    mut negative: NegativeInput,
    source: BaseSource,
    cancelled: &(impl Fn() -> bool + Sync),
) -> Result<Option<NegativeInput>, Error> {
    let prepared = frames
        .iter()
        .map(|frame| {
            let guard = ShadowGuard::new(negative, frame.measurements.scan_basis)?;
            Ok((frame, guard))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let discount = match source {
        BaseSource::Rebate => Discount::from_rebate(
            prepared
                .iter()
                .map(|(frame, guard)| (guard, frame.measurements.rebate.as_slice())),
        ),
        BaseSource::PictureShadows => Discount::default(),
    };

    // All frames test the same original base. Collect in source order so
    // worker completion order cannot decide which error or cancellation wins.
    let scales: Vec<_> = prepared
        .par_iter()
        .map(|(frame, guard)| {
            if cancelled() {
                return Ok(None);
            }
            if frame.areas.picture.is_none() {
                return Ok(Some(1.));
            }
            let support = SamplingEligibility::new(frame.grid.area(), frame.areas, frame.regions)?;
            frame_scale(frame.grid, field, &support, guard, &discount, cancelled)
        })
        .collect();
    let mut scale = 1.;
    for result in scales {
        let Some(frame_scale) = result? else {
            return Ok(None);
        };
        scale = f64::max(scale, frame_scale);
    }
    log::debug!(scale; "analysis_shadow_guard");
    negative.calibration.dmin *= scale;
    Ok(Some(negative))
}

struct ShadowGuard {
    base: DVec3,
    records: Option<DMat3>,
}

impl ShadowGuard {
    fn new(negative: NegativeInput, basis: InputBasis) -> Result<Self, Error> {
        let records = if let Some(light) = negative.capture_setup() {
            let slope = record_density_slope(light, basis)?;
            // A common log gain moves each record by its row sum. Normalize
            // so that each row predicts the log gain needed to reach zero.
            let response = slope * DVec3::ONE;
            // Reject rows where cancellation leaves no reliable positive gain.
            let tolerance = slope.abs() * DVec3::splat(f64::EPSILON.sqrt());
            if !response.cmpgt(tolerance).all() {
                return Err(Error::UnusableSample(
                    "cannot resolve film record response to Dmin",
                ));
            }
            Some(DMat3::from_diagonal(response.recip()) * slope)
        } else {
            None
        };
        Ok(Self {
            base: negative.calibration.dmin,
            records,
        })
    }

    fn transmission(&self, light: DVec3) -> DVec3 {
        if self.records.is_some() {
            light / self.base
        } else {
            DVec3::splat(light.element_sum() / self.base.element_sum())
        }
    }

    fn ratio(&self, scan: DVec3, discount: &Discount) -> f64 {
        let ratios = self.transmission(scan);
        let peak = ratios.max_element();
        // Keep gross leaks above the patch rejection limit even on noisy film.
        if peak <= 1. || peak > MAX_SCALE {
            return peak;
        }

        // Characterization can amplify colour differences. Never infer more
        // falloff than the strongest supported scanner measurement.
        let limit = discounted_excess_squared(ratios, discount.scan).max_element();
        let Some(records) = self.records else {
            return 1. + limit.sqrt();
        };
        if limit == 0. || !ratios.cmpgt(DVec3::ZERO).all() {
            return 1.;
        }
        // Keep signed log transmission for this estimate only. A single
        // record above base need not indicate a common illumination error.
        let gains = (records * ratios.ln()).exp();
        let mut support = discounted_excess_squared(gains, discount.records).to_array();
        support.sort_unstable_by(f64::total_cmp);
        let second = support[1];
        1. + second.min(limit).sqrt()
    }
}

fn discounted_excess_squared(ratios: DVec3, discount_squared: DVec3) -> DVec3 {
    let excess = (ratios - DVec3::ONE).max(DVec3::ZERO);
    (excess * excess - discount_squared).max(DVec3::ZERO)
}

/// Squared noise allowances in transmission and equivalent record gain.
#[derive(Default)]
struct Discount {
    scan: DVec3,
    records: DVec3,
}

impl Discount {
    fn from_rebate<'a>(
        rebates: impl Iterator<Item = (&'a ShadowGuard, &'a [RebateSample])> + Clone,
    ) -> Self {
        let Some((first, _)) = rebates.clone().next() else {
            return Self::default();
        };
        // A narrow rebate can alternate between opposite edges in raster order.
        // Allow gaps from stratified sampling without measuring shading as grain.
        const MAX_PAIR_DISTANCE: u32 = 8;
        let pairs = rebates.flat_map(|(guard, sites)| {
            sites.windows(2).filter_map(move |pair| {
                let [x, y] = pair[0].grid;
                let [next_x, next_y] = pair[1].grid;
                let distance = x.abs_diff(next_x).pow(2) + y.abs_diff(next_y).pow(2);
                (distance <= MAX_PAIR_DISTANCE.pow(2)).then(|| {
                    let delta = guard.transmission(pair[0].light - pair[1].light);
                    (guard, delta)
                })
            })
        });
        let count = pairs.clone().count();
        // A roll can meet the base minimum mostly through isolated sites.
        if count <= MIN_REBATE_SITES / 2 {
            return Self::default();
        }

        let mut channel = Vec::with_capacity(count);
        let mut scan =
            |c: usize| noise_squared(&mut channel, pairs.clone().map(|(_, delta)| delta[c]));
        if first.records.is_none() {
            return Self {
                scan: DVec3::splat(scan(0)),
                ..Self::default()
            };
        }
        let scan = DVec3::from_array(std::array::from_fn(scan));
        // At unit transmission the log and exp derivatives are one. Project
        // each signed difference in its own camera before taking magnitudes.
        let records = DVec3::from_array(std::array::from_fn(|c| {
            let projected = pairs
                .clone()
                .map(|(guard, delta)| guard.records.expect("colour roll").row(c).dot(delta));
            noise_squared(&mut channel, projected)
        }));
        Self { scan, records }
    }
}

fn noise_squared(channel: &mut Vec<f64>, differences: impl Iterator<Item = f64>) -> f64 {
    channel.clear();
    channel.extend(differences.map(f64::abs));
    let middle = channel.len() / 2;
    let upper_median = *channel.select_nth_unstable_by(middle, f64::total_cmp).1;
    // 0.953873 is the median absolute difference of two independent
    // unit normals. The 2.25 multiplier is empirical for the roll maximum.
    let sigma = upper_median / 0.953873;
    (2.25 * sigma).powi(2)
}

fn frame_scale(
    input: &SourceGrid,
    field: Option<&FlatField>,
    support: &SamplingEligibility<'_>,
    guard: &ShadowGuard,
    discount: &Discount,
    cancelled: &impl Fn() -> bool,
) -> Result<Option<f64>, Error> {
    let dimensions = input.size().map(|n| n as usize);
    let [width, height] = dimensions;
    let grid = PictureGrid {
        input,
        field,
        support,
    };
    let mut ratios = Vec::with_capacity(width * height);
    for y in 0..height {
        if cancelled() {
            return Ok(None);
        }
        for x in 0..width {
            let index = y * width + x;
            let scan = grid.corrected(index, input.position(index)?)?;
            ratios.push(guard.ratio(scan, discount));
        }
    }
    if !ratios.iter().any(|&r| r > 1.) {
        return Ok((!cancelled()).then_some(1.));
    }
    supported_scale(dimensions, &ratios, |sites| grid.eligible(sites), cancelled)
}

fn supported_scale(
    [width, height]: [usize; 2],
    ratios: &[f64],
    eligible: impl Fn([usize; PATCH]) -> Result<bool, Error>,
    cancelled: &impl Fn() -> bool,
) -> Result<Option<f64>, Error> {
    let mut scale = 1.;
    // Overlap patches so a narrow two-site shadow need not align with a tile.
    // Requiring a majority also excludes isolated specks and one-site scratches.
    for y in 0..height.saturating_sub(SIDE - 1) {
        if cancelled() {
            return Ok(None);
        }
        for x in 0..width.saturating_sub(SIDE - 1) {
            let sites = patch_sites(x, y, width);
            if sites.iter().filter(|&&i| ratios[i] > scale).count() <= PATCH / 2 {
                continue;
            }
            let mut patch = sites.map(|i| ratios[i]);
            let (_, &mut median, _) = patch.select_nth_unstable_by(PATCH / 2, f64::total_cmp);
            if median <= MAX_SCALE && eligible(sites)? {
                scale = median;
            }
        }
    }
    // Leave room for f32 response and flat-field evaluation at the join.
    if scale > 1. {
        scale = (scale + 0.0005).min(MAX_SCALE);
    }
    Ok((!cancelled()).then_some(scale))
}

#[cfg(test)]
mod tests {
    use super::super::rebate_row;
    use super::*;
    use crate::processing::Calibration;

    #[test]
    fn rebate_median_ignores_both_bright_and_dense_contamination() {
        let base = DVec3::new(0.42, 0.3, 0.14);
        let mut rebate = [base; 80];
        rebate[..15].fill(base * 1.15);
        rebate[15..35].fill(base * 0.8);
        assert_eq!(rebate_reference(rebate.iter()), Some(base));
        assert_eq!(rebate_reference(rebate[..63].iter()), None);
        let mut split = [base; 64];
        split[32..].fill(base * 0.5);
        assert_eq!(rebate_reference(split.iter()), Some(base * 0.75));
    }

    #[test]
    fn colour_uses_the_second_record_crossing_not_the_second_scanner_channel() {
        use crate::processing::{CaptureSetup, NegativeKind};

        let base = DVec3::new(0.5, 0.25, 0.125);
        let mut negative = NegativeInput::from(Calibration { dmin: base });
        let camera = DMat3::from_rows(
            DVec3::new(0.9, 0.2, -0.1),
            DVec3::new(0., 1.4, -0.4),
            DVec3::new(0., -0.15, 1.15),
        );
        let quiet = Discount::default();
        let guard = ShadowGuard::new(negative, camera.into()).unwrap();
        let shadow = base * DVec3::new(1.153, 1.091, 0.898);
        // Solving the three linearized record equations for this light gives
        // factors of about 1.147, 1.144 and 0.885, despite only 1.091 in green.
        assert!((1.143..1.145).contains(&guard.ratio(shadow, &quiet)));
        let foliage = base * DVec3::new(0.776, 0.494, 1.150);
        assert_eq!(guard.ratio(foliage, &quiet), 1.);

        // Both outer records extrapolate beyond 1.1. Scanner support caps them.
        assert_eq!(guard.ratio(base * DVec3::new(1.1, 0.5, 1.1), &quiet), 1.1);
        for green in [0., -0.1] {
            assert_eq!(guard.ratio(base * DVec3::new(1.1, green, 1.1), &quiet), 1.);
        }

        let summed = ShadowGuard::new(negative, InputBasis::SummedRgb).unwrap();
        assert!((1.101..1.102).contains(&summed.ratio(shadow, &quiet)));

        negative.kind = NegativeKind::Colour {
            capture_setup: CaptureSetup::CameraRgb {},
            gamma_balance: Default::default(),
        };
        let simultaneous = ShadowGuard::new(negative, camera.into()).unwrap();
        assert!((1.139..1.140).contains(&simultaneous.ratio(shadow, &quiet)));
        let unchanged = ShadowGuard::new(negative, InputBasis::SummedRgb).unwrap();
        assert_eq!(
            summed.ratio(shadow, &quiet),
            unchanged.ratio(shadow, &quiet)
        );
    }

    #[test]
    fn record_scatter_projects_signed_pairs_in_each_camera_before_pooling() {
        let base = DVec3::splat(0.5);
        let offset = DVec3::new(0.01, -0.01, 0.);
        let rebate = rebate_row([base, base + offset].repeat(20));
        let first = ShadowGuard {
            base,
            records: Some(DMat3::IDENTITY),
        };
        let second = ShadowGuard {
            base,
            records: Some(DMat3::from_rows(
                DVec3::new(0.5, 0.5, 0.),
                DVec3::new(-0.5, 1.5, 0.),
                DVec3::Z,
            )),
        };
        let discount = Discount::from_rebate(
            [&first, &second, &second]
                .into_iter()
                .map(|g| (g, rebate.as_slice())),
        );
        // Opposing fluctuations cancel in the first record and double in the second.
        assert_eq!(discount.records.x, 0.);
        assert!((discount.records.y - 4. * discount.scan.y).abs() < 1e-14);
    }

    #[test]
    fn colour_requires_two_records_after_discounting_their_own_scatter() {
        let base = DVec3::new(0.5, 0.25, 0.125);
        let guard = ShadowGuard {
            base,
            records: Some(DMat3::IDENTITY),
        };
        let step = base * DVec3::new(0.01, 0., 0.);
        let mut rebate = rebate_row([base - step, base + step].repeat(40));
        rebate[7].light = base * 1.5;
        let discount = Discount::from_rebate(std::iter::once((&guard, rebate.as_slice())));
        let ratio = |r, g| guard.ratio(base * DVec3::new(r, g, 0.2), &discount);

        // A 2% median red difference gives a 4.72% discount in quadrature.
        assert_eq!(ratio(1.04, 1.1), 1.);
        assert!((1.016..1.017).contains(&ratio(1.05, 1.1)));
        assert_eq!(ratio(1.1, 1.03), 1.03);
        assert!(ratio(2.0001, 0.8) > MAX_SCALE);
    }

    #[test]
    fn bw_discounts_variation_in_total_light_not_variation_between_channels() {
        let base = DVec3::new(0.5, 0.25, 0.125);
        let negative = NegativeInput::black_and_white(Calibration { dmin: base });
        let ratio = |step: DVec3| {
            let rebate = rebate_row([base - step, base + step].repeat(40));
            let guard = ShadowGuard::new(negative, DMat3::IDENTITY.into()).unwrap();
            let discount = Discount::from_rebate(std::iter::once((&guard, rebate.as_slice())));
            guard.ratio(base * 1.04, &discount)
        };
        assert_eq!(ratio(DVec3::new(0.02, -0.02, 0.)), 1.04);
        assert_eq!(ratio(base * 0.01), 1.);
    }

    #[test]
    fn sparse_rebates_cannot_turn_frame_offsets_into_noise() {
        let base = DVec3::splat(0.5);
        let negative = NegativeInput::from(Calibration { dmin: base });
        // Enough sites for the pooled base but only a few within-frame pairs.
        let mut rebates: Vec<_> = (0..64)
            .map(|i| rebate_row([base * if i % 2 == 0 { 0.9 } else { 1.1 }]))
            .collect();
        rebates.push(rebate_row([base * 0.95, base * 1.05].repeat(4)));
        let guard = ShadowGuard::new(negative, DMat3::IDENTITY.into()).unwrap();
        let discount = Discount::from_rebate(rebates.iter().map(|r| (&guard, r.as_slice())));
        assert_eq!(guard.ratio(base * 1.04, &discount), 1.04);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn matched_flat_field_keeps_a_brightly_scanned_shadow_from_moving_black() {
        use super::super::FrameMeasurements;
        use crate::{capture::LoadedCapture, coverage::Coverage, scan_regions::Areas};

        let fixture = |name| {
            std::path::Path::new(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../tests/fixtures/raw"
            ))
            .join(name)
        };
        let (_device, queue, renderer) = crate::photographic::test_support::render_context();
        let light = LoadedCapture::open(&fixture("bare-light.dng")).unwrap();
        let field = crate::flat_field::reference::estimate_from_light(
            renderer.evaluation(),
            &queue,
            crate::photographic::camera::camera_source(&light).unwrap(),
            [16, 16, 352, 288].into(),
            || false,
        )
        .unwrap();
        let scan = LoadedCapture::open(&fixture("illuminated-patches.dng")).unwrap();
        let input = SourceGrid::capture(&scan, renderer.evaluation(), &queue, || false)
            .unwrap()
            .unwrap();
        let matrix = scan.info().transforms.unity;

        // Uncorrected, the lower-left neutral patch transmits more light than base.
        // Put the reference just beyond its nominal transmission (3000 sensor codes).
        let mut areas = Areas::default();
        areas.edit_picture(Coverage::rectangle([28, 284, 8, 8].into()));
        let support = SamplingEligibility::new(input.area(), &areas, None).unwrap();
        let negative = NegativeInput::from(Calibration {
            dmin: DVec3::splat(1.005 * 3000. / 4031.),
        });
        let guard = ShadowGuard::new(negative, matrix.into()).unwrap();
        let quiet = Discount::default();
        let scale = |map| {
            frame_scale(&input, map, &support, &guard, &quiet, &|| false)
                .unwrap()
                .unwrap()
        };
        assert!(
            scale(None) > 1.02,
            "the uncorrected picture must need the guard"
        );
        assert_eq!(scale(Some(&field)), 1.);

        // A roll uses the strongest individual guard, not a running adjustment
        // to the base used for subsequent photos.
        // Four frames give 44 pairs, but only 48 sites: a picture-derived
        // base must keep the original guard even with this noisy partial rebate.
        let base = negative.calibration.dmin;
        let measurements = FrameMeasurements {
            scan_basis: matrix.into(),
            rebate: rebate_row([base * 0.95, base * 1.05].repeat(6)),
            picture: vec![],
        };
        let frame = |areas| InversionFrame {
            grid: &input,
            measurements: &measurements,
            areas,
            regions: None,
        };
        let empty = Areas::default();
        let mut too_small = Areas::default();
        too_small.edit_picture(Coverage::rectangle([28, 284, 2, 2].into()));
        let frames = [
            frame(&empty),
            frame(&areas),
            frame(&areas),
            frame(&too_small),
        ];
        let source = BaseSource::PictureShadows;
        for field in [None, Some(&field)] {
            let guarded = guard_shadows(&frames, field, negative, source, &|| false)
                .unwrap()
                .unwrap();
            assert_eq!(
                guarded.calibration.dmin,
                negative.calibration.dmin * scale(field)
            );
        }
        assert!(
            guard_shadows(&frames, None, negative, source, &|| true)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn supported_narrow_shadows_move_black_but_specks_and_excluded_patches_do_not() {
        let base = DVec3::new(0.42, 0.3, 0.14);
        let negative = NegativeInput::from(Calibration { dmin: base });
        let shadow = ShadowGuard::new(negative, DMat3::IDENTITY.into()).unwrap();
        let quiet = Discount::default();
        let dimensions = [16, 16];
        let mut pixels = [base * 0.8; 256];
        // A very transmissive one-site scratch, isolated dust, and a border leak.
        for y in 0..16 {
            pixels[y * 16] = base * 1.18;
        }
        pixels[15 * 16 + 7] = base * 1.20;
        for y in 12..15 {
            pixels[y * 16 + 12..y * 16 + 15].fill(base * 1.2);
        }
        let scale_for = |pixels: &[DVec3; 256], discount: &Discount| {
            let ratios = pixels.map(|p| shadow.ratio(p, discount));
            supported_scale(
                dimensions,
                &ratios,
                |sites| Ok(sites[PATCH - 1] % 16 < 12),
                &|| false,
            )
            .unwrap()
            .unwrap()
        };
        assert_eq!(scale_for(&pixels, &quiet), 1.);
        // Two sites across and several down, deliberately between non-overlapping tiles.
        for y in 3..9 {
            pixels[y * 16 + 5..y * 16 + 7].fill(base * 1.04);
        }
        let scale = scale_for(&pixels, &quiet);
        assert!(scale > 1.04 && scale < 1.041, "scale was {scale}");
        assert!(shadow.ratio(base * 1.04, &quiet) < scale);
        assert!(shadow.ratio(base * 1.18, &quiet) > scale);

        // Each row has one local pair and a distant strip. Counting the
        // jumps would erase the shadow; ignoring the local pairs would leave
        // the full 4% uplift instead of discounting the 1% differences.
        let rebate: Vec<_> = (0..40)
            .flat_map(|y| {
                [(0, 0.99), (4, 1.), (100, 1.1)].map(|(x, ratio)| RebateSample {
                    light: base * ratio,
                    grid: [x, y],
                })
            })
            .collect();
        let noisy = Discount::from_rebate(std::iter::once((&shadow, rebate.as_slice())));
        assert!((1.03..1.035).contains(&scale_for(&pixels, &noisy)));
    }

    #[test]
    fn isolated_channel_excesses_cannot_combine_across_sites() {
        let calibration = Calibration {
            dmin: DVec3::new(0.5, 0.25, 0.125),
        };
        let colour = NegativeInput::from(calibration);
        let bw = NegativeInput::black_and_white(calibration);
        let measure = |negative| {
            let guard = ShadowGuard::new(negative, DMat3::IDENTITY.into()).unwrap();
            let ratios = std::array::from_fn::<_, PATCH, _>(|i| {
                let mut scan = calibration.dmin * 0.5;
                scan[i % 3] = 1.125 * calibration.dmin[i % 3];
                guard.ratio(scan, &Discount::default())
            });
            supported_scale([3, 3], &ratios, |_| Ok(true), &|| false)
                .unwrap()
                .unwrap()
        };
        // No individual channel has a majority above base, but every site does.
        assert_eq!(measure(colour), 1.);
        assert_eq!(measure(bw), 1.);
        let scan = DVec3::new(0.625, 0.25, 0.0625);
        let silver = ShadowGuard::new(bw, DMat3::IDENTITY.into()).unwrap();
        assert_eq!(silver.ratio(scan, &Discount::default()), 15. / 14.);
    }

    #[test]
    fn a_patch_can_have_two_records_per_site_without_a_majority_in_any_record() {
        let guard = ShadowGuard {
            base: DVec3::ONE,
            records: Some(DMat3::IDENTITY),
        };
        let mut ratios = [1.; PATCH];
        for (i, ratio) in ratios[..5].iter_mut().enumerate() {
            let mut scan = DVec3::splat(1.125);
            scan[i % 3] = 0.8;
            *ratio = guard.ratio(scan, &Discount::default());
        }
        let scale = supported_scale([3, 3], &ratios, |_| Ok(true), &|| false).unwrap();
        assert_eq!(scale, Some(1.1255));
    }

    #[test]
    fn guard_moves_only_for_supported_medians_within_the_limit() {
        let scale = |ratio| {
            let mut ratios = [1.; PATCH];
            ratios[..5].fill(ratio);
            supported_scale([3, 3], &ratios, |_| Ok(true), &|| false)
                .unwrap()
                .unwrap()
        };
        assert_eq!(scale(1.), 1.);
        assert_eq!(scale(1.5), 1.5005);
        assert_eq!(scale(1.9999), 2.);
        assert_eq!(scale(2.), 2.);
        assert_eq!(scale(2.0001), 1.);
    }
}
