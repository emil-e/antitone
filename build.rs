fn main() {
    // Cargo passes native metadata only to immediate dependents. Forward the
    // runtime location through core, which the shipping editor already uses.
    println!("cargo:rerun-if-env-changed=DEP_ANTITONE_RAW_OPENMP_RUNTIME");
    if let Some(runtime) = std::env::var_os("DEP_ANTITONE_RAW_OPENMP_RUNTIME") {
        let runtime = std::path::PathBuf::from(runtime);
        println!("cargo::metadata=OPENMP_RUNTIME={}", runtime.display());
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
            let directory = runtime.parent().expect("OpenMP library directory");
            println!("cargo:rustc-link-arg=-Wl,-rpath,{}", directory.display());
            println!("cargo:rustc-link-arg=-mmacosx-version-min=14.0");
        }
    }
}
