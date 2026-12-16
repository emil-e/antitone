//! A registered photograph's bindings, independent of edits and optional pixel retention.
use crate::{
    Error,
    exposure_reference::ReferenceExposure,
    geometry::Orientation,
    image_recipe::SourceBinding,
    source::{
        Development, DevelopmentRequest, DevelopmentWhiteBalance, FileKey, InspectionRequest,
        SourceProvider,
    },
};
use std::sync::{Arc, OnceLock};

/// The provider owns decoder facts and joins inspections by file and request. A photograph
/// only binds a development when a consumer of that photograph asks for it. Inspecting the
/// same file as a scanning reference must not initialize a project photograph.
#[derive(Clone, Debug)]
pub struct PhotoFacts {
    pub file: FileKey,
    unity: OnceLock<Arc<Development>>,
    as_shot: OnceLock<Arc<Development>>,
    // The first inspection, including an unavailable pose, wins across both WB policies.
    orientation: OnceLock<Option<Orientation>>,
    pub reference: OnceLock<ReferenceExposure>,
}

impl PhotoFacts {
    pub fn new(file: FileKey, starting_ev: Option<f64>) -> Self {
        Self {
            file,
            unity: OnceLock::new(),
            as_shot: OnceLock::new(),
            orientation: OnceLock::new(),
            reference: starting_ev.map_or_else(OnceLock::new, |ev| {
                OnceLock::from(ReferenceExposure::Recorded(ev))
            }),
        }
    }

    fn slot(&self, mode: DevelopmentWhiteBalance) -> &OnceLock<Arc<Development>> {
        match mode {
            DevelopmentWhiteBalance::Unity => &self.unity,
            DevelopmentWhiteBalance::AsShot => &self.as_shot,
        }
    }

    pub fn development(&self, mode: DevelopmentWhiteBalance) -> Result<&Development, Error> {
        self.slot(mode)
            .get()
            .map(Arc::as_ref)
            .ok_or(Error::UnusableSample(
                "source interpretation has not been acquired",
            ))
    }

    pub fn binding(&self, mode: DevelopmentWhiteBalance) -> Result<SourceBinding, Error> {
        Ok(SourceBinding::from_file(
            self.development(mode)?.clone(),
            self.file.path(),
        ))
    }

    pub fn initial_orientation(&self) -> Option<Orientation> {
        self.orientation.get().copied().flatten()
    }

    pub fn bind(&self, development: Development) -> Result<(), Error> {
        let slot = self.slot(development.mode);
        if let Err(other) = slot.set(Arc::new(development))
            && slot.get() != Some(&other)
        {
            return Err(Error::Raw(
                "captured recipe differs from source inspection".into(),
            ));
        }
        Ok(())
    }
}

/// A known binding needs no provider work, even after the pixels have been evicted.
pub async fn resolve_development(
    provider: &dyn SourceProvider,
    facts: &PhotoFacts,
    mode: DevelopmentWhiteBalance,
) -> Result<Development, Error> {
    if let Ok(value) = facts.development(mode) {
        return Ok(value.clone());
    }
    inspect_development(provider, facts, mode).await?;
    facts.development(mode).cloned()
}

/// Camera viewing can require a header even when the photographic basis is known.
pub async fn inspect_development(
    provider: &dyn SourceProvider,
    facts: &PhotoFacts,
    mode: DevelopmentWhiteBalance,
) -> Result<(), Error> {
    let request = DevelopmentRequest::new(mode).with_white_balance(
        facts
            .development(mode)
            .ok()
            .map(|value| value.white_balance),
    );
    let header = provider
        .inspect(InspectionRequest::new(
            facts.file.path().to_owned(),
            facts.file.clone(),
            request,
        ))
        .await?;
    if header.key().file() != &facts.file || header.key().development().mode != mode {
        return Err(Error::Raw(
            "inspection differs from requested source".into(),
        ));
    }
    facts.orientation.get_or_init(|| {
        header
            .capture_flip
            .as_ref()
            .ok()
            .copied()
            .and_then(|flip| crate::raw::photo_orientation_from_libraw_flip(flip).ok())
    });
    facts.bind(header.key().development().clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::DevelopmentWhiteBalance::{AsShot, Unity};

    #[test]
    fn both_developments_keep_the_first_orientation_and_reject_a_changed_binding() {
        let raw = crate::raw::fixture::bayer_dng_with_as_shot([8000, 16000, 24000], [2, 1, 3]);
        let facts = PhotoFacts::new(FileKey::new(raw.path()), None);
        let provider = crate::source::SourceLoader::new();
        let as_shot = pollster::block_on(resolve_development(&provider, &facts, AsShot)).unwrap();
        assert_eq!(as_shot.white_balance, [2., 1., 3., 1.]);
        let first = facts.initial_orientation().unwrap();
        assert!(facts.development(Unity).is_err());
        let unity = pollster::block_on(resolve_development(&provider, &facts, Unity)).unwrap();
        assert_eq!(unity.white_balance, crate::source::UNITY_WB);
        assert_eq!(facts.initial_orientation(), Some(first));
        let mut shifted = as_shot.clone();
        shifted.layout.dimensions[0] += 4;
        shifted.layout.active_area[0] += 1;
        assert!(facts.bind(shifted).is_err());
        assert_eq!(facts.development(AsShot).unwrap(), &as_shot);
    }
}
