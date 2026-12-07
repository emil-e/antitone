use std::path::PathBuf;

#[cfg(windows)]
#[path = "../../native/build_support/openmp_runtime.rs"]
mod openmp_runtime;

fn main() {
    // Core provides the pinned path; Cargo does not propagate executable link args.
    let runtime = PathBuf::from(
        std::env::var_os("DEP_ANTITONE_CORE_OPENMP_RUNTIME")
            .expect("core supplies the pinned OpenMP runtime path"),
    );
    println!("cargo:rerun-if-changed={}", runtime.display());
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let directory = runtime.parent().expect("OpenMP library directory");
        println!("cargo:rustc-link-arg=-Wl,-rpath,{}", directory.display());
        println!("cargo:rerun-if-env-changed=LIBTORCH");
        let torch =
            PathBuf::from(std::env::var_os("LIBTORCH").expect("Cargo sets the LibTorch prefix"));
        println!(
            "cargo:rustc-link-arg=-Wl,-rpath,{}",
            torch.join("lib").display()
        );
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
