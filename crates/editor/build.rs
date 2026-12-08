use std::path::PathBuf;

#[path = "../../native/build_support/inference_models.rs"]
mod inference_models;

#[cfg(windows)]
#[path = "../../native/build_support/openmp_runtime.rs"]
mod openmp_runtime;

fn main() {
    inference_models::embed_from("analysis/");

    // Core provides the pinned path; Cargo does not propagate executable link args.
    let runtime = PathBuf::from(
        std::env::var_os("DEP_ANTITONE_CORE_OPENMP_RUNTIME")
            .expect("core supplies the pinned OpenMP runtime path"),
    );
    println!("cargo:rerun-if-changed={}", runtime.display());
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let directory = runtime.parent().expect("OpenMP library directory");
        println!("cargo:rustc-link-arg=-Wl,-rpath,{}", directory.display());
        println!("cargo:rustc-link-arg=-mmacosx-version-min=14.0");
    }
    #[cfg(windows)]
    {
        openmp_runtime::stage_windows_runtime(&runtime);
        const RESOURCE: &str = "native/antitone.rc";
        const BRANDING: &str = "../../assets/branding";
        println!("cargo:rerun-if-changed={RESOURCE}");
        println!("cargo:rerun-if-changed={BRANDING}/icon.ico");
        embed_resource::compile(RESOURCE, embed_resource::ParamsIncludeDirs([BRANDING]))
            .manifest_required()
            .expect("Could not embed the Windows application resources");
    }
}
