use antitone_dust_detection::strand::{BATCH, CONTEXT_SIDE, LOCAL_SIDE, Predictor};
use std::sync::{Arc, Mutex};

#[cfg_attr(target_os = "macos", path = "strand/libtorch.rs")]
#[cfg_attr(target_os = "windows", path = "strand/onnx.rs")]
mod backend;

#[derive(Clone, Default)]
pub(in crate::editor) struct StrandModels(Arc<Mutex<Option<Arc<backend::Models>>>>);

impl StrandModels {
    pub(in crate::editor) fn load(&self) -> Result<Arc<impl Predictor + use<>>, String> {
        let mut slot = self.0.lock().map_err(|_| "Strand model load interrupted")?;
        if let Some(models) = slot.as_ref() {
            return Ok(models.clone());
        }

        let models = Arc::new(backend::Models::load()?);
        *slot = Some(models.clone());
        Ok(models)
    }
}

pub(in crate::editor) fn check_runtime() -> Result<(), String> {
    let models = StrandModels::default().load()?;
    let local = models.local(vec![0; 3 * LOCAL_SIDE * LOCAL_SIDE], 1)?;
    let detail = models.embed(vec![0.; BATCH * 3 * CONTEXT_SIDE * CONTEXT_SIDE])?;
    let context = models.embed(vec![0.; BATCH * 3 * CONTEXT_SIDE * CONTEXT_SIDE])?;
    models.verify(
        local[..antitone_dust_detection::strand::LOCAL_FEATURES].to_vec(),
        detail,
        context,
        1,
    )?;
    Ok(())
}
