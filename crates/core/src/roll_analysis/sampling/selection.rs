//! Choose retained indices, keeping original pixel footprints for eligibility.
use crate::{
    Error,
    raw::Rect,
    source_measurements::{SourceGrid, bounded_size},
};

#[cfg(test)]
mod tests;

// Nearest centres within the bounded analysis grid. Ties select the later site.
fn centres(extent: usize, count: usize) -> impl Iterator<Item = usize> {
    (0..count).map(move |i| (2 * i + 1) * extent / (2 * count))
}

/// Photo inference dimensions and row-major indices into the retained grid. Use the
/// selected sites' original positions for both picture support and correction.
pub fn photo_sites(grid: &SourceGrid) -> ([u32; 2], impl Iterator<Item = usize>) {
    let size = bounded_size(grid.size(), 384);
    let [columns, rows] = size.map(|n| n as usize);
    let [width, height] = grid.size().map(|n| n as usize);
    let indices = centres(height, rows)
        .flat_map(move |y| centres(width, columns).map(move |x| y * width + x));
    (size, indices)
}

fn sample_cell(grid: &SourceGrid, index: usize) -> Result<Rect, Error> {
    let [x, y] = grid.position(index)?;
    Ok(Rect {
        x,
        y,
        width: 1,
        height: 1,
    })
}

/// Stratify the eligible population rather than the source. A narrow
/// strip between ordinary sample rows should still get its full vote.
pub(super) fn rebate_sites(
    grid: &SourceGrid,
    area: Rect,
    budget: usize,
    mut inside: impl FnMut(Rect) -> bool,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<Option<Vec<usize>>, Error> {
    if !grid.area().contains_region(area) || budget == 0 {
        return Err(Error::InvalidParameter("invalid camera sampling request"));
    }
    let [width, height] = grid.size().map(|edge| edge as usize);
    // Keep one bit per captured site, not a grid-sized vector of indices.
    let mut mask = vec![0u64; (width * height).div_ceil(64)];
    for y in 0..height {
        if cancelled() {
            return Ok(None);
        }
        for index in y * width..(y + 1) * width {
            let cell = sample_cell(grid, index)?;
            if area.contains_region(cell) && inside(cell) {
                mask[index / 64] |= 1 << (index % 64);
            }
        }
    }
    Ok((!cancelled()).then(|| stratified_sites(mask, budget)))
}

/// Select indices on a fixed grid across the whole source, then filter by area and eligibility.
pub(super) fn picture_sites(
    grid: &SourceGrid,
    area: Rect,
    budget: usize,
    mut inside: impl FnMut(Rect) -> bool,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<Option<Vec<usize>>, Error> {
    if !grid.area().contains_region(area) || budget == 0 {
        return Err(Error::InvalidParameter("invalid camera sampling request"));
    }
    let [width, height] = grid.size().map(|edge| edge as usize);
    let columns = ((budget as f64 * width as f64 / height as f64).sqrt() as usize)
        .max(1)
        .min(budget)
        .min(width);
    let rows = (budget / columns).min(height);
    let mut selected = Vec::with_capacity(columns * rows);
    for y in centres(height, rows) {
        if cancelled() {
            return Ok(None);
        }
        for x in centres(width, columns) {
            let index = y * width + x;
            let cell = sample_cell(grid, index)?;
            if area.contains_region(cell) && inside(cell) {
                selected.push(index);
            }
        }
    }
    Ok((!cancelled()).then_some(selected))
}

fn stratified_sites(mask: Vec<u64>, budget: usize) -> Vec<usize> {
    let population: usize = mask.iter().map(|word| word.count_ones() as usize).sum();
    let count = budget.min(population);
    // One rank in each disjoint bin. Vary its phase by the golden ratio so
    // periodic detail (e.g. alternating columns) cannot lock to a fixed stride.
    let mut ranks = (0..count).map(|i| {
        let start = i * population / count;
        let end = (i + 1) * population / count;
        let phase = (i as u32 + 1).wrapping_mul(0x9e37_79b9);
        start + ((u64::from(phase) * (end - start) as u64) >> 32) as usize
    });

    let mut selected = Vec::with_capacity(count);
    let mut rank = 0;
    let mut next = ranks.next();
    for (index, mut word) in mask.into_iter().enumerate() {
        while word != 0 {
            if next == Some(rank) {
                selected.push(index * 64 + word.trailing_zeros() as usize);
                next = ranks.next();
            }
            word &= word - 1;
            rank += 1;
        }
    }
    selected
}
