use super::*;
use crate::{
    application::test_support::with_application,
    colour_treatments::spektrafilm::{Negative, Paper},
};
use std::time::{Duration, Instant};

#[test]
fn pending_frontier_component_edits_keep_the_last_colour_stock_and_variant() {
    use crate::colour_treatments::frontier::{Selection as FrontierSelection, Variant};
    let (editor, scheduler) = super::tests::editor();
    with_application(editor, |app| {
        let before = app.read(|e| e.document.state.project.clone());
        let portra = Negative::from_id("kodak_portra_400").unwrap();
        let ektar = Negative::from_id("kodak_ektar_100").unwrap();
        let expected = FrontierSelection {
            negative: Some(ektar),
            variant: Variant::Soft,
        };
        app.enter(|e, cx| {
            for (negative, variant) in [
                (None, Variant::Standard),
                (Some(portra), Variant::Standard),
                (Some(portra), Variant::Soft),
                (Some(ektar), Variant::Soft),
            ] {
                let choice =
                    ReproductionSelection::Frontier(FrontierSelection { negative, variant });
                e.select_treatment(Source::Reproduction(choice), cx);
                assert_eq!(e.pending_reproduction(), Some(choice));
            }
            assert!(!e.dialogs.is_open());
            assert_eq!(
                e.pending_reproduction(),
                Some(ReproductionSelection::Frontier(expected))
            );
            assert!(e.document.project.rendering.reproduction.is_none());
        });
        app.run_until(Duration::from_secs(90), |e| {
            e.document.reproduction.pending.is_none()
        });
        app.read(|e| {
            assert_eq!(
                e.document.project.resolved_reproduction(),
                Some(ReproductionSelection::Frontier(expected))
            );
            assert_eq!(
                e.document.project.input.film_baseline(),
                before.input.film_baseline()
            );
            assert_eq!(e.document.project.sources, before.sources);
            assert_eq!(e.document.project.rendering.lut, before.rendering.lut);
            assert!(!e.dialogs.is_open());
        });
    });
    scheduler.close();
}

#[test]
fn on_demand_native_bakes_cache_without_the_gpu_inverse_or_upstream_runtime() {
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let limits = adapter.limits();
        let directory = tempfile::tempdir().unwrap();
        let cache = Cache::at(directory.path().into());
        let cancel = AtomicBool::new(false);
        for negative in [None, Negative::from_id("kodak_ektar_100")] {
            let selection = Selection {
                negative,
                paper: Paper::default(),
            };
            let start = Instant::now();
            let first = prepare_asset(
                Source::Reproduction(selection.into()),
                &cancel,
                &limits,
                Some(&cache),
            )
            .unwrap()
            .unwrap();
            let cold = start.elapsed();
            let start = Instant::now();
            let second = prepare_asset(
                Source::Reproduction(selection.into()),
                &cancel,
                &limits,
                Some(&cache),
            )
            .unwrap()
            .unwrap();
            let warm = start.elapsed();
            assert_eq!(first, second);
            assert_eq!(first.lut().size(), DEFAULT_GRID);
            assert_eq!(first.name(), &selection.name());
            println!(
                "{} {}³ coldgenerate/cache {cold:?}, warmload {warm:?}",
                selection.name(),
                DEFAULT_GRID
            );
        }
        cancel.store(true, Ordering::Relaxed);
        assert!(
            prepare_asset(
                Source::Reproduction(
                    Selection {
                        negative: None,
                        paper: Paper::default()
                    }
                    .into()
                ),
                &cancel,
                &limits,
                Some(&cache)
            )
            .unwrap()
            .is_none()
        );
    });
}
