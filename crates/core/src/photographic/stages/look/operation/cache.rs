//! Weak device-local sharing; active consumers own immutable LUT resource leases.
use super::{Lut, Lut3D, LutId};
use crate::Error;
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
};

#[derive(Default)]
pub(crate) struct Cache {
    luts: HashMap<LutId, Weak<Lut>>,
}
impl Cache {
    pub(super) fn cached(&self, id: LutId) -> Option<Arc<Lut>> {
        self.luts.get(&id).and_then(Weak::upgrade)
    }
    pub fn get(&mut self, device: &wgpu::Device, lut: &Lut3D) -> Result<(Arc<Lut>, bool), Error> {
        self.luts.retain(|_, v| v.strong_count() != 0);
        if let Some(value) = self.cached(lut.id()) {
            return Ok((value, false));
        }
        let value = Lut::new(device, lut)?;
        self.luts.insert(lut.id(), Arc::downgrade(&value));
        Ok((value, true))
    }
    #[cfg(test)]
    pub fn live(&self) -> usize {
        self.luts.values().filter(|v| v.strong_count() != 0).count()
    }
}
