//! Translate between developed-source coordinates and the detector's active-relative grid.
use super::*;

#[cfg(any(test, not(target_os = "macos")))]
#[cfg_attr(test, derive(serde::Deserialize))]
pub(super) struct SourceSuggestion {
    pub point: [u32; 2],
    pub score: f64,
}

type Nominees = (Vec<antitone_dust_detection::Candidate>, [[f64; 2]; 4]);
pub(super) fn nominate(
    source: &crate::scan::DevelopedSource,
    composition: crate::geometry::Composition,
    cancel: &Cancellation,
) -> Result<Nominees, String> {
    let area = source.area();
    if composition.area() != area {
        return Err("Dust search and developed source have different frames".into());
    }
    let crop = composition
        .crop()
        .coverage()
        .map_err(|e| e.to_string())?
        .corners()
        .map(|p| [p.0[0] - f64::from(area.x), p.0[1] - f64::from(area.y)]);
    let candidates = antitone_dust_detection::candidates(
        [area.width, area.height],
        crop,
        |start, row| {
            source
                .read_transmission_row(start, row)
                .map_err(|e| e.to_string())
        },
        || cancel.is_cancelled(),
    )?;
    Ok((candidates, crop))
}

#[cfg(any(test, not(target_os = "macos")))]
pub(super) fn find(
    source: &crate::scan::DevelopedSource,
    composition: crate::geometry::Composition,
    cancel: &Cancellation,
) -> Result<Vec<SourceSuggestion>, String> {
    let area = source.area();
    let (candidates, _) = nominate(source, composition, cancel)?;
    let ranked = antitone_dust_detection::rank(&candidates, MIN_SCORE);
    Ok(ranked
        .into_iter()
        .map(|p| SourceSuggestion {
            point: [p.point[0] + area.x, p.point[1] + area.y],
            score: p.score,
        })
        .collect())
}
