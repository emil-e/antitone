use super::*;
use crate::geometry::Composition;
use crate::photographic::graph::{request::PhotographRequest, view_source::SourceRequest};
use crate::rendering::OutputTarget;
use std::{sync::mpsc, time::Duration};

#[test]
fn mapped_scope_reductions_coalesce_without_a_painter() {
    let (device, queue) = crate::gpu::test_device();
    let target = OutputTarget::Srgb;
    let image = Arc::new(pollster::block_on(DisplayTexture::new(&device, 4, 2, target)).unwrap());
    let covered = [0.25_f32, 0.1, 0.5, 1.];
    let missing = [0.; 4];
    let pixels = [
        covered, covered, missing, missing, covered, covered, covered, covered,
    ];
    queue.write_texture(
        image.linear.as_image_copy(),
        bytemuck::cast_slice(&pixels),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4 * 16),
            rows_per_image: Some(2),
        },
        image.linear.size(),
    );
    let composition =
        Composition::new([0, 0, 4, 2].into(), Default::default(), Default::default()).unwrap();
    let full = FrameRaster::full(composition).unwrap();
    let view = DisplayFrame::reference(
        image,
        SourceRequest::for_frame(full).unwrap(),
        PhotographRequest::inspection(ProcessingParameters::source()).unwrap(),
        target,
    );
    let visible = FrameRaster {
        output: [2, 2],
        ..full
    };
    let settings = Settings {
        plot: Plot::Rgb,
        target,
        ..Default::default()
    };
    let gpu = pollster::block_on(GpuScopes::new(&device)).unwrap();
    let left = TextureMapping::from([0., 0., 0.5, 1.]);
    let right = TextureMapping::from([0.5, 0., 0.5, 1.]);
    let request = |mapping| {
        ScopeRequest::display_frame(view.clone(), visible, mapping, settings, queue.clone())
    };
    let status = |mapping| gpu.status_mapped_rendered(&view, visible, mapping, settings);
    let (sent, received) = mpsc::channel();
    let wake = move || {
        let _ = sent.send(());
    };
    let submit = |encoder: wgpu::CommandEncoder| {
        let submission = queue.submit([encoder.finish()]);
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(Duration::from_secs(10)),
            })
            .unwrap();
        received
            .try_recv()
            .expect("completion must wake the consumer");
        assert_eq!(received.try_recv(), Err(mpsc::TryRecvError::Empty));
    };

    let mut encoder = device.create_command_encoder(&Default::default());
    let earlier = gpu.prepare(&device, &mut encoder, &request(left), &wake);
    assert!(earlier.poll_again && earlier.group.is_some());
    let latest = gpu.prepare(&device, &mut encoder, &request(right), &wake);
    assert!(latest.poll_again);
    assert_eq!(latest.group, earlier.group, "hold the compatible trace");
    assert_eq!(gpu.reduction_count(), 1, "don't queue a second reduction");
    assert_eq!(status(right), None);
    assert_eq!(received.try_recv(), Err(mpsc::TryRecvError::Empty));
    submit(encoder);
    assert_eq!(status(left), Some(Ok(())));
    assert_eq!(
        status(right),
        None,
        "the held trace is not the current result"
    );
    assert_eq!(
        testing::sample_count(&device, &queue, &gpu, settings.plot),
        4
    );

    let mut encoder = device.create_command_encoder(&Default::default());
    let next = gpu.prepare(&device, &mut encoder, &request(right), &wake);
    assert!(next.group.is_some());
    assert_eq!(gpu.reduction_count(), 2);
    submit(encoder);
    assert_eq!(status(right), Some(Ok(())));
    assert_eq!(
        testing::sample_count(&device, &queue, &gpu, settings.plot),
        2
    );

    let mut encoder = device.create_command_encoder(&Default::default());
    let cached = gpu.prepare(&device, &mut encoder, &request(right), &wake);
    assert_eq!(cached.group, next.group);
    assert!(
        !cached.poll_again,
        "an already completed trace needs no poll"
    );
    assert_eq!(gpu.reduction_count(), 2);
}
