//! Project LUTs use the file's fixed working space, sampling rules and encoding.
use crate::looks::{LookAsset, LookOrigin, decode_lut, encode_samples};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::sync::Arc;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportedLut {
    name: String,
    size: u32,
    domain_min: [f32; 3],
    domain_max: [f32; 3],
    samples: String,
}

pub(super) fn serialize<S: Serializer>(
    asset: &Option<Arc<LookAsset>>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let encode = |asset: &LookAsset| -> Result<ImportedLut, S::Error> {
        if asset.origin() != &LookOrigin::Imported {
            return Err(serde::ser::Error::custom("expected an imported LUT"));
        }
        let lut = asset.lut();
        let (domain_min, domain_max) = lut.domain();
        Ok(ImportedLut {
            name: asset.name().to_owned(),
            size: lut.size(),
            domain_min,
            domain_max,
            samples: encode_samples(lut).map_err(serde::ser::Error::custom)?,
        })
    };
    asset
        .as_deref()
        .map(encode)
        .transpose()?
        .serialize(serializer)
}

pub(super) fn deserialize<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Arc<LookAsset>>, D::Error> {
    let decode = |stored: ImportedLut| {
        let lut = decode_lut(
            stored.size,
            stored.domain_min,
            stored.domain_max,
            &stored.samples,
        )?;
        LookAsset::new(stored.name, LookOrigin::Imported, lut).map(Arc::new)
    };
    Option::<ImportedLut>::deserialize(deserializer)?
        .map(decode)
        .transpose()
        .map_err(serde::de::Error::custom)
}
