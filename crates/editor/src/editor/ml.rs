//! Device selection and typed Burn model adapters for local inference.
use burn::tensor::{Device, Tensor, TensorData, wgpu::WgpuBackend};
use std::sync::OnceLock;

pub(super) mod semantic;
pub(super) mod strand;

fn device() -> &'static Device {
    static DEVICE: OnceLock<Device> = OnceLock::new();
    DEVICE.get_or_init(|| {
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
    })
}

pub(super) fn device_description() -> String {
    let device = device();
    if *device == Device::flex() {
        "Burn Flex".into()
    } else {
        format!("Burn {device:?}")
    }
}

fn input<const N: usize>(data: Vec<f32>, shape: [usize; N], device: &Device) -> Tensor<N> {
    Tensor::from_data(TensorData::new(data, shape), device)
}

fn output<const N: usize>(tensor: Tensor<N>, expected: [usize; N]) -> Result<Vec<f32>, String> {
    if tensor.dims() != expected {
        return Err("Unexpected inference output shape".into());
    }
    let data = tensor.try_into_data().map_err(|error| error.to_string())?;
    let values = data
        .try_into_vec::<f32>()
        .map_err(|error| error.to_string())?;
    if values.iter().any(|value| !value.is_finite()) {
        return Err("Nonfinite inference output".into());
    }
    Ok(values)
}
