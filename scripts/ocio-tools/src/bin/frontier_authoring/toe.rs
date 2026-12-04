//! Shadow reallocation of the already Gaussian-smoothed Frontier A code volume.
use glam::DVec3;

// Fixed reference used to author the native curve with Negative: None. These
// constants describe the calibration, not a dependency on future input adapters.
const OFFSET: DVec3 = DVec3::new(39.16219583421031, -9.142157510748632, 28.964416225906916);
const SLOPE: DVec3 = DVec3::new(100.33865640169029, 109.23505377730382, 102.99170956245948);
const LUMA: DVec3 = DVec3::new(0.21263900587151033, 0.715168678767756, 0.07219231536073371);
const KNEE: f64 = 0.0044459647893383926;
const TOE: f64 = 2.5;
const DARK_EV: f64 = -6.9804;
const LIGHT_EV: f64 = -1.094;
const BLACK_END_EV: f64 = -6.2;

fn smoothstep(t: f64) -> f64 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

fn reallocate(code: DVec3) -> Option<DVec3> {
    let density = (code - OFFSET) / SLOPE;
    let drive = density.map(|v| KNEE * (TOE * v).exp_m1().max(0.).powf(1. / TOE));
    let ev = (LUMA.dot(drive) / 0.18).log2();
    if !(BLACK_END_EV < ev && ev < LIGHT_EV) {
        return None;
    }

    // Fade the near-neutral fit on chromatic paths whose native contrast can
    // be quite different. This spread is measured in the decoded reference.
    let peak = drive.max_element();
    let spread = (peak - drive.min_element()) / peak;
    if spread >= 0.87 {
        return None;
    }
    let chroma_fade = 1. - smoothstep((spread - 0.54) / (0.87 - 0.54));
    // Leave the native cells that bracket positive-input black untouched.
    let black_fade = smoothstep((ev - BLACK_END_EV) / 0.5);
    let t = (ev - DARK_EV) / (LIGHT_EV - DARK_EV);
    let x = 2. * t - 1.;
    let fit =
        ((((9.899416 * x - 4.139325) * x - 3.66792) * x + 0.706412) * x - 0.859779) * x + 0.719174;

    // The squared window joins the unchanged map at the upper end in value and slope.
    let gain = (chroma_fade * black_fade * 16. * (t * (1. - t)).powi(2) * fit).exp2();
    let coordinate = |v: f64| (v / KNEE).powf(TOE).ln_1p() / TOE;
    let shift = (drive * gain).map(coordinate) - drive.map(coordinate);
    // Add the coordinate delta to the original code rather than round-tripping
    // it: a code below the reference drive floor is not the floor itself.
    Some((code + SLOPE * shift).clamp(DVec3::ZERO, DVec3::splat(1023.)))
}

pub(super) fn bake(nodes: &[[f32; 3]], grid: usize) -> Vec<[f32; 3]> {
    let step = 1023. / (grid - 1) as f64;
    nodes
        .iter()
        .enumerate()
        .map(|(i, &original)| {
            let code = DVec3::new(
                (i % grid) as f64,
                ((i / grid) % grid) as f64,
                (i / grid / grid) as f64,
            ) * step;
            let Some(mapped) = reallocate(code) else {
                return original;
            };
            let q = mapped * ((grid - 1) as f64 / 1023.);
            let cell = q.to_array().map(|p| (p as usize).min(grid - 2));
            let f = q - DVec3::from_array(cell.map(|p| p as f64));
            let mut out = DVec3::ZERO;
            for b in 0..2 {
                for g in 0..2 {
                    for r in 0..2 {
                        let weight = (if r == 0 { 1. - f.x } else { f.x })
                            * (if g == 0 { 1. - f.y } else { f.y })
                            * (if b == 0 { 1. - f.z } else { f.z });
                        let i = (cell[0] + r) + grid * ((cell[1] + g) + grid * (cell[2] + b));
                        out += DVec3::from_array(nodes[i].map(f64::from)) * weight;
                    }
                }
            }
            out.to_array().map(|v| v as f32)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reallocation_leaves_black_grey_and_saturated_codes_alone() {
        for code in [
            DVec3::ZERO,
            DVec3::new(47.953125, 0., 31.96875),
            DVec3::new(410.515, 395.137, 410.137),
            DVec3::new(60., 250., 170.),
            DVec3::splat(1023.),
        ] {
            assert_eq!(reallocate(code), None);
        }
        let shadow = DVec3::new(190., 154., 183.);
        let lifted = reallocate(shadow).unwrap();
        assert!((lifted - shadow).min_element() > 0.);
    }
}
