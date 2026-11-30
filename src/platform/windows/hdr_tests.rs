use super::{SRGB_PATH, sc_rgb_output, select_hdr_preview};
use crate::color::OutputTarget;
use wgpu::{
    DisplayCoarseRange, DisplayHdrInfo, DisplayLuminance, SurfaceCapabilities, SurfaceColorSpaces,
    SurfaceFormatCapabilities, TextureFormat,
};

fn display(hdr: Option<bool>, white: Option<f32>) -> DisplayHdrInfo {
    DisplayHdrInfo {
        coarse: Some(DisplayCoarseRange {
            high_dynamic_range: hdr,
            ..Default::default()
        }),
        luminance: Some(DisplayLuminance {
            sdr_white_nits: white,
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn surface(color_spaces: SurfaceColorSpaces) -> SurfaceCapabilities {
    SurfaceCapabilities {
        format_capabilities: vec![SurfaceFormatCapabilities {
            format: TextureFormat::Rgba16Float,
            color_spaces,
        }],
        ..Default::default()
    }
}

#[test]
fn hdr_preview_needs_both_active_hdr_and_the_scrgb_surface_pair() {
    let sc_rgb = surface(SurfaceColorSpaces::EXTENDED_SRGB_LINEAR);
    let path = select_hdr_preview(&display(Some(true), Some(200.)), &sc_rgb);
    assert_eq!(path, sc_rgb_output(200.));
    for target in [OutputTarget::DisplayP3, OutputTarget::Rec2020_2000] {
        assert_eq!(path.select_target(target), target);
    }
    for hdr in [Some(false), None] {
        assert_eq!(
            select_hdr_preview(&display(hdr, Some(200.)), &sc_rgb),
            SRGB_PATH,
        );
    }
    assert_eq!(
        select_hdr_preview(
            &display(Some(true), Some(200.)),
            &surface(SurfaceColorSpaces::EXTENDED_SRGB),
        ),
        SRGB_PATH,
    );
}

#[test]
fn missing_or_invalid_sdr_reference_white_uses_80_nits() {
    let sc_rgb = surface(SurfaceColorSpaces::EXTENDED_SRGB_LINEAR);
    for white in [None, Some(0.), Some(f32::NAN)] {
        assert_eq!(
            select_hdr_preview(&display(Some(true), white), &sc_rgb),
            sc_rgb_output(80.),
        );
    }
}
