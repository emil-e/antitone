use super::*;
use crate::{
    application::test_support::with_application,
    evaluation::{ImageValue, RetainedKey},
};
use std::{sync::Arc, time::Duration};

#[test]
fn pressure_scales_both_optional_retention_budgets() {
    let limits = CacheLimits {
        cpu_bytes: 37 << 20,
        gpu_bytes: 1 << 20,
    };
    for (pressure, expected) in [
        (Pressure::Normal, (37 << 20, 1 << 20)),
        (Pressure::Warning, (37 << 19, 1 << 19)),
        (Pressure::Critical, (0, 0)),
    ] {
        let budgets = CacheBudgets::new(limits, pressure);
        assert_eq!((budgets.sources, budgets.images), expected);
    }
}

#[test]
fn pressure_delivery_survives_fullscreen_document_replacement_without_a_paint() {
    let mut editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    let ready = editor.document.view().loaded().unwrap();
    let key = ready.key.clone();
    let limits = CacheLimits {
        cpu_bytes: 37 << 20,
        gpu_bytes: 1 << 20,
    };
    editor.set_cache_limits(limits);
    let renderer = editor.display.renderer.clone().unwrap();
    let device = renderer.evaluation().device().clone();
    let store = renderer.evaluation().materializations();
    let produce = |id, buffer_bytes| {
        let device = device.clone();
        pollster::block_on(store.obtain(
            RetainedKey::new(("pressure fixture", id)),
            Arc::new(buffer_bytes),
            buffer_bytes,
            move || async move {
                Ok(ImageValue::new(device.create_buffer(
                    &wgpu::BufferDescriptor {
                        label: None,
                        size: buffer_bytes,
                        usage: wgpu::BufferUsages::STORAGE,
                        mapped_at_creation: false,
                    },
                )))
            },
        ))
        .unwrap()
    };
    let oversized = produce(0, 768 << 10);
    let oversized_weak = Arc::downgrade(&oversized.image);
    drop(oversized);
    assert!(oversized_weak.upgrade().is_some());

    let live = produce(1, 64);
    let optional = produce(2, 64);
    let optional_weak = Arc::downgrade(&optional.image);
    drop(optional);
    assert!(optional_weak.upgrade().is_some());
    let live_weak = Arc::downgrade(&live.image);
    let (send, receive) = futures_channel::mpsc::unbounded();
    let context = egui::Context::default();
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor.memory_watch = cx.spawn(move |cx| pressure_changes(receive, cx));
            let id = editor.document.view().id().unwrap();
            let composition = editor
                .source_composition(
                    editor.document.accepted().project.source(id).unwrap(),
                    editor.document.source_area(id).unwrap(),
                )
                .unwrap();
            let layout = editor.document.view().viewport_mut().layout_composition(
                egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600., 400.)),
                composition,
                1.,
            );
            editor
                .document
                .presentation
                .canvas_frame
                .borrow_mut()
                .layout = Some((layout, 1.));
            editor.toggle_fullscreen(&context);
            assert!(editor.fullscreen_requested());
            let previous_cache = editor.document.cache.clone();
            let replacement = editor.document.capture();
            editor.install_project(replacement);
            assert!(!Arc::ptr_eq(&previous_cache, &editor.document.cache));
            assert!(editor.fullscreen_requested());
            assert!(editor.memory_watch.is_some());
            editor
                .document
                .cache
                .publish_source(key.clone(), ready.developed.clone())
                .unwrap();
            assert!(editor.document.cache.charges().retained > 0);
        });
        app.pump();
        let project = app.read(|editor| editor.document.accepted().project.clone());
        send.unbounded_send(Pressure::Warning).unwrap();
        app.run_until(Duration::from_secs(2), |editor| {
            editor.memory_pressure == Pressure::Warning
        });
        app.read(|editor| {
            let retained = editor.document.cache.charges().retained;
            assert!(retained > 0);
            let remaining = limits.cpu_bytes / 2 - retained;
            assert!(editor.document.cache.can_retain(remaining));
            assert!(!editor.document.cache.can_retain(remaining + 1));
            assert_eq!(editor.cache_limits(), limits);
            assert_eq!(editor.document.accepted().project, project);
            assert!(editor.fullscreen_requested());
            assert!(
                editor.displayed_frame().is_none(),
                "the replacement was never painted"
            );
        });
        assert_eq!(
            renderer.evaluation().cache_policy().generated_bytes,
            limits.gpu_bytes / 2
        );
        assert!(oversized_weak.upgrade().is_none());
        assert!(optional_weak.upgrade().is_some());

        send.unbounded_send(Pressure::Normal).unwrap();
        app.run_until(Duration::from_secs(2), |editor| {
            editor.memory_pressure == Pressure::Normal
        });
        app.read(|editor| {
            assert!(editor.document.cache.get(&key).is_some());
            assert!(editor.document.cache.charges().retained > 0);
            assert_eq!(editor.cache_limits(), limits);
        });
        assert_eq!(
            renderer.evaluation().cache_policy().generated_bytes,
            limits.gpu_bytes
        );
        let restored = produce(0, 768 << 10);
        let restored_weak = Arc::downgrade(&restored.image);
        drop(restored);
        let retained = store
            .find::<u64>(&RetainedKey::new(("pressure fixture", 0)), |bytes| {
                *bytes == 768 << 10
            })
            .expect("Normal pressure allows the larger allocation to be retained again");
        let retained = pollster::block_on(retained).unwrap();
        assert!(Arc::ptr_eq(
            &retained.image,
            &restored_weak.upgrade().unwrap()
        ));
        drop(retained);

        send.unbounded_send(Pressure::Critical).unwrap();
        app.run_until(Duration::from_secs(2), |editor| {
            editor.memory_pressure == Pressure::Critical
        });
        app.read(|editor| {
            assert_eq!(editor.document.cache.charges().retained, 0);
            assert!(!editor.document.cache.can_retain(1));
            assert!(
                editor.document.cache.get(&key).is_some(),
                "active source inputs remain available at zero retention"
            );
            assert_eq!(editor.cache_limits(), limits);
            assert_eq!(editor.document.accepted().project, project);
            assert!(editor.fullscreen_requested());
        });
        assert_eq!(renderer.evaluation().cache_policy().generated_bytes, 0);
        assert_eq!(renderer.evaluation().retained_bytes(), 0);
        assert!(optional_weak.upgrade().is_none());
        assert!(restored_weak.upgrade().is_none());
        assert_eq!(live.as_buffer().unwrap().size(), 64);
        assert!(live_weak.upgrade().is_some());
        app.close_execution();
        assert!(
            send.unbounded_send(Pressure::Normal).is_err(),
            "retiring the application drops its pressure receiver"
        );
    });
}
