//! Source-coordinate illumination correction of linear camera light.

use super::{GpuFlatField, shader};
use crate::{
    Error,
    evaluation::{
        CellRegion, Domain, Function, Operation, Read, RetainedKey, Tiling, Value, value,
    },
    photographic::camera::{Mapping, SourceGeometry},
};
use std::{
    hash::{Hash, Hasher},
    sync::Arc,
};

#[derive(Debug, PartialEq)]
pub(crate) struct CorrectionIdentity {
    pub field: Arc<crate::flat_field::FlatField>,
    geometry: Option<SourceGeometry>,
}

impl Hash for CorrectionIdentity {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // Map dimensions locate candidates without reading the gain table.
        (self.field.area(), self.field.size()).hash(state);
        self.geometry.hash(state);
    }
}

pub(crate) fn apply(
    source: Value,
    field: Option<Arc<GpuFlatField>>,
    mapping: Mapping,
) -> Result<Value, Error> {
    let Some(field) = field else {
        return Ok(source);
    };
    let geometry = match mapping {
        Mapping::Originals => None,
        Mapping::Resident(Some(geometry)) => Some(geometry),
        Mapping::Resident(None) => {
            return Err(Error::InvalidParameter(
                "corrected source requires geometry",
            ));
        }
    };
    Ok(Value::from_operation(
        source.domain(),
        [source],
        ScanCorrection { field, geometry },
    ))
}

// The live graph keeps the shared upload available to other consumers. Retained
// image keys describe the numeric field without owning that device allocation.
pub(crate) struct ScanCorrection {
    field: Arc<GpuFlatField>,
    geometry: Option<SourceGeometry>,
}

impl ScanCorrection {
    fn identity(&self) -> CorrectionIdentity {
        CorrectionIdentity {
            field: self.field.field().clone(),
            geometry: self.geometry,
        }
    }
}

impl Operation for ScanCorrection {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new(self.identity()))
    }

    fn reads(&self, region: CellRegion) -> Result<Vec<Read>, crate::evaluation::Error> {
        Ok(vec![Read::new(0, region)])
    }

    fn calculation(
        self: Arc<Self>,
        inputs: &[Value],
        domain: Domain,
        output: CellRegion,
        _: Tiling,
    ) -> Result<Option<value::Calculation>, crate::evaluation::Error> {
        let entry = if self.geometry.is_some() {
            "resident_light"
        } else {
            "original_light"
        };
        let code = [shader().as_str(), include_str!("apply.wgsl")].join("\n");
        let function = self.field.bind(self.geometry, Function::new(code, entry));
        let operation = value::Operation::new(
            "camera illumination",
            self.identity(),
            function.code,
            function.symbol,
            value::Access::Pointwise,
        )
        .with_bindings(function.bindings);
        let inputs = value::Calculation::references(inputs);
        value::Calculation::new(domain, output, vec![inputs[0].request(output)?], operation)
            .map(Some)
    }
}
