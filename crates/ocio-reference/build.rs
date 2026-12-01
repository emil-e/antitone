#[cfg(feature = "native")]
#[path = "../../native/build_support/cpp_bridge.rs"]
mod cpp_bridge;

fn main() {
    #[cfg(feature = "native")]
    build();
}

#[cfg(feature = "native")]
fn build() {
    use std::{env, fs, path::PathBuf};

    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let root = manifest.parent().unwrap().parent().unwrap();
    let shared_native = root.join("native");
    let prefix = env::var_os("OCIO_PREFIX")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(".cache/deps/ocio-install"))
        .canonicalize()
        .expect("Run scripts/build-ocio.sh before enabling the native OCIO reference");

    println!("cargo:rerun-if-env-changed=OCIO_PREFIX");
    for path in [
        "native/ocio_bridge.cpp",
        "native/ocio_bridge.h",
        "native/rendering_transform.h",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    println!(
        "cargo:rerun-if-changed={}",
        shared_native.join("logging.h").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        prefix.join("include").display()
    );

    cpp_bridge::cpp_bridge()
        .include(shared_native)
        .include(prefix.join("include"))
        .file("native/ocio_bridge.cpp")
        .compile("antitone_ocio_bridge");

    // Cargo adds OUT_DIR link-search paths to the loader environment of tests and
    // tools it runs, including downstream test targets. Link args would not propagate.
    let library_dir = prefix.join("lib");
    let staged = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("ocio");
    fs::create_dir_all(&staged).unwrap();
    for name in ["libOpenColorIO.dylib", "libOpenColorIO.2.6.dylib"] {
        let path = library_dir.join(name);
        println!("cargo:rerun-if-changed={}", path.display());
        fs::copy(path, staged.join(name)).expect("Could not stage OpenColorIO 2.6 dylib");
    }
    println!("cargo:rustc-link-search=native={}", staged.display());
    println!("cargo:rustc-link-lib=OpenColorIO");
}
