use std::path::PathBuf;

#[cfg(windows)]
#[path = "../../native/build_support/openmp_runtime.rs"]
mod openmp_runtime;

fn main() {
    generate_inference_models();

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
        println!("cargo:rerun-if-changed=../../native/antitone.rc");
        println!("cargo:rerun-if-changed=../../assets/branding/icon.ico");
        // Preserve the resource compiler's repository-relative include layout.
        std::env::set_current_dir("../..").expect("Antitone repository root");
        embed_resource::compile("native/antitone.rc", embed_resource::NONE)
            .manifest_required()
            .expect("Could not embed the Windows application resources");
    }
}

fn generate_inference_models() {
    use sha2::{Digest, Sha256};

    let mut generator = burn_onnx::ModelGen::new();
    for line in include_str!("../../assets/models/inference.sha256").lines() {
        let (expected, path) = line
            .split_once("  ")
            .expect("inference model manifest entry");
        let input = format!("../../assets/{path}");
        println!("cargo:rerun-if-changed={input}");
        let bytes = std::fs::read(&input).unwrap_or_else(|e| panic!("Cannot read {input}: {e}"));
        assert_eq!(
            format!("{:x}", Sha256::digest(&bytes)),
            expected,
            "{input} checksum"
        );
        generator.input(&input);
    }
    generator
        .load_strategy(burn_onnx::LoadStrategy::Embedded)
        .out_dir("inference")
        .run_from_script();
}
