use sha2::{Digest, Sha256};
use std::path::Path;

pub fn embed_from(manifest: &str) {
    println!("cargo:rerun-if-changed={manifest}");
    let entries =
        std::fs::read_to_string(manifest).unwrap_or_else(|e| panic!("Cannot read {manifest}: {e}"));
    let directory = Path::new(manifest)
        .parent()
        .expect("inference model manifest directory");

    let mut generator = burn_onnx::ModelGen::new();
    let mut inputs = 0;
    for line in entries.lines() {
        let (expected, path) = line
            .split_once("  ")
            .unwrap_or_else(|| panic!("Invalid entry in {manifest}: {line}"));
        let input = directory.join(path);
        let input = input.to_str().expect("UTF-8 inference model path");
        println!("cargo:rerun-if-changed={input}");
        let bytes = std::fs::read(input).unwrap_or_else(|e| panic!("Cannot read {input}: {e}"));
        assert_eq!(
            format!("{:x}", Sha256::digest(&bytes)),
            expected,
            "{input} checksum"
        );
        // Auxiliary position tables and head weights are embedded directly by their owners.
        if path.ends_with(".onnx") {
            generator.input(input);
            inputs += 1;
        }
    }
    assert!(inputs > 0, "No inference models in {manifest}");
    generator
        .load_strategy(burn_onnx::LoadStrategy::Embedded)
        .out_dir("inference")
        .run_from_script();
}
