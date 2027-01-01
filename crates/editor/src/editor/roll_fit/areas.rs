//! Captured source support for the shared numerical roll estimate.
use super::super::Document;
use crate::{
    Error, coverage::Coverage, project::PhotoId, raw::Rect,
    roll_analysis::sampling::sampling_inset, scan_regions::Areas,
};

#[derive(Clone)]
pub(in crate::editor) struct Request {
    pub document: Document,
    pub areas: Approved,
}

#[derive(Clone, PartialEq, Debug)]
pub(in crate::editor) struct ReviewedPhoto {
    pub photo: PhotoId,
    pub active: Rect,
    pub areas: Areas,
    pub sources: crate::source_recipe::Inputs<crate::capture::FileKey>,
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::editor) struct Approved {
    pub entries: Vec<ReviewedPhoto>,
}

impl Approved {
    pub(in crate::editor) fn entry(&self, id: PhotoId) -> Option<&ReviewedPhoto> {
        self.entries.iter().find(|entry| entry.photo == id)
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

fn verify_sources(document: &Document, approved: &Approved) -> Result<(), Error> {
    if approved.entries.len() != document.project.photos.len() {
        return Err(Error::UnusableSample("incomplete analysis-area review"));
    }
    for id in document.project.photo_ids() {
        let row = approved
            .entry(id)
            .ok_or(Error::UnusableSample("missing photo in analysis review"))?;
        if document.photo_facts(document.project.photo(id)?).files() != &row.sources {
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
    verify_sources(document, approved)
}

pub(in crate::editor) fn review_windows(
    document: &Document,
    regions: &crate::spatial_metadata::SourceRegions,
) -> Result<Areas, Error> {
    let project = &document.project;
    let active = regions.input.area.into();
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
    let ids = document.project.photo_ids();
    let metadata = &document.spatial_metadata;
    let total = ids.len();
    let mut entries = Vec::with_capacity(total);
    for (index, photo) in ids.enumerate() {
        progress(index, total);
        if cancelled() {
            return Ok(None);
        }
        let regions = metadata
            .source(photo)
            .ok_or(Error::UnusableSample("shared area detection is not ready"))?;
        entries.push(ReviewedPhoto {
            photo,
            active: regions.input.area.into(),
            areas: review_windows(document, regions)?,
            sources: document
                .photo_facts(document.project.photo(photo)?)
                .files()
                .clone(),
        });
    }
    progress(total, total);
    Ok((!cancelled()).then_some(Approved { entries }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{Photo, Source};

    #[test]
    fn reviewed_areas_reject_reordered_or_replaced_nonfirst_source_inputs() {
        let mut document = Document::default();
        let mut photo = Photo::from_capture("red.dng".into());
        photo.source = Source::Rgb {
            inputs: Box::new(
                ["red.dng", "green.dng", "blue.dng"].map(|path| Source::capture(path.into())),
            ),
        };
        let id = document.register(photo).unwrap();
        let approved = Approved {
            entries: vec![ReviewedPhoto {
                photo: id,
                active: [0, 0, 16, 16].into(),
                areas: Areas::default(),
                sources: document
                    .photo_facts(document.project.photo(id).unwrap())
                    .files()
                    .clone(),
            }],
        };
        verify_areas(&document, &approved).unwrap();

        let original = document.project.photo(id).unwrap().source.clone();
        let Source::Rgb { inputs } = &mut document.project.photo_mut(id).unwrap().source else {
            unreachable!()
        };
        inputs.swap(1, 2);
        assert!(verify_areas(&document, &approved).is_err());

        document.project.photo_mut(id).unwrap().source = original;
        verify_areas(&document, &approved).unwrap();
        let Source::Rgb { inputs } = &mut document.project.photo_mut(id).unwrap().source else {
            unreachable!()
        };
        inputs[2] = Source::capture("replacement.dng".into());
        assert!(verify_areas(&document, &approved).is_err());
    }
}
