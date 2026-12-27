use super::{decode, encode};
use crate::{
    Error,
    colour_treatments::{Lut3D, require},
};
use glam::DVec3;

impl Lut3D {
    /// Double-precision tetrahedral reference with component-wise input clipping.
    pub fn sample_encoded(&self, input: DVec3) -> Result<DVec3, Error> {
        require(input.is_finite(), "nonfinite ACEScct look input")?;
        Ok(tetrahedral(
            self.nodes(),
            self.size(),
            self.coordinates().position(input),
        ))
    }

    pub fn apply(&self, linear_ap1: DVec3) -> Result<DVec3, Error> {
        require(linear_ap1.is_finite(), "nonfinite scene-linear look input")?;
        // A finite negative AP1 value can overflow ACEScct's linear branch.
        let encoded = linear_ap1.map(|x| encode(x).max(f64::MIN));
        let output = self.sample_encoded(encoded)?.map(decode);
        require(output.is_finite(), "nonfinite scene-linear look output")?;
        Ok(output)
    }
}

/// Interpolate red-fastest triples at a normalized grid position.
pub(crate) fn tetrahedral(nodes: &[[f32; 3]], size: u32, position: DVec3) -> DVec3 {
    let position = position * f64::from(size - 1);
    let mut cell = position.to_array().map(|p| (p as u32).min(size - 2));
    let fraction = position - DVec3::from_array(cell.map(f64::from));
    let at = |p: [u32; 3]| {
        DVec3::from_array(nodes[((p[2] * size + p[1]) * size + p[0]) as usize].map(f64::from))
    };
    let mut order = [0, 1, 2];
    order.sort_by(|&a, &b| fraction[b].total_cmp(&fraction[a]));
    let [a, b, c] = order.map(|i| fraction[i]);
    let mut out = at(cell) * (1. - a);
    cell[order[0]] += 1;
    out += at(cell) * (a - b);
    cell[order[1]] += 1;
    out += at(cell) * (b - c);
    cell[order[2]] += 1;
    out + at(cell) * c
}
