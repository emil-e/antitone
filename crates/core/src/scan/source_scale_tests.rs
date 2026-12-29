use super::*;
use crate::{evaluation::Context, photographic::camera, processing::InputSettings, raw::fixture};
use glam::DVec3;

#[test]
fn digital_neutral_reference_reaches_ap1_middle_gray_without_balancing_camera_light() {
    // At nominal white 65535, capture gains [4,1,2] make this 11796 in each
    // channel, within 0.3 code of 18% white. The original and proxy are unbalanced.
    let codes = [2949, 11796, 5898];
    let file = fixture::bayer_dng_with_as_shot(codes, [4, 1, 2]);
    let scan = CapturedSource::open(file.path()).unwrap();
    let (device, queue) = crate::gpu::test_device();
    let context = Context::new(&device, Default::default());
    let pixel = CameraReference::new(&scan, &context, &queue)
        .unwrap()
        .sample([32, 32])
        .unwrap();
    let expected = DVec3::from_array(codes.map(f64::from)) / 65535.;
    assert!((pixel - expected).abs().max_element() < 1e-7, "{pixel:?}");
    let image = ImageSource::new(
        &scan,
        InputSettings::Digital {},
        None,
        None,
        &context,
        &queue,
    )
    .unwrap();
    let ap1 = image.sample([32, 32]).unwrap();
    assert!(
        (ap1 - DVec3::splat(0.18)).abs().max_element() < 5e-5,
        "{ap1:?}"
    );
    let proxy = camera::proxy(&context, &queue, &scan).unwrap();
    let proxy = proxy.expand()[(32 + 32 * proxy.dimensions()[0]) as usize];
    // The green channel rounds to the nearest 1/8192 in binary16.
    let green = 1475. / 8192.;
    assert_eq!(proxy[..3], [green / 4., green, green / 2.]);
}
