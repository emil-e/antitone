//! Project LUTs use the file's fixed working space, sampling rules and encoding.
use crate::colour_treatments::{Coordinates, LutAsset, decode_lut, encode_samples};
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
    asset: &Option<Arc<LutAsset>>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let encode = |asset: &LutAsset| -> Result<ImportedLut, S::Error> {
        let lut = asset.lut();
        let Coordinates::Uniform {
            min: domain_min,
            max: domain_max,
        } = lut.coordinates()
        else {
            return Err(serde::ser::Error::custom(
                "a project import must use uniform ACEScct coordinates",
            ));
        };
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
) -> Result<Option<Arc<LutAsset>>, D::Error> {
    let decode = |stored: ImportedLut| {
        decode_lut(
            stored.size,
            Coordinates::Uniform {
                min: stored.domain_min,
                max: stored.domain_max,
            },
            &stored.samples,
        )
        .map(|lut| Arc::new(LutAsset::new(stored.name, lut)))
    };
    Option::<ImportedLut>::deserialize(deserializer)?
        .map(decode)
        .transpose()
        .map_err(serde::de::Error::custom)
}
