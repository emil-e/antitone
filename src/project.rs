use crate::adjustment_layers::AdjustmentLayerSettings;
#[cfg(test)]
use crate::color::Balance;
use crate::{
    Error, PROCESSING_MODEL_VERSION,
    crop::Crop,
    geometry::{PhotoOrientation, RollOrientation, SourceRegion},
    processing::{Calibration, RollSettings},
};
use glam::DMat3;
#[cfg(test)]
use glam::DVec3;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::File,
    io::{BufReader, BufWriter, Write},
    path::{Path, PathBuf},
};

mod json;
mod stored;

mod capture_time;
pub use capture_time::CaptureTime;

pub const SCHEMA_VERSION: u32 = 26;
/// Negative scanning is independent of the camera's as-shot white balance.
pub const UNITY_WB: [f64; 4] = [1.; 4];
pub const OUTPUT_CONTRACT: &str = "ocio-2.6.0-aces2-100nit-antitone-srgb-displayp3-v2";

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SchemaVersion;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ProcessingModel;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct OutputContract;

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

#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub id: SourceId,
    pub path: PathBuf,
    pub capture_time: Option<CaptureTime>,
    pub development: SourceDevelopment,
    /// Interpretation for which the registered development baseline was recorded.
    pub development_mode: DevelopmentMode,

    pub repairs: crate::dust_repair::RepairSet,
    pub adjustment_layers: Option<AdjustmentLayers>,
    pub orientation: PhotoOrientation,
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

#[derive(Debug, Clone, PartialEq)]
pub struct Output {
    pub contract: OutputContract,
    pub display_target: crate::color::OutputTarget,
    pub grain: crate::photographic::stages::grain::GrainSettings,
    pub halation: crate::photographic::stages::halation::HalationSettings,
    pub lut: Option<std::sync::Arc<crate::looks::LookAsset>>,
    pub film_and_paper: Option<std::sync::Arc<crate::looks::LookAsset>>,
}

impl Output {
    pub fn luts(&self) -> crate::looks::LutChain {
        crate::looks::LutChain {
            lut: self.lut.clone(),
            film_and_paper: self.film_and_paper.clone(),
        }
    }
}

impl Default for Output {
    fn default() -> Self {
        Self {
            contract: OutputContract,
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

#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    pub schema: SchemaVersion,
    pub processing_model: ProcessingModel,
    pub next_source_id: u64,
    pub sources: Vec<Source>,
    // Custom filmstrip order, containing every registered photo exactly once.
    pub order: Vec<SourceId>,
    pub roll: RollSettings,
    /// Input mode and its accepted interpretation and scan settings.
    pub input: crate::processing::InputSettings,
    pub orientation: RollOrientation,
    pub output: Output,
    pub flat_field: Option<FlatFieldSettings>,
    pub analysis_area: Option<[u32; 4]>,
    pub analysis_regions: Vec<SourceAnalysis>,
    /// Resolved source initialization accompanies a write without becoming an accepted edit.
    pub exposure_metadata: Option<crate::exposure_metadata::Metadata>,
    pub development_metadata: Option<crate::development_metadata::Metadata>,
}

impl Default for Project {
    fn default() -> Self {
        Self {
            schema: SchemaVersion,
            processing_model: ProcessingModel,
            next_source_id: 1,
            sources: Vec::new(),
            order: Vec::new(),
            input: crate::processing::InputSettings::default(),
            roll: RollSettings::default(),
            orientation: RollOrientation::default(),
            output: Output::default(),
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

#[cfg(test)]
impl Project {
    // Test ergonomics for reading/writing the active negative interpretation without
    // repeating the enum match at every fixture. Production code uses `InputSettings` directly.

    pub fn dmin(&self) -> Option<[f64; 3]> {
        match self.input {
            crate::processing::InputSettings::Film {
                interpretation: crate::processing::FilmInterpretation::Negative { dmin, .. },
                ..
            } => dmin.map(|v| v.to_array()),
            crate::processing::InputSettings::Digital => None,
        }
    }

    pub fn set_dmin(&mut self, value: Option<[f64; 3]>) {
        if let crate::processing::InputSettings::Film {
            interpretation: crate::processing::FilmInterpretation::Negative { dmin, .. },
            ..
        } = self.negative_mut()
        {
            *dmin = value.map(DVec3::from_array);
        }
    }

    pub fn dmax(&self) -> Option<[f64; 3]> {
        match self.input {
            crate::processing::InputSettings::Film {
                interpretation: crate::processing::FilmInterpretation::Negative { dmax, .. },
                ..
            } => dmax.map(|v| v.to_array()),
            crate::processing::InputSettings::Digital => None,
        }
    }

    pub fn set_dmax(&mut self, value: Option<[f64; 3]>) {
        if let crate::processing::InputSettings::Film {
            interpretation: crate::processing::FilmInterpretation::Negative { dmax, .. },
            ..
        } = self.negative_mut()
        {
            *dmax = value.map(DVec3::from_array);
        }
    }

    pub fn set_balance(&mut self, value: Balance) {
        if let crate::processing::InputSettings::Film {
            interpretation: crate::processing::FilmInterpretation::Negative { balance, .. },
            ..
        } = self.negative_mut()
        {
            *balance = value;
        }
    }

    pub fn set_gamma(&mut self, value: f64) {
        if let crate::processing::InputSettings::Film {
            interpretation: crate::processing::FilmInterpretation::Negative { gamma, .. },
            ..
        } = self.negative_mut()
        {
            *gamma = value;
        }
    }

    pub fn set_response(&mut self, value: crate::processing::Response) {
        if let crate::processing::InputSettings::Film {
            interpretation: crate::processing::FilmInterpretation::Negative { response, .. },
            ..
        } = self.negative_mut()
        {
            *response = value;
        }
    }

    fn negative_mut(&mut self) -> &mut crate::processing::InputSettings {
        if self.input.is_negative() {
            return &mut self.input;
        }
        self.input = crate::processing::InputSettings::Film {
            interpretation: crate::processing::FilmInterpretation::Negative {
                dmin: None,
                dmax: None,
                response: crate::processing::Response::film(),
                gamma: crate::processing::DEFAULT_GAMMA,
                balance: crate::color::Balance::default(),
            },
            noise_reduction: Default::default(),
        };
        &mut self.input
    }

    pub fn development(&self) -> Option<&Development> {
        self.sources
            .first()
            .map(|source| &source.development.decode)
    }

    pub fn development_mut(&mut self) -> Option<&mut Development> {
        self.sources
            .first_mut()
            .map(|source| &mut source.development.decode)
    }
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
        self.order.push(id);
        self.next_source_id = next;
        Ok(id)
    }

    #[cfg(feature = "editor")]
    pub(crate) fn reorder_photos(&mut self, order: Vec<SourceId>) -> Result<()> {
        let ids: std::collections::HashSet<_> = order.iter().copied().collect();
        require(
            order.len() == self.order.len()
                && ids.len() == order.len()
                && self.order.iter().all(|id| ids.contains(id)),
            "photo order must contain every photo exactly once",
        )?;
        self.order = order;
        Ok(())
    }

    /// Delete the photo and its analysis support; correction provenance is independent.
    pub fn remove_from_filmstrip(&mut self, id: SourceId) -> Result<()> {
        self.source(id)?;
        self.order.retain(|candidate| *candidate != id);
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

    pub fn load(path: &Path) -> Result<Self> {
        let input = BufReader::new(json::bounded_strings(File::open(path).map_err(failure)?));
        serde_json::from_reader(input).map_err(failure)
    }

    pub fn save(&self, path: &Path, policy: Save) -> Result<()> {
        self.write(
            path,
            policy,
            #[cfg(all(test, feature = "editor"))]
            None,
        )
    }

    #[cfg(all(test, feature = "editor"))]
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
        #[cfg(all(test, feature = "editor"))] observer: Option<&WriteObserver>,
    ) -> Result<()> {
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
        #[cfg(all(test, feature = "editor"))]
        if let Some(observer) = observer {
            observer(WritePhase::TemporarySynced);
        }
        match policy {
            Save::New => install_new(temporary, path)?,
            Save::Replace => {
                temporary.persist(path).map_err(failure)?;
            }
        }
        #[cfg(all(test, feature = "editor"))]
        if let Some(observer) = observer {
            observer(WritePhase::Published);
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "editor"))]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum WritePhase {
    TemporarySynced,
    Published,
}

#[cfg(all(test, feature = "editor"))]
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
