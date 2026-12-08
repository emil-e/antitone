use super::CapturedInput;
use crate::{
    Error, development_metadata, exposure_metadata,
    project::{Project, SourceId},
    source::FileKey,
};
use std::path::PathBuf;

/// Recorded source initialization outlives pixel retention and is shared by captured consumers.
#[derive(Default)]
pub struct Initialization {
    pub exposures: exposure_metadata::Store,
    pub developments: development_metadata::Store,
}

impl Initialization {
    pub fn new(
        exposures: exposure_metadata::Store,
        developments: development_metadata::Store,
    ) -> Self {
        Self {
            exposures,
            developments,
        }
    }

    pub fn input(
        &self,
        project: &Project,
        id: SourceId,
        path: PathBuf,
        file: FileKey,
        metadata: &development_metadata::Metadata,
    ) -> Result<CapturedInput, Error> {
        let record = project.source(id)?.clone();
        let interpretation = project.input.interpretation();
        let development = self.development(&record, file.path(), interpretation, metadata);
        Ok(CapturedInput::photo(
            path,
            file,
            interpretation,
            record,
            development,
        ))
    }

    pub fn development(
        &self,
        source: &crate::project::Source,
        origin: &std::path::Path,
        input: crate::processing::InputInterpretation,
        metadata: &development_metadata::Metadata,
    ) -> development_metadata::Capture {
        let reference = self.exposures.memo(source.id, origin);
        if let Some(ev) = source.starting_ev {
            let _ = reference.set(crate::exposure_reference::ReferenceExposure::Recorded(ev));
        }
        self.developments
            .request(
                source,
                origin,
                crate::photo_acquisition::development_request(input).mode,
                metadata,
            )
            .with_reference(reference)
    }
}
