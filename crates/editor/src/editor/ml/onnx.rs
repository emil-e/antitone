use ort::session::{Session, builder::SessionBuilder};
use std::path::{Path, PathBuf};

pub(super) fn in_cargo_output(directory: &Path) -> bool {
    Path::new(env!("OUT_DIR"))
        .ancestors()
        .nth(3)
        .is_some_and(|profile| {
            directory == profile
                || (directory.file_name().is_some_and(|n| n == "deps")
                    && directory.parent() == Some(profile))
        })
}

pub(in crate::editor) fn resource() -> Result<PathBuf, String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let directory = executable
        .parent()
        .ok_or("Cannot locate the application directory")?;
    let library = if in_cargo_output(directory) {
        let version = include_str!("../../../../../native/onnxruntime/pins.txt")
            .lines()
            .find_map(|line| line.strip_prefix("version="))
            .expect("ONNX Runtime version pin");
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
            "../../.cache/native-deps/onnxruntime-{version}/onnxruntime.dll"
        ))
    } else {
        directory.join("onnxruntime.dll")
    };
    library
        .canonicalize()
        .map_err(|error| format!("{}: {error}", library.display()))
}

pub(in crate::editor) fn session(library: &Path) -> Result<SessionBuilder, String> {
    ort::init_from(library)
        .map_err(|error| error.to_string())?
        .commit();
    Session::builder()
        .and_then(|builder| builder.with_intra_threads(4).map_err(Into::into))
        .and_then(|builder| builder.with_inter_threads(1).map_err(Into::into))
        .map_err(|error| error.to_string())
}
