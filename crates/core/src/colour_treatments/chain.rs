//! Ordered colour-treatment assets; metadata does not affect numeric identity.
use super::{LutAsset, LutId};
use std::sync::Arc;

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
