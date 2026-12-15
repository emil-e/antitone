#[cfg(feature = "photo-inference")]
#[path = "../../native/build_support/inference_models.rs"]
mod inference_models;

#[path = "../../native/build_support/openmp_link.rs"]
mod openmp_link;

fn main() {
    #[cfg(feature = "photo-inference")]
    inference_models::embed_from("model/photo/inference.sha256");

    // Cargo passes native metadata only to immediate dependents. Forward the
    // runtime location through core, which the shipping editor already uses.
    if let Some(runtime) = openmp_link::link_raw_runtime() {
        println!("cargo::metadata=OPENMP_RUNTIME={}", runtime.display());
    }
}
