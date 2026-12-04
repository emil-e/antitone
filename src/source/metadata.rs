//! Header/development compatibility shared by source loading and document registration.
use crate::{
    Error,
    project::{DevelopmentWhiteBalance, Source, SourceId, UNITY_WB},
    raw::{Metadata, RawFile},
    scan::DevelopedSource,
    source::{Development, ResolvedSource},
};
use std::path::{Path, PathBuf};
type Result<T> = std::result::Result<T, Error>;
fn failure(error: impl std::fmt::Display) -> Error {
    Error::Project(error.to_string())
}
fn absolute(path: &Path) -> Result<PathBuf> {
    Ok(if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().map_err(failure)?.join(path)
    })
}

pub fn open_source(path: &Path, wb: Option<[f64; 4]>) -> Result<(ResolvedSource, RawFile)> {
    let mode = if wb == Some(UNITY_WB) {
        DevelopmentWhiteBalance::Unity
    } else {
        DevelopmentWhiteBalance::AsShot
    };
    open_source_with_wb(path, mode, wb)
}

pub(super) fn open_source_with_wb(
    path: &Path,
    mode: DevelopmentWhiteBalance,
    wb: Option<[f64; 4]>,
) -> Result<(ResolvedSource, RawFile)> {
    let path = absolute(path)?;
    let started = std::time::Instant::now();
    let (raw, development) = Development::read_header(&path, mode, wb)
        .map_err(|error| failure(format!("{}: {error}", path.display())))?;
    log::debug!(header_seconds = started.elapsed().as_secs_f64(); "source_registration");
    Ok((source_record(path, &raw.metadata(), development)?, raw))
}

#[cfg(test)]
pub(crate) fn developed_record(
    source: &DevelopedSource,
    policy: DevelopmentWhiteBalance,
) -> Result<ResolvedSource> {
    source_record(
        source.path().to_owned(),
        &source.metadata(),
        Development::from_developed(source, policy)?,
    )
}

fn source_record(
    path: PathBuf,
    metadata: &Metadata,
    development: Development,
) -> Result<ResolvedSource> {
    let source = Source {
        id: SourceId(0),
        path,
        capture_time: metadata.capture_time(),
        starting_ev: None,
        development_wb: development.mode,
        active_area: development.layout.active_area,
        white_balance: development.white_balance,
        adjustment_layers: Some(crate::project::AdjustmentLayers::with_global(
            Default::default(),
        )),
        repairs: Default::default(),
        orientation: metadata.photo_orientation()?,
        crop: None,
    };
    Ok(ResolvedSource {
        source,
        development,
    })
}

pub(crate) fn verify_source(expected: &Source, actual: &ResolvedSource) -> Result<()> {
    if expected.active_area != actual.development.layout.active_area
        || expected.white_balance != actual.development.white_balance
    {
        return Err(failure(format!(
            "{}: RAW development identity differs",
            actual.source.path.display()
        )));
    }
    Ok(())
}

pub(crate) fn verify_development(
    source: &ResolvedSource,
    developed: &DevelopedSource,
) -> Result<()> {
    let actual = Development::from_developed(developed, source.development.mode)?;
    if source.development != actual {
        return Err(failure(
            "developed RAW differs from its recorded header identity",
        ));
    }
    Ok(())
}
