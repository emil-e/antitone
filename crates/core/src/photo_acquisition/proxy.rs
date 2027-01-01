//! Camera samples and photographic recipes for consumers that can reuse a raster.
use super::{PhotoFacts, Photos};
#[cfg(feature = "render")]
use crate::rendering::preview::{GpuCaptureProxies, GpuCaptureProxy, PreviewRenderer};
use crate::{
    Error,
    capture::{
        CaptureKey, CaptureProxies, CaptureProxy, Priority, ProxyLoad, capture_proxies::Lookup,
    },
    image_recipe::ImageRecipe,
    source_recipe::{Inputs, SourceKey},
};
use std::{borrow::Cow, path::Path, sync::Arc};

/// Reduced source light. Physical captures retain their shared binary16 proxy;
/// constructed sources retain signed float32 light without entering the capture cache.
#[derive(Clone)]
pub struct ProxySamples(Raster);

#[derive(Clone)]
enum Raster {
    Capture(Arc<CaptureProxy>),
    Constructed {
        key: SourceKey,
        light: Arc<ComposedLight>,
    },
}

struct ComposedLight {
    size: [u32; 2],
    pixels: Vec<[f32; 4]>,
}

impl ProxySamples {
    pub(crate) fn from_capture(pixels: Arc<CaptureProxy>) -> Self {
        Self(Raster::Capture(pixels))
    }

    pub fn dimensions(&self) -> [u32; 2] {
        match &self.0 {
            Raster::Capture(pixels) => pixels.dimensions(),
            Raster::Constructed { light, .. } => light.size,
        }
    }

    pub fn capture_proxy(&self) -> Option<&Arc<CaptureProxy>> {
        match &self.0 {
            Raster::Capture(pixels) => Some(pixels),
            Raster::Constructed { .. } => None,
        }
    }

    pub fn camera_to_ap1(&self) -> glam::DMat3 {
        match &self.0 {
            Raster::Capture(pixels) => pixels.camera_to_ap1(),
            Raster::Constructed { key, .. } => key.info().transforms.unity,
        }
    }

    pub fn expand(&self) -> Vec<[f32; 4]> {
        self.light().into_owned()
    }

    pub(crate) fn light(&self) -> Cow<'_, [[f32; 4]]> {
        match &self.0 {
            Raster::Capture(pixels) => Cow::Owned(pixels.expand()),
            Raster::Constructed { light, .. } => Cow::Borrowed(&light.pixels),
        }
    }

    #[cfg(feature = "render")]
    pub(crate) fn is_constructed(&self) -> bool {
        matches!(self.0, Raster::Constructed { .. })
    }

    #[cfg(feature = "render")]
    pub(crate) fn matches_key(&self, key: &SourceKey) -> bool {
        match (&self.0, key.inputs()) {
            (Raster::Capture(pixels), Inputs::Capture(capture)) => capture.matches_proxy(pixels),
            (Raster::Constructed { key: known, .. }, Inputs::Rgb(_)) => known == key,
            _ => false,
        }
    }

    #[cfg(feature = "render")]
    pub(crate) fn identity(&self) -> crate::photographic::camera::identity::Identity {
        use crate::photographic::camera::identity::Identity;
        match &self.0 {
            Raster::Capture(pixels) => Identity::proxy(pixels),
            Raster::Constructed { key, .. } => Identity::Source(key.clone()),
        }
    }
}

pub(crate) struct SourceProxyLoad {
    pub pixels: ProxySamples,
    pub capture: Option<Arc<crate::capture::LoadedCapture>>,
    pub lookup: Lookup,
}

/// A shared camera raster still needs this registration's binding and starting exposure.
pub struct ProxyRequest<'a> {
    photos: &'a Photos,
    facts: Arc<PhotoFacts>,
    key: SourceKey,
    priority: Priority,
}

impl Photos {
    pub async fn proxy(
        &self,
        locator: &Path,
        facts: Arc<PhotoFacts>,
        priority: Priority,
    ) -> Result<ProxyRequest<'_>, Error> {
        let key = self.source_key(locator, &facts).await?;
        Ok(ProxyRequest {
            photos: self,
            facts,
            key,
            priority,
        })
    }
}

impl ProxyRequest<'_> {
    pub async fn acquire(
        &self,
        proxies: &CaptureProxies,
        recipe: Option<&mut Arc<ImageRecipe>>,
        context: &crate::evaluation::Context,
        queue: &crate::gpu::submission::Queue,
    ) -> Result<(ProxySamples, Lookup), Error> {
        if let Some(recipe) = &recipe {
            self.check_binding(recipe)?;
        }
        let SourceProxyLoad {
            pixels,
            capture,
            lookup,
        } = acquire_samples(proxies, &self.key, self.priority, context, queue).await?;
        self.finish(recipe, capture, context, queue).await?;
        Ok((pixels, lookup))
    }

    /// Resolve this registration and return the shared upload separately: a retired
    /// GPU ticket need not cancel useful source acquisition or disk publication.
    #[cfg(feature = "render")]
    pub async fn prepare_gpu(
        &self,
        proxies: &GpuCaptureProxies,
        renderer: &PreviewRenderer,
        recipe: Option<&mut Arc<ImageRecipe>>,
    ) -> Result<
        (
            impl Future<Output = Result<Arc<GpuCaptureProxy>, Error>> + use<>,
            Option<Lookup>,
        ),
        Error,
    > {
        if let Some(recipe) = &recipe {
            self.check_binding(recipe)?;
        }
        let load = proxies.acquire(renderer, &self.key, self.priority).await?;
        self.finish(
            recipe,
            load.capture,
            renderer.evaluation(),
            renderer.queue(),
        )
        .await?;
        Ok((load.upload, load.lookup))
    }

    fn check_binding(&self, recipe: &ImageRecipe) -> Result<(), Error> {
        if !recipe.neutral.source.matches_key(&self.key) {
            return Err(Error::Raw(
                "proxy request differs from the photographic recipe".into(),
            ));
        }
        Ok(())
    }

    async fn finish(
        &self,
        recipe: Option<&mut Arc<ImageRecipe>>,
        capture: Option<Arc<crate::scan::LoadedCapture>>,
        context: &crate::evaluation::Context,
        queue: &crate::gpu::submission::Queue,
    ) -> Result<(), Error> {
        let Some(recipe) = recipe else {
            return Ok(());
        };
        if !recipe.neutral.input().is_negative() && recipe.neutral.starting_exposure().is_none() {
            let value = self
                .photos
                .starting_exposure(
                    &self.key,
                    self.facts.clone(),
                    capture,
                    self.priority,
                    context,
                    queue,
                )
                .await?;
            Arc::make_mut(recipe).neutral.supply_reference(Some(&value));
        }
        Ok(())
    }
}

/// Resolve each physical input through the existing shared capture-proxy acquisition.
/// Constructed rasters are disposable; only leaf samples enter the capture disk cache.
pub(crate) async fn acquire_samples(
    proxies: &CaptureProxies,
    key: &SourceKey,
    priority: Priority,
    context: &crate::evaluation::Context,
    queue: &crate::gpu::submission::Queue,
) -> Result<SourceProxyLoad, Error> {
    if let Inputs::Capture(key) = key.inputs() {
        let load = acquire_leaf(proxies, key, priority, context, queue).await?;
        return Ok(SourceProxyLoad {
            pixels: ProxySamples(Raster::Capture(load.pixels)),
            capture: load.capture,
            lookup: load.lookup,
        });
    }
    let samples = key
        .inputs()
        .acquire(|key| async move {
            let load = acquire_leaf(proxies, key, priority, context, queue).await?;
            Ok::<_, Error>((load.pixels, load.lookup))
        })
        .await?;
    let mut lookup = Lookup {
        capture_hit: true,
        disk_hit: true,
        ..Default::default()
    };
    for (_, leaf) in samples.leaves() {
        lookup.capture_hit &= leaf.capture_hit;
        lookup.disk_hit &= leaf.disk_hit;
        lookup.disk_seconds += leaf.disk_seconds;
    }
    Ok(SourceProxyLoad {
        pixels: compose(key, samples.map(|(pixels, _)| pixels.clone())).await?,
        capture: None,
        lookup,
    })
}

async fn acquire_leaf(
    proxies: &CaptureProxies,
    key: &CaptureKey,
    priority: Priority,
    context: &crate::evaluation::Context,
    queue: &crate::gpu::submission::Queue,
) -> Result<ProxyLoad, Error> {
    let load = proxies
        .acquire(key.clone(), priority, sample_proxy(context, queue))
        .await?;
    if !key.matches_proxy(&load.pixels) {
        return Err(Error::Raw("proxy differs from requested capture".into()));
    }
    Ok(load)
}

pub(crate) async fn cached_samples(
    proxies: &CaptureProxies,
    key: &SourceKey,
) -> Result<Option<ProxySamples>, Error> {
    let samples = key
        .inputs()
        .acquire(|key| async move {
            proxies
                .cached(key)
                .await
                .map_err(|err| Some(Error::from(err)))?
                .ok_or(None::<Error>)
        })
        .await;
    match samples {
        Ok(samples) => compose(key, samples).await.map(Some),
        Err(None) => Ok(None),
        Err(Some(error)) => Err(error),
    }
}

async fn compose(
    key: &SourceKey,
    inputs: Inputs<Arc<CaptureProxy>>,
) -> Result<ProxySamples, Error> {
    if let Inputs::Capture(pixels) = inputs {
        return Ok(ProxySamples(Raster::Capture(pixels)));
    }
    let key = key.clone();
    crate::background::run(move |stop| {
        let light = compose_inputs(&inputs, &|| stop.is_cancelled())?;
        Ok(ProxySamples(Raster::Constructed {
            key,
            light: Arc::new(light),
        }))
    })
    .await
    .map_err(|_| Error::Gpu("source proxy composition panicked".into()))?
}

fn compose_inputs(
    inputs: &Inputs<Arc<CaptureProxy>>,
    cancelled: &dyn Fn() -> bool,
) -> Result<ComposedLight, Error> {
    let size = inputs.first().dimensions();
    if inputs.leaves().any(|part| part.dimensions() != size) {
        return Err(Error::Raw("RGB proxy inputs have different grids".into()));
    }
    let pixels = combine_light(inputs, size, cancelled)?;
    Ok(ComposedLight { size, pixels })
}

fn combine_light(
    inputs: &Inputs<Arc<CaptureProxy>>,
    size: [u32; 2],
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<[f32; 4]>, Error> {
    if cancelled() {
        return Err(Error::Cancelled);
    }
    match inputs {
        Inputs::Capture(pixels) => Ok(pixels.expand()),
        Inputs::Rgb(parts) => {
            let mut pixels = vec![[0.; 4]; (size[0] * size[1]) as usize];
            for (channel, part) in parts.iter().enumerate() {
                let samples = combine_light(part, size, cancelled)?;
                for (output, [r, g, b, _]) in pixels.iter_mut().zip(samples) {
                    let sum = r + g + b;
                    if !sum.is_finite()
                        || sum.abs() > crate::photographic::camera::MAX_CONSTRUCTED_LIGHT
                    {
                        return Err(Error::Gpu(
                            "RGB source proxy sum outside the supported range".into(),
                        ));
                    }
                    output[channel] = sum;
                }
            }
            Ok(pixels)
        }
    }
}

pub(crate) fn sample_proxy(
    context: &crate::evaluation::Context,
    queue: &crate::gpu::submission::Queue,
) -> impl FnOnce(
    Arc<crate::scan::LoadedCapture>,
    &dyn Fn() -> bool,
) -> Result<CaptureProxy, crate::capture::Error>
+ use<> {
    let context = context.clone();
    let queue = queue.clone();
    move |source, cancelled| {
        crate::photographic::camera::measurement::proxy_with_cancel(
            &context, &queue, &source, cancelled,
        )
        .map_err(|error| crate::capture::Error::Acquisition(error.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::{CaptureInfo, CaptureLoader, PixelCache};

    fn sample(rgb: [f32; 3]) -> Arc<CaptureProxy> {
        Arc::new(
            CaptureProxy::from_cached(
                [1, 1],
                vec![[rgb[0], rgb[1], rgb[2], 0.]],
                glam::DMat3::IDENTITY,
            )
            .unwrap(),
        )
    }

    fn compose_samples(
        parts: [Arc<CaptureProxy>; 3],
        cancelled: &dyn Fn() -> bool,
    ) -> Result<ComposedLight, Error> {
        compose_inputs(
            &Inputs::Rgb(Box::new(parts.map(Inputs::Capture))),
            cancelled,
        )
    }

    #[test]
    fn recursive_light_preserves_small_channel_sums_in_float32() {
        let leaf = |rgb| Inputs::Capture(sample(rgb));
        let inputs = Inputs::Rgb(Box::new([
            Inputs::Rgb(Box::new([
                leaf([1., 1. / 2048., 0.]),
                leaf([-1., 0., 0.]),
                leaf([0.; 3]),
            ])),
            leaf([0.; 3]),
            leaf([0.; 3]),
        ]));
        let pixels = compose_inputs(&inputs, &|| false).unwrap();
        assert_eq!(pixels.pixels, vec![[1. / 2048., 0., 0., 0.]]);
    }

    #[test]
    fn ordered_rgb_inputs_sum_all_signed_channels_without_clipping() {
        let inputs = Inputs::Rgb(Box::new(
            [
                sample([-2., 1., 0.5]),
                sample([2., 3., 4.]),
                sample([8., -4., 1.]),
            ]
            .map(Inputs::Capture),
        ));
        let pixels = compose_inputs(&inputs, &|| false).unwrap();
        assert_eq!(pixels.pixels, vec![[-0.5, 9., 5., 0.]]);

        let nested = Inputs::Rgb(Box::new([
            Inputs::Capture(sample([1., 0., 0.])),
            inputs,
            Inputs::Capture(sample([-1., -2., -3.])),
        ]));
        let pixels = compose_inputs(&nested, &|| false).unwrap();
        assert_eq!(pixels.pixels, vec![[1., 13.5, -6., 0.]]);
    }

    #[test]
    fn constructed_light_keeps_channel_sums_above_the_physical_proxy_limit() {
        let pixels = compose_samples(
            [sample([100.; 3]), sample([-100.; 3]), sample([256.; 3])],
            &|| false,
        )
        .unwrap();
        assert_eq!(pixels.pixels, vec![[300., -300., 768., 0.]]);
    }

    #[test]
    fn composed_samples_observe_retirement_and_reject_mismatched_grids() {
        assert!(matches!(
            compose_samples([sample([1.; 3]), sample([1.; 3]), sample([1.; 3])], &|| {
                true
            }),
            Err(Error::Cancelled)
        ));
        let wide = Arc::new(
            CaptureProxy::from_cached([2, 1], vec![[1.; 4]; 2], glam::DMat3::IDENTITY).unwrap(),
        );
        assert!(matches!(
            compose_samples([sample([1.; 3]), wide, sample([1.; 3])], &|| false),
            Err(Error::Raw(_))
        ));
    }

    #[test]
    fn recursive_acquisition_keeps_repeated_leaf_samples_live_without_retaining_captures() {
        use crate::capture::{CaptureFuture, CaptureProvider};
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct Counting {
            backend: Arc<dyn CaptureProvider>,
            decodes: AtomicUsize,
        }
        impl CaptureProvider for Counting {
            fn load_capture(&self, key: CaptureKey, priority: Priority) -> CaptureFuture<'_> {
                self.decodes.fetch_add(1, Ordering::Relaxed);
                self.backend.load_capture(key, priority)
            }
        }
        let raw = crate::raw::fixture::bayer_dng();
        let info = CaptureInfo::from(&crate::raw::capture::inspect(raw.path()).unwrap());
        let key = CaptureKey::new(raw.path(), &info);
        let leaf = || Inputs::Capture(key.clone());
        let source = SourceKey::new(Inputs::Rgb(Box::new([
            Inputs::Rgb(Box::new([leaf(), leaf(), leaf()])),
            leaf(),
            leaf(),
        ])))
        .unwrap();
        let loader = CaptureLoader::new();
        let counting = Arc::new(Counting {
            backend: loader.provider(None),
            decodes: AtomicUsize::new(0),
        });
        let cache = Arc::new(PixelCache::new(0));
        let proxies = CaptureProxies::new(counting.clone(), cache.clone(), None);
        let (device, queue) = crate::gpu::test_device();
        let context = crate::evaluation::Context::new(&device, Default::default());
        let result = pollster::block_on(acquire_samples(
            &proxies,
            &source,
            Priority::Visible,
            &context,
            &queue,
        ))
        .unwrap();
        assert_eq!(counting.decodes.load(Ordering::Relaxed), 1);
        assert!(result.capture.is_none());
        assert!(cache.get_proxy(&key).is_none());
        assert!(!result.pixels.expand().is_empty());
        loader.close();
    }

    #[test]
    fn cached_recursive_sources_require_every_leaf_and_reuse_leaf_storage() {
        let loader = CaptureLoader::new();
        let cache = Arc::new(PixelCache::new(0));
        let proxies = CaptureProxies::new(loader.provider(None), cache.clone(), None);
        let info = CaptureInfo::synthetic([0, 0, 1, 1], glam::DMat3::IDENTITY.to_cols_array_2d());
        let keys = ["red.dng", "green.dng", "blue.dng"]
            .map(|path| CaptureKey::new(Path::new(path), &info));
        let pixels = [
            sample([1., 2., 3.]),
            sample([-1., 0., 0.]),
            sample([4., 5., 6.]),
        ];
        for (key, pixels) in keys.iter().zip(&pixels) {
            cache.publish_proxy(key.clone(), pixels.clone()).unwrap();
        }
        let leaf = |i: usize| Inputs::Capture(keys[i].clone());
        let inputs = Inputs::Rgb(Box::new([
            leaf(0),
            Inputs::Rgb(Box::new([leaf(0), leaf(1), leaf(2)])),
            leaf(2),
        ]));
        let source = SourceKey::new(inputs).unwrap();
        let combined = pollster::block_on(cached_samples(&proxies, &source))
            .unwrap()
            .unwrap();
        assert_eq!(combined.expand(), vec![[6., 20., 15., 0.]]);
        assert!(Arc::ptr_eq(&pixels[0], &cache.get_proxy(&keys[0]).unwrap()));
        drop(pixels);
        assert!(cache.get_proxy(&keys[0]).is_none());
        assert!(
            pollster::block_on(cached_samples(&proxies, &source))
                .unwrap()
                .is_none()
        );
        loader.close();
    }
}
