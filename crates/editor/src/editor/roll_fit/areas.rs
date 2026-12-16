//! Captured source support for the shared numerical roll estimate.
use super::super::Document;
use crate::{
    Error, coverage::Coverage, project::SourceId, raw::Rect,
    roll_analysis::gpu::fit::sampling_inset, scan_regions::Areas,
};

#[derive(Clone)]
pub(in crate::editor) struct Request {
    pub document: Document,
    pub areas: Approved,
}

#[derive(Clone, PartialEq, Debug)]
pub(in crate::editor) struct ReviewedPhoto {
    pub source: SourceId,
    pub active: Rect,
    pub areas: Areas,
    pub file: crate::source::FileKey,
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::editor) struct Approved {
    pub entries: Vec<ReviewedPhoto>,
}

impl Approved {
    pub(in crate::editor) fn entry(&self, id: SourceId) -> Option<&ReviewedPhoto> {
        self.entries.iter().find(|entry| entry.source == id)
    }
}

pub(in crate::editor) fn rect([x, y, width, height]: [u32; 4]) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn verify_file(document: &Document, approved: &Approved) -> Result<(), Error> {
    if approved.entries.len() != document.project.sources.len() {
        return Err(Error::UnusableSample("incomplete analysis-area review"));
    }
    for id in document.project.source_ids() {
        let row = approved
            .entry(id)
            .ok_or(Error::UnusableSample("missing photo in analysis review"))?;
        if document.photo_facts(document.project.source(id)?).file != row.file {
            return Err(Error::UnusableSample(
                "source changed since analysis-area review",
            ));
        }
    }
    Ok(())
}

pub(in crate::editor) fn verify(request: &Request) -> Result<(), Error> {
    verify_areas(&request.document, &request.areas)
}

pub(in crate::editor) fn verify_areas(
    document: &Document,
    approved: &Approved,
) -> Result<(), Error> {
    if document.spatial_metadata.roll.is_some()
        && document.ready_spatial_metadata() != *document.spatial_metadata
    {
        return Err(Error::UnusableSample(
            "supporting spatial inputs changed since analysis preparation",
        ));
    }
    verify_file(document, approved)
}

pub(in crate::editor) fn review_windows(
    document: &Document,
    regions: &crate::spatial_metadata::SourceRegions,
) -> Result<Areas, Error> {
    let project = &document.project;
    let active = regions.input.development.layout.active_area.into();
    let mut areas = regions.sampling_areas();
    if areas.opening.is_none()
        && let Some(field) = project.input.flat_field()
    {
        areas.opening = Some(
            Coverage::rectangle(rect(field.map.area()))
                .corners()
                .map(|p| p.0),
        );
    }
    if let Ok(picture) = regions.picture_sampling(sampling_inset(active)) {
        areas.picture = Some(picture);
        areas.picture_geometry = None;
        areas.picture_constraints.clear();
        areas.picture_observed = [false; 4];
        areas.picture_weak = [false; 4];
    }
    areas.validate(active)?;
    Ok(areas)
}

pub(in crate::editor) fn assemble_review(
    document: &Document,
    cancelled: impl Fn() -> bool,
    mut progress: impl FnMut(usize, usize),
) -> Result<Option<Approved>, Error> {
    if cancelled() {
        return Ok(None);
    }
    let ids = document.project.source_ids();
    let metadata = &document.spatial_metadata;
    let total = ids.len();
    let mut entries = Vec::with_capacity(total);
    for (index, source) in ids.enumerate() {
        progress(index, total);
        if cancelled() {
            return Ok(None);
        }
        let regions = metadata
            .source(source)
            .ok_or(Error::UnusableSample("shared area detection is not ready"))?;
        entries.push(ReviewedPhoto {
            source,
            active: regions.input.development.layout.active_area.into(),
            areas: review_windows(document, regions)?,
            file: document
                .photo_facts(document.project.source(source)?)
                .file
                .clone(),
        });
    }
    progress(total, total);
    Ok((!cancelled()).then_some(Approved { entries }))
}
