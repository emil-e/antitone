//! Explicit output diagnostic recording, combining encoding and evaluation timings.
macro_rules! timed {
    ($stage:ident, $body:expr) => {{
        #[cfg(test)]
        {
            $crate::export_timing::measure($crate::export_timing::Stage::$stage, || $body)
        }
        #[cfg(not(test))]
        {
            $body
        }
    }};
}
pub(crate) use timed;

#[cfg(test)]
pub(crate) mod pixels;

#[cfg(test)]
pub(crate) use recording::*;
#[cfg(test)]
mod recording {
    use std::{
        cell::RefCell,
        time::{Duration, Instant},
    };

    #[derive(Clone, Copy, Debug)]
    #[repr(usize)]
    pub(crate) enum Stage {
        Setup,
        CoveragePlan,
        TileAccess,
        SampleFill,
        WeightedMean,
        FrameAllocation,
        FormatPack,
        FileEncode,
        FileFlush,
        DestinationFinalize,
        SourcePrepare,
        SourceUpload,
        CommandEncode,
        Submit,
        MapArm,
        DeviceWait,
        ReadbackCopy,
        ReadbackUnmap,
        WorkingPack,
        TargetLayout,
    }

    impl Stage {
        const FIRST_DETAIL: usize = Self::SourcePrepare as usize;

        const ALL: [Self; 20] = [
            Self::Setup,
            Self::CoveragePlan,
            Self::TileAccess,
            Self::SampleFill,
            Self::WeightedMean,
            Self::FrameAllocation,
            Self::FormatPack,
            Self::FileEncode,
            Self::FileFlush,
            Self::DestinationFinalize,
            Self::SourcePrepare,
            Self::SourceUpload,
            Self::CommandEncode,
            Self::Submit,
            Self::MapArm,
            Self::DeviceWait,
            Self::ReadbackCopy,
            Self::ReadbackUnmap,
            Self::WorkingPack,
            Self::TargetLayout,
        ];
    }

    #[derive(Default)]
    pub(crate) struct Timings {
        elapsed: [Duration; Stage::ALL.len()],
        calls: [u64; Stage::ALL.len()],
    }

    impl Timings {
        #[cfg(feature = "gpu")]
        fn with_evaluation(
            mut self,
            evaluation: crate::evaluation::diagnostics::Measurements,
        ) -> Self {
            for (phase, timing) in evaluation.phases() {
                use crate::evaluation::diagnostics::Phase;
                let stage = match phase {
                    Phase::Plan => Stage::CoveragePlan,
                    Phase::Compile => Stage::Setup,
                    Phase::SourceRead => Stage::SourcePrepare,
                    Phase::SourceUpload => Stage::SourceUpload,
                    Phase::Submit => Stage::Submit,
                    Phase::DeviceWait => Stage::DeviceWait,
                } as usize;
                self.elapsed[stage] += timing.elapsed;
                self.calls[stage] += timing.calls;
            }
            self
        }

        fn accounted_elapsed(&self) -> Duration {
            self.elapsed[..Stage::FIRST_DETAIL].iter().sum()
        }

        pub(crate) fn report(&self, total: Duration) {
            for stage in Stage::ALL {
                let i = stage as usize;
                println!(
                    "{} phase={stage:?} seconds={:.6} calls={}",
                    if i >= Stage::FIRST_DETAIL {
                        "export_detail"
                    } else {
                        "export_stage"
                    },
                    self.elapsed[i].as_secs_f64(),
                    self.calls[i]
                );
            }
            let sum = self.accounted_elapsed();
            println!(
                "export_stage accounted_seconds={:.6} residual_seconds={:.6} overlap_seconds={:.6} total_seconds={:.6}",
                sum.as_secs_f64(),
                total.saturating_sub(sum).as_secs_f64(),
                sum.saturating_sub(total).as_secs_f64(),
                total.as_secs_f64()
            );
        }
    }

    thread_local! {
        static ACTIVE: RefCell<Option<Timings>> = const { RefCell::new(None) };
    }

    pub(crate) fn measure<T>(stage: Stage, run: impl FnOnce() -> T) -> T {
        if !ACTIVE.with(|active| active.borrow().is_some()) {
            return run();
        }
        let start = Instant::now();
        let result = run();
        let elapsed = start.elapsed();
        ACTIVE.with(|active| {
            let mut active = active.borrow_mut();
            let timings = active.as_mut().unwrap();
            timings.elapsed[stage as usize] += elapsed;
            timings.calls[stage as usize] += 1;
        });
        result
    }

    pub(crate) fn record<T>(run: impl FnOnce() -> T) -> (T, Timings) {
        ACTIVE.with(|active| {
            let mut active = active.borrow_mut();
            assert!(
                active.is_none(),
                "export timing recordings must not overlap on one thread"
            );
            *active = Some(Timings::default());
        });

        struct Reset;

        impl Drop for Reset {
            fn drop(&mut self) {
                ACTIVE.with(|active| {
                    active.borrow_mut().take();
                });
            }
        }
        let _reset = Reset;
        #[cfg(feature = "gpu")]
        let (result, evaluation) = crate::evaluation::diagnostics::record(run);
        #[cfg(not(feature = "gpu"))]
        let result = run();
        let timings = ACTIVE.with(|active| active.borrow_mut().take().unwrap());
        #[cfg(feature = "gpu")]
        let timings = timings.with_evaluation(evaluation);
        (result, timings)
    }

    #[test]
    fn nested_attribution_counts_once_and_keeps_parent_child_times_separate() {
        let mut executions = 0;
        let (result, timings) = record(|| {
            super::timed!(
                TileAccess,
                super::timed!(DeviceWait, {
                    executions += 1;
                    42
                })
            )
        });
        assert_eq!(result, 42);
        assert_eq!(executions, 1);
        assert_eq!(timings.calls[Stage::TileAccess as usize], 1);
        assert_eq!(timings.calls[Stage::DeviceWait as usize], 1);
        assert_eq!(timings.calls.iter().sum::<u64>(), 2);
        assert!(
            timings.elapsed[Stage::TileAccess as usize]
                >= timings.elapsed[Stage::DeviceWait as usize]
        );
    }

    #[test]
    fn accounted_elapsed_excludes_source_prepare_nested_in_file_encode() {
        let mut timings = Timings::default();
        timings.elapsed[Stage::FileEncode as usize] = Duration::from_secs(3);
        timings.elapsed[Stage::DestinationFinalize as usize] = Duration::from_secs(1);
        timings.elapsed[Stage::SourcePrepare as usize] = Duration::from_secs(2);

        assert_eq!(timings.accounted_elapsed(), Duration::from_secs(4));
    }

    #[test]
    fn recording_is_explicit_single_execution_and_resets_after_error_or_panic() {
        let mut calls = 0;
        super::timed!(CoveragePlan, {
            calls += 1;
        });
        assert_eq!(calls, 1);
        let start = Instant::now();
        let (result, timings) = record(|| {
            super::timed!(CoveragePlan, {
                calls += 1;
                Err::<(), _>("stop")
            })
        });
        timings.report(start.elapsed());
        assert_eq!(result, Err("stop"));
        assert_eq!(calls, 2);
        assert_eq!(timings.calls[Stage::CoveragePlan as usize], 1);
        assert_eq!(timings.calls.iter().sum::<u64>(), 1);
        assert!(ACTIVE.with(|a| a.borrow().is_none()));
        assert!(std::panic::catch_unwind(|| record(|| panic!("diagnostic unwind"))).is_err());
        assert!(ACTIVE.with(|a| a.borrow().is_none()));
        let (_, empty) = record(|| ());
        assert_eq!(empty.calls.iter().sum::<u64>(), 0);
    }
}
