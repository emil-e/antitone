use super::*;

fn run(
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
    packer: &Packer,
    values: &[[f32; 4]],
) -> Vec<[u32; 3]> {
    let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(values),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: values.len() as u64 * packer.depth.bytes_per_pixel(),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: output.size(),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    packer
        .encode(device, &mut encoder, &input, &output, values.len() as u32)
        .unwrap();
    encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, output.size());
    let submission = queue.submit([encoder.finish()]);
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    readback.map_async(wgpu::MapMode::Read, .., move |r| tx.send(r).unwrap());
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(std::time::Duration::from_secs(10)),
        })
        .unwrap();
    rx.recv().unwrap().unwrap();
    let data = readback.get_mapped_range(..).unwrap();
    let pixels = match packer.depth {
        Depth::Eight => unpack8(bytemuck::cast_slice(&data))
            .into_iter()
            .map(|rgb| rgb.map(u32::from))
            .collect(),
        Depth::Sixteen => unpack16(bytemuck::cast_slice(&data))
            .into_iter()
            .map(|rgb| rgb.map(u32::from))
            .collect(),
    };
    drop(data);
    readback.unmap();
    pixels
}

// IEC sRGB forward transfer, before rounding to a display code.
fn srgb_reference(linear: f32) -> f64 {
    let linear = f64::from(linear);
    if linear <= 0.0031308 {
        12.92 * linear
    } else {
        1.055 * linear.powf(1. / 2.4) - 0.055
    }
}

#[test]
fn sdr_packing_recovers_code_centres_and_stays_within_one_code_of_srgb() {
    let (device, queue, _) = crate::photographic::test_support::render_context();
    const BLOCK: usize = 16384;
    for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
        for (depth, last) in [(Depth::Eight, 255u32), (Depth::Sixteen, 65535)] {
            let packer = Packer::new(&device, target, depth).unwrap();
            let mut values: Vec<_> = (0..=last)
                .map(|code| {
                    let linear = target.decode(f64::from(code) / f64::from(last)).unwrap() as f32;
                    [linear, linear, linear, 0.]
                })
                .collect();
            for code in 0..last {
                let midpoint = target
                    .decode((f64::from(code) + 0.5) / f64::from(last))
                    .unwrap() as f32;
                values.push([midpoint.next_down(), midpoint, midpoint.next_up(), 0.]);
            }
            values.extend([
                [-0., 0., 1., 0.],
                [f32::from_bits(1), 0.0031308, 0.0031308_f32.next_up(), 0.],
            ]);
            // Stratified linear values and deterministic float-bit samples supplement the boundaries.
            for i in 0..=last {
                let bits = i.wrapping_mul(1664525).wrapping_add(1013904223) % (1_f32.to_bits() + 1);
                values.push([
                    i as f32 / last as f32,
                    f32::from_bits(bits),
                    (last - i) as f32 / last as f32,
                    0.,
                ]);
            }

            let mut worst = 0.0_f64;
            for (part, chunk) in values.chunks(BLOCK).enumerate() {
                let actual = run(&device, &queue, &packer, chunk);
                assert_eq!(actual.len(), chunk.len());
                for (index, (&pixel, &input)) in actual.iter().zip(chunk).enumerate() {
                    let centre = (part * BLOCK + index) as u32;
                    if centre <= last {
                        assert_eq!(
                            pixel, [centre; 3],
                            "{target:?} {depth:?} code centre {centre}"
                        );
                    }
                    for (code, linear) in pixel.into_iter().zip(input) {
                        let difference =
                            (f64::from(code) - f64::from(last) * srgb_reference(linear)).abs();
                        // Near a tie either adjacent integer is acceptable.
                        assert!(
                            difference <= 1.,
                            "{target:?} {depth:?}: {linear:?} → {code}, error {difference} codes"
                        );
                        worst = worst.max(difference);
                    }
                }
            }
            println!(
                "display_quantization target={target:?} depth={depth:?} max_absolute_transfer_error_codes={worst:.6}"
            );
        }
    }
}

#[test]
fn rgb16_pq_uses_an_absolute_scale_at_every_peak() {
    let (device, queue, _) = crate::photographic::test_support::render_context();

    // Full-range ST 2084 RGB16 codes at known luminances, not normalized to the target.
    let anchors = [
        (0., 0),
        (0.001, 4085),
        (0.01, 9827),
        (1., 33297),
        (2.03, 38055),
        (5., 44340),
        (10., 49271),
        (20., 54225),
        (40., 59150),
    ];
    for (target, peak) in OutputTarget::HDR.into_iter().zip([5., 10., 20., 40.]) {
        let packer = Packer::new(&device, target, Depth::Sixteen).unwrap();
        let valid: Vec<_> = anchors
            .into_iter()
            .filter(|(linear, _)| *linear <= peak)
            .collect();
        let samples: Vec<_> = valid
            .iter()
            .map(|&(linear, _)| [linear, linear, linear, 0.])
            .collect();
        for (actual, (_, code)) in run(&device, &queue, &packer, &samples)
            .into_iter()
            .zip(valid)
        {
            assert!(
                actual
                    .into_iter()
                    .all(|channel| channel.abs_diff(code) <= 1),
                "{target:?}: {actual:?} vs {code}"
            );
        }

        // Exercise shadows, the upper end, and rounding boundaries throughout the PQ signal.
        let last = (target.encode(f64::from(peak)).unwrap() * 65535.).floor() as u16;
        let values: Vec<_> = (0..last)
            .map(|code| {
                let midpoint = target.decode((f64::from(code) + 0.5) / 65535.).unwrap() as f32;
                [midpoint.next_down(), midpoint, midpoint.next_up(), 0.]
            })
            .collect();
        let mut worst = 0.0_f64;
        for block in values.chunks(16384) {
            let actual = run(&device, &queue, &packer, block);
            assert_eq!(actual.len(), block.len());
            for (pixel, input) in actual.into_iter().zip(block) {
                for (code, linear) in pixel.into_iter().zip(input) {
                    let expected = target.encode(f64::from(*linear)).unwrap() * 65535.;
                    let error = (f64::from(code) - expected).abs();
                    assert!(
                        error <= 1.,
                        "{target:?}: {linear} → {code}, error {error} codes"
                    );
                    worst = worst.max(error);
                }
            }
        }
        println!(
            "rgb16_quantization target={target:?} max_absolute_transfer_error_codes={worst:.6}"
        );

        let clipped = run(&device, &queue, &packer, &[[peak.next_up(), peak, -1., 0.]]);
        assert_eq!(clipped[0][0], clipped[0][1]);
        assert_eq!(clipped[0][2], 0);
    }
}

#[test]
fn packing_rejects_empty_units_and_undersized_buffers_before_encoding() {
    let (device, _queue, _renderer) = crate::photographic::test_support::render_context();
    let buffer = |size| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        })
    };
    let input = buffer(32);
    let small_input = buffer(16);
    for depth in [Depth::Eight, Depth::Sixteen] {
        let packer = Packer::new(&device, OutputTarget::Srgb, depth).unwrap();
        let output = buffer(2 * depth.bytes_per_pixel());
        let small_output = buffer(depth.bytes_per_pixel());
        for (input, output, count) in [
            (&input, &output, 0),
            (&small_input, &output, 2),
            (&input, &small_output, 2),
        ] {
            let mut encoder = device.create_command_encoder(&Default::default());
            assert!(matches!(
                packer.encode(&device, &mut encoder, input, output, count),
                Err(Error::InvalidParameter(_))
            ));
        }
    }
}

#[test]
fn packing_saturates_excursions_without_discarding_usable_channels() {
    let (device, queue, _) = crate::photographic::test_support::render_context();
    for (depth, last) in [(Depth::Eight, 255), (Depth::Sixteen, 65535)] {
        let packer = Packer::new(&device, OutputTarget::Srgb, depth).unwrap();
        let values = [
            [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.],
            [1_f32.next_up(), -f32::from_bits(1), 0., -1.],
            [0., -2., 2., f32::NAN],
            [-0., 1., 1., 0.],
        ];
        assert_eq!(
            run(&device, &queue, &packer, &values),
            [[0, last, 0], [last, 0, 0], [0, 0, last], [0, last, last]]
        );
    }
}
