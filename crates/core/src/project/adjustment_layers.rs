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

/// Source-owned processing order with unique, nonzero identities and usable adjustments.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(transparent)]
pub struct AdjustmentLayers {
    records: Vec<AdjustmentLayerRecord>,
}

impl<'de> Deserialize<'de> for AdjustmentLayers {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let records = Vec::<AdjustmentLayerRecord>::deserialize(deserializer)?;
        let mut ids = HashSet::with_capacity(records.len());
        for record in &records {
            if record.id.0 == 0 || !ids.insert(record.id) {
                return Err(serde::de::Error::custom(
                    "duplicate or invalid adjustment-layer ID",
                ));
            }
            record
                .adjustment
                .validate()
                .map_err(serde::de::Error::custom)?;
        }
        Ok(Self { records })
    }
}

impl AdjustmentLayers {
    pub fn with_default_global() -> Self {
        Self::global_record(AdjustmentLayer::global(AdjustmentLayerSettings::default()))
    }

    pub fn with_global(photo: AdjustmentLayerSettings) -> Result<Self> {
        Ok(Self::global_record(
            AdjustmentLayer::global(photo).validate()?,
        ))
    }

    fn global_record(adjustment: AdjustmentLayer) -> Self {
        Self {
            records: vec![AdjustmentLayerRecord {
                id: AdjustmentLayerId(1),
                name: "Global".into(),
                adjustment,
            }],
        }
    }

    pub fn records(&self) -> &[AdjustmentLayerRecord] {
        &self.records
    }

    pub fn get(&self, id: AdjustmentLayerId) -> Option<&AdjustmentLayerRecord> {
        self.records.iter().find(|record| record.id == id)
    }

    fn index(&self, id: AdjustmentLayerId) -> Result<usize> {
        self.records
            .iter()
            .position(|record| record.id == id)
            .ok_or_else(|| failure("unknown adjustment-layer ID"))
    }

    /// Add to a standalone stack. The editor supplies IDs from its live document instead.
    pub fn add(&mut self, name: String, adjustment: AdjustmentLayer) -> Result<AdjustmentLayerId> {
        let id = AdjustmentLayerId(
            self.records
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
            .map(|id| self.index(id).map(|index| index + 1))
            .transpose()?
            .unwrap_or(self.records.len());
        require(
            record.id.0 > 0 && self.get(record.id).is_none(),
            "duplicate or invalid adjustment-layer ID",
        )?;
        record.adjustment.validate()?;
        self.records.insert(index, record);
        Ok(())
    }

    pub fn edit(
        &mut self,
        id: AdjustmentLayerId,
        edit: impl FnOnce(&mut AdjustmentLayer),
    ) -> Result<()> {
        let index = self.index(id)?;
        let current = &mut self.records[index].adjustment;
        let mut candidate = *current;
        edit(&mut candidate);
        if candidate != *current {
            *current = candidate.validate()?;
        }
        Ok(())
    }

    pub fn rename(&mut self, id: AdjustmentLayerId, name: String) -> Result<()> {
        let index = self.index(id)?;
        self.records[index].name = name;
        Ok(())
    }

    pub fn move_relative(
        &mut self,
        id: AdjustmentLayerId,
        target: AdjustmentLayerId,
        above: bool,
    ) -> Result<()> {
        let from = self
            .index(id)
            .map_err(|_| failure("dragged adjustment layer no longer exists"))?;
        let target = self
            .index(target)
            .map_err(|_| failure("destination adjustment layer no longer exists"))?;
        let slot = target + usize::from(above);
        let to = slot - usize::from(from < slot);
        if from != to {
            let record = self.records.remove(from);
            self.records.insert(to, record);
        }
        Ok(())
    }

    pub fn remove(&mut self, id: AdjustmentLayerId) -> Result<()> {
        let index = self.index(id)?;
        self.records.remove(index);
        Ok(())
    }

    pub fn clear(&mut self) {
        self.records.clear();
    }
}

impl Source {
    pub fn grade_snapshot(&self) -> AdjustmentLayerSnapshot {
        let layers = self
            .adjustment_layers
            .iter()
            .flat_map(AdjustmentLayers::records)
            .map(|record| record.adjustment)
            .collect();
        AdjustmentLayerSnapshot::from_accepted(layers)
    }
}
