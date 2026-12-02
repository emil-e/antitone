use std::{
    fs,
    path::{Path, PathBuf},
};

/// Cargo launches executables from the profile directory and test binaries from `deps`.
pub fn stage_windows_runtime(runtime: &Path) {
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo build output directory"));
    let profile = out
        .ancestors()
        .nth(3)
        .expect("Cargo profile output directory");
    let bytes = fs::read(runtime).expect("Pinned LLVM OpenMP DLL");
    for directory in [profile.to_owned(), profile.join("deps")] {
        fs::create_dir_all(&directory).expect("Cargo executable directory");
        let target = directory.join("libomp.dll");
        if fs::read(&target).ok().as_deref() != Some(bytes.as_slice()) {
            fs::copy(runtime, &target).unwrap_or_else(|error| {
                panic!(
                    "Cannot stage pinned {}: {error}; close any running Antitone first",
                    target.display()
                );
            });
        }
    }
}
