//! An inspected source and a lease on all the physical captures it needs.
use super::{Inputs, Source, SourceRecipe};
use crate::{
    Error,
    capture::{
        CaptureInfo, CaptureKey, CaptureProvider, FileKey, LoadedCapture, Priority,
        camera_basis::CameraTransforms,
    },
};
use std::{path::Path, sync::Arc};

impl<T> Inputs<T> {
    /// A photo name alone does not identify which exposure failed.
    pub(crate) fn at_input(&self, path: &Path, error: crate::capture::Error) -> Error {
        match (self, Error::from(error)) {
            (_, Error::Cancelled) => Error::Cancelled,
            (Inputs::Capture(_), error) => error,
            (Inputs::Rgb(_), error) => Error::Raw(format!("{}: {error}", path.display())),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SourceKey(Arc<Inputs<CaptureKey>>);

impl SourceKey {
    pub fn new(inputs: Inputs<CaptureKey>) -> Result<Self, Error> {
        inputs.require_frame(|capture| capture.info().area)?;
        Ok(Self(Arc::new(inputs)))
    }

    pub fn inputs(&self) -> &Inputs<CaptureKey> {
        &self.0
    }

    pub fn area(&self) -> [u32; 4] {
        self.inputs().first().info().area
    }

    /// A constructed RGB source has no camera characterization of its own.
    pub fn capture_info(&self) -> Option<&CaptureInfo> {
        self.inputs().single().map(CaptureKey::info)
    }

    pub fn transforms(&self) -> &CameraTransforms {
        self.capture_info()
            .map_or(&*super::RGB_VIEW, |info| &info.transforms)
    }

    pub fn scan_basis(&self) -> crate::processing::InputBasis {
        super::scan_basis(self.capture_info())
    }

    /// The first physical input, not the identity of a constructed source.
    pub fn path(&self) -> &Path {
        self.inputs().first().path()
    }

    pub fn file(&self) -> &FileKey {
        self.inputs().first().file()
    }

    pub fn matches(&self, source: &impl SourcePixels) -> bool {
        self.inputs()
            .corresponds(&source.source_inputs(), |key, capture| key.matches(capture))
    }

    #[cfg(all(feature = "gpu", feature = "project"))]
    pub(crate) fn leased(&self, cache: &crate::capture::PixelCache) -> Option<Arc<LoadedSource>> {
        fn lease(
            inputs: &Inputs<CaptureKey>,
            cache: &crate::capture::PixelCache,
        ) -> Option<Inputs<Arc<LoadedCapture>>> {
            Some(match inputs {
                Inputs::Capture(key) => Inputs::Capture(cache.leased(key)?),
                Inputs::Rgb(inputs) => {
                    let [r, g, b] = inputs.as_ref();
                    Inputs::Rgb(Box::new([
                        lease(r, cache)?,
                        lease(g, cache)?,
                        lease(b, cache)?,
                    ]))
                }
            })
        }
        Some(Arc::new(LoadedSource {
            key: self.clone(),
            inputs: lease(self.inputs(), cache)?,
        }))
    }

    pub async fn load(
        &self,
        provider: &dyn CaptureProvider,
        priority: Priority,
    ) -> Result<Arc<LoadedSource>, Error> {
        let inputs = self
            .inputs()
            .acquire(|key| async move {
                let capture = provider
                    .load_capture(key.clone(), priority)
                    .await
                    .map_err(|error| self.inputs().at_input(key.path(), error))?;
                if !key.matches(&capture) {
                    return Err(Error::Project(
                        "capture differs from source inspection".into(),
                    ));
                }
                Ok(capture)
            })
            .await?;
        Ok(Arc::new(LoadedSource {
            key: self.clone(),
            inputs,
        }))
    }
}

#[test]
fn acquisition_evidence_identifies_the_capture_not_an_rgb_composite() {
    use crate::{capture::acquisition::MatrixEvidence, processing::InputBasis};

    let mut info = CaptureInfo::synthetic([0, 0, 16, 16], glam::DMat3::IDENTITY.to_cols_array_2d());
    let path = Path::new("scan.dng");
    let unknown = SourceKey::from(CaptureKey::new(path, &info));
    info.acquisition.matrix = MatrixEvidence::Informative;
    let capture = CaptureKey::new(path, &info);
    let known = SourceKey::from(capture.clone());
    let recipe = SourceRecipe::from_key(&known);
    assert!(!recipe.matches_key(&unknown));
    assert_ne!(known, unknown);
    assert_eq!(
        recipe.scan_basis(),
        InputBasis::Capture {
            matrix: info.transforms.unity,
            acquisition: info.acquisition,
        }
    );

    let inputs = Inputs::Rgb(Box::new(std::array::from_fn(|_| {
        Inputs::Capture(capture.clone())
    })));
    let rgb = SourceKey::new(inputs).unwrap();
    assert_eq!(rgb.inputs().first().info(), &info);
    assert!(rgb.capture_info().is_none());
    assert_eq!(rgb.transforms(), &*super::RGB_VIEW);
    assert_eq!(rgb.scan_basis(), InputBasis::SummedRgb);
    assert_eq!(
        SourceRecipe::from_key(&rgb).scan_basis(),
        InputBasis::SummedRgb
    );
}

#[test]
fn original_recipes_preserve_channel_identity_even_with_identical_camera_properties() {
    let info = CaptureInfo::synthetic([2, 4, 16, 16], glam::DMat3::IDENTITY.to_cols_array_2d());
    let keys = ["red", "green", "blue"]
        .map(|name| Inputs::Capture(CaptureKey::new(Path::new(name), &info)));
    let original = SourceKey::new(Inputs::Rgb(Box::new(keys.clone()))).unwrap();
    let [red, green, blue] = keys;
    let swapped = SourceKey::new(Inputs::Rgb(Box::new([red, blue, green]))).unwrap();
    let recipe = SourceRecipe::from_key(&original);
    assert!(recipe.matches_key(&original));
    assert!(!recipe.matches_key(&swapped));

    let supplied = SourceRecipe::supplied(original.inputs().map(|key| key.info().clone())).unwrap();
    assert_eq!(recipe.area(), supplied.area());
    assert_eq!(recipe.scan_basis(), supplied.scan_basis());
    assert_eq!(recipe.transforms(), supplied.transforms());
    assert_ne!(recipe, supplied);
}

impl From<CaptureKey> for SourceKey {
    fn from(key: CaptureKey) -> Self {
        Self(Arc::new(Inputs::Capture(key)))
    }
}

pub struct LoadedSource {
    key: SourceKey,
    inputs: Inputs<Arc<LoadedCapture>>,
}

impl LoadedSource {
    pub fn inputs(&self) -> &Inputs<Arc<LoadedCapture>> {
        &self.inputs
    }

    pub fn key(&self) -> &SourceKey {
        &self.key
    }

    pub fn transforms(&self) -> &CameraTransforms {
        self.key.transforms()
    }

    pub fn area(&self) -> crate::geometry::SourceRegion {
        self.key.area().into()
    }

    pub fn capture_flip(&self) -> Result<i32, crate::capture::Error> {
        self.inputs.first().capture_flip()
    }

    /// Controller fixtures can exercise a different registration without decoding another file.
    #[cfg(feature = "test-fixtures")]
    pub fn fixture_with_key(&self, key: SourceKey) -> Arc<Self> {
        Arc::new(Self {
            key,
            inputs: self.inputs.clone(),
        })
    }

    pub fn capture(capture: Arc<LoadedCapture>) -> Arc<Self> {
        Arc::new(capture.into())
    }
}

impl From<Arc<LoadedCapture>> for LoadedSource {
    fn from(capture: Arc<LoadedCapture>) -> Self {
        Self {
            key: capture.source_key(),
            inputs: Inputs::Capture(capture),
        }
    }
}

/// Both an individual capture and a complete source lease can supply original samples.
pub trait SourcePixels: Sync {
    fn source_inputs(&self) -> Inputs<&LoadedCapture>;
    fn source_key(&self) -> SourceKey;
}

impl SourcePixels for LoadedCapture {
    fn source_inputs(&self) -> Inputs<&LoadedCapture> {
        Inputs::Capture(self)
    }

    fn source_key(&self) -> SourceKey {
        CaptureKey::from_file(self.file().clone(), self.info()).into()
    }
}

impl SourcePixels for LoadedSource {
    fn source_inputs(&self) -> Inputs<&LoadedCapture> {
        self.inputs.map(Arc::as_ref)
    }

    fn source_key(&self) -> SourceKey {
        self.key.clone()
    }
}

impl<T: SourcePixels + Send> SourcePixels for Arc<T> {
    fn source_inputs(&self) -> Inputs<&LoadedCapture> {
        self.as_ref().source_inputs()
    }

    fn source_key(&self) -> SourceKey {
        self.as_ref().source_key()
    }
}

impl SourceRecipe {
    pub fn from_key(key: &SourceKey) -> Self {
        Self {
            source: Source::Original(key.clone()),
            correction: None,
        }
    }

    pub fn from_pixels(
        pixels: &impl SourcePixels,
        correction: Option<Arc<crate::flat_field::FlatField>>,
    ) -> Self {
        Self {
            source: Source::Original(pixels.source_key()),
            correction,
        }
    }

    pub fn matches_key(&self, key: &SourceKey) -> bool {
        match &self.source {
            Source::Original(expected) => expected == key,
            Source::Supplied(inputs) => {
                inputs.corresponds(key.inputs(), |info, capture| info == capture.info())
            }
        }
    }

    pub fn require_source(&self, source: &impl SourcePixels) -> Result<(), Error> {
        let inputs = source.source_inputs();
        let compatible = match &self.source {
            Source::Original(key) => {
                if !key
                    .inputs()
                    .corresponds(&inputs, |key, capture| key.file() == capture.file())
                {
                    return Err(Error::Raw(
                        "captured recipe belongs to a different source file".into(),
                    ));
                }
                key.inputs()
                    .corresponds(&inputs, |key, capture| key.info() == &capture.info())
            }
            Source::Supplied(expected) => {
                expected.corresponds(&inputs, |info, capture| info == &capture.info())
            }
        };
        if !compatible {
            return Err(Error::Raw(
                "captured recipe differs from captured source".into(),
            ));
        }
        Ok(())
    }
}
