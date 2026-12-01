use super::{Lut, sample_lut};
use crate::looks::Lut3D;
use glam::DVec3;

fn decode(x: f64) -> f64 {
    if x <= 0.155251141552511 {
        (x - 0.0729055341958355) / 10.5402377416545
    } else {
        (17.52 * x - 9.72).exp2()
    }
}

fn encode(x: f64) -> f64 {
    if x <= 0.0078125 {
        10.5402377416545 * x + 0.0729055341958355
    } else {
        (x.log2() + 9.72) / 17.52
    }
}

#[test]
fn resource_admission_is_allocation_free_and_checks_storage_and_buffer_limits() {
    let look = Lut3D::new(2, [0.; 3], [1.; 3], vec![[0.4; 3]; 8]).unwrap();
    let mut limits = wgpu::Limits {
        max_storage_buffer_binding_size: 128,
        max_buffer_size: 128,
        ..Default::default()
    };
    Lut::require_limits(&limits, &look).unwrap();
    limits.max_storage_buffer_binding_size = 127;
    assert!(Lut::require_limits(&limits, &look).is_err());
    limits.max_storage_buffer_binding_size = 128;
    limits.max_buffer_size = 127;
    assert!(Lut::require_limits(&limits, &look).is_err());
}

#[test]
fn tetrahedral_hinges_cover_all_orders_ties_edges_clipping_and_nonfinite_passthrough() {
    pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let mut nodes = Vec::new();
        // These corner products have tetrahedral interpolants min(r,g), min(g,b),
        // min(b,r). Trilinear interpolation instead returns the interior products.
        for b in 0..2 {
            for g in 0..2 {
                for r in 0..2 {
                    nodes.push([(r * g) as f32, (g * b) as f32, (b * r) as f32]);
                }
            }
        }
        let cpu = Lut3D::new(2, [-0.5; 3], [1.; 3], nodes).unwrap();
        let context = crate::evaluation::Context::new(&device, Default::default());
        let mut input = Vec::new();
        for r in [-0.4, 0.2, 0.9] {
            for g in [-0.3, 0.3, 0.8] {
                for b in [-0.2, 0.4, 0.7] {
                    input.push([decode(r) as f32, decode(g) as f32, decode(b) as f32, 8.]);
                }
            }
        }
        for point in [
            [-0.5; 3],
            [1.; 3],
            [0.25; 3],
            [0.25, 0.25, 0.75],
            [0.25, 0.75, 0.25],
            [0.75, 0.25, 0.25],
            [-0.5, 0.25, 1.],
            [1., -0.5, 0.25],
        ] {
            let point = point.map(|value| decode(value) as f32);
            input.push([point[0], point[1], point[2], 8.]);
        }
        input.extend([
            [-0.06, 0.18, 36_000., 8.],
            [-f32::MAX, f32::MAX, 0.18, 8.],
            [f32::NAN, 0.18, 0.7, 8.],
            [f32::INFINITY, 0.18, 0.7, 8.],
            [f32::NEG_INFINITY, 0.18, 0.7, 8.],
        ]);
        let values = sample_lut(&context, &queue, &cpu, &input);
        for (actual, x) in values.iter().zip(&input) {
            if !x[0].is_finite() {
                assert_eq!(actual.map(f32::to_bits), x.map(f32::to_bits));
                continue;
            }
            let scene = DVec3::new(x[0] as f64, x[1] as f64, x[2] as f64);
            let position =
                (scene.map(encode).clamp(DVec3::splat(-0.5), DVec3::ONE) + DVec3::splat(0.5)) / 1.5;
            let expected = DVec3::new(
                position.x.min(position.y),
                position.y.min(position.z),
                position.z.min(position.x),
            )
            .map(decode);
            assert!((cpu.apply(scene).unwrap() - expected).abs().max_element() < 1e-10);
            for c in 0..3 {
                assert!(
                    (actual[c] as f64 - expected[c]).abs() < 2e-5 + 2e-4 * expected[c].abs(),
                    "{x:?} {actual:?} {expected:?}"
                );
            }
            assert_eq!(actual[3], 8.);
        }
    });
}
