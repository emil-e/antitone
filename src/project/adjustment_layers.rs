use super::*;
use crate::adjustment_layers::{AdjustmentLayer, AdjustmentLayerSnapshot};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AdjustmentLayerId(pub u64);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdjustmentLayerRecord {
    pub id: AdjustmentLayerId,
    pub name: String,
    pub adjustment: AdjustmentLayer,
}

/// Source-owned processing order.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AdjustmentLayers {
    pub layers: Vec<AdjustmentLayerRecord>,
}

impl AdjustmentLayers {
    pub fn with_global(photo: AdjustmentLayerSettings) -> Self {
        Self {
            layers: vec![AdjustmentLayerRecord {
                id: AdjustmentLayerId(1),
                name: "Global".into(),
                adjustment: AdjustmentLayer::global(photo),
            }],
        }
    }

    pub fn validate(&self) -> Result<()> {
        let mut ids = HashSet::new();
        for record in &self.layers {
            require(
                record.id.0 > 0 && ids.insert(record.id),
                "duplicate or invalid adjustment-layer ID",
            )?;
            require(
                !record.name.trim().is_empty(),
                "empty adjustment-layer name",
            )?;
            record.adjustment.validate()?;
        }
        Ok(())
    }

    /// Add to a standalone stack. The editor supplies IDs from its live document instead.
    pub fn add(&mut self, name: String, adjustment: AdjustmentLayer) -> Result<AdjustmentLayerId> {
        let id = AdjustmentLayerId(
            self.layers
                .iter()
                .map(|record| record.id.0)
                .max()
                .unwrap_or(0)
                .checked_add(1)
                .ok_or_else(|| failure("adjustment-layer ID space exhausted"))?,
        );
        self.insert_above(
            None,
            AdjustmentLayerRecord {
                id,
                name,
                adjustment,
            },
        )?;
        Ok(id)
    }

    /// Stored order is bottom to top; insert immediately above the selected layer.
    pub fn insert_above(
        &mut self,
        above: Option<AdjustmentLayerId>,
        record: AdjustmentLayerRecord,
    ) -> Result<()> {
        let index = above
            .map(|id| {
                self.layers
                    .iter()
                    .position(|record| record.id == id)
                    .map(|index| index + 1)
                    .ok_or_else(|| failure("unknown adjustment layer"))
            })
            .transpose()?
            .unwrap_or(self.layers.len());
        require(
            record.id.0 > 0 && !self.layers.iter().any(|existing| existing.id == record.id),
            "duplicate or invalid adjustment-layer ID",
        )?;
        require(
            !record.name.trim().is_empty(),
            "empty adjustment-layer name",
        )?;
        record.adjustment.validate()?;
        self.layers.insert(index, record);
        Ok(())
    }

    pub fn remove(&mut self, id: AdjustmentLayerId) -> Result<()> {
        let index = self
            .layers
            .iter()
            .position(|record| record.id == id)
            .ok_or_else(|| failure("unknown adjustment-layer ID"))?;
        self.layers.remove(index);
        Ok(())
    }
}

impl Source {
    pub fn grade_snapshot(&self) -> Result<AdjustmentLayerSnapshot> {
        let layers = match &self.adjustment_layers {
            Some(layers) => {
                layers.validate()?;
                layers
                    .layers
                    .iter()
                    .map(|record| record.adjustment)
                    .collect()
            }
            None => Vec::new(),
        };
        AdjustmentLayerSnapshot::new(layers)
    }
}
