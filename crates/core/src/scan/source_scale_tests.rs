use super::*;
use crate::processing::{InputSettings, Pipeline};
use crate::raw::{RawFile, fixture};

#[test]
fn digital_neutral_reference_reaches_ap1_middle_gray_at_zero_user_exposure() {
    // Black=0, white=65535; the declared WB makes all three camera channels
    // 11796 codes, within 0.3 code of 18% white. LibRaw's max-WB scale is 1/4.
    let file = fixture::bayer_dng_with_rgb([2949, 11796, 5898]);
    let scan = DevelopedSource::from_fixture(
        RawFile::open_uncorrected(file.path()).unwrap(),
        Some([4., 1., 2., 1.]),
    )
    .unwrap();
    let pixel = scan.pixel(32, 32).unwrap();
    assert!(
        (pixel - DVec3::splat(0.18)).abs().max_element() < 2e-5,
        "{pixel:?}"
    );
    let pipeline = Pipeline::new(
        InputSettings::Digital {},
        Default::default(),
        scan.camera_to_ap1(),
    )
    .unwrap();
    let ap1 = pipeline.apply(pixel).unwrap().rgb;
    assert!(
        (ap1 - DVec3::splat(0.18)).abs().max_element() < 5e-5,
        "{ap1:?}"
    );
    let proxy = CameraPixels::from_source(&scan).unwrap();
    let proxy = proxy.expand()[(32 + 32 * proxy.dimensions()[0]) as usize];
    for value in &proxy[..3] {
        // Binary16 spacing around 11796 is eight camera codes.
        assert_eq!(*value, 11792.);
    }
}

#[cfg(feature = "dng-sdk")]
#[test]
fn sdk_developed_neutral_reaches_ap1_middle_gray() {
    let file = fixture::bayer_dng_with_rgb([2949, 11796, 5898]);
    let scan = DevelopedSource::open_fixture(file.path(), Some([4., 1., 2., 1.])).unwrap();
    let ap1 =
        crate::processing::InputPipeline::new(InputSettings::Digital {}, scan.camera_to_ap1())
            .unwrap()
            .apply(scan.pixel(32, 32).unwrap())
            .unwrap()
            .rgb;
    assert!(
        (ap1 - DVec3::splat(0.18)).abs().max_element() < 5e-5,
        "{ap1:?}"
    );
}
