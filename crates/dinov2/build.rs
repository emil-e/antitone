#[path = "../../native/build_support/inference_models.rs"]
mod inference_models;

fn main() {
    inference_models::embed_from("model/inference.sha256");
}
