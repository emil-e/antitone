use super::api::{
    evaluation::Context, gpu::submission::Queue, processing::Calibration, raw::Rect,
    scan::CapturedSource,
};
use std::{path::PathBuf, sync::Arc};

pub fn load(context: &Context, queue: &Queue) -> (Arc<CapturedSource>, Calibration) {
    let root = std::env::var_os("ANTITONE_RAW_SAMPLES")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../samples")));
    let dmin = CapturedSource::open(&root.join("DSC04397.ARW")).unwrap();
    let matrix = dmin.info().transforms.unity;
    let model = dmin.camera_model().to_owned();
    let base = super::api::sampling::camera::reference(
        &dmin,
        None,
        Rect {
            x: 4000,
            y: 5644,
            width: 128,
            height: 32,
        },
        context,
        queue,
    )
    .unwrap();
    drop(dmin);
    let train = CapturedSource::open(&root.join("DSC04524.ARW")).unwrap();
    assert_eq!(train.info().transforms.unity, matrix);
    assert_eq!(train.camera_model(), model);
    let calibration = Calibration { dmin: base }.validate().unwrap();
    (train, calibration)
}
