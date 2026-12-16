//! Photographic choices and ordered numeric LUTs have different identities.
use super::{LutAsset, LutId};
use std::sync::Arc;

/// A cube import captures the supplied numbers. A catalogue process captures its parameters.
#[cfg(feature = "project")]
#[derive(Clone, Debug, Default)]
pub struct Treatments {
    pub lut: Option<Arc<LutAsset>>,
    pub reproduction: Option<crate::project::Reproduction>,
}

#[cfg(feature = "project")]
impl PartialEq for Treatments {
    fn eq(&self, other: &Self) -> bool {
        self.lut.as_ref().map(|asset| asset.id()) == other.lut.as_ref().map(|asset| asset.id())
            && self.reproduction == other.reproduction
    }
}

#[cfg(feature = "project")]
impl Treatments {
    pub fn retained_bytes(&self) -> usize {
        use crate::project::Reproduction;
        let parameters = match &self.reproduction {
            Some(
                Reproduction::ColourPrint { negative, paper }
                | Reproduction::BlackAndWhitePrint { negative, paper }
                | Reproduction::Frontier {
                    negative,
                    variant: paper,
                },
            ) => negative.as_ref().map_or(0, String::capacity) + paper.capacity(),
            None => 0,
        };
        parameters + self.lut.as_ref().map_or(0, |asset| asset.retained_bytes())
    }

    /// Conservative storage for the LUT buffers and one intermediate per operation.
    #[cfg(feature = "gpu")]
    pub fn estimated_gpu_bytes(&self, image_bytes: u64) -> Option<u64> {
        let mut bytes = 0;
        if let Some(lut) = &self.lut {
            bytes = image_bytes.checked_add(lut.gpu_bytes())?;
        }
        if self.reproduction.is_some() {
            let nodes = u64::from(super::authoring::DEFAULT_GRID).pow(3);
            bytes = bytes.checked_add(image_bytes)?.checked_add(nodes * 16)?;
        }
        Some(bytes)
    }

    pub fn is_empty(&self) -> bool {
        self.lut.is_none() && self.reproduction.is_none()
    }
}

#[derive(Clone, Debug, Default)]
pub struct LutChain {
    pub lut: Option<Arc<LutAsset>>,
    pub reproduction: Option<Arc<LutAsset>>,
}

impl LutChain {
    pub fn assets(&self) -> impl Iterator<Item = &Arc<LutAsset>> {
        self.lut.iter().chain(self.reproduction.iter())
    }

    pub fn id(&self) -> Option<LutId> {
        Self::ordered_id(self.assets().map(|asset| asset.id()))
    }

    pub(crate) fn ordered_id(ids: impl IntoIterator<Item = LutId>) -> Option<LutId> {
        let mut ids = ids.into_iter();
        let first = ids.next()?;
        let Some(second) = ids.next() else {
            return Some(first);
        };
        let mut hash = blake3::Hasher::new();
        hash.update(b"ordered-lut-chain-v1");
        for id in [first, second].into_iter().chain(ids) {
            hash.update(&id.bytes());
        }
        Some(LutId(*hash.finalize().as_bytes()))
    }

    pub fn retained_bytes(&self) -> usize {
        self.assets().map(|asset| asset.retained_bytes()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.id().is_none()
    }
}

impl PartialEq for LutChain {
    fn eq(&self, other: &Self) -> bool {
        self.id() == other.id()
    }
}

impl From<Option<Arc<LutAsset>>> for LutChain {
    fn from(lut: Option<Arc<LutAsset>>) -> Self {
        Self {
            lut,
            reproduction: None,
        }
    }
}
