#[path = "../../native/build_support/openmp_link.rs"]
mod openmp_link;

fn main() {
    // Cargo passes native metadata only to immediate dependents. Forward the
    // runtime location through core, which the shipping editor already uses.
    if let Some(runtime) = openmp_link::link_raw_runtime() {
        println!("cargo::metadata=OPENMP_RUNTIME={}", runtime.display());
    }
}
