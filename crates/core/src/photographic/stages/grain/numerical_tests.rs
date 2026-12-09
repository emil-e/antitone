use super::GrainParameters;
use crate::evaluation::{CachePolicy, CellRegion, Context, Domain, Grid, Region, Tiling};
use crate::photographic::{stages::healing::fixtures::image, test_support::render_context};

fn grain_plate(
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
    model: GrainParameters,
    seed: u64,
    grid: Grid,
    size: [u32; 2],
    pixel: [f32; 4],
) -> Vec<[f32; 4]> {
    let bounds = CellRegion::new([0; 2], size);
    let domain = Domain {
        bounds: Some(bounds),
        grid,
    };
    let source = image(domain, vec![pixel; (size[0] * size[1]) as usize]).unwrap();
    let context = Context::new(device, CachePolicy { generated_bytes: 0 });
    let request = context
        .request(
            model.compose(source, seed),
            Region { bounds, grid },
            Tiling { tile: size },
        )
        .unwrap();
    let mut output = Vec::new();
    context
        .read(
            queue,
            &request,
            || false,
            |block, values| {
                assert_eq!(block, bounds);
                output.extend_from_slice(values);
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(output.len(), bounds.width as usize * bounds.height as usize);
    output
}

#[test]
fn magnification_preserves_grain_at_shared_source_centres_and_coarse_sampling_loses_contrast() {
    let (device, queue, _) = render_context();
    let model = GrainParameters {
        grain_size: 0.3,
        amplitude: 0.2,
        colour: 0.5,
    };
    let pixel = [0.18, -0.5, 2., 7.];
    // Align the first centre at the same non-integer source position on every grid.
    let sample = |pitch: f64, width, seed| {
        let grid = Grid::axis_aligned([1000.5 - pitch / 2.; 2], [pitch; 2]);
        grain_plate(&device, &queue, model, seed, grid, [width, 1], pixel)
    };
    let native = sample(1., 4, 17);
    let zoom = sample(0.25, 13, 17);
    for (i, p) in native.iter().enumerate() {
        assert_eq!(*p, zoom[4 * i], "source centre {i}");
    }
    assert!(
        native.windows(2).any(|p| p[0][1] != p[1][1]),
        "a flat plate must acquire grain"
    );
    assert_ne!(
        native,
        sample(1., 4, 77),
        "the source seed must change the rendered field"
    );
    let coarse = sample(100_000., 1, 17)[0];
    for c in 0..3 {
        assert!((coarse[c] / pixel[c] - 1.).abs() < 1e-4);
    }
    assert_eq!(coarse[3], pixel[3]);
}

#[test]
fn grain_evaluates_small_sources_and_dark_signed_pixels_without_speculative_range_rejection() {
    let (device, queue, _) = render_context();
    let settings = super::GrainPreset::ThirtyFiveMm.settings();
    let parameters = settings.parameters([64; 2]).unwrap().unwrap();
    // Small sources integrate many lattice samples; their actual finite gain is exercised.
    let grid = Grid::axis_aligned([1000.; 2], [1.; 2]);
    for value in [1e-30_f32, 0.18, 2_f32.powi(80)] {
        let result = grain_plate(
            &device,
            &queue,
            parameters.grain(),
            17,
            grid,
            [16; 2],
            [value, -value, 0., 0.],
        );
        for p in &result {
            assert!(p.iter().all(|v| v.is_finite()));
            assert!(p[0] > 0. && p[1] < 0. && p[2] == 0.);
            assert!((p[0] / value).is_finite() && (p[0] / value) > 0.);
        }
        let log: Vec<_> = result
            .iter()
            .map(|p| f64::from(p[1] / -value).ln())
            .collect();
        let mean = log.iter().sum::<f64>() / log.len() as f64;
        let rms = (log.iter().map(|g| (g - mean).powi(2)).sum::<f64>() / log.len() as f64).sqrt();
        let expected = settings.amount * parameters.channel_variance(1.)[1].sqrt();
        // 256 approximately independent samples: 20% allows four RMS standard errors,
        // while rejecting a bypass or normalization that cancels the sampling loss.
        assert!(
            (rms / expected - 1.).abs() < 0.2,
            "small-source grain RMS={rms}, expected={expected}"
        );
    }
}
