use super::*;
use ort::{session::Session, value::Tensor};
const MODEL: &[u8] = include_bytes!("../../../../../../assets/analysis/segformer-b0.onnx");
pub(super) struct Predictor(Session);
pub(super) fn resource() -> Result<PathBuf, Error> {
    let executable = std::env::current_exe().map_err(runtime_error)?;
    let directory = executable
        .parent()
        .ok_or_else(|| runtime_error("cannot locate the application directory"))?;
    let filename = "onnxruntime.dll";

    let profile = Path::new(env!("OUT_DIR")).ancestors().nth(3);
    let in_cargo_output = profile.is_some_and(|p| {
        directory == p
            || (directory.file_name().is_some_and(|n| n == "deps") && directory.parent() == Some(p))
    });
    let library = if in_cargo_output {
        let version = include_str!("../../../../../../native/onnxruntime/pins.txt")
            .lines()
            .find_map(|line| line.strip_prefix("version="))
            .expect("ONNX Runtime version pin");
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join(format!(".cache/native-deps/onnxruntime-{version}"))
            .join(filename)
    } else {
        directory.join(filename)
    };
    library
        .canonicalize()
        .map_err(|error| runtime_error(format!("{}: {error}", library.display())))
}

impl Predictor {
    pub(super) fn open(library: &Path) -> Result<Self, Error> {
        ort::init_from(library).map_err(runtime_error)?.commit();
        let session = Session::builder()
            .map_err(runtime_error)?
            .with_intra_threads(4)
            .map_err(runtime_error)?
            .with_inter_threads(1)
            .map_err(runtime_error)?
            .commit_from_memory(MODEL)
            .map_err(runtime_error)?;
        Ok(Self(session))
    }

    pub(super) fn predict(&mut self, data: Vec<f32>) -> Result<Vec<f32>, Error> {
        let input = Tensor::from_array(([1, 3, INPUT, INPUT], data)).map_err(runtime_error)?;
        let output = self
            .0
            .run(ort::inputs!["pixels" => input])
            .map_err(runtime_error)?;
        if output.len() != 1 {
            return Err(runtime_error("expected one logits output"));
        }
        let (shape, logits) = output[0]
            .try_extract_tensor::<f32>()
            .map_err(runtime_error)?;
        if shape[..] != [1, CLASSES as i64, OUTPUT as i64, OUTPUT as i64] {
            return Err(runtime_error("unexpected logit raster"));
        }
        Ok(logits.to_vec())
    }
}
