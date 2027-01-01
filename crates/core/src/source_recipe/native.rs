//! An inspected source and a lease on all the physical captures it needs.
use super::{CaptureBinding, Inputs, SourceRecipe};
use crate::{
    Error,
    capture::{CaptureInfo, CaptureKey, CaptureProvider, FileKey, LoadedCapture, Priority},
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
pub struct SourceKey(Arc<Inspected>);

#[derive(Debug, PartialEq)]
struct Inspected {
    inputs: Inputs<CaptureKey>,
    info: CaptureInfo,
}

impl SourceKey {
    pub fn new(inputs: Inputs<CaptureKey>) -> Result<Self, Error> {
        inputs.require_frame(|capture| capture.info().area)?;
        let info = match &inputs {
            Inputs::Capture(key) => key.info().clone(),
            // The component profiles describe the cameras, not their channel sums.
            Inputs::Rgb(_) => CaptureInfo {
                area: inputs.first().info().area,
                transforms: *super::RGB_VIEW,
                acquisition: Default::default(),
            },
        };
        Ok(Self(Arc::new(Inspected { inputs, info })))
    }

    pub fn inputs(&self) -> &Inputs<CaptureKey> {
        &self.0.inputs
    }

    pub fn info(&self) -> &CaptureInfo {
        &self.0.info
    }

    /// The representative locator is for naming, never a source identity.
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
    assert_eq!(rgb.info().acquisition, Default::default());
    assert_eq!(
        SourceRecipe::from_key(&rgb).scan_basis(),
        InputBasis::SummedRgb
    );
}

impl From<CaptureKey> for SourceKey {
    fn from(key: CaptureKey) -> Self {
        Self(Arc::new(Inspected {
            info: key.info().clone(),
            inputs: Inputs::Capture(key),
        }))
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

    pub fn info(&self) -> &CaptureInfo {
        self.key.info()
    }

    pub fn area(&self) -> crate::geometry::SourceRegion {
        self.info().area.into()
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
        CaptureKey::for_load(self.path(), self.file().clone(), self.info()).into()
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
        let binding = key.inputs().map(|capture| {
            CaptureBinding::from_file(capture.info().clone(), capture.file().path())
        });
        Self {
            binding,
            correction: None,
        }
    }

    pub fn from_pixels(
        pixels: &impl SourcePixels,
        correction: Option<Arc<crate::flat_field::FlatField>>,
    ) -> Self {
        let mut recipe = Self::from_key(&pixels.source_key());
        recipe.correction = correction;
        recipe
    }

    pub fn matches_key(&self, key: &SourceKey) -> bool {
        self.binding.corresponds(key.inputs(), |binding, capture| {
            binding.matches_file(capture.file().path()) && &binding.info == capture.info()
        })
    }

    pub fn require_source(&self, source: &impl SourcePixels) -> Result<(), Error> {
        let inputs = source.source_inputs();
        if !self.binding.corresponds(&inputs, |binding, capture| {
            binding.matches_file(capture.path())
        }) {
            return Err(Error::Raw(
                "captured recipe belongs to a different source file".into(),
            ));
        }
        if !self
            .binding
            .corresponds(&inputs, |binding, capture| &binding.info == capture.info())
        {
            return Err(Error::Raw(
                "captured recipe differs from captured source".into(),
            ));
        }
        Ok(())
    }
}
