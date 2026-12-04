use crate::adjustment_layers::AdjustmentLayerSettings;
use crate::{
    Error, PROCESSING_MODEL_VERSION,
    crop::Crop,
    geometry::{PhotoOrientation, RollOrientation, SourceRegion},
    looks::LookOrigin,
    photographic::stages::{grain::GrainSettings, halation::HalationSettings},
    processing::{
        Calibration, FilmInterpretation, InputSettings, RollSettings, exposure_multiplier,
    },
};
use glam::DMat3;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{BufReader, BufWriter, Write},
    path::{Path, PathBuf},
};

mod json;

mod capture_time;
pub use capture_time::CaptureTime;

pub const SCHEMA_VERSION: u32 = 28;
/// Negative scanning is independent of the camera's as-shot white balance.
pub const UNITY_WB: [f64; 4] = [1.; 4];

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SchemaVersion;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ProcessingModel;

// A version marker has no editable runtime value.
macro_rules! version_marker {
    ($kind:ty, $version:expr, $message:literal) => {
        impl Serialize for $kind {
            fn serialize<S: serde::Serializer>(
                &self,
                serializer: S,
            ) -> std::result::Result<S::Ok, S::Error> {
                serializer.serialize_u32($version)
            }
        }

        impl<'de> Deserialize<'de> for $kind {
            fn deserialize<D: serde::Deserializer<'de>>(
                deserializer: D,
            ) -> std::result::Result<Self, D::Error> {
                if u32::deserialize(deserializer)? != $version {
                    return Err(serde::de::Error::custom($message));
                }
                Ok(Self)
            }
        }
    };
}

version_marker!(SchemaVersion, SCHEMA_VERSION, "unsupported project schema");
version_marker!(
    ProcessingModel,
    PROCESSING_MODEL_VERSION,
    "unsupported processing model; no automatic migration"
);

type Result<T> = std::result::Result<T, Error>;

fn failure(error: impl std::fmt::Display) -> Error {
    Error::Project(error.to_string())
}

fn require(condition: bool, message: &str) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(failure(message))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SourceId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DevelopmentMode {
    Unity,
    AsShot,
}

impl DevelopmentMode {
    pub fn for_input(input: impl Into<crate::processing::InputInterpretation>) -> Self {
        if input.into().is_negative() {
            Self::Unity
        } else {
            Self::AsShot
        }
    }

    pub fn white_balance(self) -> Option<[f64; 4]> {
        match self {
            Self::Unity => Some(UNITY_WB),
            Self::AsShot => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Development {
    pub white_balance: [f64; 4],
    pub backend: Developer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Developer {
    LibRaw,
    DngSdk,
}

impl Development {
    pub fn new(white_balance: [f64; 4]) -> Self {
        Self {
            white_balance,
            backend: Developer::LibRaw,
        }
    }

    pub fn uses_sdk(&self) -> bool {
        matches!(self.backend, Developer::DngSdk)
    }

    pub(crate) fn validate(&self) -> Result<()> {
        require(
            self.white_balance
                .iter()
                .all(|gain| (*gain as f32).is_finite() && *gain as f32 > 0.),
            "development white balance must be positive finite f32",
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraBasis {
    pub camera_model: String,
    pub camera_to_ap1: [[f64; 3]; 3],
}

impl CameraBasis {
    fn validate(&self) -> Result<()> {
        require(
            !self.camera_model.trim().is_empty(),
            "missing native-camera model identity",
        )?;
        crate::processing::validate_camera_matrix(DMat3::from_cols_array_2d(&self.camera_to_ap1))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceDevelopment {
    /// Which developer produced this source and how; acquisition is per source.
    pub decode: Development,
    pub dimensions: [u32; 2],
    pub active_area: [u32; 4],
    pub camera_model: String,
    pub camera_to_ap1: [[f64; 3]; 3],
}

impl SourceDevelopment {
    pub fn camera_basis(&self) -> CameraBasis {
        CameraBasis {
            camera_model: self.camera_model.clone(),
            camera_to_ap1: self.camera_to_ap1,
        }
    }

    pub(crate) fn validate(&self) -> Result<()> {
        self.decode.validate()?;
        self.camera_basis().validate()?;
        require(
            self.dimensions.iter().all(|v| *v > 0)
                && contains(
                    [0, 0, self.dimensions[0], self.dimensions[1]],
                    self.active_area,
                ),
            "invalid source dimensions/active area",
        )?;
        Ok(())
    }
}

fn contains(area: [u32; 4], region: [u32; 4]) -> bool {
    SourceRegion::from(area).contains_region(SourceRegion::from(region))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub id: SourceId,
    pub path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_time: Option<CaptureTime>,
    pub development: SourceDevelopment,
    /// Interpretation for which the registered development baseline was recorded.
    pub development_mode: DevelopmentMode,

    pub repairs: crate::dust_repair::RepairSet,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adjustment_layers: Option<AdjustmentLayers>,
    #[serde(default, skip_serializing_if = "PhotoOrientation::is_identity")]
    pub orientation: PhotoOrientation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop: Option<Crop>,
}

impl Source {
    fn validate(&self) -> Result<()> {
        require(!self.path.as_os_str().is_empty(), "empty source path")?;
        self.development.validate()?;
        require(
            self.development_mode != DevelopmentMode::Unity
                || self.development.decode.white_balance == UNITY_WB,
            "registered scan development requires unity WB",
        )?;
        if let Some(crop) = self.crop {
            crop.region(self.development.active_area.into())?;
        }

        self.repairs.validate(self.development.active_area.into())?;
        if let Some(layers) = &self.adjustment_layers {
            layers.validate()?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rendering {
    pub display_target: crate::color::OutputTarget,
    #[serde(default, skip_serializing_if = "GrainSettings::is_default")]
    pub grain: GrainSettings,
    #[serde(default, skip_serializing_if = "HalationSettings::is_default")]
    pub halation: HalationSettings,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lut: Option<std::sync::Arc<crate::looks::LookAsset>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub film_and_paper: Option<std::sync::Arc<crate::looks::LookAsset>>,
}

impl Rendering {
    pub fn luts(&self) -> crate::looks::LutChain {
        crate::looks::LutChain {
            lut: self.lut.clone(),
            film_and_paper: self.film_and_paper.clone(),
        }
    }

    fn validate_look_slots(&self) -> Result<()> {
        require(
            self.lut
                .as_ref()
                .is_none_or(|asset| matches!(asset.origin(), LookOrigin::Imported)),
            "LUT slot requires an imported asset",
        )?;
        require(
            self.film_and_paper.as_ref().is_none_or(|asset| {
                matches!(
                    asset.origin(),
                    LookOrigin::Photochemical { .. } | LookOrigin::Renderer { .. }
                )
            }),
            "Film & paper slot requires material provenance",
        )
    }
}

impl Default for Rendering {
    fn default() -> Self {
        Self {
            display_target: crate::color::OutputTarget::DisplayP3,
            grain: Default::default(),
            halation: Default::default(),
            lut: None,
            film_and_paper: None,
        }
    }
}
mod flat;
pub use flat::FlatFieldSettings;
mod adjustment_layers;
pub use adjustment_layers::{AdjustmentLayerId, AdjustmentLayerRecord, AdjustmentLayers};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceAnalysis {
    pub source: SourceId,
    pub areas: crate::scan_regions::Areas,
}

/// Saved project data. [`Project::load`] and [`Project::save`] validate the assembled document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub schema: SchemaVersion,
    pub processing_model: ProcessingModel,
    pub next_source_id: u64,
    /// Registered sources in custom filmstrip order.
    pub sources: Vec<Source>,
    pub roll: RollSettings,
    /// Input mode and its accepted interpretation and scan settings.
    pub input: InputSettings,
    #[serde(default, skip_serializing_if = "RollOrientation::is_identity")]
    pub orientation: RollOrientation,
    pub rendering: Rendering,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flat_field: Option<FlatFieldSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub analysis_area: Option<[u32; 4]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub analysis_regions: Vec<SourceAnalysis>,
    /// Resolved source initialization accompanies a write without becoming an accepted edit.
    #[serde(
        default,
        deserialize_with = "crate::exposure_metadata::read_cached",
        skip_serializing_if = "crate::exposure_metadata::empty_or_invalid"
    )]
    pub exposure_metadata: Option<crate::exposure_metadata::Metadata>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub development_metadata: Option<crate::development_metadata::Metadata>,
}

impl Default for Project {
    fn default() -> Self {
        Self {
            schema: SchemaVersion,
            processing_model: ProcessingModel,
            next_source_id: 1,
            sources: Vec::new(),
            input: InputSettings::default(),
            roll: RollSettings::default(),
            orientation: RollOrientation::default(),
            rendering: Rendering::default(),
            flat_field: None,
            analysis_area: None,
            analysis_regions: Vec::new(),
            exposure_metadata: None,
            development_metadata: None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Save {
    New,
    Replace,
}

impl Project {
    /// Negative uses unity WB; Digital resolves the source's as-shot WB at acquisition.
    /// Balance policy for a new source or stage change; existing sources retain their resolved WB.
    pub fn acquisition_wb(&self) -> Option<[f64; 4]> {
        self.input.development_wb()
    }

    pub fn flat_field(&self) -> Option<&FlatFieldSettings> {
        self.flat_field.as_ref()
    }

    pub fn flat_field_mut(&mut self) -> Option<&mut FlatFieldSettings> {
        self.flat_field.as_mut()
    }

    pub fn set_flat_field(&mut self, flat_field: Option<FlatFieldSettings>) {
        self.flat_field = flat_field;
    }

    pub fn source_ids(&self) -> impl ExactSizeIterator<Item = SourceId> + DoubleEndedIterator + '_ {
        self.sources.iter().map(|source| source.id)
    }

    pub fn contains_source(&self, id: SourceId) -> bool {
        self.source_ids().any(|candidate| candidate == id)
    }

    pub fn source(&self, id: SourceId) -> Result<&Source> {
        self.sources
            .iter()
            .find(|source| source.id == id)
            .ok_or_else(|| failure("unknown source ID"))
    }

    pub fn source_mut(&mut self, id: SourceId) -> Result<&mut Source> {
        self.sources
            .iter_mut()
            .find(|source| source.id == id)
            .ok_or_else(|| failure("unknown source ID"))
    }

    pub fn add_source(&mut self, mut source: Source) -> Result<SourceId> {
        source.development_mode = DevelopmentMode::for_input(self.input);
        source.validate()?;
        let id = SourceId(self.next_source_id);
        let next = self
            .next_source_id
            .checked_add(1)
            .ok_or_else(|| failure("source ID space exhausted"))?;
        source.id = id;
        self.sources.push(source);
        self.next_source_id = next;
        Ok(id)
    }

    pub fn reorder_photos(&mut self, order: &[SourceId]) -> Result<()> {
        let positions: HashMap<_, _> = order
            .iter()
            .enumerate()
            .map(|(index, id)| (*id, index))
            .collect();
        require(
            order.len() == self.sources.len()
                && positions.len() == order.len()
                && self.source_ids().all(|id| positions.contains_key(&id)),
            "photo order must contain every photo exactly once",
        )?;
        self.sources
            .sort_unstable_by_key(|source| positions[&source.id]);
        Ok(())
    }

    /// Delete the photo and its analysis support; correction provenance is independent.
    pub fn remove_from_filmstrip(&mut self, id: SourceId) -> Result<()> {
        self.source(id)?;
        self.sources.retain(|source| source.id != id);
        self.analysis_regions.retain(|entry| entry.source != id);
        Ok(())
    }

    pub fn resolve_path(&self, id: SourceId, project_path: &Path) -> Result<PathBuf> {
        let path = &self.source(id)?.path;
        Ok(if path.is_absolute() {
            path.clone()
        } else {
            project_path.parent().unwrap_or(Path::new(".")).join(path)
        })
    }

    pub fn calibration(&self) -> Result<Option<Calibration>> {
        self.input
            .calibration()
            .map(|calibration| calibration.validate())
            .transpose()
    }

    pub fn active_flat_field(&self) -> Option<&FlatFieldSettings> {
        self.flat_field()
            .filter(|field| self.input.capabilities().flat_field && field.enabled)
    }

    fn validate_file(&self) -> Result<()> {
        self.input.validate_controls()?;
        if let InputSettings::Film {
            interpretation: FilmInterpretation::Negative { dmin, dmax, .. },
            ..
        } = self.input
        {
            for reference in [dmin, dmax].into_iter().flatten() {
                require(
                    reference
                        .to_array()
                        .iter()
                        .all(|value| value.is_finite() && *value > 0.),
                    "invalid stored reference RGB",
                )?;
            }
        }
        self.roll.wb.validate_roll_wb()?;
        exposure_multiplier(self.roll.exposure)?;
        self.rendering.validate_look_slots()?;

        require(self.next_source_id > 0, "invalid source ID allocator")?;
        let mut ids = HashSet::with_capacity(self.sources.len());
        for source in &self.sources {
            let id = source.id;
            require(
                id.0 > 0 && id.0 < self.next_source_id && ids.insert(id),
                "duplicate/invalid source ID allocator",
            )?;
            source.validate()?;
        }
        if let Some(metadata) = &self.development_metadata {
            metadata.validate(self)?;
        }
        if let Some(region) = self.analysis_area {
            require(
                region[2] >= 8 && region[3] >= 8,
                "analysis area is smaller than a capture footprint",
            )?;
            SourceRegion::from(region).validate()?;
        }
        let mut analysis_ids = HashSet::new();
        for entry in &self.analysis_regions {
            require(
                analysis_ids.insert(entry.source),
                "duplicate source analysis support",
            )?;
            entry
                .areas
                .validate(self.source(entry.source)?.development.active_area.into())?;
            require(
                entry.areas.opening.is_some() || entry.areas.picture.is_some(),
                "empty accepted analysis support",
            )?;
        }
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self> {
        let input = BufReader::new(json::bounded_strings(File::open(path).map_err(failure)?));
        let project: Self = serde_json::from_reader(input).map_err(failure)?;
        project.validate_file()?;
        Ok(project)
    }

    pub fn save(&self, path: &Path, policy: Save) -> Result<()> {
        self.write(
            path,
            policy,
            #[cfg(test)]
            None,
        )
    }

    #[cfg(test)]
    pub(crate) fn save_observed(
        &self,
        path: &Path,
        policy: Save,
        observer: &WriteObserver,
    ) -> Result<()> {
        self.write(path, policy, Some(observer))
    }

    fn write(
        &self,
        path: &Path,
        policy: Save,
        #[cfg(test)] observer: Option<&WriteObserver>,
    ) -> Result<()> {
        self.validate_file()?;
        // Their wire codecs already validate these values on read.
        self.rendering.grain.validate()?;
        self.rendering.halation.validate()?;

        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut temporary = tempfile::NamedTempFile::new_in(parent).map_err(failure)?;
        {
            let mut output = BufWriter::new(&mut temporary);
            serde_json::to_writer_pretty(&mut output, self).map_err(failure)?;
            output.write_all(b"\n").map_err(failure)?;
            output.flush().map_err(failure)?;
        }
        temporary.as_file().sync_all().map_err(failure)?;
        #[cfg(test)]
        if let Some(observer) = observer {
            observer(WritePhase::TemporarySynced);
        }
        match policy {
            Save::New => install_new(temporary, path)?,
            Save::Replace => {
                temporary.persist(path).map_err(failure)?;
            }
        }
        #[cfg(test)]
        if let Some(observer) = observer {
            observer(WritePhase::Published);
        }
        Ok(())
    }
}

#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum WritePhase {
    TemporarySynced,
    Published,
}

#[cfg(test)]
pub(crate) type WriteObserver = dyn Fn(WritePhase) + Send + Sync;

/// Installs the completed temporary as a new project, never overwriting an
/// existing file.
///
/// The preferred publication is a no-replace rename, but filesystems such as
/// exFAT — the usual SD-card format — implement neither that rename flag nor
/// the hard links tempfile falls back to, answering `ENOTSUP` instead. Copying
/// into a `create_new` destination keeps the no-overwrite guarantee there,
/// trading away the crash atomicity of a rename that those volumes lack
/// anyway. The `ENOTSUP` answer is the macOS one; on Linux, linkless volumes
/// fail tempfile's hard-link fallback with `EPERM`, which is deliberately
/// not matched because that errno also reports legitimate refusals such as
/// sticky directories.
fn install_new(temporary: tempfile::NamedTempFile, path: &Path) -> Result<()> {
    match temporary.persist_noclobber(path) {
        Ok(_) => Ok(()),
        Err(error) if publication_unsupported(&error.error) => copy_exclusive(&error.file, path),
        Err(error) => Err(failure(error)),
    }
}

/// Whether `error` reports that the filesystem cannot publish a file without
/// replacing an existing name. Everything else — in particular `EEXIST`, the
/// answer for an existing destination — must fail the save as-is.
fn publication_unsupported(error: &std::io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(libc::ENOTSUP) | Some(libc::EOPNOTSUPP)
    )
}

/// Copies the completed, synced `temporary` into a destination created
/// exclusively, so an existing file is never opened for writing.
fn copy_exclusive(temporary: &tempfile::NamedTempFile, path: &Path) -> Result<()> {
    let mut source = temporary.reopen().map_err(failure)?;
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Match the 0o600 the temporary was created with, so publication via
        // copy yields the same private mode as publication via rename.
        // Filesystems that store no Unix permissions ignore the request.
        options.mode(0o600);
    }
    let mut destination = options.open(path).map_err(failure)?;
    let published =
        std::io::copy(&mut source, &mut destination).and_then(|_| destination.sync_all());
    if let Err(error) = published {
        // A failed new save leaves no file at the destination: existing files
        // were never opened, and a partial copy is removed best-effort.
        let _ = std::fs::remove_file(path);
        return Err(failure(error));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
