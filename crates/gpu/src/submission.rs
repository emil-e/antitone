//! One submission lane per device, shared by the host and workers.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

type Observer = dyn Fn() + Send + Sync;

/// Keeps a queue diagnostic subscribed. An already-running notification may finish after drop.
#[must_use]
pub struct Observation {
    _observer: Arc<Observer>,
}

/// Request a device with a queue whose submission and surface configuration share one lock.
pub async fn request_device(
    adapter: &wgpu::Adapter,
    descriptor: &wgpu::DeviceDescriptor<'_>,
) -> Result<(wgpu::Device, Queue), wgpu::RequestDeviceError> {
    let (device, queue) = adapter.request_device(descriptor).await?;
    let lane = Lane {
        queue,
        device: device.clone(),
        exclusive: Mutex::new(()),
        pending: Arc::default(),
        observers: OnceLock::new(),
    };
    Ok((
        device,
        Queue {
            lane: Arc::new(lane),
            observed: true,
        },
    ))
}

/// Clones share submission authority. Encoding, uploads and polling remain outside the lock.
/// Device callbacks must not submit or configure: wgpu can invoke them inside either operation.
#[derive(Clone)]
pub struct Queue {
    lane: Arc<Lane>,
    observed: bool,
}

/// Non-owning identity of the device requested with this lane. Native wgpu device
/// IDs alone can coincide across independent instances.
#[derive(Clone)]
pub struct DeviceId(Weak<Lane>);

struct Lane {
    queue: wgpu::Queue,
    device: wgpu::Device,
    exclusive: Mutex<()>,
    pending: Arc<AtomicUsize>,
    observers: OnceLock<Observers>,
}

#[derive(Default)]
struct Observers {
    encoded: Mutex<Option<Weak<Observer>>>,
    submitted: Mutex<Option<Weak<Observer>>>,
}

/// Keeps the host polling through asynchronous readback, including after queue completion.
pub struct PendingWork(Arc<AtomicUsize>);

impl Drop for PendingWork {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

impl Queue {
    pub fn device_id(&self) -> DeviceId {
        DeviceId(Arc::downgrade(&self.lane))
    }

    pub fn owns(&self, device: &DeviceId) -> bool {
        std::ptr::eq(Arc::as_ptr(&self.lane), device.0.as_ptr())
    }

    pub fn submit(
        &self,
        commands: impl IntoIterator<Item = wgpu::CommandBuffer>,
    ) -> wgpu::SubmissionIndex {
        self.observe(|events| &events.encoded);
        let index = self.exclusive(|| self.lane.queue.submit(commands));
        self.observe(|events| &events.submitted);
        index
    }

    /// Attach completion before another submitter can advance the queue fence.
    pub fn submit_with_completion(
        &self,
        commands: impl IntoIterator<Item = wgpu::CommandBuffer>,
        completion: impl FnOnce() + Send + 'static,
    ) -> wgpu::SubmissionIndex {
        self.observe(|events| &events.encoded);
        let index = self.exclusive(|| {
            let pending = self.track();
            let index = self.lane.queue.submit(commands);
            self.lane.queue.on_submitted_work_done(move || {
                completion();
                drop(pending);
            });
            index
        });
        self.observe(|events| &events.submitted);
        index
    }

    /// Borrow the native handle for an upload/encoding library that requires wgpu's queue type.
    /// The callback may write uploads or encode commands. It must not retain this handle or
    /// submit work; submit returned command buffers through this lane instead.
    pub fn with_upload_queue<R>(&self, upload: impl FnOnce(&wgpu::Queue) -> R) -> R {
        upload(&self.lane.queue)
    }

    pub fn write_buffer(&self, buffer: &wgpu::Buffer, offset: u64, data: &[u8]) {
        self.lane.queue.write_buffer(buffer, offset, data);
    }

    pub fn write_texture(
        &self,
        texture: wgpu::TexelCopyTextureInfo<'_>,
        data: &[u8],
        layout: wgpu::TexelCopyBufferLayout,
        size: wgpu::Extent3d,
    ) {
        self.lane.queue.write_texture(texture, data, layout, size);
    }

    pub fn get_timestamp_period(&self) -> f32 {
        self.lane.queue.get_timestamp_period()
    }

    pub fn configure(&self, surface: &wgpu::Surface<'_>, config: &wgpu::SurfaceConfiguration) {
        self.exclusive(|| surface.configure(&self.lane.device, config));
    }

    pub fn present(&self, frame: wgpu::SurfaceTexture) {
        self.lane.queue.present(frame);
    }

    pub fn track(&self) -> PendingWork {
        self.lane.pending.fetch_add(1, Ordering::Relaxed);
        PendingWork(self.lane.pending.clone())
    }

    pub fn pending(&self) -> bool {
        self.lane.pending.load(Ordering::Acquire) != 0
    }

    /// Leave diagnostic work out of observation without bypassing the submission lock.
    pub fn unobserved(&self) -> Self {
        Self {
            lane: self.lane.clone(),
            observed: false,
        }
    }

    /// Observe encoded resources immediately before this lane takes the submission lock.
    pub fn observe_encoded_resources(
        &self,
        observer: impl Fn() + Send + Sync + 'static,
    ) -> Observation {
        self.subscribe(|events| &events.encoded, Arc::new(observer))
    }

    /// Observe submissions after the lane releases its lock, not after GPU completion.
    pub fn observe_submissions(&self, observer: impl Fn() + Send + Sync + 'static) -> Observation {
        self.subscribe(|events| &events.submitted, Arc::new(observer))
    }

    fn subscribe(
        &self,
        phase: impl FnOnce(&Observers) -> &Mutex<Option<Weak<Observer>>>,
        observer: Arc<Observer>,
    ) -> Observation {
        let events = self.lane.observers.get_or_init(Observers::default);
        *phase(events).lock().unwrap() = Some(Arc::downgrade(&observer));
        Observation {
            _observer: observer,
        }
    }

    fn observe(&self, phase: impl FnOnce(&Observers) -> &Mutex<Option<Weak<Observer>>>) {
        if self.observed
            && let Some(events) = self.lane.observers.get()
        {
            let observer = phase(events)
                .lock()
                .unwrap()
                .as_ref()
                .and_then(Weak::upgrade);
            if let Some(observer) = observer {
                observer();
            }
        }
    }

    fn exclusive<R>(&self, operation: impl FnOnce() -> R) -> R {
        let _guard = self.lane.exclusive.lock().unwrap();
        operation()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, time::Duration};

    fn queue() -> (wgpu::Device, Queue) {
        pollster::block_on(async {
            let instance = crate::instance();
            let adapter = instance.request_adapter(&Default::default()).await.unwrap();
            request_device(&adapter, &Default::default()).await.unwrap()
        })
    }

    #[test]
    fn pending_readback_keeps_host_polling_until_callback_or_abandonment() {
        let (_, queue) = queue();
        let clone = queue.clone();
        let pending = queue.track();
        assert!(clone.pending());
        let callback = move || drop(pending);
        assert!(clone.pending());
        callback();
        assert!(!clone.pending());
        let pending = queue.track();
        let abandoned = move || drop(pending);
        drop(abandoned);
        assert!(!queue.pending());
    }

    #[test]
    fn fixture_readback_does_not_reenter_the_workload_observer() {
        let (device, queue) = queue();
        let fixture = queue.unobserved();
        let calls = Arc::new(AtomicUsize::new(0));
        let observed = calls.clone();
        let observer = queue.observe_submissions(move || {
            observed.fetch_add(1, Ordering::Relaxed);
            fixture.submit([device.create_command_encoder(&Default::default()).finish()]);
        });
        queue.submit([]);
        assert_eq!(calls.load(Ordering::Relaxed), 1);

        drop(observer);
        queue.submit([]);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn cloned_queue_waits_for_configuration_lock_before_submitting() {
        let (device, queue) = queue();
        for observed in [false, true] {
            let worker_queue = queue.clone();
            let commands = [device.create_command_encoder(&Default::default()).finish()];
            let (ready, started) = mpsc::channel();
            let (finished, submitted) = mpsc::channel();
            let (completed, completion) = mpsc::channel();
            let worker = queue.exclusive(|| {
                let worker = std::thread::spawn(move || {
                    assert!(worker_queue.lane.exclusive.try_lock().is_err());
                    ready.send(()).unwrap();
                    let index = if observed {
                        worker_queue.submit_with_completion(commands, move || {
                            completed.send(()).unwrap();
                        })
                    } else {
                        worker_queue.submit(commands)
                    };
                    finished.send(index).unwrap();
                });
                started.recv_timeout(Duration::from_secs(5)).unwrap();
                assert!(matches!(
                    submitted.recv_timeout(Duration::from_millis(100)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ));
                worker
            });
            let index = submitted.recv_timeout(Duration::from_secs(5)).unwrap();
            worker.join().unwrap();
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(index),
                    timeout: None,
                })
                .unwrap();
            if observed {
                completion.recv_timeout(Duration::from_secs(5)).unwrap();
            }
            assert!(!queue.pending());
        }
    }
}
