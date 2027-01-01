use crate::{
    Error,
    raw::Rect,
    scan_regions::{Areas, FilmSample},
    spatial_metadata::{Boundary, Plane, SourceRegions},
};

pub struct SamplingEligibility<'a> {
    active: Rect,
    reviewed: &'a Areas,
    regions: Option<&'a SourceRegions>,
    film: Vec<Plane>,
    picture: Vec<Plane>,
    outside_picture: Vec<Plane>,
    holder: Vec<Plane>,
    inset: f64,
}

impl<'a> SamplingEligibility<'a> {
    pub fn new(
        active: Rect,
        reviewed: &'a Areas,
        regions: Option<&'a SourceRegions>,
    ) -> Result<Self, Error> {
        reviewed.validate(active)?;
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
            // A manual picture can replace inferred bounds, but cannot move
            // a measured edge or turn the rebate beyond it into picture.
            picture: picture
                .into_iter()
                .flat_map(|r| &r.boundaries)
                .filter(|edge| !reviewed.picture_edited || edge.is_measured())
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

    pub fn picture(&self, footprint: Rect) -> bool {
        if let Some(material) = self.material(footprint) {
            return self.reviewed_picture(footprint, self.reviewed)
                && self.reviewed.respects_authored_opening(footprint)
                && material != FilmSample::Excluded;
        }
        self.reviewed
            .contains_footprint(footprint, self.active, true)
            && self.on_film(footprint)
            && inside_film(footprint, &self.picture, 0.)
    }

    pub(super) fn can_supply_rebate(&self) -> bool {
        !self.outside_picture.is_empty()
            && self.regions.is_some_and(|r| {
                r.sampling
                    .film_classifier(self.active, self.inset)
                    .is_some()
            })
    }

    pub fn rebate(&self, footprint: Rect) -> bool {
        // A reviewed window can be drawn inside the image. Only a measured
        // picture boundary and clear-film evidence can identify a rebate.
        self.outside_picture
            .iter()
            .any(|plane| inside_film(footprint, std::slice::from_ref(plane), self.inset))
            && inside_film(footprint, &self.film, self.inset)
            && inside_film(footprint, &self.holder, self.inset)
            && self.reviewed.respects_authored_opening(footprint)
            && self.material(footprint) == Some(FilmSample::Clear)
    }
}

/// Source-scaled statistical inset, rounded inward to whole source pixels. This is
/// sampling policy, not a displacement or an uncertainty claim about physical edges.
pub fn sampling_inset(active: Rect) -> f64 {
    (2. * (f64::from(active.width) / 768.).max(f64::from(active.height) / 512.)).ceil()
}

fn inside_film(footprint: Rect, planes: &[Plane], inset: f64) -> bool {
    let corners = [
        [f64::from(footprint.x) + 0.5, f64::from(footprint.y) + 0.5],
        [
            f64::from(footprint.x + footprint.width) - 0.5,
            f64::from(footprint.y + footprint.height) - 0.5,
        ],
    ];
    // A linear half-plane reaches its minimum at the corner selected by its normal's signs.
    // Test the entire pixel-centre footprint, not merely the retained centre sample.
    planes.iter().all(|&[a, b, c]| {
        let x = corners[usize::from(a < 0.)][0];
        let y = corners[usize::from(b < 0.)][1];
        a * x + b * y >= c + inset
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inset_checks_the_complete_pixel_footprint_on_both_axis_and_oblique_edges() {
        let f = |x, y| Rect::from([x, y, 8, 8]);
        assert!(
            !inside_film(f(40, 40), &[[1., 0., 42.]], 2.),
            "a centre inside film cannot admit a footprint crossing its edge"
        );
        assert!(
            !inside_film(f(43, 40), &[[1., 0., 42.]], 2.),
            "fully on film is insufficient inside the exclusion band"
        );
        assert!(inside_film(f(44, 40), &[[1., 0., 42.]], 2.));
        assert!(!inside_film(f(51, 40), &[[-1., 0., -60.]], 2.));
        assert!(inside_film(f(50, 40), &[[-1., 0., -60.]], 2.));
        // Unit (3/5, 4/5) normal: centre (44, 54) has distance 3.6 from the line,
        // but the top-left footprint corner has distance -1.3, outside the band.
        assert!(!inside_film(f(40, 50), &[[0.6, 0.8, 66.]], 2.));
        assert!(inside_film(f(44, 52), &[[0.6, 0.8, 66.]], 2.));
        assert!(!inside_film(f(27, 50), &[[0.6, -0.8, -30.]], 2.));
        assert!(inside_film(f(40, 50), &[[0.6, -0.8, -30.]], 2.));
        assert!(
            inside_film(f(0, 0), &[], 100.),
            "absence of a measured film edge must not invent an inset from the camera bounds"
        );
    }
}
