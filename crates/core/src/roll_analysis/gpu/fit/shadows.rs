use super::{RebateSample, SamplingEligibility};
use crate::{
    Error, flat_field::FlatField, processing::NegativeInput, raw::Rect, scan::AnalysisInput,
};
use glam::DVec3;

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
    pub input: &'a AnalysisInput,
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

pub(super) struct ShadowGuard {
    negative: NegativeInput,
    discount_squared: DVec3,
}

impl ShadowGuard {
    pub(super) fn undiscounted(negative: NegativeInput) -> Self {
        Self {
            negative,
            discount_squared: DVec3::ZERO,
        }
    }

    pub(super) fn from_rebate<'a>(
        negative: NegativeInput,
        rebates: impl Iterator<Item = &'a [RebateSample]> + Clone,
    ) -> Self {
        // A narrow rebate can alternate between opposite edges in raster order.
        // Allow gaps from stratified sampling without measuring shading as grain.
        const MAX_PAIR_DISTANCE: u32 = 8;
        let pairs = rebates.flat_map(|sites| sites.windows(2)).filter(|pair| {
            let [x, y] = pair[0].grid;
            let [next_x, next_y] = pair[1].grid;
            x.abs_diff(next_x).pow(2) + y.abs_diff(next_y).pow(2) <= MAX_PAIR_DISTANCE.pow(2)
        });
        let count = pairs.clone().count();

        // A roll can meet the base minimum mostly through isolated sites.
        // Require a majority of that minimum to have a nearby predecessor.
        if count <= MIN_REBATE_SITES / 2 {
            return Self::undiscounted(negative);
        }

        let differences =
            pairs.map(|pair| transmission(pair[0].light - pair[1].light, negative).abs());
        let mut channel = Vec::with_capacity(count);
        let mut estimate = |c: usize| {
            channel.clear();
            channel.extend(differences.clone().map(|delta| delta[c]));
            let upper_median = *channel.select_nth_unstable_by(count / 2, f64::total_cmp).1;

            // 0.953873 is the median absolute difference of two independent
            // unit normals. The 2.25 multiplier is empirical for the roll maximum.
            let sigma = upper_median / 0.953873;
            (2.25 * sigma).powi(2)
        };
        let discount_squared = if negative.is_colour() {
            DVec3::from_array(std::array::from_fn(estimate))
        } else {
            DVec3::splat(estimate(0))
        };
        Self {
            negative,
            discount_squared,
        }
    }

    fn ratio(&self, scan: DVec3) -> f64 {
        let ratios = transmission(scan, self.negative);
        let peak = ratios.max_element();

        // Keep gross leaks above the patch rejection limit even on noisy film.
        if peak <= 1. || peak > MAX_SCALE || self.discount_squared == DVec3::ZERO {
            return peak;
        }

        // Discount positive excess before choosing the strongest channel:
        // the largest raw ratio may also be the noisiest.
        let excess = (ratios - DVec3::ONE).max(DVec3::ZERO);
        let supported = excess * excess - self.discount_squared;
        1. + supported.max_element().max(0.).sqrt()
    }
}

// Measure rebate differences and picture light in the same transmission
// units. In B&W opposing channel fluctuations cancel before taking magnitudes.
fn transmission(light: DVec3, negative: NegativeInput) -> DVec3 {
    let base = negative.calibration.dmin;
    if negative.is_colour() {
        light / base
    } else {
        DVec3::splat(light.element_sum() / base.element_sum())
    }
}

pub(super) fn frame_scale(
    input: &AnalysisInput,
    field: Option<&FlatField>,
    support: &SamplingEligibility<'_>,
    guard: &ShadowGuard,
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
            ratios.push(guard.ratio(scan));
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
    fn colour_discounts_each_positive_excess_before_choosing_the_strongest_channel() {
        let base = DVec3::new(0.5, 0.25, 0.125);
        let negative = NegativeInput::from(Calibration { dmin: base });
        let step = base * DVec3::new(0.01, 0., 0.);
        let mut rebate = rebate_row([base - step, base + step].repeat(40));
        rebate[7].light = base * 1.5;
        let guard = ShadowGuard::from_rebate(negative, std::iter::once(rebate.as_slice()));
        let ratio = |r, g| guard.ratio(base * DVec3::new(r, g, 0.2));

        // A 2% median red difference gives a 4.72% discount in quadrature.
        assert_eq!(ratio(1.04, 0.8), 1.);
        assert!((1.016..1.017).contains(&ratio(1.05, 0.8)));
        assert_eq!(ratio(1.05, 1.03), 1.03);
        assert!(ratio(2.0001, 0.8) > MAX_SCALE);
    }

    #[test]
    fn bw_discounts_variation_in_total_light_not_variation_between_channels() {
        let base = DVec3::new(0.5, 0.25, 0.125);
        let negative = NegativeInput::black_and_white(Calibration { dmin: base });
        let ratio = |step: DVec3| {
            let rebate = rebate_row([base - step, base + step].repeat(40));
            let guard = ShadowGuard::from_rebate(negative, std::iter::once(rebate.as_slice()));
            guard.ratio(base * 1.04)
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
        let guard = ShadowGuard::from_rebate(negative, rebates.iter().map(Vec::as_slice));
        assert_eq!(guard.ratio(base * 1.04), 1.04);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn matched_flat_field_keeps_a_brightly_scanned_shadow_from_moving_black() {
        use super::super::{BaseSource, FrameMeasurements, InversionFrame, guard_shadows};
        use crate::{coverage::Coverage, scan::CapturedSource, scan_regions::Areas};

        let fixture = |name| {
            std::path::Path::new(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../tests/fixtures/raw"
            ))
            .join(name)
        };
        let (_device, queue, renderer) = crate::photographic::test_support::render_context();
        let light = CapturedSource::open(&fixture("bare-light.dng")).unwrap();
        let field = crate::flat_field::reference::estimate_from_light(
            renderer.evaluation(),
            &queue,
            crate::photographic::camera::camera_source(&light).unwrap(),
            [16, 16, 352, 288].into(),
            || false,
        )
        .unwrap();
        let scan = CapturedSource::open(&fixture("illuminated-patches.dng")).unwrap();
        let input = AnalysisInput::capture(&scan, renderer.evaluation(), &queue, || false)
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
        let guard = ShadowGuard::undiscounted(negative);
        let scale = |map| {
            frame_scale(&input, map, &support, &guard, &|| false)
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
            camera_to_ap1: matrix,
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
        let shadow = ShadowGuard::undiscounted(negative);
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
        let scale_for = |pixels: &[DVec3; 256], guard: &ShadowGuard| {
            let ratios = pixels.map(|p| guard.ratio(p));
            supported_scale(
                dimensions,
                &ratios,
                |sites| Ok(sites[PATCH - 1] % 16 < 12),
                &|| false,
            )
            .unwrap()
            .unwrap()
        };
        assert_eq!(scale_for(&pixels, &shadow), 1.);
        // Two sites across and several down, deliberately between non-overlapping tiles.
        for y in 3..9 {
            pixels[y * 16 + 5..y * 16 + 7].fill(base * 1.04);
        }
        let scale = scale_for(&pixels, &shadow);
        assert!(scale > 1.04 && scale < 1.041, "scale was {scale}");
        assert!(shadow.ratio(base * 1.04) < scale);
        assert!(shadow.ratio(base * 1.18) > scale);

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
        let noisy = ShadowGuard::from_rebate(negative, std::iter::once(rebate.as_slice()));
        assert!((1.03..1.035).contains(&scale_for(&pixels, &noisy)));
    }

    #[test]
    fn colour_guards_the_worst_channel_per_site_and_bw_guards_summed_light() {
        let calibration = Calibration {
            dmin: DVec3::new(0.5, 0.25, 0.125),
        };
        let colour = NegativeInput::from(calibration);
        let bw = NegativeInput::black_and_white(calibration);
        let measure = |negative| {
            let guard = ShadowGuard::undiscounted(negative);
            let ratios = std::array::from_fn::<_, PATCH, _>(|i| {
                let mut scan = calibration.dmin * 0.5;
                scan[i % 3] = 1.125 * calibration.dmin[i % 3];
                guard.ratio(scan)
            });
            supported_scale([3, 3], &ratios, |_| Ok(true), &|| false)
                .unwrap()
                .unwrap()
        };
        // No individual channel has a majority above base, but every site does.
        assert_eq!(measure(colour), 1.1255);
        assert_eq!(measure(bw), 1.);
        let scan = DVec3::new(0.625, 0.25, 0.0625);
        assert_eq!(ShadowGuard::undiscounted(bw).ratio(scan), 15. / 14.);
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
