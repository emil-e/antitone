//! Estimate missing film base from picture shadows. Even the darkest
//! scene shadows can retain dye, so this is not a measured clear-film value.

use super::{
    InversionFrame, SamplingEligibility,
    shadows::{PATCH, PictureGrid, SIDE, patch_sites},
};
use crate::{Error, flat_field::FlatField};
use glam::DVec3;

// Ignore isolated bright defects without needing a broad shadow plateau.
const TAIL_PATCHES: usize = 8;

pub(super) fn estimate<'a>(
    frames: impl Iterator<Item = &'a InversionFrame<'a>>,
    field: Option<&FlatField>,
    cancelled: &impl Fn() -> bool,
) -> Result<Option<DVec3>, Error> {
    let mut peaks = Vec::new();
    for frame in frames {
        let support = SamplingEligibility::new(frame.grid.area(), frame.areas, frame.regions)?;
        let grid = PictureGrid {
            input: frame.grid,
            field,
            support: &support,
        };
        let [width, height] = frame.grid.size().map(|n| n as usize);
        let mut patches = Vec::new();
        for y in (0..height.saturating_sub(SIDE - 1)).step_by(SIDE) {
            if cancelled() {
                return Ok(None);
            }
            for x in (0..width.saturating_sub(SIDE - 1)).step_by(SIDE) {
                let Some(samples) = grid.patch(patch_sites(x, y, width))? else {
                    continue;
                };
                patches.push(DVec3::from_array(std::array::from_fn(|c| {
                    let mut values = samples.map(|p| p[c]);
                    *values.select_nth_unstable_by(PATCH / 2, f64::total_cmp).1
                })));
            }
        }
        if let Some(peak) = frame_peak(patches) {
            peaks.push(peak);
        }
    }
    if cancelled() {
        return Ok(None);
    }
    roll_reference(&peaks)
        .map(Some)
        .ok_or(Error::UnusableSample(
            "too few clear film rebate samples for Dmin and no supported deep picture shadows",
        ))
}

fn frame_peak(mut patches: Vec<DVec3>) -> Option<DVec3> {
    if patches.len() < TAIL_PATCHES {
        return None;
    }
    let peak = DVec3::from_array(std::array::from_fn(|c| {
        let brighter = |a: &DVec3, b: &DVec3| b[c].total_cmp(&a[c]);
        patches.select_nth_unstable_by(TAIL_PATCHES - 1, brighter).1[c]
    }));
    if !peak.is_finite() || peak.min_element() <= 0. {
        return None;
    }

    // Reject blank or nearly flat pictures. Look for about 0.1 density
    // of contrast in each channel within this frame, not between exposures.
    for c in 0..3 {
        let dense = patches.iter().filter(|p| p[c] < peak[c] * 0.8);
        if dense.take(TAIL_PATCHES).count() < TAIL_PATCHES {
            return None;
        }
    }
    Some(peak)
}

fn roll_reference(peaks: &[DVec3]) -> Option<DVec3> {
    // Prefer the strongest geometric mean transmission. Keep one frame's
    // colour, with a stable tie break independent of browsing order.
    peaks.iter().copied().max_by(|a, b| {
        a.element_product()
            .total_cmp(&b.element_product())
            .then_with(|| a.x.total_cmp(&b.x))
            .then_with(|| a.y.total_cmp(&b.y))
            .then_with(|| a.z.total_cmp(&b.z))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        coverage::Coverage,
        processing::{Calibration, NegativeInput},
        roll_analysis::gpu::{
            CameraSampler,
            fit::{
                BaseSource, FrameMeasurements, MIN_PICTURE_SAMPLES, fit_inversion, rebate_row,
                sample_frame,
            },
        },
        scan::{AnalysisInput, LoadedCapture},
        scan_regions::Areas,
    };
    use std::sync::Arc;

    #[test]
    fn reviewed_picture_without_a_mask_can_supply_corrected_shadows_but_rebate_wins() {
        let file = crate::raw::fixture::bayer_dng_with_as_shot_samples([1; 3], |x, y| {
            let shadow = !(18..46).contains(&x) && !(18..46).contains(&y);
            [if shadow { 24000 } else { 6000 }; 3]
        });
        let scan = LoadedCapture::open(file.path()).unwrap();
        let (_device, queue, renderer) = crate::photographic::test_support::render_context();
        let grid = Arc::new(
            AnalysisInput::capture(&scan, renderer.evaluation(), &queue, || false)
                .unwrap()
                .unwrap(),
        );
        let area = grid.area();
        let gains = DVec3::new(1.25, 0.9, 0.7);
        let field = Arc::new(
            FlatField::from_nodes(
                [area.x, area.y, area.width, area.height],
                [2, 2],
                vec![gains; 4],
            )
            .unwrap(),
        );
        let sampler = CameraSampler::retained(
            renderer.evaluation(),
            &queue,
            grid.clone(),
            Some(field.clone()),
        )
        .unwrap();
        let mut areas = Areas::default();
        areas.edit_picture(Coverage::rectangle(area));
        let measure = |areas: &Areas| {
            let matrix = scan.info().transforms.unity;
            sample_frame(&sampler, area, matrix.into(), areas, None, &|| false)
                .unwrap()
                .unwrap()
        };
        let mut measurements = measure(&areas);
        assert!(measurements.rebate.is_empty());

        let fit = |measurements: &FrameMeasurements, areas: &Areas| {
            let frame = InversionFrame {
                grid: &grid,
                areas,
                regions: None,
                measurements,
            };
            let input = NegativeInput::from(Calibration { dmin: DVec3::ONE });
            fit_inversion(
                renderer.evaluation(),
                &queue,
                &[frame],
                input.into(),
                Some(&field),
                &|| false,
            )
        };

        let (inversion, source) = fit(&measurements, &areas).unwrap().unwrap();
        assert_eq!(source, BaseSource::PictureShadows);
        let shadow = gains * (24000. / 65535.);
        // The plateau is uniform up to rounding of the gathered samples
        // and interpolated field. Only a strictly brighter majority adds the margin.
        let ratio = inversion.negative().calibration.dmin / shadow;
        assert!(
            [1., 1.0005]
                .into_iter()
                .any(|scale| { ratio.abs_diff_eq(DVec3::splat(scale), f64::from(f32::EPSILON)) }),
            "{ratio}"
        );

        let rebate = shadow * 1.10;
        measurements.rebate = rebate_row([rebate; 100]);
        let (inversion, source) = fit(&measurements, &areas).unwrap().unwrap();
        assert_eq!(source, BaseSource::Rebate);
        assert_eq!(inversion.negative().calibration.dmin, rebate);

        // The same slightly low reference needs protection with a quiet
        // rebate, but its 3% shortfall is within the scatter of a noisy one.
        let low = shadow * 0.97;
        measurements.rebate = rebate_row([low; 80]);
        let (quiet, _) = fit(&measurements, &areas).unwrap().unwrap();
        assert!(quiet.negative().calibration.dmin.cmpge(shadow).all());

        measurements.rebate = rebate_row([low * 0.99, low * 1.01].repeat(40));
        let (noisy, source) = fit(&measurements, &areas).unwrap().unwrap();
        assert_eq!(source, BaseSource::Rebate);
        assert!(
            noisy
                .negative()
                .calibration
                .dmin
                .abs_diff_eq(low, f64::EPSILON)
        );

        // A single qualifying column on either side alternates between
        // differently illuminated rebates. The same values in raster order
        // must not suppress the real shadow when every pair crosses the image.
        measurements.rebate = sampler
            .sample_rebate(
                area,
                |site| site.x == area.x || site.x == area.x + area.width - 1,
                || false,
            )
            .unwrap()
            .unwrap();
        assert_eq!(measurements.rebate.len(), 2 * area.height as usize);
        for (i, site) in measurements.rebate.iter_mut().enumerate() {
            site.light = low * if i % 2 == 0 { 0.99 } else { 1.01 };
        }
        let (strips, source) = fit(&measurements, &areas).unwrap().unwrap();
        assert_eq!(source, BaseSource::Rebate);
        assert!(strips.negative().calibration.dmin.cmpge(shadow).all());

        let mut interior = Areas::default();
        interior.edit_picture(Coverage::rectangle([20, 20, 24, 24].into()));
        let dense = measure(&interior);
        assert!(dense.picture.len() >= MIN_PICTURE_SAMPLES);
        assert!(matches!(
            fit(&dense, &interior),
            Err(Error::UnusableSample(_))
        ));
    }

    #[test]
    fn separate_channel_limits_survive_seven_brighter_defects() {
        let base = DVec3::new(0.45, 0.29, 0.16);
        let mut patches = vec![base * 0.4; 32];
        for channel in 0..3 {
            for patch in &mut patches[channel * 8..channel * 8 + 8] {
                patch[channel] = base[channel];
            }
        }
        patches.extend([DVec3::ONE; 7]);
        assert_eq!(frame_peak(patches), Some(base));
    }

    #[test]
    fn blank_flat_or_sparse_pictures_cannot_set_the_base() {
        assert_eq!(frame_peak(vec![DVec3::ONE; 64]), None);
        let faint = (0..900).map(|i| DVec3::splat(0.2 + (i % 4) as f64 * 0.01));
        assert_eq!(frame_peak(faint.collect()), None);
        let mut spots = vec![DVec3::splat(0.2); 64];
        spots.extend([DVec3::ONE; 7]);
        assert_eq!(frame_peak(spots), None);
        assert_eq!(frame_peak(vec![DVec3::ONE; 7]), None);
    }

    #[test]
    fn the_strongest_whole_frame_wins_without_splicing_channel_maxima() {
        let base = DVec3::new(0.45, 0.29, 0.16);
        let peer = base * DVec3::new(0.8, 1.2, 0.65);
        assert_eq!(roll_reference(&[base, peer]), Some(base));
        assert_eq!(roll_reference(&[peer, base]), Some(base));
        let tied = DVec3::new(base.y, base.x, base.z);
        assert_eq!(roll_reference(&[tied, base]), roll_reference(&[base, tied]));
    }
}
