use std::{
    fs,
    path::{Path, PathBuf},
};

#[path = "../../native/build_support/cpp_bridge.rs"]
mod cpp_bridge;
#[path = "../../native/build_support/msvc_environment.rs"]
mod msvc_environment;

use cpp_bridge::cpp_bridge;
use msvc_environment::developer_environment;

fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap();
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let root = manifest.parent().unwrap().parent().unwrap();
    let native = manifest.join("native");
    let shared_native = root.join("native");
    let source = root.join("vendor/dng-sdk");
    let prefix = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("cmake");

    println!("cargo:rerun-if-env-changed=CMAKE");
    println!("cargo:rerun-if-changed={}", source.display());
    println!("cargo:rerun-if-changed={}", native.display());
    for header in ["raw-development/highlights.h", "logging.h"] {
        println!(
            "cargo:rerun-if-changed={}",
            shared_native.join(header).display()
        );
    }

    let defines = fs::read_to_string(native.join("defines.txt")).unwrap();
    let compiler = cc::Build::new().cpp(true).get_compiler();
    let c_compiler = cc::Build::new().get_compiler();
    let jobs = std::env::var("NUM_JOBS")
        .ok()
        .and_then(|jobs| jobs.parse::<usize>().ok())
        .unwrap_or(1)
        .min(4);
    let (cmake, environment) = cmake_tools(root);
    let mut configure = std::process::Command::new(&cmake);
    configure.envs(environment.clone());
    configure.arg("-S").arg(&native).arg("-B").arg(&prefix);
    configure.args(["-G", "Ninja", "-DCMAKE_BUILD_TYPE=Release"]);
    configure.arg(format!(
        "-DCMAKE_C_COMPILER={}",
        c_compiler.path().display()
    ));
    configure.arg(format!(
        "-DCMAKE_CXX_COMPILER={}",
        compiler.path().display()
    ));
    if target_os == "windows" {
        configure.arg("-DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreadedDLL");
    } else {
        configure.args([
            "-DCMAKE_OSX_ARCHITECTURES=arm64",
            "-DCMAKE_OSX_DEPLOYMENT_TARGET=14.0",
        ]);
    }
    assert!(
        configure
            .status()
            .expect("CMake could not be started")
            .success()
    );
    assert!(
        std::process::Command::new(&cmake)
            .envs(environment)
            .arg("--build")
            .arg(&prefix)
            .args([
                "--target",
                "antitone_dng_sdk",
                "--parallel",
                &jobs.to_string()
            ])
            .status()
            .expect("Could not build the vendored DNG SDK")
            .success()
    );

    let mut build = cpp_bridge();
    build.include(shared_native);
    if target_os == "macos" {
        build.flag("-mmacosx-version-min=14.0");
    } else if target_os == "windows" {
        build.define("NOMINMAX", None);
    }
    let platform = if target_os == "windows" {
        [
            ("WIN_ENV", Some("1")),
            ("Macintosh", Some("0")),
            ("qMacOS", Some("0")),
            ("qWinOS", Some("1")),
        ]
    } else {
        [
            ("MAC_ENV", Some("1")),
            ("Macintosh", Some("1")),
            ("qMacOS", Some("1")),
            ("qWinOS", Some("0")),
        ]
    };
    for (name, value) in platform {
        build.define(name, value);
    }
    for flag in defines.lines() {
        let (name, value) = flag
            .split_once('=')
            .map_or((flag, None), |(n, v)| (n, Some(v)));
        build.define(name, value);
    }
    for directory in [
        "dng_sdk/source",
        "libjpeg",
        "libjxl/libjxl/lib/include",
        "libjxl/client_projects/include",
        "xmp/toolkit/public/include",
        "xmp/toolkit/third-party/zlib",
    ] {
        build.include(source.join(directory));
    }
    build
        .file(native.join("dng_bridge.cpp"))
        .compile("antitone_dng_bridge");
    println!("cargo:rustc-link-search=native={}", prefix.display());
    println!("cargo:rustc-link-lib=static=antitone_dng_sdk");
    if target_os == "macos" {
        println!("cargo:rustc-link-lib=framework=Carbon");
        println!("cargo:rustc-link-arg=-mmacosx-version-min=14.0");
    } else if target_os == "windows" {
        println!("cargo:rustc-link-lib=ws2_32");
        println!("cargo:rustc-link-lib=ole32");
    }
}

/// CMake and Ninja wherever this checkout keeps them, and the MSVC/SDK environment that a
/// plain PowerShell session lacks. `cc` finds the compiler itself, but CMake's resource step
/// needs the Windows SDK's `rc.exe`, which only the developer prompt normally provides.
fn cmake_tools(root: &Path) -> (PathBuf, Vec<(String, String)>) {
    let local = root.join(".cache/tools");

    let on_path = |name: &str| {
        std::process::Command::new(name)
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .ok()
            .filter(|status| status.success())
            .map(|_| std::path::PathBuf::from(name))
    };
    let program = std::env::var_os("CMAKE")
        .map(std::path::PathBuf::from)
        .or_else(|| on_path("cmake.exe").or_else(|| on_path("cmake")))
        .or_else(|| {
            std::fs::read_dir(local.join("cmake"))
                .ok()
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| entry.path().join("bin/cmake.exe"))
                .find(|path| path.exists())
        })
        .unwrap_or_else(|| {
            panic!(
                "CMake was not found. Install it, set CMAKE, or run scripts/setup-windows.ps1 \
                 to place portable CMake and Ninja in .cache/tools."
            )
        });

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return (program, Vec::new());
    }

    // Ninja must be findable whichever PATH the developer prompt exports.
    let mut environment = developer_environment();
    let mut ninja = Vec::new();
    if on_path("ninja.exe").is_none() {
        ninja.push(local.join("ninja"));
    }
    let base = environment
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("PATH"))
        .map_or_else(
            || std::env::var("PATH").unwrap_or_default(),
            |(_, value)| value.clone(),
        );
    let extra: Vec<String> = ninja
        .into_iter()
        .filter(|directory| directory.exists())
        .map(|directory| directory.display().to_string())
        .collect();
    if !extra.is_empty() {
        environment.retain(|(key, _)| !key.eq_ignore_ascii_case("PATH"));
        environment.push(("PATH".to_owned(), format!("{};{base}", extra.join(";"))));
    }
    (program, environment)
}
