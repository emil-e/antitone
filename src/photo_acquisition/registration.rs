//! Build a new project source from a RAW header, separately from developing its pixels.
use super::ResolvedSource;
use crate::{
    Error,
    project::Source,
    raw::{Metadata, RawFile},
    source::{Development, DevelopmentRequest},
};
#[cfg(test)]
use crate::{scan::DevelopedSource, source::DevelopmentWhiteBalance};
use std::path::{Path, PathBuf};
type Result<T> = std::result::Result<T, Error>;
fn failure(error: impl std::fmt::Display) -> Error {
    Error::Project(error.to_string())
}
pub(super) fn absolute(path: &Path) -> Result<PathBuf> {
    Ok(if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().map_err(failure)?.join(path)
    })
}

pub fn open_source(path: &Path, request: DevelopmentRequest) -> Result<(ResolvedSource, RawFile)> {
    let path = absolute(path)?;
    let started = std::time::Instant::now();
    let (raw, development) = Development::read_header(&path, request)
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
    let mut source = Source::new(path);
    source.orientation = Some(crate::raw::photo_orientation(metadata)?);
    Ok(ResolvedSource {
        source,
        development,
    })
}
