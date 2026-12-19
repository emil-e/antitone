use super::SamplingEligibility;
use crate::{
    Error,
    color::AP1_TO_XYZ,
    flat_field::FlatField,
    processing::{Inversion, NegativeInput},
    raw::Rect,
    scan::AnalysisInput,
};
use glam::{DMat3, DVec3};

// A narrow rebate need not occupy much of a sampled frame, but a handful
// of sites is not a useful basis for replacing the roll's pooled estimate.
const MIN_REBATE_SITES: usize = 64;
pub(super) const SIDE: usize = 3;
pub(super) const PATCH: usize = SIDE * SIDE;
// Do not let a grossly discrepant patch set the black point for an entire roll.
const MAX_SCALE: f64 = 1.25;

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

    pub fn patch(&self, indices: [usize; PATCH]) -> Result<Option<[DVec3; PATCH]>, Error> {
        let [x, y] = self.input.position(indices[0])?;
        let [right, bottom] = self.input.position(indices[PATCH - 1])?;
        let footprint = Rect {
            x,
            y,
            width: right - x + 1,
            height: bottom - y + 1,
        };
        if !self.support.picture(footprint) {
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

pub(super) fn frame_scale(
    input: &AnalysisInput,
    camera_to_ap1: DMat3,
    field: Option<&FlatField>,
    support: &SamplingEligibility<'_>,
    negative: NegativeInput,
    cancelled: &impl Fn() -> bool,
) -> Result<Option<f64>, Error> {
    let dimensions = input.size().map(|n| n as usize);
    let [width, height] = dimensions;
    let weights = camera_to_ap1.transpose() * AP1_TO_XYZ.row(1);
    let original = Inversion::new(negative)?;
    let grid = PictureGrid {
        input,
        field,
        support,
    };
    let mut clipped = vec![false; width * height];
    for y in 0..height {
        if cancelled() {
            return Ok(None);
        }
        for x in 0..width {
            let index = y * width + x;
            let position @ [x, y] = input.position(index)?;
            let camera = grid.corrected(index, position)?;
            if weights.min_element() >= 0. && camera.cmplt(negative.calibration.dmin).all() {
                continue;
            }
            let footprint = Rect {
                x,
                y,
                width: 1,
                height: 1,
            };
            clipped[index] =
                support.picture(footprint) && weights.dot(original.apply(camera)?.rgb) <= 0.;
        }
    }
    if !clipped.iter().any(|&p| p) {
        return Ok((!cancelled()).then_some(1.));
    }
    supported_scale(
        dimensions,
        &clipped,
        negative,
        weights,
        |sites| grid.patch(sites),
        cancelled,
    )
}

fn supported_scale(
    [width, height]: [usize; 2],
    clipped: &[bool],
    negative: NegativeInput,
    weights: DVec3,
    read: impl Fn([usize; PATCH]) -> Result<Option<[DVec3; PATCH]>, Error>,
    cancelled: &impl Fn() -> bool,
) -> Result<Option<f64>, Error> {
    let median_above_black = |inverse: &Inversion, patch: &[DVec3; PATCH]| -> Result<bool, Error> {
        let mut bright = 0;
        for &camera in patch {
            if weights.dot(inverse.apply(camera)?.rgb) > 0. {
                bright += 1;
            }
        }
        Ok(bright > PATCH / 2)
    };
    let at = |scale| {
        let mut effective = negative;
        effective.calibration.dmin *= scale;
        Inversion::new(effective)
    };
    let mut scale = 1.;
    let mut effective = at(scale)?;
    let limit = at(MAX_SCALE)?;
    // Use overlapping patches so a narrow two-site shadow does not have to
    // align with a tile boundary. A speck or one-site-wide line cannot vote.
    for y in 0..height.saturating_sub(SIDE - 1) {
        if cancelled() {
            return Ok(None);
        }
        for x in 0..width.saturating_sub(SIDE - 1) {
            let sites = patch_sites(x, y, width);
            if sites.iter().filter(|&&i| clipped[i]).count() <= PATCH / 2 {
                continue;
            }
            let Some(patch) = read(sites)? else {
                continue;
            };
            if median_above_black(&effective, &patch)? || !median_above_black(&limit, &patch)? {
                continue;
            }
            let mut lo = scale;
            let mut hi = MAX_SCALE;
            while hi - lo > 0.0001 {
                let mid = (lo + hi) * 0.5;
                if median_above_black(&at(mid)?, &patch)? {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            // Leave room for f32 response and flat-field evaluation at the join.
            scale = (hi + 0.0005).min(MAX_SCALE);
            effective = at(scale)?;
        }
    }
    Ok((!cancelled()).then_some(scale))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::processing::{Calibration, InputPipeline};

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
        use crate::{coverage::Coverage, scan::DevelopedSource, scan_regions::Areas};

        let fixture = |name| {
            std::path::Path::new(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../tests/fixtures/raw"
            ))
            .join(name)
        };
        let light = DevelopedSource::open_fixture(&fixture("bare-light.dng"), None).unwrap();
        let field =
            crate::flat_field::reference::estimate(&light, [16, 16, 352, 288].into()).unwrap();
        let scan = DevelopedSource::open_fixture(
            &fixture("illuminated-patches.dng"),
            Some(crate::source::UNITY_WB),
        )
        .unwrap();
        let input = AnalysisInput::capture(&scan, || false).unwrap().unwrap();
        let matrix = scan.camera_to_ap1();

        // Uncorrected, the lower-left neutral patch is above base in measured luma.
        // Put the reference just beyond its nominal transmission (3000 sensor codes).
        let mut areas = Areas::default();
        areas.edit_picture(Coverage::rectangle([28, 284, 8, 8].into()));
        let support = SamplingEligibility::new(input.area(), &areas, None).unwrap();
        let negative = NegativeInput::from(Calibration {
            dmin: DVec3::splat(1.005 * 3000. / 4031.),
        });
        let scale = |map| {
            frame_scale(&input, matrix, map, &support, negative, &|| false)
                .unwrap()
                .unwrap()
        };
        assert!(
            scale(None) > 1.02,
            "the uncorrected picture must need the guard"
        );
        assert_eq!(scale(Some(&field)), 1.);

        // A roll uses the strongest individual guard, not a running adjustment
        // to the inversion used for subsequent photos.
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
            // Every sample is a fixed ratio of base in each channel. Its sign
            // is therefore known independently of the inversion code.
            let clipped = pixels.map(|p| p.x >= base.x);
            let read = |sites: [usize; PATCH]| {
                Ok((sites[PATCH - 1] % 16 < 12).then(|| sites.map(|i| pixels[i])))
            };
            supported_scale(
                dimensions,
                &clipped,
                negative,
                AP1_TO_XYZ.row(1),
                read,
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
        let mut effective = negative;
        effective.calibration.dmin *= scale;
        let pipe = InputPipeline::new(effective, DMat3::IDENTITY).unwrap();
        assert!(pipe.apply(base * 1.04).unwrap().rgb.min_element() > 0.);
        assert_eq!(pipe.apply(base * 1.18).unwrap().rgb, DVec3::ZERO);
    }
}
