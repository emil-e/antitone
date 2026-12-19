use super::{Demosaicer, Layout, Plan, TRANSFER_BYTES};

const PATTERNS: [[u8; 4]; 4] = [[0, 1, 1, 2], [2, 1, 1, 0], [1, 0, 2, 1], [1, 2, 0, 1]];

fn gpu() -> Demosaicer {
    static DEVICE: std::sync::OnceLock<(wgpu::Device, antitone_gpu::submission::Queue)> =
        std::sync::OnceLock::new();
    let (device, queue) = DEVICE.get_or_init(|| {
        pollster::block_on(async {
            let adapter = antitone_gpu::instance()
                .request_adapter(&Default::default())
                .await
                .unwrap();
            let supported = adapter.limits();
            antitone_gpu::submission::request_device(
                &adapter,
                &wgpu::DeviceDescriptor {
                    required_limits: wgpu::Limits {
                        max_storage_buffer_binding_size: supported.max_storage_buffer_binding_size,
                        max_buffer_size: supported.max_buffer_size,
                        ..Default::default()
                    },
                    ..Default::default()
                },
            )
            .await
            .unwrap()
        })
    });
    Demosaicer::new(device, queue, 4 << 30)
}

fn image(w: u32, h: u32, pattern: [u8; 4], base: [u16; 3]) -> Vec<[u16; 4]> {
    (0..w * h)
        .map(|i| {
            let mut pixel = [55555; 4];
            let channel = pattern[(((i / w) % 2) * 2 + i % w % 2) as usize] as usize;
            pixel[channel] = base[channel];
            pixel
        })
        .collect()
}

#[test]
fn working_admission_counts_readback_and_upload_and_respects_device_limits() {
    let frame = Layout::new(101, 101, PATTERNS[0]).unwrap();
    // The final storage word has only one measured site; readback is still RGBG16.
    assert_eq!(frame.sizes[0], 5101 * 4);
    assert_eq!(frame.image_bytes, 10201 * 8);
    assert_eq!(
        frame.working_bytes,
        frame.sizes.iter().sum::<u64>() + frame.image_bytes + frame.sizes[0] + 64
    );
    let mut limits = wgpu::Limits::default();
    assert!(frame.admit(&limits, frame.working_bytes).is_ok());
    assert!(frame.admit(&limits, frame.working_bytes - 1).is_err());
    limits.max_storage_buffer_binding_size = frame.image_bytes - 1;
    assert!(frame.admit(&limits, u64::MAX).is_err());
    assert!(Layout::new(u32::MAX as usize, u32::MAX as usize, PATTERNS[0]).is_err());

    let full_size = Layout::new(10000, 8000, PATTERNS[0]).unwrap();
    assert!(full_size.sizes[0] > TRANSFER_BYTES);
    let transfer_allowance = full_size.working_bytes - full_size.sizes.iter().sum::<u64>() - 64;
    assert_eq!(transfer_allowance, full_size.image_bytes + TRANSFER_BYTES);
}

#[test]
fn bounds_use_only_measured_sites_including_the_last_odd_column() {
    // GRBG: the last green is also the global minimum. Unmeasured slots
    // contain the fixture's sentinel, which must not enter any channel range.
    let pattern = [1, 0, 2, 1];
    let mut pixels = image(3, 3, pattern, [21, 33, 45]);
    pixels[5][2] = 60;
    pixels[8][1] = 12;
    let layout = Layout::new(3, 3, pattern).unwrap();
    let bounds = layout.parameters(&pixels);
    let expected = [0.5_f32, 12., 0.5, 0.5, 21., 33., 60., 0.5];
    assert_eq!(bounds[8..], expected.map(f32::to_bits));
}

#[test]
fn strips_balance_large_frames_and_shrink_to_device_limits() {
    let (width, height) = (11662, 8746);
    let dimensions = |limits: &wgpu::Limits, allowance| {
        Plan::new(
            width,
            height,
            (width * height) as usize,
            PATTERNS[0],
            limits,
            allowance,
        )
    };
    let mut limits = wgpu::Limits::default();
    let plan = dimensions(&limits, 3 << 30).unwrap();
    // Large hardware allowances should not force a full-frame scratch allocation.
    assert!(plan.layout.working_bytes < 700 << 20);
    assert!(plan.layout.image_bytes > 90 << 20);
    limits.max_storage_buffer_binding_size = 64 << 20;
    let smaller = dimensions(&limits, 3 << 30).unwrap();
    assert!(smaller.layout.image_bytes <= 64 << 20);
    limits.max_storage_buffers_per_shader_stage = 7;
    assert!(dimensions(&limits, 3 << 30).is_err());
    limits = wgpu::Limits::default();
    limits.max_compute_workgroups_per_dimension = 700;
    assert!(
        dimensions(&limits, 3 << 30).is_err(),
        "height cannot fix an unsupported width"
    );
}

#[test]
fn strips_preserve_whole_frame_pixels_across_seams_and_bayer_phases() {
    for (width, height) in [(73, 131), (74, 132)] {
        let mut gpu = gpu();
        for pattern in PATTERNS {
            let mut original = image(width, height, pattern, [0; 3]);
            for (i, p) in original.iter_mut().enumerate() {
                let x = i % width as usize;
                let y = i / width as usize;
                let c = pattern[2 * (y % 2) + x % 2] as usize;
                // Vary the local ranges so a strip-local extrema reduction is visible.
                p[c] = if y < 26 {
                    ((i * 4127) % 65536) as u16
                } else {
                    (1200 + (i * 137) % 1000) as u16
                };
                if (y == 33 || y == 34) && (x == 12 || x == 13) {
                    p[c] = 65535;
                }
            }
            let mut whole = original.clone();
            gpu.working_bytes = 4 << 30;
            gpu.demosaic(&mut whole, width, height, pattern).unwrap();
            let mut striped = original;
            gpu.working_bytes = Layout::new(width as usize, 67, pattern)
                .unwrap()
                .working_bytes;
            gpu.demosaic(&mut striped, width, height, pattern).unwrap();
            for (i, (a, b)) in whole.iter().zip(&striped).enumerate() {
                assert_eq!(a, b, "{pattern:?} width={width}, pixel {i}");
            }
        }
    }
}

#[test]
fn a_late_strip_readback_failure_preserves_the_entire_prepared_image() {
    let gpu = gpu();
    let original = image(75, 151, PATTERNS[0], [837, 537, 133]);
    let mut pixels = original.clone();
    let budget = Layout::new(75, 71, PATTERNS[0]).unwrap().working_bytes;
    let plan = Plan::new(
        75,
        151,
        pixels.len(),
        PATTERNS[0],
        &gpu.device.limits(),
        budget,
    )
    .unwrap();
    let programs = gpu.create_programs().unwrap();
    let workspace = gpu
        .workspace(&programs, &plan.layout, &pixels, TRANSFER_BYTES)
        .unwrap();
    let mut submitted = 0;
    let result = plan.reconstruct(&pixels, |strip| {
        let mut frame = gpu.execute(&programs, &plan.layout, &workspace, strip, TRANSFER_BYTES)?;
        submitted += 1;
        if submitted == 2 {
            frame.readback.unmap();
            frame.mapping = false;
        }
        Ok(frame)
    });
    assert!(result.and_then(|out| out.publish(&mut pixels)).is_err());
    assert_eq!(submitted, 2);
    assert_eq!(pixels, original);
}

#[test]
fn transfer_splits_preserve_full_frame_pixels() {
    let gpu = gpu();
    let programs = gpu.create_programs().unwrap();
    let (width, height) = (37, 23);
    for pattern in PATTERNS {
        let mut input = image(width, height, pattern, [0; 3]);
        for (i, pixel) in input.iter_mut().enumerate() {
            let x = i % width as usize;
            let y = i / width as usize;
            let channel = pattern[(y % 2) * 2 + x % 2] as usize;
            pixel[channel] = ((i * 7481 + y * 13) % 4096) as u16;
        }
        let layout = Layout::new(width as usize, height as usize, pattern).unwrap();
        let mut whole = input.clone();
        let run = |batch, output: &mut [[u16; 4]]| {
            let workspace = gpu.workspace(&programs, &layout, &input, batch).unwrap();
            gpu.execute(&programs, &layout, &workspace, &input, batch)
                .unwrap()
                .copy_rows(0, output)
                .unwrap();
        };
        run(TRANSFER_BYTES, &mut whole);
        let mut split = input.clone();
        run(1024, &mut split);
        assert_ne!(whole, input);
        assert_eq!(split, whole);
        // Split and whole uploads must both preserve every original measured code,
        // even where an odd row crosses a packed word or a staging boundary.
        for (i, pixel) in split.iter().enumerate() {
            let x = i % width as usize;
            let y = i / width as usize;
            let channel = pattern[(y % 2) * 2 + x % 2] as usize;
            assert_eq!(pixel[channel], input[i][channel], "site {x},{y}");
        }
    }
}

#[test]
fn analytic_fields_preserve_measurements_and_zero_light_across_phases_and_borders() {
    let gpu = gpu();
    for (w, h) in [(2, 2), (5, 9), (17, 14), (48, 32), (65, 63)] {
        for pattern in PATTERNS {
            for base in [
                [0; 3],
                [837, 537, 133],
                [65535; 3],
                [837, 537, 0],
                [0, 537, 133],
                [837, 0, 133],
            ] {
                let mut pixels = image(w, h, pattern, base);
                gpu.demosaic(&mut pixels, w, h, pattern).unwrap();
                for (i, pixel) in pixels.iter().enumerate() {
                    let i = i as u32;
                    let known = pattern[(((i / w) % 2) * 2 + i % w % 2) as usize] as usize;
                    assert_eq!(pixel[known], base[known]);
                    for c in 0..3 {
                        assert!(
                            (i32::from(pixel[c]) - i32::from(base[c])).abs() <= 1,
                            "{w}x{h} {pattern:?} {base:?} at {i}: {pixel:?}"
                        );
                        if base[c] == 0 {
                            assert_eq!(pixel[c], 0);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn rejection_leaves_input_unchanged_and_does_not_initialize_programs() {
    let mut gpu = gpu();
    let mut pixels = [[123u16; 4]; 4];
    assert!(gpu.demosaic(&mut pixels, 3, 2, PATTERNS[0]).is_err());
    assert!(gpu.demosaic(&mut pixels, 2, 2, [0, 0, 1, 2]).is_err());
    gpu.working_bytes = 0;
    assert!(gpu.demosaic(&mut pixels, 2, 2, PATTERNS[0]).is_err());
    assert_eq!(pixels, [[123; 4]; 4]);
    assert!(gpu.programs.lock().unwrap().is_none());
}

#[test]
fn adjacent_defects_do_not_spread_into_reconstructed_constant_channels() {
    let gpu = gpu();
    let (w, h) = (96, 96);
    let base = [837, 537, 133];
    for pattern in PATTERNS {
        for (a, b) in [(65535, 65000), (65000, 65535), (0, 1), (1, 0)] {
            let mut pixels = image(w, h, pattern, base);
            pixels[48 * w as usize + 48][pattern[0] as usize] = a;
            pixels[48 * w as usize + 49][pattern[1] as usize] = b;
            let source = pixels.clone();
            gpu.demosaic(&mut pixels, w, h, pattern).unwrap();
            for y in 40..60 {
                for x in 40..60 {
                    let i = y * w as usize + x;
                    let known = pattern[(y % 2) * 2 + x % 2] as usize;
                    assert_eq!(pixels[i][known], source[i][known]);
                    for (c, &expected) in base.iter().enumerate() {
                        if c != known {
                            assert!(
                                (i32::from(pixels[i][c]) - i32::from(expected)).abs() <= 1,
                                "{pattern:?} {a}/{b} {x},{y}: {:?}",
                                pixels[i]
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn failed_readback_after_submission_preserves_input_and_allows_retry() {
    let gpu = gpu();
    let mut image = image(17, 14, PATTERNS[0], [837, 537, 133]);
    let original = image.clone();
    let layout = Layout::new(17, 14, PATTERNS[0]).unwrap();
    let programs = gpu.create_programs().unwrap();
    let workspace = gpu
        .workspace(&programs, &layout, &image, TRANSFER_BYTES)
        .unwrap();
    let mut frame = gpu
        .execute(&programs, &layout, &workspace, &image, TRANSFER_BYTES)
        .unwrap();
    // Force a real mapped-range error only after GPU execution and map completion.
    frame.readback.unmap();
    frame.mapping = false;
    assert!(frame.copy_rows(0, &mut image).is_err());
    assert_eq!(image, original);
    drop(frame);
    gpu.demosaic(&mut image, 17, 14, PATTERNS[0]).unwrap();
    assert_ne!(
        image, original,
        "retry must reconstruct the missing channels"
    );
}

#[test]
fn simultaneous_callers_share_device_and_serialized_workspace_without_state_leakage() {
    let gpu = gpu();
    std::thread::scope(|scope| {
        let handles: Vec<_> = PATTERNS
            .into_iter()
            .enumerate()
            .map(|(phase, pattern)| {
                let gpu = &gpu;
                scope.spawn(move || {
                    let (w, h) = (47 + phase as u32, 35);
                    let mut a = image(w, h, pattern, [900, 500, 50]);
                    for (i, pixel) in a.iter_mut().enumerate() {
                        let known =
                            pattern[((i / w as usize) % 2) * 2 + i % w as usize % 2] as usize;
                        pixel[known] = if i % 17 == 0 {
                            65535
                        } else if i % 23 == 0 {
                            0
                        } else {
                            ((i * 7481 + 137) % 4096) as u16
                        };
                    }
                    let mut b = a.clone();
                    gpu.demosaic(&mut a, w, h, pattern).unwrap();
                    gpu.demosaic(&mut b, w, h, pattern).unwrap();
                    assert_eq!(a, b);
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
    });
}
