use std::sync::{Arc, OnceLock};

use antitone_raw::capture::{ColourFilterArray, Filter};

use crate::evaluation::{
    Binding::{self, Read, Write},
    Error, Fragment, PlannedImage, Storage, Work,
    value::GpuRasterKernel,
};

// Three defect passes (6), axis metric (3), checkerboard (2), axis refinement (1),
// diagonal decision and refinement (2), then red/blue at green sites (1). Green
// reconstruction and diagonal interpolation read within the preceding support.
pub(super) const SUPPORT: u32 = 15;

#[derive(Clone, Copy)]
pub(super) struct Bayer {
    red: [u32; 2],
}

impl Bayer {
    pub(super) fn new(pattern: &ColourFilterArray, active_origin: [u32; 2]) -> Result<Self, Error> {
        use Filter::{Blue, Green, Red, SecondGreen};

        let unsupported = Error::InvalidParameter("DHT requires a three-colour Bayer mosaic");
        if pattern.period() != 2 {
            return Err(unsupported);
        }
        let cells = [0, 1, 2, 3].map(|i| match pattern.at(i % 2, i / 2) {
            SecondGreen => Green,
            filter => filter,
        });
        let [x, y] = match cells {
            [Red, Green, Green, Blue] => [0, 0],
            [Green, Red, Blue, Green] => [1, 0],
            [Green, Blue, Red, Green] => [0, 1],
            [Blue, Green, Green, Red] => [1, 1],
            _ => return Err(unsupported),
        };
        Ok(Self {
            red: [(x ^ active_origin[0]) & 1, (y ^ active_origin[1]) & 1],
        })
    }
}

impl GpuRasterKernel for Bayer {
    fn lower(
        &self,
        fragment: &mut Fragment,
        inputs: &[PlannedImage],
        output: PlannedImage,
    ) -> Result<(), Error> {
        let [input] = inputs else {
            return Err(Error::InvalidParameter("DHT expects one calibrated mosaic"));
        };
        let src = input.region;
        let dst = output.region;
        // Four guard sites on each side belong only to scratch. Round the row up
        // to an even width so one red/blue pair fits in each two-site slot.
        let padded = [(src.width + 8).next_multiple_of(2), src.height + 8];
        let sites = padded[0]
            .checked_mul(padded[1])
            .ok_or(Error::EvaluationLimit(
                "DHT scratch exceeds shader indexing",
            ))?;
        let offset = [(dst.x - src.x) as u32, (dst.y - src.y) as u32];
        let size = [dst.width, dst.height];
        let args = fragment.uniform(&[
            [src.width, src.height],
            padded,
            offset,
            size,
            [src.x as u32, src.y as u32],
            self.red,
        ]);
        let [a, b, green, rb, directions, refined] =
            std::array::from_fn(|_| fragment.resource(Storage::Buffer(u64::from(sites) * 4)));

        static SHADER: OnceLock<Arc<str>> = OnceLock::new();
        let code = SHADER.get_or_init(|| include_str!("dht.wgsl").into());
        let mut pass = |entry, [w, h]: [u32; 2], resources: &[&(u32, Binding)]| {
            let mut bindings = vec![(0, args.clone())];
            bindings.extend(resources.iter().copied().cloned());
            fragment.work.push(Work::Compute {
                code: code.clone(),
                entry,
                bindings,
                groups: [w.div_ceil(16), h.div_ceil(16), 1],
                initialize: None,
                sampling_work: 1,
                unit_output: None,
            });
        };
        let original = &(1, Read(input.resource));
        pass("prepare", padded, &[original, &(3, Write(a))]);
        for (from, to) in [(a, b), (b, a), (a, b)] {
            pass("hot", padded, &[&(2, Read(from)), &(3, Write(to))]);
        }

        let mosaic = &(2, Read(b));
        let g = &(4, Write(green));
        let pairs = &(5, Write(rb));
        let axes = &(6, Write(directions));
        let next = &(7, Write(refined));
        pass("hv_directions", padded, &[mosaic, axes]);
        pass("checker0", padded, &[axes]);
        pass("checker1", padded, &[axes]);
        pass("hv_refine", padded, &[axes, next]);
        pass("make_green", padded, &[mosaic, g, next]);
        pass("diagonal_directions", padded, &[g, next]);
        pass("diagonal_refine", padded, &[axes, next]);
        pass(
            "red_blue",
            [padded[0] / 2, padded[1]],
            &[mosaic, g, pairs, axes],
        );
        pass(
            "finish",
            size,
            &[original, g, pairs, axes, &(8, Write(output.resource))],
        );
        Ok(())
    }
}
