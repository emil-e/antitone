//! Bounded image inputs for the CPU donor/healing algorithms, independent of pixel evaluation.

use super::*;

pub(crate) trait BaseImage {
    /// Return row-major unrepaired AP1. Unneeded cells are zero and need not have valid AP1;
    /// this keeps defects inside the repair mask out of the target's input requirements.
    fn read(
        &mut self,
        region: SourceRegion,
        needed: Option<&[bool]>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<Vec<Ap1>>, Error>;
}

impl<F> BaseImage for F
where
    F: FnMut([u32; 2]) -> Result<Ap1, Error>,
{
    fn read(
        &mut self,
        region: SourceRegion,
        needed: Option<&[bool]>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<Vec<Ap1>>, Error> {
        let cells = region_cells(region)?;
        if needed.is_some_and(|mask| mask.len() != cells) {
            return Err(Error::InvalidParameter(
                "repair input selection differs from its region",
            ));
        }
        let mut pixels = vec![[0.; 3]; cells];

        for y in 0..region.height {
            for x in 0..region.width {
                if cancelled() {
                    return Ok(None);
                }
                let index = (u64::from(y) * u64::from(region.width) + u64::from(x)) as usize;
                if needed.is_none_or(|mask| mask[index]) {
                    pixels[index] = self([region.x + x, region.y + y])?;
                }
            }
        }

        Ok(Some(pixels))
    }
}

pub(super) fn read(
    image: &mut impl BaseImage,
    region: SourceRegion,
    needed: Option<&[bool]>,
    execution: &mut Execution<'_>,
) -> Result<Option<Vec<Ap1>>, Error> {
    if (execution.cancelled)() {
        return Ok(None);
    }
    let cells = region_cells(region)?;
    if needed.is_some_and(|mask| mask.len() != cells) {
        return Err(Error::InvalidParameter(
            "repair input selection differs from its region",
        ));
    }

    let pixels = image.read(region, needed, execution.cancelled)?;
    if pixels.as_ref().is_some_and(|pixels| pixels.len() != cells) {
        return Err(Error::InvalidParameter(
            "repair input pixels differ from their region",
        ));
    }

    Ok(pixels)
}

fn region_cells(region: SourceRegion) -> Result<usize, Error> {
    region.validate()?;
    usize::try_from(u64::from(region.width) * u64::from(region.height))
        .map_err(|_| Error::InvalidParameter("repair input region is too large"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_inputs_keep_original_coordinates_and_do_not_read_masked_defects() {
        let region = SourceRegion::from([12, 9, 3, 2]);
        let needed = [true, false, true, false, true, false];
        let expected = [[12, 9], [14, 9], [13, 10]];
        let mut acquired = Vec::new();
        let pixels = read(
            &mut |point: [u32; 2]| {
                assert!(
                    expected.contains(&point),
                    "masked defects must not be sampled"
                );
                acquired.push(point);
                Ok([
                    -(point[0] as f32),
                    point[1] as f32 + 4.,
                    2. * point[1] as f32,
                ])
            },
            region,
            Some(&needed),
            &mut Execution::default(),
        )
        .unwrap()
        .unwrap();

        assert_eq!(acquired, expected);
        assert_eq!(
            pixels,
            [
                [-12., 13., 18.],
                [0.; 3],
                [-14., 13., 18.],
                [0.; 3],
                [-13., 14., 20.],
                [0.; 3],
            ]
        );
    }

    #[test]
    fn region_inputs_reject_bad_shapes_and_discard_cancelled_partial_reads() {
        struct Short {
            calls: usize,
        }

        impl BaseImage for Short {
            fn read(
                &mut self,
                _: SourceRegion,
                _: Option<&[bool]>,
                _: &dyn Fn() -> bool,
            ) -> Result<Option<Vec<Ap1>>, Error> {
                self.calls += 1;
                Ok(Some(vec![[0.; 3]]))
            }
        }

        let region = SourceRegion::from([12, 9, 3, 2]);
        let mut short = Short { calls: 0 };
        assert!(matches!(
            read(&mut short, region, None, &mut Execution::default()),
            Err(Error::InvalidParameter(_))
        ));
        assert_eq!(short.calls, 1);
        assert!(matches!(
            read(&mut short, region, Some(&[true]), &mut Execution::default()),
            Err(Error::InvalidParameter(_))
        ));
        assert_eq!(short.calls, 1);
        assert!(
            read(
                &mut short,
                region,
                None,
                &mut Execution {
                    cancelled: &|| true
                }
            )
            .unwrap()
            .is_none()
        );
        assert_eq!(short.calls, 1);

        let stopped = std::cell::Cell::new(false);
        let mut acquired = 0;
        assert!(
            read(
                &mut |_: [u32; 2]| {
                    acquired += 1;
                    stopped.set(true);
                    Ok([1.; 3])
                },
                region,
                None,
                &mut Execution {
                    cancelled: &|| stopped.get()
                }
            )
            .unwrap()
            .is_none()
        );
        assert_eq!(acquired, 1);
    }
}
