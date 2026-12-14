//! Statistical analysis consumes ordered forward-model batches, not a particular pixel evaluator.

use super::*;
use std::ops::Range;

pub(crate) trait ForwardModel {
    fn read(
        &mut self,
        negative: NegativeInput,
        points: &[DVec3],
        cancelled: &mut dyn FnMut() -> bool,
        consume: &mut dyn FnMut(usize, DVec3) -> Result<(), Error>,
    ) -> Result<bool, Error>;
}

#[cfg(test)]
pub(super) struct ScalarReference;

#[cfg(test)]
impl ForwardModel for ScalarReference {
    fn read(
        &mut self,
        negative: NegativeInput,
        points: &[DVec3],
        cancelled: &mut dyn FnMut() -> bool,
        consume: &mut dyn FnMut(usize, DVec3) -> Result<(), Error>,
    ) -> Result<bool, Error> {
        let inversion = crate::processing::Inversion::new(negative)?;
        for (index, &point) in points.iter().enumerate() {
            if cancelled() {
                return Ok(false);
            }
            consume(index, inversion.apply(point)?.rgb)?;
        }
        Ok(true)
    }
}

pub(super) struct SampleBatch {
    pub points: Vec<DVec3>,
    pub groups: Vec<Range<usize>>,
}

impl SampleBatch {
    pub fn new<'a>(groups: impl IntoIterator<Item = &'a [DVec3]>) -> Self {
        let mut points = Vec::new();
        let mut ranges = Vec::new();
        for group in groups {
            let start = points.len();
            points.extend_from_slice(group);
            ranges.push(start..points.len());
        }
        Self {
            points,
            groups: ranges,
        }
    }

    pub fn read(
        &self,
        model: &mut impl ForwardModel,
        negative: NegativeInput,
        cancelled: &mut dyn FnMut() -> bool,
        mut consume: impl FnMut(usize, usize, DVec3) -> Result<(), Error>,
    ) -> Result<bool, Error> {
        let mut next = 0;
        let mut group = 0;
        let completed = model.read(negative, &self.points, cancelled, &mut |index, positive| {
            if index != next || index >= self.points.len() {
                return Err(Error::InvalidParameter(
                    "analysis model changed sample order",
                ));
            }
            if !positive.is_finite() {
                return Err(Error::NumericalOverflow);
            }
            while index >= self.groups[group].end {
                group += 1;
            }
            consume(group, index - self.groups[group].start, positive)?;
            next += 1;
            Ok(())
        })?;
        if completed && next != self.points.len() {
            return Err(Error::InvalidParameter("analysis model omitted samples"));
        }
        Ok(completed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::processing::Inversion;

    #[test]
    fn ordered_batches_keep_groups_and_local_indices_even_with_empty_groups() {
        let points = [DVec3::splat(0.03), DVec3::splat(0.04), DVec3::splat(0.05)];
        let batch = SampleBatch::new([&[][..], &points[..2], &points[2..], &[][..]]);
        let negative = NegativeInput::from(Calibration {
            dmin: DVec3::splat(0.2),
        });
        let scalar = Inversion::new(negative).unwrap();
        let mut visited = Vec::new();
        assert!(
            batch
                .read(
                    &mut ScalarReference,
                    negative,
                    &mut || false,
                    |group, index, positive| {
                        visited.push((group, index, positive));
                        Ok(())
                    }
                )
                .unwrap()
        );
        assert_eq!(
            visited,
            [
                (1, 0, scalar.apply(points[0]).unwrap().rgb),
                (1, 1, scalar.apply(points[1]).unwrap().rgb),
                (2, 0, scalar.apply(points[2]).unwrap().rgb)
            ]
        );
    }

    #[test]
    fn forward_model_results_cannot_silently_omit_reorder_or_invent_samples() {
        struct ResultShape(u8);
        impl ForwardModel for ResultShape {
            fn read(
                &mut self,
                _: NegativeInput,
                _: &[DVec3],
                _: &mut dyn FnMut() -> bool,
                consume: &mut dyn FnMut(usize, DVec3) -> Result<(), Error>,
            ) -> Result<bool, Error> {
                match self.0 {
                    0 => {
                        consume(0, DVec3::ONE)?;
                        Ok(true)
                    }
                    1 => {
                        consume(1, DVec3::ONE)?;
                        Ok(true)
                    }
                    2 => {
                        consume(0, DVec3::ONE)?;
                        consume(0, DVec3::ONE)?;
                        Ok(true)
                    }
                    3 => {
                        consume(0, DVec3::splat(f64::NAN))?;
                        Ok(true)
                    }
                    4 => {
                        consume(0, DVec3::ONE)?;
                        consume(1, DVec3::ONE)?;
                        consume(2, DVec3::ONE)?;
                        Ok(true)
                    }
                    _ => {
                        consume(0, DVec3::ONE)?;
                        Ok(false)
                    }
                }
            }
        }
        let points = [DVec3::splat(0.03); 2];
        let batch = SampleBatch::new([points.as_slice()]);
        let negative = NegativeInput::from(Calibration {
            dmin: DVec3::splat(0.2),
        });
        for mode in 0..5 {
            assert!(
                batch
                    .read(
                        &mut ResultShape(mode),
                        negative,
                        &mut || false,
                        |_, _, _| Ok(())
                    )
                    .is_err()
            );
        }
        assert!(
            !batch
                .read(&mut ResultShape(5), negative, &mut || false, |_, _, _| Ok(
                    ()
                ))
                .unwrap()
        );
    }
}
