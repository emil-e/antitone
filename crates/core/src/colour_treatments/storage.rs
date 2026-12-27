//! Standalone LUT files preserve authoring provenance independently of rendering.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::{Compression, Decompress, FlushDecompress, Status, write::ZlibEncoder};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::io::{BufWriter, Write};

const ENCODING: &str = "zlib-rgb32le-base64-v1";
const MAX_COMPRESSED: usize = MAX_NODE_BYTES + 65536;
pub(crate) const MAX_EMBEDDED_TEXT_BYTES: usize = MAX_COMPRESSED.div_ceil(3) * 4;

/// Authoring metadata in the standalone file format, independent of the current catalogue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Provenance {
    Imported,
    Renderer {
        renderer: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        negative: Option<String>,
        revision: String,
        generator: String,
        attribution: String,
    },
    Photochemical {
        negative: Option<String>,
        paper: String,
        revision: String,
        generator: String,
        attribution: String,
    },
}

impl Provenance {
    /// Resolve a diagnostic asset's recorded materials without regenerating its samples.
    pub fn recorded_selection(&self) -> Option<super::reproduction::Selection> {
        match self {
            Self::Imported => None,
            Self::Photochemical {
                negative, paper, ..
            } => {
                // Standalone photochemical provenance doesn't distinguish print processes.
                let negative = negative.as_deref();
                colour_film::Selection::from_ids(negative, paper)
                    .ok()
                    .map(Into::into)
                    .or_else(|| {
                        monochrome::Selection::from_ids(negative, paper)
                            .ok()
                            .map(Into::into)
                    })
            }
            Self::Renderer {
                renderer, negative, ..
            } => frontier::Selection::from_ids(negative.as_deref(), renderer)
                .ok()
                .map(Into::into),
        }
    }

    fn validate(&self) -> Result<(), Error> {
        if let Self::Photochemical {
            negative,
            paper,
            revision,
            generator,
            attribution,
        } = self
        {
            require(
                valid_material_id(paper) && negative.as_deref().is_none_or(valid_material_id),
                "invalid photochemical profile identity",
            )?;
            require(
                revision.len() == 40 && revision.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid photochemical revision",
            )?;
            require(
                !generator.is_empty()
                    && generator.len() <= 128
                    && !generator.chars().any(char::is_control),
                "invalid photochemical generator identity",
            )?;
            require(
                !attribution.trim().is_empty()
                    && attribution.len() <= 2048
                    && !attribution.chars().any(char::is_control),
                "invalid photochemical attribution",
            )?;
        }
        if let Self::Renderer {
            renderer,
            negative,
            revision,
            generator,
            attribution,
        } = self
        {
            require(valid_material_id(renderer), "invalid renderer identity")?;
            require(
                negative.as_deref().is_none_or(valid_material_id),
                "invalid renderer negative identity",
            )?;
            require(
                revision.len() == 64 && revision.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid renderer revision",
            )?;
            require(
                !generator.is_empty()
                    && generator.len() <= 128
                    && !generator.chars().any(char::is_control)
                    && !attribution.trim().is_empty()
                    && attribution.len() <= 2048
                    && !attribution.chars().any(char::is_control),
                "invalid renderer provenance",
            )?;
        }
        Ok(())
    }
}

/// A portable numeric treatment with its authoring attribution.
#[derive(Debug, Clone, PartialEq)]
pub struct StandaloneLook {
    look: LutAsset,
    provenance: Provenance,
}

impl StandaloneLook {
    pub fn new(look: LutAsset, provenance: Provenance) -> Result<Self, Error> {
        provenance.validate()?;
        Ok(Self { look, provenance })
    }

    pub fn look(&self) -> &LutAsset {
        &self.look
    }

    pub fn provenance(&self) -> &Provenance {
        &self.provenance
    }
}

fn input_range() -> String {
    "clip".into()
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Embedded {
    contract: String,
    name: String,
    origin: Provenance,
    size: u32,
    domain_min: [f32; 3],
    domain_max: [f32; 3],
    #[serde(default = "input_range")]
    input_range: String,
    encoding: String,
    content_id: String,
    samples: String,
}

// Coalesce scalar writes: a large LUT otherwise calls the compressor millions of times.
fn write_samples(output: impl Write, nodes: &[[f32; 3]]) -> std::io::Result<()> {
    let mut output = BufWriter::new(output);
    for value in nodes.iter().flatten() {
        output.write_all(&value.to_le_bytes())?;
    }
    output.into_inner().map_err(|error| error.into_error())?;
    Ok(())
}

pub(crate) fn encode_samples(lut: &Lut3D) -> std::io::Result<String> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    write_samples(&mut encoder, lut.nodes())?;
    Ok(STANDARD.encode(encoder.finish()?))
}

pub(crate) fn decode_lut(
    size: u32,
    coordinates: Coordinates,
    samples: &str,
) -> Result<Arc<Lut3D>, Error> {
    require(
        (2..=MAX_GRID_SIZE).contains(&size),
        "unsupported embedded LUT dimensions",
    )?;
    let expected = (size as usize).pow(3) * 12;
    require(
        samples.len() <= MAX_EMBEDDED_TEXT_BYTES,
        "embedded LUT exceeds the compressed budget",
    )?;
    let compressed = STANDARD.decode(samples).map_err(failure)?;
    require(
        compressed.len() <= MAX_COMPRESSED,
        "embedded LUT exceeds the compressed budget",
    )?;

    let mut decoder = Decompress::new(true);
    // decompress_vec never reallocates, so the declared dimensions bound expansion.
    let mut bytes = Vec::with_capacity(expected + 1);
    let status = decoder
        .decompress_vec(&compressed, &mut bytes, FlushDecompress::Finish)
        .map_err(failure)?;
    require(
        status == Status::StreamEnd
            && decoder.total_in() == compressed.len() as u64
            && bytes.len() == expected,
        "incomplete, trailing or incorrectly sized embedded LUT payload",
    )?;
    let nodes = bytes
        .as_chunks::<12>()
        .0
        .iter()
        .map(|p| {
            std::array::from_fn(|c| f32::from_le_bytes(p[c * 4..c * 4 + 4].try_into().unwrap()))
        })
        .collect();
    Lut3D::with_coordinates(size, coordinates, nodes).map(Arc::new)
}

impl Serialize for StandaloneLook {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let lut = self.look.lut();
        let (domain_min, domain_max) = lut.domain();
        Embedded {
            contract: lut.coordinates().contract().into(),
            name: self.look.name().to_owned(),
            origin: self.provenance.clone(),
            size: lut.size(),
            domain_min,
            domain_max,
            input_range: input_range(),
            encoding: ENCODING.into(),
            content_id: lut.id().to_string(),
            samples: encode_samples(lut).map_err(serde::ser::Error::custom)?,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for StandaloneLook {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let stored = Embedded::deserialize(deserializer)?;
        let load = || -> Result<StandaloneLook, Error> {
            require(
                stored.encoding == ENCODING && stored.input_range == input_range(),
                "unsupported embedded LUT encoding/input range policy",
            )?;
            let coordinates = match stored.contract.as_str() {
                CONTRACT => Coordinates::Uniform {
                    min: stored.domain_min,
                    max: stored.domain_max,
                },
                smooth::CONTRACT => {
                    require(
                        (stored.domain_min, stored.domain_max) == Coordinates::SmoothRgb.domain(),
                        "incorrect smooth RGB input domain",
                    )?;
                    Coordinates::SmoothRgb
                }
                _ => return Err(failure("unsupported embedded LUT contract")),
            };
            let lut = decode_lut(stored.size, coordinates, &stored.samples)?;
            require(
                stored.content_id == lut.id().to_string(),
                "embedded LUT content identity mismatch",
            )?;
            StandaloneLook::new(LutAsset::new(stored.name, lut), stored.origin)
        };
        load().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset() -> StandaloneLook {
        StandaloneLook::new(
            LutAsset::new(
                "Saved look".into(),
                Arc::new(super::super::tests::identity(3)),
            ),
            Provenance::Photochemical {
                negative: Some("no_longer_installed".into()),
                paper: "historic_medium".into(),
                revision: "a".repeat(40),
                generator: "historic-generator".into(),
                attribution: "Retained source attribution".into(),
            },
        )
        .unwrap()
    }

    #[test]
    fn embedding_is_self_contained_and_preserves_exact_numeric_bits() {
        let original = asset();
        let bytes = serde_json::to_vec(&original).unwrap();
        let restored: StandaloneLook = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(restored, original);
        assert_eq!(
            restored
                .look()
                .lut()
                .nodes()
                .iter()
                .flatten()
                .map(|v| v.to_bits())
                .collect::<Vec<_>>(),
            original
                .look()
                .lut()
                .nodes()
                .iter()
                .flatten()
                .map(|v| v.to_bits())
                .collect::<Vec<_>>()
        );
        assert_eq!(restored.look().id(), original.look().id());
    }

    #[test]
    fn embedding_flushes_multiple_buffers_and_the_tail_without_changing_sample_bits() {
        let size = 17u32;
        let bits = [
            0,
            0x8000_0000,
            0x3e80_0001,
            0xbf00_0001,
            0x3f80_0001,
            1,
            0x3f00_0011,
        ];
        let nodes: Vec<[f32; 3]> = (0..size.pow(3) as usize)
            .map(|i| std::array::from_fn(|c| f32::from_bits(bits[(i * 3 + c) % bits.len()])))
            .collect();
        let expected: Vec<u8> = nodes
            .iter()
            .flatten()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        #[derive(Default)]
        struct Sink {
            bytes: Vec<u8>,
            writes: usize,
        }
        impl Write for Sink {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.writes += 1;
                self.bytes.extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut sink = Sink::default();
        write_samples(&mut sink, &nodes).unwrap();
        assert_eq!(sink.bytes, expected);
        assert!(
            sink.writes < nodes.len(),
            "sample writes must coalesce across nodes, not call compression for each float"
        );
        let original = StandaloneLook::new(
            LutAsset::new(
                "Buffered samples".into(),
                Arc::new(Lut3D::new(size, [-0.5; 3], [1.; 3], nodes).unwrap()),
            ),
            Provenance::Imported,
        )
        .unwrap();
        let bytes = serde_json::to_vec(&original).unwrap();
        let stored: Embedded = serde_json::from_slice(&bytes).unwrap();
        let compressed = STANDARD.decode(stored.samples).unwrap();
        let mut decoder = flate2::read::ZlibDecoder::new(compressed.as_slice());
        let mut payload = Vec::new();
        std::io::Read::read_to_end(&mut decoder, &mut payload).unwrap();
        assert_eq!(
            payload, expected,
            "stored format is exact RGB float32 little-endian, including the final partial buffer"
        );
        let restored: StandaloneLook = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(restored.look().id(), original.look().id());
        assert_eq!(
            restored
                .look()
                .lut()
                .nodes()
                .iter()
                .flatten()
                .map(|v| v.to_bits())
                .collect::<Vec<_>>(),
            original
                .look()
                .lut()
                .nodes()
                .iter()
                .flatten()
                .map(|v| v.to_bits())
                .collect::<Vec<_>>(),
        );
    }

    #[test]
    fn a_standalone_derived_lut_retains_attribution() {
        let selection = super::super::colour_film::Selection {
            negative: None,
            paper: Default::default(),
        };
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let look = super::super::colour_film::Model::new(selection, &cancel)
            .unwrap()
            .bake(3, &cancel)
            .unwrap();
        let portable = StandaloneLook::new(look.clone(), selection.provenance()).unwrap();
        let mut wire = serde_json::to_value(portable).unwrap();
        let credit = wire["origin"]["attribution"].as_str().unwrap();
        assert!(credit.contains("Andrea Volpato") && credit.contains("CC BY-SA 4.0"));
        let restored: StandaloneLook = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(restored.look(), &look);
        let mut mismatched = wire.clone();
        mismatched["contract"] = CONTRACT.into();
        assert!(serde_json::from_value::<StandaloneLook>(mismatched).is_err());
        let mut mismatched = wire.clone();
        mismatched["domain_min"] = serde_json::json!([0., 0., 0.]);
        assert!(serde_json::from_value::<StandaloneLook>(mismatched).is_err());
        wire["origin"]
            .as_object_mut()
            .unwrap()
            .remove("attribution");
        assert!(serde_json::from_value::<StandaloneLook>(wire).is_err());
    }

    #[test]
    fn saved_boundary_policy_is_explicit_and_older_numeric_assets_keep_their_samples() {
        let original = asset();
        let mut value = serde_json::to_value(&original).unwrap();
        assert_eq!(value["input_range"], "clip");
        value.as_object_mut().unwrap().remove("input_range");
        let restored: StandaloneLook = serde_json::from_value(value).unwrap();
        assert_eq!(restored, original);
        let input = DVec3::new(-10., 0.4, 10.);
        let edge = DVec3::new(-0.5, 0.4, 1.);
        assert_eq!(
            restored.look().lut().sample_encoded(input).unwrap(),
            restored.look().lut().sample_encoded(edge).unwrap()
        );
    }

    #[test]
    fn invalid_metadata_corruption_truncation_and_oversized_inflation_reject() {
        let value = serde_json::to_value(asset()).unwrap();
        for (field, replacement) in [
            ("contract", serde_json::json!("rec709")),
            ("encoding", serde_json::json!("unknown")),
            ("input_range", serde_json::json!("extrapolate")),
            ("size", serde_json::json!(130)),
            ("content_id", serde_json::json!("0".repeat(64))),
            ("extra", serde_json::json!(true)),
            ("domain_min", serde_json::json!([1., 1., 1.])),
        ] {
            let mut changed = value.clone();
            changed[field] = replacement;
            assert!(
                serde_json::from_value::<StandaloneLook>(changed).is_err(),
                "{field}"
            );
        }
        let compressed = STANDARD.decode(value["samples"].as_str().unwrap()).unwrap();
        for bytes in [
            compressed[..compressed.len() - 1].to_vec(),
            [compressed.as_slice(), &[0]].concat(),
            vec![0, 1, 2, 3],
        ] {
            let mut changed = value.clone();
            changed["samples"] = serde_json::json!(STANDARD.encode(bytes));
            assert!(serde_json::from_value::<StandaloneLook>(changed).is_err());
        }
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&[0; 100_000]).unwrap();
        let mut changed = value;
        changed["samples"] = serde_json::json!(STANDARD.encode(encoder.finish().unwrap()));
        assert!(serde_json::from_value::<StandaloneLook>(changed).is_err());
    }
}
