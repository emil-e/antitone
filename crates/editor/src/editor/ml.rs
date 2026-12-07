//! Local model resources and native inference backends.
use std::path::{Path, PathBuf};
#[cfg(not(target_os = "macos"))]
pub(super) mod onnx;
pub(super) mod strand;

pub(super) fn model_path(name: &str) -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("Cannot locate executable")?;
    #[cfg(target_os = "macos")]
    let packaged = dir
        .ends_with("Contents/MacOS")
        .then(|| dir.join("../Resources/Models"));
    #[cfg(not(target_os = "macos"))]
    let packaged = (!onnx::in_cargo_output(dir)).then(|| dir.join("Models"));

    Ok(packaged
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/models"))
        .join(name))
}
#[cfg(target_os = "macos")]
pub(super) fn device() -> tch::Device {
    if tch::utils::has_mps() {
        tch::Device::Mps
    } else {
        tch::Device::Cpu
    }
}
#[cfg(target_os = "macos")]
pub(super) fn load(path: &Path) -> Result<tch::CModule, String> {
    let mut model = tch::CModule::load_on_device(path, device())
        .map_err(|e| format!("Cannot load {}: {e}", path.display()))?;
    model.f_set_eval().map_err(|e| e.to_string())?;
    Ok(model)
}
#[cfg(target_os = "macos")]
pub(super) fn forward(
    model: &tch::CModule,
    inputs: &[tch::Tensor],
    shape: &[i64],
) -> Result<Vec<f32>, String> {
    let output = model.forward_ts(inputs).map_err(|e| e.to_string())?;
    if output.size() != shape || output.kind() != tch::Kind::Float {
        return Err("Unexpected model output layout".into());
    }
    let output = output.to_device(tch::Device::Cpu).contiguous();
    let n = output.numel();
    let mut values = vec![0f32; n];
    output
        .f_copy_data(&mut values, n)
        .map_err(|e| e.to_string())?;
    if !values.iter().all(|v| v.is_finite()) {
        return Err("Nonfinite model output".into());
    }
    Ok(values)
}
