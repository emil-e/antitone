use sha2::{Digest, Sha256};

pub fn embed_from(asset_group: &str) {
    println!("cargo:rerun-if-changed=../../assets/models/inference.sha256");

    let mut generator = burn_onnx::ModelGen::new();
    let mut inputs = 0;
    for line in include_str!("../../assets/models/inference.sha256").lines() {
        let (expected, path) = line
            .split_once("  ")
            .expect("inference model manifest entry");
        if !path.starts_with(asset_group) {
            continue;
        }

        let input = format!("../../assets/{path}");
        println!("cargo:rerun-if-changed={input}");
        let bytes = std::fs::read(&input).unwrap_or_else(|e| panic!("Cannot read {input}: {e}"));
        assert_eq!(
            format!("{:x}", Sha256::digest(&bytes)),
            expected,
            "{input} checksum"
        );
        generator.input(&input);
        inputs += 1;
    }
    assert!(inputs > 0, "No inference models in {asset_group}");
    generator
        .load_strategy(burn_onnx::LoadStrategy::Embedded)
        .out_dir("inference")
        .run_from_script();
}
