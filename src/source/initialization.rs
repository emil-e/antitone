use super::{FileKey, Input};
use crate::{
    Error, development_metadata, exposure_metadata,
    project::{Project, SourceId},
};
use std::path::PathBuf;

/// Recorded source initialization outlives pixel retention and is shared by captured consumers.
#[derive(Default)]
pub(crate) struct Initialization {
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
    ) -> Result<Input, Error> {
        let record = project.source(id)?.clone();
        let development = self.developments.request(
            &record,
            &file.path,
            crate::project::DevelopmentMode::for_input(project.input),
            metadata,
        );
        Ok(self.photo(path, file, project.input, record, development))
    }

    pub(crate) fn photo(
        &self,
        path: PathBuf,
        file: FileKey,
        input: impl Into<crate::processing::InputInterpretation>,
        record: crate::project::Source,
        development: development_metadata::Development,
    ) -> Input {
        let reference = self.exposures.memo(record.id, &file.path);
        Input::photo(
            path,
            file,
            input,
            reference,
            super::input::Photograph {
                record,
                development,
            },
        )
    }
}
