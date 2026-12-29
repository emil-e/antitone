use super::SamplingEligibility;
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

// Protect the transmission used by each material before separation or
// the characteristic can change what appears dark.
fn transmission(scan: DVec3, negative: NegativeInput) -> f64 {
    let base = negative.calibration.dmin;
    if negative.is_colour() {
        (scan / base).max_element()
    } else {
        scan.element_sum() / base.element_sum()
    }
}

pub(super) fn frame_scale(
    input: &AnalysisInput,
    field: Option<&FlatField>,
    support: &SamplingEligibility<'_>,
    negative: NegativeInput,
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
            ratios.push(transmission(scan, negative));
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

    #[cfg(target_os = "macos")]
    #[test]
    fn matched_flat_field_keeps_a_brightly_scanned_shadow_from_moving_black() {
        use super::super::{FrameMeasurements, InversionFrame, guard_shadows};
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
        let scale = |map| {
            frame_scale(&input, map, &support, negative, &|| false)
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
        let measurements = FrameMeasurements {
            camera_to_ap1: matrix,
            rebate: vec![],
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
        for field in [None, Some(&field)] {
            let guarded = guard_shadows(&frames, field, negative, &|| false)
                .unwrap()
                .unwrap();
            assert_eq!(
                guarded.calibration.dmin,
                negative.calibration.dmin * scale(field)
            );
        }
        assert!(
            guard_shadows(&frames, None, negative, &|| true)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn supported_narrow_shadows_move_black_but_specks_and_excluded_patches_do_not() {
        let base = DVec3::new(0.42, 0.3, 0.14);
        let negative = NegativeInput::from(Calibration { dmin: base });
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
        let guard = |pixels: &[DVec3; 256]| {
            let ratios = pixels.map(|p| transmission(p, negative));
            supported_scale(
                dimensions,
                &ratios,
                |sites| Ok(sites[PATCH - 1] % 16 < 12),
                &|| false,
            )
            .unwrap()
            .unwrap()
        };
        assert_eq!(guard(&pixels), 1.);
        // Two sites across and several down, deliberately between non-overlapping tiles.
        for y in 3..9 {
            pixels[y * 16 + 5..y * 16 + 7].fill(base * 1.04);
        }
        let scale = guard(&pixels);
        assert!(scale > 1.04 && scale < 1.041, "scale was {scale}");
        assert!(transmission(base * 1.04, negative) < scale);
        assert!(transmission(base * 1.18, negative) > scale);
    }

    #[test]
    fn colour_guards_the_worst_channel_per_site_and_bw_guards_summed_light() {
        let calibration = Calibration {
            dmin: DVec3::new(0.5, 0.25, 0.125),
        };
        let colour = NegativeInput::from(calibration);
        let bw = NegativeInput::black_and_white(calibration);
        let measure = |negative| {
            let ratios = std::array::from_fn::<_, PATCH, _>(|i| {
                let mut scan = calibration.dmin * 0.5;
                scan[i % 3] = 1.125 * calibration.dmin[i % 3];
                transmission(scan, negative)
            });
            supported_scale([3, 3], &ratios, |_| Ok(true), &|| false)
                .unwrap()
                .unwrap()
        };
        // No individual channel has a majority above base, but every site does.
        assert_eq!(measure(colour), 1.1255);
        assert_eq!(measure(bw), 1.);
        let scan = DVec3::new(0.625, 0.25, 0.0625);
        assert_eq!(transmission(scan, bw), 15. / 14.);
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
