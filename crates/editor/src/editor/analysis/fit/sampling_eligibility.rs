use super::*;
use crate::spatial_metadata::{Boundary, Plane, SourceRegions};

pub(super) struct SamplingEligibility<'a> {
    active: Rect,
    reviewed: Option<&'a Areas>,
    regions: Option<&'a SourceRegions>,
    film: Vec<Plane>,
    picture: Vec<Plane>,
    outside_picture: Vec<Plane>,
    holder: Vec<Plane>,
    inset: f64,
}

impl<'a> SamplingEligibility<'a> {
    pub(super) fn new(
        active: Rect,
        reviewed: Option<&'a Areas>,
        regions: Option<&'a SourceRegions>,
    ) -> Result<Self, Error> {
        if let Some(areas) = reviewed {
            areas.validate(active)?;
        }
        let measured = |boundary: &Boundary| match boundary {
            Boundary::Measured { plane } => Some(*plane),
            _ => None,
        };
        let film = regions.and_then(|r| r.film.as_ref());
        let picture = regions.and_then(|r| r.picture.as_ref());
        let holder = regions.and_then(|r| r.holder_opening.as_ref());
        Ok(Self {
            active,
            reviewed,
            regions,
            film: film
                .into_iter()
                .flat_map(|r| &r.boundaries)
                .filter_map(measured)
                .collect(),
            picture: picture
                .into_iter()
                .flat_map(|r| &r.boundaries)
                .filter_map(Boundary::plane)
                .collect(),
            outside_picture: picture
                .into_iter()
                .flat_map(|r| &r.boundaries)
                .filter_map(measured)
                .map(|p| p.map(|x| -x))
                .collect(),
            holder: holder
                .into_iter()
                .flat_map(|r| &r.boundaries)
                .filter_map(Boundary::plane)
                .collect(),
            inset: sampling_inset(active),
        })
    }

    fn material(&self, footprint: Rect) -> Option<FilmSample> {
        self.regions?
            .sampling
            .film_classifier(self.active, self.inset)
            .map(|classify| classify(footprint))
    }

    fn on_film(&self, footprint: Rect) -> bool {
        inside_film(footprint, &self.film, self.inset)
            && inside_film(footprint, &self.holder, self.inset)
            && self
                .regions
                .and_then(|row| row.material.as_ref())
                .is_none_or(|m| m.contains_footprint(footprint, self.active, self.inset))
    }

    fn reviewed_picture(&self, footprint: Rect, areas: &Areas) -> bool {
        areas.contains_picture_sample(footprint) && inside_film(footprint, &self.picture, 0.)
    }

    pub(super) fn picture(&self, footprint: Rect) -> bool {
        if let (Some(areas), Some(material)) = (self.reviewed, self.material(footprint)) {
            return self.reviewed_picture(footprint, areas)
                && areas.respects_authored_opening(footprint)
                && material != FilmSample::Excluded;
        }
        self.reviewed
            .is_none_or(|a| a.contains_footprint(footprint, self.active, true))
            && self.on_film(footprint)
            && inside_film(footprint, &self.picture, 0.)
    }

    pub(super) fn rebate(&self, footprint: Rect) -> bool {
        // A reviewed window can be drawn inside the image. Only a measured
        // picture boundary and clear-film evidence can identify a rebate.
        self.outside_picture
            .iter()
            .any(|plane| inside_film(footprint, std::slice::from_ref(plane), self.inset))
            && inside_film(footprint, &self.film, self.inset)
            && inside_film(footprint, &self.holder, self.inset)
            && self
                .reviewed
                .is_none_or(|a| a.respects_authored_opening(footprint))
            && self.material(footprint) == Some(FilmSample::Clear)
    }
}
