//! Compose the local inference consumers around one lazily initialized device.

use antitone::photo_inference::Predictor;
use antitone_dinov2::Encoder;
use antitone_dust_detection::search::FindDust;
use burn::tensor::{Device, wgpu::WgpuBackend};
use std::sync::LazyLock;

static DEVICE: LazyLock<Device> = LazyLock::new(init_device);
static ENCODER: Encoder = Encoder::new(&DEVICE);
static PHOTO: Predictor = Predictor::new(&ENCODER);

pub(crate) fn find_dust() -> FindDust {
    FindDust::new(&ENCODER)
}

pub(crate) fn photo_predictor() -> &'static Predictor {
    &PHOTO
}

fn init_device() -> Device {
    if std::env::var_os("ANTITONE_INFERENCE_CPU").is_some_and(|value| value == "1") {
        return Device::flex();
    }

    #[cfg(target_os = "macos")]
    let api = WgpuBackend::Metal;
    #[cfg(not(target_os = "macos"))]
    let api = WgpuBackend::Vulkan;

    Device::wgpu_options()
        .graphics_api(api)
        .init()
        .unwrap_or_else(|error| {
            log::warn!("Burn GPU initialization failed: {error}; using CPU inference");
            Device::flex()
        })
}

pub(crate) fn device_description() -> String {
    let device = LazyLock::force(&DEVICE);
    if *device == Device::flex() {
        "Burn Flex".into()
    } else {
        format!("Burn {device:?}")
    }
}
