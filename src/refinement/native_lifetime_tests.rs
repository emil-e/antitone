use crate::{
    adjustment_layers::AdjustmentLayerSnapshot,
    photographic::test_inputs::AuthoredPhotograph,
    processing::{InputSettings, RollSettings},
    rendering::OutputTarget,
};
use std::sync::Arc;

#[test]
fn immutable_programs_are_reused_without_retaining_the_native_source() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let file = crate::dng_fixture::Fixture {
        side: 128,
        ..Default::default()
    }
    .write();
    let scan = crate::scan::DevelopedSource::open(file.path(), None).unwrap();
    let lease = Arc::downgrade(&scan);
    let area = scan.area();
    let mut count = 0;
    let mut result = None;
    for exposure in [0., 0.5] {
        let input = AuthoredPhotograph::from(Arc::new(
            AuthoredPhotograph::new(
                &device.limits(),
                InputSettings::Digital,
                RollSettings {
                    exposure,
                    ..Default::default()
                },
                AdjustmentLayerSnapshot::new(vec![]).unwrap(),
                InputSettings::Digital
                    .positive_matrix(scan.camera_to_ap1(), None)
                    .unwrap(),
                area,
            )
            .unwrap(),
        ));
        result = crate::refinement::refine(
            &renderer,
            &device,
            &queue,
            (&scan, None, None),
            input,
            OutputTarget::Srgb,
            (&std::sync::atomic::AtomicU64::new(1), 1),
            crate::refinement::ViewRequest {
                area,
                output: [31, 29],
                frame: None,
            },
        )
        .unwrap();
        let programs = renderer.evaluation.compiled_program_count();
        assert!(programs > 0);
        if exposure == 0. {
            count = programs;
        } else {
            assert_eq!(
                programs, count,
                "changing captured constants reuses shader programs"
            );
        }
    }
    drop(scan);
    assert!(
        lease.upgrade().is_none(),
        "compiled programs and delivered pixels do not retain original leases"
    );
    assert!(result.is_some());
}
