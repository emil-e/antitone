use serde::Deserialize;
use std::sync::LazyLock;

#[derive(Deserialize)]
struct Model {
    mu: Vec<f64>,
    sd: Vec<f64>,
    b: Vec<f64>,
}

static MODEL: LazyLock<Model> = LazyLock::new(|| {
    let model: Model = serde_json::from_str(include_str!("../model/classifier.json"))
        .expect("bundled logistic classifier");
    assert_eq!(model.mu.len(), 42);
    assert_eq!(model.sd.len(), 42);
    assert_eq!(model.b.len(), 43);
    assert!(model.sd.iter().all(|s| *s > 0.));
    model
});

pub(super) fn score(features: &[f32]) -> f64 {
    assert_eq!(features.len(), MODEL.mu.len());
    features
        .iter()
        .enumerate()
        .map(|(i, &v)| ((f64::from(v) - MODEL.mu[i]) / MODEL.sd[i]).clamp(-5., 5.) * MODEL.b[i])
        .sum::<f64>()
        + MODEL.b[features.len()]
}
