use super::*;

/// One bounded readback for the overlapping targets and donors of a single search.
/// Long strokes and proposals outside the local window keep using direct reads.
pub(super) struct Neighbourhood<'a, 'b> {
    source: &'a mut Source<'b>,
    bounds: SourceRegion,
    pixels: Option<Vec<Ap1>>,
}
impl<'a, 'b> Neighbourhood<'a, 'b> {
    pub(super) fn new(
        source: &'a mut Source<'b>,
        support: &crate::dust_repair::SupportMask,
        active: SourceRegion,
    ) -> Self {
        let [x, y] = support.origin();
        let [w, h] = support.size();
        let pad = 160;
        let left = x.saturating_sub(pad).max(active.x);
        let top = y.saturating_sub(pad).max(active.y);
        let right = x.saturating_add(w).saturating_add(pad).min(active.right());
        let bottom = y.saturating_add(h).saturating_add(pad).min(active.bottom());
        Self {
            source,
            bounds: SourceRegion::from([
                left,
                top,
                right.saturating_sub(left),
                bottom.saturating_sub(top),
            ]),
            pixels: None,
        }
    }
}
impl BaseImage for Neighbourhood<'_, '_> {
    fn read(
        &mut self,
        region: SourceRegion,
        needed: Option<&[bool]>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<Vec<Ap1>>, Error> {
        let b = self.bounds;
        if u64::from(b.width) * u64::from(b.height) > 512 * 512 || !b.contains_region(region) {
            return self.source.read(region, needed, cancelled);
        }
        if cancelled() {
            return Ok(None);
        }
        if self.pixels.is_none() {
            self.pixels = self.source.read_pixels(b, cancelled)?;
        }
        let Some(pixels) = &self.pixels else {
            return Ok(None);
        };
        let mut out = Vec::with_capacity((region.width * region.height) as usize);
        for y in region.y..region.bottom() {
            if cancelled() {
                return Ok(None);
            }
            let start = ((y - b.y) * b.width + region.x - b.x) as usize;
            out.extend_from_slice(&pixels[start..start + region.width as usize]);
        }
        select(out, needed).map(Some)
    }
}
