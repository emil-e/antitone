use std::path::PathBuf;

/// Link test and executable targets against the runtime from the native RAW build.
pub fn link_raw_runtime() -> Option<PathBuf> {
    println!("cargo:rerun-if-env-changed=DEP_ANTITONE_RAW_OPENMP_RUNTIME");
    let runtime = PathBuf::from(std::env::var_os("DEP_ANTITONE_RAW_OPENMP_RUNTIME")?);
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let directory = runtime.parent().expect("OpenMP library directory");
        println!("cargo:rustc-link-arg=-Wl,-rpath,{}", directory.display());
        println!("cargo:rustc-link-arg=-mmacosx-version-min=14.0");
    }
    Some(runtime)
}
