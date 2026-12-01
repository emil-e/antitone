/// Bridges throw C++ exceptions inside their own frames, so unwind cleanup must run there.
///
/// `cc` selects no exception model for C++ targets, and MSVC then skips destructors while
/// unwinding, which leaked a locked `std::mutex` out of an aborted DNG development.
// `cc` is an optional build dependency: only the native bridges need it.
pub fn cpp_bridge() -> cc::Build {
    let mut build = cc::Build::new();
    build.cpp(true).std("c++17");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        build.flag("/EHsc");
    }
    build
}
