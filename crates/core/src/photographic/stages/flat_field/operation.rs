//! Camera-light normalization and source-coordinate illumination correction.

use super::{GpuFlatField, shader};
use crate::{
    evaluation::*,
    photographic::camera::{Mapping, SourceGeometry},
};
use std::{
    hash::{Hash, Hasher},
    sync::Arc,
};

pub(crate) fn apply(source: Value, field: Option<Arc<GpuFlatField>>, mapping: Mapping) -> Value {
    Value::from_operation(
        source.domain(),
        Some(source),
        ScanCorrection { field, mapping },
    )
}

pub(crate) struct ScanCorrection {
    pub field: Option<Arc<GpuFlatField>>,
    pub mapping: Mapping,
}

#[derive(Debug, PartialEq)]
pub(crate) struct CorrectionIdentity {
    pub field: Option<Arc<crate::flat_field::FlatField>>,
    original_mapping: bool,
    geometry: Option<SourceGeometry>,
}

impl Hash for CorrectionIdentity {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // Map dimensions locate candidates without reading the gain table.
        self.field
            .as_ref()
            .map(|field| (field.area(), field.size()))
            .hash(state);
        self.original_mapping.hash(state);
        self.geometry.hash(state);
    }
}

impl ScanCorrection {
    fn identity(&self) -> CorrectionIdentity {
        let (original_mapping, geometry) = match self.mapping {
            Mapping::Originals => (true, None),
            Mapping::Resident(geometry) => (false, geometry),
        };
        CorrectionIdentity {
            field: self.field.as_ref().map(|field| field.field().clone()),
            original_mapping,
            geometry,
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
        self: std::sync::Arc<Self>,
        inputs: &[crate::evaluation::value::Value],
        domain: Domain,
        output: CellRegion,
        _budget: crate::evaluation::Tiling,
    ) -> Result<Option<crate::evaluation::value::Calculation>, crate::evaluation::Error> {
        let inputs = crate::evaluation::value::Calculation::references(inputs);
        let code = [shader().as_str(), include_str!("apply.wgsl")].join("\n");
        let entry = match self.mapping {
            Mapping::Originals => "original_light",
            Mapping::Resident(_) => "resident_light",
        };
        let function = GpuFlatField::bind(
            self.field.as_deref(),
            self.mapping,
            Function::new(code, entry),
        )?;
        let Function {
            bindings,
            symbol,
            code,
        } = function;
        value::Calculation::new(
            domain,
            output,
            vec![inputs[0].request(output)?],
            value::Operation::new(
                "camera illumination v1",
                self.identity(),
                code,
                symbol,
                value::Access::Pointwise,
            )
            .with_bindings(bindings),
        )
        .map(Some)
    }
}
