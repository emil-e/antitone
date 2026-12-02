//! Peer consensus on the measured width-to-height ratio.
use serde::Serialize;

#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, &'static str>;

#[derive(Clone, Copy)]
struct Donor {
    source: usize,
    ratio: f64,
}

#[derive(Serialize)]
pub(super) struct Shape {
    pub(super) ratio: f64,
    pub(super) interval: [f64; 2],
    pub(super) donors: Vec<usize>,
    pub(super) rejected: Vec<usize>,
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    (values[(values.len() - 1) / 2] + values[values.len() / 2]) / 2.
}

fn fit(donors: &[Donor], target: usize) -> Result<Shape> {
    let mut identities = std::collections::HashSet::new();
    let mut peers = vec![];
    for donor in donors {
        if !identities.insert(donor.source) {
            return Err("duplicate donor identity");
        }
        if donor.source == target {
            continue;
        }
        if !donor.ratio.is_finite() || donor.ratio <= 0. {
            return Err("invalid donor ratio");
        }
        peers.push((donor.source, donor.ratio.ln()));
    }
    if peers.len() < 3 {
        return Err("fewer than three other complete donors");
    }
    let center = median(peers.iter().map(|&(_, value)| value).collect());
    let tolerance = 1.02f64.ln();
    let inliers: Vec<_> = peers
        .iter()
        .filter(|(_, value)| (*value - center).abs() <= tolerance)
        .collect();
    if inliers.len() < 3 || inliers.len() * 3 < peers.len() * 2 {
        return Err("no single reliable roll shape");
    }
    let center = median(inliers.iter().map(|&&(_, value)| value).collect());
    let mad = 1.4826
        * median(
            inliers
                .iter()
                .map(|&&(_, value)| (value - center).abs())
                .collect(),
        );
    let radius = (3. * mad).max(0.002);
    if radius > tolerance {
        return Err("roll ratio dispersion exceeds allowance");
    }
    Ok(Shape {
        ratio: center.exp(),
        interval: [(center - radius).exp(), (center + radius).exp()],
        donors: inliers.iter().map(|&&(source, _)| source).collect(),
        rejected: peers
            .iter()
            .filter(|(source, _)| !inliers.iter().any(|&&(id, _)| id == *source))
            .map(|&(source, _)| source)
            .collect(),
    })
}

#[cfg(feature = "project")]
pub(super) fn reference_fit(
    values: &[(usize, f64)],
    target: usize,
) -> std::result::Result<Shape, &'static str> {
    let donors: Vec<_> = values
        .iter()
        .map(|&(source, ratio)| Donor { source, ratio })
        .collect();
    fit(&donors, target)
}
