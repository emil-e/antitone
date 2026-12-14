#[cfg(feature = "search")]
#[path = "../../native/build_support/inference_models.rs"]
mod inference_models;

fn main() {
    #[cfg(feature = "search")]
    inference_models::embed_from("model/inference.sha256");

    #[cfg(any(feature = "search", feature = "measure"))]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        // Tests and the measure executable link the native RAW bridge too.
        println!("cargo:rerun-if-env-changed=DEP_ANTITONE_CORE_OPENMP_RUNTIME");
        let runtime = std::env::var_os("DEP_ANTITONE_CORE_OPENMP_RUNTIME")
            .expect("core supplies the pinned OpenMP runtime path");
        let directory = std::path::Path::new(&runtime)
            .parent()
            .expect("OpenMP library directory");
        println!("cargo:rustc-link-arg=-Wl,-rpath,{}", directory.display());
        println!("cargo:rustc-link-arg=-mmacosx-version-min=14.0");
    }
}
