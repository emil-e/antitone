use super::*;
use crate::{CaptureInfo, raw_fixture as fixture, sony_fixture};
use futures_lite::future::{block_on, poll_once};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};

fn request(path: &Path) -> CaptureKey {
    let header = antitone_raw::capture::inspect(path).unwrap();
    CaptureKey::new(path, &CaptureInfo::from(&header))
}

fn sites(source: &LoadedCapture) -> &[u16] {
    let antitone_raw::capture::Samples::Mosaic { sites, .. } = source.raw().samples() else {
        panic!("expected mosaic")
    };
    sites
}

const WAIT: Duration = Duration::from_secs(5);

struct Blocked {
    loader: CaptureLoader,
    starts: mpsc::Receiver<(PathBuf, usize)>,
    release: mpsc::Sender<()>,
}

impl Blocked {
    /// Pause the first decode after scheduler admission, but before reading sensor bytes.
    fn first(count: usize, fail: bool) -> Self {
        let (entered, starts) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let resume = Mutex::new(Some(resume));
        let observe: Observer = Arc::new(move |path, share| {
            let first = resume.lock().unwrap().take();
            entered.send((path.to_owned(), share)).unwrap();
            if let Some(first) = first {
                first.recv_timeout(WAIT).unwrap();
                if fail {
                    return Err(Error::Raw("decoder failure".into()));
                }
            }
            Ok(())
        });
        let loader = CaptureLoader::start(
            count,
            Shared {
                observe: Some(observe),
                ..Default::default()
            },
        );
        Self {
            loader,
            starts,
            release,
        }
    }

    fn start(&self, key: CaptureKey, priority: Priority) -> crate::CaptureFuture<'_> {
        let mut job = self.loader.load_capture(key, priority);
        assert!(block_on(poll_once(&mut job)).is_none());
        job
    }

    fn entered(&self, path: &Path) -> usize {
        let (started, share) = self.starts.recv_timeout(WAIT).unwrap();
        assert_eq!(started, path.canonicalize().unwrap());
        share
    }
}

#[test]
fn foreground_joins_a_running_decode_even_if_the_thumbnail_waiter_left() {
    let file = fixture::bayer_dng();
    let job = request(file.path());
    let blocked = Blocked::first(2, false);
    let background = blocked.start(job.clone(), Priority::Eager);
    blocked.entered(file.path());
    drop(background);
    assert_eq!(blocked.loader.waiter_count(), 0);
    let foreground = blocked.start(job, Priority::Foreground);
    blocked.release.send(()).unwrap();
    let source = block_on(foreground).unwrap();
    assert_eq!(sites(&source)[0], 8000);
    blocked.loader.close_and_wait().unwrap();
    assert!(blocked.starts.try_recv().is_err());
}

#[test]
fn joined_consumers_wake_independently_and_share_a_single_decode() {
    use std::task::{Context, Wake, Waker};
    struct Notify(u8, mpsc::Sender<u8>);
    impl Wake for Notify {
        fn wake(self: Arc<Self>) {
            self.1.send(self.0).unwrap();
        }
    }

    let file = fixture::bayer_dng();
    let key = request(file.path());
    let blocked = Blocked::first(2, false);
    let (wake, wakes) = mpsc::channel();
    let submit = |id| {
        let mut job = blocked.loader.load_capture(key.clone(), Priority::Visible);
        let waker = Waker::from(Arc::new(Notify(id, wake.clone())));
        assert!(
            job.as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending()
        );
        job
    };
    let first = submit(1);
    blocked.entered(file.path());
    let abandoned = submit(2);
    let last = submit(3);
    drop(abandoned);
    assert_eq!(blocked.loader.waiter_count(), 2);
    blocked.release.send(()).unwrap();
    let mut ids = [
        wakes.recv_timeout(WAIT).unwrap(),
        wakes.recv_timeout(WAIT).unwrap(),
    ];
    ids.sort();
    assert_eq!(ids, [1, 3]);
    let first = block_on(first).unwrap();
    assert!(Arc::ptr_eq(&first, &block_on(last).unwrap()));
    assert!(wakes.try_recv().is_err());
}

#[test]
fn selected_eager_source_promotes_the_existing_queued_load_and_cancellation_removes_it() {
    for cancel in [true, false] {
        let a = fixture::bayer_dng();
        let b = fixture::bayer_dng();
        let c = fixture::bayer_dng();
        let cancelled = fixture::bayer_dng();
        let blocked = Blocked::first(1, false);
        let provider =
            Arc::new(crate::PixelCache::new(0)).provider(Arc::new(blocked.loader.clone()));
        let start = |file: &fixture::FixturePath, priority| {
            let mut job = provider.load_capture(request(file.path()), priority);
            assert!(block_on(poll_once(&mut job)).is_none());
            job
        };
        let first = start(&a, Priority::Eager);
        blocked.entered(a.path());
        drop(start(&cancelled, Priority::Foreground));
        let visible = start(&b, Priority::Visible);
        let eager = start(&c, Priority::Eager);
        let foreground = start(&c, Priority::Foreground);
        let foreground = if cancel {
            drop(foreground);
            None
        } else {
            Some(foreground)
        };
        blocked.release.send(()).unwrap();
        block_on(first).unwrap();
        let lease = block_on(eager).unwrap();
        if let Some(selected) = foreground {
            assert!(Arc::ptr_eq(&lease, &block_on(selected).unwrap()));
        }
        block_on(visible).unwrap();
        blocked.loader.close_and_wait().unwrap();
        let order = if cancel { [&b, &c] } else { [&c, &b] };
        for file in order {
            blocked.entered(file.path());
        }
        assert!(blocked.starts.try_recv().is_err());
    }
}

#[test]
fn joined_decode_failure_is_shared_and_the_next_demand_retries() {
    let file = fixture::bayer_dng();
    let key = request(file.path());
    let blocked = Blocked::first(2, true);
    let first = blocked.start(key.clone(), Priority::Eager);
    blocked.entered(file.path());
    let second = blocked.start(key.clone(), Priority::Foreground);
    blocked.release.send(()).unwrap();
    for job in [first, second] {
        assert_eq!(
            block_on(job).err(),
            Some(Error::Raw("decoder failure".into()))
        );
    }
    block_on(blocked.loader.load_capture(key, Priority::Foreground)).unwrap();
    blocked.entered(file.path());
    blocked.loader.close_and_wait().unwrap();
}

#[test]
fn closing_wakes_queued_and_running_waiters_before_native_return() {
    let a = fixture::bayer_dng();
    let b = fixture::bayer_dng();
    let blocked = Blocked::first(1, false);
    let first = blocked.start(request(a.path()), Priority::Foreground);
    blocked.entered(a.path());
    let second = blocked.start(request(b.path()), Priority::Eager);
    blocked.loader.close();
    for job in [first, second] {
        assert!(matches!(block_on(job), Err(Error::Unavailable(_))));
    }
    blocked.release.send(()).unwrap();
    blocked.loader.close_and_wait().unwrap();
    assert!(blocked.starts.try_recv().is_err());
}

#[test]
fn stale_framing_is_rejected_without_relabelling_the_actual_capture() {
    let file = fixture::bayer_dng();
    let valid = request(file.path());
    let mut info = valid.info().clone();
    info.area[2] -= 1;
    let stale = CaptureKey::new(file.path(), &info);
    assert_ne!(valid, stale);
    let loader = CaptureLoader::new();
    assert!(matches!(
        block_on(loader.load_capture(stale, Priority::Foreground)),
        Err(Error::Acquisition(_))
    ));
    assert!(block_on(loader.load_capture(valid, Priority::Foreground)).is_ok());
}

#[test]
fn foreground_uses_the_second_libraw_worker_and_its_share_of_the_thread_budget() {
    let a = sony_fixture::source_with_pixels(|_, _| 1024);
    let b = sony_fixture::source_with_pixels(|_, _| 2048);
    let blocked = Blocked::first(2, false);
    let background = blocked.start(request(a.path()), Priority::Eager);
    assert_eq!(blocked.entered(a.path()), 1);
    let foreground = blocked.start(request(b.path()), Priority::Foreground);
    assert_eq!(blocked.entered(b.path()), 2);
    let second = block_on(foreground).unwrap();
    assert_eq!(sites(&second), [2048; 4096]);
    blocked.release.send(()).unwrap();
    let first = block_on(background).unwrap();
    assert_eq!(sites(&first), [1024; 4096]);
    assert!(first.retained_bytes() >= 8192);
    assert_eq!(first.area(), first.raw().header().developed_area());
    blocked.loader.close_and_wait().unwrap();
}

#[test]
fn queued_background_work_yields_while_foreground_demand_lives() {
    let a = fixture::bayer_dng();
    let b = sony_fixture::source_with_pixels(|_, _| 1024);
    let blocked = Blocked::first(2, false);
    let foreground = blocked.start(request(a.path()), Priority::Foreground);
    blocked.entered(a.path());
    let background = blocked.start(request(b.path()), Priority::Visible);
    {
        let mut state = blocked.loader.owner.0.state.lock().unwrap();
        assert!(matches!(state.tasks[1].stage, Stage::Queued));
        assert!(state.select().is_none());
    }
    blocked.release.send(()).unwrap();
    block_on(foreground).unwrap();
    block_on(background).unwrap();
    blocked.entered(b.path());
}

#[cfg(feature = "dng-sdk")]
#[test]
fn the_serial_sdk_lane_leaves_a_worker_available_for_libraw() {
    let a = fixture::bayer_dng();
    let b = fixture::bayer_dng_with_rgb([6000, 24000, 36000]);
    let sony = sony_fixture::source_with_pixels(|_, _| 1024);
    assert!(Decode::new(a.path()).unwrap().uses_sdk());
    let blocked = Blocked::first(2, false);
    let first = blocked.start(request(a.path()), Priority::Eager);
    blocked.entered(a.path());
    let second = blocked.start(request(b.path()), Priority::Visible);
    let libraw = blocked.start(request(sony.path()), Priority::Eager);
    assert_eq!(blocked.entered(sony.path()), 1);
    assert_eq!(sites(&block_on(libraw).unwrap())[0], 1024);
    blocked.release.send(()).unwrap();
    blocked.entered(b.path());
    assert_eq!(sites(&block_on(first).unwrap())[0], 8000);
    assert_eq!(sites(&block_on(second).unwrap())[0], 6000);
    blocked.loader.close_and_wait().unwrap();
}

/// Measure overlapped pair throughput and per-image contention, and foreground latency while
/// an eager background decode runs. Wall times are printed, never asserted —
/// read the acceptance bars against a release run; private RAW samples are required.
#[test]
#[ignore = "explicit composed native-overlap diagnostic; needs private RAW samples"]
fn composed_native_overlap_throughput_and_foreground_latency() {
    use std::time::{Duration, Instant};
    fn same_capture(a: &LoadedCapture, b: &LoadedCapture) {
        assert_eq!(a.info(), b.info());
        assert_eq!(sites(a), sites(b));
    }
    let root = std::env::var_os("ANTITONE_RAW_SAMPLES")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples")
        });
    let paths: Vec<std::path::PathBuf> = ["DSC04378.ARW", "DSC04397.ARW"]
        .iter()
        .map(|name| root.join(name))
        .collect();
    for path in &paths {
        assert!(
            path.is_file(),
            "missing private RAW sample {}; set ANTITONE_RAW_SAMPLES",
            path.display()
        );
    }
    println!(
        "cpus: {}",
        std::thread::available_parallelism()
            .map(|c| c.get())
            .unwrap_or(0)
    );
    let native_calls = Arc::new(AtomicUsize::new(0));
    let observed = native_calls.clone();
    let scheduler = CaptureLoader::new_observed(move |_, _| {
        observed.fetch_add(1, Ordering::Relaxed);
        Ok(())
    });
    let fresh_schedule = || {
        assert!(scheduler.owner.0.state.lock().unwrap().tasks.is_empty());
        // Oracle leases stay alive; each measured schedule must decode independently.
        scheduler.owner.0.state.lock().unwrap().live.clear();
        native_calls.load(Ordering::Relaxed)
    };
    let name = |i: usize| paths[i].file_name().unwrap().to_string_lossy().into_owned();
    type Lease = std::sync::Arc<crate::LoadedCapture>;
    type Timed = (Duration, Duration, Duration, Lease, Lease);
    let solo: Vec<Vec<(Duration, Lease)>> = paths
        .iter()
        .map(|path| {
            (0..3)
                .map(|rep| {
                    let before = fresh_schedule();
                    let job = request(path);
                    let start = Instant::now();
                    let decoded =
                        block_on(scheduler.load_capture(job, Priority::Foreground)).unwrap();
                    let wall = start.elapsed();
                    assert_eq!(native_calls.load(Ordering::Relaxed) - before, 1);
                    println!(
                        "solo {} rep {} {:?}",
                        path.file_name().unwrap().to_string_lossy(),
                        rep,
                        wall,
                    );
                    (wall, decoded)
                })
                .collect()
        })
        .collect();
    let pairs: Vec<Timed> = (0..3)
        .map(|rep| {
            let before = fresh_schedule();
            let a_job = request(&paths[0]);
            let b_job = request(&paths[1]);
            let start = Instant::now();
            let ((a_wall, a), (b_wall, b)) = std::thread::scope(|scope| {
                let a_scheduler = scheduler.clone();
                let b_scheduler = scheduler.clone();
                let a = scope.spawn(move || {
                    let entered = Instant::now();
                    let decoded =
                        block_on(a_scheduler.load_capture(a_job, Priority::Visible)).unwrap();
                    (entered.elapsed(), decoded)
                });
                let b = scope.spawn(move || {
                    let entered = Instant::now();
                    let decoded =
                        block_on(b_scheduler.load_capture(b_job, Priority::Foreground)).unwrap();
                    (entered.elapsed(), decoded)
                });
                (a.join().unwrap(), b.join().unwrap())
            });
            let pair = start.elapsed();
            assert_eq!(native_calls.load(Ordering::Relaxed) - before, 2);
            println!(
                "yield pair rep {} {} {:?} | {} {:?} | pair {:?}",
                rep,
                name(0),
                a_wall,
                name(1),
                b_wall,
                pair,
            );
            (a_wall, b_wall, pair, a, b)
        })
        .collect();
    // Roll fill: two background demands with no foreground demand in flight. Both
    // owners admit them (no yield rule), so this measures the overlap throughput.
    let rolls: Vec<Timed> = (0..3)
        .map(|rep| {
            let before = fresh_schedule();
            let a_job = request(&paths[0]);
            let b_job = request(&paths[1]);
            let start = Instant::now();
            let ((a_wall, a), (b_wall, b)) = std::thread::scope(|scope| {
                let a_scheduler = scheduler.clone();
                let b_scheduler = scheduler.clone();
                let a = scope.spawn(move || {
                    let entered = Instant::now();
                    let decoded =
                        block_on(a_scheduler.load_capture(a_job, Priority::Eager)).unwrap();
                    (entered.elapsed(), decoded)
                });
                let b = scope.spawn(move || {
                    let entered = Instant::now();
                    let decoded =
                        block_on(b_scheduler.load_capture(b_job, Priority::Eager)).unwrap();
                    (entered.elapsed(), decoded)
                });
                (a.join().unwrap(), b.join().unwrap())
            });
            let roll = start.elapsed();
            assert_eq!(native_calls.load(Ordering::Relaxed) - before, 2);
            println!(
                "roll rep {} {} {:?} | {} {:?} | roll {:?}",
                rep,
                name(0),
                a_wall,
                name(1),
                b_wall,
                roll,
            );
            (a_wall, b_wall, roll, a, b)
        })
        .collect();
    let foreground_under_load: Vec<(Duration, Lease)> = (0..3)
        .map(|rep| {
            let before = fresh_schedule();
            let background_job = request(&paths[1]);
            let background_scheduler = scheduler.clone();
            let background = std::thread::spawn(move || {
                let started = Instant::now();
                let decoded =
                    block_on(background_scheduler.load_capture(background_job, Priority::Eager))
                        .unwrap();
                (started.elapsed(), decoded)
            });
            // The background decode is inside its unpack call when the
            // foreground demand arrives, as behind a live roll fill.
            std::thread::sleep(Duration::from_millis(200));
            let foreground_job = request(&paths[0]);
            let start = Instant::now();
            let decoded =
                block_on(scheduler.load_capture(foreground_job, Priority::Foreground)).unwrap();
            let wall = start.elapsed();
            let (background_wall, _) = background.join().unwrap();
            assert_eq!(native_calls.load(Ordering::Relaxed) - before, 2);
            println!(
                "foreground-under-load rep {} {} {:?} | background total {:?}",
                rep,
                name(0),
                wall,
                background_wall,
            );
            (wall, decoded)
        })
        .collect();
    // The overlapped and loaded schedules must produce the solo decode.
    same_capture(&rolls[0].3, &solo[0][0].1);
    same_capture(&rolls[0].4, &solo[1][0].1);
    same_capture(&pairs[0].3, &solo[0][0].1);
    same_capture(&pairs[0].4, &solo[1][0].1);
    same_capture(&foreground_under_load[0].1, &solo[0][0].1);
    let median = |walls: &[Duration]| {
        let mut sorted = walls.to_vec();
        sorted.sort();
        sorted[sorted.len() / 2]
    };
    let solo_median: Vec<Duration> = solo
        .iter()
        .map(|reps| median(&reps.iter().map(|(wall, _)| *wall).collect::<Vec<_>>()))
        .collect();
    let pair_per_image_median: Vec<Duration> = [0, 1]
        .iter()
        .map(|&i| {
            median(
                &pairs
                    .iter()
                    .map(|pair| if i == 0 { pair.0 } else { pair.1 })
                    .collect::<Vec<_>>(),
            )
        })
        .collect();
    let pair_median = median(&pairs.iter().map(|pair| pair.2).collect::<Vec<_>>());
    let roll_per_image_median: Vec<Duration> = [0, 1]
        .iter()
        .map(|&i| {
            median(
                &rolls
                    .iter()
                    .map(|roll| if i == 0 { roll.0 } else { roll.1 })
                    .collect::<Vec<_>>(),
            )
        })
        .collect();
    let roll_median = median(&rolls.iter().map(|roll| roll.2).collect::<Vec<_>>());
    let foreground_median = median(
        &foreground_under_load
            .iter()
            .map(|(wall, _)| *wall)
            .collect::<Vec<_>>(),
    );
    let contention = |overlapped: Duration, alone: Duration| {
        (overlapped.as_secs_f64() / alone.as_secs_f64() - 1.) * 100.
    };
    println!(
        "summary | solo medians {:?} {:?} | roll per-image {:?} {:?} roll {:?} | yield pair {:?} | foreground-under-load {:?}",
        solo_median[0],
        solo_median[1],
        roll_per_image_median[0],
        roll_per_image_median[1],
        roll_median,
        pair_median,
        foreground_median
    );
    println!(
        "summary | roll per-image contention {:.1}% / {:.1}% | roll throughput {:.2}x sequential | foreground-under-load vs solo {:.1}% | yield pair foreground {:?} vs solo {:?} (background {:?} yields)",
        contention(roll_per_image_median[0], solo_median[0]),
        contention(roll_per_image_median[1], solo_median[1]),
        (solo_median[0] + solo_median[1]).as_secs_f64() / roll_median.as_secs_f64(),
        contention(foreground_median, solo_median[0]),
        pair_per_image_median[1],
        solo_median[1],
        pair_per_image_median[0],
    );
    scheduler.close_and_wait().unwrap();
}
