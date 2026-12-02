use super::*;

#[test]
fn retiring_one_polled_correction_wait_does_not_cancel_an_independent_waiter() {
    let (device, _) = crate::gpu::test_device();
    let map = Arc::new(
        crate::flat_field::FlatField::from_nodes(
            [0, 0, 16, 16],
            [2, 2],
            vec![glam::DVec3::splat(1.25); 4],
        )
        .unwrap(),
    );
    let settings = FlatFieldSettings::new("reference.dng", map.clone());
    let (started, observed) = futures_channel::oneshot::channel();
    let (release, resume) = futures_channel::oneshot::channel();
    let resources = Resources::prepare(Some(settings), Some(device)).after(async move {
        started.send(()).unwrap();
        resume.await.expect("release correction preparation");
    });

    pollster::block_on(async {
        let mut retired = Box::pin(resources.clone().acquire());
        assert!(
            futures_lite::future::poll_once(&mut retired)
                .await
                .is_none()
        );
        observed.await.unwrap();
        let mut kept = Box::pin(resources.clone().acquire());
        assert!(futures_lite::future::poll_once(&mut kept).await.is_none());
        drop(retired);
        assert!(resources.pending());

        release.send(()).unwrap();
        let completed = kept.await.unwrap().expect("prepared correction");
        assert!(Arc::ptr_eq(completed.gpu.field(), &map));
        assert!(Arc::ptr_eq(&completed, resources.prepared().unwrap()));
    });
}
