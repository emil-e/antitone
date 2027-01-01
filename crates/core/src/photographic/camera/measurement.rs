//! Equal-area measurements of an original camera-light rectangle.

use crate::{
    Error,
    evaluation::{CellRegion, Context, Domain, Grid, Region, Tiling, Value},
    geometry::{SourceRegion, cell_region},
    gpu::submission::Queue,
    reconstruction::reconstruct_tiled,
};
use glam::DVec3;

/// A bounded measurement lattice independent of the display or thumbnail size.
pub(crate) fn size(area: SourceRegion) -> [u32; 2] {
    let scale = (256. / f64::from(area.width.max(area.height))).min(1.);
    [area.width, area.height].map(|n| (f64::from(n) * scale).round().max(1.) as u32)
}

pub(crate) fn read(
    context: &Context,
    queue: &Queue,
    light: Value,
    area: SourceRegion,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<DVec3>, Error> {
    Ok(
        read_grid(context, queue, light, area, size(area), cancelled)?
            .into_iter()
            .map(|[r, g, b, _]| DVec3::new(r.into(), g.into(), b.into()))
            .collect(),
    )
}

/// Read an original rectangle or equal-area means on a smaller grid, row-major from
/// the rectangle's top left. The returned samples stay in linear camera units.
pub fn read_grid(
    context: &Context,
    queue: &Queue,
    light: Value,
    area: SourceRegion,
    [width, height]: [u32; 2],
    cancelled: impl Fn() -> bool,
) -> Result<Vec<[f32; 4]>, Error> {
    let domain = light.domain();
    if domain.grid != Grid::axis_aligned([0.; 2], [1.; 2])
        || !domain.finite()?.contains_region(cell_region(area)?)
    {
        return Err(Error::InvalidParameter(
            "measurement requires original camera cells",
        ));
    }
    if width == 0 || height == 0 || width > area.width || height > area.height {
        return Err(Error::InvalidParameter("invalid measurement grid"));
    }
    let (means, bounds, grid) = if [width, height] == [area.width, area.height] {
        (light, cell_region(area)?, domain.grid)
    } else {
        let bounds = CellRegion::new([0; 2], [width, height]);
        let grid = Grid::axis_aligned(
            [f64::from(area.x), f64::from(area.y)],
            [
                f64::from(area.width) / f64::from(width),
                f64::from(area.height) / f64::from(height),
            ],
        );
        let means = reconstruct_tiled(
            light,
            Domain {
                bounds: Some(bounds),
                grid,
            },
        )?;
        (means, bounds, grid)
    };
    // Bound the *input* to each readback block. A small output grid can still
    // span a full sensor, forcing thousands of partial contributions per block.
    let tile = grid
        .pitch
        .map(|pitch| (crate::reconstruction::COALESCED_SPAN / pitch).max(1.) as u32);
    let query = context.request(means, Region { bounds, grid }, Tiling { tile })?;
    let count = width.checked_mul(height).ok_or(Error::NumericalOverflow)?;
    let mut samples = vec![[0.; 4]; count as usize];
    context
        .read(queue, &query, cancelled, |part, block| {
            for (row, pixels) in block.chunks_exact(part.width as usize).enumerate() {
                let at = bounds.index([part.x, part.y + row as i32]);
                samples[at..at + pixels.len()].copy_from_slice(pixels);
            }
            Ok(())
        })?
        .ok_or(Error::Cancelled)?;
    Ok(samples)
}

/// Compact, interpretation-independent camera light. Resampling precedes any
/// residual scan correction, inversion, grading or display transform.
pub fn proxy(
    context: &Context,
    queue: &Queue,
    source: &crate::scan::LoadedCapture,
) -> Result<crate::capture::CaptureProxy, Error> {
    proxy_with_cancel(context, queue, source, || false)
}

pub(crate) fn proxy_with_cancel(
    context: &Context,
    queue: &Queue,
    source: &crate::scan::LoadedCapture,
    cancelled: impl Fn() -> bool,
) -> Result<crate::capture::CaptureProxy, Error> {
    use crate::capture::CaptureProxy;
    let size = CaptureProxy::dimensions_for(source.area())?;
    let pixels = read_grid(
        context,
        queue,
        super::camera_source(source)?,
        source.area(),
        size,
        cancelled,
    )?;
    Ok(CaptureProxy::from_samples(source, pixels)?)
}

#[cfg(test)]
#[test]
fn a_wide_reduction_reads_bounded_windows_and_preserves_cell_positions() {
    use crate::evaluation::{self, CachePolicy, Source};

    struct Ramp(Domain);

    impl Source for Ramp {
        fn domain(&self) -> Domain {
            self.0
        }

        fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, evaluation::Error> {
            assert!(region.width < self.0.bounds.unwrap().width);
            Ok((region.y..region.bottom())
                .flat_map(|y| {
                    (region.x..region.right()).map(move |x| [x as f32, y as f32, -0.5, 0.])
                })
                .collect())
        }
    }

    let area = SourceRegion::from([17, 7, 6144, 192]);
    let light = evaluation::source(std::sync::Arc::new(Ramp(Domain {
        bounds: Some(cell_region(area).unwrap()),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    })));
    let (device, queue) = crate::gpu::test_device();
    let context = Context::new(&device, CachePolicy::default()).with_source_texture_limit(0);
    let means = read(&context, &queue, light, area, || false).unwrap();
    assert_eq!(means.len(), 256 * 8);
    for (i, mean) in means.into_iter().enumerate() {
        let expected = DVec3::new(
            28.5 + 24. * (i % 256) as f64,
            18.5 + 24. * (i / 256) as f64,
            -0.5,
        );
        assert!((mean - expected).abs().max_element() < 0.005, "{i}: {mean}");
    }
}

#[cfg(all(test, feature = "dng-sdk"))]
mod tests {
    use super::*;
    use crate::{dng_fixture::Fixture, evaluation::CachePolicy, flat_field::reference};
    use std::sync::Arc;

    fn camera(fixture: &Fixture) -> Value {
        let file = fixture.write();
        let capture = antitone_raw::capture::decode(file.path()).unwrap();
        super::super::develop(crate::capture::FileKey::new(file.path()), Arc::new(capture)).unwrap()
    }

    #[test]
    fn minified_proxy_averages_the_offset_frame_in_signed_camera_light() {
        let file = Fixture {
            side: 1040,
            linear_rgb: true,
            signal: [0, 2048, 8192],
            // The first stored site in the crop is the only one below black.
            marker: Some((9, 9, 0)),
            extra: vec![(50720, 4, 1024_u32.to_le_bytes().repeat(2))],
            ..Default::default()
        }
        .write();
        let source = crate::scan::LoadedCapture::open(file.path()).unwrap();
        let (device, queue) = crate::gpu::test_device();
        let context = Context::new(&device, CachePolicy::default());
        let proxy = proxy(&context, &queue, &source).unwrap();
        assert_eq!(proxy.dimensions(), [512, 512]);
        let pixels = proxy.expand();
        // One black-subtracted code of -64 in the first 2x2 box. These means
        // are exactly representable in half precision, including the over-white blue.
        assert_eq!(
            pixels[0][..3],
            [-1. / 256., 0.375 - 1. / 256., 1.5 - 1. / 256.]
        );
        assert!(pixels[1..].iter().all(|p| p[..3] == [0., 0.5, 2.]));
    }

    #[test]
    fn fractional_boxes_average_original_camera_sites_at_the_selected_offset() {
        let light = camera(&Fixture {
            side: 589,
            linear_rgb: true,
            ramp: true,
            signal: [128, 512, 2048],
            ..Default::default()
        });
        let (device, queue) = crate::gpu::test_device();
        let context = Context::new(&device, CachePolicy::default());
        let area = SourceRegion::from([23, 42, 384, 384]);
        let means = read(&context, &queue, light.clone(), area, || false).unwrap();
        // Each 1.5-site interval takes two thirds of its light from one site.
        // Successive pairs cover disjoint groups of three sites.
        let centroid = |i: usize| {
            (3 * (i / 2)) as f64
                + if i.is_multiple_of(2) {
                    1. / 3.
                } else {
                    5. / 3.
                }
        };
        assert_eq!(means.len(), 256 * 256);
        for (i, mean) in means.into_iter().enumerate() {
            let x = 23. + 6. + centroid(i % 256);
            let y = 42. + 4. + centroid(i / 256);
            let expected = (DVec3::new(128., 512., 2048.) + 4. * x + 2. * y) / 4096.;
            assert!(
                (mean - expected).abs().max_element() < 5e-7,
                "{i}: {mean} vs {expected}"
            );
        }
        let map = reference::estimate_from_light(&context, &queue, light.clone(), area, || false)
            .unwrap();
        let frame = light.domain().finite().unwrap();
        let center = [
            f64::from(frame.x) + f64::from(frame.width) / 2.,
            f64::from(frame.y) + f64::from(frame.height) / 2.,
        ];
        assert!((map.gain(center).unwrap() - DVec3::ONE).abs().max_element() < 1e-6);
        let dim = map.gain([90., 120.]).unwrap();
        let bright = map.gain([370., 380.]).unwrap();
        assert!(dim.min_element() > 1. && bright.max_element() < 1.);
        assert!(dim.x > dim.z && bright.x < bright.z);
        let rect =
            reference::suggest_from_light(&context, &queue, light, glam::DMat3::IDENTITY, || false)
                .unwrap()
                .unwrap();
        assert!(frame.contains_region(cell_region(rect).unwrap()));
    }

    #[cfg(feature = "project")]
    #[test]
    fn metering_uses_ungraded_as_shot_light_and_skips_an_incomparable_reference() {
        use crate::{
            embedded_preview::Preview, exposure_reference::ReferenceExposure,
            photo_acquisition::measure_digital,
        };
        let light = camera(&Fixture {
            linear_rgb: true,
            signal: [512, 1024, 2048],
            ..Default::default()
        });
        let (device, queue) = crate::gpu::test_device();
        let context = Context::new(&device, CachePolicy::default());
        let preview =
            |w, h| Preview::from_srgb(image::RgbImage::from_pixel(w, h, image::Rgb([89; 3])), 0);
        let meter = |gain, preview: &Preview, cancel| {
            let matrix = glam::DMat3::from_diagonal(DVec3::new(2., 1., 0.5)) * gain;
            measure_digital(&context, &queue, light.clone(), matrix, preview, || cancel)
        };
        let reference = preview(96, 92);
        assert!(matches!(meter(1., &reference, true), Err(Error::Cancelled)));
        assert!(matches!(
            meter(1., &preview(90, 30), true),
            Ok(ReferenceExposure::Unavailable(
                crate::exposure_reference::UnavailableReference::IncomparableFraming
            ))
        ));
        let measured = |gain| {
            let ReferenceExposure::Matched(exposure) = meter(gain, &reference, false).unwrap()
            else {
                panic!("valid flat preview should meter")
            };
            exposure.ev
        };
        let expected = crate::exposure_reference::estimate(std::iter::repeat_n(
            (0.25, reference.luminance([89; 3])),
            256,
        ))
        .unwrap()
        .ev;
        assert!((measured(1.) - expected).abs() < 1e-6);
        assert!((measured(2.) - (expected - 1.)).abs() < 1e-6);
    }
}
