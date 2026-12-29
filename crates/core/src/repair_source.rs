//! Repair evaluation from resolved working-positive samples.
use crate::{
    Error,
    photographic::stages::healing::{EvaluatedRepair, evaluate_with as heal},
    repair::{Execution, Repair},
    scan::ImageSource,
};

/// Evaluate against this source's unrepaired working positive, storing f64 source values as f32.
pub fn evaluate(source: &ImageSource<'_>, repair: &Repair) -> Result<EvaluatedRepair, Error> {
    evaluate_with(source, repair, &mut Execution::default())
        .map(|result| result.expect("uncancelled repair evaluation"))
}

pub(crate) fn evaluate_with(
    source: &ImageSource<'_>,
    repair: &Repair,
    execution: &mut Execution<'_>,
) -> Result<Option<EvaluatedRepair>, Error> {
    if (execution.cancelled)() {
        return Ok(None);
    }
    heal(
        repair,
        source.area(),
        |point| {
            let value = source.sample(point)?.as_vec3().to_array();
            if value.iter().all(|channel| channel.is_finite()) {
                Ok(value)
            } else {
                Err(Error::NumericalOverflow)
            }
        },
        execution,
    )
}

#[cfg(all(test, feature = "project", feature = "ocio-reference"))]
mod tests {
    use super::*;
    use crate::scan::CapturedSource;
    use crate::{
        processing::{Calibration, FilmBaseline, InputSettings, Pipeline},
        repair::{RepairId, RepairMask, RepairOrigin},
    };
    use glam::DVec3;

    #[test]
    fn repair_sampling_sees_factory_normalized_ap1_but_negative_and_native_samples_do_not_change() {
        let file = crate::exposure_fixture::neutral_dng_with_defect(1.3);
        let scan = CapturedSource::open(file.path()).unwrap();
        let (device, queue) = crate::gpu::test_device();
        let context = crate::evaluation::Context::new(&device, Default::default());
        let camera = crate::scan::CameraReference::new(&scan, &context, &queue).unwrap();
        let repair = Repair {
            id: RepairId(1),
            origin: RepairOrigin::Manual,
            mask: RepairMask::new([10, 10], [13, 13], vec![true; 13 * 13]).unwrap(),
            offset: [31, 31],
        };
        let negative: InputSettings = Calibration {
            dmin: DVec3::splat(0.2),
        }
        .into();
        let before = evaluate(
            &ImageSource::new(&scan, &negative, None, None, &context, &queue).unwrap(),
            &repair,
        )
        .unwrap();
        let samples = camera.sample([48, 48]).unwrap();
        assert!(
            camera.sample([16, 16]).unwrap().max_element() < samples.min_element() * 0.1,
            "fixture must contain an actual sensor defect, not merely a mask"
        );
        let reference = crate::photo_acquisition::digital_reference(&scan, &context, &queue);
        assert!(
            matches!(
                reference,
                crate::exposure_reference::ReferenceExposure::Matched(_)
            ),
            "{reference:?}"
        );
        let reference_ev = Some(reference.ev());
        let evaluated = evaluate(
            &ImageSource::new(
                &scan,
                InputSettings::Digital {},
                reference_ev,
                None,
                &context,
                &queue,
            )
            .unwrap(),
            &repair,
        )
        .unwrap();
        let expected = 6000. / 65535. * 1.3_f64.exp2();
        let mut checked = 0;
        for (_, pixel) in evaluated.pixels() {
            for value in pixel {
                assert!(
                    (f64::from(value) / expected - 1.).abs() < 0.03,
                    "{pixel:?} vs {expected}"
                );
            }
            checked += 1;
        }
        assert_eq!(checked, 169);
        assert_eq!(
            crate::scan::CameraReference::new(&scan, &context, &queue)
                .unwrap()
                .sample([48, 48])
                .unwrap(),
            samples,
            "normalization must not rewrite native camera samples"
        );
        let after = evaluate(
            &ImageSource::new(&scan, negative, reference_ev, None, &context, &queue).unwrap(),
            &repair,
        )
        .unwrap();
        assert_eq!(
            before.pixels().collect::<Vec<_>>(),
            after.pixels().collect::<Vec<_>>()
        );
        let grade = Pipeline::new(
            InputSettings::Digital {},
            FilmBaseline::default(),
            InputSettings::Digital {}
                .positive_matrix(scan.info().transforms.as_shot.unwrap(), reference_ev)
                .unwrap(),
        )
        .unwrap();
        for (_, pixel) in evaluated.pixels() {
            let rgb = DVec3::from_array(pixel.map(f64::from));
            assert_eq!(
                grade
                    .apply_baseline(crate::processing::InvertedPixel { rgb })
                    .unwrap()
                    .rgb,
                rgb
            );
        }
    }
}
