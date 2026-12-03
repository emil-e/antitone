use crate::evaluation::{
    CellRegion, Context, Domain, Error, Region, Source, Tiling, Value, source,
};
use crate::gpu::submission::Queue;
use std::sync::Arc;

pub(crate) fn read(
    context: &Context,
    queue: &Queue,
    root: Value,
    bounds: CellRegion,
    tile: [u32; 2],
) -> Vec<[f32; 4]> {
    let grid = root.domain().grid;
    let request = context
        .request(root, Region { bounds, grid }, Tiling { tile })
        .unwrap()
        .without_retention();
    let mut pixels = vec![None; bounds.width as usize * bounds.height as usize];
    context
        .read(
            queue,
            &request,
            || false,
            |block, values| {
                assert!(bounds.contains_region(block));
                assert_eq!(values.len(), block.width as usize * block.height as usize);
                for (y, row) in
                    (block.y..block.bottom()).zip(values.chunks_exact(block.width as usize))
                {
                    let start = bounds.index([block.x, y]);
                    for (i, &pixel) in row.iter().enumerate() {
                        assert!(
                            pixels[start + i].replace(pixel).is_none(),
                            "duplicate output cell"
                        );
                    }
                }
                Ok(())
            },
        )
        .unwrap()
        .expect("uncancelled read");
    pixels
        .into_iter()
        .map(|pixel| pixel.expect("missing output cell"))
        .collect()
}

/// Feed already evaluated pixels back as a distinct source so stages cannot fuse across the cut.
pub(crate) fn checkpoint(context: &Context, queue: &Queue, root: Value, tile: [u32; 2]) -> Value {
    let domain = root.domain();
    let bounds = domain.finite().unwrap();
    let pixels = read(context, queue, root, bounds, tile);
    source(Arc::new(RecordedPixels { domain, pixels }))
}

struct RecordedPixels {
    domain: Domain,
    pixels: Vec<[f32; 4]>,
}

impl Source for RecordedPixels {
    fn domain(&self) -> Domain {
        self.domain
    }

    fn read(&self, bounds: CellRegion) -> Result<Vec<[f32; 4]>, Error> {
        let area = self.domain.finite()?;
        assert!(area.contains_region(bounds));
        Ok((bounds.y..bounds.bottom())
            .flat_map(|y| {
                let start = area.index([bounds.x, y]);
                self.pixels[start..start + bounds.width as usize]
                    .iter()
                    .copied()
            })
            .collect())
    }
}
